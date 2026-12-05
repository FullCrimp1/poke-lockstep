//! Battle state and the [`poke_lockstep_api::Battle`] implementation.
//!
//! The whole state is `Copy`: a fixed number of Pokémon slots, small integers and ids into the
//! dex, so copying a battle for search is a plain memory copy.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};

use poke_lockstep_api::dump::{DUMP_VERSION, FieldDump, PokemonDump, SideDump};
use poke_lockstep_api::{
    BattleSetup, ChanceMode, Choice, ChoiceError, Decision, Player, PokemonSet, SetupError,
    StateDump, TeamOrder,
};

use crate::calc;
use crate::dex::{
    Dex, Gender, ItemId, MoveId, NatureId, SpeciesId, StatArray, Terrain, Weather, stat,
};
use crate::rng::Rng;
use crate::support::{is_supported_ability, is_supported_item, unsupported_reason};
use crate::turn::{ActionQueue, FaintQueue};

/// The most Pokémon a team can submit.
pub const MAX_TEAM: usize = 6;
/// The most active slots per side (doubles).
pub const MAX_ACTIVE: usize = 2;
/// [`Side::slot_by`] for a team member that is not active.
pub const NOT_IN_SLOT: u8 = u8::MAX;

/// Rules that differ between the supported formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub active_per_side: u8,
    /// How many Pokémon each player brings from team preview.
    pub picked_team_size: u8,
}

impl Rules {
    pub fn for_format(format: &str) -> Option<Rules> {
        match format {
            crate::FORMAT => Some(Rules {
                active_per_side: 2,
                picked_team_size: 4,
            }),
            crate::BSS_FORMAT => Some(Rules {
                active_per_side: 1,
                picked_team_size: 3,
            }),
            _ => None,
        }
    }
}

/// Non-volatile status. Showdown marks a fainted Pokémon `fnt` only once the turn's actions have
/// run, and clears it again when the Pokémon is replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    None,
    Burn,
    Paralysis,
    Sleep,
    Freeze,
    Poison,
    Toxic,
    Fainted,
}

impl Status {
    pub fn showdown_id(self) -> Option<&'static str> {
        match self {
            Status::None => None,
            Status::Burn => Some("brn"),
            Status::Paralysis => Some("par"),
            Status::Sleep => Some("slp"),
            Status::Freeze => Some("frz"),
            Status::Poison => Some("psn"),
            Status::Toxic => Some("tox"),
            Status::Fainted => Some("fnt"),
        }
    }

    pub fn from_showdown_id(id: &str) -> Option<Status> {
        Some(match id {
            "brn" => Status::Burn,
            "par" => Status::Paralysis,
            "slp" => Status::Sleep,
            "frz" => Status::Freeze,
            "psn" => Status::Poison,
            "tox" => Status::Toxic,
            _ => return None,
        })
    }
}

/// Volatiles that last the rest of the turn (`duration: 1`) and carry no other state, as bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OneTurn(u16);

impl OneTurn {
    /// Cannot move for the rest of the turn.
    pub const FLINCH: OneTurn = OneTurn(1);
    /// Blocks moves with the `protect` flag.
    pub const PROTECT: OneTurn = OneTurn(2);
    /// Draws foes' single-target moves (Follow Me, Rage Powder).
    pub const FOLLOW_ME: OneTurn = OneTurn(4);
    pub const RAGE_POWDER: OneTurn = OneTurn(8);
    /// Multiplies the base power of the Pokémon's moves by 1.5 (Helping Hand).
    pub const HELPING_HAND: OneTurn = OneTurn(16);
    /// Survives any move with at least 1 HP.
    pub const ENDURE: OneTurn = OneTurn(32);
    /// Protect variants that also punish contact: 1/8 damage, -1 Attack (letting status moves
    /// through), poison.
    pub const SPIKY_SHIELD: OneTurn = OneTurn(64);
    pub const KINGS_SHIELD: OneTurn = OneTurn(128);
    pub const BANEFUL_BUNKER: OneTurn = OneTurn(256);
    /// Set up before the turn by Counter and Mirror Coat, which then hit back (see
    /// [`Volatiles::counter_slot`]).
    pub const COUNTER: OneTurn = OneTurn(512);
    pub const MIRROR_COAT: OneTurn = OneTurn(1024);
    /// Roost: the Pokémon is not Flying-type until the turn ends.
    pub const ROOST: OneTurn = OneTurn(2048);
    /// Chilly Reception's, added before the turn's moves (its priorityChargeCallback).
    pub const CHILLY_RECEPTION: OneTurn = OneTurn(4096);
    /// Focus Punch's and Beak Blast's, added the same way: Focus Punch is lost if a damaging
    /// move hits the Pokémon, and Beak Blast burns a Pokémon making contact with it.
    pub const FOCUS_PUNCH: OneTurn = OneTurn(8192);
    pub const BEAK_BLAST: OneTurn = OneTurn(16384);
    /// A Gem was used this turn: 1.3x power for the holder's moves (`gem`).
    pub const GEM: OneTurn = OneTurn(32768);
    /// The Protect family, which Feint removes.
    pub const PROTECTING: OneTurn = OneTurn(2 | 64 | 128 | 256);
    /// Each with its Showdown id.
    pub const ALL: [(OneTurn, &'static str); 16] = [
        (OneTurn::FLINCH, "flinch"),
        (OneTurn::PROTECT, "protect"),
        (OneTurn::FOLLOW_ME, "followme"),
        (OneTurn::RAGE_POWDER, "ragepowder"),
        (OneTurn::HELPING_HAND, "helpinghand"),
        (OneTurn::ENDURE, "endure"),
        (OneTurn::SPIKY_SHIELD, "spikyshield"),
        (OneTurn::KINGS_SHIELD, "kingsshield"),
        (OneTurn::BANEFUL_BUNKER, "banefulbunker"),
        (OneTurn::COUNTER, "counter"),
        (OneTurn::MIRROR_COAT, "mirrorcoat"),
        (OneTurn::ROOST, "roost"),
        (OneTurn::CHILLY_RECEPTION, "chillyreception"),
        (OneTurn::FOCUS_PUNCH, "focuspunch"),
        (OneTurn::BEAK_BLAST, "beakblast"),
        (OneTurn::GEM, "gem"),
    ];

    pub fn from_id(id: &str) -> Option<OneTurn> {
        OneTurn::ALL
            .iter()
            .find(|(_, name)| *name == id)
            .map(|&(v, _)| v)
    }

    /// Whether any of the given volatiles is present.
    pub fn has(self, volatile: OneTurn) -> bool {
        self.0 & volatile.0 != 0
    }

    pub fn insert(&mut self, volatile: OneTurn) {
        self.0 |= volatile.0;
    }

    pub fn remove(&mut self, volatile: OneTurn) {
        self.0 &= !volatile.0;
    }
}

/// Volatile conditions the engine implements, all cleared by `clearVolatile` on switching out and
/// on fainting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Volatiles {
    /// Flinch, Protect and the other one-turn volatiles.
    pub one_turn: OneTurn,
    /// Confusion's `time`: moves left before it wears off, 0 when not confused.
    pub confusion: u8,
    /// `mustrecharge`'s `duration` after Hyper Beam and the like, 0 when absent. While present
    /// the Pokémon can only recharge, and cannot switch.
    pub must_recharge: u8,
    /// The `stall` volatile in one byte, through [`Volatiles::stall_power`] (bits
    /// 0-2) and [`Volatiles::stall_duration`] (bits 3-7).
    stall: u8,
    /// Ally Switch's `allyswitch` counter, as a power of 3 like [`Volatiles::stall_power`].
    pub ally_switch_power: u8,
    /// `allyswitch`'s `duration`.
    pub ally_switch_duration: u8,
    /// The `counter` or `mirrorcoat` volatile's `slot`: the position of the last foe whose hit
    /// of the matching category landed this turn, as a [`slot_code`]; 0 for none yet.
    pub counter_slot: u8,
    /// Its `damage`: twice that hit's damage.
    pub counter_damage: u16,
    /// Substitute's `hp` in half points (Metal Burst deals 1.5 times a whole number), 0 when
    /// there is none: it takes other Pokémon's moves instead.
    pub substitute: u16,
    /// Eight yes-or-no volatiles, a bit each (one byte instead of eight), read and
    /// written through their accessors ([`Volatiles::glaive_rush`] to
    /// [`Volatiles::lost_focus`]).
    pub(crate) flags: u8,
    /// Helping Hand's `multiplier` beyond the first: each restart (an Instructed Helping Hand)
    /// multiplies it by 1.5 again. Only meaningful with [`OneTurn::HELPING_HAND`].
    pub helping_hand_restarts: u8,
    /// Taunt, Encore, Disable, Torment, Imprison, Throat Chop and Heal Block, and the last move
    /// used (see [`Locks`]).
    pub locks: Locks,
    /// Leech Seed, Salt Cure, Syrup Bomb, Aqua Ring, Ingrain, Curse, Yawn, Perish Song and
    /// Destiny Bond (see [`Lingering`]).
    pub lingering: Lingering,
    /// Mean Look's `trapped`, binding moves' `partiallytrapped` and Octolock (see [`Traps`]).
    pub traps: Traps,
    /// Focus Energy, Dragon Cheer, Charge, Stockpile, Minimize, Lock-On, Magnet Rise, Electrify
    /// and Attract (see [`Assorted`]).
    pub assorted: Assorted,
    /// A two-turn move between its turns (see [`Charging`]).
    pub charging: Charging,
    /// Outrage's `lockedmove` and Uproar's `uproar` (see [`Rampage`]).
    pub rampage: Rampage,
    /// The order the volatiles were added in (see [`VolatileOrder`]).
    pub order: VolatileOrder,
}

/// The volatiles whose order is kept, by code (the index). Showdown's `volatiles` object keeps
/// insertion order, and every event gathers a Pokémon's volatile handlers in it, so ties between
/// them (in the residual sort above all) depend on it. The list order is the order given to
/// volatiles that appear together between two `Battle::reconcile_volatile_order` calls.
/// `chargemove` stands for a two-turn move's own volatile (its id is the move's).
pub const VOLATILE_IDS: [&str; 65] = [
    "flinch",
    "protect",
    "followme",
    "ragepowder",
    "helpinghand",
    "endure",
    "spikyshield",
    "kingsshield",
    "banefulbunker",
    "counter",
    "mirrorcoat",
    "roost",
    "chillyreception",
    "focuspunch",
    "beakblast",
    "gem",
    "twoturnmove",
    "chargemove",
    "mustrecharge",
    "stall",
    "allyswitch",
    "glaiverush",
    "noretreat",
    "powertrick",
    "smackdown",
    "gastroacid",
    "unburden",
    "flashfire",
    "substitute",
    "lockedmove",
    "uproar",
    "confusion",
    "taunt",
    "encore",
    "disable",
    "throatchop",
    "healblock",
    "torment",
    "imprison",
    "leechseed",
    "saltcure",
    "aquaring",
    "ingrain",
    "curse",
    "destinybond",
    "focusenergy",
    "dragoncheer",
    "charge",
    "minimize",
    "attract",
    "choicelock",
    "stockpile",
    "lockon",
    "magnetrise",
    "electrify",
    "trapped",
    "trapper",
    "octolock",
    "partiallytrapped",
    "syrupbomb",
    "yawn",
    "perishsong",
    "metronome",
    "commanding",
    "commanded",
];

/// `trapper`'s code: it is not in [`Volatiles::present`].
pub const TRAPPER: usize = 56;

/// The [`VOLATILE_IDS`] code of the i-th volatile [`Volatiles::present`] reads from a field other
/// than `one_turn`: in order after the one-turn volatiles, but for `trapper`.
#[inline(always)]
const fn field_code(i: usize) -> usize {
    OneTurn::ALL.len() + i + (i >= TRAPPER - OneTurn::ALL.len()) as usize
}

/// Those volatiles' ids, in the order `present_by_field` tests them (checked by a test).
#[cfg(test)]
const FIELD_VOLATILES: [&str; 48] = [
    "twoturnmove",
    "chargemove",
    "mustrecharge",
    "stall",
    "allyswitch",
    "glaiverush",
    "noretreat",
    "powertrick",
    "smackdown",
    "gastroacid",
    "unburden",
    "flashfire",
    "substitute",
    "lockedmove",
    "uproar",
    "confusion",
    "taunt",
    "encore",
    "disable",
    "throatchop",
    "healblock",
    "torment",
    "imprison",
    "leechseed",
    "saltcure",
    "aquaring",
    "ingrain",
    "curse",
    "destinybond",
    "focusenergy",
    "dragoncheer",
    "charge",
    "minimize",
    "attract",
    "choicelock",
    "stockpile",
    "lockon",
    "magnetrise",
    "electrify",
    "trapped",
    "octolock",
    "partiallytrapped",
    "syrupbomb",
    "yawn",
    "perishsong",
    "metronome",
    "commanding",
    "commanded",
];

/// The code of a volatile in [`VOLATILE_IDS`].
pub fn volatile_code(id: &str) -> usize {
    VOLATILE_IDS
        .iter()
        .position(|&v| v == id)
        .expect("a tracked volatile")
}

/// The order a Pokémon's volatiles were added in, as [`VOLATILE_IDS`] codes plus 1 (0 past the
/// end). Room for 12; a volatile that finds no room sorts after them in code order until a
/// later reconcile finds it some.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolatileOrder([u8; 12]);

impl VolatileOrder {
    /// The listed codes, first added first.
    pub fn codes(&self) -> impl Iterator<Item = usize> + '_ {
        self.0
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| usize::from(c) - 1)
    }

    /// Drops the codes no longer `present` (a bit per code) and appends the new ones in code
    /// order.
    pub fn reconcile(&mut self, present: u128) {
        // None present (most Pokémon most of the time): the list empties.
        if present == 0 {
            self.0 = [0; 12];
            return;
        }
        let mut out = [0; 12];
        let mut n = 0;
        let mut listed = 0u128;
        for code in self.codes().filter(|&c| present >> c & 1 != 0) {
            out[n] = code as u8 + 1;
            n += 1;
            listed |= 1 << code;
        }
        let mut new = present & !listed;
        while new != 0 && n < out.len() {
            out[n] = new.trailing_zeros() as u8 + 1;
            n += 1;
            new &= new - 1;
        }
        self.0 = out;
    }

    /// Where a present volatile goes among the others: its place in the list, or after the
    /// list in code order.
    pub fn rank(&self, code: usize) -> usize {
        self.codes()
            .position(|c| c == code)
            .unwrap_or(self.0.len() + code)
    }
}

/// The volatiles that lock a Pokémon into a move it repeats, packed into 2 bytes: `lockedmove`
/// (Outrage, Thrash, Petal Dance, Raging Fury), with its `duration`, its hidden `trueDuration`
/// and the move slot, and `uproar`, with its duration and Uproar's move slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rampage([u8; 2]);

impl Rampage {
    const LOCKED: (u32, u32) = (0, 2);
    const TRUE_DURATION: (u32, u32) = (2, 2);
    // Move slots take 3 bits: the four slots, or a called move's (see `turn::CALLED`).
    const LOCKED_SLOT: (u32, u32) = (4, 3);
    const UPROAR: (u32, u32) = (7, 2);
    const UPROAR_SLOT: (u32, u32) = (9, 3);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u16::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u16::from(value) < (1 << width));
        let bits = (u16::from_le_bytes(self.0) & !mask) | (u16::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    /// `lockedmove`'s duration, 0 when absent.
    pub fn locked(self) -> u8 {
        self.get(Self::LOCKED)
    }
    pub fn set_locked(&mut self, duration: u8) {
        self.set(Self::LOCKED, duration);
    }
    /// `lockedmove`'s `trueDuration`: the turns of rampage left (2 or 3 at the start).
    pub fn true_duration(self) -> u8 {
        self.get(Self::TRUE_DURATION)
    }
    pub fn set_true_duration(&mut self, turns: u8) {
        self.set(Self::TRUE_DURATION, turns);
    }
    /// The move slot `lockedmove` locks the Pokémon into.
    pub fn locked_slot(self) -> u8 {
        self.get(Self::LOCKED_SLOT)
    }
    /// Starts `lockedmove`.
    pub fn start_locked(&mut self, slot: u8, true_duration: u8) {
        self.set(Self::LOCKED, 2);
        self.set(Self::TRUE_DURATION, true_duration);
        self.set(Self::LOCKED_SLOT, slot);
    }
    /// Ends `lockedmove`.
    pub fn end_locked(&mut self) {
        self.set(Self::LOCKED, 0);
        self.set(Self::TRUE_DURATION, 0);
        self.set(Self::LOCKED_SLOT, 0);
    }
    /// `uproar`'s duration, 0 when absent.
    pub fn uproar(self) -> u8 {
        self.get(Self::UPROAR)
    }
    /// Sets `uproar`'s duration (0 ends it), locking the Pokémon into the move in `slot`.
    pub fn set_uproar(&mut self, duration: u8, slot: u8) {
        self.set(Self::UPROAR, duration);
        self.set(Self::UPROAR_SLOT, slot);
    }
    /// The move slot the Pokémon is locked into, if either volatile is present.
    pub fn lock_slot(self) -> Option<u8> {
        if self.locked() > 0 {
            Some(self.locked_slot())
        } else if self.uproar() > 0 {
            Some(self.get(Self::UPROAR_SLOT))
        } else {
            None
        }
    }
}

/// A two-turn move charging, packed into 2 bytes: `twoturnmove`'s duration (it locks the
/// Pokémon into the move), and the move's own volatile, named after the move: which move slot,
/// its `duration` (Fly, Dig, Dive, Bounce and Phantom Force, which make the Pokémon
/// semi-invulnerable; 0 for the others, whose volatile has none) and its `targetLoc`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Charging([u8; 2]);

impl Charging {
    const TWO_TURN: (u32, u32) = (0, 2);
    const SLOT: (u32, u32) = (2, 3);
    const DURATION: (u32, u32) = (5, 2);
    const TARGET: (u32, u32) = (7, 3);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u16::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u16::from(value) < (1 << width));
        let bits = (u16::from_le_bytes(self.0) & !mask) | (u16::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    /// `twoturnmove`'s duration, 0 when absent.
    pub fn two_turn(self) -> u8 {
        self.get(Self::TWO_TURN)
    }
    pub fn set_two_turn(&mut self, duration: u8) {
        self.set(Self::TWO_TURN, duration);
    }
    /// The move slot of the move's own volatile, if present.
    pub fn slot(self) -> Option<u8> {
        self.get(Self::SLOT).checked_sub(1)
    }
    /// Its duration (0 for none).
    pub fn duration(self) -> u8 {
        self.get(Self::DURATION)
    }
    pub fn set_duration(&mut self, duration: u8) {
        self.set(Self::DURATION, duration);
    }
    /// Its `targetLoc`.
    pub fn target(self) -> i8 {
        self.get(Self::TARGET) as i8 - 2
    }
    /// Starts the move's volatile, or ends it with `None`.
    pub fn set_move(&mut self, slot: Option<u8>, duration: u8, target: i8) {
        self.set(Self::SLOT, slot.map_or(0, |s| s + 1));
        self.set(Self::DURATION, duration);
        self.set(Self::TARGET, (target + 2) as u8);
    }
}

/// Assorted volatiles from setup and support moves, packed into 4 bytes like [`Locks`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Assorted([u8; 4]);

impl Assorted {
    const FOCUS_ENERGY: (u32, u32) = (0, 1);
    const DRAGON_CHEER: (u32, u32) = (1, 2);
    const CHARGE: (u32, u32) = (3, 1);
    const STOCKPILE: (u32, u32) = (4, 2);
    const STOCKPILE_DEF: (u32, u32) = (6, 2);
    const STOCKPILE_SPD: (u32, u32) = (8, 2);
    const MINIMIZE: (u32, u32) = (10, 1);
    const LOCK_ON: (u32, u32) = (11, 2);
    const LOCK_ON_TARGET: (u32, u32) = (13, 4);
    const MAGNET_RISE: (u32, u32) = (17, 3);
    const ELECTRIFY: (u32, u32) = (20, 1);
    const ATTRACT: (u32, u32) = (21, 4);
    const CHOICE_LOCK: (u32, u32) = (25, 3);
    const METRONOME: (u32, u32) = (28, 1);
    const FLING: (u32, u32) = (29, 1);
    const ILLUSION: (u32, u32) = (30, 1);
    const TRACE_SEEK: (u32, u32) = (31, 1);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u32::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u32::from(value) < (1 << width));
        let bits = (u32::from_le_bytes(self.0) & !mask) | (u32::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    pub fn focus_energy(self) -> bool {
        self.get(Self::FOCUS_ENERGY) != 0
    }
    pub fn set_focus_energy(&mut self, on: bool) {
        self.set(Self::FOCUS_ENERGY, u8::from(on));
    }
    /// Dragon Cheer's critical-hit stage bonus (2 for a Dragon type when it started, else 1);
    /// 0 when absent.
    pub fn dragon_cheer(self) -> u8 {
        self.get(Self::DRAGON_CHEER)
    }
    pub fn set_dragon_cheer(&mut self, bonus: u8) {
        self.set(Self::DRAGON_CHEER, bonus);
    }
    pub fn charge(self) -> bool {
        self.get(Self::CHARGE) != 0
    }
    pub fn set_charge(&mut self, on: bool) {
        self.set(Self::CHARGE, u8::from(on));
    }
    /// Stockpile's `layers`, 0 when absent, and how many of them raised Defense and Special
    /// Defense (`-def` and `-spd` in Showdown's state), which its end takes back.
    pub fn stockpile(self) -> (u8, u8, u8) {
        (
            self.get(Self::STOCKPILE),
            self.get(Self::STOCKPILE_DEF),
            self.get(Self::STOCKPILE_SPD),
        )
    }
    pub fn set_stockpile(&mut self, (layers, def, spd): (u8, u8, u8)) {
        self.set(Self::STOCKPILE, layers);
        self.set(Self::STOCKPILE_DEF, def);
        self.set(Self::STOCKPILE_SPD, spd);
    }
    pub fn minimize(self) -> bool {
        self.get(Self::MINIMIZE) != 0
    }
    /// choicelock's move, as the move slot it was used from: 0 to 3, `turn::STRUGGLE`, or
    /// [`Assorted::CHOICE_GONE`] once Transform has replaced it.
    pub fn choice_lock(self) -> Option<u8> {
        self.get(Self::CHOICE_LOCK).checked_sub(1)
    }
    pub fn set_choice_lock(&mut self, slot: Option<u8>) {
        self.set(Self::CHOICE_LOCK, slot.map_or(0, |s| s + 1));
    }
    /// A choice lock on a move the Pokémon no longer has (see [`Assorted::choice_lock`]).
    pub const CHOICE_GONE: u8 = 6;
    /// Trace is still looking for an ability to copy (its `seek`).
    pub fn trace_seek(self) -> bool {
        self.get(Self::TRACE_SEEK) != 0
    }
    pub fn set_trace_seek(&mut self, on: bool) {
        self.set(Self::TRACE_SEEK, u8::from(on));
    }
    /// Illusion's disguise (`illusion`) is up.
    pub fn illusion(self) -> bool {
        self.get(Self::ILLUSION) != 0
    }
    pub fn set_illusion(&mut self, on: bool) {
        self.set(Self::ILLUSION, u8::from(on));
    }
    /// Fling's volatile (`fling`): the item it threw goes at the next Update.
    pub fn fling(self) -> bool {
        self.get(Self::FLING) != 0
    }
    pub fn set_fling(&mut self, on: bool) {
        self.set(Self::FLING, u8::from(on));
    }
    /// The Metronome item's volatile is present (its state is [`ActiveState::metronome`]).
    pub fn metronome(self) -> bool {
        self.get(Self::METRONOME) != 0
    }
    pub fn set_metronome(&mut self, on: bool) {
        self.set(Self::METRONOME, u8::from(on));
    }
    pub fn set_minimize(&mut self, on: bool) {
        self.set(Self::MINIMIZE, u8::from(on));
    }
    /// Lock-On's `duration` (0 when absent) and the Pokémon it locked on to, as a
    /// [`pokemon_code`].
    pub fn lock_on(self) -> (u8, u8) {
        (self.get(Self::LOCK_ON), self.get(Self::LOCK_ON_TARGET))
    }
    pub fn set_lock_on(&mut self, duration: u8, target: u8) {
        self.set(Self::LOCK_ON, duration);
        self.set(Self::LOCK_ON_TARGET, target);
    }
    /// Magnet Rise's `duration`, 0 when absent.
    pub fn magnet_rise(self) -> u8 {
        self.get(Self::MAGNET_RISE)
    }
    pub fn set_magnet_rise(&mut self, duration: u8) {
        self.set(Self::MAGNET_RISE, duration);
    }
    pub fn electrify(self) -> bool {
        self.get(Self::ELECTRIFY) != 0
    }
    pub fn set_electrify(&mut self, on: bool) {
        self.set(Self::ELECTRIFY, u8::from(on));
    }
    /// The Pokémon the holder is infatuated with, as a [`pokemon_code`]; 0 when absent.
    pub fn attract(self) -> u8 {
        self.get(Self::ATTRACT)
    }
    pub fn set_attract(&mut self, source: u8) {
        self.set(Self::ATTRACT, source);
    }
}

/// A Pokémon's identity on the field as a 4-bit code: `1 + side * MAX_TEAM + team index`; 0 for
/// none.
pub fn pokemon_code(side: usize, pokemon: u8) -> u8 {
    (1 + side * MAX_TEAM) as u8 + pokemon
}

/// The side and team index of a nonzero [`pokemon_code`].
pub fn pokemon_from_code(code: u8) -> (usize, u8) {
    let index = code - 1;
    (usize::from(index) / MAX_TEAM, index % MAX_TEAM as u8)
}

/// The trapping volatiles, packed into 2 bytes. Each remembers the Pokémon that caused it, as a
/// [`pokemon_code`]: `trapped` (Mean Look and the like) is linked to a `trapper` on that
/// Pokémon, and both end when either leaves the field; `partiallytrapped` (binding moves, with
/// its duration) and Octolock end at the end of a turn once it is gone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traps([u8; 2]);

impl Traps {
    const TRAPPED_BY: (u32, u32) = (0, 4);
    const OCTOLOCK: (u32, u32) = (4, 4);
    const BIND: (u32, u32) = (8, 3);
    const BIND_SOURCE: (u32, u32) = (11, 4);
    const BIND_BANDED: (u32, u32) = (15, 1);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u16::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u16::from(value) < (1 << width));
        let bits = (u16::from_le_bytes(self.0) & !mask) | (u16::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    /// [`Traps::trapped_by`] for a `trapped` linked to no trapper: No Retreat's (no
    /// [`pokemon_code`] is this high).
    pub const ALONE: u8 = 15;

    /// The trapper of a `trapped` Pokémon, as a [`pokemon_code`] ([`Traps::ALONE`] for none);
    /// 0 when not trapped.
    pub fn trapped_by(self) -> u8 {
        self.get(Self::TRAPPED_BY)
    }
    pub fn set_trapped_by(&mut self, code: u8) {
        self.set(Self::TRAPPED_BY, code);
    }
    /// Octolock's user, as a [`pokemon_code`]; 0 when absent.
    pub fn octolock(self) -> u8 {
        self.get(Self::OCTOLOCK)
    }
    pub fn set_octolock(&mut self, code: u8) {
        self.set(Self::OCTOLOCK, code);
    }
    /// `partiallytrapped`'s `duration`, 0 when absent.
    pub fn bind(self) -> u8 {
        self.get(Self::BIND)
    }
    /// The binding move's user, as a [`pokemon_code`].
    pub fn bind_source(self) -> u8 {
        self.get(Self::BIND_SOURCE)
    }
    pub fn set_bind(&mut self, duration: u8, source: u8) {
        self.set(Self::BIND, duration);
        self.set(Self::BIND_SOURCE, source);
    }
    pub fn set_bind_duration(&mut self, duration: u8) {
        self.set(Self::BIND, duration);
    }
    /// Whether the binding move's user held a Binding Band when it started
    /// (`boundDivisor` 6).
    pub fn bind_banded(self) -> bool {
        self.get(Self::BIND_BANDED) != 0
    }
    pub fn set_bind_banded(&mut self, banded: bool) {
        self.set(Self::BIND_BANDED, u8::from(banded));
    }
}

/// The volatiles that act at the end of every turn until the Pokémon switches out (and Destiny
/// Bond, which lasts until the Pokémon's next move), packed into 4 bytes like [`Locks`]. Also
/// Commander's `commanding` and `commanded`, which last until the Pokémon leaves (it cannot).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lingering([u8; 4]);

impl Lingering {
    const LEECH_SEED: (u32, u32) = (0, 3);
    const SALT_CURE: (u32, u32) = (3, 1);
    const SYRUP_BOMB: (u32, u32) = (4, 3);
    const SYRUP_SOURCE: (u32, u32) = (7, 4);
    const AQUA_RING: (u32, u32) = (11, 1);
    const INGRAIN: (u32, u32) = (12, 1);
    const CURSE: (u32, u32) = (13, 1);
    const YAWN: (u32, u32) = (14, 2);
    const PERISH_SONG: (u32, u32) = (16, 3);
    const DESTINY_BOND: (u32, u32) = (19, 1);
    const COMMANDING: (u32, u32) = (20, 1);
    const COMMANDED: (u32, u32) = (21, 2);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u32::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u32::from(value) < (1 << width));
        let bits = (u32::from_le_bytes(self.0) & !mask) | (u32::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    /// Leech Seed's `sourceSlot`: the position the seeder used it from, as a [`slot_code`]; 0
    /// when absent.
    pub fn leech_seed(self) -> u8 {
        self.get(Self::LEECH_SEED)
    }
    pub fn set_leech_seed(&mut self, slot: u8) {
        self.set(Self::LEECH_SEED, slot);
    }
    pub fn salt_cure(self) -> bool {
        self.get(Self::SALT_CURE) != 0
    }
    pub fn set_salt_cure(&mut self, on: bool) {
        self.set(Self::SALT_CURE, u8::from(on));
    }
    /// Syrup Bomb's `duration`, 0 when absent.
    pub fn syrup_bomb(self) -> u8 {
        self.get(Self::SYRUP_BOMB)
    }
    /// Its `source`, the Pokémon that used it, as `side * MAX_TEAM + team index`.
    pub fn syrup_source(self) -> (usize, u8) {
        let code = self.get(Self::SYRUP_SOURCE);
        (usize::from(code) / MAX_TEAM, code % MAX_TEAM as u8)
    }
    pub fn set_syrup_bomb(&mut self, duration: u8, source: (usize, u8)) {
        self.set(Self::SYRUP_BOMB, duration);
        self.set(Self::SYRUP_SOURCE, (source.0 * MAX_TEAM) as u8 + source.1);
    }
    pub fn set_syrup_bomb_duration(&mut self, duration: u8) {
        self.set(Self::SYRUP_BOMB, duration);
    }
    pub fn aqua_ring(self) -> bool {
        self.get(Self::AQUA_RING) != 0
    }
    pub fn set_aqua_ring(&mut self, on: bool) {
        self.set(Self::AQUA_RING, u8::from(on));
    }
    pub fn ingrain(self) -> bool {
        self.get(Self::INGRAIN) != 0
    }
    pub fn set_ingrain(&mut self, on: bool) {
        self.set(Self::INGRAIN, u8::from(on));
    }
    pub fn curse(self) -> bool {
        self.get(Self::CURSE) != 0
    }
    pub fn set_curse(&mut self, on: bool) {
        self.set(Self::CURSE, u8::from(on));
    }
    /// Yawn's `duration`, 0 when absent: the Pokémon falls asleep when it runs out.
    pub fn yawn(self) -> u8 {
        self.get(Self::YAWN)
    }
    pub fn set_yawn(&mut self, duration: u8) {
        self.set(Self::YAWN, duration);
    }
    /// Perish Song's `duration`, 0 when absent: the Pokémon faints when it runs out.
    pub fn perish_song(self) -> u8 {
        self.get(Self::PERISH_SONG)
    }
    pub fn set_perish_song(&mut self, duration: u8) {
        self.set(Self::PERISH_SONG, duration);
    }
    pub fn destiny_bond(self) -> bool {
        self.get(Self::DESTINY_BOND) != 0
    }
    pub fn set_destiny_bond(&mut self, on: bool) {
        self.set(Self::DESTINY_BOND, u8::from(on));
    }
    /// Commander's `commanding` (reg M-D): a Tatsugiri inside its Dondozo ally. It passes its
    /// turns, every move but Helping Hand misses it, and it cannot leave.
    pub fn commanding(self) -> bool {
        self.get(Self::COMMANDING) != 0
    }
    pub fn set_commanding(&mut self, on: bool) {
        self.set(Self::COMMANDING, u8::from(on));
    }
    /// Commander's `commanded` (the Dondozo), 0 when absent; else what Order Up raises, from
    /// the forme of the Tatsugiri inside (its `source`, kept here as it was when it went in):
    /// [`Lingering::ORDER_UP_ATK`], [`Lingering::ORDER_UP_DEF`] (Droopy) or
    /// [`Lingering::ORDER_UP_SPE`] (Stretchy). It cannot leave.
    pub fn commanded(self) -> u8 {
        self.get(Self::COMMANDED)
    }
    pub fn set_commanded(&mut self, order_up: u8) {
        self.set(Self::COMMANDED, order_up);
    }
    pub const ORDER_UP_ATK: u8 = 1;
    pub const ORDER_UP_DEF: u8 = 2;
    pub const ORDER_UP_SPE: u8 = 3;
}

/// The choice-restricting volatiles, packed into 4 bytes to keep the battle small. Durations
/// count down to 0, which means the volatile is absent; Encore and Disable also hold the move
/// slot they restrict. Also holds Showdown's `lastMove`, which Encore, Disable and Torment read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Locks([u8; 4]);

impl Locks {
    const TAUNT: (u32, u32) = (0, 3);
    const THROAT_CHOP: (u32, u32) = (3, 2);
    const HEAL_BLOCK: (u32, u32) = (5, 2);
    const TORMENT: (u32, u32) = (7, 1);
    const ENCORE: (u32, u32) = (8, 3);
    const ENCORE_SLOT: (u32, u32) = (11, 2);
    const IMPRISON: (u32, u32) = (13, 1);
    const ENCORE_GONE: (u32, u32) = (14, 1);
    const DISABLE: (u32, u32) = (16, 3);
    const DISABLE_SLOT: (u32, u32) = (19, 2);
    const DISABLE_GONE: (u32, u32) = (21, 1);
    const DISABLE_CALLED: (u32, u32) = (22, 1);
    const LAST_MOVE: (u32, u32) = (24, 3);
    const LAST_TARGET: (u32, u32) = (27, 3);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u32::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u32::from(value) < (1 << width));
        let bits = (u32::from_le_bytes(self.0) & !mask) | (u32::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    /// Taunt's `duration`, 0 when absent.
    pub fn taunt(self) -> u8 {
        self.get(Self::TAUNT)
    }
    pub fn set_taunt(&mut self, duration: u8) {
        self.set(Self::TAUNT, duration);
    }
    /// Throat Chop's `duration`, 0 when absent.
    pub fn throat_chop(self) -> u8 {
        self.get(Self::THROAT_CHOP)
    }
    pub fn set_throat_chop(&mut self, duration: u8) {
        self.set(Self::THROAT_CHOP, duration);
    }
    /// Heal Block's `duration`, 0 when absent.
    pub fn heal_block(self) -> u8 {
        self.get(Self::HEAL_BLOCK)
    }
    pub fn set_heal_block(&mut self, duration: u8) {
        self.set(Self::HEAL_BLOCK, duration);
    }
    pub fn torment(self) -> bool {
        self.get(Self::TORMENT) != 0
    }
    pub fn set_torment(&mut self, on: bool) {
        self.set(Self::TORMENT, u8::from(on));
    }
    pub fn imprison(self) -> bool {
        self.get(Self::IMPRISON) != 0
    }
    pub fn set_imprison(&mut self, on: bool) {
        self.set(Self::IMPRISON, u8::from(on));
    }
    /// Encore's `duration`, 0 when absent.
    pub fn encore(self) -> u8 {
        self.get(Self::ENCORE)
    }
    /// The move slot Encore locks the Pokémon into.
    pub fn encore_slot(self) -> u8 {
        self.get(Self::ENCORE_SLOT)
    }
    pub fn set_encore(&mut self, duration: u8, slot: u8) {
        self.set(Self::ENCORE, duration);
        self.set(Self::ENCORE_SLOT, slot);
        self.set(Self::ENCORE_GONE, 0);
    }
    /// The encored move is no longer one of the Pokémon's (Transform): Encore restricts
    /// nothing, and ends at the end of the turn.
    pub fn encore_gone(self) -> bool {
        self.get(Self::ENCORE_GONE) != 0
    }
    /// Moves the encored move to another slot, or marks it gone (`None`).
    pub fn move_encore(&mut self, slot: Option<u8>) {
        self.set(Self::ENCORE_SLOT, slot.unwrap_or(0));
        self.set(Self::ENCORE_GONE, u8::from(slot.is_none()));
    }
    pub fn set_encore_duration(&mut self, duration: u8) {
        self.set(Self::ENCORE, duration);
    }
    /// Disable's `duration`, 0 when absent.
    pub fn disable(self) -> u8 {
        self.get(Self::DISABLE)
    }
    /// The move slot Disable blocks.
    pub fn disable_slot(self) -> u8 {
        self.get(Self::DISABLE_SLOT)
    }
    pub fn set_disable(&mut self, duration: u8, slot: u8) {
        self.set(Self::DISABLE, duration);
        self.set(Self::DISABLE_SLOT, slot);
        self.set(Self::DISABLE_GONE, 0);
        self.set(Self::DISABLE_CALLED, 0);
    }
    /// The disabled move is the one a calling move used (`ActiveState::called_move`), which the
    /// Pokémon does not know: it is stopped when it goes on (a rampage, a charged attack).
    pub fn disable_called(self) -> bool {
        self.get(Self::DISABLE_CALLED) != 0
    }
    pub fn set_disable_called(&mut self) {
        self.set(Self::DISABLE_SLOT, 0);
        self.set(Self::DISABLE_GONE, 0);
        self.set(Self::DISABLE_CALLED, 1);
    }
    /// The disabled move is no longer one of the Pokémon's (Transform): Disable restricts
    /// nothing until it runs out.
    pub fn disable_gone(self) -> bool {
        self.get(Self::DISABLE_GONE) != 0
    }
    /// Moves the disabled move to another slot, or marks it gone (`None`).
    pub fn move_disable(&mut self, slot: Option<u8>) {
        self.set(Self::DISABLE_SLOT, slot.unwrap_or(0));
        self.set(Self::DISABLE_GONE, u8::from(slot.is_none()));
        self.set(Self::DISABLE_CALLED, 0);
    }
    pub fn set_disable_duration(&mut self, duration: u8) {
        self.set(Self::DISABLE, duration);
    }
    /// Showdown's `lastMove` as a move slot (`turn::STRUGGLE` for Struggle), if any.
    pub fn last_move(self) -> Option<u8> {
        self.get(Self::LAST_MOVE).checked_sub(1)
    }
    pub fn set_last_move(&mut self, slot: u8) {
        self.set(Self::LAST_MOVE, slot + 1);
    }
    /// No last move, nor its target ([`Battle::forget`]).
    pub fn clear_last_move(&mut self) {
        self.set(Self::LAST_MOVE, 0);
        self.set(Self::LAST_TARGET, 0);
    }
    /// Showdown's `lastMoveTargetLoc`.
    pub fn last_move_target(self) -> i8 {
        self.get(Self::LAST_TARGET) as i8 - 2
    }
    pub fn set_last_move_target(&mut self, loc: i8) {
        self.set(Self::LAST_TARGET, (loc + 2) as u8);
    }
}

/// A getter and a setter for each named bit of an integer `flags` field.
macro_rules! flag_bits {
    ($($(#[$doc:meta])* $bit:literal $get:ident $set:ident;)*) => {
        $(
            $(#[$doc])*
            pub fn $get(&self) -> bool {
                self.flags & (1 << $bit) != 0
            }
            pub fn $set(&mut self, on: bool) {
                if on {
                    self.flags |= 1 << $bit;
                } else {
                    self.flags &= !(1 << $bit);
                }
            }
        )*
    };
}

impl Volatiles {
    flag_bits! {
        /// `glaiverush`: after Glaive Rush, until the Pokémon's next move, moves at it always
        /// hit and deal double damage.
        0 glaive_rush set_glaive_rush;
        /// `noretreat`: after No Retreat, the Pokémon cannot switch out (unless a Ghost type).
        1 no_retreat set_no_retreat;
        /// `powertrick`: Power Trick has swapped the Pokémon's Attack and Defense.
        2 power_trick set_power_trick;
        /// `smackdown`: Smack Down has grounded the Pokémon.
        3 smack_down set_smack_down;
        /// `gastroacid`: the Pokémon's ability is suppressed.
        4 gastro_acid set_gastro_acid;
        /// Unburden's `unburden`: added when the Pokémon uses or loses its item; doubles its
        /// Speed while it holds none (see [`crate::battle::Ability::Unburden`]).
        5 unburden set_unburden;
        /// Flash Fire's `flashfire`: after its holder took a Fire move, its Fire moves get 1.5x
        /// Attack or Special Attack (while it has Flash Fire or is a Mega forme). Passed by Baton
        /// Pass (the champions mod's has no `noCopy`).
        6 flash_fire set_flash_fire;
        /// Focus Punch's `lostFocus`: a damaging move hit the Pokémon while it focused (state
        /// of Focus Punch's volatile, not a volatile: [`Volatiles::present`] leaves it out).
        7 lost_focus set_lost_focus;
    }
    /// The flags that are volatiles of their own (all but `lost_focus`).
    const FLAG_VOLATILES: u8 = 0x7f;

    /// The `stall` counter after consecutive Protects, as a power of 3 (1 to 6, for 3 to 729);
    /// 0 when absent. The next Protect succeeds 1 time in `3^stall_power`.
    pub fn stall_power(&self) -> u8 {
        self.stall & 7
    }
    pub fn set_stall_power(&mut self, power: u8) {
        debug_assert!(power < 8);
        self.stall = self.stall & !7 | power;
    }
    /// `stall`'s `duration`.
    pub fn stall_duration(&self) -> u8 {
        self.stall >> 3
    }
    pub fn set_stall_duration(&mut self, duration: u8) {
        debug_assert!(duration < 32);
        self.stall = self.stall & 7 | duration << 3;
    }

    /// No volatiles (the `Default`, usable in constants).
    pub const EMPTY: Volatiles = Volatiles {
        one_turn: OneTurn(0),
        confusion: 0,
        must_recharge: 0,
        stall: 0,
        ally_switch_power: 0,
        ally_switch_duration: 0,
        counter_slot: 0,
        counter_damage: 0,
        flags: 0,
        helping_hand_restarts: 0,
        substitute: 0,
        locks: Locks([0; 4]),
        lingering: Lingering([0; 4]),
        traps: Traps([0; 2]),
        assorted: Assorted([0; 4]),
        charging: Charging([0; 2]),
        rampage: Rampage([0; 2]),
        order: VolatileOrder([0; 12]),
    };

    /// The volatiles present, a bit per [`VOLATILE_IDS`] code (`trapper` lives on the trapping
    /// Pokémon's side: see [`crate::battle::Battle`]'s `volatile_mask`).
    pub fn present(&self) -> u128 {
        // Most of the time a Pokémon has none: every bit a field's test reads, gathered, and one
        // comparison instead of the tests. The bits no test reads (the last move kept in
        // `locks`, Illusion's and Trace's in `assorted`, `order`, the counter and duration
        // fields) are left out, so a Pokémon that has moved still takes the shortcut.
        if self.unread_cleared() == 0 {
            return 0;
        }
        self.present_by_field()
    }

    /// Locks' bits that hold volatiles: the last move and its target (bits 24 and up) are not
    /// volatiles.
    const LOCKS: u32 = (1 << 24) - 1;
    /// Assorted's bits that hold volatiles: Fling's, Illusion's and Trace's bits (29 and up) are
    /// read elsewhere.
    const ASSORTED: u32 = (1 << 29) - 1;

    /// Every bit [`Volatiles::present_by_field`] reads, ORed together (0 when it would find
    /// no volatile).
    fn unread_cleared(&self) -> u32 {
        use Volatiles as V;
        u32::from(self.one_turn.0)
            | u32::from(
                self.confusion | self.must_recharge | self.stall_power() | self.ally_switch_power,
            )
            | u32::from(self.flags & Self::FLAG_VOLATILES)
            | u32::from(self.substitute)
            | u32::from_le_bytes(self.locks.0) & V::LOCKS
            | u32::from_le_bytes(self.lingering.0)
            | u32::from_le_bytes(self.assorted.0) & V::ASSORTED
            | u32::from(u16::from_le_bytes(self.traps.0))
            | u32::from(u16::from_le_bytes(self.charging.0))
            | u32::from(u16::from_le_bytes(self.rampage.0))
    }

    /// [`Volatiles::present`] tested field by field (it never reads `order`).
    fn present_by_field(&self) -> u128 {
        // OneTurn::ALL's i-th volatile is bit i, as its code is.
        let mut mask = u128::from(self.one_turn.0);
        let (l, g, a, t) = (self.locks, self.lingering, self.assorted, self.traps);
        // The i-th of FIELD_VOLATILES (a constant shift each, no loop).
        let mut bit = |i: usize, present: bool| mask |= u128::from(present) << field_code(i);
        bit(2, self.must_recharge > 0); // mustrecharge
        bit(3, self.stall_power() > 0); // stall
        bit(4, self.ally_switch_power > 0); // allyswitch
        bit(5, self.glaive_rush()); // glaiverush
        bit(6, self.no_retreat()); // noretreat
        bit(7, self.power_trick()); // powertrick
        bit(8, self.smack_down()); // smackdown
        bit(9, self.gastro_acid()); // gastroacid
        bit(10, self.unburden()); // unburden
        bit(11, self.flash_fire()); // flashfire
        bit(12, self.substitute > 0); // substitute
        bit(15, self.confusion > 0); // confusion
        // The packed fields, each skipped whole when clear (a clear field has none).
        if u16::from_le_bytes(self.charging.0) != 0 {
            bit(0, self.charging.two_turn() > 0); // twoturnmove
            bit(1, self.charging.slot().is_some()); // chargemove
        }
        if u16::from_le_bytes(self.rampage.0) != 0 {
            bit(13, self.rampage.locked() > 0); // lockedmove
            bit(14, self.rampage.uproar() > 0); // uproar
        }
        if u32::from_le_bytes(l.0) & Self::LOCKS != 0 {
            bit(16, l.taunt() > 0); // taunt
            bit(17, l.encore() > 0); // encore
            bit(18, l.disable() > 0); // disable
            bit(19, l.throat_chop() > 0); // throatchop
            bit(20, l.heal_block() > 0); // healblock
            bit(21, l.torment()); // torment
            bit(22, l.imprison()); // imprison
        }
        if g.0 != [0; 4] {
            bit(23, g.leech_seed() != 0); // leechseed
            bit(24, g.salt_cure()); // saltcure
            bit(25, g.aqua_ring()); // aquaring
            bit(26, g.ingrain()); // ingrain
            bit(27, g.curse()); // curse
            bit(28, g.destiny_bond()); // destinybond
            bit(42, g.syrup_bomb() > 0); // syrupbomb
            bit(43, g.yawn() > 0); // yawn
            bit(44, g.perish_song() > 0); // perishsong
            bit(46, g.commanding()); // commanding
            bit(47, g.commanded() != 0); // commanded
        }
        if u32::from_le_bytes(a.0) & Self::ASSORTED != 0 {
            bit(29, a.focus_energy()); // focusenergy
            bit(30, a.dragon_cheer() > 0); // dragoncheer
            bit(31, a.charge()); // charge
            bit(32, a.minimize()); // minimize
            bit(33, a.attract() != 0); // attract
            bit(34, a.choice_lock().is_some()); // choicelock
            bit(35, a.stockpile().0 > 0); // stockpile
            bit(36, a.lock_on().0 > 0); // lockon
            bit(37, a.magnet_rise() > 0); // magnetrise
            bit(38, a.electrify()); // electrify
            bit(45, a.metronome()); // metronome
        }
        if t.0 != [0; 2] {
            bit(39, t.trapped_by() != 0); // trapped
            bit(40, t.octolock() != 0); // octolock
            bit(41, t.bind() > 0); // partiallytrapped
        }
        mask
    }

    fn dump(&self) -> BTreeMap<String, BTreeMap<String, i32>> {
        let mut out = BTreeMap::new();
        for (volatile, id) in OneTurn::ALL {
            if self.one_turn.has(volatile) {
                let mut fields: BTreeMap<String, i32> = [("duration".to_string(), 1)].into();
                if matches!(volatile, OneTurn::COUNTER | OneTurn::MIRROR_COAT) {
                    fields.insert("damage".into(), i32::from(self.counter_damage));
                }
                out.insert(id.into(), fields);
            }
        }
        if self.must_recharge > 0 {
            out.insert(
                "mustrecharge".into(),
                [("duration".to_string(), i32::from(self.must_recharge))].into(),
            );
        }
        if self.stall_power() > 0 {
            out.insert(
                "stall".into(),
                [
                    (
                        "counter".to_string(),
                        3i32.pow(u32::from(self.stall_power())),
                    ),
                    ("duration".to_string(), i32::from(self.stall_duration())),
                ]
                .into(),
            );
        }
        if self.ally_switch_power > 0 {
            out.insert(
                "allyswitch".into(),
                [
                    (
                        "counter".to_string(),
                        3i32.pow(u32::from(self.ally_switch_power)),
                    ),
                    ("duration".to_string(), i32::from(self.ally_switch_duration)),
                ]
                .into(),
            );
        }
        for (present, id) in [
            (self.glaive_rush(), "glaiverush"),
            (self.no_retreat(), "noretreat"),
            (self.power_trick(), "powertrick"),
            (self.smack_down(), "smackdown"),
            (self.gastro_acid(), "gastroacid"),
            (self.unburden(), "unburden"),
            (self.flash_fire(), "flashfire"),
        ] {
            if present {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        if self.substitute > 0 {
            // A fractional `hp` is not dumped.
            let fields = if self.substitute.is_multiple_of(2) {
                [("hp".to_string(), i32::from(self.substitute / 2))].into()
            } else {
                BTreeMap::new()
            };
            out.insert("substitute".into(), fields);
        }
        if self.rampage.locked() > 0 {
            out.insert(
                "lockedmove".into(),
                [
                    ("duration".to_string(), i32::from(self.rampage.locked())),
                    (
                        "trueDuration".to_string(),
                        i32::from(self.rampage.true_duration()),
                    ),
                ]
                .into(),
            );
        }
        if self.rampage.uproar() > 0 {
            out.insert(
                "uproar".into(),
                [("duration".to_string(), i32::from(self.rampage.uproar()))].into(),
            );
        }
        if self.confusion > 0 {
            out.insert(
                "confusion".into(),
                [("time".to_string(), i32::from(self.confusion))].into(),
            );
        }
        let l = self.locks;
        for (id, duration) in [
            ("taunt", l.taunt()),
            ("encore", l.encore()),
            ("disable", l.disable()),
            ("throatchop", l.throat_chop()),
            ("healblock", l.heal_block()),
        ] {
            if duration > 0 {
                out.insert(
                    id.into(),
                    [("duration".to_string(), i32::from(duration))].into(),
                );
            }
        }
        for (id, present) in [("torment", l.torment()), ("imprison", l.imprison())] {
            if present {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        let g = self.lingering;
        for (id, present) in [
            ("leechseed", g.leech_seed() != 0),
            ("saltcure", g.salt_cure()),
            ("aquaring", g.aqua_ring()),
            ("ingrain", g.ingrain()),
            ("curse", g.curse()),
            ("destinybond", g.destiny_bond()),
            ("commanding", g.commanding()),
            ("commanded", g.commanded() != 0),
        ] {
            if present {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        let a = self.assorted;
        for (id, present) in [
            ("focusenergy", a.focus_energy()),
            ("dragoncheer", a.dragon_cheer() > 0),
            ("charge", a.charge()),
            ("minimize", a.minimize()),
            ("attract", a.attract() != 0),
            ("choicelock", a.choice_lock().is_some()),
        ] {
            if present {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        let (layers, def, spd) = a.stockpile();
        if layers > 0 {
            out.insert(
                "stockpile".into(),
                [
                    ("layers".to_string(), i32::from(layers)),
                    ("def".to_string(), -i32::from(def)),
                    ("spd".to_string(), -i32::from(spd)),
                ]
                .into(),
            );
        }
        for (id, duration) in [
            ("lockon", a.lock_on().0),
            ("magnetrise", a.magnet_rise()),
            ("electrify", u8::from(a.electrify())),
        ] {
            if duration > 0 {
                out.insert(
                    id.into(),
                    [("duration".to_string(), i32::from(duration))].into(),
                );
            }
        }
        let t = self.traps;
        for (id, present) in [
            ("trapped", t.trapped_by() != 0),
            ("octolock", t.octolock() != 0),
        ] {
            if present {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        if t.bind() > 0 {
            out.insert(
                "partiallytrapped".into(),
                [
                    ("duration".to_string(), i32::from(t.bind())),
                    (
                        "boundDivisor".to_string(),
                        if t.bind_banded() { 6 } else { 8 },
                    ),
                ]
                .into(),
            );
        }
        for (id, duration) in [
            ("syrupbomb", g.syrup_bomb()),
            ("yawn", g.yawn()),
            ("perishsong", g.perish_song()),
        ] {
            if duration > 0 {
                out.insert(
                    id.into(),
                    [("duration".to_string(), i32::from(duration))].into(),
                );
            }
        }
        out
    }
}

/// What a Pokémon is for the whole battle: fixed at setup, so kept out of the copied state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PokemonSheet {
    pub species: SpeciesId,
    pub nature: NatureId,
    pub level: u8,
    /// Stored stats; `stats[HP]` is max HP.
    pub stats: StatArray,
    pub moves: [Option<MoveId>; 4],
    pub max_pp: [u8; 4],
    /// The set's stat points, for the stats of another species (Transform).
    pub stat_points: [u8; 6],
    /// The base ability (`baseAbility`), which every switch-in starts with.
    pub ability: Ability,
    /// The forme the Pokémon can Mega Evolve into (`canMegaEvo`, fixed when the battle starts:
    /// the set's species holding its Mega Stone).
    pub mega: Option<MegaForme>,
}

/// A Mega forme: once a Pokémon Mega Evolves, it is this for the rest of the battle (its
/// `baseSpecies`, stored stats and `baseAbility`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MegaForme {
    pub species: SpeciesId,
    pub stats: StatArray,
    pub ability: Ability,
}

impl PokemonSheet {
    /// The stored stats of the forme the Pokémon is in (Mega Evolved or not).
    pub fn forme_stats(&self, mega: bool) -> &StatArray {
        match self.mega {
            Some(ref forme) if mega => &forme.stats,
            _ => &self.stats,
        }
    }

    /// The base ability (`baseAbility`) of the forme the Pokémon is in.
    pub fn forme_ability(&self, mega: bool) -> Ability {
        match self.mega {
            Some(forme) if mega => forme.ability,
            _ => self.ability,
        }
    }

    /// `Pokemon.hasMove`: whether one of the move slots holds the move (PP and disabling aside).
    pub fn knows_move(&self, id: &str) -> bool {
        let dex = Dex::get();
        self.moves
            .iter()
            .flatten()
            .any(|&m| dex.move_data(m).id == id)
    }
}

/// Both teams' sheets, by side and team index (entries past a side's team size are padding).
/// Shared by every copy of a battle, and interned so that equal teams share one allocation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TeamSheet {
    pub sides: [[PokemonSheet; MAX_TEAM]; 2],
    /// Some Pokémon here has Unaware, as its own ability or its Mega forme's (set by
    /// `TeamSheet::intern`). Without one no active Pokémon can ever hold it (Trace, Role Play,
    /// Skill Swap, Entrainment and Imposter only pass on abilities already in the battle), so
    /// Unaware's handlers are never gathered.
    pub unaware: bool,
}

/// A fast non-cryptographic hasher (rustc's FxHash) for `TeamSheet::intern`'s set: a sheet
/// hashes some 150 small fields, and SipHash made it a visible part of a battle's setup.
#[derive(Default)]
struct FxHasher(u64);

impl FxHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

impl std::hash::Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.add(u64::from_le_bytes(word));
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }
    fn write_u16(&mut self, n: u16) {
        self.add(u64::from(n));
    }
    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

impl TeamSheet {
    pub(crate) fn intern(mut sheet: TeamSheet) -> &'static TeamSheet {
        sheet.unaware = sheet.sides.iter().flatten().any(|p| {
            p.ability == Ability::Unaware || p.mega.is_some_and(|m| m.ability == Ability::Unaware)
        });
        type Sheets = HashSet<&'static TeamSheet, std::hash::BuildHasherDefault<FxHasher>>;
        static SHEETS: OnceLock<Mutex<Sheets>> = OnceLock::new();
        let mut sheets = SHEETS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(&shared) = sheets.get(&sheet) {
            return shared;
        }
        let shared: &'static TeamSheet = Box::leak(Box::new(sheet));
        sheets.insert(shared);
        shared
    }
}

pub use crate::dex::BOOST_NAMES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// A Pokémon's state that changes during the battle; what it is lives in its [`PokemonSheet`].
pub struct Pokemon {
    pub hp: u16,
    /// A copy of the sheet's max HP, which so much code needs.
    max_hp: u16,
    /// The gender (2 bits), `syrupTriggered` (1 bit), `timesAttacked` (4 bits, saturating) and
    /// `bondTriggered` (bit 7), see the accessors.
    gender_attacked: u8,
    pub status: Status,
    /// Sleep and freeze: turns left (`statusState.time`) and the starting count (`startTime`).
    pub status_time: u8,
    pub status_start: u8,
    /// Toxic's damage multiplier stage (`statusState.stage`, at most 15; low 4 bits), whether
    /// Disguise has busted (bit 6: the permanent Mimikyu-Busted forme) and `ateBerry` (bit 7),
    /// see the accessors.
    toxic_berry: u8,
    /// Bit flags, see the `FLAG_*` constants and the accessors.
    flags: u8,
    /// PP left in each move slot.
    pub pp: [u8; 4],
    /// The held item: 0 for none, else the dex index plus 1 (see [`Pokemon::item`]).
    item: u8,
    /// `lastItem`, the item it last used up (a Gem, a flung item), for Recycle; same coding.
    last_item: u8,
}

impl Pokemon {
    /// Set when the faint is processed, not when HP reaches 0 (Showdown's `fainted`).
    const FLAG_FAINTED: u8 = 1;
    /// HP reached 0 and the faint is waiting in the faint queue.
    const FLAG_FAINT_QUEUED: u8 = 2;
    /// Must be replaced at the next switch request.
    const FLAG_SWITCH: u8 = 4;
    /// Showdown's `skipBeforeSwitchOutEventFlag`: set when a switch request is made for this
    /// Pokémon while it still has HP (U-turn), so switching it out skips that event.
    const FLAG_SKIP_SWITCH_OUT: u8 = 8;
    /// Dragged out by Roar or Dragon Tail at the end of the current action.
    const FLAG_FORCE_SWITCH: u8 = 16;
    /// Revived by Revival Blessing while still in its position: not active (Showdown's
    /// `isActive`) until it switches back in, so it cannot be healed, damaged or boosted.
    const FLAG_REVIVED_IN_PLACE: u8 = 32;
    /// The switch flag came from Baton Pass (`switchFlag` 'batonpass', whose selfSwitch is
    /// 'copyvolatile'): the replacement takes over its stat stages and most volatiles.
    const FLAG_BATON_PASS: u8 = 64;
    /// The switch flag came from Shed Tail (selfSwitch 'shedtail'): the replacement takes over
    /// its Substitute.
    const FLAG_SHED_TAIL: u8 = 128;

    fn flag(&self, f: u8) -> bool {
        self.flags & f != 0
    }

    fn set_flag(&mut self, f: u8, on: bool) {
        if on {
            self.flags |= f;
        } else {
            self.flags &= !f;
        }
    }

    pub fn fainted(&self) -> bool {
        self.flag(Self::FLAG_FAINTED)
    }
    pub fn set_fainted(&mut self, on: bool) {
        self.set_flag(Self::FLAG_FAINTED, on);
    }
    pub fn faint_queued(&self) -> bool {
        self.flag(Self::FLAG_FAINT_QUEUED)
    }
    pub fn set_faint_queued(&mut self, on: bool) {
        self.set_flag(Self::FLAG_FAINT_QUEUED, on);
    }
    pub fn switch_flag(&self) -> bool {
        self.flag(Self::FLAG_SWITCH)
    }
    /// Clearing the switch flag also clears where it came from (Baton Pass, Shed Tail).
    pub fn set_switch_flag(&mut self, on: bool) {
        self.set_flag(Self::FLAG_SWITCH, on);
        if !on {
            self.set_flag(Self::FLAG_BATON_PASS, false);
            self.set_flag(Self::FLAG_SHED_TAIL, false);
        }
    }
    pub fn shed_tail_flag(&self) -> bool {
        self.flag(Self::FLAG_SHED_TAIL)
    }
    pub fn set_shed_tail_flag(&mut self, on: bool) {
        self.set_flag(Self::FLAG_SHED_TAIL, on);
    }
    pub fn skip_switch_out_event(&self) -> bool {
        self.flag(Self::FLAG_SKIP_SWITCH_OUT)
    }
    pub fn set_skip_switch_out_event(&mut self, on: bool) {
        self.set_flag(Self::FLAG_SKIP_SWITCH_OUT, on);
    }
    pub fn force_switch_flag(&self) -> bool {
        self.flag(Self::FLAG_FORCE_SWITCH)
    }
    pub fn set_force_switch_flag(&mut self, on: bool) {
        self.set_flag(Self::FLAG_FORCE_SWITCH, on);
    }
    pub fn revived_in_place(&self) -> bool {
        self.flag(Self::FLAG_REVIVED_IN_PLACE)
    }
    pub fn set_revived_in_place(&mut self, on: bool) {
        self.set_flag(Self::FLAG_REVIVED_IN_PLACE, on);
    }
    pub fn baton_pass_flag(&self) -> bool {
        self.flag(Self::FLAG_BATON_PASS)
    }
    pub fn set_baton_pass_flag(&mut self, on: bool) {
        self.set_flag(Self::FLAG_BATON_PASS, on);
    }

    /// The held item, whether or not anything is suppressing it.
    pub fn item(&self) -> Option<ItemId> {
        Self::decode_item(self.item)
    }
    pub fn set_item(&mut self, item: Option<ItemId>) {
        self.item = Self::encode_item(item);
    }
    /// `lastItem`: the item it last used up.
    pub fn last_item(&self) -> Option<ItemId> {
        Self::decode_item(self.last_item)
    }
    pub fn set_last_item(&mut self, item: Option<ItemId>) {
        self.last_item = Self::encode_item(item);
    }
    fn decode_item(code: u8) -> Option<ItemId> {
        code.checked_sub(1).map(|i| ItemId::new(u16::from(i)))
    }
    fn encode_item(item: Option<ItemId>) -> u8 {
        item.map_or(0, |i| u8::try_from(i.index() + 1).expect("under 255 items"))
    }

    pub fn gender(&self) -> Gender {
        [Gender::Male, Gender::Female, Gender::Genderless][usize::from(self.gender_attacked & 3)]
    }
    fn set_gender(&mut self, gender: Gender) {
        self.gender_attacked = (self.gender_attacked & !3) | gender as u8;
    }
    /// Toxic's damage multiplier stage (`statusState.stage`).
    pub fn toxic_stage(&self) -> u8 {
        self.toxic_berry & 0x0f
    }
    pub fn set_toxic_stage(&mut self, stage: u8) {
        debug_assert!(stage <= 15);
        self.toxic_berry = (self.toxic_berry & 0xf0) | stage;
    }
    /// A permanent forme change: Disguise has busted (Mimikyu-Busted) or Zero to Hero has
    /// struck (Palafin-Hero), for the rest of the battle (see [`Pokemon::base_species`]).
    pub fn forme_changed(&self) -> bool {
        self.toxic_berry & 0x40 != 0
    }
    pub fn set_forme_changed(&mut self) {
        self.toxic_berry |= 0x40;
    }
    /// The Pokémon has Mega Evolved: it stays in its Mega forme for the rest of the battle.
    pub fn mega_evolved(&self) -> bool {
        self.toxic_berry & 0x20 != 0
    }
    pub fn set_mega_evolved(&mut self) {
        self.toxic_berry |= 0x20;
    }
    /// The Pokémon Mega Evolved while disguised by Illusion: Showdown's `illusion` belongs to
    /// the Pokémon, and with Illusion gone nothing ends it, so the disguise stays through
    /// switches until the Pokémon faints.
    pub fn kept_illusion(&self) -> bool {
        self.toxic_berry & 0x10 != 0
    }
    pub fn set_kept_illusion(&mut self, on: bool) {
        if on {
            self.toxic_berry |= 0x10;
        } else {
            self.toxic_berry &= !0x10;
        }
    }
    /// `ateBerry`: the Pokémon has eaten a berry this battle (for Belch).
    pub fn ate_berry(&self) -> bool {
        self.toxic_berry & 0x80 != 0
    }
    pub fn set_ate_berry(&mut self) {
        self.toxic_berry |= 0x80;
    }
    /// `syrupTriggered`: Supersweet Syrup has acted once this battle.
    pub fn syrup_triggered(&self) -> bool {
        self.gender_attacked & 4 != 0
    }
    pub fn set_syrup_triggered(&mut self) {
        self.gender_attacked |= 4;
    }
    /// `timesAttacked`: hits taken from other Pokémon's damaging moves (saturating at 15, far
    /// past what Rage Fist counts). Champions resets it in `clearVolatile` (switching out,
    /// fainting), but the hit that knocks a Pokémon out is counted after that, so a revived
    /// Pokémon comes back with it.
    pub fn times_attacked(&self) -> u8 {
        (self.gender_attacked >> 3) & 15
    }
    pub fn set_times_attacked(&mut self, times: u8) {
        self.gender_attacked = (self.gender_attacked & 0x87) | (times.min(15) << 3);
    }
    /// `bondTriggered`: Battle Bond has boosted it this battle.
    pub fn bond_triggered(&self) -> bool {
        self.gender_attacked & 0x80 != 0
    }
    pub fn set_bond_triggered(&mut self) {
        self.gender_attacked |= 0x80;
    }
}

impl Pokemon {
    fn from_set(
        dex: &Dex,
        set: &PokemonSet,
        rng: &mut Rng,
    ) -> Result<(PokemonSheet, Pokemon), SetupError> {
        let err = |m: String| Err(SetupError(format!("{}: {m}", set.species)));
        let Some(species) = dex.species_id(&set.species) else {
            return err("unknown species".into());
        };
        // The Pokemon constructor: the set's gender, else the species' only one, else random.
        let gender = set
            .gender
            .as_deref()
            .and_then(Gender::from_letter)
            .or(dex.species(species).gender)
            .unwrap_or_else(|| [Gender::Male, Gender::Female][rng.sample(2)]);
        let Some(nature) = dex.nature_id(&set.nature) else {
            return err(format!("unknown nature {}", set.nature));
        };
        let ability = match crate::dex::with_id(&set.ability, |id| match id {
            "" | "noability" => Some(Ability::NoAbility),
            id => Ability::from_id(id).filter(|&a| is_supported_ability(a)),
        }) {
            Some(ability) => ability,
            None => return err(format!("ability {} is not implemented yet", set.ability)),
        };
        let item = match set.item.as_deref().filter(|i| !i.is_empty()) {
            None => None,
            Some(name) => match dex.item_id(name) {
                None => return err(format!("unknown item {name}")),
                Some(id) if !is_supported_item(dex.item(id)) => {
                    return err(format!("item {name} is not implemented yet"));
                }
                Some(id) => Some(id),
            },
        };
        if set.moves.is_empty() || set.moves.len() > 4 {
            return err(format!("{} moves; expected 1 to 4", set.moves.len()));
        }
        let mut moves = [None; 4];
        let mut max_pp = [0; 4];
        for (i, name) in set.moves.iter().enumerate() {
            let Some(id) = dex.move_id(name) else {
                return err(format!("unknown move {name}"));
            };
            let data = dex.move_data(id);
            if !crate::support::is_supported_id(id)
                && let Some(reason) = unsupported_reason(data)
            {
                return err(format!("move {name}: {reason}"));
            }
            moves[i] = Some(id);
            max_pp[i] = calc::champions_max_pp(data.pp, data.no_pp_boosts);
        }
        let stats = calc::champions_stats(
            dex.species(species).base_stats,
            set.stat_points.to_array(),
            dex.nature(nature),
        );
        // canMegaEvo (Champions): the item's Mega Stone forme for the set's species.
        let mega = item
            .and_then(|id| dex.item(id).mega_stone.get(&dex.species(species).name))
            .map(|name| {
                let forme = dex.species(dex.species_id(name).expect("Mega formes are in the dex"));
                let ability = Ability::from_id(&crate::dex::to_id(&forme.abilities["0"]))
                    .filter(|&a| is_supported_ability(a))
                    .expect("a supported Mega Stone's forme has a supported ability");
                MegaForme {
                    species: dex.species_id(name).expect("Mega formes are in the dex"),
                    stats: calc::champions_stats(
                        forme.base_stats,
                        set.stat_points.to_array(),
                        dex.nature(nature),
                    ),
                    ability,
                }
            });
        let sheet = PokemonSheet {
            species,
            nature,
            // The driver's `set.level || 50`: a level of 0 is the default, 50. Taken
            // as 0, it gave level-based damage (Seismic Toss, the damage formula) Showdown's
            // battle never deals.
            level: if set.level == 0 { 50 } else { set.level },
            stats,
            moves,
            max_pp,
            stat_points: set.stat_points.to_array(),
            ability,
            mega,
        };
        let mut mon = Pokemon {
            hp: stats[stat::HP],
            max_hp: stats[stat::HP],
            gender_attacked: 0,
            status: Status::None,
            status_time: 0,
            status_start: 0,
            toxic_berry: 0,
            flags: 0,
            pp: max_pp,
            item: 0,
            last_item: 0,
        };
        mon.set_gender(gender);
        mon.set_item(item);
        Ok((sheet, mon))
    }

    /// The part of `clearVolatile` that stays with the Pokémon: switching out clears the switch
    /// flags (`includeSwitchFlags`); fainting keeps them. The rest is its slot's
    /// [`ActiveState`], reset by [`ActiveState::fresh`].
    pub fn clear_switch_flags(&mut self) {
        self.set_switch_flag(false);
        self.set_force_switch_flag(false);
    }

    pub fn max_hp(&self) -> u16 {
        self.max_hp
    }

    /// Sets the copy of the sheet's max HP (after [`Battle::with_spreads`] changes the sheet).
    pub(crate) fn set_max_hp(&mut self, max_hp: u16) {
        self.max_hp = max_hp;
    }

    /// The species the Pokémon is when not transformed (`baseSpecies`): its sheet's, its Mega
    /// forme once it has Mega Evolved, or after a permanent forme change Mimikyu-Busted (from
    /// Mimikyu) or Palafin-Hero (from Palafin).
    pub fn base_species(&self, sheet: &PokemonSheet) -> SpeciesId {
        if let Some(mega) = sheet.mega.filter(|_| self.mega_evolved()) {
            mega.species
        } else if self.forme_changed() {
            static FORMES: OnceLock<[(SpeciesId, SpeciesId); 2]> = OnceLock::new();
            let formes = FORMES.get_or_init(|| {
                let dex = Dex::get();
                let id = |name: &str| dex.species_id(name).expect("in the dex");
                [
                    (id("mimikyu"), id("mimikyubusted")),
                    (id("palafin"), id("palafinhero")),
                ]
            });
            formes
                .iter()
                .find(|&&(from, _)| from == sheet.species)
                .map_or(sheet.species, |&(_, to)| to)
        } else {
            sheet.species
        }
    }

    /// `state` is the slot's state if the Pokémon is active (a benched one has none to show).
    fn dump(
        &self,
        dex: &Dex,
        sheet: &PokemonSheet,
        state: &ActiveState,
        can_mega_evo: bool,
    ) -> PokemonDump {
        // A transformed Pokémon shows its new species and moves.
        let transform = state.transform;
        let species = transform
            .species
            .or(state.forme)
            .unwrap_or(self.base_species(sheet));
        let (moves, pp) = if transform.species.is_some() {
            (transform.moves, transform.pp)
        } else {
            (sheet.moves, self.pp)
        };
        PokemonDump {
            species: dex.species(species).id.clone(),
            hp: self.hp,
            max_hp: self.max_hp(),
            status: self.status.showdown_id().map(String::from),
            status_state: match self.status {
                Status::Sleep | Status::Freeze => [
                    ("time".to_string(), i32::from(self.status_time)),
                    ("startTime".to_string(), i32::from(self.status_start)),
                ]
                .into(),
                Status::Toxic => [("stage".to_string(), i32::from(self.toxic_stage()))].into(),
                _ => Default::default(),
            },
            // Filled in by Battle::dump, which knows about `trapper`.
            volatile_order: Vec::new(),
            boosts: BOOST_NAMES
                .iter()
                .zip(state.boosts)
                .filter(|(_, stage)| *stage != 0)
                .map(|(name, stage)| (name.to_string(), stage))
                .collect(),
            volatiles: {
                let mut volatiles = state.volatiles.dump();
                if state.volatiles.assorted.metronome() {
                    volatiles.insert(
                        "metronome".into(),
                        [(
                            "numConsecutive".to_string(),
                            i32::from(state.metronome.count),
                        )]
                        .into(),
                    );
                }
                let charging = state.volatiles.charging;
                if charging.two_turn() > 0 {
                    volatiles.insert(
                        "twoturnmove".into(),
                        [("duration".to_string(), i32::from(charging.two_turn()))].into(),
                    );
                }
                if let Some(slot) = charging.slot()
                    && let Some(id) = moves
                        .get(usize::from(slot))
                        .copied()
                        .flatten()
                        .or(state.called_move)
                {
                    let mut fields: BTreeMap<String, i32> =
                        [("targetLoc".to_string(), i32::from(charging.target()))].into();
                    if charging.duration() > 0 {
                        fields.insert("duration".into(), i32::from(charging.duration()));
                    }
                    volatiles.insert(dex.move_data(id).id.clone(), fields);
                }
                volatiles
            },
            pp: moves
                .iter()
                .zip(pp)
                .filter(|(m, _)| m.is_some())
                .map(|(_, pp)| i16::from(pp))
                .collect(),
            item: self.item().map(|i| dex.item(i).id.clone()),
            ability: state.ability.showdown_id().into(),
            can_mega_evo,
            // Champions has no Terastallization.
            terastallized: None,
            can_terastallize: false,
            modified_stats: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    /// Submitted team, by team index. Only the first `team_size` entries are meaningful.
    pub team: [Pokemon; MAX_TEAM],
    pub team_size: u8,
    /// Team indices brought from team preview, in order; empty (`brought_count == 0`) before it.
    pub brought: [u8; MAX_TEAM],
    pub brought_count: u8,
    /// Team indices that have been active (bit per index): what the opponent has seen of the
    /// brought four. No effect on play.
    pub seen: u8,
    /// Team index in each active slot. Written through [`Side::set_active`] and
    /// [`Side::swap_active`], which keep `slot_by` in step.
    pub active: [Option<u8>; MAX_ACTIVE],
    /// Each team member's active slot, [`NOT_IN_SLOT`] when it has none: `active` read the
    /// other way, so finding a Pokémon's slot (behind every slot-state read) is one load.
    pub slot_by: [u8; MAX_TEAM],
    /// Tailwind's turns remaining, 0 when absent.
    pub tailwind: u8,
    /// Wide Guard and Quick Guard, which last until the end of the turn.
    pub wide_guard: bool,
    pub quick_guard: bool,
    /// Turns remaining for Reflect, Light Screen, Aurora Veil and Safeguard, 0 when absent.
    pub reflect: u8,
    pub light_screen: u8,
    pub aurora_veil: u8,
    pub safeguard: u8,
    /// When each active Pokémon switched in, as a battle-wide count (the order of Showdown's
    /// `abilityState.effectOrder`), which breaks speed ties between redirectors.
    pub switch_order: [u16; MAX_ACTIVE],
    /// When each active Pokémon's ability state was made (`abilityState.effectOrder`, on the
    /// same count): at its switch-in, and again whenever its ability is set (Transform, Skill
    /// Swap and the other ability moves, Trace, Mega Evolution). Equally fast redirectors go by
    /// it.
    pub ability_order: [u16; MAX_ACTIVE],
    /// What the Pokémon in each active slot has gained since switching in.
    pub slots: [ActiveState; MAX_ACTIVE],
    /// `totalFainted`: faints on this side so far (capped at 100), for Last Respects.
    pub total_fainted: u8,
    /// Slot conditions, by active position: they stay with the position, not the Pokémon.
    pub slot_conditions: [SlotConditions; MAX_ACTIVE],
    /// Entry hazards set on this side.
    pub hazards: Hazards,
    /// A Pokémon on this side has Mega Evolved (runMegaEvo clears `canMegaEvo` for the whole
    /// team: one Mega Evolution per battle).
    pub mega_used: bool,
}

/// An entry hazard (a side condition with a `SwitchIn` handler).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hazard {
    StealthRock = 1,
    Spikes,
    ToxicSpikes,
    StickyWeb,
}

impl Hazard {
    pub const ALL: [Hazard; 4] = [
        Hazard::StealthRock,
        Hazard::Spikes,
        Hazard::ToxicSpikes,
        Hazard::StickyWeb,
    ];

    pub fn showdown_id(self) -> &'static str {
        match self {
            Hazard::StealthRock => "stealthrock",
            Hazard::Spikes => "spikes",
            Hazard::ToxicSpikes => "toxicspikes",
            Hazard::StickyWeb => "stickyweb",
        }
    }

    pub fn from_showdown(id: &str) -> Option<Hazard> {
        Hazard::ALL.into_iter().find(|h| h.showdown_id() == id)
    }

    fn from_code(code: u8) -> Option<Hazard> {
        Hazard::ALL.get(usize::from(code).checked_sub(1)?).copied()
    }
}

/// The entry hazards on a side: which are up, in the order they were set (Showdown's
/// `effectOrder`, which orders their `SwitchIn` handlers), with the layers of Spikes (up to 3)
/// and Toxic Spikes (up to 2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hazards {
    /// [`Hazard`] codes in the order they were set, then zeros.
    order: [u8; 4],
    spikes: u8,
    toxic_spikes: u8,
}

impl Hazards {
    pub fn has(self, hazard: Hazard) -> bool {
        self.order.contains(&(hazard as u8))
    }

    /// The hazards that are up, in the order they were set.
    pub fn in_order(self) -> impl Iterator<Item = Hazard> {
        self.order.into_iter().map_while(Hazard::from_code)
    }

    pub fn spikes(self) -> u8 {
        self.spikes
    }

    pub fn toxic_spikes(self) -> u8 {
        self.toxic_spikes
    }

    pub fn is_empty(self) -> bool {
        self.order[0] == 0
    }

    /// `addSideCondition`: starts the hazard, or adds a layer of Spikes or Toxic Spikes
    /// (`onSideRestart`). Fails if it is up and cannot take another layer.
    pub fn add(&mut self, hazard: Hazard) -> bool {
        if !self.has(hazard) {
            let free = self.order.iter().position(|&h| h == 0).expect("4 kinds");
            self.order[free] = hazard as u8;
            match hazard {
                Hazard::Spikes => self.spikes = 1,
                Hazard::ToxicSpikes => self.toxic_spikes = 1,
                _ => {}
            }
            return true;
        }
        match hazard {
            Hazard::Spikes if self.spikes < 3 => self.spikes += 1,
            Hazard::ToxicSpikes if self.toxic_spikes < 2 => self.toxic_spikes += 1,
            _ => return false,
        }
        true
    }

    /// `removeSideCondition`: whether it was up.
    pub fn remove(&mut self, hazard: Hazard) -> bool {
        let Some(index) = self.order.iter().position(|&h| h == hazard as u8) else {
            return false;
        };
        self.order.copy_within(index + 1.., index);
        self.order[3] = 0;
        match hazard {
            Hazard::Spikes => self.spikes = 0,
            Hazard::ToxicSpikes => self.toxic_spikes = 0,
            _ => {}
        }
        true
    }

    /// Removes every hazard (in Showdown's removal order, which no handler observes): whether
    /// any was up.
    pub fn clear(&mut self) -> bool {
        let any = !self.is_empty();
        *self = Hazards::default();
        any
    }
}

/// Conditions on one active position (Showdown's `slotConditions`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlotConditions {
    /// Wish: the user's max HP (it heals half), 0 when absent.
    pub wish_max_hp: u16,
    /// Wish's `startingTurn`: the overflowed turn count when it was made.
    pub wish_turn: u8,
    /// Healing Wish: heals the next Pokémon in the position that needs it.
    pub healing_wish: bool,
    /// Healing Wish's onSwap ran through runEvent (an Ally Switch into the position), which
    /// made its effect state's `target` that Pokémon: fieldEvent then takes the state for a
    /// stale volatile and skips its SwitchIn handler. Only another swap can still trigger it.
    pub healing_wish_dormant: bool,
    /// Revival Blessing: the position's switch request revives a fainted Pokémon (1 turn).
    pub revival_blessing: bool,
    /// Future Sight's `futuremove`: the user, as a [`pokemon_code`] (0 when absent), and the
    /// `endingTurn` it hits on.
    pub future_source: u8,
    pub future_turn: u16,
}

impl SlotConditions {
    /// Each condition with the integer fields of its Showdown effect state.
    fn dump(&self) -> BTreeMap<String, BTreeMap<String, i32>> {
        let mut out = BTreeMap::new();
        if self.wish_max_hp > 0 {
            let mut fields: BTreeMap<String, i32> =
                [("startingTurn".to_string(), i32::from(self.wish_turn))].into();
            // `hp` is maxhp / 2, an integer only for an even max HP.
            if self.wish_max_hp.is_multiple_of(2) {
                fields.insert("hp".into(), i32::from(self.wish_max_hp / 2));
            }
            out.insert("wish".into(), fields);
        }
        if self.healing_wish {
            out.insert("healingwish".into(), BTreeMap::new());
        }
        if self.future_source != 0 {
            out.insert(
                "futuremove".into(),
                [("endingTurn".to_string(), i32::from(self.future_turn))].into(),
            );
        }
        if self.revival_blessing {
            out.insert(
                "revivalblessing".into(),
                [("duration".to_string(), 1)].into(),
            );
        }
        out
    }
}

/// What Transform copied: the species, and the moves with 5 PP each (at most), used instead of
/// the Pokémon's own until it switches out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Transformed {
    pub species: Option<SpeciesId>,
    pub moves: [Option<MoveId>; 4],
    pub pp: [u8; 4],
}

/// An ability the engine knows: No Ability, the abilities moves can give, and the supported
/// ones (see `support::is_supported_ability`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Ability {
    #[default]
    NoAbility,
    Simple,
    Insomnia,
    Intimidate,
    Drizzle,
    Drought,
    SandStream,
    SnowWarning,
    ElectricSurge,
    GrassySurge,
    PsychicSurge,
    Pressure,
    Unnerve,
    Frisk,
    Forewarn,
    Anticipation,
    Illusion,
    ScreenCleaner,
    Hospitality,
    SupersweetSyrup,
    CloudNine,
    Trace,
    Imposter,
    MoldBreaker,
    Adaptability,
    Technician,
    ToughClaws,
    IronFist,
    StrongJaw,
    MegaLauncher,
    Sharpness,
    ToxicBoost,
    Reckless,
    HugePower,
    PurePower,
    Guts,
    Hustle,
    SandForce,
    SolarPower,
    Blaze,
    Overgrow,
    Torrent,
    Swarm,
    Analytic,
    SteelySpirit,
    Rivalry,
    Stakeout,
    Sniper,
    SuperLuck,
    SupremeOverlord,
    FairyAura,
    RockHead,
    FireMane,
    Aerilate,
    Pixilate,
    Refrigerate,
    Dragonize,
    LiquidVoice,
    CompoundEyes,
    NoGuard,
    Scrappy,
    Infiltrator,
    LongReach,
    SkillLink,
    ToxicDebris,
    ParentalBond,
    SheerForce,
    UnseenFist,
    PiercingDrill,
    Eelevate,
    Multiscale,
    Filter,
    SolidRock,
    FurCoat,
    Fluffy,
    Competitive,
    Defiant,
    Contrary,
    Moxie,
    Justified,
    Rattled,
    WeakArmor,
    Stamina,
    WaterCompaction,
    AngerPoint,
    Berserk,
    Steadfast,
    Electromorphosis,
    Opportunist,
    Moody,
    Static,
    FlameBody,
    PoisonPoint,
    EffectSpore,
    RoughSkin,
    Gooey,
    CuteCharm,
    CursedBody,
    Mummy,
    WanderingSpirit,
    Pickpocket,
    Magician,
    PoisonTouch,
    Aftermath,
    InnardsOut,
    EmergencyExit,
    SeedSower,
    SandSpit,
    Corrosion,
    Merciless,
    Synchronize,
    ShadowTag,
    RunAway,
    SpicySpray,
    Stench,
    Regenerator,
    NaturalCure,
    ShedSkin,
    Hydration,
    RainDish,
    IceBody,
    PoisonHeal,
    Healer,
    Harvest,
    CheekPouch,
    CudChew,
    Gluttony,
    Ripen,
    Pickup,
    CuriousMedicine,
    LiquidOoze,
    EarlyBird,
    Klutz,
    Symbiosis,
    Receiver,
    Forecast,
    Mimicry,
    Protean,
    Libero,
    StanceChange,
    BattleBond,
    ZeroToHero,
    HungerSwitch,
    Plus,
    Minus,
    AuraGuard,
    MegaSol,
    ThickFat,
    Heatproof,
    PunkRock,
    FriendGuard,
    PurifyingSalt,
    WaterBubble,
    DrySkin,
    MarvelScale,
    GrassPelt,
    Unaware,
    BattleArmor,
    ShellArmor,
    HeavyMetal,
    LightMetal,
    Sturdy,
    Disguise,
    ThermalExchange,
    Stalwart,
    Chlorophyll,
    SwiftSwim,
    SandRush,
    SlushRush,
    SurgeSurfer,
    QuickFeet,
    Unburden,
    SpeedBoost,
    Prankster,
    GaleWings,
    QuickDraw,
    Stall,
    Levitate,
    VoltAbsorb,
    WaterAbsorb,
    FlashFire,
    MotorDrive,
    SapSipper,
    EarthEater,
    Bulletproof,
    Soundproof,
    Overcoat,
    GoodAsGold,
    QueenlyMajesty,
    ArmorTail,
    Telepathy,
    Damp,
    Oblivious,
    OwnTempo,
    InnerFocus,
    Limber,
    VitalSpirit,
    Immunity,
    LeafGuard,
    FlowerVeil,
    SweetVeil,
    AromaVeil,
    MagmaArmor,
    ShieldDust,
    ClearBody,
    WhiteSmoke,
    HyperCutter,
    BigPecks,
    KeenEye,
    Illuminate,
    MirrorArmor,
    GuardDog,
    SuctionCups,
    StickyHold,
    SnowCloak,
    SandVeil,
    TangledFeet,
    MagicGuard,
    LightningRod,
    MagicBounce,
    WaterVeil,
    Transistor,
    DragonsMaw,
    Download,
    Costar,
    ColorChange,
    SlowStart,
    Commander,
    StormDrain,
    SpecialOrder,
}

impl Ability {
    pub const ALL: [Ability; 230] = [
        Ability::NoAbility,
        Ability::Simple,
        Ability::Insomnia,
        Ability::Intimidate,
        Ability::Drizzle,
        Ability::Drought,
        Ability::SandStream,
        Ability::SnowWarning,
        Ability::ElectricSurge,
        Ability::GrassySurge,
        Ability::PsychicSurge,
        Ability::Pressure,
        Ability::Unnerve,
        Ability::Frisk,
        Ability::Forewarn,
        Ability::Anticipation,
        Ability::Illusion,
        Ability::ScreenCleaner,
        Ability::Hospitality,
        Ability::SupersweetSyrup,
        Ability::CloudNine,
        Ability::Trace,
        Ability::Imposter,
        Ability::MoldBreaker,
        Ability::Adaptability,
        Ability::Technician,
        Ability::ToughClaws,
        Ability::IronFist,
        Ability::StrongJaw,
        Ability::MegaLauncher,
        Ability::Sharpness,
        Ability::ToxicBoost,
        Ability::Reckless,
        Ability::HugePower,
        Ability::PurePower,
        Ability::Guts,
        Ability::Hustle,
        Ability::SandForce,
        Ability::SolarPower,
        Ability::Blaze,
        Ability::Overgrow,
        Ability::Torrent,
        Ability::Swarm,
        Ability::Analytic,
        Ability::SteelySpirit,
        Ability::Rivalry,
        Ability::Stakeout,
        Ability::Sniper,
        Ability::SuperLuck,
        Ability::SupremeOverlord,
        Ability::FairyAura,
        Ability::RockHead,
        Ability::FireMane,
        Ability::Aerilate,
        Ability::Pixilate,
        Ability::Refrigerate,
        Ability::Dragonize,
        Ability::LiquidVoice,
        Ability::CompoundEyes,
        Ability::NoGuard,
        Ability::Scrappy,
        Ability::Infiltrator,
        Ability::LongReach,
        Ability::SkillLink,
        Ability::ToxicDebris,
        Ability::ParentalBond,
        Ability::SheerForce,
        Ability::UnseenFist,
        Ability::PiercingDrill,
        Ability::Eelevate,
        Ability::Multiscale,
        Ability::Filter,
        Ability::SolidRock,
        Ability::FurCoat,
        Ability::Fluffy,
        Ability::Competitive,
        Ability::Defiant,
        Ability::Contrary,
        Ability::Moxie,
        Ability::Justified,
        Ability::Rattled,
        Ability::WeakArmor,
        Ability::Stamina,
        Ability::WaterCompaction,
        Ability::AngerPoint,
        Ability::Berserk,
        Ability::Steadfast,
        Ability::Electromorphosis,
        Ability::Opportunist,
        Ability::Moody,
        Ability::Static,
        Ability::FlameBody,
        Ability::PoisonPoint,
        Ability::EffectSpore,
        Ability::RoughSkin,
        Ability::Gooey,
        Ability::CuteCharm,
        Ability::CursedBody,
        Ability::Mummy,
        Ability::WanderingSpirit,
        Ability::Pickpocket,
        Ability::Magician,
        Ability::PoisonTouch,
        Ability::Aftermath,
        Ability::InnardsOut,
        Ability::EmergencyExit,
        Ability::SeedSower,
        Ability::SandSpit,
        Ability::Corrosion,
        Ability::Merciless,
        Ability::Synchronize,
        Ability::ShadowTag,
        Ability::RunAway,
        Ability::SpicySpray,
        Ability::Stench,
        Ability::Regenerator,
        Ability::NaturalCure,
        Ability::ShedSkin,
        Ability::Hydration,
        Ability::RainDish,
        Ability::IceBody,
        Ability::PoisonHeal,
        Ability::Healer,
        Ability::Harvest,
        Ability::CheekPouch,
        Ability::CudChew,
        Ability::Gluttony,
        Ability::Ripen,
        Ability::Pickup,
        Ability::CuriousMedicine,
        Ability::LiquidOoze,
        Ability::EarlyBird,
        Ability::Klutz,
        Ability::Symbiosis,
        Ability::Receiver,
        Ability::Forecast,
        Ability::Mimicry,
        Ability::Protean,
        Ability::Libero,
        Ability::StanceChange,
        Ability::BattleBond,
        Ability::ZeroToHero,
        Ability::HungerSwitch,
        Ability::Plus,
        Ability::Minus,
        Ability::AuraGuard,
        Ability::MegaSol,
        Ability::ThickFat,
        Ability::Heatproof,
        Ability::PunkRock,
        Ability::FriendGuard,
        Ability::PurifyingSalt,
        Ability::WaterBubble,
        Ability::DrySkin,
        Ability::MarvelScale,
        Ability::GrassPelt,
        Ability::Unaware,
        Ability::BattleArmor,
        Ability::ShellArmor,
        Ability::HeavyMetal,
        Ability::LightMetal,
        Ability::Sturdy,
        Ability::Disguise,
        Ability::ThermalExchange,
        Ability::Stalwart,
        Ability::Chlorophyll,
        Ability::SwiftSwim,
        Ability::SandRush,
        Ability::SlushRush,
        Ability::SurgeSurfer,
        Ability::QuickFeet,
        Ability::Unburden,
        Ability::SpeedBoost,
        Ability::Prankster,
        Ability::GaleWings,
        Ability::QuickDraw,
        Ability::Stall,
        Ability::Levitate,
        Ability::VoltAbsorb,
        Ability::WaterAbsorb,
        Ability::FlashFire,
        Ability::MotorDrive,
        Ability::SapSipper,
        Ability::EarthEater,
        Ability::Bulletproof,
        Ability::Soundproof,
        Ability::Overcoat,
        Ability::GoodAsGold,
        Ability::QueenlyMajesty,
        Ability::ArmorTail,
        Ability::Telepathy,
        Ability::Damp,
        Ability::Oblivious,
        Ability::OwnTempo,
        Ability::InnerFocus,
        Ability::Limber,
        Ability::VitalSpirit,
        Ability::Immunity,
        Ability::LeafGuard,
        Ability::FlowerVeil,
        Ability::SweetVeil,
        Ability::AromaVeil,
        Ability::MagmaArmor,
        Ability::ShieldDust,
        Ability::ClearBody,
        Ability::WhiteSmoke,
        Ability::HyperCutter,
        Ability::BigPecks,
        Ability::KeenEye,
        Ability::Illuminate,
        Ability::MirrorArmor,
        Ability::GuardDog,
        Ability::SuctionCups,
        Ability::StickyHold,
        Ability::SnowCloak,
        Ability::SandVeil,
        Ability::TangledFeet,
        Ability::MagicGuard,
        Ability::LightningRod,
        Ability::MagicBounce,
        Ability::WaterVeil,
        Ability::Transistor,
        Ability::DragonsMaw,
        Ability::Download,
        Ability::Costar,
        Ability::ColorChange,
        Ability::SlowStart,
        Ability::Commander,
        Ability::StormDrain,
        Ability::SpecialOrder,
    ];

    pub fn showdown_id(self) -> &'static str {
        match self {
            Ability::NoAbility => "noability",
            Ability::Simple => "simple",
            Ability::Insomnia => "insomnia",
            Ability::Intimidate => "intimidate",
            Ability::Drizzle => "drizzle",
            Ability::Drought => "drought",
            Ability::SandStream => "sandstream",
            Ability::SnowWarning => "snowwarning",
            Ability::ElectricSurge => "electricsurge",
            Ability::GrassySurge => "grassysurge",
            Ability::PsychicSurge => "psychicsurge",
            Ability::Pressure => "pressure",
            Ability::Unnerve => "unnerve",
            Ability::Frisk => "frisk",
            Ability::Forewarn => "forewarn",
            Ability::Anticipation => "anticipation",
            Ability::Illusion => "illusion",
            Ability::ScreenCleaner => "screencleaner",
            Ability::Hospitality => "hospitality",
            Ability::SupersweetSyrup => "supersweetsyrup",
            Ability::CloudNine => "cloudnine",
            Ability::Trace => "trace",
            Ability::Imposter => "imposter",
            Ability::MoldBreaker => "moldbreaker",
            Ability::Adaptability => "adaptability",
            Ability::Technician => "technician",
            Ability::ToughClaws => "toughclaws",
            Ability::IronFist => "ironfist",
            Ability::StrongJaw => "strongjaw",
            Ability::MegaLauncher => "megalauncher",
            Ability::Sharpness => "sharpness",
            Ability::ToxicBoost => "toxicboost",
            Ability::Reckless => "reckless",
            Ability::HugePower => "hugepower",
            Ability::PurePower => "purepower",
            Ability::Guts => "guts",
            Ability::Hustle => "hustle",
            Ability::SandForce => "sandforce",
            Ability::SolarPower => "solarpower",
            Ability::Blaze => "blaze",
            Ability::Overgrow => "overgrow",
            Ability::Torrent => "torrent",
            Ability::Swarm => "swarm",
            Ability::Analytic => "analytic",
            Ability::SteelySpirit => "steelyspirit",
            Ability::Rivalry => "rivalry",
            Ability::Stakeout => "stakeout",
            Ability::Sniper => "sniper",
            Ability::SuperLuck => "superluck",
            Ability::SupremeOverlord => "supremeoverlord",
            Ability::FairyAura => "fairyaura",
            Ability::RockHead => "rockhead",
            Ability::FireMane => "firemane",
            Ability::Aerilate => "aerilate",
            Ability::Pixilate => "pixilate",
            Ability::Refrigerate => "refrigerate",
            Ability::Dragonize => "dragonize",
            Ability::LiquidVoice => "liquidvoice",
            Ability::CompoundEyes => "compoundeyes",
            Ability::NoGuard => "noguard",
            Ability::Scrappy => "scrappy",
            Ability::Infiltrator => "infiltrator",
            Ability::LongReach => "longreach",
            Ability::SkillLink => "skilllink",
            Ability::ToxicDebris => "toxicdebris",
            Ability::ParentalBond => "parentalbond",
            Ability::SheerForce => "sheerforce",
            Ability::UnseenFist => "unseenfist",
            Ability::PiercingDrill => "piercingdrill",
            Ability::Eelevate => "eelevate",
            Ability::Multiscale => "multiscale",
            Ability::Filter => "filter",
            Ability::SolidRock => "solidrock",
            Ability::FurCoat => "furcoat",
            Ability::Fluffy => "fluffy",
            Ability::Competitive => "competitive",
            Ability::Defiant => "defiant",
            Ability::Contrary => "contrary",
            Ability::Moxie => "moxie",
            Ability::Justified => "justified",
            Ability::Rattled => "rattled",
            Ability::WeakArmor => "weakarmor",
            Ability::Stamina => "stamina",
            Ability::WaterCompaction => "watercompaction",
            Ability::AngerPoint => "angerpoint",
            Ability::Berserk => "berserk",
            Ability::Steadfast => "steadfast",
            Ability::Electromorphosis => "electromorphosis",
            Ability::Opportunist => "opportunist",
            Ability::Moody => "moody",
            Ability::Static => "static",
            Ability::FlameBody => "flamebody",
            Ability::PoisonPoint => "poisonpoint",
            Ability::EffectSpore => "effectspore",
            Ability::RoughSkin => "roughskin",
            Ability::Gooey => "gooey",
            Ability::CuteCharm => "cutecharm",
            Ability::CursedBody => "cursedbody",
            Ability::Mummy => "mummy",
            Ability::WanderingSpirit => "wanderingspirit",
            Ability::Pickpocket => "pickpocket",
            Ability::Magician => "magician",
            Ability::PoisonTouch => "poisontouch",
            Ability::Aftermath => "aftermath",
            Ability::InnardsOut => "innardsout",
            Ability::EmergencyExit => "emergencyexit",
            Ability::SeedSower => "seedsower",
            Ability::SandSpit => "sandspit",
            Ability::Corrosion => "corrosion",
            Ability::Merciless => "merciless",
            Ability::Synchronize => "synchronize",
            Ability::ShadowTag => "shadowtag",
            Ability::RunAway => "runaway",
            Ability::SpicySpray => "spicyspray",
            Ability::Stench => "stench",
            Ability::Regenerator => "regenerator",
            Ability::NaturalCure => "naturalcure",
            Ability::ShedSkin => "shedskin",
            Ability::Hydration => "hydration",
            Ability::RainDish => "raindish",
            Ability::IceBody => "icebody",
            Ability::PoisonHeal => "poisonheal",
            Ability::Healer => "healer",
            Ability::Harvest => "harvest",
            Ability::CheekPouch => "cheekpouch",
            Ability::CudChew => "cudchew",
            Ability::Gluttony => "gluttony",
            Ability::Ripen => "ripen",
            Ability::Pickup => "pickup",
            Ability::CuriousMedicine => "curiousmedicine",
            Ability::LiquidOoze => "liquidooze",
            Ability::EarlyBird => "earlybird",
            Ability::Klutz => "klutz",
            Ability::Symbiosis => "symbiosis",
            Ability::Receiver => "receiver",
            Ability::Forecast => "forecast",
            Ability::Mimicry => "mimicry",
            Ability::Protean => "protean",
            Ability::Libero => "libero",
            Ability::StanceChange => "stancechange",
            Ability::BattleBond => "battlebond",
            Ability::ZeroToHero => "zerotohero",
            Ability::HungerSwitch => "hungerswitch",
            Ability::Plus => "plus",
            Ability::Minus => "minus",
            Ability::AuraGuard => "auraguard",
            Ability::MegaSol => "megasol",
            Ability::ThickFat => "thickfat",
            Ability::Heatproof => "heatproof",
            Ability::PunkRock => "punkrock",
            Ability::FriendGuard => "friendguard",
            Ability::PurifyingSalt => "purifyingsalt",
            Ability::WaterBubble => "waterbubble",
            Ability::DrySkin => "dryskin",
            Ability::MarvelScale => "marvelscale",
            Ability::GrassPelt => "grasspelt",
            Ability::Unaware => "unaware",
            Ability::BattleArmor => "battlearmor",
            Ability::ShellArmor => "shellarmor",
            Ability::HeavyMetal => "heavymetal",
            Ability::LightMetal => "lightmetal",
            Ability::Sturdy => "sturdy",
            Ability::Disguise => "disguise",
            Ability::ThermalExchange => "thermalexchange",
            Ability::Stalwart => "stalwart",
            Ability::Chlorophyll => "chlorophyll",
            Ability::SwiftSwim => "swiftswim",
            Ability::SandRush => "sandrush",
            Ability::SlushRush => "slushrush",
            Ability::SurgeSurfer => "surgesurfer",
            Ability::QuickFeet => "quickfeet",
            Ability::Unburden => "unburden",
            Ability::SpeedBoost => "speedboost",
            Ability::Prankster => "prankster",
            Ability::GaleWings => "galewings",
            Ability::QuickDraw => "quickdraw",
            Ability::Stall => "stall",
            Ability::Levitate => "levitate",
            Ability::VoltAbsorb => "voltabsorb",
            Ability::WaterAbsorb => "waterabsorb",
            Ability::FlashFire => "flashfire",
            Ability::MotorDrive => "motordrive",
            Ability::SapSipper => "sapsipper",
            Ability::EarthEater => "eartheater",
            Ability::Bulletproof => "bulletproof",
            Ability::Soundproof => "soundproof",
            Ability::Overcoat => "overcoat",
            Ability::GoodAsGold => "goodasgold",
            Ability::QueenlyMajesty => "queenlymajesty",
            Ability::ArmorTail => "armortail",
            Ability::Telepathy => "telepathy",
            Ability::Damp => "damp",
            Ability::Oblivious => "oblivious",
            Ability::OwnTempo => "owntempo",
            Ability::InnerFocus => "innerfocus",
            Ability::Limber => "limber",
            Ability::VitalSpirit => "vitalspirit",
            Ability::Immunity => "immunity",
            Ability::LeafGuard => "leafguard",
            Ability::FlowerVeil => "flowerveil",
            Ability::SweetVeil => "sweetveil",
            Ability::AromaVeil => "aromaveil",
            Ability::MagmaArmor => "magmaarmor",
            Ability::ShieldDust => "shielddust",
            Ability::ClearBody => "clearbody",
            Ability::WhiteSmoke => "whitesmoke",
            Ability::HyperCutter => "hypercutter",
            Ability::BigPecks => "bigpecks",
            Ability::KeenEye => "keeneye",
            Ability::Illuminate => "illuminate",
            Ability::MirrorArmor => "mirrorarmor",
            Ability::GuardDog => "guarddog",
            Ability::SuctionCups => "suctioncups",
            Ability::StickyHold => "stickyhold",
            Ability::SnowCloak => "snowcloak",
            Ability::SandVeil => "sandveil",
            Ability::TangledFeet => "tangledfeet",
            Ability::MagicGuard => "magicguard",
            Ability::LightningRod => "lightningrod",
            Ability::MagicBounce => "magicbounce",
            Ability::WaterVeil => "waterveil",
            Ability::Transistor => "transistor",
            Ability::DragonsMaw => "dragonsmaw",
            Ability::Download => "download",
            Ability::Costar => "costar",
            Ability::ColorChange => "colorchange",
            Ability::SlowStart => "slowstart",
            Ability::Commander => "commander",
            Ability::StormDrain => "stormdrain",
            Ability::SpecialOrder => "specialorder",
        }
    }

    /// The ability with this Showdown id, if the engine knows it.
    pub fn from_id(id: &str) -> Option<Ability> {
        Ability::ALL.into_iter().find(|a| a.showdown_id() == id)
    }
}

/// An `attackedBy` entry from a foe's damaging move, packed into 3 bytes: the foe's position
/// when it hit (a [`slot_code`], 0 for no entry), its team index and whether the hit was this
/// turn, then the HP its hit took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FoeHit {
    packed: u8,
    damage: [u8; 2],
}

impl FoeHit {
    const THIS_TURN: u8 = 0x80;
    pub const EMPTY: FoeHit = FoeHit {
        packed: 0,
        damage: [0; 2],
    };

    pub fn new(slot: u8, source: u8, damage: u16) -> FoeHit {
        debug_assert!(slot < 8 && source < 8);
        FoeHit {
            packed: slot | source << 3 | FoeHit::THIS_TURN,
            damage: damage.to_le_bytes(),
        }
    }
    pub fn damage(self) -> u16 {
        u16::from_le_bytes(self.damage)
    }
    pub fn slot(self) -> u8 {
        self.packed & 7
    }
    pub fn source(self) -> u8 {
        self.packed >> 3 & 7
    }
    pub fn this_turn(self) -> bool {
        self.packed & FoeHit::THIS_TURN != 0
    }
    pub fn end_turn(&mut self) {
        self.packed &= !FoeHit::THIS_TURN;
    }
}

impl ActiveState {
    flag_bits! {
        /// `statsRaisedThisTurn`: a stat stage rose since the turn began.
        0 stats_raised set_stats_raised;
        /// `statsLoweredThisTurn`: a stat stage fell since the turn began.
        1 stats_lowered set_stats_lowered;
        /// `usedItemThisTurn`: the Pokémon used up (or ate, or flung) its item since the turn
        /// began.
        2 used_item set_used_item;
    }

    const MOVE_RESULT: (u32, u32) = (3, 2);
    const MOVE_RESULT_LAST_TURN: (u32, u32) = (5, 2);
    const MOVES_USED: (u32, u32) = (7, 4);
    const ADDED_TYPE: (u32, u32) = (11, 5);

    fn field(&self, (shift, width): (u32, u32)) -> u8 {
        ((self.flags >> shift) & ((1 << width) - 1)) as u8
    }

    fn set_field(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u16::from(value) < (1 << width));
        self.flags = (self.flags & !mask) | (u16::from(value) << shift);
    }

    /// `moveThisTurnResult`: how the Pokémon's move this turn went.
    pub fn move_result(&self) -> MoveResult {
        MoveResult::ALL[usize::from(self.field(Self::MOVE_RESULT))]
    }
    pub fn set_move_result(&mut self, result: MoveResult) {
        self.set_field(Self::MOVE_RESULT, result as u8);
    }
    /// `moveLastTurnResult`: Stomping Tantrum and Temper Flare look for a failure, Metronome for
    /// a success.
    pub fn move_result_last_turn(&self) -> MoveResult {
        MoveResult::ALL[usize::from(self.field(Self::MOVE_RESULT_LAST_TURN))]
    }
    pub fn set_move_result_last_turn(&mut self, result: MoveResult) {
        self.set_field(Self::MOVE_RESULT_LAST_TURN, result as u8);
    }
    /// Move slots used since switching in (`moveSlot.used`, a bit per slot), for Last Resort.
    pub fn moves_used(&self) -> u8 {
        self.field(Self::MOVES_USED)
    }
    pub fn set_moves_used(&mut self, slots: u8) {
        self.set_field(Self::MOVES_USED, slots);
    }
    /// The type `addType` added (Forest's Curse, Trick-or-Treat), as [`Type`](crate::types::Type) index + 1 (0 for
    /// none). Switching out restores the species' types.
    pub fn added_type(&self) -> u8 {
        self.field(Self::ADDED_TYPE)
    }
    pub fn set_added_type(&mut self, added: u8) {
        self.set_field(Self::ADDED_TYPE, added);
    }

    /// Clears the three (the turn's start).
    pub fn clear_turn_flags(&mut self) {
        self.flags = 0;
    }

    /// The latest foe's hit (`getLastDamagedBy(true)`), if any.
    pub fn last_foe_hit(&self) -> Option<FoeHit> {
        Some(self.foe_hits[0]).filter(|h| h.slot() != 0)
    }

    /// Records a foe's hit as the latest, replacing that foe's older entry.
    pub fn push_foe_hit(&mut self, hit: FoeHit) {
        let len = self
            .foe_hits
            .iter()
            .position(|h| h.slot() == 0 || h.source() == hit.source())
            .unwrap_or(self.foe_hits.len() - 1);
        self.foe_hits.copy_within(0..len, 1);
        self.foe_hits[0] = hit;
    }

    /// Drops the entries `keep` rejects, keeping the order of the rest.
    pub fn retain_foe_hits(&mut self, mut keep: impl FnMut(&FoeHit) -> bool) {
        let mut kept = [FoeHit::default(); 2];
        let mut n = 0;
        for hit in self.foe_hits.into_iter().filter(|h| h.slot() != 0) {
            if keep(&hit) {
                kept[n] = hit;
                n += 1;
            }
        }
        self.foe_hits = kept;
    }
}

/// State an active Pokémon loses when it switches out or faints (Showdown's `clearVolatile`),
/// kept per active slot rather than per Pokémon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActiveState {
    pub boosts: [i8; 7],
    /// Showdown's `storedStats` for Attack to Speed (`stats[stat::ATK - 1]` on): the sheet's,
    /// until Speed Swap, Power Split, Guard Split or Power Trick change them; switching out
    /// restores them.
    pub stats: [u16; 5],
    /// Showdown's cached `speed`: the stored Speed stat after `setSpecies`, refreshed to the
    /// action speed by `updateSpeed`. Handler and event sorts use it, so it can be stale.
    /// Action speeds are capped at 10000, so it fits in 16 bits.
    pub speed: i16,
    pub volatiles: Volatiles,
    /// Moves attempted since switching in (`activeMoveActions`, saturating).
    pub active_move_actions: u8,
    /// openVGCengine's `turns_active`, which its network reads: Showdown's
    /// `activeTurns` but for fainted Pokémon (0 on switching in, one more at each nextTurn,
    /// so 1 for the leads at the first decision), saturating. Nothing else reads it. It takes
    /// ActiveState's padding (the size stays 112).
    pub turns_active: u8,
    /// Small states packed into 16 bits, read and written through their
    /// accessors: [`ActiveState::stats_raised`], [`ActiveState::stats_lowered`] and
    /// [`ActiveState::used_item`] (bits 0-2), [`ActiveState::move_result`] (3-4),
    /// [`ActiveState::move_result_last_turn`] (5-6), [`ActiveState::moves_used`] (7-10) and
    /// [`ActiveState::added_type`] (11-15).
    pub(crate) flags: u16,
    /// `hurtThisTurn`: the Pokémon's HP after the last damage it took since the turn began, plus
    /// one (0 for none).
    pub hurt: u16,
    /// The ability's `effectState`, reset when the ability changes: Unnerve's `unnerved` (1 once
    /// its Start has run, so foes cannot eat berries), Supreme Overlord's `fallen` count.
    pub ability_state: u8,
    /// More of the ability's `effectState`, for abilities that need it. Opportunist: the
    /// foes' raises it will copy (`boosts`), 4 bits a stat in stat order, saturating at 15
    /// (anything from 12 up takes a stage to +6 either way). Reset with `ability_state`.
    pub ability_data: u32,
    /// The held item's `effectState`, reset when the item changes. Mirror Herb: the foes' raises
    /// it will copy (`boosts`), coded as Opportunist's, and bit 28 `ready`. Bit 29: the move now
    /// in use hit this Pokémon super effectively (`getMoveHitData(move).typeMod > 0`, which only
    /// the damage formula writes; Weakness Policy reads it).
    pub item_data: u32,
    /// The `attackedBy` entries still marked `thisTurn` with damage above 0: a bit per attacker,
    /// at `side * MAX_TEAM + team index`.
    pub damaged_by: u16,
    /// Every `attackedBy` entry's attacker (gotAttacked: any move that reached the Pokémon), a
    /// bit per attacker as in `damaged_by`, kept until a turn's end finds the attacker gone; and
    /// bit 15, [`ActiveState::TYPE_NOT_KNOWN`]: `knownType` is false.
    pub attacked_by: u16,
    /// The Metronome item's volatile's state (while [`Assorted::metronome`]).
    pub metronome: MetronomeState,
    /// The `attackedBy` entries from foes' damaging moves, latest first, one per foe (only each
    /// foe's latest can be the latest overall), for `getLastDamagedBy(true)` (Metal Burst and
    /// Comeuppance). Showdown drops the entries of foes that have left the field at the end of
    /// the turn, which can uncover an older one. Room for 2, the foes a doubles turn starts
    /// with (only they can hit).
    pub foe_hits: [FoeHit; 2],
    /// Types `setType` replaced with `???` (Double Shock's Electric, Burn Up's Fire), a bit per
    /// [`Type`](crate::types::Type) index (both under 8); switching out restores them (`clearVolatile` resets the
    /// species).
    pub removed_types: u8,
    /// The types `setType` gave the Pokémon (Soak, Magic Powder, Reflect Type), as [`Type`](crate::types::Type)
    /// index + 1 (0 for none: the species' types), and the type `addType` added (Forest's
    /// Curse, Trick-or-Treat), likewise ([`ActiveState::added_type`]). Switching out restores
    /// the species' types.
    pub set_types: [u8; 2],
    /// The type of the move the Pokémon last used (`lastMoveUsed.type`, for Conversion 2): a
    /// [`Type`](crate::types::Type) index + 1, 0 for none yet, [`ActiveState::TYPELESS`] for a typeless move.
    pub last_used_type: u8,
    /// Transform's copy of another Pokémon (none while `species` is `None`).
    pub transform: Transformed,
    /// The move a calling move (Copycat) last used, which a lock into the `CALLED` move slot
    /// refers to (the Pokémon need not know it).
    pub called_move: Option<MoveId>,
    /// The ability a move gave the Pokémon (Simple Beam, Worry Seed, Skill Swap...); switching
    /// out restores its own (No Ability until abilities exist).
    pub ability: Ability,
    /// The forme a `formeChange` that lasts while the Pokémon stays in gave it (Forecast's,
    /// Stance Change's, Hunger Switch's), if not its base species.
    pub forme: Option<SpeciesId>,
}

/// `moveThisTurnResult`, as Showdown's later checks see it: true, false, or neither (no move,
/// a recharge turn, a charging turn, a move stopped by Protect, and other `NOT_FAIL`s and nulls).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MoveResult {
    #[default]
    None,
    Success,
    Failure,
}

impl MoveResult {
    /// By discriminant (as [`ActiveState`] packs it); the fourth code is unused.
    const ALL: [MoveResult; 4] = [
        MoveResult::None,
        MoveResult::Success,
        MoveResult::Failure,
        MoveResult::None,
    ];
}

/// The `metronome` volatile's `lastMove` (by id: none at first, Struggle has a code of its own)
/// and `numConsecutive` (unbounded in Showdown; 16 bits outlast any battle's turn limit).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetronomeState {
    last: u16,
    pub count: u16,
}

impl MetronomeState {
    const STRUGGLE: u16 = u16::MAX;
    pub const EMPTY: MetronomeState = MetronomeState { last: 0, count: 0 };

    pub fn last(self) -> LastMove {
        match self.last {
            0 => LastMove::None,
            Self::STRUGGLE => LastMove::Struggle,
            raw => LastMove::Move(MoveId::new(raw - 1)),
        }
    }
    pub fn set_last(&mut self, last: LastMove) {
        self.last = match last {
            LastMove::None => 0,
            LastMove::Struggle => Self::STRUGGLE,
            LastMove::Move(id) => u16::try_from(id.index() + 1).expect("few moves"),
        };
    }
}

/// Showdown's `PokemonSlot` (such as `p2a`) as a number: `1 + side * MAX_ACTIVE + position`.
pub fn slot_code(side: usize, position: usize) -> u8 {
    (1 + side * MAX_ACTIVE + position) as u8
}

/// The side and position of a nonzero [`slot_code`].
pub fn slot_from_code(code: u8) -> (usize, usize) {
    let index = usize::from(code - 1);
    (index / MAX_ACTIVE, index % MAX_ACTIVE)
}

impl ActiveState {
    /// [`ActiveState::last_used_type`] for a typeless move (Struggle).
    pub const TYPELESS: u8 = u8::MAX;

    /// The `damaged_by` bit for an attacker.
    pub fn attacker_bit(side: usize, pokemon: u8) -> u16 {
        1 << (side * MAX_TEAM + usize::from(pokemon))
    }

    /// `attacked_by`'s bit for `knownType` false: transformInto into a foe (or into an ally
    /// whose type is unknown) clears knownType; setType, Terastallization, setSpecies (a
    /// switch-in's clearVolatile, a forme change) and, from gen 7, a turn's end with an
    /// `attackedBy` entry set it again. MaybeTrapPokemon then runs for the Pokémon even when it
    /// is immune to trapping (a Ghost type).
    pub const TYPE_NOT_KNOWN: u16 = 1 << 15;

    /// gotAttacked: `attacker`'s move reached the Pokémon.
    pub fn got_attacked(&mut self, side: usize, attacker: u8) {
        self.attacked_by |= Self::attacker_bit(side, attacker);
    }

    /// Whether `knownType` is false (see [`ActiveState::TYPE_NOT_KNOWN`]).
    pub fn unknown_type(&self) -> bool {
        self.attacked_by & Self::TYPE_NOT_KNOWN != 0
    }
}

impl ActiveState {
    /// The state of a Pokémon just switched in, or of one not active: `clearVolatile` resets the
    /// cached speed to the stored stat.
    pub fn fresh(sheet: &PokemonSheet, mega: bool) -> ActiveState {
        let mut stats = [0; 5];
        let stored = sheet.forme_stats(mega);
        stats.copy_from_slice(&stored[stat::ATK..=stat::SPE]);
        ActiveState {
            speed: stored[stat::SPE] as i16,
            stats,
            ability: sheet.forme_ability(mega),
            ..ActiveState::default()
        }
    }
}

/// Conditions on the whole field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Field {
    /// Trick Room's turns remaining, 0 when absent.
    pub trick_room: u8,
    pub weather: Weather,
    /// The weather's turns remaining.
    pub weather_turns: u8,
    pub terrain: Terrain,
    /// The terrain's turns remaining.
    pub terrain_turns: u8,
    /// Fairy Lock's turns remaining, 0 when absent.
    pub fairy_lock: u8,
    /// Gravity's, Wonder Room's and Magic Room's turns remaining, 0 when absent.
    pub gravity: u8,
    pub wonder_room: u8,
    pub magic_room: u8,
    /// Whether one of Gravity's (Wonder Room's) handlers has run in a `runEvent` since it
    /// started, which gives its effect state a `target`: until then its handlers sort as a
    /// volatile's (sub-order 2), then as a field condition's (5).
    pub gravity_ran: bool,
    pub wonder_room_ran: bool,
}

impl Side {
    /// Puts team member `pokemon` in active slot `slot` (its previous occupant leaves it).
    pub fn set_active(&mut self, slot: usize, pokemon: u8) {
        if let Some(out) = self.active[slot] {
            self.slot_by[usize::from(out)] = NOT_IN_SLOT;
        }
        self.active[slot] = Some(pokemon);
        self.slot_by[usize::from(pokemon)] = slot as u8;
    }

    /// Swaps two active slots' occupants (Ally Switch).
    pub fn swap_active(&mut self, a: usize, b: usize) {
        self.active.swap(a, b);
        for slot in [a, b] {
            if let Some(p) = self.active[slot] {
                self.slot_by[usize::from(p)] = slot as u8;
            }
        }
    }

    fn new(team: &[Pokemon]) -> Side {
        let mut slots = [team[0]; MAX_TEAM];
        slots[..team.len()].copy_from_slice(team);
        Side {
            team: slots,
            team_size: team.len() as u8,
            brought: [0; MAX_TEAM],
            brought_count: 0,
            seen: 0,
            active: [None; MAX_ACTIVE],
            slot_by: [NOT_IN_SLOT; MAX_TEAM],
            tailwind: 0,
            wide_guard: false,
            quick_guard: false,
            reflect: 0,
            light_screen: 0,
            aurora_veil: 0,
            safeguard: 0,
            switch_order: [0; MAX_ACTIVE],
            ability_order: [0; MAX_ACTIVE],
            slots: [ActiveState::default(); MAX_ACTIVE],
            total_fainted: 0,
            slot_conditions: [SlotConditions::default(); MAX_ACTIVE],
            hazards: Hazards::default(),
            mega_used: false,
        }
    }

    /// Team indices of the Pokémon in the battle: everyone before team preview, then those brought.
    pub fn in_battle(&self) -> impl Iterator<Item = u8> + '_ {
        let (list, count) = if self.brought_count == 0 {
            (None, self.team_size)
        } else {
            (Some(&self.brought), self.brought_count)
        };
        (0..count).map(move |i| list.map_or(i, |l| l[usize::from(i)]))
    }

    fn dump(&self, dex: &Dex, rules: Rules, sheets: &[PokemonSheet; MAX_TEAM]) -> SideDump {
        SideDump {
            pokemon: self
                .in_battle()
                .map(|i| {
                    let index = usize::from(i);
                    let state = (0..usize::from(rules.active_per_side))
                        .find(|&slot| self.active[slot] == Some(i))
                        .map_or(
                            ActiveState::fresh(&sheets[index], self.team[index].mega_evolved()),
                            |slot| self.slots[slot],
                        );
                    let can_mega = sheets[index].mega.is_some() && !self.mega_used;
                    (
                        i,
                        self.team[index].dump(dex, &sheets[index], &state, can_mega),
                    )
                })
                .collect(),
            active: self.active[..usize::from(rules.active_per_side)].to_vec(),
            conditions: [
                ("tailwind", self.tailwind > 0, self.tailwind),
                ("wideguard", self.wide_guard, 1),
                ("quickguard", self.quick_guard, 1),
                ("reflect", self.reflect > 0, self.reflect),
                ("lightscreen", self.light_screen > 0, self.light_screen),
                ("auroraveil", self.aurora_veil > 0, self.aurora_veil),
                ("safeguard", self.safeguard > 0, self.safeguard),
            ]
            .into_iter()
            .filter(|&(_, present, _)| present)
            .map(|(id, _, duration)| (id.to_string(), Some(duration)))
            .chain(self.hazards.in_order().map(|h| {
                let layers = match h {
                    Hazard::Spikes => self.hazards.spikes(),
                    Hazard::ToxicSpikes => self.hazards.toxic_spikes(),
                    _ => 0,
                };
                (h.showdown_id().to_string(), Some(layers))
            }))
            .collect(),
            slot_conditions: self.slot_conditions[..usize::from(rules.active_per_side)]
                .iter()
                .map(SlotConditions::dump)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    TeamPreview,
    Turn,
    /// Fainted Pokémon must be replaced; each flag says whether that player has to choose.
    Switch {
        p1: bool,
        p2: bool,
    },
    Ended {
        winner: Option<Player>,
    },
}

/// Facts about the move in use, cleared when its action ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MoveFacts(u8);

impl MoveFacts {
    const SMART_TARGET: u8 = 1;
    const GROUNDING_KNOWN: u8 = 2;
    const GROUNDED: u8 = 4;

    /// The move alternates between two targets (Dragon Darts' `smartTarget`).
    pub fn smart_target(self) -> bool {
        self.0 & Self::SMART_TARGET != 0
    }

    pub fn set_smart_target(&mut self, on: bool) {
        self.0 = self.0 & !Self::SMART_TARGET | if on { Self::SMART_TARGET } else { 0 };
    }

    /// Whether the user was grounded at the move's ModifyType and ModifyMove, once they have run:
    /// Terrain Pulse's type and doubled power read it there, before Protean or Libero can ground a
    /// Flying user by changing its type.
    pub fn user_grounded(self) -> Option<bool> {
        (self.0 & Self::GROUNDING_KNOWN != 0).then_some(self.0 & Self::GROUNDED != 0)
    }

    pub fn set_user_grounded(&mut self, grounded: bool) {
        self.0 = self.0 & Self::SMART_TARGET
            | Self::GROUNDING_KNOWN
            | if grounded { Self::GROUNDED } else { 0 };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battle {
    pub rules: Rules,
    /// The chance mode's generator: a seeded one, or a constant for the forced modes.
    pub rng: Rng,
    pub sides: [Side; 2],
    /// What each Pokémon is, shared by every copy of the battle.
    pub sheet: &'static TeamSheet,
    pub field: Field,
    /// Switch-ins and ability states made so far, for [`Side::switch_order`] and
    /// [`Side::ability_order`].
    pub switch_count: u16,
    /// `switch_count` when the turn began: a Pokémon that switched in since then is
    /// `newlySwitched`.
    pub turn_switch_count: u16,
    pub turn: u16,
    pub phase: Phase,
    /// Actions still to run this turn; empty at every decision point.
    pub queue: ActionQueue,
    pub faint_queue: FaintQueue,
    /// The turn's actions have started (Showdown's `midTurn`); a switch request mid-turn resumes
    /// the same turn.
    pub mid_turn: bool,
    /// `battle.lastMove`: the last move used by anyone, for Copycat.
    pub last_move: LastMove,
    /// The Pokémon (a `pokemon_code`, 0 for none) whose move is ignoring the other Pokémon's
    /// breakable abilities (Mold Breaker's `ignoreAbility`) until the move ends.
    pub ability_breaker: u8,
    /// `battle.activeTarget` (a `pokemon_code`, 0 for none): the target the move now in use was
    /// aimed at as it began (after ModifyTarget, before redirection), then each target in turn
    /// as hitStepAccuracy and getSpreadDamage reach it, until the action ends. Unaware only acts
    /// on hits on it.
    pub active_target: u8,
    /// `battle.activePokemon` (a `pokemon_code`, 0 for none): the Pokémon whose move is in use,
    /// from runMove's setActiveMove until the action ends (Mega Sol acts while it has it).
    pub active_pokemon: u8,
    /// `getMoveHitData(move).crit` for the move in use: bit `side * MAX_TEAM + team index` is
    /// set while the last hit on that Pokémon was a critical hit (Anger Point reads it).
    pub crit_hits: u16,
    /// Sparkling Aria's `sparklingaria` volatile, a bit per Pokémon as in `crit_hits`: its
    /// secondary reached the target (not past Shield Dust or Covert Cloak), so onAfterMove
    /// cures the target's burn.
    pub sparkling_aria_hits: u16,
    /// The move in use hits more than once (`move.multihit`: a multi-hit move, Beat Up, or
    /// Parental Bond's second hit), for Berserk.
    pub move_multihit: bool,
    /// Dragon Darts' `smartTarget` and the user's grounding at ModifyMove for the move in use
    /// (see [`MoveFacts`]): one byte, so Battle stays within 992 bytes.
    pub move_facts: MoveFacts,
    /// `move.totalDamage` before the hit now being dealt (Innards Out adds it).
    pub move_total_damage: u32,
    /// Sheer Force's onModifyMove gave the move in use `hasSheerForce`.
    pub move_sheer_force: bool,
    /// Stench's or King's Rock's onModifyMove added a flinch to the move in use: decided once,
    /// so a Mummy or Wandering Spirit that takes Stench away mid-move leaves it (and a multi-hit
    /// move keeps rolling it).
    pub move_stench_flinch: bool,
    /// The Pokémon (a `pokemon_code`, 0 for none) whose move infiltrates (Infiltrator's
    /// `move.infiltrates`: past Substitutes, screens and a foe's Safeguard) until it ends. With
    /// [`Battle::BYPASS_SUB`] added, the move only gets past Substitutes (the champions mod's
    /// Stalwart gives it `flags.bypasssub`).
    pub infiltrator: u8,
    /// The targets (a bit per `pokemon_code - 1`) whose protection the move now in use pierced
    /// (Piercing Drill's and Unseen Fist's `bypassProtect`): it deals them a quarter.
    pub protect_pierced: u16,
    /// The turn's chosen actions in the order they ran ([`poke_lockstep_api::Battle::turn_order`]).
    pub turn_order: TurnOrder,
}

/// The turn's chosen switches, Mega Evolutions and moves in the order they ran, by side and
/// slot (who acted first is evidence of Speed). Not part of the state: equality
/// ignores it, so outcomes that differ only in order still merge.
#[derive(Debug, Clone, Copy, Default)]
pub struct TurnOrder(
    /// The length (bits 0-2), then a 4-bit code an action, `kind << 2 | side << 1 | slot` (kind
    /// 0 a switch, 1 a Mega Evolution, 2 a move): 4 bytes instead of 7.
    u32,
);

impl PartialEq for TurnOrder {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for TurnOrder {}

impl TurnOrder {
    const MAX: u32 = 6;

    fn len(self) -> u32 {
        self.0 & 7
    }

    pub(crate) fn clear(&mut self) {
        self.0 = 0;
    }

    /// Records an action as it runs. A turn has at most six (a move or a switch per slot, a
    /// Mega Evolution per side); anything past that is dropped.
    pub(crate) fn push(&mut self, side: usize, slot: usize, acted: poke_lockstep_api::Acted) {
        let kind = match acted {
            poke_lockstep_api::Acted::Switch => 0,
            poke_lockstep_api::Acted::Mega => 1,
            poke_lockstep_api::Acted::Move => 2,
        };
        let len = self.len();
        if len < Self::MAX {
            self.0 |= ((kind << 2 | side << 1 | slot) as u32) << (3 + 4 * len);
            self.0 += 1;
        }
    }

    pub fn actions(&self) -> impl Iterator<Item = (Player, u8, poke_lockstep_api::Acted)> + '_ {
        (0..self.len()).map(|i| {
            let code = (self.0 >> (3 + 4 * i) & 0xf) as u8;
            let player = if code & 2 == 0 {
                Player::P1
            } else {
                Player::P2
            };
            let acted = match code >> 2 {
                0 => poke_lockstep_api::Acted::Switch,
                1 => poke_lockstep_api::Acted::Mega,
                _ => poke_lockstep_api::Acted::Move,
            };
            (player, code & 1, acted)
        })
    }
}

/// `battle.lastMove`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LastMove {
    #[default]
    None,
    Move(MoveId),
    Struggle,
}

impl Battle {
    /// Added to [`Battle::infiltrator`]'s code: the move gets past Substitutes but does not
    /// infiltrate (a Stalwart user's).
    pub const BYPASS_SUB: u8 = 0x80;
}

impl Battle {
    /// Every outcome of playing `choices` from here, with its probability, equal states merged.
    /// Each draw that can vary is a branch (a chance one of two, a roll one per value); the walk
    /// replays the turn once per branch sequence, so it stops and returns `None` after `limit`
    /// replays. The outcomes keep this battle's generator.
    pub fn outcomes(
        &self,
        choices: [Option<&Choice>; 2],
        limit: usize,
    ) -> Option<Vec<(f64, Battle)>> {
        self.outcomes_counted(choices, limit).0
    }

    /// [`Battle::outcomes`], and the replays it made (at most `limit + 1`): the cost of the
    /// listing, for a caller with a budget.
    pub fn outcomes_counted(
        &self,
        choices: [Option<&Choice>; 2],
        limit: usize,
    ) -> (Option<Vec<(f64, Battle)>>, usize) {
        self.outcomes_grouped(choices, limit, 0, 0)
    }

    /// [`Battle::outcomes_counted`] with each damage roll taken in `rolls` equal bands (1, 2
    /// or 4, a band rolling its middle; 0: every roll, exactly): far fewer outcomes, each an
    /// average of the rolls it stands for (for callers that value positions smoothly in HP). With `rare`
    /// above 0, yes-or-no draws no likelier than one in `rare` either way are not branched on
    /// (`rng::script::start_grouped`): at 16, no critical hits.
    pub fn outcomes_grouped(
        &self,
        choices: [Option<&Choice>; 2],
        limit: usize,
        rolls: u32,
        rare: u32,
    ) -> (Option<Vec<(f64, Battle)>>, usize) {
        use crate::rng::script;
        let mut found: Vec<(f64, Battle)> = Vec::new();
        let mut stack: Vec<Vec<u32>> = vec![Vec::new()];
        let mut replays = 0;
        while let Some(prefix) = stack.pop() {
            replays += 1;
            if replays > limit {
                return (None, replays);
            }
            script::start_grouped(&prefix, rolls, rare);
            let mut battle = *self;
            battle.rng = Rng::scripted();
            poke_lockstep_api::Battle::apply_legal(&mut battle, choices);
            battle.rng = self.rng;
            let made = script::made();
            let probability: f64 = made.iter().map(|&(d, b)| d.probability(b)).product();
            // Every sequence once: after the prefix this replay took branch 0 at each draw, so
            // its children vary one of those draws, keeping the branches before it.
            for j in prefix.len()..made.len() {
                for alt in 1..made[j].0.branches() {
                    let mut next: Vec<u32> = made[..j].iter().map(|&(_, b)| b).collect();
                    next.push(alt);
                    stack.push(next);
                }
            }
            match found.iter_mut().find(|(_, b)| *b == battle) {
                Some((p, _)) => *p += probability,
                None => found.push((probability, battle)),
            }
        }
        (Some(found), replays)
    }
}

impl Battle {
    pub(crate) fn picked(&self, player: Player) -> u8 {
        self.rules
            .picked_team_size
            .min(self.sides[player.index()].team_size)
    }

    fn team_preview_choices(&self, player: Player, out: &mut Vec<Choice>) {
        // Leads are ordered (left and right slots differ); the back of the team is unordered, so it
        // is listed once, in ascending team order.
        let size = self.sides[player.index()].team_size;
        let picked = self.picked(player);
        let leads = picked.min(self.rules.active_per_side);
        let mut order = TeamOrder::new();
        fn extend(order: &mut TeamOrder, size: u8, picked: u8, leads: u8, out: &mut Vec<Choice>) {
            if order.len() == usize::from(picked) {
                out.push(Choice::Team(*order));
                return;
            }
            let in_back = order.len() >= usize::from(leads);
            let start = if in_back && order.len() > usize::from(leads) {
                order[order.len() - 1] + 1
            } else {
                0
            };
            for i in start..size {
                if order.contains(&i) {
                    continue;
                }
                order.push(i);
                extend(order, size, picked, leads, out);
                order.pop();
            }
        }
        extend(&mut order, size, picked, leads, out);
    }

    fn apply_team_preview(&mut self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError> {
        let mut orders = [[0u8; MAX_TEAM]; 2];
        for player in Player::BOTH {
            let Some(Choice::Team(order)) = choices[player.index()] else {
                return Err(ChoiceError(format!("{player:?} must choose a team order")));
            };
            let side = &self.sides[player.index()];
            let picked = usize::from(self.picked(player));
            let valid = order.len() == picked
                && order.iter().all(|&i| i < side.team_size)
                && (0..order.len()).all(|i| !order[..i].contains(&order[i]));
            if !valid {
                return Err(ChoiceError(format!(
                    "{player:?} team order {order:?} is not {picked} distinct team indices"
                )));
            }
            orders[player.index()][..picked].copy_from_slice(order);
        }
        for player in Player::BOTH {
            let picked = self.picked(player);
            let side = &mut self.sides[player.index()];
            side.brought = orders[player.index()];
            side.brought_count = picked;
        }
        self.start_battle();
        Ok(())
    }
}

impl poke_lockstep_api::Battle for Battle {
    fn ovgc_obs_after(
        &self,
        player: Player,
        history: &poke_lockstep_api::ovgc::OvgcHistory,
    ) -> Option<poke_lockstep_api::ovgc::OvgcObs> {
        Some(self.ovgc_observation(player.index(), history))
    }

    fn apply_recorded(
        &mut self,
        choices: [Option<&Choice>; 2],
        history: &mut poke_lockstep_api::ovgc::OvgcHistory,
    ) -> Result<(), ChoiceError> {
        self.apply_recording(choices, history, true)
    }

    fn apply_legal_recorded(
        &mut self,
        choices: [Option<&Choice>; 2],
        history: &mut poke_lockstep_api::ovgc::OvgcHistory,
    ) {
        self.apply_recording(choices, history, false)
            .expect("legal choices are accepted");
    }

    fn new(setup: &BattleSetup) -> Result<Self, SetupError> {
        let rules = Rules::for_format(&setup.format)
            .ok_or_else(|| SetupError(format!("format {} is not supported", setup.format)))?;
        let dex = Dex::get();
        let mut rng = Rng::new(setup.chance);
        let mut sides = Vec::with_capacity(2);
        let mut sheets = Vec::with_capacity(2);
        for (player, team) in setup.teams.iter().enumerate() {
            // Showdown cannot start a battle with fewer Pokémon than active slots.
            let min = usize::from(rules.active_per_side);
            if team.len() < min || team.len() > MAX_TEAM {
                return Err(SetupError(format!(
                    "player {} has {} Pokémon; expected {min} to {MAX_TEAM}",
                    player + 1,
                    team.len()
                )));
            }
            let (team_sheets, mons): (Vec<_>, Vec<_>) = team
                .iter()
                .map(|set| Pokemon::from_set(dex, set, &mut rng))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .unzip();
            let mut padded = [team_sheets[0]; MAX_TEAM];
            padded[..team_sheets.len()].copy_from_slice(&team_sheets);
            sheets.push(padded);
            sides.push(Side::new(&mons));
        }
        Ok(Battle {
            rules,
            rng,
            sides: [sides[0], sides[1]],
            sheet: TeamSheet::intern(TeamSheet {
                sides: [sheets[0], sheets[1]],
                unaware: false,
            }),
            turn: 0,
            phase: Phase::TeamPreview,
            queue: ActionQueue::default(),
            faint_queue: FaintQueue::default(),
            field: Field::default(),
            switch_count: 0,
            turn_switch_count: 0,
            mid_turn: false,
            last_move: LastMove::None,
            ability_breaker: 0,
            active_target: 0,
            active_pokemon: 0,
            crit_hits: 0,
            sparkling_aria_hits: 0,
            move_multihit: false,
            move_facts: MoveFacts::default(),
            move_total_damage: 0,
            move_sheer_force: false,
            move_stench_flinch: false,
            infiltrator: 0,
            protect_pierced: 0,
            turn_order: TurnOrder::default(),
        })
    }

    fn decision(&self) -> Decision {
        match self.phase {
            Phase::TeamPreview => Decision::TeamPreview,
            Phase::Turn => Decision::Turn,
            Phase::Switch { p1, p2 } => Decision::Switch { p1, p2 },
            Phase::Ended { winner } => Decision::Ended { winner },
        }
    }

    fn legal_choices(&self, player: Player, out: &mut Vec<Choice>) {
        match self.phase {
            Phase::TeamPreview => self.team_preview_choices(player, out),
            Phase::Turn => self.turn_choices(player, out),
            Phase::Switch { .. } => self.switch_choices(player, out),
            Phase::Ended { .. } => {}
        }
    }

    /// At a turn, each slot's actions are filtered before they are combined; other decisions
    /// filter the full list (the default's way).
    fn legal_choices_where(
        &self,
        player: Player,
        out: &mut Vec<Choice>,
        keep: &dyn Fn(usize, poke_lockstep_api::SlotAction) -> bool,
    ) {
        match self.phase {
            Phase::Turn => self.turn_choices_where(player, out, keep),
            _ => {
                let start = out.len();
                poke_lockstep_api::Battle::legal_choices(self, player, out);
                let mut i = start;
                out.retain(|choice| {
                    let kept = i < start || poke_lockstep_api::keeps_choice(choice, keep);
                    i += 1;
                    kept
                });
            }
        }
    }

    fn slot_choices(
        &self,
        player: Player,
        out: &mut [Vec<poke_lockstep_api::SlotAction>; 2],
    ) -> bool {
        if self.phase != Phase::Turn {
            return false;
        }
        self.turn_slot_options_into(player.index(), out);
        true
    }

    fn apply(&mut self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError> {
        match self.phase {
            Phase::TeamPreview => self.apply_team_preview(choices),
            Phase::Turn | Phase::Switch { .. } => self.apply_choices(choices),
            Phase::Ended { .. } => Err(ChoiceError("the battle has ended".into())),
        }
    }

    fn apply_legal(&mut self, choices: [Option<&Choice>; 2]) {
        match self.phase {
            Phase::Turn | Phase::Switch { .. } => self.apply_checked_choices(choices),
            _ => {
                poke_lockstep_api::Battle::apply(self, choices).expect("legal choices are accepted")
            }
        }
    }

    fn reseed(&mut self, seed: u64) {
        if self.rng.is_seeded() {
            self.rng = Rng::new(ChanceMode::Seeded { seed });
        }
    }

    fn active_speeds(&self, player: Player) -> [Option<i32>; 2] {
        let side = player.index();
        std::array::from_fn(|slot| {
            let p = *self.sides[side].active.get(slot)?;
            let p = p.filter(|&p| {
                slot < usize::from(self.rules.active_per_side)
                    && self.sides[side].team[usize::from(p)].hp > 0
            })?;
            Some(self.action_speed(side, p))
        })
    }

    fn active_members(&self, player: Player) -> [Option<poke_lockstep_api::ActiveMember>; 2] {
        self.members(player.index())
    }

    fn active_details(
        &self,
        player: Player,
    ) -> Option<[Option<poke_lockstep_api::ActiveDetails>; 2]> {
        Some(self.details(player.index()))
    }

    fn field_summary(&self) -> poke_lockstep_api::FieldSummary {
        self.summary_of_field()
    }

    fn team_members(&self, player: Player) -> [Option<poke_lockstep_api::TeamMember>; 6] {
        self.living_members(player.index())
    }

    fn move_estimate(
        &self,
        (attacker, a, a_mega): (Player, u8, bool),
        index: u8,
        (defender, d, d_mega): (Player, u8, bool),
    ) -> Option<poke_lockstep_api::HitEstimate> {
        self.estimate_move(
            (attacker.index(), a, a_mega),
            index,
            (defender.index(), d, d_mega),
        )
    }

    fn damage_and_move_estimates(
        &self,
        (attacker, a, a_mega): (Player, u8, bool),
        (defender, d, d_mega): (Player, u8, bool),
    ) -> (
        Option<poke_lockstep_api::DamageEstimate>,
        [Option<poke_lockstep_api::HitEstimate>; 4],
    ) {
        self.estimate_damage_and_moves((attacker.index(), a, a_mega), (defender.index(), d, d_mega))
    }

    fn move_estimates(
        &self,
        (attacker, a, a_mega): (Player, u8, bool),
        (defender, d, d_mega): (Player, u8, bool),
    ) -> Option<[Option<(u8, poke_lockstep_api::HitEstimate)>; 4]> {
        self.estimate_moves((attacker.index(), a, a_mega), (defender.index(), d, d_mega))
    }

    fn harms_ally(&self, player: Player, slot: u8, index: u8) -> Option<bool> {
        self.only_harms_ally(player.index(), usize::from(slot), index)
    }

    fn pivots(&self, player: Player, slot: u8, index: u8) -> Option<bool> {
        self.self_switches(player.index(), usize::from(slot), index)
    }

    fn spoils_ally(&self, player: Player, slot: u8, index: u8) -> Option<bool> {
        self.only_spoils_ally(player.index(), usize::from(slot), index)
    }

    fn move_traits(
        &self,
        player: Player,
        slot: u8,
        index: u8,
    ) -> Option<poke_lockstep_api::MoveTraits> {
        self.traits_now(player.index(), usize::from(slot), index)
    }

    fn member_move_traits(
        &self,
        player: Player,
        member: u8,
        index: u8,
    ) -> Option<poke_lockstep_api::MoveTraits> {
        (usize::from(member) < self.sides[player.index()].team.len())
            .then(|| self.member_traits(player.index(), member, index))
            .flatten()
    }

    fn eval_state(&self) -> Option<poke_lockstep_api::EvalState> {
        Some(self.eval_view())
    }

    fn member_sheet(&self, player: Player, member: u8) -> Option<poke_lockstep_api::MemberSheet> {
        (member < self.sides[player.index()].team_size)
            .then(|| self.sheet_names(player.index(), member))
    }

    fn move_fails(
        &self,
        player: Player,
        slot: u8,
        index: u8,
        target: i8,
    ) -> Option<poke_lockstep_api::Fails> {
        self.fails_now(player.index(), usize::from(slot), index, target)
    }

    fn turn_order(&self) -> Option<Vec<(Player, u8, poke_lockstep_api::Acted)>> {
        Some(self.turn_order.actions().collect())
    }

    fn damage_estimate(
        &self,
        (attacker, a, a_mega): (Player, u8, bool),
        (defender, d, d_mega): (Player, u8, bool),
    ) -> Option<poke_lockstep_api::DamageEstimate> {
        self.estimate_damage((attacker.index(), a, a_mega), (defender.index(), d, d_mega))
    }

    fn side_summary(&self, player: Player) -> poke_lockstep_api::SideSummary {
        let side = &self.sides[player.index()];
        let mut summary = poke_lockstep_api::SideSummary::default();
        for p in side.in_battle() {
            let mon = &side.team[usize::from(p)];
            if mon.hp > 0 {
                summary.alive += 1;
                summary.hp_fraction += f64::from(mon.hp) / f64::from(mon.max_hp().max(1));
                summary.statused += u8::from(mon.status != Status::None);
            }
        }
        for slot in 0..usize::from(self.rules.active_per_side) {
            if side.active[slot].is_some() {
                summary.boosts += side.slots[slot].boosts.iter().sum::<i8>();
            }
        }
        summary.screens = [
            side.tailwind,
            side.reflect,
            side.light_screen,
            side.aurora_veil,
            side.safeguard,
        ]
        .iter()
        .filter(|&&turns| turns > 0)
        .count() as u8;
        summary.hazards = side.hazards.in_order().count() as u8;
        summary
    }

    fn dump(&self) -> StateDump {
        let dex = Dex::get();
        let mut sides = [
            self.sides[0].dump(dex, self.rules, &self.sheet.sides[0]),
            self.sides[1].dump(dex, self.rules, &self.sheet.sides[1]),
        ];
        // A trapper's `trapper` volatile lasts while a Pokémon it trapped is on the field.
        for side in 0..2 {
            for slot in 0..usize::from(self.rules.active_per_side) {
                let trapper = self.sides[side].slots[slot].volatiles.traps.trapped_by();
                if self.sides[side].active[slot].is_none()
                    || trapper == 0
                    || trapper == Traps::ALONE
                {
                    continue;
                }
                let (s, p) = pokemon_from_code(trapper);
                if let Some(dump) = sides[s].pokemon.get_mut(&p)
                    && self.sides[s].active.contains(&Some(p))
                {
                    dump.volatiles.insert("trapper".into(), BTreeMap::new());
                }
            }
        }
        for (side, side_dump) in sides.iter_mut().enumerate() {
            for slot in 0..usize::from(self.rules.active_per_side) {
                let Some(p) = self.sides[side].active[slot] else {
                    continue;
                };
                let Some(dump) = side_dump.pokemon.get_mut(&p) else {
                    continue;
                };
                let order = self.sides[side].slots[slot].volatiles.order;
                let present = self.volatile_mask(side, slot);
                let mut codes: Vec<usize> = (0..VOLATILE_IDS.len())
                    .filter(|&c| present >> c & 1 != 0)
                    .collect();
                codes.sort_by_key(|&c| order.rank(c));
                // A two-turn move's own volatile is named after the move.
                let move_volatile = dump
                    .volatiles
                    .keys()
                    .find(|id| !VOLATILE_IDS.contains(&id.as_str()))
                    .cloned();
                dump.volatile_order = codes
                    .into_iter()
                    .filter_map(|c| match VOLATILE_IDS[c] {
                        "chargemove" => move_volatile.clone(),
                        id => Some(id.to_string()),
                    })
                    .collect();
            }
        }
        StateDump {
            version: DUMP_VERSION,
            turn: u32::from(self.turn),
            sides,
            field: FieldDump {
                pseudo_weather: [
                    ("trickroom", self.field.trick_room),
                    ("fairylock", self.field.fairy_lock),
                    ("gravity", self.field.gravity),
                    ("wonderroom", self.field.wonder_room),
                    ("magicroom", self.field.magic_room),
                ]
                .into_iter()
                .filter(|&(_, turns)| turns > 0)
                .map(|(id, turns)| (id.to_string(), Some(turns)))
                .collect(),
                weather: self.field.weather.showdown_id().map(String::from),
                terrain: self.field.terrain.showdown_id().map(String::from),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poke_lockstep_api::Battle as _;

    impl Volatiles {
        /// Sets the volatile with this [`VOLATILE_IDS`] id, and nothing else.
        fn set_present_for_test(&mut self, id: &str) {
            if let Some(one) = OneTurn::from_id(id) {
                self.one_turn.insert(one);
                return;
            }
            let (l, g, a, t) = (
                &mut self.locks,
                &mut self.lingering,
                &mut self.assorted,
                &mut self.traps,
            );
            match id {
                "twoturnmove" => self.charging.set_two_turn(1),
                "chargemove" => self.charging.set_move(Some(0), 0, 0),
                "mustrecharge" => self.must_recharge = 1,
                "stall" => self.set_stall_power(1),
                "allyswitch" => self.ally_switch_power = 1,
                "glaiverush" => self.set_glaive_rush(true),
                "noretreat" => self.set_no_retreat(true),
                "powertrick" => self.set_power_trick(true),
                "smackdown" => self.set_smack_down(true),
                "gastroacid" => self.set_gastro_acid(true),
                "unburden" => self.set_unburden(true),
                "flashfire" => self.set_flash_fire(true),
                "substitute" => self.substitute = 2,
                "lockedmove" => self.rampage.set_locked(1),
                "uproar" => self.rampage.set_uproar(1, 0),
                "confusion" => self.confusion = 1,
                "taunt" => l.set_taunt(1),
                "encore" => l.set_encore(1, 0),
                "disable" => l.set_disable(1, 0),
                "throatchop" => l.set_throat_chop(1),
                "healblock" => l.set_heal_block(1),
                "torment" => l.set_torment(true),
                "imprison" => l.set_imprison(true),
                "leechseed" => g.set_leech_seed(1),
                "saltcure" => g.set_salt_cure(true),
                "aquaring" => g.set_aqua_ring(true),
                "ingrain" => g.set_ingrain(true),
                "curse" => g.set_curse(true),
                "destinybond" => g.set_destiny_bond(true),
                "focusenergy" => a.set_focus_energy(true),
                "dragoncheer" => a.set_dragon_cheer(1),
                "charge" => a.set_charge(true),
                "minimize" => a.set_minimize(true),
                "attract" => a.set_attract(1),
                "choicelock" => a.set_choice_lock(Some(0)),
                "stockpile" => a.set_stockpile((1, 0, 0)),
                "lockon" => a.set_lock_on(1, 0),
                "magnetrise" => a.set_magnet_rise(1),
                "electrify" => a.set_electrify(true),
                "trapped" => t.set_trapped_by(1),
                "octolock" => t.set_octolock(1),
                "partiallytrapped" => t.set_bind(1, 1),
                "syrupbomb" => g.set_syrup_bomb(1, (0, 0)),
                "yawn" => g.set_yawn(1),
                "perishsong" => g.set_perish_song(1),
                "metronome" => a.set_metronome(true),
                "commanding" => g.set_commanding(true),
                "commanded" => g.set_commanded(Lingering::ORDER_UP_ATK),
                _ => panic!("no setter for {id}"),
            }
        }
    }

    #[test]
    fn field_volatiles_have_their_codes() {
        for (i, (volatile, id)) in OneTurn::ALL.iter().enumerate() {
            assert_eq!(volatile.0, 1 << i);
            assert_eq!(VOLATILE_IDS[i], *id);
        }
        for (i, id) in FIELD_VOLATILES.iter().enumerate() {
            assert_eq!(VOLATILE_IDS[field_code(i)], *id);
        }
    }

    #[test]
    fn no_volatiles_present_fast_path_agrees() {
        // `present` returns 0 without testing fields when all but `order` equal EMPTY's; the
        // field-by-field answer for EMPTY must be 0 too, whatever the order holds.
        assert_eq!(Volatiles::EMPTY.present_by_field(), 0);
        let mut ordered = Volatiles::EMPTY;
        ordered.order = VolatileOrder([3; 12]);
        assert_eq!(ordered.present(), 0);
        assert_eq!(ordered.present_by_field(), 0);
        // One volatile set: the fast path does not apply.
        let mut confused = Volatiles::EMPTY;
        confused.confusion = 2;
        assert_ne!(confused.present(), 0);
        assert_eq!(confused.present(), confused.present_by_field());
        // What the shortcut leaves out is no volatile: a last move and target, Fling,
        // Illusion and Trace's seek, the counter and duration fields.
        let mut moved = Volatiles::EMPTY;
        moved.locks.set_last_move(3);
        moved.locks.set_last_move_target(-1);
        moved.assorted.set_fling(true);
        moved.assorted.set_illusion(true);
        moved.assorted.set_trace_seek(true);
        moved.set_stall_duration(2);
        moved.ally_switch_duration = 2;
        moved.counter_slot = 3;
        moved.counter_damage = 100;
        moved.set_lost_focus(true);
        moved.helping_hand_restarts = 1;
        assert_eq!(moved.unread_cleared(), 0);
        assert_eq!(moved.present_by_field(), 0);
        // Each volatile alone takes the long way, and finds itself.
        for (code, id) in VOLATILE_IDS.iter().enumerate() {
            if code == TRAPPER {
                continue;
            }
            let mut one = moved;
            one.set_present_for_test(id);
            assert_ne!(one.unread_cleared(), 0, "{id}");
            assert_eq!(one.present(), 1 << code, "{id}");
        }
    }

    fn set(species: &str, moves: &[&str]) -> PokemonSet {
        PokemonSet {
            species: species.into(),
            item: None,
            ability: "No Ability".into(),
            moves: moves.iter().map(|m| m.to_string()).collect(),
            nature: "Hardy".into(),
            stat_points: Default::default(),
            level: 50,
            gender: None,
            extra: Default::default(),
        }
    }

    fn setup(format: &str, size: usize) -> BattleSetup {
        let pool = [
            set("Garchomp", &["Dragon Claw", "Earthquake"]),
            set("Sylveon", &["Hyper Voice"]),
            set("Incineroar", &["Dragon Claw"]),
            set("Gyarados", &["Aqua Tail"]),
            set("Venusaur", &["Seed Bomb"]),
            set("Kingambit", &["Kowtow Cleave"]),
        ];
        let team = pool[..size].to_vec();
        BattleSetup {
            format: format.into(),
            chance: ChanceMode::Min,
            teams: [team.clone(), team],
        }
    }

    #[test]
    fn a_step_records_openvgcengines_events_and_turns_active() {
        use poke_lockstep_api::SlotAction;
        use poke_lockstep_api::ovgc::{OvgcHistory, event, mon};
        // What a comparison with openVGCengine's own encoder checks, in small.
        let mut battle = Battle::new(&setup(crate::FORMAT, 4)).unwrap();
        let team = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&team), Some(&team)]).unwrap();
        let mv = |index| SlotAction::Move {
            index,
            target: 0,
            gimmick: poke_lockstep_api::choice::Gimmick::None,
        };
        let p1 = Choice::Slots([mv(1), mv(0)]); // Earthquake, Hyper Voice
        let p2 = Choice::Slots([SlotAction::Switch { team_index: 2 }, mv(0)]);
        let mut history = OvgcHistory::default();
        battle
            .apply_recording([Some(&p1), Some(&p2)], &mut history, true)
            .unwrap();
        // Incineroar comes in; Earthquake (its first target in order is the ally) knocks it out;
        // Hyper Voice knocks out the other Sylveon before it moves (no event for it).
        let events = history.events();
        let summary: Vec<_> = events.iter().map(|e| (e.kind, e.actor, e.target)).collect();
        assert_eq!(
            summary,
            [
                (event::SWITCH, Some((1, 2)), Some((1, 0))),
                (event::MOVE, Some((0, 0)), Some((0, 1))),
                (event::FAINT, Some((1, 2)), None),
                (event::MOVE, Some((0, 1)), Some((1, 1))),
                (event::FAINT, Some((1, 1)), None),
            ]
        );
        assert!(
            events
                .iter()
                .filter(|e| e.kind == event::MOVE)
                .all(|e| e.outcome == 1)
        );
        // Player 1's view: the switch-in is foe token 8, right-aligned at the end of the rows.
        let o = battle.ovgc_observation(0, &history);
        let k = poke_lockstep_api::ovgc::HISTORY - events.len();
        assert!(o.history[..k].iter().all(|r| *r == [0; 5]));
        let row = events.iter().position(|e| e.kind == event::SWITCH).unwrap() + k;
        assert_eq!(o.history[row], [2, 8, 6, 0, 0]);
        assert!(o.history_moves.iter().any(|m| m == "earthquake"));
        // Turns active: player 2 replaces its two before the next turn begins, so player 1's
        // leads are still at their first.
        assert_eq!(o.mon_features[0][mon::TURNS_ACTIVE], 1.0 / 5.0);
        assert_eq!(o.mon_features[1][mon::TURNS_ACTIVE], 1.0 / 5.0);
    }

    #[test]
    fn the_state_is_small_enough_to_copy_cheaply() {
        // The budget is 1,024 bytes. A packing pass squeezed Battle to 960 for the Reg M-D
        // update, and the bound holds it there so the 64 freed bytes stay visible: a change that
        // needs them raises the bound (never past 1,024) and says what took them. 976:
        // `attacked_by`'s gotAttacked record and knownType, 2 bytes a slot plus padding.
        // 992 (Reg M-D items): `ActiveState::item_data`, 4 bytes a slot (Mirror Herb's noted raises, and
        // Weakness Policy's super-effective mark).
        let size = std::mem::size_of::<Battle>();
        assert!(size <= 992, "Battle is {size} bytes");
    }

    #[test]
    fn active_speeds_follow_turn_order_and_flip_under_trick_room() {
        let mut s = setup(crate::FORMAT, 4);
        // Leads: Garchomp (base Speed 102) and Sylveon (60, with Trick Room) on both sides.
        for side in 0..2 {
            s.teams[side][1] = set("Sylveon", &["Trick Room", "Hyper Voice"]);
        }
        let mut battle = Battle::new(&s).unwrap();
        let team = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&team), Some(&team)]).unwrap();
        let [chomp, sylveon] = battle.active_speeds(Player::P1).map(Option::unwrap);
        assert!(chomp > sylveon && sylveon > 0, "{chomp} {sylveon}");
        assert_eq!(
            battle.active_speeds(Player::P2),
            [Some(chomp), Some(sylveon)]
        );
        // P1's Sylveon sets Trick Room; Garchomp attacks the foe Sylveon with Dragon Claw.
        let attack = poke_lockstep_api::SlotAction::Move {
            index: 0,
            target: 2,
            gimmick: poke_lockstep_api::choice::Gimmick::None,
        };
        let trick_room = poke_lockstep_api::SlotAction::Move {
            index: 0,
            target: 0,
            gimmick: poke_lockstep_api::choice::Gimmick::None,
        };
        let p1 = Choice::Slots([attack, trick_room]);
        let p2 = Choice::Slots([
            attack,
            poke_lockstep_api::SlotAction::Move {
                index: 1,
                target: 0,
                gimmick: poke_lockstep_api::choice::Gimmick::None,
            },
        ]);
        battle.apply([Some(&p1), Some(&p2)]).unwrap();
        assert!(battle.field.trick_room > 0);
        let [chomp_tr, sylveon_tr] = battle.active_speeds(Player::P1).map(Option::unwrap);
        assert!(sylveon_tr > chomp_tr, "{chomp_tr} {sylveon_tr}");
        assert_eq!((chomp_tr, sylveon_tr), (-chomp, -sylveon));
    }

    #[test]
    fn turn_order_lists_switches_then_mega_then_moves_by_speed() {
        // P1's Garchomp and Sylveon protect; P2's Gardevoir Mega Evolves and
        // protects while Kingambit switches out for Gyarados.
        let protect = |gimmick| poke_lockstep_api::SlotAction::Move {
            index: 0,
            target: 0,
            gimmick,
        };
        let none = poke_lockstep_api::choice::Gimmick::None;
        let mut gardevoir = set("Gardevoir", &["Protect"]);
        gardevoir.item = Some("Gardevoirite".into());
        let s = BattleSetup {
            format: crate::FORMAT.into(),
            chance: ChanceMode::Min,
            teams: [
                vec![set("Garchomp", &["Protect"]), set("Sylveon", &["Protect"])],
                vec![
                    gardevoir,
                    set("Kingambit", &["Protect"]),
                    set("Gyarados", &["Protect"]),
                ],
            ],
        };
        let mut battle = Battle::new(&s).unwrap();
        assert_eq!(battle.turn_order(), Some(vec![]));
        battle
            .apply([
                Some(&Choice::team(&[0, 1])),
                Some(&Choice::team(&[0, 1, 2])),
            ])
            .unwrap();
        let p1 = Choice::Slots([protect(none), protect(none)]);
        let p2 = Choice::Slots([
            protect(poke_lockstep_api::choice::Gimmick::Mega),
            poke_lockstep_api::SlotAction::Switch { team_index: 2 },
        ]);
        battle.apply([Some(&p1), Some(&p2)]).unwrap();
        // The moves in order of the speeds after the turn (Mega Gardevoir's), all distinct.
        let by_speed = |battle: &Battle, movers: &[(Player, u8)]| {
            let mut movers: Vec<(i32, Player, u8)> = movers
                .iter()
                .map(|&(p, slot)| (battle.active_speeds(p)[usize::from(slot)].unwrap(), p, slot))
                .collect();
            movers.sort_by_key(|m| -m.0);
            assert!(movers.windows(2).all(|w| w[0].0 > w[1].0), "{movers:?}");
            movers
                .into_iter()
                .map(|(_, p, slot)| (p, slot, poke_lockstep_api::Acted::Move))
                .collect::<Vec<_>>()
        };
        let mut expected = vec![
            (Player::P2, 1, poke_lockstep_api::Acted::Switch),
            (Player::P2, 0, poke_lockstep_api::Acted::Mega),
        ];
        expected.extend(by_speed(
            &battle,
            &[(Player::P1, 0), (Player::P1, 1), (Player::P2, 0)],
        ));
        assert_eq!(battle.turn_order(), Some(expected));
        // Not part of the state: a battle with another order is the same battle.
        let mut other = battle;
        other.turn_order.clear();
        assert_eq!(other, battle);
        // The next turn starts over: four moves.
        let p2 = Choice::Slots([protect(none), protect(none)]);
        battle.apply([Some(&p1), Some(&p2)]).unwrap();
        let all = [
            (Player::P1, 0),
            (Player::P1, 1),
            (Player::P2, 0),
            (Player::P2, 1),
        ];
        assert_eq!(battle.turn_order(), Some(by_speed(&battle, &all)));
    }

    #[test]
    fn unsupported_effects_are_refused_at_setup() {
        let mut s = setup(crate::FORMAT, 4);
        s.teams[0][0].item = Some("Ring Target".into());
        assert!(Battle::new(&s).is_err());
        let mut s = setup(crate::FORMAT, 4);
        s.teams[1][2].ability = "Wonder Guard".into();
        assert!(Battle::new(&s).is_err());
        assert!(Battle::new(&setup("gen9ou", 4)).is_err());
    }

    #[test]
    fn a_side_offers_one_mega_evolution_at_a_time() {
        let mut s = setup(crate::FORMAT, 4);
        for side in 0..2 {
            s.teams[side][0] = set("Manectric", &["Protect"]);
            s.teams[side][0].item = Some("Manectite".into());
            s.teams[side][1] = set("Charizard", &["Roost"]);
            s.teams[side][1].item = Some("Charizardite Y".into());
        }
        let mut battle = Battle::new(&s).unwrap();
        let team = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&team), Some(&team)]).unwrap();
        let megas = |c: &Choice| match c {
            Choice::Slots(slots) => slots
                .iter()
                .filter(|a| {
                    matches!(
                        a,
                        poke_lockstep_api::SlotAction::Move {
                            gimmick: poke_lockstep_api::choice::Gimmick::Mega,
                            ..
                        }
                    )
                })
                .count(),
            Choice::Team(_) => 0,
        };
        let mut out = Vec::new();
        battle.legal_choices(Player::P1, &mut out);
        assert!(out.iter().any(|c| megas(c) == 1));
        assert!(out.iter().all(|c| megas(c) <= 1));
        // Once one has Mega Evolved, neither is offered it again.
        let pick = *out.iter().find(|c| megas(c) == 1).unwrap();
        let plain = *out.iter().find(|c| megas(c) == 0).unwrap();
        battle.apply([Some(&pick), Some(&plain)]).unwrap();
        out.clear();
        battle.legal_choices(Player::P1, &mut out);
        assert!(out.iter().all(|c| megas(c) == 0));
        out.clear();
        battle.legal_choices(Player::P2, &mut out);
        assert!(out.iter().any(|c| megas(c) == 1));
    }

    #[test]
    fn a_mega_evolution_asked_for_outside_a_turn_is_the_turns_own() {
        let mut s = setup(crate::FORMAT, 4);
        for side in 0..2 {
            s.teams[side][0] = set("Manectric", &["Protect"]);
            s.teams[side][0].item = Some("Manectite".into());
            s.teams[side][1] = set("Charizard", &["Protect"]);
            s.teams[side][1].item = Some("Charizardite Y".into());
            // On the bench: it cannot be asked for.
            s.teams[side][2] = set("Garchomp", &["Protect"]);
            s.teams[side][2].item = Some("Garchompite Z".into());
        }
        let mut battle = Battle::new(&s).unwrap();
        let team = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&team), Some(&team)]).unwrap();
        assert_eq!(battle.field_summary().weather, 0);
        assert!(battle.mega_evolved_now(Player::P1, 2).is_none());
        assert!(battle.mega_evolved_now(Player::P1, 3).is_none());
        let sun = battle
            .mega_evolved_now(Player::P1, 1)
            .expect("Charizard can");
        // Drought came with the forme; the side's one Mega Evolution is used.
        assert_eq!(sun.field_summary().weather, 2);
        assert!(sun.team_members(Player::P1)[1].is_some_and(|m| m.mega));
        assert!(sun.mega_evolved_now(Player::P1, 0).is_none());
        assert!(sun.mega_evolved_now(Player::P2, 1).is_some());
        // As the turn does it: Charizard Mega Evolving with Protect leaves the same forme
        // and weather.
        let mut out = Vec::new();
        battle.legal_choices(Player::P1, &mut out);
        let mega = *out
            .iter()
            .find(|c| {
                matches!(
                    c,
                    Choice::Slots([
                        _,
                        poke_lockstep_api::SlotAction::Move {
                            gimmick: poke_lockstep_api::choice::Gimmick::Mega,
                            ..
                        }
                    ])
                )
            })
            .unwrap();
        out.clear();
        battle.legal_choices(Player::P2, &mut out);
        let plain = *out
            .iter()
            .find(|c| {
                matches!(c, Choice::Slots(slots) if slots.iter().all(|a| matches!(a, poke_lockstep_api::SlotAction::Move { gimmick: poke_lockstep_api::choice::Gimmick::None, .. })))
            })
            .unwrap();
        let mut played = battle;
        played.apply([Some(&mega), Some(&plain)]).unwrap();
        assert_eq!(played.field_summary().weather, 2);
        assert_eq!(
            played.active_members(Player::P1)[1].map(|m| m.mega),
            sun.active_members(Player::P1)[1].map(|m| m.mega)
        );
        // The battle asked is untouched.
        assert_eq!(battle.field_summary().weather, 0);
        assert!(battle.team_members(Player::P1)[1].is_some_and(|m| !m.mega));
    }

    #[test]
    fn team_preview_choices_order_leads_but_not_the_back() {
        let battle = Battle::new(&setup(crate::FORMAT, 6)).unwrap();
        let mut out = Vec::new();
        battle.legal_choices(Player::P1, &mut out);
        // 6 x 5 ordered leads, times 4-choose-2 back pairs.
        assert_eq!(out.len(), 180);
        assert!(out.contains(&Choice::team(&[1, 0, 2, 3])));
        assert!(!out.contains(&Choice::team(&[1, 0, 3, 2])));

        let singles = Battle::new(&setup(crate::BSS_FORMAT, 6)).unwrap();
        out.clear();
        singles.legal_choices(Player::P2, &mut out);
        // 6 leads, times 5-choose-2 back pairs.
        assert_eq!(out.len(), 60);
    }

    #[test]
    fn teams_smaller_than_the_active_slots_are_refused() {
        assert!(Battle::new(&setup(crate::FORMAT, 1)).is_err());
        assert!(Battle::new(&setup(crate::FORMAT, 2)).is_ok());
        assert!(Battle::new(&setup(crate::BSS_FORMAT, 1)).is_ok());
    }

    #[test]
    fn small_teams_bring_everyone() {
        let battle = Battle::new(&setup(crate::FORMAT, 3)).unwrap();
        let mut out = Vec::new();
        battle.legal_choices(Player::P1, &mut out);
        assert_eq!(out.len(), 6); // 3 x 2 ordered leads, one Pokémon in the back.
    }

    #[test]
    fn a_bad_team_order_is_rejected_without_changing_the_battle() {
        let mut battle = Battle::new(&setup(crate::FORMAT, 6)).unwrap();
        let before = battle;
        let good = Choice::team(&[0, 1, 2, 3]);
        let bad = Choice::team(&[0, 0, 2, 3]);
        assert!(battle.apply([Some(&good), Some(&bad)]).is_err());
        assert_eq!(battle, before);
    }
}

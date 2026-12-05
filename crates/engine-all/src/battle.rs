//! Battle state and the [`poke_lockstep_api::Battle`] implementation.
//!
//! The whole state is `Copy`: a fixed number of Pokémon slots, small integers and ids into the
//! dex, so copying a battle for search is a plain memory copy.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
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
use crate::formats::{self, BattleRules};
use crate::rng::Rng;
use crate::support::{is_supported_ability_in, is_supported_item, unsupported_reason_in};
use crate::turn::{ActionQueue, FaintQueue};
use crate::types::Type;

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
    /// The data of the format's mod.
    pub dex: DexRef,
    pub generation: u8,
    /// Whether players pick their team order before turn 1: the Team Preview rule or the format's
    /// own onTeamPreview (Draft Factory, under '!Team Preview'), or a picked team size without
    /// them (VGC 2010: Showdown's runPickTeam still asks). Without, each side
    /// brings its whole team in submitted order.
    pub team_preview: bool,
    /// The format's rules that change battles (Sleep Clause Mod, Terastal Clause, ...).
    pub battle_rules: BattleRules,
}

/// The mods whose formats engine-all plays so far: a gen's mod joins when its port starts, so
/// no battle runs one gen's mechanics on another's data unnoticed.
/// gen7sm (VGC 2017) is gen 7 with data changes only (data/mods/gen7sm: three moves and six
/// Z-Crystals Future, hidden abilities unreleased), so it plays as gen 7 on its own data;
/// gen5bw1 (BW1 OU) likewise as gen 5 (data/mods/gen5bw1: ten items Unobtainable, hidden
/// abilities unreleased, its own learnsets and tiers), and gen6xy (VGC 2014) as gen 6
/// (data/mods/gen6xy: the OR/AS Megas, moves and Primal orbs Future, five berries and the Eon
/// Mega Stones Unobtainable, hidden abilities unreleased), and gen4pt (Platinum OU, VGC 2009)
/// as gen 4 (data/mods/gen4pt: its own learnsets and tiers, Pichu-Spiky-eared Future; scripts.ts
/// only inherits gen4). gen9predlc (VGC 2023 Reg C, D, on
/// gen9dlc1) and gen8dlc1 (VGC 2020) override a few handlers too: [`Battle::gen9_predlc`],
/// [`Battle::gen8_dlc1`]; so do gen3rs (ADV 200) and gen3frlg (FRLG OU), the contact status
/// abilities ([`Battle::gen3_rs_frlg`]), with their own items, learnsets and tiers.
pub const ENABLED_MODS: [&str; 18] = [
    "champions",
    "gen9",
    "gen9predlc",
    "gen8",
    "gen8dlc1",
    "gen7",
    "gen7sm",
    "gen6",
    "gen6xy",
    "gen5",
    "gen5bw1",
    "gen4",
    "gen4pt",
    "gen3",
    "gen3rs",
    "gen3frlg",
    "gen2",
    "gen1",
];

/// The sleek engine's formats (Reg M-C), which keep its legal-pool file ([`Dex::champions`]) so
/// their ids and behaviour cannot move. The other Champions formats get the champions mod's whole
/// dex: its Custom Games and NatDex Draft allow more than Reg M-C.
pub const REG_MC_FORMATS: [&str; 3] = [
    "gen9championsvgc2026regmc",
    "gen9championsvgc2026regmcbo3",
    "gen9championsbssregmc",
];

impl Rules {
    /// The rules of an in-scope format (data/all/formats.json), enabled or not.
    pub fn for_format(format: &str) -> Option<Rules> {
        let entry = formats::get(format)?;
        let dex = if REG_MC_FORMATS.contains(&format) {
            Dex::champions()
        } else {
            Dex::for_mod(&entry.module)?
        };
        Some(Rules {
            active_per_side: if entry.game_type == "doubles" { 2 } else { 1 },
            picked_team_size: entry.picked_team_size.unwrap_or(MAX_TEAM as u8),
            dex: DexRef(dex),
            generation: entry.generation,
            team_preview: entry.team_preview || entry.picked_team_size.is_some(),
            battle_rules: entry.battle_rules,
        })
    }

    /// The stat formula of the format's mod: Champions' own (under Level Clause Mod, its
    /// level-based one), else the standard one (in a Custom Game, without the nature's 16-bit
    /// truncation).
    pub fn stat_formula(&self) -> calc::StatFormula {
        if self.dex.0.champions && self.battle_rules.has("levelclausemod") {
            calc::StatFormula::ChampionsLevel
        } else if self.dex.0.champions {
            calc::StatFormula::Champions
        } else if self.math_trunc() {
            calc::StatFormula::CustomGame
        } else {
            calc::StatFormula::Standard
        }
    }

    /// `canTerastallize`: gen 9 only (not Champions), not under Terastal Clause, and not for a
    /// Pokémon that can Mega Evolve (decided when the battle starts) or, in National Dex, one
    /// that starts as a Mega, Primal or Ultra forme (natdexmod's onBegin, rulesets.ts); once
    /// one Pokémon of a side has Terastallized (`tera_used`), none of its team can. Under the
    /// Tera Captain rule (Draft Factory's onBegin, config/formats.ts) only a set marked
    /// `teraCaptain` can; the others' `canTerastallize` is null for the battle.
    pub fn can_terastallize(&self, sheet: &PokemonSheet, tera_used: bool) -> bool {
        let species = self.dex.0.species(sheet.species);
        self.generation == 9
            && !self.dex.0.champions
            && !self.battle_rules.has("terastalclause")
            && (sheet.tera_captain || !self.battle_rules.has("teracaptain"))
            && !tera_used
            && sheet.mega.is_none_or(|m| m.primal)
            // A Z-Crystal holder cannot (canTerastallize's `getItem().zMove`).
            && sheet
                .item
                .is_none_or(|id| self.dex.0.item(id).effect != crate::dex::ItemEffect::ZCrystal)
            && !(self.battle_rules.has("natdexmod") && (species.is_mega || species.primal_or_ultra))
    }

    /// Whether the format's Pokémon may Dynamax at all: `Side.dynamaxUsed` starts false only in
    /// gen 8 (sim/side.ts), and Dynamax Clause's onBegin sets it on both sides.
    pub fn dynamax_allowed(&self) -> bool {
        self.generation == 8 && !self.battle_rules.has("dynamaxclause")
    }

    /// The format's `battle.trunc` is Math.trunc (the Custom Games: formats.js BATTLE_OVERRIDES),
    /// so Showdown's `trunc(num, bits)` ignores the bits: no 13-bit action speed, 16-bit nature
    /// or damage truncation.
    pub fn math_trunc(&self) -> bool {
        self.battle_rules.has("mathtrunc")
    }

    /// Whether engine-all plays the format yet ([`ENABLED_MODS`]).
    pub fn enabled(format: &str) -> bool {
        formats::get(format).is_some_and(|f| ENABLED_MODS.contains(&f.module.as_str()))
    }
}

/// A battle's [`Dex`], compared by address: there is one per mod.
#[derive(Clone, Copy)]
pub struct DexRef(pub &'static Dex);

impl PartialEq for DexRef {
    fn eq(&self, other: &DexRef) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for DexRef {}

impl fmt::Debug for DexRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Dex({})", self.0.meta.format_id)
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

    /// The status a `status as u8` names (gen 1's status at a faint).
    pub fn from_code(code: u8) -> Status {
        [
            Status::None,
            Status::Burn,
            Status::Paralysis,
            Status::Sleep,
            Status::Freeze,
            Status::Poison,
            Status::Toxic,
            Status::Fainted,
        ]
        .get(usize::from(code))
        .copied()
        .unwrap_or(Status::None)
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
pub struct OneTurn(u32);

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
    /// Protect variants that punish contact with a burn and -1 Speed, letting status moves
    /// through as King's Shield does.
    pub const BURNING_BULWARK: OneTurn = OneTurn(65536);
    pub const SILK_TRAP: OneTurn = OneTurn(131072);
    /// Obstruct: as King's Shield, with -2 Defense to a contact move's user.
    pub const OBSTRUCT: OneTurn = OneTurn(262144);
    /// Magic Coat: the Pokémon sends reflectable moves back (see
    /// [`Volatiles::magic_coat_prankster`]).
    pub const MAGIC_COAT: OneTurn = OneTurn(524288);
    /// Shell Trap's, added before the turn's moves (its priorityChargeCallback): a foe's
    /// physical move hitting the Pokémon sets [`Volatiles::shell_trap_hit`] and moves its Shell
    /// Trap up.
    pub const SHELL_TRAP: OneTurn = OneTurn(1048576);
    /// Max Guard's `maxguard` (gen 8): as Protect, but it also stops Max Moves and status moves
    /// (all but a few), and Feint does not break it.
    pub const MAX_GUARD: OneTurn = OneTurn(2097152);
    /// Powder: a Fire move the Pokémon uses this turn fails, costing it a quarter of its HP.
    pub const POWDER: OneTurn = OneTurn(1 << 22);
    /// Spotlight: the Pokémon draws its foes' single-target moves this turn (noCopy).
    pub const SPOTLIGHT: OneTurn = OneTurn(1 << 23);
    /// Snatch: the Pokémon takes the next snatchable move used this turn for itself.
    pub const SNATCH: OneTurn = OneTurn(1 << 24);
    /// Pursuit's, added before the turn's moves (its beforeTurnCallback): an adjacent foe about
    /// to switch out is hit by the holder's Pursuit first.
    pub const PURSUIT: OneTurn = OneTurn(1 << 25);
    /// Me First's, on its user while it uses the move it took: 1.5x power.
    pub const ME_FIRST: OneTurn = OneTurn(1 << 26);
    /// Gen 7's Toxic's `toxic`, on a Poison-type user from its PrepareHit (noCopy): its moves
    /// this turn hit through semi-invulnerability and skip the accuracy roll.
    pub const TOXIC: OneTurn = OneTurn(1 << 27);
    /// Gens 3-4's Beat Up's `beatup`, from its onModifyMove: the holder's attacking stat is
    /// each ally's base Attack, and a foe's defending stat its base Defense, for the turn.
    pub const BEAT_UP: OneTurn = OneTurn(1 << 28);
    /// The Protect family, which Feint removes.
    pub const PROTECTING: OneTurn = OneTurn(2 | 64 | 128 | 256 | 65536 | 131072 | 262144);
    /// Each with its Showdown id.
    pub const ALL: [(OneTurn, &'static str); 29] = [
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
        (OneTurn::BURNING_BULWARK, "burningbulwark"),
        (OneTurn::SILK_TRAP, "silktrap"),
        (OneTurn::OBSTRUCT, "obstruct"),
        (OneTurn::MAGIC_COAT, "magiccoat"),
        (OneTurn::SHELL_TRAP, "shelltrap"),
        (OneTurn::MAX_GUARD, "maxguard"),
        (OneTurn::POWDER, "powder"),
        (OneTurn::SPOTLIGHT, "spotlight"),
        (OneTurn::SNATCH, "snatch"),
        (OneTurn::PURSUIT, "pursuit"),
        (OneTurn::ME_FIRST, "mefirst"),
        (OneTurn::TOXIC, "toxic"),
        (OneTurn::BEAT_UP, "beatup"),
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
    /// Confusion's `time`: moves left before it wears off, 0 when not confused (gen 2's from
    /// Berserk Gene: 256).
    pub confusion: u16,
    /// `mustrecharge`'s `duration` after Hyper Beam and the like, 0 when absent. While present
    /// the Pokémon can only recharge, and cannot switch.
    pub must_recharge: u8,
    /// The `stall` counter after consecutive Protects, as a power of 3 (1 to 6, for 3 to 729);
    /// 0 when absent. The next Protect succeeds 1 time in `3^stall_power`.
    pub stall_power: u8,
    /// `stall`'s `duration`.
    pub stall_duration: u8,
    /// Ally Switch's `allyswitch` counter, as a power of 3 like `stall_power`.
    pub ally_switch_power: u8,
    /// `allyswitch`'s `duration`.
    pub ally_switch_duration: u8,
    /// The `counter` or `mirrorcoat` volatile's `slot`: the position of the last foe whose hit
    /// of the matching category landed this turn, as a [`slot_code`]; 0 for none yet.
    pub counter_slot: u8,
    /// Its `damage`: twice that hit's damage.
    pub counter_damage: u16,
    /// Gen 3's `pursuit` volatile's `targetLoc` (data/mods/gen3/moves.ts beforeTurnCallback):
    /// the location Pursuit was aimed at; 0 in other gens.
    pub pursuit_loc: i8,
    /// `glaiverush`: after Glaive Rush, until the Pokémon's next move, moves at it always hit
    /// and deal double damage.
    pub glaive_rush: bool,
    /// `noretreat`: after No Retreat, the Pokémon cannot switch out (unless a Ghost type).
    pub no_retreat: bool,
    /// `powertrick`: Power Trick has swapped the Pokémon's Attack and Defense.
    pub power_trick: bool,
    /// `powershift`: Power Shift has swapped them (Power Trick's handlers in a volatile of its
    /// own: a Pokémon can have both).
    pub power_shift: bool,
    /// Focus Punch's `lostFocus`: a damaging move hit the Pokémon while it focused.
    pub lost_focus: bool,
    /// Substitute's `hp` in hundredths of a point (Metal Burst deals 1.5 times a whole number,
    /// Psywave `level` hundredths of 50 to 150), 0 when there is none: it takes other Pokémon's
    /// moves instead. Showdown keeps it as a float, so a run of fractions could leave it a
    /// rounding error above 0 where this reaches 0 (not seen).
    pub substitute: u16,
    /// `smackdown`: Smack Down has grounded the Pokémon.
    pub smack_down: bool,
    /// `gastroacid`: the Pokémon's ability is suppressed.
    pub gastro_acid: bool,
    /// Unburden's `unburden`: added when the Pokémon uses or loses its item; doubles its Speed
    /// while it holds none (see [`crate::battle::Ability::Unburden`]).
    pub unburden: bool,
    /// Flash Fire's `flashfire`: after its holder took a Fire move, its Fire moves get 1.5x
    /// Attack or Special Attack (while it has Flash Fire). Not passed by Baton Pass (noCopy).
    pub flash_fire: bool,
    /// Protosynthesis's `protosynthesis` or Quark Drive's `quarkdrive` (a holder only ever has
    /// one): 0 when absent, else the boosted stat's index (`bestStat`, [`stat::ATK`] to
    /// [`stat::SPE`]) plus [`Volatiles::PARADOX_BOOSTER`] (`fromBooster`: Booster Energy started
    /// it) and [`Volatiles::PARADOX_QUARK`] (Quark Drive's). Not passed by Baton Pass (noCopy).
    pub paradox: u8,
    /// Tar Shot's `tarshot`: Fire moves are one step more effective on the Pokémon's first type.
    pub tar_shot: bool,
    /// Zen Mode's `zenmode`: the Darmanitan is in its Zen forme.
    pub zen_mode: bool,
    /// Truant's `truant`: the Pokémon loafs around instead of its next move.
    pub truant: bool,
    /// Commander's `commanding` (Tatsugiri inside its Dondozo ally): it cannot be hit or act,
    /// and stays in.
    pub commanding: bool,
    /// Commander's `commanded` (the Dondozo): its `source`'s team index plus 1 (the Tatsugiri
    /// inside), 0 when absent. It stays in.
    pub commanded: u8,
    /// Laser Focus's `laserfocus`: its `duration` (2 when it starts or restarts), 0 when absent.
    /// The Pokémon's moves land critical hits while it lasts.
    pub laser_focus: u8,
    /// Grudge's `grudge`: until its next move, a move that knocks the Pokémon out loses all its
    /// PP.
    pub grudge: bool,
    /// [`OneTurn::MAGIC_COAT`]'s `pranksterBoosted`: Magic Coat was boosted by Prankster, and so
    /// are the moves it sends back by its onTryHit.
    pub magic_coat_prankster: bool,
    /// [`OneTurn::SHELL_TRAP`]'s `gotHit`.
    pub shell_trap_hit: bool,
    /// Foresight's and Odor Sleuth's `foresight` (Normal and Fighting moves hit the Ghost
    /// type, raised evasion is ignored) and Miracle Eye's `miracleeye` (the same for Psychic
    /// moves and the Dark type). Not passed by Baton Pass (noCopy).
    pub foresight: bool,
    pub miracle_eye: bool,
    /// Nightmare's `nightmare`: a quarter of max HP each turn while asleep (noCopy).
    pub nightmare: bool,
    /// Rage's `rage`: until the Pokémon's next move, each damaging hit from another Pokémon
    /// raises its Attack.
    pub rage: bool,
    /// Gen 1's `accuracy` of lockedmove (Thrash, Petal Dance) and rage: the last accuracy
    /// worked out (out of 255), which the next turn's starts from (the accuracy bug).
    pub gen1_accuracy: u8,
    /// Gen 1's `residualdmg` (Toxic's counter, a volatile: it outlasts the status but not a
    /// switch): its `counter` plus 1, 0 when absent.
    pub gen1_residual: u8,
    /// Gen 1's Reflect, Light Screen and Mist, which are volatiles there (no duration): see
    /// [`Volatiles::GEN1_REFLECT`].
    pub gen1_screens: u8,
    /// Gen 1's `partialtrappinglock` on a Wrap, Bind, Clamp or Fire Spin user: see
    /// [`Gen1Lock`]; 0 when absent.
    pub gen1_lock: u32,
    /// Gen 1's `fakepartiallytrapped`: its duration (low 2 bits) and its counterpart (a
    /// [`pokemon_code`], above); 0 when absent.
    pub gen1_fake: u8,
    /// Mystery Berry's `leppaberry`, left when something (Unnerve) stopped the eating: a
    /// condition that does not exist, so it does nothing until the Pokémon leaves.
    pub leppa_berry: bool,
    /// Gen 5's Autotomize `autotomize` (data/mods/gen5, noCopy): its `multiplier` plus 1 (1 when
    /// added to a Pokémon of 0.1 kg, with no multiplier), 0 when absent.
    pub autotomize: u8,
    /// Gen 5's Mud Sport `mudsport` and Water Sport `watersport` (data/mods/gen5, noCopy): while
    /// the holder is out, every Electric (Fire) move's power is 1352/4096 (onAnyBasePower).
    pub mud_sport: bool,
    pub water_sport: bool,
    /// Gen 4's `substitutebroken` (data/mods/gen4, noCopy): the Pokémon's Substitute broke, 1,
    /// or 2 if U-turn broke it (Intimidate then does nothing to it); 0 when absent. A foe's
    /// switch-in removes it.
    pub substitute_broken: u8,
    /// Embargo's `embargo` (the held item does nothing) and Telekinesis's `telekinesis` (lifted
    /// off the ground, and hit by any move but a one-hit KO): their `duration`, 0 when absent.
    pub embargo: u8,
    pub telekinesis: u8,
    /// Helping Hand's `multiplier` beyond the first: each restart (an Instructed Helping Hand)
    /// multiplies it by 1.5 again. Only meaningful with [`OneTurn::HELPING_HAND`].
    pub helping_hand_restarts: u8,
    /// Dynamax's `dynamax` (gen 8): the turns it has lasted plus 1, 0 when absent (Showdown's
    /// `turns` counts down from 3 since 035c1a1f3: `4 - dynamax`). The Pokémon uses Max
    /// Moves, and its max HP is scaled until it ends after its third turn's residual or when it
    /// switches out.
    pub dynamax: u8,
    /// The Pokémon's max HP before it Dynamaxed (`baseMaxhp`), while [`Volatiles::dynamax`] is
    /// present: the HP goes back to it when Dynamax ends.
    pub dynamax_base_hp: u16,
    /// G-Max Chi Strike's `gmaxchistrike`: its `layers` (1 to 3, 0 when absent), each +1 to the
    /// critical-hit ratio. Not passed by Baton Pass (noCopy); Psych Up and Transform copy it.
    pub chi_strike: u8,
    /// Torment's `duration` when G-Max Meltdown started it (3), 0 for a Torment with none.
    pub torment_turns: u8,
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
    /// Fury Cutter's `furycutter`, Rollout's `rollout` and Defense Curl's `defensecurl` (see
    /// [`Repeats`]).
    pub repeats: Repeats,
    /// Bide's `bide` (see [`Bide`]).
    pub bide: Bide,
    /// The order the volatiles were added in (see [`VolatileOrder`]).
    pub order: VolatileOrder,
}

/// The volatiles whose order is kept, by code (the index). Showdown's `volatiles` object keeps
/// insertion order, and every event gathers a Pokémon's volatile handlers in it, so ties between
/// them (in the residual sort above all) depend on it. The list order is the order given to
/// volatiles that appear together between two `Battle::reconcile_volatile_order` calls.
/// `chargemove` stands for a two-turn move's own volatile (its id is the move's).
pub const VOLATILE_IDS: [&str; 113] = [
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
    "burningbulwark",
    "silktrap",
    "obstruct",
    "magiccoat",
    "shelltrap",
    "maxguard",
    "powder",
    "spotlight",
    "snatch",
    "pursuit",
    "mefirst",
    "toxic",
    "beatup",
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
    "furycutter",
    "rollout",
    "defensecurl",
    // `quarkdrive` too: a Pokémon has at most one of them (see `Volatiles::paradox`).
    "protosynthesis",
    "tarshot",
    "micleberry",
    "zenmode",
    "truant",
    "commanding",
    "commanded",
    "laserfocus",
    "grudge",
    "dynamax",
    "gmaxchistrike",
    "rolloutstorage",
    "foresight",
    "miracleeye",
    "embargo",
    "nightmare",
    "telekinesis",
    "rage",
    "iceball",
    "leppaberry",
    "bide",
    "autotomize",
    "mudsport",
    "watersport",
    "substitutebroken",
    "residualdmg",
    "reflect",
    "lightscreen",
    "mist",
    "partialtrappinglock",
    "fakepartiallytrapped",
    "powershift",
    "focussash",
    "lifeorb",
];

/// Gen 4's `focussash` and `lifeorb` volatiles' codes ([`Battle::sash_volatile`],
/// [`Battle::life_orb_volatile`]): not in [`Volatiles::present`] either.
pub const SASH_VOLATILE: usize = 111;
pub const LIFE_ORB_VOLATILE: usize = 112;

/// `trapper`'s code: it is not in [`Volatiles::present`].
pub const TRAPPER: usize = 69;

/// The [`VOLATILE_IDS`] code of the i-th volatile [`Volatiles::present`] reads from a field other
/// than `one_turn`: in order after the one-turn volatiles, but for `trapper`.
#[inline(always)]
const fn field_code(i: usize) -> usize {
    OneTurn::ALL.len() + i + (i >= TRAPPER - OneTurn::ALL.len()) as usize
}

/// Those volatiles' ids, in the order `present_by_field` tests them (checked by a test).
#[cfg(test)]
const FIELD_VOLATILES: [&str; 81] = [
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
    "furycutter",
    "rollout",
    "defensecurl",
    "protosynthesis",
    "tarshot",
    "micleberry",
    "zenmode",
    "truant",
    "commanding",
    "commanded",
    "laserfocus",
    "grudge",
    "dynamax",
    "gmaxchistrike",
    "rolloutstorage",
    "foresight",
    "miracleeye",
    "embargo",
    "nightmare",
    "telekinesis",
    "rage",
    "iceball",
    "leppaberry",
    "bide",
    "autotomize",
    "mudsport",
    "watersport",
    "substitutebroken",
    "residualdmg",
    "reflect",
    "lightscreen",
    "mist",
    "partialtrappinglock",
    "fakepartiallytrapped",
    "powershift",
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
    // (3 bits: gen 4's Uproar lasts up to 6 turns.)
    const UPROAR: (u32, u32) = (7, 3);
    const UPROAR_SLOT: (u32, u32) = (10, 3);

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

/// Volatiles that count a move used again and again, packed into 4 bytes: Fury Cutter's
/// `furycutter` (its `duration` and power `multiplier`), Rollout's `rollout` (its `duration`, its
/// `hitCount`, the hits its `contactHitCount` misses, which only gen 7's Disguise takes off,
/// and the move slot it locks the Pokémon into), Defense Curl's `defensecurl`, and
/// `rolloutstorage` (its `duration` and `contactHitCount`), which a Rollout ended short of five
/// contact hits leaves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Repeats(pub(crate) [u8; 4]);

impl Repeats {
    const FURY_CUTTER: (u32, u32) = (0, 2);
    const FURY_MULTIPLIER: (u32, u32) = (2, 3);
    const ROLLOUT: (u32, u32) = (5, 2);
    const ROLLOUT_HITS: (u32, u32) = (7, 3);
    // Move slots take 3 bits: the four slots, or a called move's (see `turn::CALLED`).
    const ROLLOUT_SLOT: (u32, u32) = (10, 3);
    const DEFENSE_CURL: (u32, u32) = (13, 1);
    const ROLLOUT_MISSED: (u32, u32) = (14, 3);
    const STORAGE: (u32, u32) = (17, 2);
    const STORAGE_HITS: (u32, u32) = (19, 3);
    const ICE_BALL: (u32, u32) = (22, 1);

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((u32::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u32::from(value) < (1 << width));
        let bits = (u32::from_le_bytes(self.0) & !mask) | (u32::from(value) << shift);
        self.0 = bits.to_le_bytes();
    }

    /// `furycutter`'s duration, 0 when absent.
    pub fn fury_cutter(self) -> u8 {
        self.get(Self::FURY_CUTTER)
    }
    /// `furycutter`'s `multiplier`: 1, 2, 4 or 8 (gen 5), 0 when absent. Kept as its power of
    /// two plus 1.
    pub fn fury_multiplier(self) -> u8 {
        match self.get(Self::FURY_MULTIPLIER) {
            0 => 0,
            stored => 1 << (stored - 1),
        }
    }
    /// Sets `furycutter`'s duration (0 ends it) and multiplier (a power of two).
    pub fn set_fury_cutter(&mut self, duration: u8, multiplier: u8) {
        self.set(Self::FURY_CUTTER, duration);
        let stored = if duration > 0 && multiplier > 0 {
            multiplier.trailing_zeros() as u8 + 1
        } else {
            0
        };
        self.set(Self::FURY_MULTIPLIER, stored);
    }
    /// `rollout`'s duration, 0 when absent.
    pub fn rollout(self) -> u8 {
        self.get(Self::ROLLOUT)
    }
    /// `rollout`'s `hitCount`.
    pub fn rollout_hits(self) -> u8 {
        self.get(Self::ROLLOUT_HITS)
    }
    /// `rollout`'s `contactHitCount`: its hits but those gen 7's Disguise took off.
    pub fn rollout_contact_hits(self) -> u8 {
        self.rollout_hits() - self.get(Self::ROLLOUT_MISSED)
    }
    /// Gen 7's Disguise: `contactHitCount--`.
    pub fn miss_rollout_contact(&mut self) {
        let missed = self.get(Self::ROLLOUT_MISSED);
        if missed < self.rollout_hits() {
            self.set(Self::ROLLOUT_MISSED, missed + 1);
        }
    }
    /// The move slot `rollout` locks the Pokémon into.
    pub fn rollout_slot(self) -> u8 {
        self.get(Self::ROLLOUT_SLOT)
    }
    /// Sets `rollout` (a duration of 0 ends it).
    pub fn set_rollout(&mut self, duration: u8, hits: u8, slot: u8) {
        let (hits, slot) = if duration > 0 { (hits, slot) } else { (0, 0) };
        if hits == 0 {
            self.set(Self::ROLLOUT_MISSED, 0);
        }
        if duration == 0 {
            self.set(Self::ICE_BALL, 0);
        }
        self.set(Self::ROLLOUT, duration);
        self.set(Self::ROLLOUT_HITS, hits);
        self.set(Self::ROLLOUT_SLOT, slot);
    }
    /// `rolloutstorage`'s duration (0 when absent) and `contactHitCount`.
    pub fn rollout_storage(self) -> (u8, u8) {
        (self.get(Self::STORAGE), self.get(Self::STORAGE_HITS))
    }
    /// Sets `rolloutstorage` (a duration of 0 ends it).
    pub fn set_rollout_storage(&mut self, duration: u8, contact_hits: u8) {
        self.set(Self::STORAGE, duration);
        self.set(
            Self::STORAGE_HITS,
            if duration > 0 { contact_hits } else { 0 },
        );
    }
    pub fn defense_curl(self) -> bool {
        self.get(Self::DEFENSE_CURL) != 0
    }
    /// The `rollout` fields are Ice Ball's `iceball` volatile's (the two never coexist: each
    /// locks the Pokémon into its move).
    pub fn ice_ball(self) -> bool {
        self.get(Self::ICE_BALL) != 0
    }
    pub fn set_ice_ball(&mut self, on: bool) {
        self.set(Self::ICE_BALL, u8::from(on));
    }
    /// The id of the rolling volatile present: `rollout` or `iceball`.
    pub fn rollout_id(self) -> &'static str {
        if self.ice_ball() {
            "iceball"
        } else {
            "rollout"
        }
    }
    pub fn set_defense_curl(&mut self, on: bool) {
        self.set(Self::DEFENSE_CURL, u8::from(on));
    }
}

/// A two-turn move charging, packed into 2 bytes: `twoturnmove`'s duration (it locks the
/// Pokémon into the move) and its `source` for Sky Drop (the Pokémon lifted, as a
/// [`pokemon_code`]: the `skydrop` volatile's `source` too), and the move's own volatile, named
/// after the move: which move slot, its `duration` (Fly, Dig, Dive, Bounce, Phantom Force and
/// Sky Drop, which make the Pokémon semi-invulnerable; 0 for the others, whose volatile has
/// none) and its `targetLoc`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Charging([u8; 2]);

impl Charging {
    const TWO_TURN: (u32, u32) = (0, 2);
    const SLOT: (u32, u32) = (2, 3);
    const DURATION: (u32, u32) = (5, 2);
    const TARGET: (u32, u32) = (7, 3);
    const SKY_DROP: (u32, u32) = (10, 4);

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
    /// Sky Drop's `twoturnmove` `source`: the Pokémon it lifted, as a [`pokemon_code`] (0 for
    /// none).
    pub fn sky_drop(self) -> u8 {
        self.get(Self::SKY_DROP)
    }
    pub fn set_sky_drop(&mut self, code: u8) {
        self.set(Self::SKY_DROP, code);
    }
    /// Gen 1's `twoturnmove` (no duration: [`Charging::two_turn`] is 1 while present) locks the
    /// Pokémon into its move by id: the move slot, kept where Sky Drop's `source` is (gen 1 has
    /// no Sky Drop). Gen 1's `invulnerability` (Dig, Fly) is the move volatile's bit
    /// ([`Charging::slot`]).
    pub fn gen1_lock_slot(self) -> Option<u8> {
        self.get(Self::SKY_DROP).checked_sub(1)
    }
    pub fn set_gen1_lock_slot(&mut self, slot: Option<u8>) {
        self.set(Self::SKY_DROP, slot.map_or(0, |s| s + 1));
    }
}

/// Bide's `bide`, packed into 4 bytes: its `duration` (3 when it starts, gen 2's 3 or 4; 0 when
/// absent), the
/// move slot it locks the Pokémon into (`onLockMove`), its `totalDamage` and its
/// `lastDamageSource` (a [`pokemon_code`], 0 for none).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bide([u8; 4]);

impl Bide {
    // (Gen 2's lasts up to 4 turns: 3 bits.)
    const DURATION: (u32, u32) = (0, 3);
    // Move slots take 3 bits: the four slots, or a called move's (see `turn::CALLED`).
    const SLOT: (u32, u32) = (3, 3);
    const SOURCE: (u32, u32) = (6, 4);
    const TOTAL: (u32, u32) = (10, 16);

    fn get(self, (shift, width): (u32, u32)) -> u32 {
        (u32::from_le_bytes(self.0) >> shift) & ((1 << width) - 1)
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u32) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(value < (1 << width));
        let bits = (u32::from_le_bytes(self.0) & !mask) | (value << shift);
        self.0 = bits.to_le_bytes();
    }

    /// The duration, 0 when absent.
    pub fn duration(self) -> u8 {
        self.get(Self::DURATION) as u8
    }
    pub fn set_duration(&mut self, duration: u8) {
        self.set(Self::DURATION, u32::from(duration));
    }
    /// The move slot of the Bide the Pokémon is locked into.
    pub fn slot(self) -> u8 {
        self.get(Self::SLOT) as u8
    }
    /// `totalDamage`.
    pub fn total(self) -> u16 {
        self.get(Self::TOTAL) as u16
    }
    /// `lastDamageSource`, as a [`pokemon_code`] (0 for none).
    pub fn source(self) -> u8 {
        self.get(Self::SOURCE) as u8
    }
    /// Starts it (its onStart: no damage yet).
    pub fn start(&mut self, slot: u8) {
        *self = Bide::default();
        self.set(Self::DURATION, 3);
        self.set(Self::SLOT, u32::from(slot));
    }
    /// Gen 1's: `damage` more (its `damage`).
    pub fn add_total(&mut self, damage: u32) {
        let total = (self.get(Self::TOTAL) + damage).min(u32::from(u16::MAX));
        self.set(Self::TOTAL, total);
    }
    /// Its onDamage: `damage` more from the Pokémon `source` (a [`pokemon_code`]).
    pub fn record(&mut self, damage: u32, source: u8) {
        let total = (self.get(Self::TOTAL) + damage).min(u32::from(u16::MAX));
        self.set(Self::TOTAL, total);
        self.set(Self::SOURCE, u32::from(source));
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

/// The trapping volatiles, packed into 3 bytes. Each remembers the Pokémon that caused it, as a
/// [`pokemon_code`]: `trapped` (Mean Look and the like) is linked to a `trapper` on that
/// Pokémon, and both end when either leaves the field; `partiallytrapped` (binding moves, with
/// its duration) and Octolock end at the end of a turn once it is gone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traps([u8; 3]);

impl Traps {
    const TRAPPED_BY: (u32, u32) = (0, 4);
    const OCTOLOCK: (u32, u32) = (4, 4);
    // Up to 8 (Grip Claw).
    const BIND: (u32, u32) = (8, 4);
    const BIND_SOURCE: (u32, u32) = (12, 4);
    const BIND_BANDED: (u32, u32) = (16, 1);
    const BIND_GMAX: (u32, u32) = (17, 1);

    fn bits(self) -> u32 {
        u32::from_le_bytes([self.0[0], self.0[1], self.0[2], 0])
    }

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((self.bits() >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1 << width) - 1) << shift;
        debug_assert!(u32::from(value) < (1 << width));
        let [a, b, c, _] = ((self.bits() & !mask) | (u32::from(value) << shift)).to_le_bytes();
        self.0 = [a, b, c];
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
    /// The binding came from G-Max Centiferno or G-Max Sandblast (`sourceEffect`): it goes on
    /// (and traps) after its user has left the field.
    pub fn bind_gmax(self) -> bool {
        self.get(Self::BIND_GMAX) != 0
    }
    pub fn set_bind_gmax(&mut self, gmax: bool) {
        self.set(Self::BIND_GMAX, u8::from(gmax));
    }
}

/// The volatiles that act at the end of every turn until the Pokémon switches out (and Destiny
/// Bond, which lasts until the Pokémon's next move), packed into 4 bytes like [`Locks`].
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
    const MICLE: (u32, u32) = (20, 2);
    const YAWN_SOURCE: (u32, u32) = (22, 4);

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
    /// Yawn's `effectState.source`, which puts the Pokémon to sleep (Sleep Clause Mod counts it
    /// as a foe's sleep), as (side, team index).
    pub fn yawn_source(self) -> (usize, u8) {
        let code = self.get(Self::YAWN_SOURCE);
        (usize::from(code) / MAX_TEAM, code % MAX_TEAM as u8)
    }
    pub fn set_yawn_source(&mut self, source: (usize, u8)) {
        self.set(Self::YAWN_SOURCE, (source.0 * MAX_TEAM) as u8 + source.1);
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
    /// Micle Berry's `micleberry` volatile's `duration` (2 when eaten), 0 when absent.
    pub fn micle(self) -> u8 {
        self.get(Self::MICLE)
    }
    pub fn set_micle(&mut self, duration: u8) {
        self.set(Self::MICLE, duration);
    }
}

/// The choice-restricting volatiles, packed into 4 bytes to keep the battle small. Durations
/// count down to 0, which means the volatile is absent; Encore and Disable also hold the move
/// slot they restrict. Also holds Showdown's `lastMove`, which Encore, Disable and Torment read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Locks([u8; 5]);

impl Locks {
    const TAUNT: (u32, u32) = (0, 3);
    const THROAT_CHOP: (u32, u32) = (3, 2);
    const HEAL_BLOCK: (u32, u32) = (5, 3);
    const TORMENT: (u32, u32) = (15, 1);
    // Encore's and Disable's durations: 4 bits each in the fifth byte (gen 4's run to 8).
    const ENCORE: (u32, u32) = (32, 4);
    const ENCORE_SLOT: (u32, u32) = (11, 2);
    const IMPRISON: (u32, u32) = (13, 1);
    const ENCORE_GONE: (u32, u32) = (14, 1);
    const DISABLE: (u32, u32) = (36, 4);
    const DISABLE_SLOT: (u32, u32) = (19, 2);
    const DISABLE_GONE: (u32, u32) = (21, 1);
    const DISABLE_CALLED: (u32, u32) = (22, 1);
    const LAST_MOVE: (u32, u32) = (24, 3);
    const LAST_TARGET: (u32, u32) = (27, 3);
    const LAST_Z: (u32, u32) = (31, 1);
    const LAST_MAX: (u32, u32) = (30, 1);
    // Gen 2's `lastMoveEncore`: its move slot plus 1, 0 for none.
    const LAST_ENCORE: (u32, u32) = (16, 3);

    fn bits(self) -> u64 {
        let mut bytes = [0; 8];
        bytes[..5].copy_from_slice(&self.0);
        u64::from_le_bytes(bytes)
    }

    fn get(self, (shift, width): (u32, u32)) -> u8 {
        ((self.bits() >> shift) & ((1 << width) - 1)) as u8
    }

    fn set(&mut self, (shift, width): (u32, u32), value: u8) {
        let mask = ((1u64 << width) - 1) << shift;
        debug_assert!(u64::from(value) < (1 << width));
        let bits = (self.bits() & !mask) | (u64::from(value) << shift);
        self.0.copy_from_slice(&bits.to_le_bytes()[..5]);
    }

    /// The bits that hold volatiles: all but the last move and its target (bits 24 to 31) and
    /// gen 2's `lastMoveEncore` (bits 16 to 18).
    fn volatile_bits(self) -> u64 {
        self.bits() & !(0xff << 24) & !(0b111 << 16)
    }

    /// Gen 2's `lastMoveEncore` (sim/pokemon.ts moveUsed): the slot of the last move the
    /// Pokémon chose (none after a calling move), which another Pokémon's switch does not clear.
    pub fn last_move_encore(self) -> Option<u8> {
        self.get(Self::LAST_ENCORE).checked_sub(1)
    }
    pub fn set_last_move_encore(&mut self, slot: Option<u8>) {
        self.set(Self::LAST_ENCORE, slot.map_or(0, |s| s + 1));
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
    /// The last move was used as a Z-Move (`isZOrMaxPowered`), from the slot of its base move:
    /// Encore, Disable, Instruct, Mimic, Sketch and Spite fail on it, and Torment disables
    /// only a status move's own slot.
    pub fn last_move_z(self) -> bool {
        self.get(Self::LAST_Z) != 0
    }
    pub fn set_last_move_z(&mut self, z: bool) {
        self.set(Self::LAST_Z, u8::from(z));
    }
    /// No last move, nor its target ([`Battle::forget`]).
    pub fn clear_last_move(&mut self) {
        self.set(Self::LAST_MOVE, 0);
        self.set(Self::LAST_TARGET, 0);
        self.set(Self::LAST_Z, 0);
        self.set(Self::LAST_MAX, 0);
    }
    /// `lastMove.isMax`: the last move was used as a Max Move (or is one).
    pub fn last_move_max(self) -> bool {
        self.get(Self::LAST_MAX) != 0
    }
    pub fn set_last_move_max(&mut self, max: bool) {
        self.set(Self::LAST_MAX, u8::from(max));
    }
    /// Showdown's `lastMoveTargetLoc`.
    pub fn last_move_target(self) -> i8 {
        self.get(Self::LAST_TARGET) as i8 - 2
    }
    pub fn set_last_move_target(&mut self, loc: i8) {
        self.set(Self::LAST_TARGET, (loc + 2) as u8);
    }
}

impl Volatiles {
    /// [`Volatiles::gen1_screens`]'s bits.
    pub const GEN1_REFLECT: u8 = 1;
    pub const GEN1_LIGHT_SCREEN: u8 = 2;
    pub const GEN1_MIST: u8 = 4;

    /// No volatiles (the `Default`, usable in constants).
    /// [`Volatiles::paradox`]'s `fromBooster` bit.
    pub const PARADOX_BOOSTER: u8 = 8;
    /// [`Volatiles::paradox`]'s bit for Quark Drive's volatile.
    pub const PARADOX_QUARK: u8 = 16;

    /// The id of the Protosynthesis or Quark Drive volatile present.
    pub fn paradox_id(&self) -> &'static str {
        if self.paradox & Self::PARADOX_QUARK != 0 {
            "quarkdrive"
        } else {
            "protosynthesis"
        }
    }

    /// The stat Protosynthesis's or Quark Drive's volatile boosts, if present.
    pub fn paradox_stat(&self) -> Option<usize> {
        (self.paradox != 0).then(|| usize::from(self.paradox & 7))
    }

    pub const EMPTY: Volatiles = Volatiles {
        one_turn: OneTurn(0),
        confusion: 0,
        must_recharge: 0,
        stall_power: 0,
        stall_duration: 0,
        ally_switch_power: 0,
        ally_switch_duration: 0,
        counter_slot: 0,
        pursuit_loc: 0,
        counter_damage: 0,
        glaive_rush: false,
        no_retreat: false,
        power_trick: false,
        power_shift: false,
        lost_focus: false,
        smack_down: false,
        gastro_acid: false,
        unburden: false,
        flash_fire: false,
        paradox: 0,
        tar_shot: false,
        zen_mode: false,
        truant: false,
        commanding: false,
        commanded: 0,
        laser_focus: 0,
        grudge: false,
        magic_coat_prankster: false,
        shell_trap_hit: false,
        foresight: false,
        miracle_eye: false,
        nightmare: false,
        rage: false,
        gen1_accuracy: 0,
        gen1_residual: 0,
        gen1_screens: 0,
        gen1_lock: 0,
        gen1_fake: 0,
        leppa_berry: false,
        autotomize: 0,
        mud_sport: false,
        water_sport: false,
        substitute_broken: 0,
        embargo: 0,
        telekinesis: 0,
        helping_hand_restarts: 0,
        dynamax: 0,
        dynamax_base_hp: 0,
        chi_strike: 0,
        torment_turns: 0,
        substitute: 0,
        locks: Locks([0; 5]),
        lingering: Lingering([0; 4]),
        traps: Traps([0; 3]),
        assorted: Assorted([0; 4]),
        charging: Charging([0; 2]),
        rampage: Rampage([0; 2]),
        repeats: Repeats([0; 4]),
        bide: Bide([0; 4]),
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

    /// Assorted's bits that hold volatiles: Fling's, Illusion's and Trace's bits (29 and up) are
    /// read elsewhere.
    const ASSORTED: u32 = (1 << 29) - 1;

    /// Every bit [`Volatiles::present_by_field`] reads, ORed together (0 when it would find
    /// no volatile).
    fn unread_cleared(&self) -> u32 {
        use Volatiles as V;
        self.one_turn.0
            | u32::from(self.must_recharge | self.stall_power | self.ally_switch_power)
            | u32::from(self.confusion)
            | u32::from(
                self.glaive_rush
                    | self.no_retreat
                    | self.power_trick
                    | self.power_shift
                    | self.smack_down
                    | self.gastro_acid
                    | self.unburden
                    | self.flash_fire
                    | self.tar_shot
                    | self.zen_mode
                    | self.truant
                    | self.commanding
                    | self.grudge
                    | self.foresight
                    | self.miracle_eye
                    | self.nightmare
                    | self.rage
                    | self.leppa_berry
                    | self.mud_sport
                    | self.water_sport
                    | (self.substitute_broken > 0)
                    | (self.gen1_residual > 0)
                    | (self.gen1_screens != 0)
                    | (self.gen1_lock != 0)
                    | (self.gen1_fake != 0),
            )
            | u32::from(self.embargo | self.telekinesis | self.autotomize)
            | u32::from(self.commanded)
            | u32::from(self.laser_focus)
            | u32::from(self.dynamax)
            | u32::from(self.chi_strike)
            | u32::from(self.paradox)
            | u32::from(self.substitute)
            | u32::from(self.locks.volatile_bits() != 0)
            | u32::from_le_bytes(self.lingering.0)
            | u32::from_le_bytes(self.assorted.0) & V::ASSORTED
            | self.traps.bits()
            | u32::from(u16::from_le_bytes(self.charging.0))
            | u32::from(u16::from_le_bytes(self.rampage.0))
            | u32::from_le_bytes(self.repeats.0)
            | u32::from_le_bytes(self.bide.0)
    }

    /// [`Volatiles::present`] tested field by field (it never reads `order`).
    fn present_by_field(&self) -> u128 {
        // OneTurn::ALL's i-th volatile is bit i, as its code is.
        let mut mask = u128::from(self.one_turn.0);
        let (l, g, a, t) = (self.locks, self.lingering, self.assorted, self.traps);
        // The i-th of FIELD_VOLATILES (a constant shift each, no loop).
        let mut bit = |i: usize, present: bool| mask |= u128::from(present) << field_code(i);
        bit(2, self.must_recharge > 0); // mustrecharge
        bit(3, self.stall_power > 0); // stall
        bit(4, self.ally_switch_power > 0); // allyswitch
        bit(5, self.glaive_rush); // glaiverush
        bit(6, self.no_retreat); // noretreat
        bit(7, self.power_trick); // powertrick
        bit(8, self.smack_down); // smackdown
        bit(9, self.gastro_acid); // gastroacid
        bit(10, self.unburden); // unburden
        bit(11, self.flash_fire); // flashfire
        bit(12, self.substitute > 0); // substitute
        bit(49, self.paradox != 0); // protosynthesis (or quarkdrive)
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
        if l.volatile_bits() != 0 {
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
            bit(51, g.micle() > 0); // micleberry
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
        let r = self.repeats;
        if r.0 != [0; 4] {
            bit(46, r.fury_cutter() > 0); // furycutter
            bit(47, r.rollout() > 0 && !r.ice_ball()); // rollout
            bit(67, r.rollout() > 0 && r.ice_ball()); // iceball
            bit(48, r.defense_curl()); // defensecurl
            bit(60, r.rollout_storage().0 > 0); // rolloutstorage
        }
        bit(50, self.tar_shot); // tarshot
        bit(52, self.zen_mode); // zenmode
        bit(53, self.truant); // truant
        bit(54, self.commanding); // commanding
        bit(55, self.commanded != 0); // commanded
        bit(56, self.laser_focus > 0); // laserfocus
        bit(57, self.grudge); // grudge
        bit(58, self.dynamax > 0); // dynamax
        bit(59, self.chi_strike > 0); // gmaxchistrike
        bit(61, self.foresight); // foresight
        bit(62, self.miracle_eye); // miracleeye
        bit(63, self.embargo > 0); // embargo
        bit(64, self.nightmare); // nightmare
        bit(65, self.telekinesis > 0); // telekinesis
        bit(66, self.rage); // rage
        bit(68, self.leppa_berry); // leppaberry
        bit(69, self.bide.duration() > 0); // bide
        bit(70, self.autotomize > 0); // autotomize
        bit(71, self.mud_sport); // mudsport
        bit(72, self.water_sport); // watersport
        bit(73, self.substitute_broken > 0); // substitutebroken
        bit(74, self.gen1_residual > 0); // residualdmg
        bit(75, self.gen1_screens & Volatiles::GEN1_REFLECT != 0); // reflect
        bit(76, self.gen1_screens & Volatiles::GEN1_LIGHT_SCREEN != 0); // lightscreen
        bit(77, self.gen1_screens & Volatiles::GEN1_MIST != 0); // mist
        bit(78, self.gen1_lock != 0); // partialtrappinglock
        bit(79, self.gen1_fake != 0); // fakepartiallytrapped
        bit(80, self.power_shift); // powershift
        if t.0 != [0; 3] {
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
                if volatile == OneTurn::PURSUIT && self.pursuit_loc != 0 {
                    fields.insert("targetLoc".into(), i32::from(self.pursuit_loc));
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
        if self.stall_power > 0 {
            out.insert(
                "stall".into(),
                [
                    ("counter".to_string(), 3i32.pow(u32::from(self.stall_power))),
                    ("duration".to_string(), i32::from(self.stall_duration)),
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
            (self.glaive_rush, "glaiverush"),
            (self.no_retreat, "noretreat"),
            (self.power_trick, "powertrick"),
            (self.power_shift, "powershift"),
            (self.smack_down, "smackdown"),
            (self.gastro_acid, "gastroacid"),
            (self.unburden, "unburden"),
            (self.flash_fire, "flashfire"),
            (self.tar_shot, "tarshot"),
            (self.zen_mode, "zenmode"),
            (self.truant, "truant"),
            (self.commanding, "commanding"),
            (self.commanded != 0, "commanded"),
            (self.grudge, "grudge"),
            (self.foresight, "foresight"),
            (self.miracle_eye, "miracleeye"),
            (self.nightmare, "nightmare"),
            (self.rage, "rage"),
            (self.leppa_berry, "leppaberry"),
            (self.mud_sport, "mudsport"),
            (self.water_sport, "watersport"),
            (self.substitute_broken > 0, "substitutebroken"),
        ] {
            if present {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        if self.paradox != 0 {
            out.insert(self.paradox_id().into(), BTreeMap::new());
        }
        if self.dynamax > 0 {
            out.insert(
                "dynamax".into(),
                [("turns".to_string(), 4 - i32::from(self.dynamax))].into(),
            );
        }
        if self.autotomize > 0 {
            let fields = if self.autotomize > 1 {
                [("multiplier".to_string(), i32::from(self.autotomize - 1))].into()
            } else {
                BTreeMap::new()
            };
            out.insert("autotomize".into(), fields);
        }
        if self.chi_strike > 0 {
            out.insert(
                "gmaxchistrike".into(),
                [("layers".to_string(), i32::from(self.chi_strike))].into(),
            );
        }
        if self.gen1_lock != 0 {
            let lock = Gen1Lock(self.gen1_lock);
            out.insert(
                "partialtrappinglock".into(),
                [
                    ("duration".to_string(), i32::from(lock.duration())),
                    ("totalDuration".to_string(), i32::from(lock.total())),
                    ("damage".to_string(), i32::from(lock.damage())),
                ]
                .into(),
            );
        }
        if self.gen1_fake != 0 {
            out.insert(
                "fakepartiallytrapped".into(),
                [("duration".to_string(), i32::from(self.gen1_fake & 3))].into(),
            );
        }
        for (bit, id) in [
            (Volatiles::GEN1_REFLECT, "reflect"),
            (Volatiles::GEN1_LIGHT_SCREEN, "lightscreen"),
            (Volatiles::GEN1_MIST, "mist"),
        ] {
            if self.gen1_screens & bit != 0 {
                out.insert(id.into(), BTreeMap::new());
            }
        }
        if self.gen1_residual > 0 {
            out.insert(
                "residualdmg".into(),
                [("counter".to_string(), i32::from(self.gen1_residual - 1))].into(),
            );
        }
        if self.substitute > 0 {
            // A fractional `hp` is not dumped.
            let fields = if self.substitute.is_multiple_of(100) {
                [("hp".to_string(), i32::from(self.substitute / 100))].into()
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
        if l.torment() && self.torment_turns > 0 {
            out.insert(
                "torment".into(),
                [("duration".to_string(), i32::from(self.torment_turns))].into(),
            );
        }
        let g = self.lingering;
        for (id, present) in [
            ("leechseed", g.leech_seed() != 0),
            ("saltcure", g.salt_cure()),
            ("aquaring", g.aqua_ring()),
            ("ingrain", g.ingrain()),
            ("curse", g.curse()),
            ("destinybond", g.destiny_bond()),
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
            ("laserfocus", self.laser_focus),
            ("embargo", self.embargo),
            ("telekinesis", self.telekinesis),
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
            ("micleberry", g.micle()),
        ] {
            if duration > 0 {
                out.insert(
                    id.into(),
                    [("duration".to_string(), i32::from(duration))].into(),
                );
            }
        }
        let r = self.repeats;
        if r.fury_cutter() > 0 {
            out.insert(
                "furycutter".into(),
                [
                    ("duration".to_string(), i32::from(r.fury_cutter())),
                    ("multiplier".to_string(), i32::from(r.fury_multiplier())),
                ]
                .into(),
            );
        }
        if r.rollout() > 0 {
            let hits = i32::from(r.rollout_hits());
            out.insert(
                r.rollout_id().into(),
                [
                    ("duration".to_string(), i32::from(r.rollout())),
                    ("hitCount".to_string(), hits),
                    (
                        "contactHitCount".to_string(),
                        i32::from(r.rollout_contact_hits()),
                    ),
                ]
                .into(),
            );
        }
        if r.defense_curl() {
            out.insert("defensecurl".into(), BTreeMap::new());
        }
        if self.bide.duration() > 0 {
            out.insert(
                "bide".into(),
                [
                    ("duration".to_string(), i32::from(self.bide.duration())),
                    ("totalDamage".to_string(), i32::from(self.bide.total())),
                ]
                .into(),
            );
        }
        if let (duration @ 1.., contact_hits) = r.rollout_storage() {
            out.insert(
                "rolloutstorage".into(),
                [
                    ("duration".to_string(), i32::from(duration)),
                    ("contactHitCount".to_string(), i32::from(contact_hits)),
                ]
                .into(),
            );
        }
        out
    }

    /// The move slot a volatile locks the Pokémon into (`onLockMove`): `lockedmove`'s,
    /// `uproar`'s, `rollout`'s or `bide`'s.
    pub fn locked_slot(&self) -> Option<u8> {
        self.rampage
            .lock_slot()
            .or_else(|| (self.repeats.rollout() > 0).then(|| self.repeats.rollout_slot()))
            .or_else(|| (self.bide.duration() > 0).then(|| self.bide.slot()))
    }
}

/// What a Pokémon is for the whole battle: fixed at setup, so kept out of the copied state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PokemonSheet {
    pub species: SpeciesId,
    /// The species as submitted (`set.species`), which Beat Up reads: Zacian's and
    /// Zamazenta's Crowned sheets keep the uncrowned one.
    pub set_species: SpeciesId,
    pub nature: NatureId,
    pub level: u8,
    /// Stored stats; `stats[HP]` is max HP.
    pub stats: StatArray,
    pub moves: [Option<MoveId>; 4],
    pub max_pp: [u8; 4],
    /// The set's EVs (Champions: stat points) and IVs, for the stats of another species
    /// (Transform).
    pub spread: calc::Spread,
    /// The base ability (`baseAbility`), which every switch-in starts with.
    pub ability: Ability,
    /// The forme the Pokémon can Mega Evolve into (`canMegaEvo`, fixed when the battle starts:
    /// the set's species holding its Mega Stone), or Ultra Burst into (`canUltraBurst`:
    /// Necrozma-Dusk-Mane or -Dawn-Wings holding Ultranecrozium Z).
    pub mega: Option<MegaForme>,
    /// `teraType`: the set's, else the species' first type (gen 9).
    pub tera_type: Type,
    /// The set's item (`set.item`), which the Endless Battle Clause reads.
    pub item: Option<ItemId>,
    /// `dynamaxLevel`, 0 to 10 (the set's, clamped; 10 by default): Dynamax multiplies the max
    /// HP by 1.5 + 0.05 per level.
    pub dynamax_level: u8,
    /// The G-Max move of a Gigantamax set (`gigantamax`) whose species has one
    /// (`canGigantamax`): its moves of that type become it when Dynamaxed.
    pub gigantamax: Option<MoveId>,
    /// `hpType`: the set's Hidden Power type (named, or from a typed Hidden Power move), else
    /// the one its IVs give. A transformed Pokémon keeps its own (gen 5 on).
    pub hp_type: Type,
    /// `hpPower`: Hidden Power's power from the IVs (gens 3 to 5; 60 from gen 6).
    pub hp_power: u8,
    /// `happiness` (0 to 255; 255 unless the set gives it), for Return and Frustration.
    pub happiness: u8,
    /// `set.teraCaptain`: under the Tera Captain rule (Draft Factory's onBegin), only a captain
    /// keeps `canTerastallize`.
    pub tera_captain: bool,
}

/// A Mega forme: once a Pokémon Mega Evolves, it is this for the rest of the battle (its
/// `baseSpecies`, stored stats and `baseAbility`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MegaForme {
    pub species: SpeciesId,
    pub stats: StatArray,
    pub ability: Ability,
    /// A Primal forme (Kyogre's with the Blue Orb, Groudon's with the Red Orb): reached at the
    /// switch-in (the orb's onSwitchIn), not by a choice, and not the side's Mega Evolution.
    pub primal: bool,
    /// Necrozma-Ultra, by Ultra Burst (its own choice, once per side) rather than Mega
    /// Evolution.
    pub ultra: bool,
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
    pub fn knows_move(&self, dex: &Dex, id: &str) -> bool {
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
    /// Some Pokémon here has Neutralizing Gas: without one, no active Pokémon can hold it (it
    /// cannot be traced, copied, swapped or received, and a transformed holder's does nothing),
    /// so [`crate::battle::Battle`]'s ability lookups need not look for it.
    pub neutralizing_gas: bool,
    /// The sheets after the species conditions' onBattleStart (a Crowned Zacian or Zamazenta),
    /// if any differ: the battle switches to them at its start, after team preview.
    pub started: Option<&'static TeamSheet>,
}

/// A fast non-cryptographic hasher (rustc's FxHash) for `TeamSheet::intern`'s set: a sheet
/// hashes some hundreds of small fields, and SipHash made it a visible part of a battle's setup.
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
        sheet.neutralizing_gas = sheet.sides.iter().flatten().any(|p| {
            p.ability == Ability::NeutralizingGas
                || p.mega
                    .is_some_and(|m| m.ability == Ability::NeutralizingGas)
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
    /// The gender (2 bits), `syrupTriggered` (1 bit) and `timesAttacked` (5 bits, saturating),
    /// see the accessors.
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
    flags: u16,
    /// PP left in each move slot.
    pub pp: [u8; 4],
    /// The held item: 0 for none, else the dex index plus 1 (see [`Pokemon::item`]).
    item: u16,
    /// `lastItem`, the item it last used up (a Gem, a flung item), for Recycle; same coding.
    last_item: u16,
    /// Once-a-battle triggers (engine-all): bit 0 `bondTriggered` (Battle Bond), bit 1
    /// `terastallized` (into the sheet's Tera type, until it faints); and bit 2, whether its
    /// sleep came from a foe (`statusState.source` not an ally: Sleep Clause Mod counts it).
    once: u8,
    /// `stellarBoostedTypes`: the types a Stellar Terastallized Pokémon has had its one-time
    /// boost for, one bit per [`Type`].
    pub stellar_boosted: u32,
    /// The move Sketch put for good in the move slot `sketch_slot` (where Sketch was), with the
    /// move's own PP as its max PP.
    pub sketched: Option<MoveId>,
    pub sketch_slot: u8,
    /// The target kind Sketch copied with the move, as [`ActiveState::mimic_target`].
    pub sketch_target: u8,
    /// A permanent forme from Terastallization or Tera Shift (Ogerpon's Tera formes,
    /// Terapagos-Terastal and -Stellar): its dex index plus 1, 0 for none. It is the
    /// `baseSpecies`, and its first ability the base ability.
    perm_forme: u16,
    /// The Endless Battle Clause's staleness: `staleness` (bits 0-1), `pendingStaleness` (bits
    /// 2-3), each [`Pokemon::STALE_INTERNAL`] or [`Pokemon::STALE_EXTERNAL`] (0 for none), and
    /// `volatileStaleness` (bit 4: external, until it leaves the field).
    staleness: u8,
}

impl Pokemon {
    pub const STALE_INTERNAL: u8 = 1;
    pub const STALE_EXTERNAL: u8 = 2;

    /// `volatileStaleness || staleness`, as the end of the turn reads it.
    pub fn staleness(&self) -> u8 {
        if self.staleness & 16 != 0 {
            Self::STALE_EXTERNAL
        } else {
            self.staleness & 3
        }
    }
    pub fn set_staleness(&mut self, staleness: u8) {
        self.staleness = (self.staleness & !3) | staleness;
    }
    pub fn set_pending_staleness(&mut self, staleness: u8) {
        self.staleness = (self.staleness & !12) | staleness << 2;
    }
    pub fn set_volatile_staleness(&mut self, on: bool) {
        self.staleness = (self.staleness & !16) | u8::from(on) << 4;
    }
    /// Eating a restorative berry: the pending staleness becomes the Pokémon's (internal
    /// does not replace external) and is gone.
    pub fn apply_pending_staleness(&mut self) {
        match self.staleness >> 2 & 3 {
            Self::STALE_INTERNAL if self.staleness & 3 != Self::STALE_EXTERNAL => {
                self.set_staleness(Self::STALE_INTERNAL);
            }
            Self::STALE_EXTERNAL => self.set_staleness(Self::STALE_EXTERNAL),
            _ => {}
        }
        self.set_pending_staleness(0);
    }

    /// Set when the faint is processed, not when HP reaches 0 (Showdown's `fainted`).
    const FLAG_FAINTED: u16 = 1;
    /// HP reached 0 and the faint is waiting in the faint queue.
    const FLAG_FAINT_QUEUED: u16 = 2;
    /// Must be replaced at the next switch request.
    const FLAG_SWITCH: u16 = 4;
    /// Showdown's `skipPursuit` (since 437926906; `skipBeforeSwitchOutEventFlag` before): set by
    /// Baton Pass and Shed Tail, and by runPursuitActivation once BeforeSwitchOut has run for a
    /// switch that goes on, so switching it out skips that event. Not cleared by fainting;
    /// cleared on its replacement's switch-in, or when the switch was called off.
    const FLAG_SKIP_SWITCH_OUT: u16 = 8;
    /// Dragged out by Roar or Dragon Tail at the end of the current action.
    const FLAG_FORCE_SWITCH: u16 = 16;
    /// Revived by Revival Blessing while still in its position: not active (Showdown's
    /// `isActive`) until it switches back in, so it cannot be healed, damaged or boosted.
    const FLAG_REVIVED_IN_PLACE: u16 = 32;
    /// The switch flag came from Baton Pass (`switchFlag` 'batonpass', whose selfSwitch is
    /// 'copyvolatile'): the replacement takes over its stat stages and most volatiles.
    const FLAG_BATON_PASS: u16 = 64;
    /// The switch flag came from Shed Tail (selfSwitch 'shedtail'): the replacement takes over
    /// its Substitute.
    const FLAG_SHED_TAIL: u16 = 128;
    /// The switch flag is a move's id (`selfSwitch`: U-turn, Baton Pass, Shed Tail, Chilly
    /// Reception), not `true` (Emergency Exit, Eject Button, Eject Pack, a faint), which Eject
    /// Pack's onUseItem looks for.
    const FLAG_SELF_SWITCH: u16 = 256;
    /// Its faint is being processed and `pokemonLeft` has counted it, though it is not yet
    /// `fainted` (its ability's End runs in between): cleared when it is marked fainted.
    const FLAG_LEFT_COUNTED: u16 = 512;
    /// Gen 3's `truantTurn` (data/mods/gen3/abilities.ts): a property of the Pokémon, kept
    /// when it switches out, set by Truant's onSwitchIn and flipped by its residual.
    const FLAG_TRUANT_TURN: u16 = 1024;
    /// Gen 1's `subFainted` (data/mods/gen1): its substitute broke. A property of the Pokémon,
    /// kept through switches; the next runMove at it clears it.
    const FLAG_GEN1_SUB_FAINTED: u16 = 2048;
    /// Showdown's `pursuitActivated` (437926906): Pursuit activated on this Pokémon as it tried
    /// to switch out. Not cleared by fainting; cleared on its replacement's switch-in, or when
    /// the switch was called off.
    const FLAG_PURSUIT_ACTIVATED: u16 = 4096;

    pub fn pursuit_activated(&self) -> bool {
        self.flag(Self::FLAG_PURSUIT_ACTIVATED)
    }
    pub fn set_pursuit_activated(&mut self, on: bool) {
        self.set_flag(Self::FLAG_PURSUIT_ACTIVATED, on);
    }

    pub fn gen1_sub_fainted(&self) -> bool {
        self.flag(Self::FLAG_GEN1_SUB_FAINTED)
    }
    pub fn set_gen1_sub_fainted(&mut self, on: bool) {
        self.set_flag(Self::FLAG_GEN1_SUB_FAINTED, on);
    }

    fn flag(&self, f: u16) -> bool {
        self.flags & f != 0
    }

    fn set_flag(&mut self, f: u16, on: bool) {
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
        self.set_flag(Self::FLAG_LEFT_COUNTED, false);
    }
    pub fn truant_turn(&self) -> bool {
        self.flag(Self::FLAG_TRUANT_TURN)
    }
    pub fn set_truant_turn(&mut self, on: bool) {
        self.set_flag(Self::FLAG_TRUANT_TURN, on);
    }
    pub fn left_counted(&self) -> bool {
        self.flag(Self::FLAG_LEFT_COUNTED)
    }
    pub fn set_left_counted(&mut self) {
        self.set_flag(Self::FLAG_LEFT_COUNTED, true);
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
    /// Clearing the switch flag also clears where it came from (Baton Pass, Shed Tail); setting
    /// it makes it `true` (see [`Pokemon::set_self_switch_flag`]).
    pub fn set_switch_flag(&mut self, on: bool) {
        self.set_flag(Self::FLAG_SWITCH, on);
        self.set_flag(Self::FLAG_SELF_SWITCH, false);
        if !on {
            self.set_flag(Self::FLAG_BATON_PASS, false);
            self.set_flag(Self::FLAG_SHED_TAIL, false);
        }
    }
    /// The switch flag as a move's `selfSwitch` sets it: the move's id, not `true`.
    pub fn set_self_switch_flag(&mut self) {
        self.set_flag(Self::FLAG_SWITCH, true);
        self.set_flag(Self::FLAG_SELF_SWITCH, true);
    }
    /// `switchFlag === true`: flagged to switch, and not by a move's `selfSwitch`.
    pub fn switch_flag_true(&self) -> bool {
        self.switch_flag() && !self.flag(Self::FLAG_SELF_SWITCH)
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
    fn decode_item(code: u16) -> Option<ItemId> {
        code.checked_sub(1).map(ItemId::new)
    }
    // Two bytes, not the sleek engine's one: a whole dex has up to 536 items.
    fn encode_item(item: Option<ItemId>) -> u16 {
        item.map_or(0, |i| {
            u16::try_from(i.index() + 1).expect("under 65535 items")
        })
    }

    pub fn gender(&self) -> Gender {
        [Gender::Male, Gender::Female, Gender::Genderless][usize::from(self.gender_attacked & 3)]
    }
    fn set_gender(&mut self, gender: Gender) {
        self.gender_attacked = (self.gender_attacked & !3) | gender as u8;
    }
    /// Toxic's damage multiplier stage (`statusState.stage`).
    /// Gen 3's sleep `skippedTime` (data/mods/gen3/conditions.ts): the Sleep Talk and Snore turns
    /// just before switching out, added back at the next switch-in. Kept in the high nibble of
    /// `status_start` (gen 3's `startTime` is Rest's 3 or none).
    pub fn skipped_time(&self) -> u8 {
        self.status_start >> 4
    }

    pub fn set_skipped_time(&mut self, turns: u8) {
        self.status_start = (self.status_start & 0xf) | (turns.min(15) << 4);
    }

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
    /// formeRegression on fainting (a Morpeko that Terastallized Hangry).
    pub fn clear_forme_changed(&mut self) {
        self.toxic_berry &= !0x40;
    }
    /// The Pokémon has Mega Evolved: it stays in its Mega forme for the rest of the battle.
    pub fn mega_evolved(&self) -> bool {
        self.toxic_berry & 0x20 != 0
    }
    pub fn set_mega_evolved(&mut self) {
        self.toxic_berry |= 0x20;
    }
    /// The base game's formeRegression on fainting: back to the submitted forme and ability.
    pub fn clear_mega_evolved(&mut self) {
        self.toxic_berry &= !0x20;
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
    /// `bondTriggered`: Battle Bond has boosted it this battle.
    pub fn bond_triggered(&self) -> bool {
        self.once & 1 != 0
    }
    pub fn set_bond_triggered(&mut self) {
        self.once |= 1;
    }
    /// `terastallized`: it has Terastallized (into its sheet's Tera type).
    pub fn terastallized(&self) -> bool {
        self.once & 2 != 0
    }
    pub fn set_terastallized(&mut self, on: bool) {
        self.once = (self.once & !2) | (u8::from(on) << 1);
    }
    /// Booster Energy's `effectState.started`: its Start has run (as a SwitchIn handler, or
    /// when the Pokémon got it), so its Update may use it.
    pub fn booster_started(&self) -> bool {
        self.once & 8 != 0
    }
    pub fn set_booster_started(&mut self) {
        self.once |= 8;
    }
    /// A switch-in's new `itemState`: not started.
    pub fn clear_booster_started(&mut self) {
        self.once &= !8;
    }
    pub fn slept_by_foe(&self) -> bool {
        self.once & 4 != 0
    }
    pub fn set_slept_by_foe(&mut self, on: bool) {
        self.once = (self.once & !4) | (u8::from(on) << 2);
    }
    /// The permanent forme from Terastallization or Tera Shift, if any (see `perm_forme`).
    pub fn perm_forme(&self) -> Option<SpeciesId> {
        (self.perm_forme != 0).then(|| SpeciesId::new(self.perm_forme - 1))
    }
    pub fn set_perm_forme(&mut self, forme: Option<SpeciesId>) {
        self.perm_forme = forme.map_or(0, |f| f.index() as u16 + 1);
    }
    /// `swordBoost` and `shieldBoost`: Intrepid Sword (Dauntless Shield) has raised its stat
    /// this battle.
    pub fn sword_boost(&self) -> bool {
        self.once & 16 != 0
    }
    pub fn set_sword_boost(&mut self) {
        self.once |= 16;
    }
    pub fn shield_boost(&self) -> bool {
        self.once & 32 != 0
    }
    pub fn set_shield_boost(&mut self) {
        self.once |= 32;
    }
    /// `canTerastallize = null` after an item's permanent formeChange (Primal Reversion): no
    /// Terastallization for the rest of the battle.
    pub fn tera_lost(&self) -> bool {
        self.once & 64 != 0
    }
    pub fn set_tera_lost(&mut self) {
        self.once |= 64;
    }
    /// Gen 4's `itemKnockedOff` (data/mods/gen4/moves.ts): Knock Off took its item, so for the
    /// rest of the battle no item can be taken from it, nor by it (sim/pokemon.ts takeItem).
    pub fn item_knocked_off(&self) -> bool {
        self.once & 128 != 0
    }
    pub fn set_item_knocked_off(&mut self) {
        self.once |= 128;
    }
    /// `syrupTriggered`: Supersweet Syrup has acted once this battle.
    pub fn syrup_triggered(&self) -> bool {
        self.gender_attacked & 4 != 0
    }
    pub fn set_syrup_triggered(&mut self) {
        self.gender_attacked |= 4;
    }
    /// `timesAttacked`: hits taken from other Pokémon's damaging moves (saturating at 31, far
    /// past what Rage Fist counts). Champions resets it in `clearVolatile` (switching out,
    /// fainting), but the hit that knocks a Pokémon out is counted after that, so a revived
    /// Pokémon comes back with it.
    pub fn times_attacked(&self) -> u8 {
        self.gender_attacked >> 3
    }
    pub fn set_times_attacked(&mut self, times: u8) {
        self.gender_attacked = (self.gender_attacked & 7) | (times.min(31) << 3);
    }
}

/// Zacian's and Zamazenta's onBattleStart (their species conditions): holding a Rusted Sword
/// (Shield), it becomes the Crowned forme for the battle (setSpecies and `baseSpecies`, the
/// forme's ability as a forme change), and Iron Head becomes Behemoth Blade (Bash) with that
/// move's PP. Nothing in it draws, so the battle keeps a second sheet built from the rewritten
/// set ([`TeamSheet::started`]) and takes it at the start.
fn crowned(dex: &Dex, set: &PokemonSet) -> Option<PokemonSet> {
    let species = dex.species(dex.species_id(&set.species)?);
    let (forme, signature) = crate::dex::with_id(set.item.as_deref()?, |item| {
        match (species.id.as_str(), item) {
            ("zacian", "rustedsword") => Some(("Zacian-Crowned", "Behemoth Blade")),
            ("zamazenta", "rustedshield") => Some(("Zamazenta-Crowned", "Behemoth Bash")),
            _ => None,
        }
    })?;
    let crowned = dex.species(dex.species_id(forme)?);
    let mut set = set.clone();
    set.species = crowned.name.clone();
    set.ability = crowned.abilities.get("0")?.clone();
    for name in &mut set.moves {
        if crate::dex::to_id(name) == "ironhead" {
            *name = signature.into();
        }
    }
    Some(set)
}

impl Pokemon {
    fn from_set(
        rules: &Rules,
        set: &PokemonSet,
        rng: &mut Rng,
    ) -> Result<(PokemonSheet, Pokemon), SetupError> {
        let dex = rules.dex.0;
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
        // No nature (gens 1-2 sets) is `natures.get('')`, with nothing raised or lowered: Serious.
        let nature_name = if set.nature.is_empty() {
            "Serious"
        } else {
            &set.nature
        };
        let Some(nature) = dex.nature_id(nature_name) else {
            return err(format!("unknown nature {}", set.nature));
        };
        let ability = match crate::dex::with_id(&set.ability, |id| match id {
            "" | "noability" => Some(Ability::NoAbility),
            id => Ability::from_id(id).filter(|&a| is_supported_ability_in(dex, a)),
        }) {
            Some(ability) => ability,
            None => return err(format!("ability {} is not implemented yet", set.ability)),
        };
        let item = match set.item.as_deref().filter(|i| !i.is_empty()) {
            None => None,
            Some(name) => match dex.item_id(name) {
                None => return err(format!("unknown item {name}")),
                Some(id) if !is_supported_item(dex, dex.item(id)) => {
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
        // A typed Hidden Power gives the set its `hpType`, unless it names one.
        let mut hp_type = match set.extra.hidden_power_type.as_deref() {
            Some(name) => match Type::from_name(name) {
                Some(t) => Some(t),
                None => return err(format!("unknown Hidden Power type {name}")),
            },
            None => None,
        };
        for (i, name) in set.moves.iter().enumerate() {
            let Some(id) = dex.move_id(name) else {
                return err(format!("unknown move {name}"));
            };
            let data = dex.move_data(id);
            if data.script == crate::dex::Script::HiddenPower && hp_type.is_none() {
                // (The ids compared without building them: `with_id`.)
                hp_type = crate::dex::with_id(name, |wanted| {
                    dex.moves
                        .iter()
                        .find(|m| crate::dex::with_id(&m.name, |id| id == wanted))
                })
                .map(|m| m.move_type)
                .filter(|&t| t != Type::Normal);
            }
            if !crate::support::is_supported_id_in(dex, id)
                && let Some(reason) = unsupported_reason_in(dex, data)
            {
                return err(format!("move {name}: {reason}"));
            }
            // Two slots of one move (two typed Hidden Powers) share the first's PP in Showdown
            // (`getMoveData` finds slots by id), which the engine does not model; the validator
            // allows none.
            if moves.contains(&Some(id)) {
                return err(format!("move {name}: a second slot of the same move"));
            }
            moves[i] = Some(id);
            max_pp[i] = if dex.champions {
                calc::champions_max_pp(data.pp, data.no_pp_boosts)
            } else {
                calc::max_pp(rules.generation, data.pp, data.no_pp_boosts, &data.id)
            };
        }
        // The Pokemon constructor's `set.level || 100`, where the driver has already made a
        // missing level 50. The format's level rules (Adjust Level) are the validator's:
        // `Format::validated_level`.
        let level = if set.level == 0 { 50 } else { set.level };
        let spread = calc::Spread::of_set(set, rules.generation);
        let hp_type =
            hp_type.unwrap_or_else(|| calc::hidden_power_type(spread.ivs, rules.generation));
        let formula = rules.stat_formula();
        let stats = calc::stored_stats(
            formula,
            dex.species(species),
            spread,
            level,
            dex.nature(nature),
        );
        // canMegaEvo: the item's Mega Stone forme for the set's species (Champions). The base
        // game takes it for the species only if that Mega is from gen 9 on (none in a whole dex:
        // Champions' new Megas are Future there), else for its base species, unless that Mega
        // is the species itself (a Charizard-Gmax with Charizardite Y can Mega Evolve).
        let base_species = &dex.species(species).base_species;
        // Mega Rayquaza: a Mega forme that needs a move (`requiredMove`) instead of a stone, in
        // gen 7 and before or with Past or Future allowed, if the item is not a Z-Crystal.
        let move_mega = ((rules.generation <= 7 || rules.battle_rules.has("pastmegas"))
            && !rules.battle_rules.has("megarayquazaclause"))
        .then(|| {
            let z_crystal = item.is_some_and(|id| dex.item(id).extra.contains_key("zMove"));
            dex.species.iter().position(|forme| {
                forme.is_mega
                    && forme.base_species == dex.species(species).name
                    && !z_crystal
                    && forme.required_move.as_deref().is_some_and(|m| {
                        set.moves
                            .iter()
                            .any(|own| crate::dex::to_id(own) == crate::dex::to_id(m))
                    })
            })
        })
        .flatten()
        .map(|i| dex.species[i].name.clone());
        let mega = move_mega
            .as_ref()
            .or_else(|| {
                item.and_then(|id| {
                    let stones = &dex.item(id).mega_stone;
                    if dex.champions {
                        stones.get(&dex.species(species).name)
                    } else {
                        stones
                            .get(base_species)
                            .filter(|&mega| *mega != dex.species(species).name)
                    }
                })
            })
            .map(|name| (name.as_str(), false))
            // The Blue Orb's (Red Orb's) onSwitchIn: Kyogre (Groudon) becomes its Primal forme.
            .or_else(|| {
                let orb = dex.item(item?).id.as_str();
                match (orb, dex.species(species).name.as_str()) {
                    ("blueorb", "Kyogre") => Some(("Kyogre-Primal", true)),
                    ("redorb", "Groudon") => Some(("Groudon-Primal", true)),
                    _ => None,
                }
            })
            .map(|(name, primal)| {
                let forme = dex.species(dex.species_id(name).expect("Mega formes are in the dex"));
                let ability = crate::dex::with_id(&forme.abilities["0"], Ability::from_id)
                    .filter(|&a| is_supported_ability_in(dex, a))
                    .expect("a supported Mega Stone's forme has a supported ability");
                MegaForme {
                    species: dex.species_id(name).expect("Mega formes are in the dex"),
                    stats: calc::stored_stats(formula, forme, spread, level, dex.nature(nature)),
                    ability,
                    primal,
                    ultra: false,
                }
            })
            .or_else(|| {
                // canUltraBurst: Necrozma-Dawn-Wings or -Dusk-Mane (`baseSpecies.name`) holding
                // Ultranecrozium Z becomes Necrozma-Ultra.
                let ultra = item.is_some_and(|id| dex.item(id).id == "ultranecroziumz")
                    && ["Necrozma-Dawn-Wings", "Necrozma-Dusk-Mane"]
                        .contains(&dex.species(species).name.as_str());
                let id = dex.species_id("necrozmaultra").filter(|_| ultra)?;
                let forme = dex.species(id);
                Some(MegaForme {
                    species: id,
                    stats: calc::stored_stats(formula, forme, spread, level, dex.nature(nature)),
                    ability: crate::dex::with_id(&forme.abilities["0"], Ability::from_id)
                        .filter(|&a| is_supported_ability_in(dex, a))?,
                    primal: false,
                    ultra: true,
                })
            });
        let tera_type = match set.extra.tera_type.as_deref() {
            Some(name) => match Type::from_name(name) {
                Some(t) => t,
                None => return err(format!("unknown Tera type {name}")),
            },
            None => dex.species(species).types[0],
        };
        // A Gigantamax set uses its G-Max move as soon as it Dynamaxes.
        let gigantamax = dex
            .species(species)
            .can_gigantamax
            .as_deref()
            .filter(|_| set.extra.gigantamax)
            .and_then(|name| dex.move_id(name));
        if let Some(gmax) = gigantamax
            && let Some(reason) = unsupported_reason_in(dex, dex.move_data(gmax))
        {
            return err(format!(
                "Gigantamax: {}: {reason}",
                dex.move_data(gmax).name
            ));
        }
        let sheet = PokemonSheet {
            species,
            set_species: species,
            nature,
            level,
            stats,
            moves,
            max_pp,
            spread,
            ability,
            mega,
            tera_type,
            item,
            dynamax_level: set.extra.dynamax_level.map_or(10, |level| level.min(10)),
            // `canGigantamax` is the set species' (Pokemon's `baseSpecies`), fixed for the battle.
            gigantamax,
            hp_type,
            hp_power: if rules.generation <= 5 {
                calc::hidden_power_power(spread.ivs, rules.generation)
            } else {
                60
            },
            happiness: set.extra.happiness.unwrap_or(255),
            tera_captain: set.extra.tera_captain,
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
            once: 0,
            stellar_boosted: 0,
            sketched: None,
            sketch_slot: 0,
            sketch_target: 0,
            perm_forme: 0,
            staleness: 0,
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
    pub fn base_species(&self, dex: &Dex, sheet: &PokemonSheet) -> SpeciesId {
        if let Some(forme) = self.perm_forme() {
            forme
        } else if let Some(mega) = sheet.mega.filter(|_| self.mega_evolved()) {
            mega.species
        } else if self.forme_changed() {
            let from = dex.species(sheet.species).id.as_str();
            let to = match from {
                "mimikyu" => "mimikyubusted",
                "mimikyutotem" => "mimikyubustedtotem",
                // Terastallized while Hangry (until it faints).
                "morpeko" => "morpekohangry",
                // Frozen (frz's onStart).
                "shayminsky" => "shaymin",
                "palafin" => "palafinhero",
                // Ice Face broken (it comes back in snow).
                "eiscue" => "eiscuenoice",
                // Power Construct.
                "zygarde" | "zygarde10" => "zygardecomplete",
                _ => return sheet.species,
            };
            dex.species_id(to).expect("in the dex")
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
        can_terastallize: bool,
        generation: u8,
    ) -> PokemonDump {
        // A transformed Pokémon shows its new species and moves.
        let transform = state.transform;
        let species = transform
            .species
            .or(state.forme)
            .unwrap_or(self.base_species(dex, sheet));
        let (moves, pp) = if transform.species.is_some() {
            (transform.moves, transform.pp)
        } else {
            // Sketch's move for good, Mimic's while it stays in.
            let (mut moves, mut pp) = (sheet.moves, self.pp);
            if self.sketched.is_some() {
                moves[usize::from(self.sketch_slot)] = self.sketched;
            }
            if state.mimic.is_some() {
                moves[usize::from(state.mimic_slot)] = state.mimic;
                pp[usize::from(state.mimic_slot)] = state.mimic_pp;
            }
            (moves, pp)
        };
        PokemonDump {
            species: dex.species(species).id.clone(),
            hp: self.hp,
            max_hp: self.max_hp(),
            status: self.status.showdown_id().map(String::from),
            // The base game's freeze keeps no counters (Champions': at most 3 turns).
            status_state: match self.status {
                Status::Freeze if !dex.champions => Default::default(),
                // Gen 4's sleep counts only `time` (data/mods/gen4/conditions.ts).
                // Gen 4's sleep counts only `time`; Rest's onHit sets `startTime` too. (Gen 3's
                // `skippedTime`, in the high nibble, is not dumped: the driver's keys are time,
                // startTime and stage.)
                Status::Sleep if dex.meta.generation <= 3 && self.status_start & 0xf == 0 => {
                    [("time".to_string(), i32::from(self.status_time))].into()
                }
                // (Gen 2's sleep has no `startTime`, only Rest's: the gen 4 rows below.)
                Status::Sleep if dex.meta.generation <= 3 && dex.meta.generation != 2 => [
                    ("time".to_string(), i32::from(self.status_time)),
                    ("startTime".to_string(), i32::from(self.status_start & 0xf)),
                ]
                .into(),
                Status::Sleep if dex.meta.generation <= 4 && self.status_start == 0 => {
                    [("time".to_string(), i32::from(self.status_time))].into()
                }
                Status::Sleep | Status::Freeze => [
                    ("time".to_string(), i32::from(self.status_time)),
                    ("startTime".to_string(), i32::from(self.status_start)),
                ]
                .into(),
                // (Gen 2's tox keeps its counter in residualdmg.)
                Status::Toxic if dex.meta.generation == 2 => Default::default(),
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
                // Gen 1's twoturnmove has no duration, and its invulnerability (Dig, Fly) takes
                // the move volatile's bit (data/mods/gen1/conditions.ts).
                if generation == 1 {
                    if charging.two_turn() > 0 {
                        volatiles.insert("twoturnmove".into(), BTreeMap::new());
                    }
                    if charging.slot().is_some() {
                        volatiles.insert("invulnerability".into(), BTreeMap::new());
                    }
                } else if charging.two_turn() > 0 {
                    volatiles.insert(
                        "twoturnmove".into(),
                        [("duration".to_string(), i32::from(charging.two_turn()))].into(),
                    );
                }
                if let Some(slot) = charging.slot().filter(|_| generation != 1)
                    && let Some(id) = moves
                        .get(usize::from(slot))
                        .copied()
                        .flatten()
                        .or(state.called_move)
                {
                    // (Gen 2's runMove gives moveUsed no target location: no `targetLoc` but
                    // for a called move's, which twoturnmove's onStart sets.)
                    let mut fields: BTreeMap<String, i32> = BTreeMap::new();
                    if generation != 2 || slot == crate::turn::CALLED {
                        fields.insert("targetLoc".into(), i32::from(charging.target()));
                    }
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
                // 128 and up: below 0 (gen 1's Custom Game underflow, `Battle::pp_of`).
                .map(|(_, pp)| i16::from(pp as i8))
                .collect(),
            item: self.item().map(|i| dex.item(i).id.clone()),
            ability: state.ability.showdown_id().into(),
            can_mega_evo,
            terastallized: self
                .terastallized()
                .then(|| sheet.tera_type.name().to_string()),
            can_terastallize,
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
    /// Wide Guard and Quick Guard, which last until the end of the turn; Crafty Shield and Mat
    /// Block likewise.
    pub wide_guard: bool,
    pub quick_guard: bool,
    pub crafty_shield: bool,
    pub mat_block: bool,
    /// Turns remaining for Reflect, Light Screen, Aurora Veil and Safeguard, 0 when absent.
    pub reflect: u8,
    pub light_screen: u8,
    pub aurora_veil: u8,
    pub safeguard: u8,
    /// Mist's turns remaining, 0 when absent.
    pub mist: u8,
    /// Lucky Chant's turns remaining, 0 when absent: no critical hits on this side.
    pub lucky_chant: u8,
    /// The pledge combinations' side conditions, turns remaining (0 when absent): the rainbow
    /// (`waterpledge`: doubled secondary chances), the sea of fire (`firepledge`: 1/8 of max HP
    /// to all but Fire types each turn) and the swamp (`grasspledge`: a quarter of the Speed).
    pub water_pledge: u8,
    pub fire_pledge: u8,
    pub grass_pledge: u8,
    /// G-Max Cannonade's, Vine Lash's, Wildfire's and Volcalith's side conditions
    /// ([`GMAX_SIDE`]), turns remaining (0 when absent): 1/6 of `baseMaxhp` each turn to the
    /// side's Pokémon not of the move's type.
    pub gmax_side: [u8; 4],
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
    /// `faintedThisTurn` and `faintedLastTurn`: whether a Pokémon on this side fainted this turn
    /// and last turn (Retaliate).
    pub fainted_this_turn: bool,
    /// Gen 1's move selection (side.ts): see [`Gen1Selection`].
    pub gen1: Gen1Selection,
    pub fainted_last_turn: bool,
    /// Slot conditions, by active position: they stay with the position, not the Pokémon.
    pub slot_conditions: [SlotConditions; MAX_ACTIVE],
    /// Entry hazards set on this side.
    pub hazards: Hazards,
    /// A Pokémon on this side has Mega Evolved (runMegaEvo clears `canMegaEvo` for the whole
    /// team: one Mega Evolution per battle).
    pub mega_used: bool,
    /// A Pokémon on this side has Terastallized (terastallize clears `canTerastallize` for the
    /// whole team).
    pub tera_used: bool,
    /// A Pokémon on this side has used a Z-Move (`zMoveUsed`: one per battle).
    pub z_used: bool,
    /// A Pokémon on this side has Ultra Burst (runMegaEvo clears `canUltraBurst` for the whole
    /// team).
    pub ultra_used: bool,
    /// `dynamaxUsed`: the side has Dynamaxed, or cannot at all (outside gen 8, Dynamax Clause).
    pub dynamax_used: bool,
}

/// The G-Max moves' residual side conditions, as [`Side::gmax_side`] has them: their ids and
/// the type they spare.
pub const GMAX_SIDE: [(&str, Type); 4] = [
    ("gmaxcannonade", Type::Water),
    ("gmaxvinelash", Type::Grass),
    ("gmaxwildfire", Type::Fire),
    ("gmaxvolcalith", Type::Rock),
];

/// An entry hazard (a side condition with a `SwitchIn` handler).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hazard {
    StealthRock = 1,
    Spikes,
    ToxicSpikes,
    StickyWeb,
    /// G-Max Steelsurge's `gmaxsteelsurge`: Stealth Rock's damage, Steel-typed (gen 8).
    GmaxSteelsurge,
}

impl Hazard {
    pub const ALL: [Hazard; 5] = [
        Hazard::StealthRock,
        Hazard::Spikes,
        Hazard::ToxicSpikes,
        Hazard::StickyWeb,
        Hazard::GmaxSteelsurge,
    ];

    pub fn showdown_id(self) -> &'static str {
        match self {
            Hazard::StealthRock => "stealthrock",
            Hazard::Spikes => "spikes",
            Hazard::ToxicSpikes => "toxicspikes",
            Hazard::StickyWeb => "stickyweb",
            Hazard::GmaxSteelsurge => "gmaxsteelsurge",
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
    order: [u8; 5],
    spikes: u8,
    toxic_spikes: u8,
    /// Sticky Web's `effectState.source` (side * 6 + team index + 1, 0 for none): the Pokémon
    /// that set it, which gen 8's web lowers Speed from. Kept only in gen 8 (see
    /// `Battle::hazard_switch_in`).
    web_source: u8,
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

    /// The Pokémon that set Sticky Web (see `web_source`), as (side, team index).
    pub fn web_source(self) -> Option<(usize, u8)> {
        let code = self.web_source.checked_sub(1)?;
        Some((usize::from(code) / MAX_TEAM, code % MAX_TEAM as u8))
    }

    pub fn set_web_source(&mut self, (side, pokemon): (usize, u8)) {
        self.web_source = (side * MAX_TEAM) as u8 + pokemon + 1;
    }

    /// `addSideCondition`: starts the hazard, or adds a layer of Spikes or Toxic Spikes
    /// (`onSideRestart`). Fails if it is up and cannot take another layer.
    pub fn add(&mut self, hazard: Hazard) -> bool {
        if !self.has(hazard) {
            let free = self.order.iter().position(|&h| h == 0).expect("5 kinds");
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
        self.order[4] = 0;
        match hazard {
            Hazard::Spikes => self.spikes = 0,
            Hazard::ToxicSpikes => self.toxic_spikes = 0,
            Hazard::StickyWeb => self.web_source = 0,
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
    /// Gen 4's Wish (data/mods/gen4/moves.ts): its `duration` (2 when made), and no `hp` or
    /// `startingTurn`; it heals half the base max HP of the Pokémon in the position as it ends.
    pub wish_duration: u8,
    /// Wish's `startingTurn`: the overflowed turn count when it was made.
    pub wish_turn: u16,
    /// Healing Wish: heals the next Pokémon in the position that needs it.
    pub healing_wish: bool,
    /// Healing Wish's onSwap ran through runEvent (an Ally Switch into the position), which
    /// made its effect state's `target` that Pokémon: fieldEvent then takes the state for a
    /// stale volatile and skips its SwitchIn handler. Only another swap can still trigger it.
    pub healing_wish_dormant: bool,
    /// Lunar Dance: as Healing Wish, also restoring PP; dormant the same way. With both up,
    /// `lunar_dance_first` says it was made before the Healing Wish.
    pub lunar_dance: bool,
    pub lunar_dance_dormant: bool,
    pub lunar_dance_first: bool,
    /// Gen 7's Healing Wish and Lunar Dance last 2 turns (`duration`, data/mods/gen7/moves.ts);
    /// 0 for the later gens' (no duration).
    pub healing_wish_turns: u8,
    pub lunar_dance_turns: u8,
    /// Revival Blessing: the position's switch request revives a fainted Pokémon (1 turn).
    pub revival_blessing: bool,
    /// Future Sight's `futuremove`: the user, as a [`pokemon_code`] (0 when absent), and the
    /// `endingTurn` it hits on.
    pub future_source: u8,
    pub future_turn: u16,
    /// Gen 5's Future Sight also sets a `duration` of 3 (data/mods/gen5/moves.ts): it counts
    /// down at each residual (0 elsewhere).
    pub future_duration: u8,
    /// Gen 4's future move: the damage its getDamage gave when it was used, which it deals
    /// when it hits (`moveData.damage`).
    pub future_damage: u16,
    /// The future move is Doom Desire's, not Future Sight's.
    pub future_doom: bool,
    /// `healreplacement` (a status Z-Move's Z effect: Memento, Parting Shot): the next Pokémon
    /// to switch into the position heals to full.
    pub heal_replacement: bool,
    /// Gen 3's Follow Me (data/mods/gen3/moves.ts): a slot condition for the turn, drawing
    /// foes' moves to whoever is in the position.
    pub follow_me: bool,
    /// Its onFoeRedirectTarget has run: runEvent made its state's `target` the Pokémon in the
    /// position, so the residual sorts it as a volatile's (sub-order 2).
    pub follow_me_ran: bool,
}

impl SlotConditions {
    /// Each condition with the integer fields of its Showdown effect state.
    fn dump(&self) -> BTreeMap<String, BTreeMap<String, i32>> {
        let mut out = BTreeMap::new();
        if self.wish_duration > 0 {
            out.insert(
                "wish".into(),
                [("duration".to_string(), i32::from(self.wish_duration))].into(),
            );
        } else if self.wish_max_hp > 0 {
            let mut fields: BTreeMap<String, i32> =
                [("startingTurn".to_string(), i32::from(self.wish_turn))].into();
            // `hp` is maxhp / 2, an integer only for an even max HP.
            if self.wish_max_hp.is_multiple_of(2) {
                fields.insert("hp".into(), i32::from(self.wish_max_hp / 2));
            }
            out.insert("wish".into(), fields);
        }
        let duration = |turns: u8| -> BTreeMap<String, i32> {
            if turns > 0 {
                [("duration".to_string(), i32::from(turns))].into()
            } else {
                BTreeMap::new()
            }
        };
        if self.healing_wish {
            out.insert("healingwish".into(), duration(self.healing_wish_turns));
        }
        if self.lunar_dance {
            out.insert("lunardance".into(), duration(self.lunar_dance_turns));
        }
        if self.heal_replacement {
            out.insert("healreplacement".into(), BTreeMap::new());
        }
        if self.future_source != 0 {
            let mut fields: BTreeMap<String, i32> =
                [("endingTurn".to_string(), i32::from(self.future_turn))].into();
            if self.future_duration > 0 {
                fields.insert("duration".into(), i32::from(self.future_duration));
            }
            out.insert("futuremove".into(), fields);
        }
        if self.revival_blessing {
            out.insert(
                "revivalblessing".into(),
                [("duration".to_string(), 1)].into(),
            );
        }
        if self.follow_me {
            out.insert("followme".into(), [("duration".to_string(), 1)].into());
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
    /// Gen 3's copies keep the target's max PP (pokemon.ts transformInto: `gen >= 5` gives
    /// them 5); 0 in later gens. The high bit marks a copy of a slot with no `target` (a gen
    /// 3-4 Mimic's or Sketch's: Transform copies `moveSlot.target`): no target can be chosen
    /// for it ([`Transformed::NO_TARGET`]).
    pub max_pp: [u8; 4],
    /// `pokemon.transformed` cleared while the copy stays: Zen Mode's End (from Transform's
    /// setAbility) sets it false.
    pub flag_cleared: bool,
    /// Gen 4 and before: the `pokemon_code` of the Pokémon whose `hpType` and `hpPower` were
    /// copied (Hidden Power's), 0 for the Pokémon's own.
    pub hp_from: u8,
}

impl Transformed {
    /// [`Transformed::max_pp`]'s mark for a copied slot with no `target`.
    pub const NO_TARGET: u8 = 0x80;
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
    IntrepidSword,
    DauntlessShield,
    EmbodyAspectTeal,
    EmbodyAspectWellspring,
    EmbodyAspectHearthflame,
    EmbodyAspectCornerstone,
    TeraShift,
    TeraShell,
    TeraformZero,
    Multitype,
    RksSystem,
    ZenMode,
    Schooling,
    ShieldsDown,
    PowerConstruct,
    IceFace,
    GulpMissile,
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
    Dazzling,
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
    BeadsOfRuin,
    SwordOfRuin,
    TabletsOfRuin,
    VesselOfRuin,
    Battery,
    PowerSpot,
    Steelworker,
    Transistor,
    DragonsMaw,
    RockyPayload,
    Galvanize,
    Normalize,
    TintedLens,
    Neuroforce,
    PrismArmor,
    ShadowShield,
    FullMetalBody,
    IceScales,
    GorillaTactics,
    OrichalcumPulse,
    HadronEngine,
    Teravolt,
    Turboblaze,
    AuraBreak,
    DarkAura,
    MindsEye,
    Triage,
    VictoryStar,
    SereneGrace,
    ToxicBoost,
    FlareBoost,
    Defeatist,
    WonderSkin,
    PropellerTail,
    AirLock,
    MistySurge,
    PrimordialSea,
    DesolateLand,
    DeltaStream,
    StormDrain,
    Protosynthesis,
    QuarkDrive,
    FlowerGift,
    IronBarbs,
    TanglingHair,
    CottonDown,
    PerishBody,
    LingeringAroma,
    ToxicChain,
    PoisonPuppeteer,
    ColorChange,
    AngerShell,
    WimpOut,
    WaterCompaction,
    SteamEngine,
    WindPower,
    WindRider,
    WellBakedBody,
    WonderGuard,
    BeastBoost,
    SoulHeart,
    ChillingNeigh,
    GrimNeigh,
    AsOneGlastrier,
    AsOneSpectrier,
    MyceliumMight,
    Download,
    NeutralizingGas,
    ArenaTrap,
    MagnetPull,
    Costar,
    Commander,
    PowerOfAlchemy,
    Comatose,
    WaterVeil,
    PastelVeil,
    BadDreams,
    Truant,
    SlowStart,
    Dancer,
    BallFetch,
    HoneyGather,
    SpecialOrder,
}

impl Ability {
    pub const ALL: [Ability; 319] = [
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
        Ability::IntrepidSword,
        Ability::DauntlessShield,
        Ability::EmbodyAspectTeal,
        Ability::EmbodyAspectWellspring,
        Ability::EmbodyAspectHearthflame,
        Ability::EmbodyAspectCornerstone,
        Ability::TeraShift,
        Ability::TeraShell,
        Ability::TeraformZero,
        Ability::Multitype,
        Ability::RksSystem,
        Ability::ZenMode,
        Ability::Schooling,
        Ability::ShieldsDown,
        Ability::PowerConstruct,
        Ability::IceFace,
        Ability::GulpMissile,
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
        Ability::Dazzling,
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
        Ability::BeadsOfRuin,
        Ability::SwordOfRuin,
        Ability::TabletsOfRuin,
        Ability::VesselOfRuin,
        Ability::Battery,
        Ability::PowerSpot,
        Ability::Steelworker,
        Ability::Transistor,
        Ability::DragonsMaw,
        Ability::RockyPayload,
        Ability::Galvanize,
        Ability::Normalize,
        Ability::TintedLens,
        Ability::Neuroforce,
        Ability::PrismArmor,
        Ability::ShadowShield,
        Ability::FullMetalBody,
        Ability::IceScales,
        Ability::GorillaTactics,
        Ability::OrichalcumPulse,
        Ability::HadronEngine,
        Ability::Teravolt,
        Ability::Turboblaze,
        Ability::AuraBreak,
        Ability::DarkAura,
        Ability::MindsEye,
        Ability::Triage,
        Ability::VictoryStar,
        Ability::SereneGrace,
        Ability::ToxicBoost,
        Ability::FlareBoost,
        Ability::Defeatist,
        Ability::WonderSkin,
        Ability::PropellerTail,
        Ability::AirLock,
        Ability::MistySurge,
        Ability::PrimordialSea,
        Ability::DesolateLand,
        Ability::DeltaStream,
        Ability::StormDrain,
        Ability::Protosynthesis,
        Ability::QuarkDrive,
        Ability::FlowerGift,
        Ability::IronBarbs,
        Ability::TanglingHair,
        Ability::CottonDown,
        Ability::PerishBody,
        Ability::LingeringAroma,
        Ability::ToxicChain,
        Ability::PoisonPuppeteer,
        Ability::ColorChange,
        Ability::AngerShell,
        Ability::WimpOut,
        Ability::WaterCompaction,
        Ability::SteamEngine,
        Ability::WindPower,
        Ability::WindRider,
        Ability::WellBakedBody,
        Ability::WonderGuard,
        Ability::BeastBoost,
        Ability::SoulHeart,
        Ability::ChillingNeigh,
        Ability::GrimNeigh,
        Ability::AsOneGlastrier,
        Ability::AsOneSpectrier,
        Ability::MyceliumMight,
        Ability::Download,
        Ability::NeutralizingGas,
        Ability::ArenaTrap,
        Ability::MagnetPull,
        Ability::Costar,
        Ability::Commander,
        Ability::PowerOfAlchemy,
        Ability::Comatose,
        Ability::WaterVeil,
        Ability::PastelVeil,
        Ability::BadDreams,
        Ability::Truant,
        Ability::SlowStart,
        Ability::Dancer,
        Ability::BallFetch,
        Ability::HoneyGather,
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
            Ability::IntrepidSword => "intrepidsword",
            Ability::DauntlessShield => "dauntlessshield",
            Ability::EmbodyAspectTeal => "embodyaspectteal",
            Ability::EmbodyAspectWellspring => "embodyaspectwellspring",
            Ability::EmbodyAspectHearthflame => "embodyaspecthearthflame",
            Ability::EmbodyAspectCornerstone => "embodyaspectcornerstone",
            Ability::TeraShift => "terashift",
            Ability::TeraShell => "terashell",
            Ability::TeraformZero => "teraformzero",
            Ability::Multitype => "multitype",
            Ability::RksSystem => "rkssystem",
            Ability::ZenMode => "zenmode",
            Ability::Schooling => "schooling",
            Ability::ShieldsDown => "shieldsdown",
            Ability::PowerConstruct => "powerconstruct",
            Ability::IceFace => "iceface",
            Ability::GulpMissile => "gulpmissile",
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
            Ability::Dazzling => "dazzling",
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
            Ability::BeadsOfRuin => "beadsofruin",
            Ability::SwordOfRuin => "swordofruin",
            Ability::TabletsOfRuin => "tabletsofruin",
            Ability::VesselOfRuin => "vesselofruin",
            Ability::Battery => "battery",
            Ability::PowerSpot => "powerspot",
            Ability::Steelworker => "steelworker",
            Ability::Transistor => "transistor",
            Ability::DragonsMaw => "dragonsmaw",
            Ability::RockyPayload => "rockypayload",
            Ability::Galvanize => "galvanize",
            Ability::Normalize => "normalize",
            Ability::TintedLens => "tintedlens",
            Ability::Neuroforce => "neuroforce",
            Ability::PrismArmor => "prismarmor",
            Ability::ShadowShield => "shadowshield",
            Ability::FullMetalBody => "fullmetalbody",
            Ability::IceScales => "icescales",
            Ability::GorillaTactics => "gorillatactics",
            Ability::OrichalcumPulse => "orichalcumpulse",
            Ability::HadronEngine => "hadronengine",
            Ability::Teravolt => "teravolt",
            Ability::Turboblaze => "turboblaze",
            Ability::AuraBreak => "aurabreak",
            Ability::DarkAura => "darkaura",
            Ability::MindsEye => "mindseye",
            Ability::Triage => "triage",
            Ability::VictoryStar => "victorystar",
            Ability::SereneGrace => "serenegrace",
            Ability::ToxicBoost => "toxicboost",
            Ability::FlareBoost => "flareboost",
            Ability::Defeatist => "defeatist",
            Ability::WonderSkin => "wonderskin",
            Ability::PropellerTail => "propellertail",
            Ability::AirLock => "airlock",
            Ability::MistySurge => "mistysurge",
            Ability::PrimordialSea => "primordialsea",
            Ability::DesolateLand => "desolateland",
            Ability::DeltaStream => "deltastream",
            Ability::StormDrain => "stormdrain",
            Ability::Protosynthesis => "protosynthesis",
            Ability::QuarkDrive => "quarkdrive",
            Ability::FlowerGift => "flowergift",
            Ability::IronBarbs => "ironbarbs",
            Ability::TanglingHair => "tanglinghair",
            Ability::CottonDown => "cottondown",
            Ability::PerishBody => "perishbody",
            Ability::LingeringAroma => "lingeringaroma",
            Ability::ToxicChain => "toxicchain",
            Ability::PoisonPuppeteer => "poisonpuppeteer",
            Ability::ColorChange => "colorchange",
            Ability::AngerShell => "angershell",
            Ability::WimpOut => "wimpout",
            Ability::WaterCompaction => "watercompaction",
            Ability::SteamEngine => "steamengine",
            Ability::WindPower => "windpower",
            Ability::WindRider => "windrider",
            Ability::WellBakedBody => "wellbakedbody",
            Ability::WonderGuard => "wonderguard",
            Ability::BeastBoost => "beastboost",
            Ability::SoulHeart => "soulheart",
            Ability::ChillingNeigh => "chillingneigh",
            Ability::GrimNeigh => "grimneigh",
            Ability::AsOneGlastrier => "asoneglastrier",
            Ability::AsOneSpectrier => "asonespectrier",
            Ability::MyceliumMight => "myceliummight",
            Ability::Download => "download",
            Ability::NeutralizingGas => "neutralizinggas",
            Ability::ArenaTrap => "arenatrap",
            Ability::MagnetPull => "magnetpull",
            Ability::Costar => "costar",
            Ability::Commander => "commander",
            Ability::PowerOfAlchemy => "powerofalchemy",
            Ability::Comatose => "comatose",
            Ability::WaterVeil => "waterveil",
            Ability::PastelVeil => "pastelveil",
            Ability::BadDreams => "baddreams",
            Ability::Truant => "truant",
            Ability::SlowStart => "slowstart",
            Ability::Dancer => "dancer",
            Ability::BallFetch => "ballfetch",
            Ability::HoneyGather => "honeygather",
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
    /// [`ActiveState::last_used_type`] for a typeless move (Struggle, `???`).
    pub const TYPELESS: u8 = u8::MAX;
    /// [`ActiveState::last_used_type`] for gen 3's Beat Up, typeless (`???`) but not Struggle:
    /// gens 3-4's Conversion 2 reads only Struggle as Normal.
    pub const UNKNOWN_TYPE: u8 = u8::MAX - 1;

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
    /// Gen 1's `modifiedStats` for Attack to Speed: the stored stats with the stages (boostBy
    /// works each out again from `stats`) and the paralysis and burn drops (modifyStat) applied,
    /// at least 1 and at most 999. Unused after gen 1.
    pub modified: [u16; 5],
    /// Showdown's cached `speed`: the stored Speed stat after `setSpecies`, refreshed to the
    /// action speed by `updateSpeed`. Handler and event sorts use it, so it can be stale.
    /// Action speeds are capped at 10000, so it fits in 16 bits.
    pub speed: i16,
    pub volatiles: Volatiles,
    /// Moves attempted since switching in (`activeMoveActions`, saturating).
    pub active_move_actions: u8,
    /// `statsRaisedThisTurn` and `statsLoweredThisTurn`: a stat stage rose, or fell, since the
    /// turn began.
    pub stats_raised: bool,
    pub stats_lowered: bool,
    /// `usedItemThisTurn`: the Pokémon used up (or ate, or flung) its item since the turn began.
    pub used_item: bool,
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
    /// it will copy (`boosts`), coded as Opportunist's, and bit 28 `ready`; Eject Pack: bit 29
    /// `eject`.
    pub item_data: u32,
    /// The `attackedBy` entries still marked `thisTurn` with damage above 0: a bit per attacker,
    /// at `side * MAX_TEAM + team index`.
    pub damaged_by: u16,
    /// Every `attackedBy` entry's attacker (gotAttacked: any move that reached the Pokémon, gens
    /// 5 on; gens 3-4 keep theirs in `last_attacked_by`), a bit per attacker as in `damaged_by`,
    /// kept until a turn's end finds the attacker gone; and bit 15,
    /// [`ActiveState::TYPE_NOT_KNOWN`]: `knownType` is false.
    pub attacked_by: u16,
    /// The Metronome item's volatile's state (while [`Assorted::metronome`]).
    pub metronome: MetronomeState,
    /// `moveThisTurnResult`: how the Pokémon's move this turn went.
    pub move_result: MoveResult,
    /// `moveLastTurnResult`: Stomping Tantrum and Temper Flare look for a failure, Metronome for
    /// a success.
    pub move_result_last_turn: MoveResult,
    /// The `attackedBy` entries from foes' damaging moves, latest first, one per foe (only each
    /// foe's latest can be the latest overall), for `getLastDamagedBy(true)` (Metal Burst and
    /// Comeuppance). Showdown drops the entries of foes that have left the field at the end of
    /// the turn, which can uncover an older one. Room for 2, the foes a doubles turn starts
    /// with (only they can hit).
    pub foe_hits: [FoeHit; 2],
    /// Gen 4's `attackedBy` for `getLastAttackedBy()` (Mirror Move): the Pokémon (a
    /// [`pokemon_code`], 0 for none) whose move (any, an ally's or a status move too) got this
    /// one (`gotAttacked`), and the move (None: Struggle), newest first, each Pokémon's latest
    /// only (its older entries leave with it). At a turn's end the entries of Pokémon no longer
    /// active go, so an older attacker's move can come back.
    pub last_attacked_by: [(u8, Option<crate::dex::MoveId>); 3],
    /// Gen 2's newest `attackedBy` entry this turn (`getLastAttackedBy()` with `thisTurn`, for
    /// Counter and Mirror Coat): the attacker (a [`pokemon_code`], 0 for none), its move and
    /// the damage; cleared at the turn's end (older entries no longer count).
    pub gen2_attacked: (u8, Option<crate::dex::MoveId>, u16),
    /// Types `setType` replaced with `???` (Double Shock's Electric, Burn Up's Fire), a bit per
    /// [`Type`] index (both under 8); switching out restores them (`clearVolatile` resets the
    /// species).
    pub removed_types: u8,
    /// The types `setType` gave the Pokémon (Soak, Magic Powder, Reflect Type), as [`Type`]
    /// index + 1 (0 for none: the species' types), and the type `addType` added (Forest's
    /// Curse, Trick-or-Treat), likewise. Switching out restores the species' types.
    pub set_types: [u8; 2],
    pub added_type: u8,
    /// Move slots used since switching in (`moveSlot.used`, a bit per slot), for Last Resort.
    pub moves_used: u8,
    /// Transform's copy of another Pokémon (none while `species` is `None`).
    pub transform: Transformed,
    /// The move a calling move (Copycat) last used, which a lock into the `CALLED` move slot
    /// refers to (the Pokémon need not know it).
    pub called_move: Option<MoveId>,
    /// Gen 1's `lastMove` by id, while the last move is held as `CALLED`: a two-turn move a
    /// calling move uses changes `called_move` on its charging turn but not `lastMove`.
    pub gen1_last_move: Option<MoveId>,
    /// Disable's `effectState.move` by id where no slot gives it: gen 1's (a Transform after it
    /// may move the slots) and a Max Move (gen 8: a Dynamaxed Pokémon's `lastMove`).
    pub disabled_move_id: Option<MoveId>,
    /// Gen 1: an older Mimic's move still in another slot (`mimic` holds the newest): Mimic
    /// called by Metronome or Mirror Move fills that move's slot, so two slots can hold mimicked
    /// moves. Their PP is the slot's own (deductPP keeps the base slot in step).
    pub gen1_mimic2: Option<MoveId>,
    pub gen1_mimic2_slot: u8,
    /// The move Mimic put in the move slot `mimic_slot` (where Mimic was) until the Pokémon
    /// switches out, and its PP (its max PP is the move's own).
    pub mimic: Option<MoveId>,
    pub mimic_slot: u8,
    pub mimic_pp: u8,
    /// The target kind Mimic copied with the move (`move.target` of the last move as its user's
    /// ModifyMove left it), which getMoves offers: an index into the turn module's
    /// `COPIED_TARGETS` plus 1, 0 for the move's own.
    pub mimic_target: u8,
    /// The type of the move the Pokémon last used (`lastMoveUsed.type`, for Conversion 2): a
    /// [`Type`] index + 1, 0 for none yet, [`ActiveState::TYPELESS`] for Struggle's.
    pub last_used_type: u8,
    /// The ability a move gave the Pokémon (Simple Beam, Worry Seed, Skill Swap...); switching
    /// out restores its own (No Ability until abilities exist).
    pub ability: Ability,
    /// The forme a `formeChange` that lasts while the Pokémon stays in gave it (Forecast's,
    /// Stance Change's, Hunger Switch's), if not its base species.
    pub forme: Option<SpeciesId>,
    /// `weighthg` after Autotomize (or a Transform into an Autotomized Pokémon), with the
    /// species it was set for: `setSpecies` (a forme change) resets the weight to the species',
    /// so it holds only while the Pokémon is still that species.
    pub weight: Option<(SpeciesId, u16)>,
    /// The team index of the Pokémon Illusion disguised this one as when it switched in
    /// (`illusion`), while [`Assorted::illusion`] holds: it cannot Dynamax as one that cannot.
    pub illusion_of: u8,
}

/// `moveThisTurnResult`, as Showdown's later checks see it: true, false, null (a recharge turn,
/// a charging turn, a move stopped by Protect, and other `NOT_FAIL`s), or undefined (`None`: no
/// move yet this turn, which Truant's onStart tells from null).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MoveResult {
    #[default]
    None,
    Null,
    Success,
    Failure,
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
            LastMove::None | LastMove::Z => 0,
            LastMove::Struggle => Self::STRUGGLE,
            LastMove::Move(id) => u16::try_from(id.index() + 1).expect("few moves"),
        };
    }
}

/// Gen 1's per-side move selection (sim/side.ts): `lastSelectedMove`, `lastEnemySelectedMove`
/// and `lastSelectedMoveSlot` (set as choices are committed; a frozen or sleeping Pokémon's
/// Fight replays the last selected move), and `lastMove` (announced at a free choice, or used)
/// and `lastEnemyMove` (used), which Counter reads from its target's side. Moves as
/// [`Gen1Selection::code`]s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gen1Selection {
    pub selected: u16,
    pub enemy_selected: u16,
    pub slot: u8,
    pub announced: u16,
    pub used: u16,
}

impl Gen1Selection {
    /// `nomove`, the value before any selection (and no move for `announced` and `used`).
    pub const NO_MOVE: u16 = 0;
    pub const CANNOT_MOVE: u16 = 1;
    pub const STRUGGLE: u16 = 2;
    /// A move's code: its dex index past the special ones.
    pub fn code(id: Option<crate::dex::MoveId>) -> u16 {
        id.map_or(Self::NO_MOVE, |id| id.index() as u16 + 3)
    }
    /// The move a code names, if it is one.
    pub fn move_id(code: u16) -> Option<crate::dex::MoveId> {
        code.checked_sub(3).map(crate::dex::MoveId::new)
    }
}

/// Gen 1's `partialtrappinglock`, packed: its `duration` (3 bits), `totalDuration` (3), the
/// move slot it locks (3: a called move's too), the Pokémon it `locked` (a [`pokemon_code`],
/// 4) and the `damage` each turn repeats (16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gen1Lock(pub u32);

impl Gen1Lock {
    pub fn new(duration: u8, total: u8, slot: u8, locked: u8, damage: u16) -> Gen1Lock {
        Gen1Lock(
            u32::from(duration)
                | u32::from(total) << 3
                | u32::from(slot) << 6
                | u32::from(locked) << 9
                | u32::from(damage) << 13,
        )
    }
    pub fn duration(self) -> u8 {
        (self.0 & 7) as u8
    }
    pub fn set_duration(&mut self, duration: u8) {
        self.0 = self.0 & !7 | u32::from(duration);
    }
    pub fn total(self) -> u8 {
        (self.0 >> 3 & 7) as u8
    }
    pub fn slot(self) -> u8 {
        (self.0 >> 6 & 7) as u8
    }
    pub fn locked(self) -> u8 {
        (self.0 >> 9 & 15) as u8
    }
    pub fn damage(self) -> u16 {
        (self.0 >> 13) as u16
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
    /// The `damaged_by` bit for an attacker.
    pub fn attacker_bit(side: usize, pokemon: u8) -> u16 {
        1 << (side * MAX_TEAM + usize::from(pokemon))
    }

    /// `attacked_by`'s bit for `knownType` false: transformInto into a foe (or into an ally
    /// whose type is unknown) clears knownType, unless the Pokémon is Terastallized; setType
    /// (Soak, Burn Up), Terastallization, setSpecies (a switch-in's clearVolatile, a forme
    /// change) and, from gen 7, a turn's end with an `attackedBy` entry set it again. From gen 6
    /// (where Ghosts are immune to trapping) MaybeTrapPokemon then runs for a Ghost type too.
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
            modified: stats,
            ability: sheet.forme_ability(mega),
            ..ActiveState::default()
        }
    }

    /// Gen 1's `modifyStat`: the modified stat times `modifier` (in floating point, as
    /// Showdown), floored, at least 1.
    pub fn gen1_modify_stat(&mut self, stat: usize, modifier: f64) {
        let i = stat - stat::ATK;
        self.modified[i] = ((f64::from(self.modified[i]) * modifier).floor() as u16).max(1);
    }

    /// Gen 1's `setSpecies` (from `clearVolatile`): the modified stats are the stored ones
    /// again, then paralysis quarters Speed and burn halves Attack.
    pub fn gen1_reset_modified(&mut self, status: Status) {
        self.modified = self.stats;
        match status {
            Status::Paralysis => self.gen1_modify_stat(stat::SPE, 0.25),
            Status::Burn => self.gen1_modify_stat(stat::ATK, 0.5),
            _ => {}
        }
    }
}

/// Conditions on the whole field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Field {
    /// Trick Room's turns remaining, 0 when absent.
    pub trick_room: u8,
    pub weather: Weather,
    /// The weather's turns remaining (0 for a strong weather, which has no duration).
    pub weather_turns: u8,
    /// The weather's `source` (a `pokemon_code`, 0 for none): the strong weathers end when it
    /// leaves, unless another holder of the ability takes over.
    pub weather_source: u8,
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
    /// Echoed Voice's `echoedvoice` pseudo-weather: its turns remaining (0 when absent) and its
    /// power `multiplier` (1 to 5).
    pub echoed_voice: u8,
    pub echoed_voice_multiplier: u8,
    /// `echoedvoice` was added to `field.pseudoWeather` before `fairylock` (the order the
    /// residual gathers them in, which their ties keep).
    pub echoed_voice_first: bool,
    /// Ion Deluge's `iondeluge` pseudo-weather (from Ion Deluge or Plasma Fists): its turns
    /// remaining (1 when it starts, 0 when absent). Normal moves are Electric while it is up.
    pub ion_deluge: u8,
    /// Whether its ModifyType handler has run since it started (a move was used), which gives
    /// its state a target: its residual sorts as a field condition's (5), else a volatile's (2).
    pub ion_deluge_ran: bool,
    /// `battle.lastSuccessfulMoveThisTurn`: the last move that worked this turn (Fusion Bolt and
    /// Fusion Flare read it).
    pub last_successful_move: Option<crate::dex::MoveId>,
    /// Mud Sport's and Water Sport's pseudo-weathers: turns remaining, 0 when absent.
    pub mud_sport: u8,
    pub water_sport: u8,
    /// Whether their BasePower handler has run since they started (see `gravity_ran`).
    pub mud_sport_ran: bool,
    pub water_sport_ran: bool,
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
            crafty_shield: false,
            mat_block: false,
            reflect: 0,
            light_screen: 0,
            aurora_veil: 0,
            safeguard: 0,
            mist: 0,
            lucky_chant: 0,
            water_pledge: 0,
            fire_pledge: 0,
            gmax_side: [0; 4],
            grass_pledge: 0,
            switch_order: [0; MAX_ACTIVE],
            ability_order: [0; MAX_ACTIVE],
            slots: [ActiveState::default(); MAX_ACTIVE],
            total_fainted: 0,
            fainted_this_turn: false,
            gen1: Gen1Selection::default(),
            fainted_last_turn: false,
            slot_conditions: [SlotConditions::default(); MAX_ACTIVE],
            hazards: Hazards::default(),
            mega_used: false,
            tera_used: false,
            z_used: false,
            ultra_used: false,
            dynamax_used: true,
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
                    let mut fresh =
                        ActiveState::fresh(&sheets[index], self.team[index].mega_evolved());
                    // Shaymin-Sky frozen into Shaymin keeps Natural Cure off the field too.
                    if self.team[index].forme_changed()
                        && dex.species(sheets[index].species).id == "shayminsky"
                    {
                        fresh.ability = Ability::NaturalCure;
                    }
                    // A Tera forme or Terapagos-Terastal has that forme's first ability.
                    if let Some(forme) = self.team[index].perm_forme() {
                        fresh.ability = dex
                            .species(forme)
                            .abilities
                            .get("0")
                            .and_then(|a| Ability::from_id(&crate::dex::to_id(a)))
                            .unwrap_or(Ability::NoAbility);
                    }
                    if rules.generation == 1 {
                        let mon = &self.team[index];
                        let status = if mon.fainted() {
                            Status::from_code(mon.status_start)
                        } else {
                            mon.status
                        };
                        fresh.gen1_reset_modified(status);
                    }
                    let state = (0..usize::from(rules.active_per_side))
                        .find(|&slot| self.active[slot] == Some(i))
                        .map_or(fresh, |slot| self.slots[slot]);
                    let can_mega = sheets[index].mega.is_some_and(|m| !m.primal && !m.ultra)
                        && !self.mega_used;
                    // transformInto: a Pokémon transformed into Ogerpon or Terapagos cannot
                    // Terastallize (clearVolatile gives it back).
                    let transformed_tera = state.transform.species.is_some_and(|f| {
                        ["Ogerpon", "Terapagos"].contains(&dex.species(f).base_species.as_str())
                    });
                    // Primal Reversion (an item's formeChange) takes Terastallization away.
                    let can_tera = rules.can_terastallize(&sheets[index], self.tera_used)
                        && !transformed_tera
                        && !self.team[index].tera_lost();
                    let mut dump = self.team[index].dump(
                        dex,
                        &sheets[index],
                        &state,
                        can_mega,
                        can_tera,
                        rules.generation,
                    );
                    if rules.generation == 1 {
                        dump.modified_stats = Some(
                            ["atk", "def", "spa", "spd", "spe"]
                                .into_iter()
                                .zip(state.modified)
                                .map(|(id, value)| (id.to_string(), value))
                                .collect(),
                        );
                    }
                    // Gen 6's stockpile keeps only its layers (data/mods/gen6/moves.ts).
                    if rules.generation <= 6
                        && let Some(stockpile) = dump.volatiles.get_mut("stockpile")
                    {
                        stockpile.retain(|key, _| key == "layers");
                    }
                    // Gen 1's own volatile states (data/mods/gen1/conditions.ts and moves.ts):
                    // mustrecharge has no duration.
                    if rules.generation == 1 {
                        if let Some(fields) = dump.volatiles.get_mut("mustrecharge") {
                            fields.clear();
                        }
                        // Its Disable keeps `slotIndex` and `time` (no duration).
                        if let Some(fields) = dump.volatiles.get_mut("disable") {
                            let locks = state.volatiles.locks;
                            *fields = [
                                ("slotIndex".to_string(), i32::from(locks.disable_slot())),
                                ("time".to_string(), i32::from(locks.disable())),
                            ]
                            .into();
                        }
                        // Its bide keeps `damage` and `time`.
                        if let Some(fields) = dump.volatiles.get_mut("bide") {
                            let bide = state.volatiles.bide;
                            *fields = [
                                ("damage".to_string(), i32::from(bide.total())),
                                ("time".to_string(), i32::from(bide.duration())),
                            ]
                            .into();
                        }
                        // Its partiallytrapped keeps only its duration.
                        if let Some(fields) = dump.volatiles.get_mut("partiallytrapped") {
                            fields.retain(|key, _| key == "duration");
                        }
                        // Its tox keeps no `stage` (residualdmg counts).
                        dump.status_state.remove("stage");
                        // Its lockedmove keeps `time` and `accuracy`, its rage `accuracy`.
                        let accuracy = i32::from(state.volatiles.gen1_accuracy);
                        if let Some(fields) = dump.volatiles.get_mut("lockedmove") {
                            let time = i32::from(state.volatiles.rampage.locked());
                            *fields = [
                                ("time".to_string(), time),
                                ("accuracy".to_string(), accuracy),
                            ]
                            .into();
                        }
                        if let Some(fields) = dump.volatiles.get_mut("rage") {
                            *fields = [("accuracy".to_string(), accuracy)].into();
                        }
                    }
                    // Gen 5's binding takes 1/16 (1/8 with a Binding Band).
                    if rules.generation <= 5
                        && let Some(bind) = dump.volatiles.get_mut("partiallytrapped")
                        && bind.contains_key("boundDivisor")
                    {
                        let banded = state.volatiles.traps.bind_banded();
                        bind.insert("boundDivisor".into(), if banded { 8 } else { 16 });
                    }
                    // Gen 2's lockedmove has no `trueDuration`.
                    if rules.generation == 2
                        && let Some(locked) = dump.volatiles.get_mut("lockedmove")
                    {
                        locked.remove("trueDuration");
                    }
                    // Gen 5's stall counter doubles (data/mods/gen5/conditions.ts). Gen 2's is
                    // 127, halved (a float, so not dumped) on each restart.
                    if let Some(stall) = dump.volatiles.get_mut("stall") {
                        let power = state.volatiles.stall_power;
                        if rules.generation == 2 {
                            if power == 1 {
                                stall.insert("counter".into(), 127);
                            } else {
                                stall.remove("counter");
                            }
                        } else if rules.generation <= 5 {
                            stall.insert("counter".into(), 2i32.pow(u32::from(power)));
                        }
                    }
                    (i, dump)
                })
                .collect(),
            active: self.active[..usize::from(rules.active_per_side)].to_vec(),
            conditions: [
                ("tailwind", self.tailwind > 0, self.tailwind),
                ("wideguard", self.wide_guard, 1),
                ("quickguard", self.quick_guard, 1),
                ("craftyshield", self.crafty_shield, 1),
                ("matblock", self.mat_block, 1),
                ("reflect", self.reflect > 0, self.reflect),
                ("lightscreen", self.light_screen > 0, self.light_screen),
                ("auroraveil", self.aurora_veil > 0, self.aurora_veil),
                ("safeguard", self.safeguard > 0, self.safeguard),
                ("mist", self.mist > 0, self.mist),
                ("luckychant", self.lucky_chant > 0, self.lucky_chant),
                ("waterpledge", self.water_pledge > 0, self.water_pledge),
                ("firepledge", self.fire_pledge > 0, self.fire_pledge),
                ("grasspledge", self.grass_pledge > 0, self.grass_pledge),
                ("gmaxcannonade", self.gmax_side[0] > 0, self.gmax_side[0]),
                ("gmaxvinelash", self.gmax_side[1] > 0, self.gmax_side[1]),
                ("gmaxwildfire", self.gmax_side[2] > 0, self.gmax_side[2]),
                ("gmaxvolcalith", self.gmax_side[3] > 0, self.gmax_side[3]),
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
    /// Gens 2 and 3's `battle.quickClawRoll`: one randomChance(60, 256) or (1, 5) at every
    /// endTurn (battle.ts), held or not; while it is set, a Quick Claw holder's action speed is
    /// 65535 (data/mods/gen3/scripts.ts getActionSpeed).
    pub quick_claw_roll: bool,
    /// Gen 2's getDamage returned false or null for the target being hit (a Return or
    /// Frustration of no power): the hit fails there. Set and read within one hit.
    pub(crate) gen2_damage_failed: bool,
    pub turn: u16,
    pub phase: Phase,
    /// Actions still to run this turn; empty at every decision point.
    pub queue: ActionQueue,
    /// Gen 1's `battle.lastDamage`: the last damage a move dealt (or drained), which Counter
    /// returns double; 0 after a miss or a move that resets it.
    pub last_damage: u16,
    pub faint_queue: FaintQueue,
    /// The turn's actions have started (Showdown's `midTurn`); a switch request mid-turn resumes
    /// the same turn.
    pub mid_turn: bool,
    /// `battle.lastMove`: the last move used by anyone, for Copycat.
    pub last_move: LastMove,
    /// The Pokémon (a `pokemon_code`, 0 for none) whose move is ignoring the other Pokémon's
    /// breakable abilities (Mold Breaker's `ignoreAbility`) until the move ends.
    pub ability_breaker: u8,
    /// Gen 4's Quick Claw is running the move action now (its Custap event): the move's
    /// `sourceEffect` is the item (useMoveInner), so Pressure charges nothing.
    pub quick_claw_move: bool,
    /// `battle.activeTarget` (a `pokemon_code`, 0 for none): the target the move now in use was
    /// aimed at as it began (after ModifyTarget, before redirection), then each target in turn
    /// as hitStepAccuracy and getSpreadDamage reach it, until the action ends. Unaware only acts
    /// on hits on it.
    pub active_target: u8,
    /// `battle.activePokemon` (a `pokemon_code`, 0 for none): the Pokémon whose move is in use,
    /// from runMove's setActiveMove until the action ends (Mega Sol acts while it has it).
    pub active_pokemon: u8,
    /// The move in use is external (`activeMove.isExternal`: a Dancer's copy).
    pub move_external: bool,
    /// `getMoveHitData(move).crit` for the move in use: bit `side * MAX_TEAM + team index` is
    /// set while the last hit on that Pokémon was a critical hit (Anger Point reads it).
    pub crit_hits: u16,
    /// Gen 4's `focussash` volatile (data/mods/gen4/items.ts), a bit per Pokémon as in
    /// `crit_hits`: added by the Focus Sash's onTryHit at full HP, it saves its holder from a
    /// move's knockout until its AfterMoveSecondary (which uses the item up if it did) or the
    /// residual (duration 1). Not in the state dumps (it never lasts to a turn decision).
    pub sash_volatile: u16,
    /// Gen 4's `lifeorb` volatiles, a bit per Pokémon as [`Battle::sash_volatile`]: added by
    /// the Life Orb's onBasePower (a confusion self-hit too), gone with the recoil at
    /// AfterMoveSecondarySelf or at the residual (duration 1), where it ties with the holder's
    /// other unordered volatiles. Dumped after the Pokémon's other volatiles.
    pub life_orb_volatile: u16,
    /// The `focussash` volatile's `activated`: it saved its holder.
    pub sash_activated: u16,
    /// Sparkling Aria's `sparklingaria` volatile, a bit per Pokémon as in `crit_hits`: its
    /// secondary reached the target (not past Shield Dust or Covert Cloak), so onAfterMove
    /// cures the target's burn.
    pub sparkling_aria_hits: u16,
    /// `getMoveHitData(move).typeMod > 0` for the move in use, a bit per Pokémon as in
    /// `crit_hits`: the last hit on it was super effective (Enigma Berry and Weakness Policy read it).
    pub super_effective_hits: u16,
    /// The move in use hits more than once (`move.multihit`: a multi-hit move, Beat Up, or
    /// Parental Bond's second hit), for Berserk.
    pub move_multihit: bool,
    /// The hit being dealt is the move's last planned one (`move.lastHit`).
    pub move_last_hit: bool,
    /// The move in use alternates between two targets (Dragon Darts' `smartTarget`).
    pub move_smart_target: bool,
    /// `move.totalDamage` before the hit now being dealt (Innards Out adds it).
    pub move_total_damage: u32,
    /// Sheer Force's onModifyMove gave the move in use `hasSheerForce`.
    pub move_sheer_force: bool,
    /// The move in use is physical as used (`move.category`, after Shell Side Arm and Photon
    /// Geyser): Ice Face's onDamage reads it.
    pub move_physical: bool,
    /// The move in use is Parting Shot (`activeMove.id`): Eject Pack ignores the falls it brings.
    pub move_parting_shot: bool,
    /// The move in use is Rollout or Ice Ball: gen 7's Disguise takes a contact hit off.
    pub move_rollout: bool,
    /// Sky Drop's onModifyMove found no `skydrop` on its user: the move lifts its target, sure
    /// to hit and making no contact.
    pub move_sky_drop_lift: bool,

    /// The move now in use has had a Stellar Pokémon's one-time boost (`move.stellarBoosted`):
    /// its other hits and targets get it too.
    pub move_stellar_boosted: bool,
    /// A pledge waiting to combine: the ally whose pledge another moved forward (a
    /// `pokemon_code`) and that pledge's code (Fire 1, Grass 2, Water 3: its `sourceEffect`),
    /// taken by the ally's next move action.
    pub pledge_source: Option<(u8, u8)>,
    /// The pledge the move now in use combines with (its `sourceEffect`), 0 for none.
    pub move_pledge: u8,
    /// Stench's or King's Rock's onModifyMove added a flinch to the move in use: decided once,
    /// so a Mummy or Wandering Spirit that takes Stench away mid-move leaves it (and a multi-hit
    /// move keeps rolling it).
    pub move_stench_flinch: bool,
    /// Whether the user of the move in use was grounded at its ModifyType and ModifyMove (0 not
    /// yet known, 1 no, 2 yes): Terrain Pulse's type and doubled power read it there, before
    /// Protean or Libero can ground a Flying user by changing its type.
    pub move_user_grounded: u8,
    /// An Aura Break's onAnyTryPrimaryHit has acted on the move in use (`move.hasAuraBreak`):
    /// Fairy Aura and Dark Aura weaken it instead.
    pub move_aura_break: bool,
    /// A Struggle held as a move, used by a Dynamaxed Pokémon (its own Max Move), met the -ate
    /// abilities' ModifyType before its own onModifyMove made it typeless: `typeChangerBoosted`.
    pub move_struggle_ate: bool,
    /// Serene Grace's onModifyMove doubled the chances of the move in use's secondaries.
    pub move_serene_grace: bool,
    /// The move in use is a status move used as a Z-Move (`isZ` on its active move): Heal Block
    /// lets its heal through.
    pub move_z_status: bool,
    /// Gen 4's Life Orb's onBasePower gave the user its `lifeorb` volatile (a damage calculation
    /// against a target with no Substitute): the recoil after the move.
    pub move_life_orb: bool,
    /// getDamage for a move with `willCrit: false` (gen 4's future moves): no critical hit
    /// roll.
    pub move_no_crit: bool,
    /// Gen 4's crash moves' getDamage (`causedCrashDamage`): the Chople Berry stays out of it.
    pub move_crash_damage: bool,
    /// A move's fixed `damage` set when it is used (gen 4's future move hit), 0 for none.
    pub move_fixed_damage: u16,
    /// The Ruin ability holders (`pokemon_code`s, 0 for none) whose handlers have lowered the
    /// move in use's Attack, Special Attack, Defense and Special Defense (`move.ruinedAtk`...).
    pub move_ruined: [u8; 4],
    /// The weather of the move's target at ModifyMove (`target.effectiveWeather()`), which
    /// Thunder's, Hurricane's and the storms' accuracy follow for every target.
    pub move_accuracy_weather: Weather,
    /// The Pokémon (a `pokemon_code`, 0 for none) whose move infiltrates (Infiltrator's
    /// `move.infiltrates`: past Substitutes, screens and a foe's Safeguard) until it ends; with
    /// [`Battle::BYPASS_SUB`] added, a champions Stalwart user's, whose move only gets past
    /// Substitutes (`flags.bypasssub`).
    pub infiltrator: u8,
    /// The targets (a bit per `pokemon_code - 1`) whose protection the move now in use pierced
    /// (Piercing Drill's and Unseen Fist's `bypassProtect`): it deals them a quarter.
    pub protect_pierced: u16,
    /// The move now in use (`battle.activeMove`, by id), until its action ends: Mail's
    /// onTakeItem reads it.
    pub active_move: Option<crate::dex::MoveId>,
    /// The move that called the one now in use (its `sourceEffect`: Metronome, Copycat, Sleep
    /// Talk...), whose move slot's PP Trump Card reads.
    pub move_caller: Option<crate::dex::MoveId>,
    /// Natural Gift in use: its user (a `pokemon_code`), its type from ModifyType and its power
    /// from PrepareHit (the berry's `naturalGift`), until the move ends (the berry is gone by
    /// the hit).
    pub natural_gift: Option<(u8, Type, u8)>,
    /// `moveThisTurnResult` as a handler set it during the move now in use (Heal Block's
    /// onStart and onRestart), which useMove keeps over the move's own result.
    pub move_result_set: crate::battle::MoveResult,
    /// `beingCalledBack`: the Pokémon (a `pokemon_code`, 0 for none) whose switch out is under
    /// way (Pursuit hits it at double power).
    pub called_back: u8,
    /// The move now in use did nothing whatever its result (Mirror Move and Me First, whose
    /// called move's result is theirs): no `lastSuccessfulMoveThisTurn`.
    pub move_did_nothing: bool,
    /// The move now in use was snatched (its `sourceEffect` is Snatch): Snatch, Protean and a
    /// Choice item leave it alone.
    pub snatching: bool,
    /// The move slot Mystery Berry's onUpdate found (the `leppaberry` volatile's `moveSlot`),
    /// while the berry is eaten.
    pub mystery_slot: Option<u8>,
    /// The turn's chosen actions in the order they ran ([`poke_lockstep_api::Battle::turn_order`]).
    pub turn_order: TurnOrder,
}

/// The turn's chosen switches, Mega Evolutions and moves in the order they ran, by side and
/// slot (who acted first is evidence of Speed). Not part of the state: equality
/// ignores it, so outcomes that differ only in order still merge.
#[derive(Debug, Clone, Copy, Default)]
pub struct TurnOrder {
    len: u8,
    /// `kind << 2 | side << 1 | slot` (kind 0 a switch, 1 a Mega Evolution, 2 a move).
    acted: [u8; 6],
}

impl PartialEq for TurnOrder {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for TurnOrder {}

impl TurnOrder {
    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    /// Records an action as it runs. A turn has at most six (a move or a switch per slot, a
    /// Mega Evolution per side); anything past that is dropped.
    pub(crate) fn push(&mut self, side: usize, slot: usize, acted: poke_lockstep_api::Acted) {
        let kind = match acted {
            poke_lockstep_api::Acted::Switch => 0,
            poke_lockstep_api::Acted::Mega => 1,
            poke_lockstep_api::Acted::Move => 2,
        };
        if let Some(code) = self.acted.get_mut(usize::from(self.len)) {
            *code = (kind << 2 | side << 1 | slot) as u8;
            self.len += 1;
        }
    }

    pub fn actions(&self) -> impl Iterator<Item = (Player, u8, poke_lockstep_api::Acted)> + '_ {
        self.acted[..usize::from(self.len)].iter().map(|&code| {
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
    /// A move used as a Z-Move (`isZ`, which Copycat refuses; a status move's keeps its id).
    Z,
}

impl Battle {
    /// Added to [`Battle::infiltrator`] for a move that only bypasses Substitutes (the champions
    /// Stalwart's onModifyMove, Showdown fa76963dc), and so does not infiltrate.
    pub const BYPASS_SUB: u8 = 0x80;
}

impl Battle {
    /// The data of this battle's mod.
    pub fn dex(&self) -> &'static Dex {
        self.rules.dex.0
    }

    /// The pre-DLC gen 9 mod (gen9predlc, VGC 2023 Reg C and D), which inherits gen9dlc1:
    /// Protosynthesis and Quark Drive (gen9dlc1's: their boosts read no ignoringAbility, and
    /// Protosynthesis drops by the field's weather id, not isWeather) and Illuminate (no
    /// handlers, gen9predlc's).
    pub fn gen9_predlc(&self) -> bool {
        self.dex().meta.module.as_deref() == Some("gen9predlc")
    }

    /// The Isle of Armor gen 8 mod (gen8dlc1, VGC 2020): its Disguise and Ice Face (as gen 7's
    /// Disguise: Rollout's and Ice Ball's `contactHitCount--`, and not on a transformed holder).
    pub fn gen8_dlc1(&self) -> bool {
        self.dex().meta.module.as_deref() == Some("gen8dlc1")
    }

    /// The Ruby/Sapphire and FireRed/LeafGreen gen 3 mods (gen3rs, gen3frlg): Static, Flame
    /// Body, Poison Point and Effect Spore can give a multi-hit move's target the status too
    /// (data/mods/gen3rs/abilities.ts `attemptStatuses`), and Effect Spore draws once, out of
    /// 300, against an attacker with no status.
    pub fn gen3_rs_frlg(&self) -> bool {
        matches!(
            self.dex().meta.module.as_deref(),
            Some("gen3rs" | "gen3frlg")
        )
    }

    /// Whether the battle runs Champions' mechanics (data/mods/champions), not the base game's.
    pub fn champions(&self) -> bool {
        self.rules.dex.0.champions
    }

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
    fn new(setup: &BattleSetup) -> Result<Self, SetupError> {
        let rules = Rules::for_format(&setup.format)
            .filter(|_| Rules::enabled(&setup.format))
            .ok_or_else(|| SetupError(format!("format {} is not supported", setup.format)))?;
        let mut rng = Rng::new(setup.chance);
        let mut sides = Vec::with_capacity(2);
        let mut sheets = Vec::with_capacity(2);
        let mut started_sheets = Vec::with_capacity(2);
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
                .map(|set| Pokemon::from_set(&rules, set, &mut rng))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .unzip();
            let mut padded = [team_sheets[0]; MAX_TEAM];
            padded[..team_sheets.len()].copy_from_slice(&team_sheets);
            sheets.push(padded);
            // The Crowned formes' sheets (Zacian and Zamazenta are genderless: no draws).
            let mut started_team = padded;
            for (i, set) in team.iter().enumerate() {
                if let Some(crowned) = crowned(rules.dex.0, set) {
                    let sheet = Pokemon::from_set(&rules, &crowned, &mut rng.clone())?.0;
                    started_team[i] = PokemonSheet {
                        set_species: padded[i].species,
                        ..sheet
                    };
                }
            }
            started_sheets.push(started_team);
            let mut side = Side::new(&mons);
            side.dynamax_used = !rules.dynamax_allowed();
            sides.push(side);
        }
        let mut battle = Battle {
            rules,
            rng,
            sides: [sides[0], sides[1]],
            sheet: TeamSheet::intern(TeamSheet {
                sides: [sheets[0], sheets[1]],
                unaware: false,
                neutralizing_gas: false,
                started: (started_sheets != sheets).then(|| {
                    TeamSheet::intern(TeamSheet {
                        sides: [started_sheets[0], started_sheets[1]],
                        unaware: false,
                        neutralizing_gas: false,
                        started: None,
                    })
                }),
            }),
            turn: 0,
            phase: Phase::TeamPreview,
            queue: ActionQueue::default(),
            last_damage: 0,
            faint_queue: FaintQueue::default(),
            field: Field::default(),
            switch_count: 0,
            turn_switch_count: 0,
            quick_claw_roll: false,
            gen2_damage_failed: false,
            mid_turn: false,
            last_move: LastMove::None,
            ability_breaker: 0,
            quick_claw_move: false,
            active_target: 0,
            active_pokemon: 0,
            move_external: false,
            crit_hits: 0,
            sparkling_aria_hits: 0,
            sash_volatile: 0,
            sash_activated: 0,
            life_orb_volatile: 0,
            super_effective_hits: 0,
            move_multihit: false,
            move_last_hit: false,
            move_smart_target: false,
            move_parting_shot: false,
            move_rollout: false,
            move_sky_drop_lift: false,
            move_total_damage: 0,
            move_sheer_force: false,
            move_physical: false,
            move_stellar_boosted: false,
            pledge_source: None,
            move_pledge: 0,
            move_stench_flinch: false,
            move_user_grounded: 0,
            move_aura_break: false,
            move_struggle_ate: false,
            move_serene_grace: false,
            move_life_orb: false,
            move_z_status: false,
            move_no_crit: false,
            move_crash_damage: false,
            move_fixed_damage: 0,
            move_ruined: [0; 4],
            move_accuracy_weather: Weather::None,
            infiltrator: 0,
            protect_pierced: 0,
            active_move: None,
            move_caller: None,
            natural_gift: None,
            mystery_slot: None,
            snatching: false,
            move_did_nothing: false,
            called_back: 0,
            move_result_set: MoveResult::None,
            turn_order: TurnOrder::default(),
        };
        if !rules.team_preview {
            for player in Player::BOTH {
                let picked = battle.picked(player);
                let side = &mut battle.sides[player.index()];
                side.brought = std::array::from_fn(|i| i as u8);
                side.brought_count = picked;
            }
            battle.start_battle();
        }
        Ok(battle)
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
        let dex = self.dex();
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
                let volatiles = self.sides[side].slots[slot].volatiles;
                let order = volatiles.order;
                let present = self.volatile_mask(side, slot);
                let mut codes: Vec<usize> = (0..VOLATILE_IDS.len())
                    .filter(|&c| present >> c & 1 != 0)
                    .collect();
                codes.sort_by_key(|&c| order.rank(c));
                // A two-turn move's own volatile is named after the move (`quarkdrive` is
                // Protosynthesis's code, not a move's).
                let move_volatile = dump
                    .volatiles
                    .keys()
                    .find(|id| !VOLATILE_IDS.contains(&id.as_str()) && *id != "quarkdrive")
                    .cloned();
                dump.volatile_order = codes
                    .into_iter()
                    .filter_map(|c| match VOLATILE_IDS[c] {
                        "chargemove" => move_volatile.clone(),
                        "protosynthesis" => Some(volatiles.paradox_id().to_string()),
                        id => Some(id.to_string()),
                    })
                    .collect();
                // Gen 4's `lifeorb` volatile, still there at a decision only when a confusion
                // self-hit added it (it lasts to the residual): a battle that ended or a request
                // mid-turn (not once it fainted). Added this turn, so after the others as a rule.
                // Gen 4's `focussash` volatile likewise, seen only when a battle ends mid-turn.
                let bit = 1 << (side * MAX_TEAM + usize::from(p));
                if self.sash_volatile & bit != 0 && !self.sides[side].team[usize::from(p)].fainted()
                {
                    let mut fields: BTreeMap<String, i32> = [("duration".to_string(), 1)].into();
                    if self.sash_activated & bit != 0 {
                        fields.insert("activated".into(), 1);
                    }
                    dump.volatiles.insert("focussash".into(), fields);
                }
                if self.life_orb_volatile & 1 << (side * MAX_TEAM + usize::from(p)) != 0
                    && !self.sides[side].team[usize::from(p)].fainted()
                {
                    dump.volatiles
                        .insert("lifeorb".into(), [("duration".to_string(), 1)].into());
                }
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
                    ("echoedvoice", self.field.echoed_voice),
                    ("iondeluge", self.field.ion_deluge),
                    ("mudsport", self.field.mud_sport),
                    ("watersport", self.field.water_sport),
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
                "stall" => self.stall_power = 1,
                "allyswitch" => self.ally_switch_power = 1,
                "glaiverush" => self.glaive_rush = true,
                "noretreat" => self.no_retreat = true,
                "powertrick" => self.power_trick = true,
                "powershift" => self.power_shift = true,
                "smackdown" => self.smack_down = true,
                "gastroacid" => self.gastro_acid = true,
                "unburden" => self.unburden = true,
                "flashfire" => self.flash_fire = true,
                "tarshot" => self.tar_shot = true,
                "zenmode" => self.zen_mode = true,
                "truant" => self.truant = true,
                "commanding" => self.commanding = true,
                "commanded" => self.commanded = 1,
                "laserfocus" => self.laser_focus = 1,
                "grudge" => self.grudge = true,
                "rolloutstorage" => self.repeats.set_rollout_storage(2, 0),
                "foresight" => self.foresight = true,
                "miracleeye" => self.miracle_eye = true,
                "embargo" => self.embargo = 1,
                "nightmare" => self.nightmare = true,
                "telekinesis" => self.telekinesis = 1,
                "rage" => self.rage = true,
                "residualdmg" => self.gen1_residual = 1,
                "reflect" => self.gen1_screens |= Volatiles::GEN1_REFLECT,
                "lightscreen" => self.gen1_screens |= Volatiles::GEN1_LIGHT_SCREEN,
                "mist" => self.gen1_screens |= Volatiles::GEN1_MIST,
                "partialtrappinglock" => self.gen1_lock = Gen1Lock::new(2, 2, 0, 1, 0).0,
                "fakepartiallytrapped" => self.gen1_fake = 2,
                "leppaberry" => self.leppa_berry = true,
                "bide" => self.bide.start(0),
                "autotomize" => self.autotomize = 2,
                "mudsport" => self.mud_sport = true,
                "watersport" => self.water_sport = true,
                "substitutebroken" => self.substitute_broken = 1,
                "substitute" => self.substitute = 100,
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
                "protosynthesis" => self.paradox = stat::ATK as u8,
                "furycutter" => self.repeats.set_fury_cutter(1, 1),
                "rollout" => self.repeats.set_rollout(1, 0, 0),
                "iceball" => {
                    self.repeats.set_rollout(1, 0, 0);
                    self.repeats.set_ice_ball(true);
                }
                "defensecurl" => self.repeats.set_defense_curl(true),
                "micleberry" => g.set_micle(1),
                "dynamax" => self.dynamax = 1,
                "gmaxchistrike" => self.chi_strike = 1,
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
        moved.stall_duration = 2;
        moved.ally_switch_duration = 2;
        moved.counter_slot = 3;
        moved.counter_damage = 100;
        moved.lost_focus = true;
        moved.helping_hand_restarts = 1;
        assert_eq!(moved.unread_cleared(), 0);
        assert_eq!(moved.present_by_field(), 0);
        // Each volatile alone takes the long way, and finds itself.
        for (code, id) in VOLATILE_IDS.iter().enumerate() {
            if code == TRAPPER || code == SASH_VOLATILE || code == LIFE_ORB_VOLATILE {
                continue;
            }
            let mut one = moved;
            one.set_present_for_test(id);
            assert_ne!(one.unread_cleared(), 0, "{id}");
            assert_eq!(one.present(), 1u128 << code, "{id}");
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
    fn every_in_scope_mod_is_enabled_and_others_are_out_of_scope() {
        let mut s = setup("gen9championsvgc2026regmc", 4);
        assert!(Battle::new(&s).is_ok());
        let rules = Rules::for_format("gen2ou").unwrap();
        assert_eq!((rules.generation, rules.picked_team_size), (2, 6));
        s.format = "gen9balancedhackmons".into();
        assert!(Rules::for_format("gen9balancedhackmons").is_none());
    }

    #[test]
    fn the_state_is_small_enough_to_copy_cheaply() {
        // engine-all's budget, not the sleek engine's 1,024 bytes: accuracy first, but a copy
        // that grows by kilobytes is a sign of state in the wrong place.
        // 1,536 until gen 7's past-move volatiles met its Z state (1,544); Bide's volatile
        // made it 1,576; 1,600 until gen 4's future-move damage and Wish duration met gen 5's
        // Mud Sport and Water Sport volatiles (1,624); 1,632 until gen 4's `attackedBy` list
        // for Mirror Move (1,664).
        let size = std::mem::size_of::<Battle>();
        // Gen 1's modified stats, 10 bytes a slot, made it 1,664; its lastDamage and move
        // selection, 1,688; its lock accuracy, residualdmg and screens volatiles, 1,696; its
        // partial trapping, 1,720; with gen 4's attackedBy list (1,664 on its own), 1,744; gen
        // 3's Quick Claw roll and Pursuit `targetLoc`, 1,752; gen 3's transformed max PP and
        // Follow Me slot condition, 1,776; gen 4's crash flag for the Chople Berry
        // (`move_crash_damage`), 1,784; gen 2's `attackedBy` entry for Counter, 1,816; gen 1's
        // lastMove and disabled move by id, 1,824; gen 1's second mimicked slot, 1,840; Power
        // Shift's volatile, 1,856.
        assert!(size <= 1856, "Battle is {size} bytes");
    }

    #[test]
    fn active_speeds_follow_turn_order_and_flip_under_trick_room() {
        let mut s = setup("gen9championsvgc2026regmc", 4);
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
            format: "gen9championsvgc2026regmc".into(),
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
        let mut s = setup("gen9championsvgc2026regmc", 4);
        s.teams[0][0].item = Some("Eviolite".into());
        assert!(Battle::new(&s).is_err());
        let mut s = setup("gen9championsvgc2026regmc", 4);
        s.teams[1][2].ability = "Mountaineer".into();
        assert!(Battle::new(&s).is_err());
        assert!(Battle::new(&setup("gen4ou", 4)).is_err());
    }

    #[test]
    fn gen_8_plays_snow_warning_and_its_metronome() {
        // Gen 8's Snow Warning sets hail; an Abomasite holder's Mega forme has Snow
        // Warning too. Both gens play both. Gen 8's Metronome, which can call moves gen 9 dropped
        // (Skull Bash among them), plays in both.
        let one = |format: &str, mon: PokemonSet| BattleSetup {
            format: format.into(),
            chance: ChanceMode::Min,
            teams: [vec![mon.clone()], vec![mon]],
        };
        let snow = PokemonSet {
            ability: "Snow Warning".into(),
            ..set("Abomasnow", &["Ice Shard"])
        };
        let mega = PokemonSet {
            item: Some("Abomasite".into()),
            ..set("Abomasnow", &["Ice Shard"])
        };
        for mon in [snow, mega] {
            assert!(Battle::new(&one("gen9customgame", mon.clone())).is_ok());
            assert!(Battle::new(&one("gen8customgame", mon)).is_ok());
        }
        let metronome = set("Clefable", &["Metronome"]);
        assert!(Battle::new(&one("gen9customgame", metronome.clone())).is_ok());
        assert!(Battle::new(&one("gen8customgame", metronome)).is_ok());
    }

    #[test]
    fn a_side_offers_one_mega_evolution_at_a_time() {
        let mut s = setup("gen9championsvgc2026regmc", 4);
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
        let mut s = setup("gen9championsvgc2026regmc", 4);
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
        let battle = Battle::new(&setup("gen9championsvgc2026regmc", 6)).unwrap();
        let mut out = Vec::new();
        battle.legal_choices(Player::P1, &mut out);
        // 6 x 5 ordered leads, times 4-choose-2 back pairs.
        assert_eq!(out.len(), 180);
        assert!(out.contains(&Choice::team(&[1, 0, 2, 3])));
        assert!(!out.contains(&Choice::team(&[1, 0, 3, 2])));

        let singles = Battle::new(&setup("gen9championsbssregmc", 6)).unwrap();
        out.clear();
        singles.legal_choices(Player::P2, &mut out);
        // 6 leads, times 5-choose-2 back pairs.
        assert_eq!(out.len(), 60);
    }

    #[test]
    fn teams_smaller_than_the_active_slots_are_refused() {
        assert!(Battle::new(&setup("gen9championsvgc2026regmc", 1)).is_err());
        assert!(Battle::new(&setup("gen9championsvgc2026regmc", 2)).is_ok());
        assert!(Battle::new(&setup("gen9championsbssregmc", 1)).is_ok());
    }

    #[test]
    fn small_teams_bring_everyone() {
        let battle = Battle::new(&setup("gen9championsvgc2026regmc", 3)).unwrap();
        let mut out = Vec::new();
        battle.legal_choices(Player::P1, &mut out);
        assert_eq!(out.len(), 6); // 3 x 2 ordered leads, one Pokémon in the back.
    }

    #[test]
    fn a_bad_team_order_is_rejected_without_changing_the_battle() {
        let mut battle = Battle::new(&setup("gen9championsvgc2026regmc", 6)).unwrap();
        let before = battle;
        let good = Choice::team(&[0, 1, 2, 3]);
        let bad = Choice::team(&[0, 0, 2, 3]);
        assert!(battle.apply([Some(&good), Some(&bad)]).is_err());
        assert_eq!(battle, before);
    }
}

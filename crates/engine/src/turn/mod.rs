//! The turn loop: choices, the action queue, move execution, fainting and switching.
//!
//! This is a port of Showdown's flow (`commitChoices`, `turnLoop`, `runAction`, `runMove`,
//! `useMoveInner`, `trySpreadMoveHit`, `faintMessages`, `checkWin`), keeping its order of
//! operations and its random draws. That matters even with forced chance modes: Showdown re-sorts
//! the queue after every action, and in [`ChanceMode::Max`](poke_lockstep_api::ChanceMode::Max) every
//! sort reshuffles speed ties, so the sorts must happen at the same points with the same contents.
//!
//! This module holds the shared types (actions, queues, residual handlers) and the basic state
//! accessors; each submodule adds an `impl Battle` block for one part of the flow:
//!
//! - `flow`: starting the battle, `commitChoices`, `turnLoop`, `runAction`, the Update event.
//! - `choices`: legal choices and applying a decision; `queue`: resolving and sorting actions.
//! - `moves`: BeforeMove, `runMove`, `useMove`; `targets`: targeting and redirection;
//!   `hit`: `trySpreadMoveHit`, accuracy, after-hit effects; `damage`: `getDamage`.
//! - `switching`: switching, Transform, fainting, `checkWin`; `residual`: the Residual event.
//! - `hp`, `status`, `volatiles`, `abilities`, `items`, `field`: the state they name.
//! - `events`: gathered event handlers, sorted as Showdown's `speedSort` sorts them.

use poke_lockstep_api::choice::Gimmick;
use poke_lockstep_api::{Choice, ChoiceError, Player, SlotAction};

use crate::battle::{
    Ability, ActiveState, Assorted, Battle, FoeHit, Hazard, LastMove, Lingering, MAX_ACTIVE,
    MAX_TEAM, MetronomeState, MoveResult, OneTurn, Phase, PokemonSheet, Status, TRAPPER,
    pokemon_code, pokemon_from_code, slot_code, slot_from_code, volatile_code,
};
use crate::calc::{self, CRIT_DENOMINATORS, DamageInput};
use crate::dex::{
    Berry, Boosts, Category, Dex, FixedDamage, Gender, ItemEffect, MoveData, MoveTarget, Script,
    SelfDestruct, Terrain, Weather, stat,
};
use crate::types::Type;

mod abilities;
mod choices;
mod damage;
mod estimate;
mod events;

use events::{Handler, Handlers, StatModifier, speed_sort, sub_order};
mod field;
mod flow;
mod forget;
mod hit;
mod hp;
mod items;
mod moves;
mod ovgc;
mod queue;
mod residual;
mod spreads;
pub use spreads::plain_spread;
mod status;
mod switching;
mod targets;
mod volatiles;
use items::EatEffect;
use items::{MIRROR_HERB_READY, SUPER_EFFECTIVE};
use volatiles::BoostCause;

/// The slot state seen for a Pokémon that is not active: nothing gained, no cached speed.
const NOT_ACTIVE: ActiveState = ActiveState {
    boosts: [0; 7],
    stats: [0; 5],
    speed: 0,
    volatiles: crate::battle::Volatiles::EMPTY,
    active_move_actions: 0,
    turns_active: 0,
    flags: 0,
    hurt: 0,
    ability_state: 0,
    ability_data: 0,
    item_data: 0,
    damaged_by: 0,
    attacked_by: 0,
    metronome: MetronomeState::EMPTY,
    foe_hits: [FoeHit::EMPTY; 2],
    removed_types: 0,
    set_types: [0; 2],
    last_used_type: 0,
    ability: crate::battle::Ability::NoAbility,
    forme: None,
    called_move: None,
    transform: crate::battle::Transformed {
        species: None,
        moves: [None; 4],
        pp: [0; 4],
    },
};

/// A Pokémon's current types (`getTypes`): none at all once Double Shock or Burn Up removed its
/// only one (Showdown's `???`, which matches nothing). Roost takes Flying away for the turn,
/// leaving Normal if nothing else is left.
#[derive(Clone, Copy)]
struct Types {
    types: [Type; 3],
    len: usize,
}

impl std::ops::Deref for Types {
    type Target = [Type];
    fn deref(&self) -> &[Type] {
        &self.types[..self.len]
    }
}

/// The volatile Counter (physical) or Mirror Coat (special) sets up.
fn counter_volatile(data: &MoveData) -> OneTurn {
    if data.category == Category::Physical {
        OneTurn::COUNTER
    } else {
        OneTurn::MIRROR_COAT
    }
}

/// JavaScript's `Math.round(value * n / d)` for non-negative integers: halves round up.
fn round_fraction(value: u32, n: u32, d: u32) -> u32 {
    ((2 * u64::from(value) * u64::from(n) + u64::from(d)) / (2 * u64::from(d))) as u32
}
/// `move_slot` value meaning Struggle.
pub const STRUGGLE: u8 = 4;
/// The move slot of a recharge turn (see [`crate::dex::Dex::recharge`]).
pub const RECHARGE: u8 = 5;
/// The move slot of a move a calling move (Copycat) used, which the Pokémon may not know: its
/// slot state's `called_move`.
pub const CALLED: u8 = 6;

/// The Showdown action kinds the engine uses, with their `order` values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ActionKind {
    #[default]
    BeforeTurn,
    /// `beforeTurnMove`: a move's `beforeTurnCallback` (Counter and Mirror Coat set up).
    BeforeTurnMove,
    Residual,
    Move,
    Switch,
    InstaSwitch,
    /// Revival Blessing's switch choice: revive the fainted Pokémon `switch_to`.
    RevivalBlessing,
    RunSwitch,
    /// `priorityChargeMove`: a move's priorityChargeCallback before the turn's moves (Chilly
    /// Reception's volatile).
    PriorityChargeMove,
    /// `megaEvo`: the Pokémon Mega Evolves before the turn's moves.
    MegaEvo,
}

impl ActionKind {
    fn order(self) -> u32 {
        match self {
            ActionKind::InstaSwitch => 3,
            ActionKind::BeforeTurn => 4,
            ActionKind::BeforeTurnMove => 5,
            ActionKind::RevivalBlessing => 6,
            ActionKind::RunSwitch => 101,
            ActionKind::Switch => 103,
            ActionKind::MegaEvo => 104,
            ActionKind::PriorityChargeMove => 107,
            ActionKind::Move => 200,
            ActionKind::Residual => 300,
        }
    }

    fn has_pokemon(self) -> bool {
        !matches!(self, ActionKind::BeforeTurn | ActionKind::Residual)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Action {
    pub kind: ActionKind,
    pub priority: i8,
    /// Action speeds lie within ±10000, so 16 bits keep the queue small.
    pub speed: i16,
    pub side: u8,
    /// Team index of the acting Pokémon (for switches, the one leaving).
    pub pokemon: u8,
    /// Move slot (0 to 3), or [`STRUGGLE`].
    pub move_slot: u8,
    /// Showdown target location, relative to the user.
    pub target: i8,
    /// For switches: the team index coming in.
    pub switch_to: u8,
    /// An `order` set by a move (3 for After You and Instruct, 201 for Quash); 0 for the kind's
    /// own.
    pub order: u8,
    /// [`Action::AFTER_ROUND`], [`Action::BATON_PASS`], [`Action::SHED_TAIL`],
    /// [`Action::SELF_CURSE`], [`Action::PRANKSTER`], the fractions and [`Action::BOUNCED`].
    pub flags: u8,
    /// `originalTarget`, the Pokémon at the target location when the action was resolved, as
    /// `1 + side * MAX_TEAM + team index` (0 for none), which Snipe Shot keeps to.
    pub original_target: u8,
    /// The move in `move_slot` when the action was resolved (Showdown's action holds the move
    /// itself): a transformed Pokémon's moves change back if it faints or switches out.
    pub move_id: Option<crate::dex::MoveId>,
}

impl Action {
    /// Moved forward by Round (`sourceEffect` Round).
    pub const AFTER_ROUND: u8 = 1;
    /// A switch whose `sourceEffect` is Baton Pass: the replacement takes over the leaving
    /// Pokémon's stat stages and most volatiles.
    pub const BATON_PASS: u8 = 2;
    /// A switch whose `sourceEffect` is Shed Tail: the replacement takes over its Substitute.
    pub const SHED_TAIL: u8 = 4;
    /// Champions: a Curse resolved while its user was not a Ghost type keeps targeting the user
    /// (resolveAction sets the move's target to `self`), even if the user is one by the time it
    /// acts.
    pub const SELF_CURSE: u8 = 8;
    /// Prankster raised the move's priority (`pranksterBoosted`): Dark-type foes are immune to
    /// it. A called move keeps its caller's.
    pub const PRANKSTER: u8 = 16;
    /// `fractionalPriority` +0.1 (Quick Draw) or -0.1 (Stall): the action goes first or last
    /// among actions of its priority, but the move's priority (which Quick Guard, Psychic
    /// Terrain and Upper Hand read) is unchanged.
    pub const FRACTION_UP: u8 = 32;
    pub const FRACTION_DOWN: u8 = 64;
    /// A move Magic Bounce sent back (`hasBounced`): it does not bounce again.
    pub const BOUNCED: u8 = 128;

    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// `fractionalPriority` in tenths: 1, -1 or 0.
    pub fn fraction(&self) -> i64 {
        i64::from(self.has(Action::FRACTION_UP)) - i64::from(self.has(Action::FRACTION_DOWN))
    }

    pub fn set(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    fn order(&self) -> u32 {
        if self.order != 0 {
            u32::from(self.order)
        } else {
            self.kind.order()
        }
    }
}

/// The most actions the queue holds (15 rather than 16: 8 bytes of Battle). A turn
/// starts with at most 12: per active Pokémon a move and its priority-charge or before-turn
/// action (8), a Mega Evolution per side (2), beforeTurn and residual. Running an action
/// removes it first and queues at most one in its place (a switch its runSwitch, Revival
/// Blessing its instaswitch, Instruct the instructed move; After You, Quash and Round move one;
/// Encore cancels the target's actions and queues at most two), so the count never grows
/// within a turn except at a mid-turn switch request, which adds a switch per Pokémon asked
/// (at most 4) after beforeTurn and the requesting action have left: at most 10 + 4. 60,000
/// random battles (the fingerprint's) and the scenario and comparison tests reached 9.
/// A push past it panics ("action queue overflow").
const QUEUE_CAPACITY: usize = 15;

impl ActionKind {
    const ALL: [ActionKind; 10] = [
        ActionKind::BeforeTurn,
        ActionKind::BeforeTurnMove,
        ActionKind::Residual,
        ActionKind::Move,
        ActionKind::Switch,
        ActionKind::InstaSwitch,
        ActionKind::RevivalBlessing,
        ActionKind::RunSwitch,
        ActionKind::PriorityChargeMove,
        ActionKind::MegaEvo,
    ];
}

/// An [`Action`] packed into 8 bytes for the queue. Low bits first: speed (16), flags (8),
/// priority (6, signed), kind (4), side (1), Pokémon (3), move slot (3), switch-in (3), target
/// (3, signed), order (2: the kind's, 3 or 201), original target (4) and move id + 1 (10).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct PackedAction(u64);

impl PackedAction {
    const ORDERS: [u8; 3] = [0, 3, 201];

    fn pack(a: Action) -> PackedAction {
        let order = PackedAction::ORDERS
            .iter()
            .position(|&o| o == a.order)
            .expect("an order the queue can hold");
        let move_id = a.move_id.map_or(0, |id| id.index() as u64 + 1);
        let fields = [
            (u64::from(a.speed as u16), 16),
            (u64::from(a.flags), 8),
            (u64::from(a.priority as u8) & 0x3f, 6),
            (a.kind as u64, 4),
            (u64::from(a.side), 1),
            (u64::from(a.pokemon), 3),
            (u64::from(a.move_slot), 3),
            (u64::from(a.switch_to), 3),
            (u64::from(a.target as u8) & 7, 3),
            (order as u64, 2),
            (u64::from(a.original_target), 4),
            (move_id, 10),
        ];
        let mut packed = 0;
        let mut shift = 0;
        for (value, bits) in fields {
            packed |= value << shift;
            shift += bits;
        }
        let packed = PackedAction(packed);
        debug_assert_eq!(packed.unpack(), a, "the action fits its fields");
        packed
    }

    /// What [`compare_priority`] compares, as one key ordered the same way (lower goes
    /// first): the order, then priority and fraction (higher first), then speed (higher
    /// first). Read from the packed fields without unpacking the rest.
    fn sort_key(self) -> (u32, i64, i32) {
        let bits = |shift: u32, width: u32| (self.0 >> shift) & ((1 << width) - 1);
        let speed = bits(0, 16) as u16 as i16;
        let flags = bits(16, 8) as u8;
        let priority = ((bits(24, 6) << 2) as u8 as i8) >> 2;
        let kind = ActionKind::ALL[bits(30, 4) as usize];
        let order = match PackedAction::ORDERS[bits(47, 2) as usize] {
            0 => kind.order(),
            order => u32::from(order),
        };
        let fraction = i64::from(flags & Action::FRACTION_UP != 0)
            - i64::from(flags & Action::FRACTION_DOWN != 0);
        (
            order,
            -(10 * i64::from(priority) + fraction),
            -i32::from(speed),
        )
    }

    fn unpack(self) -> Action {
        let mut rest = self.0;
        let mut take = |bits: u32| {
            let value = rest & ((1 << bits) - 1);
            rest >>= bits;
            value
        };
        // Signed fields: shift the field's sign bit to the top and back.
        let signed = |value: u64, bits: u32| ((value << (8 - bits)) as u8 as i8) >> (8 - bits);
        let speed = take(16) as u16 as i16;
        let flags = take(8) as u8;
        let priority = signed(take(6), 6);
        let kind = ActionKind::ALL[take(4) as usize];
        let side = take(1) as u8;
        let pokemon = take(3) as u8;
        let move_slot = take(3) as u8;
        let switch_to = take(3) as u8;
        let target = signed(take(3), 3);
        let order = PackedAction::ORDERS[take(2) as usize];
        let original_target = take(4) as u8;
        let move_id = take(10)
            .checked_sub(1)
            .map(|index| crate::dex::MoveId::new(index as u16));
        Action {
            kind,
            priority,
            speed,
            side,
            pokemon,
            move_slot,
            target,
            switch_to,
            order,
            flags,
            original_target,
            move_id,
        }
    }
}

/// The action queue, as a fixed-size array of packed actions so the battle stays `Copy` and
/// small.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ActionQueue {
    items: [PackedAction; QUEUE_CAPACITY],
    len: u8,
}

impl Default for ActionQueue {
    fn default() -> Self {
        ActionQueue {
            items: [PackedAction::default(); QUEUE_CAPACITY],
            len: 0,
        }
    }
}

impl std::fmt::Debug for ActionQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl ActionQueue {
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn iter(&self) -> impl Iterator<Item = Action> + '_ {
        self.items[..self.len()].iter().map(|a| a.unpack())
    }

    fn get(&self, index: usize) -> Action {
        assert!(index < self.len());
        self.items[index].unpack()
    }

    fn set(&mut self, index: usize, action: Action) {
        assert!(index < self.len());
        self.items[index] = PackedAction::pack(action);
    }

    fn peek(&self) -> Option<Action> {
        self.iter().next()
    }

    fn push(&mut self, action: Action) {
        assert!(self.len() < QUEUE_CAPACITY, "action queue overflow");
        self.items[self.len()] = PackedAction::pack(action);
        self.len += 1;
    }

    fn insert(&mut self, index: usize, action: Action) {
        assert!(self.len() < QUEUE_CAPACITY, "action queue overflow");
        let len = self.len();
        self.items.copy_within(index..len, index + 1);
        self.items[index] = PackedAction::pack(action);
        self.len += 1;
    }

    fn shift(&mut self) -> Option<Action> {
        let first = self.peek()?;
        let len = self.len();
        self.items.copy_within(1..len, 0);
        self.len -= 1;
        Some(first)
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn remove(&mut self, index: usize) -> Action {
        let action = self.get(index);
        let len = self.len();
        self.items.copy_within(index + 1..len, index);
        self.len -= 1;
        action
    }

    /// Removes every action of one Pokémon (`cancelAction`).
    fn cancel(&mut self, side: u8, pokemon: u8) {
        let mut kept = ActionQueue::default();
        for action in self.iter() {
            if !(action.kind.has_pokemon() && action.side == side && action.pokemon == pokemon) {
                kept.push(action);
            }
        }
        *self = kept;
    }

    /// Whether each action goes strictly before the next ([`compare_priority`] < 0), read
    /// from the packed fields it compares.
    fn strictly_sorted(&self) -> bool {
        self.items[..self.len()]
            .windows(2)
            .all(|w| w[0].sort_key() < w[1].sort_key())
    }

    /// The actions unpacked, for sorting: the array and the length.
    fn unpacked(&self) -> ([Action; QUEUE_CAPACITY], usize) {
        let mut out = [Action::default(); QUEUE_CAPACITY];
        for (slot, action) in out.iter_mut().zip(self.iter()) {
            *slot = action;
        }
        (out, self.len())
    }

    /// Replaces the actions with `actions`, which must be no more than the capacity.
    fn replace(&mut self, actions: &[Action]) {
        self.clear();
        for &action in actions {
            self.push(action);
        }
    }
}

/// Pokémon whose HP reached 0, waiting for `faintMessages`, 16 bits each in one word, the first
/// in the low bits (8 bytes instead of 13). An entry holds the Pokémon as
/// `1 + side * MAX_TEAM + team index` (bits 0-3), the Pokémon whose move knocked it out
/// (`source` with a move `effect`) coded the same way, or 0 (bits 4-7), and whether that move
/// was a future move (bit 8). Entries are never 0, so the length is where the bits end. Only
/// active Pokémon faint, each once before faintMessages runs (`faint_queued`): at most four.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FaintQueue(u64);

/// A queued faint: side, team index, the move user that caused it, if any, and whether the move
/// was a future move (Future Sight), which Destiny Bond ignores.
type Faint = (usize, u8, Option<(usize, u8)>, bool);

impl FaintQueue {
    const ENTRY_BITS: u32 = 16;

    /// The Pokémon's code in an entry: `1 + side * MAX_TEAM + team index`.
    fn code(side: usize, pokemon: u8) -> u64 {
        (1 + side * MAX_TEAM) as u64 + u64::from(pokemon)
    }

    /// The side and team index of a nonzero code.
    fn decode(code: u64) -> (usize, u8) {
        let index = (code - 1) as usize;
        (index / MAX_TEAM, (index % MAX_TEAM) as u8)
    }

    pub(crate) fn len(self) -> u8 {
        (u64::BITS - self.0.leading_zeros()).div_ceil(Self::ENTRY_BITS) as u8
    }

    fn push(&mut self, side: usize, pokemon: u8) {
        let len = u32::from(self.len());
        assert!(len < 2 * MAX_ACTIVE as u32, "faint queue overflow");
        self.0 |= Self::code(side, pokemon) << (len * Self::ENTRY_BITS);
    }

    /// Records the move user that knocked out the Pokémon queued last (and whether its move
    /// was a future move).
    fn set_last_source(&mut self, (side, pokemon): (usize, u8), future: bool) {
        let last = u32::from(self.len())
            .checked_sub(1)
            .expect("a queued faint");
        let shift = last * Self::ENTRY_BITS + 4;
        let source = Self::code(side, pokemon) | u64::from(future) << 4;
        self.0 = self.0 & !(0x1f << shift) | source << shift;
    }

    fn shift(&mut self) -> Option<Faint> {
        let entry = self.0 & 0xffff;
        if entry == 0 {
            return None;
        }
        self.0 >>= Self::ENTRY_BITS;
        let (side, pokemon) = Self::decode(entry & 0xf);
        let source = Some(entry >> 4 & 0xf)
            .filter(|&code| code != 0)
            .map(Self::decode);
        Some((side, pokemon, source, entry & 0x100 != 0))
    }
}

/// Showdown's `comparePriority` for the fields these actions use: order (low first), priority
/// (high first), speed (high first). Negative means `a` goes first.
fn compare_priority(a: &Action, b: &Action) -> i64 {
    let order = i64::from(a.order()) - i64::from(b.order());
    if order != 0 {
        return order;
    }
    // Showdown sorts by `priority + fractionalPriority`.
    let priority =
        (10 * i64::from(b.priority) + b.fraction()) - (10 * i64::from(a.priority) + a.fraction());
    if priority != 0 {
        return priority;
    }
    i64::from(b.speed) - i64::from(a.speed)
}

/// A handler of fieldEvent('SwitchIn') for a Pokémon switching in.
#[derive(Debug, Clone, Copy)]
enum SwitchIn {
    /// tox's onSwitchIn: the badly poisoned counter starts over.
    Toxic,
    HealingWish,
    Hazard(Hazard),
    Ability,
    Item,
    /// White Herb's onAnySwitchIn (from any holder).
    WhiteHerb,
    /// Opportunist's onAnySwitchIn (from any holder).
    Opportunist,
    /// Mirror Herb's onAnySwitchIn (from any holder).
    MirrorHerb,
    /// Commander's onAnySwitchIn (from any holder).
    Commander,
}

/// The priority of an ability's SwitchIn handler (its `onSwitchIn`, or its `onStart` run as
/// one), or `None` for an ability without one.
fn ability_switch_in_priority(ability: Ability) -> Option<i8> {
    match ability {
        Ability::Unnerve => Some(1),
        Ability::Hospitality | Ability::Forecast | Ability::Costar => Some(-2),
        Ability::SlowStart => Some(0),
        Ability::Mimicry => Some(-1),
        Ability::Intimidate
        | Ability::Drizzle
        | Ability::Drought
        | Ability::SandStream
        | Ability::SnowWarning
        | Ability::ElectricSurge
        | Ability::GrassySurge
        | Ability::PsychicSurge
        | Ability::Pressure
        | Ability::Frisk
        | Ability::Forewarn
        | Ability::Anticipation
        | Ability::ScreenCleaner
        | Ability::SupersweetSyrup
        | Ability::CloudNine
        | Ability::Trace
        | Ability::Imposter
        | Ability::MoldBreaker
        | Ability::SupremeOverlord
        | Ability::FairyAura
        | Ability::CuriousMedicine
        | Ability::Download
        | Ability::SpecialOrder => Some(0),
        _ => None,
    }
}

/// `hasSheerForceBoost`: Sheer Force strengthens the move though it has no secondaries.
fn has_sheer_force_boost(data: &MoveData) -> bool {
    data.extra
        .get("hasSheerForceBoost")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// The type an -ate ability turns Normal moves into.
fn type_changer(ability: Ability) -> Option<Type> {
    match ability {
        Ability::Aerilate => Some(Type::Flying),
        Ability::Pixilate => Some(Type::Fairy),
        Ability::Refrigerate => Some(Type::Ice),
        Ability::Dragonize => Some(Type::Dragon),
        _ => None,
    }
}

/// Moves whose type the -ate abilities leave alone.
const NO_MODIFY_TYPE: [&str; 7] = [
    "judgment",
    "multiattack",
    "naturalgift",
    "revelationdance",
    "technoblast",
    "terrainpulse",
    "weatherball",
];

/// Whether an ability has a flag (`notrace`, `breakable`, ...), from the dex (Simple and Insomnia,
/// outside the pool's dex, are breakable).
fn ability_flag(ability: Ability, flag: &str) -> bool {
    match ability {
        Ability::NoAbility => false,
        Ability::Simple | Ability::Insomnia => flag == "breakable",
        _ => {
            let dex = Dex::get();
            dex.ability_id(ability.showdown_id())
                .and_then(|id| dex.ability(id).extra.get("flags"))
                .and_then(|flags| flags.get(flag))
                .is_some_and(|v| v.as_i64().unwrap_or(0) != 0)
        }
    }
}

/// The secondary Fling adds for a thrown item with a status or volatile.
fn fling_secondary(fling: &crate::dex::Fling) -> crate::dex::Secondary {
    crate::dex::Secondary {
        chance: None,
        boosts: None,
        self_boosts: None,
        status: fling.status.clone(),
        volatile_status: fling.volatile_status.clone(),
    }
}

/// The secondary King's Rock adds: a 10% flinch.
fn kings_rock_flinch() -> &'static crate::dex::Secondary {
    static FLINCH: std::sync::OnceLock<crate::dex::Secondary> = std::sync::OnceLock::new();
    FLINCH.get_or_init(|| crate::dex::Secondary {
        chance: Some(10),
        boosts: None,
        self_boosts: None,
        status: None,
        volatile_status: Some("flinch".into()),
    })
}

/// A `BeforeMove` handler, as gathered for [`Battle::before_move`].
#[derive(Debug, Clone, Copy)]
enum BeforeMove {
    GlaiveRush,
    ChillyReception,
    MustRecharge,
    Sleep,
    Freeze,
    Flinch,
    Disable,
    ThroatChop,
    HealBlock,
    Gravity,
    Taunt,
    /// A foe's Imprison, by the imprisoning Pokémon.
    Imprison(usize, u8),
    Confusion,
    Attract,
    Paralysis,
    ChoiceLock,
}

/// An end-of-turn effect waiting to run (one of `fieldEvent('Residual')`'s handlers, sorted by
/// its `onResidualOrder`, speed and sub-order: see [`Handler`]).
#[derive(Debug, Clone, Copy)]
struct Residual {
    side: usize,
    pokemon: u8,
    effect: ResidualEffect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResidualEffect {
    Status(Status),
    ShedSkin,
    Hydration,
    Healer,
    Harvest,
    CudChew,
    Pickup,
    HungerSwitch,
    /// Flinch, Protect and the other one-turn volatiles have no residual handler, but their
    /// `duration` of 1 runs out here.
    OneTurn(OneTurn),
    /// `mustrecharge`'s `duration` of 2 counts down here too.
    MustRecharge,
    /// `stall`'s duration of 2 counts down too.
    Stall,
    /// So does `allyswitch`'s.
    AllySwitch,
    /// Wish heals at the end of the turn after it was made.
    Wish,
    /// Future Sight hits at the end of the turn after next (order 3).
    FutureSight,
    /// Revival Blessing's slot condition lasts the turn.
    RevivalBlessing,
    /// The duration of Taunt, Encore, Disable, Heal Block or Throat Chop (its index in
    /// [`LOCK_IDS`] says which).
    Lock(u8),
    /// Aqua Ring (order 6) and Ingrain (7) heal; Leech Seed (8), Curse (12) and Salt Cure (13)
    /// hurt; Syrup Bomb (14) lowers Speed until its duration runs out; Yawn (23) and Perish Song
    /// (24) count down to sleep and fainting.
    AquaRing,
    Ingrain,
    LeechSeed,
    Curse,
    SaltCure,
    SyrupBomb,
    Yawn,
    PerishSong,
    /// Binding moves' `partiallytrapped` (order 13) takes 1/8 of max HP until its duration runs
    /// out; Octolock (14) lowers Defense and Special Defense. Both end once their user is gone.
    Bind,
    Octolock,
    /// Fairy Lock's duration.
    FairyLock,
    /// Leftovers (order 5, sub-order 4) heals 1/16 of max HP.
    Leftovers,
    /// Speed Boost (order 28, sub-order 2) raises Speed; Moody (28, 2) raises one stat by 2
    /// and lowers another.
    SpeedBoost,
    Moody,
    /// Slow Start (order 28, sub-order 2): the counter runs down once the holder has been in
    /// since the turn began.
    SlowStart,
    /// Opportunist (order 29, an ability's sub-order 7) copies the raises it saw.
    Opportunist,
    /// White Herb (order 29, sub-order 8) resets lowered stages.
    WhiteHerb,
    /// Flame Orb and Toxic Orb (order 28, sub-order 3) burn or badly poison their holder.
    StatusOrb(Status),
    /// Mirror Herb (order 29, sub-order 8) is used up once it has seen a foe's raise.
    MirrorHerb,
    /// Lock-On (no order) and Electrify (no order) count down; Magnet Rise (order 18) too.
    LockOn,
    Electrify,
    MagnetRise,
    /// `twoturnmove`'s duration (no order), which takes the move's volatile with it, and the
    /// move's own (Fly and the like, no order).
    TwoTurn,
    ChargeMove,
    /// `lockedmove`: its duration, then its onResidual (no residual order).
    LockedMove,
    /// `uproar`: its duration, then its onResidual (order 28, sub-order 1).
    Uproar,
    /// The weather's duration, then its `Weather` event (sandstorm damage).
    Weather,
    /// The terrain's duration: the terrain it was gathered for and the turns it had left.
    Terrain(Terrain, u8),
    /// Grassy Terrain's healing, one handler per active Pokémon.
    GrassyHeal,
    /// Side and field conditions' durations.
    Tailwind,
    Reflect,
    LightScreen,
    AuroraVeil,
    Safeguard,
    WideGuard,
    QuickGuard,
    TrickRoom,
    Gravity,
    WonderRoom,
    MagicRoom,
}

/// What one hit of a move did (see [`Battle::spread_move_hit`]).
#[derive(Default)]
struct HitResult {
    /// The targets still affected.
    kept: PerTarget<(usize, u8)>,
    /// The HP each lost to the hit (`None` if it was not damaged).
    dealt: PerTarget<Option<u32>>,
    /// The total damage dealt.
    total: u32,
    /// Whether each was shielded by its Substitute (hit, but left alone), or left alone after
    /// a NOT_FAIL (a failed heal).
    shielded: PerTarget<bool>,
    /// A status move a Substitute stopped (TryPrimaryHit's null): no target is kept, but the
    /// hit counts, as the hit loop turns the null into 0 damage.
    blocked_by_sub: bool,
}

/// What every hit of one use of a move shares.
#[derive(Clone, Copy)]
struct MoveUse<'a> {
    side: usize,
    user: u8,
    data: &'a MoveData,
    /// `None` for typeless Struggle.
    move_type: Option<Type>,
    /// Hits more than one target, for the spread damage modifier.
    spread: bool,
    /// Called forward by another Round (`sourceEffect` Round), which doubles its power.
    after_round: bool,
    /// The move's category is physical (Shell Side Arm can become physical).
    physical: bool,
    /// Beat Up's base power for each hit, then zeros (see [`Battle::beat_up_powers`]).
    beat_up: [u8; MAX_TEAM],
    /// Parental Bond's onPrepareHit made it hit twice (the second for a quarter).
    parental_bond: bool,
}

/// The volatiles a [`ResidualEffect::Lock`] counts down, by index.
const LOCK_IDS: [&str; 5] = ["taunt", "encore", "disable", "healblock", "throatchop"];

/// Showdown's `order` for a handler with no `onResidualOrder`: after every order there is (the
/// highest is 29).
const NO_ORDER: u8 = u8::MAX;

fn player(side: usize) -> Player {
    if side == 0 { Player::P1 } else { Player::P2 }
}

/// What a switch-in takes over from the Pokémon it replaces (`copyVolatileFrom`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Copy {
    Nothing,
    BatonPass,
    ShedTail,
}

/// `copyVolatileFrom` for Baton Pass: the replacement starts afresh (`clearVolatile`), then
/// takes the stat stages and every volatile without `noCopy`, keeping their state; Power Trick's
/// onCopy swaps its own Attack and Defense, Gastro Acid's leaves Disguise alone. Left behind: Counter, Mirror Coat, Glaive Rush,
/// Encore, Disable, Torment, Imprison, Salt Cure, Syrup Bomb, Yawn, Destiny Bond, Mean Look's
/// trap, Stockpile, Minimize, Lock-On, Attract, and the last move used.
fn baton_pass_state(from: &ActiveState, fresh: ActiveState) -> ActiveState {
    let mut state = fresh;
    state.boosts = from.boosts;
    let (old, new) = (&from.volatiles, &mut state.volatiles);
    new.one_turn = old.one_turn;
    new.one_turn.remove(OneTurn::COUNTER);
    new.one_turn.remove(OneTurn::MIRROR_COAT);
    new.confusion = old.confusion;
    new.must_recharge = old.must_recharge;
    new.set_stall_power(old.stall_power());
    new.set_stall_duration(old.stall_duration());
    new.ally_switch_power = old.ally_switch_power;
    new.ally_switch_duration = old.ally_switch_duration;
    new.set_no_retreat(old.no_retreat());
    new.set_power_trick(old.power_trick());
    // (`flashfire` is `noCopy` again in the champions mod, 7aa073fb2: it is not passed.)
    new.substitute = old.substitute;
    if old.power_trick() {
        state.stats.swap(0, stat::DEF - stat::ATK);
    }
    new.locks.set_taunt(old.locks.taunt());
    new.locks.set_throat_chop(old.locks.throat_chop());
    new.locks.set_heal_block(old.locks.heal_block());
    let (o, n) = (old.lingering, &mut new.lingering);
    n.set_leech_seed(o.leech_seed());
    n.set_aqua_ring(o.aqua_ring());
    n.set_ingrain(o.ingrain());
    n.set_curse(o.curse());
    n.set_perish_song(o.perish_song());
    new.traps.set_octolock(old.traps.octolock());
    new.traps
        .set_bind(old.traps.bind(), old.traps.bind_source());
    new.traps.set_bind_banded(old.traps.bind_banded());
    let (o, n) = (old.assorted, &mut new.assorted);
    n.set_focus_energy(o.focus_energy());
    n.set_dragon_cheer(o.dragon_cheer());
    n.set_charge(o.charge());
    n.set_magnet_rise(o.magnet_rise());
    n.set_electrify(o.electrify());
    n.set_metronome(o.metronome());
    state.metronome = from.metronome;
    // Gastro Acid's onCopy: it drops off a `cantsuppress` ability (Disguise).
    new.set_gastro_acid(old.gastro_acid() && !ability_flag(fresh.ability, "cantsuppress"));
    // copyVolatileFrom adds them in the leaving Pokémon's order (the next reconcile drops the
    // ones left behind).
    new.order = old.order;
    state
}

impl Battle {
    fn active_per_side(&self) -> usize {
        usize::from(self.rules.active_per_side)
    }

    /// What the Pokémon is: species, stats, moves (fixed for the battle).
    fn sheet(&self, side: usize, pokemon: u8) -> &'static PokemonSheet {
        &self.sheet.sides[side][usize::from(pokemon)]
    }

    /// The slot state of the Pokémon just switched in (`clearVolatile`), in its current forme.
    fn fresh_state(&self, side: usize, pokemon: u8) -> ActiveState {
        let mon = self.mon(side, pokemon);
        let mut state = ActiveState::fresh(self.sheet(side, pokemon), mon.mega_evolved());
        // After a permanent forme change, the forme's stats (Palafin-Hero's).
        if mon.forme_changed() {
            let stats =
                self.species_stats(side, pokemon, mon.base_species(self.sheet(side, pokemon)));
            state.stats.copy_from_slice(&stats[stat::ATK..=stat::SPE]);
            state.speed = stats[stat::SPE] as i16;
        }
        state
    }

    /// The stats the Pokémon's stat points and nature give on `species`' base stats.
    fn species_stats(
        &self,
        side: usize,
        pokemon: u8,
        species: crate::dex::SpeciesId,
    ) -> crate::dex::StatArray {
        let dex = Dex::get();
        let sheet = self.sheet(side, pokemon);
        calc::champions_stats(
            dex.species(species).base_stats,
            sheet.stat_points,
            dex.nature(sheet.nature),
        )
    }

    /// The Pokémon's species (`species`): a transformed one's is its target's; then the forme a
    /// forme change gave it while in (Forecast, Stance Change, Hunger Switch); then its base
    /// species.
    fn species_of(&self, side: usize, pokemon: u8) -> crate::dex::SpeciesId {
        self.species_in(self.st(side, pokemon), side, pokemon)
    }

    /// [`Battle::species_of`], with the Pokémon's slot state.
    fn species_in(&self, state: &ActiveState, side: usize, pokemon: u8) -> crate::dex::SpeciesId {
        state.transform.species.or(state.forme).unwrap_or_else(|| {
            self.mon(side, pokemon)
                .base_species(self.sheet(side, pokemon))
        })
    }

    /// The Pokémon's move slots (`moveSlots`): a transformed one's are its target's.
    fn moves_of(&self, side: usize, pokemon: u8) -> [Option<crate::dex::MoveId>; 4] {
        let transform = self.st(side, pokemon).transform;
        if transform.species.is_some() {
            transform.moves
        } else {
            self.sheet(side, pokemon).moves
        }
    }

    /// A move slot's PP (a transformed Pokémon's own copies).
    fn pp_of(&self, side: usize, pokemon: u8, slot: u8) -> u8 {
        let transform = self.st(side, pokemon).transform;
        if transform.species.is_some() {
            transform.pp[usize::from(slot)]
        } else {
            self.mon(side, pokemon).pp[usize::from(slot)]
        }
    }

    fn pp_mut(&mut self, side: usize, pokemon: u8, slot: u8) -> &mut u8 {
        if self.st(side, pokemon).transform.species.is_some() {
            &mut self.st_mut(side, pokemon).transform.pp[usize::from(slot)]
        } else {
            &mut self.mon_mut(side, pokemon).pp[usize::from(slot)]
        }
    }

    /// A move slot's max PP (a transformed Pokémon's copies have at most 5).
    fn max_pp_of(&self, side: usize, pokemon: u8, slot: u8) -> u8 {
        let transform = self.st(side, pokemon).transform;
        if transform.species.is_some() {
            transform.moves[usize::from(slot)].map_or(0, |m| Dex::get().move_data(m).pp.min(5))
        } else {
            self.sheet(side, pokemon).max_pp[usize::from(slot)]
        }
    }

    /// `hasMove`, over the Pokémon's move slots as they are now.
    fn knows_move(&self, side: usize, pokemon: u8, id: &str) -> bool {
        let dex = Dex::get();
        self.moves_of(side, pokemon)
            .iter()
            .flatten()
            .any(|&m| dex.move_data(m).id == id)
    }

    /// What an active Pokémon has gained since switching in (boosts, volatiles, cached speed):
    /// its slot's state. A Pokémon that is not active has none, so reads see [`NOT_ACTIVE`].
    fn st(&self, side: usize, pokemon: u8) -> &ActiveState {
        match self.slot_of(side, pokemon) {
            Some(slot) => &self.sides[side].slots[slot],
            None => &NOT_ACTIVE,
        }
    }

    fn st_mut(&mut self, side: usize, pokemon: u8) -> &mut ActiveState {
        let slot = self
            .slot_of(side, pokemon)
            .expect("only active Pokémon have slot state");
        &mut self.sides[side].slots[slot]
    }

    /// `storedStats` for a stat other than HP: the slot's while the Pokémon is active (see
    /// [`ActiveState::stats`]), else the sheet's.
    fn stored_stat(&self, side: usize, pokemon: u8, stat: usize) -> u32 {
        u32::from(match self.slot_of(side, pokemon) {
            Some(slot) => self.sides[side].slots[slot].stats[stat - stat::ATK],
            // Not active (a Future Sight user that left): its base forme's stats (Mega,
            // Palafin-Hero).
            None => self.fresh_state(side, pokemon).stats[stat - stat::ATK],
        })
    }

    fn mon(&self, side: usize, pokemon: u8) -> &crate::battle::Pokemon {
        &self.sides[side].team[usize::from(pokemon)]
    }

    fn mon_mut(&mut self, side: usize, pokemon: u8) -> &mut crate::battle::Pokemon {
        &mut self.sides[side].team[usize::from(pokemon)]
    }

    fn active(&self, side: usize, slot: usize) -> u8 {
        self.sides[side].active[slot].expect("active slots are filled once the battle starts")
    }

    /// The Pokémon's active slot, from [`crate::battle::Side::slot_by`] (`active` read the
    /// other way, kept in step by every write; checked against `active` in debug builds).
    fn slot_of(&self, side: usize, pokemon: u8) -> Option<usize> {
        let s = &self.sides[side];
        let slot = s
            .slot_by
            .get(usize::from(pokemon))
            .copied()
            .filter(|&k| k != crate::battle::NOT_IN_SLOT)
            .map(usize::from);
        debug_assert_eq!(
            slot,
            (0..MAX_ACTIVE).find(|&k| s.active[k] == Some(pokemon)),
            "slot_by out of step with active"
        );
        slot
    }

    /// Brought Pokémon that have not fainted (Showdown's `pokemonLeft`).
    fn pokemon_left(&self, side: usize) -> usize {
        self.sides[side]
            .in_battle()
            .filter(|&i| !self.mon(side, i).fainted())
            .count()
    }

    /// Brought Pokémon that could switch in (`possibleSwitches`): not active, not fainted, and
    /// not already the target of a queued switch of their side (Showdown 437926906).
    fn bench(&self, side: usize) -> Small<u8, MAX_TEAM> {
        let mut bench = Small::filled(0);
        for i in self.sides[side].in_battle() {
            if self.slot_of(side, i).is_none()
                && !self.mon(side, i).fainted()
                && !self.switch_queued(side, i)
            {
                bench.push(i);
            }
        }
        bench
    }

    /// Whether a queued switch of `side` brings in `pokemon` (`queue.getSwitches`).
    fn switch_queued(&self, side: usize, pokemon: u8) -> bool {
        (0..self.queue.len()).any(|i| {
            let a = self.queue.get(i);
            matches!(a.kind, ActionKind::Switch | ActionKind::InstaSwitch)
                && usize::from(a.side) == side
                && a.switch_to == pokemon
        })
    }

    fn move_data(&self, side: usize, pokemon: u8, move_slot: u8) -> &'static MoveData {
        let dex = Dex::get();
        if move_slot == STRUGGLE {
            return &dex.struggle;
        }
        if move_slot == RECHARGE {
            return &dex.recharge;
        }
        let slot = if move_slot == CALLED {
            self.st(side, pokemon).called_move.expect("a called move")
        } else {
            self.moves_of(side, pokemon)[usize::from(move_slot)].expect("chosen move slot exists")
        };
        self.move_data_of(side, pokemon, slot)
    }

    /// [`Battle::move_data`] for the move `id` in one of the Pokémon's slots.
    #[inline]
    fn move_data_of(&self, side: usize, pokemon: u8, id: crate::dex::MoveId) -> &'static MoveData {
        let dex = Dex::get();
        let data = dex.move_data(id);
        // Champions: Curse targets a user that is not a Ghost type (no supported
        // move changes that).
        if data.script == Script::Curse && !self.types(side, pokemon).contains(&Type::Ghost) {
            return dex.self_curse.as_ref().expect("Curse is in the pool");
        }
        data
    }
}

/// A short list kept on the stack, for the lists choice generation and the events build in
/// every search node.
#[derive(Clone, Copy)]
pub(crate) struct Small<T: std::marker::Copy, const N: usize> {
    items: [T; N],
    len: usize,
}

impl<T: std::marker::Copy, const N: usize> Small<T, N> {
    /// An empty list (`fill` only fills the unused room).
    pub(crate) fn filled(fill: T) -> Self {
        Small {
            items: [fill; N],
            len: 0,
        }
    }

    pub(crate) fn push(&mut self, item: T) {
        self.items[self.len] = item;
        self.len += 1;
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
    }

    /// Keeps the entries `keep` accepts, in order.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let mut len = 0;
        for i in 0..self.len {
            let item = self.items[i];
            if keep(&item) {
                self.items[len] = item;
                len += 1;
            }
        }
        self.len = len;
    }

    /// The list of `items`' entries (at most N).
    pub(crate) fn from_slice(items: &[T], fill: T) -> Self {
        let mut list = Small::filled(fill);
        for &item in items {
            list.push(item);
        }
        list
    }
}

impl<T: std::marker::Copy + Default, const N: usize> Default for Small<T, N> {
    fn default() -> Self {
        Small::filled(T::default())
    }
}

impl<T: std::marker::Copy + std::fmt::Debug, const N: usize> std::fmt::Debug for Small<T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: std::marker::Copy, const N: usize> std::ops::DerefMut for Small<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items[..self.len]
    }
}

impl<'a, T: std::marker::Copy, const N: usize> IntoIterator for &'a Small<T, N> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: std::marker::Copy + Default, const N: usize> FromIterator<T> for Small<T, N> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut list = Small::default();
        for item in items {
            list.push(item);
        }
        list
    }
}

/// A list on the stack while it has at most N entries, on the heap past that. Starts empty and
/// allocates nothing until it spills.
#[derive(Debug, Clone, Default)]
pub(crate) enum Spill<T, const N: usize> {
    #[default]
    Empty,
    /// The first `.1` entries are the list (the rest copies of the first, as filler).
    Inline([T; N], usize),
    Heap(Vec<T>),
}

impl<T: std::marker::Copy, const N: usize> Spill<T, N> {
    pub(crate) fn new() -> Self {
        Spill::Empty
    }

    pub(crate) fn push(&mut self, item: T) {
        match self {
            Spill::Empty => *self = Spill::Inline([item; N], 1),
            Spill::Inline(items, len) if *len < N => {
                items[*len] = item;
                *len += 1;
            }
            Spill::Inline(items, _) => {
                let mut heap = items.to_vec();
                heap.push(item);
                *self = Spill::Heap(heap);
            }
            Spill::Heap(heap) => heap.push(item),
        }
    }
}

impl<T, const N: usize> std::ops::Deref for Spill<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        match self {
            Spill::Empty => &[],
            Spill::Inline(items, len) => &items[..*len],
            Spill::Heap(heap) => heap,
        }
    }
}

impl<T, const N: usize> std::ops::DerefMut for Spill<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            Spill::Empty => &mut [],
            Spill::Inline(items, len) => &mut items[..*len],
            Spill::Heap(heap) => heap,
        }
    }
}

impl<T: std::marker::Copy, const N: usize> Extend<T> for Spill<T, N> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, items: I) {
        for item in items {
            self.push(item);
        }
    }
}

impl<T: std::marker::Copy, const N: usize> FromIterator<T> for Spill<T, N> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut list = Spill::new();
        list.extend(items);
        list
    }
}

/// A [`Spill`] by value, in order.
pub(crate) struct SpillIter<T, const N: usize> {
    list: Spill<T, N>,
    next: usize,
}

impl<T: std::marker::Copy, const N: usize> Iterator for SpillIter<T, N> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        let item = self.list.get(self.next).copied();
        self.next += 1;
        item
    }
}

impl<T: std::marker::Copy, const N: usize> IntoIterator for Spill<T, N> {
    type Item = T;
    type IntoIter = SpillIter<T, N>;
    fn into_iter(self) -> SpillIter<T, N> {
        SpillIter {
            list: self,
            next: 0,
        }
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a Spill<T, N> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A list with room for one entry per Pokémon on the field: a move's targets.
pub(crate) type PerTarget<T> = Small<T, { 2 * MAX_ACTIVE }>;

impl<T: std::marker::Copy, const N: usize> std::ops::Deref for Small<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items[..self.len]
    }
}

impl<T: std::marker::Copy, const N: usize> IntoIterator for Small<T, N> {
    type Item = T;
    type IntoIter = std::iter::Take<std::array::IntoIter<T, N>>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter().take(self.len)
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// The packed sort key orders actions as [`compare_priority`] does, ties included.
    #[test]
    fn packed_sort_key_orders_as_compare_priority() {
        let mut seed = 1u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let actions: Vec<Action> = (0..300)
            .map(|_| {
                let mut action = Action {
                    kind: ActionKind::ALL[next(ActionKind::ALL.len() as u64) as usize],
                    priority: next(13) as i8 - 6,
                    speed: next(5) as i16 * 700 - 1400,
                    order: PackedAction::ORDERS[next(3) as usize],
                    ..Action::default()
                };
                action.set(Action::FRACTION_UP, next(3) == 0);
                action.set(Action::FRACTION_DOWN, next(3) == 0);
                action
            })
            .collect();
        for a in &actions {
            for b in &actions {
                let keys = (
                    PackedAction::pack(*a).sort_key(),
                    PackedAction::pack(*b).sort_key(),
                );
                assert_eq!(
                    keys.0.cmp(&keys.1),
                    compare_priority(a, b).cmp(&0),
                    "{a:?} {b:?}"
                );
            }
        }
    }
}

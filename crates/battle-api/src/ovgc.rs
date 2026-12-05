//! The observation openVGCengine's network reads (its `engine-obs` crate, observation version
//! 6), so that a search can use that network (Springtime Haze's bot, MIT) at its leaves. An
//! engine fills it through [`crate::Battle::ovgc_obs`]; the caller turns the ids into the
//! network's rows and runs it.
//!
//! The layout follows `engine-obs` exactly: one field token, twelve Pokémon tokens (the
//! observer's six team-sheet members, then the opponent's, in team order) and sixteen history
//! events. Ids are Showdown ids (`""` for none); the feature indices are below.
//!
//! The history is not in a battle's state: an engine reports the events of each step it plays
//! (`Battle::apply_recorded`) into an [`OvgcHistory`] kept beside the state, which a search
//! carries down its tree.

/// Field features (`engine_obs::field`).
pub mod field {
    pub const WEATHER: usize = 0;
    pub const WEATHER_TURNS: usize = 5;
    pub const TERRAIN: usize = 6;
    pub const TERRAIN_TURNS: usize = 11;
    pub const TRICK_ROOM_TURNS: usize = 12;
    pub const GRAVITY_TURNS: usize = 13;
    pub const TURN: usize = 14;
    pub const MY_SIDE: usize = 15;
    pub const FOE_SIDE: usize = 21;
    pub const DECISION: usize = 27;
    pub const FORMAT: usize = 30;
    pub const COUNT: usize = 46;
}

/// Per-Pokémon features (`engine_obs::mon_feature`).
pub mod mon {
    pub const IS_MINE: usize = 0;
    pub const IN_BATTLE: usize = 1;
    pub const ACTIVE_A: usize = 2;
    pub const ACTIVE_B: usize = 3;
    pub const FAINTED: usize = 4;
    pub const HP: usize = 5;
    pub const STATUS: usize = 6;
    pub const TOXIC_STAGE: usize = 13;
    pub const BOOSTS: usize = 14;
    pub const MEGA_ACTIVE: usize = 21;
    pub const CAN_MEGA: usize = 22;
    pub const TURNS_ACTIVE: usize = 23;
    pub const CONFUSED: usize = 24;
    pub const TAUNTED: usize = 25;
    pub const ENCORED: usize = 26;
    pub const DISABLED: usize = 27;
    pub const SUBSTITUTE: usize = 28;
    pub const PROTECT_STREAK: usize = 29;
    pub const PERISH: usize = 30;
    pub const YAWN: usize = 31;
    pub const PARTIALLY_TRAPPED: usize = 32;
    pub const CHARGING: usize = 33;
    pub const MUST_RECHARGE: usize = 34;
    pub const CHOICE_LOCKED: usize = 35;
    pub const THROAT_CHOPPED: usize = 36;
    pub const HEAL_BLOCKED: usize = 37;
    pub const HOLDS_ITEM: usize = 38;
    pub const STATS: usize = 39;
    pub const PP: usize = 45;
    pub const STOCKPILE: usize = 49;
    pub const COUNT: usize = 56;
}

/// Per-Pokémon ids, in this order: species, item, ability, four moves, two types.
pub mod id {
    pub const SPECIES: usize = 0;
    pub const ITEM: usize = 1;
    pub const ABILITY: usize = 2;
    pub const MOVES: usize = 3;
    pub const TYPES: usize = 7;
    pub const COUNT: usize = 9;
}

pub const ROSTER: usize = 6;
pub const MON_TOKENS: usize = 2 * ROSTER;
pub const HISTORY: usize = 16;

/// One player's observation, as `engine_obs::encode` writes it (before the network's
/// canonical slot frame, which the caller applies).
#[derive(Debug, Clone, PartialEq)]
pub struct OvgcObs {
    pub field: [f32; field::COUNT],
    pub mon_features: [[f32; mon::COUNT]; MON_TOKENS],
    pub ids: [[String; id::COUNT]; MON_TOKENS],
    /// Events, oldest first and right-aligned (rows before the first event are zero): kind,
    /// actor token (-1 none), target token (-1 none), move (a Showdown id's row is looked up
    /// by the caller, so here the move is in `history_moves`), outcome.
    pub history: [[i32; 5]; HISTORY],
    pub history_moves: [String; HISTORY],
    /// The decision's turn (Showdown's counter), for the value's calibration.
    pub turn: u32,
}

impl Default for OvgcObs {
    fn default() -> Self {
        OvgcObs {
            field: [0.0; field::COUNT],
            mon_features: [[0.0; mon::COUNT]; MON_TOKENS],
            ids: std::array::from_fn(|_| std::array::from_fn(|_| String::new())),
            history: [[0; 5]; HISTORY],
            history_moves: std::array::from_fn(|_| String::new()),
            turn: 0,
        }
    }
}

/// Event kinds (`engine_core::event::EventKind`): the only three their engine records.
pub mod event {
    pub const MOVE: u8 = 1;
    pub const SWITCH: u8 = 2;
    pub const FAINT: u8 = 3;
}

/// One event of their history, with Pokémon as (side, team index): the observation turns them
/// into the observer's tokens.
///
/// - Move: `actor` used a move (`subject`, the engine's own move number; `outcome` 1), aimed at
///   `target`, the first Pokémon its action damaged (`None` if it damaged none); or could not
///   move (`subject` 0, `outcome` -1).
/// - Switch: `actor` came in for `target` in slot `subject` (not the leads).
/// - Faint: `actor` fainted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct OvgcEvent {
    pub kind: u8,
    pub actor: Option<(u8, u8)>,
    pub target: Option<(u8, u8)>,
    pub subject: u16,
    pub outcome: i8,
}

/// The last [`HISTORY`] events of a battle, oldest first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct OvgcHistory {
    events: [OvgcEvent; HISTORY],
    len: u8,
}

impl OvgcHistory {
    pub fn push(&mut self, e: OvgcEvent) {
        if usize::from(self.len) == HISTORY {
            self.events.copy_within(1.., 0);
            self.events[HISTORY - 1] = e;
        } else {
            self.events[usize::from(self.len)] = e;
            self.len += 1;
        }
    }

    pub fn events(&self) -> &[OvgcEvent] {
        &self.events[..usize::from(self.len)]
    }
}

/// Showdown's type ids in `engine-data`'s order, for the type ids above.
pub const TYPE_IDS: [&str; 19] = [
    "bug", "dark", "dragon", "electric", "fairy", "fighting", "fire", "flying", "ghost", "grass",
    "ground", "ice", "normal", "poison", "psychic", "rock", "steel", "stellar", "water",
];

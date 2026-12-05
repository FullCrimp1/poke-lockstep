//! The interface between battle engines and everything that drives them (search, tests, tools).
//!
//! Every engine — our own, and the Showdown driver used as the correctness oracle — speaks in the
//! types defined here:
//!
//! - [`BattleSetup`] describes a battle before it starts: format, teams and how chance is resolved.
//!   [`paste`] reads teams in Showdown's export format.
//! - [`Choice`] is one player's answer to a [`Decision`].
//! - [`Battle`] is the trait search and tests program against.
//! - [`StateDump`] is the shared snapshot format both engines write, compared field by field.
//! - [`contract`] holds the rules every [`Battle`] implementation must obey.
//! - [`job`] plays a battle job (a setup and its choices) in any engine and compares two runs, in
//!   the Showdown driver's JSON format.

pub mod choice;
pub mod contract;
pub mod dump;
pub mod job;
pub mod ovgc;
pub mod paste;
pub mod setup;

pub use choice::{Choice, Gimmick, SlotAction, TeamOrder};
pub use dump::{Difference, StateDump};
pub use setup::{BattleSetup, ChanceMode, PokemonSet, SetExtras, Stats};

use std::fmt;

use serde::{Deserialize, Serialize};

/// How sure a chosen move is to fail (see [`Battle::move_fails`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fails {
    /// No failure the engine knows of.
    Never,
    /// It fails as things stand, but something earlier in the turn can change that (a foe
    /// switching the target out, another weather set first, a screen broken first).
    Maybe,
    /// It fails whatever happens first in the turn.
    Always,
}

/// What a Pokémon did in its place in a turn's order (see [`Battle::turn_order`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Acted {
    Switch,
    Mega,
    Move,
}

/// One of the two players.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Player {
    P1,
    P2,
}

impl Player {
    pub const BOTH: [Player; 2] = [Player::P1, Player::P2];

    pub fn index(self) -> usize {
        match self {
            Player::P1 => 0,
            Player::P2 => 1,
        }
    }

    pub fn opponent(self) -> Player {
        match self {
            Player::P1 => Player::P2,
            Player::P2 => Player::P1,
        }
    }
}

/// What the battle is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Both players choose which Pokémon to bring and in what order.
    TeamPreview,
    /// Both players choose an action for each of their active Pokémon.
    Turn,
    /// One or both players must replace Pokémon, either mid-turn (U-turn, Eject Button) or after
    /// fainting. A player who has nothing to replace is not asked.
    Switch { p1: bool, p2: bool },
    /// The battle is over. `None` means a draw.
    Ended { winner: Option<Player> },
}

impl Decision {
    /// Does `player` have to submit a choice for this decision?
    pub fn needs(&self, player: Player) -> bool {
        match *self {
            Decision::TeamPreview | Decision::Turn => true,
            Decision::Switch { p1, p2 } => match player {
                Player::P1 => p1,
                Player::P2 => p2,
            },
            Decision::Ended { .. } => false,
        }
    }

    pub fn is_ended(&self) -> bool {
        matches!(self, Decision::Ended { .. })
    }
}

/// Why a battle could not be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupError(pub String);

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid battle setup: {}", self.0)
    }
}

impl std::error::Error for SetupError {}

/// Why a set of choices was rejected. A rejected `apply` leaves the battle unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceError(pub String);

impl fmt::Display for ChoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid choice: {}", self.0)
    }
}

impl std::error::Error for ChoiceError {}

/// A battle engine, as seen by search and tests.
///
/// Implementations must obey the rules in [`contract`]. In particular `Clone` must produce a fully
/// independent copy, and should be cheap: search copies states constantly.
pub trait Battle: Clone {
    /// Creates a battle in its initial state, waiting for the first decision.
    fn new(setup: &BattleSetup) -> Result<Self, SetupError>;

    /// What the battle is waiting for.
    fn decision(&self) -> Decision;

    /// Appends every legal choice for `player` to `out`. Appends nothing if `player` is not needed
    /// for the current decision.
    fn legal_choices(&self, player: Player, out: &mut Vec<Choice>);

    /// [`Battle::legal_choices`] without the choices that have an action `keep` rejects (it is
    /// given the slot and the action), in the same order. An engine may filter each slot's
    /// actions before it combines them, so a search that prunes slot actions does not build the
    /// choices it would drop. Team preview choices are kept whatever `keep` says.
    fn legal_choices_where(
        &self,
        player: Player,
        out: &mut Vec<Choice>,
        keep: &dyn Fn(usize, SlotAction) -> bool,
    ) {
        let start = out.len();
        self.legal_choices(player, out);
        let mut i = start;
        out.retain(|choice| {
            let kept = i < start || keeps_choice(choice, keep);
            i += 1;
            kept
        });
    }

    /// At a turn, `player`'s actions slot by slot (`out[0]` the left slot's, `out[1]` the
    /// right's, `[Pass]` in singles), in the order whose pairs [`combine_slots`] makes into
    /// [`Battle::legal_choices`]: returns true and fills `out` (cleared first). Returns false at
    /// other decisions (team preview, a switch request), and always by default (an engine that
    /// cannot say): use the legal choices then. A search compares slot lists, a few dozen
    /// actions, instead of the joint choices, often a hundred or more.
    fn slot_choices(&self, _player: Player, _out: &mut [Vec<SlotAction>; 2]) -> bool {
        false
    }

    /// Applies one choice per player and advances to the next decision. A player who is not needed
    /// passes `None`. On error the battle is unchanged.
    fn apply(&mut self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError>;

    /// [`Battle::apply`] for choices taken from [`Battle::legal_choices`] in this very state (as
    /// search does): an engine may skip checking them. Other choices give unspecified results.
    fn apply_legal(&mut self, choices: [Option<&Choice>; 2]) {
        self.apply(choices).expect("legal choices are accepted");
    }

    /// The shared snapshot of the current state.
    fn dump(&self) -> StateDump;

    /// Replaces the source of future random outcomes, so copies of one state can play out
    /// differently (search needs this). Must not change anything visible in the state. Engines in
    /// a forced chance mode, which has no randomness, ignore it.
    fn reseed(&mut self, _seed: u64) {}

    /// The speeds turn order compares for `player`'s active Pokémon, per slot (higher moves
    /// first, so negated under Trick Room); `None` for an empty slot or a fainted Pokémon, and
    /// everywhere by default (an engine that cannot say). For a search evaluation's speed
    /// feature.
    fn active_speeds(&self, _player: Player) -> [Option<i32>; 2] {
        [None, None]
    }

    /// Cheap totals for a search evaluation (see [`SideSummary`]). The default reads
    /// [`Battle::dump`]; engines should override it with something faster.
    fn side_summary(&self, player: Player) -> SideSummary {
        SideSummary::from_dump(&self.dump(), player)
    }

    /// `player`'s active Pokémon per slot, for a search evaluation's matchup features (see
    /// [`ActiveMember`]); `None` for an empty slot or a Pokémon at 0 HP. The default reads
    /// [`Battle::dump`]; engines should override it with something faster.
    fn active_members(&self, player: Player) -> [Option<ActiveMember>; 2] {
        ActiveMember::from_dump(&self.dump(), player)
    }

    /// `player`'s brought Pokémon with HP left, by index in the submitted team (see
    /// [`TeamMember`]); `None` for the others. The default reads [`Battle::dump`]; engines
    /// should override it with something faster.
    fn team_members(&self, player: Player) -> [Option<TeamMember>; 6] {
        TeamMember::from_dump(&self.dump(), player)
    }

    /// The field as a search evaluation's matchup features see it (see [`FieldSummary`]).
    /// The default reads [`Battle::dump`]; engines should override it with something faster.
    fn field_summary(&self) -> FieldSummary {
        FieldSummary::from_dump(&self.dump())
    }

    /// More about `player`'s active Pokémon per slot (see [`ActiveDetails`]); `None` when the
    /// engine cannot say (the default: the dump has no move lists or turns active).
    fn active_details(&self, _player: Player) -> Option<[Option<ActiveDetails>; 2]> {
        None
    }

    /// A cheap estimate of how much damage one Pokémon can do to a foe (see
    /// [`DamageEstimate`]): each given by its player, its index in the submitted team and
    /// whether it is Mega Evolved. Depends only on the team sheets (and held items), not on the
    /// rest of the state, so a search can tabulate it once. `None` when the engine cannot say
    /// (the default), or for an index outside the team.
    fn damage_estimate(
        &self,
        _attacker: (Player, u8, bool),
        _defender: (Player, u8, bool),
    ) -> Option<DamageEstimate> {
        None
    }

    /// [`Battle::damage_estimate`] for one move: the move in move slot `index` of the attacker's
    /// team sheet against the defender (each given as there). `None` for a status move, a move
    /// that does nothing to the defender, an empty move slot, or when the engine cannot say
    /// (the default). For a search's priors.
    fn move_estimate(
        &self,
        _attacker: (Player, u8, bool),
        _index: u8,
        _defender: (Player, u8, bool),
    ) -> Option<HitEstimate> {
        None
    }

    /// [`Battle::damage_estimate`] and [`Battle::move_estimate`] for each of the four move
    /// slots, at once: a table that wants both reads each pair's sheets once.
    /// The default asks for each.
    #[allow(clippy::type_complexity)]
    fn damage_and_move_estimates(
        &self,
        attacker: (Player, u8, bool),
        defender: (Player, u8, bool),
    ) -> (Option<DamageEstimate>, [Option<HitEstimate>; 4]) {
        (
            self.damage_estimate(attacker, defender),
            std::array::from_fn(|index| self.move_estimate(attacker, index as u8, defender)),
        )
    }

    /// The attacker's four moves against the defender (each given as for
    /// [`Battle::damage_estimate`]), by move slot, each with its category (0 physical, 1
    /// special) and with what it pays or earns later ([`HitEstimate::stage_before`],
    /// [`HitEstimate::stage_after`], and the charge in [`HitEstimate::weather`]), for a search
    /// that chooses the best hit itself. A slot is `None` as for [`Battle::move_estimate`];
    /// all is `None` when the engine cannot say (the default), or for an index outside the
    /// team.
    #[allow(clippy::type_complexity)]
    fn move_estimates(
        &self,
        _attacker: (Player, u8, bool),
        _defender: (Player, u8, bool),
    ) -> Option<[Option<(u8, HitEstimate)>; 4]> {
        None
    }

    /// Does the move in move slot `index` of `player`'s active Pokémon in `slot` only harm an
    /// ally it is aimed at: a damaging move with no effect meant for an ally (Pollen Puff heals
    /// one; Beat Up feeds Justified)? For a search's pruning. `None` when the engine
    /// cannot say (the default), for an empty slot or an empty move slot.
    fn harms_ally(&self, _player: Player, _slot: u8, _index: u8) -> Option<bool> {
        None
    }

    /// `player`'s observation as openVGCengine's network reads it
    /// ([`ovgc::OvgcObs`]), with no history of events; `None` when the engine cannot say.
    fn ovgc_obs(&self, player: Player) -> Option<ovgc::OvgcObs> {
        self.ovgc_obs_after(player, &ovgc::OvgcHistory::default())
    }

    /// [`Battle::ovgc_obs`] with `history`, the battle's last events ([`Battle::apply_recorded`]).
    /// `None` when the engine cannot say (the default).
    fn ovgc_obs_after(
        &self,
        _player: Player,
        _history: &ovgc::OvgcHistory,
    ) -> Option<ovgc::OvgcObs> {
        None
    }

    /// [`Battle::apply`], adding the events of the step to `history` as openVGCengine records
    /// them. An engine that cannot say adds none (the default).
    fn apply_recorded(
        &mut self,
        choices: [Option<&Choice>; 2],
        _history: &mut ovgc::OvgcHistory,
    ) -> Result<(), ChoiceError> {
        self.apply(choices)
    }

    /// [`Battle::apply_legal`] adding the step's events to `history`, as
    /// [`Battle::apply_recorded`].
    fn apply_legal_recorded(
        &mut self,
        choices: [Option<&Choice>; 2],
        _history: &mut ovgc::OvgcHistory,
    ) {
        self.apply_legal(choices);
    }

    /// Does the move in move slot `index` of `player`'s active Pokémon in `slot` switch its user
    /// out (U-turn, Flip Turn, Volt Switch, Parting Shot)? Aimed at an ally, such a damaging
    /// move is how a side pivots out past a foe's Protect or out of a trap (under Perish Song
    /// above all, for either side). `None` when the engine cannot say (the default).
    fn pivots(&self, _player: Player, _slot: u8, _index: u8) -> Option<bool> {
        None
    }

    /// Will the move in move slot `index` of `player`'s active Pokémon in `slot`, aimed at
    /// `target` (as [`SlotAction::Move`] aims it), fail or do nothing as the battle stands (see
    /// [`Fails`])? For a search's pruning. `None` when the engine cannot say (the default), for
    /// an empty slot or an empty move slot.
    fn move_fails(&self, _player: Player, _slot: u8, _index: u8, _target: i8) -> Option<Fails> {
        None
    }

    /// The last turn's chosen actions in the order they ran (see [`Acted`]): each switch, Mega
    /// Evolution and move, by player and slot, from the turn's choices until the next turn's
    /// (a replacement after a faint is not one). A Pokémon that fainted or left before its
    /// turn is missing. Who acted first is evidence of Speed. `None` when the engine
    /// cannot say (the default).
    fn turn_order(&self) -> Option<Vec<(Player, u8, Acted)>> {
        None
    }

    /// Does the move in move slot `index` of `player`'s active Pokémon in `slot`, a status
    /// move that inflicts a major status, only spoil the ally it could be aimed at: the ally
    /// gains nothing from that status (no Guts, Marvel Scale or Quick Feet, nor Poison Heal for
    /// poison) or has a status already? For a search's pruning. `None` when the engine cannot say (the default), for
    /// an empty slot or move slot; `false` for any other move, or with no ally.
    fn spoils_ally(&self, _player: Player, _slot: u8, _index: u8) -> Option<bool> {
        None
    }

    /// What kind of move the move in move slot `index` of `player`'s active Pokémon in `slot`
    /// is (see [`MoveTraits`]), for a learned prior over the choices: identity-free
    /// descriptors, so the prior carries over between teams. `None` when the engine cannot
    /// say (the default), for an empty slot or an empty move slot.
    fn move_traits(&self, _player: Player, _slot: u8, _index: u8) -> Option<MoveTraits> {
        None
    }

    /// [`Battle::move_traits`] for the move in move slot `index` of `player`'s team member
    /// `member` (by team index, active or not), as its sheet has it: for a learned
    /// evaluation's per-member descriptors, computed once per decision. `None`
    /// when the engine cannot say (the default), or for an empty or unknown slot.
    fn member_move_traits(&self, _player: Player, _member: u8, _index: u8) -> Option<MoveTraits> {
        None
    }

    /// Who `player`'s team member `member` (by team index) is, by Showdown ids (see
    /// [`MemberSheet`]): for a learned evaluation that knows the Pokémon by name,
    /// read once per decision. `None` when the engine cannot say (the default), or for an
    /// index outside the team.
    fn member_sheet(&self, _player: Player, _member: u8) -> Option<MemberSheet> {
        None
    }

    /// What the summaries leave out, for a learned evaluation's inputs (see
    /// [`EvalState`]). `None` when the engine cannot say (the default).
    fn eval_state(&self) -> Option<EvalState> {
        None
    }
}

/// The battle's state as a learned evaluation may read it (see [`Battle::eval_state`]):
/// what the summaries above leave out.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EvalState {
    /// By player, then team index: each Pokémon brought and not fainted.
    pub members: [[Option<MemberState>; 6]; 2],
    /// By player, then active slot: what only an active Pokémon has.
    pub actives: [[Option<ActiveExtra>; 2]; 2],
    pub sides: [SideState; 2],
    pub field: FieldState,
}

/// One living, brought team member (see [`EvalState`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MemberState {
    /// Its active slot, none on the bench.
    pub slot: Option<u8>,
    /// The opponent has seen it: it is or has been active.
    pub seen: bool,
    pub hp: u16,
    pub max_hp: u16,
    /// Attack, Defense, Special Attack, Special Defense and Speed of the forme it is in,
    /// before stages.
    pub stats: [u16; 5],
    /// Its speed as turn order compares it now ([`Battle::active_speeds`]; for a benched
    /// Pokémon its stored Speed, negated under Trick Room alike).
    pub speed: i32,
    /// Its major status, as [`ActiveDetails::status`].
    pub status: u8,
    /// Sleep's or freeze's turns left.
    pub status_turns: u8,
    /// Toxic's stage (its damage grows with it).
    pub toxic: u8,
    /// It holds no item now.
    pub no_item: bool,
    /// Its types now (indices into the format's type list), each bit one type.
    pub types: u32,
    /// Its ability now is not the one its forme came with (changed or suppressed); never for
    /// a benched Pokémon.
    pub ability_changed: bool,
}

/// What only an active Pokémon has, beyond [`ActiveDetails`] (see [`EvalState`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActiveExtra {
    /// Its Substitute's HP, 0 without one.
    pub substitute: u16,
    /// Confusion's turns left.
    pub confusion: u8,
    /// Encore's turns left.
    pub encore: u8,
    /// Disable's turns left and the move slot it holds.
    pub disable: u8,
    pub disabled_slot: u8,
    pub torment: bool,
    pub heal_block: bool,
    pub throat_chop: bool,
    pub focus_energy: bool,
    pub curse: bool,
    pub salt_cure: bool,
    /// The move slot of the last move it used since it came in.
    pub last_move: Option<u8>,
    /// It has not acted since it came in (Fake Out and First Impression work).
    pub first_turn: bool,
    /// Consecutive protecting moves so far (the next succeeds one time in three to that
    /// power).
    pub protects: u8,
}

/// One side's conditions (see [`EvalState`]): turns left, 0 when absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SideState {
    pub tailwind: u8,
    pub reflect: u8,
    pub light_screen: u8,
    pub aurora_veil: u8,
    pub safeguard: u8,
    pub stealth_rock: bool,
    pub spikes: u8,
    pub toxic_spikes: u8,
    pub sticky_web: bool,
    /// By active slot: a Wish is on its way (1, else 0) and the HP it restores.
    pub wish: [u8; 2],
    pub wish_hp: [u16; 2],
    /// By active slot: turns until a Future Sight or Doom Desire lands on it, 0 for none.
    pub future: [u8; 2],
    pub healing_wish: [bool; 2],
    /// The side has Mega Evolved.
    pub mega_used: bool,
    /// How many of its Pokémon have fainted.
    pub fainted: u8,
}

/// The field (see [`EvalState`]): turns left, 0 when absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FieldState {
    pub weather_turns: u8,
    pub terrain_turns: u8,
    pub trick_room: u8,
    pub gravity: u8,
    pub wonder_room: u8,
    pub magic_room: u8,
    /// Showdown's turn counter.
    pub turn: u16,
}

/// A team member as its sheet names it (see [`Battle::member_sheet`]), every name a Showdown
/// id (`charizard`, `heatwave`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberSheet {
    /// The species it was brought as.
    pub species: String,
    /// The forme it can Mega Evolve into or has (its species holding its Mega Stone).
    pub mega: Option<String>,
    /// The item it holds, or the one it last used up when it holds none.
    pub item: Option<String>,
    /// The ability it was brought with.
    pub ability: String,
    /// Its moves, by move slot.
    pub moves: [Option<String>; 4],
}

/// A move as a learned prior sees it (see [`Battle::move_traits`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MoveTraits {
    /// 0 physical, 1 special, 2 status.
    pub category: u8,
    pub base_power: u16,
    /// Percent; `None` for a move that never misses.
    pub accuracy: Option<u8>,
    pub priority: i8,
    /// It hits both foes (or everyone adjacent) at once.
    pub spread: bool,
    /// It aims at its user, its side or the whole field, not at one Pokémon.
    pub untargeted: bool,
    /// [`MoveTraits::PROTECT`] and the other kinds, as bits.
    pub kinds: u16,
    /// Wide Guard: it blocks spread moves aimed at its side this turn (a [`MoveTraits::PROTECT`]
    /// kind that a side whose moves all hit both foes cannot get past).
    pub wide_guard: bool,
}

impl MoveTraits {
    /// Protect and its kin, Wide Guard, Quick Guard.
    pub const PROTECT: u16 = 1;
    /// Fake Out and First Impression (first turn out only).
    pub const FIRST_TURN: u16 = 1 << 1;
    /// Tailwind, Trick Room, or a sure Speed drop on its targets (Icy Wind, Electroweb).
    pub const SPEED: u16 = 1 << 2;
    /// Follow Me, Rage Powder.
    pub const REDIRECT: u16 = 1 << 3;
    pub const HELPING_HAND: u16 = 1 << 4;
    /// Reflect, Light Screen, Aurora Veil.
    pub const SCREEN: u16 = 1 << 5;
    /// Sets weather or terrain.
    pub const FIELD: u16 = 1 << 6;
    /// Switches its user out (U-turn, Parting Shot, Baton Pass, ...).
    pub const PIVOT: u16 = 1 << 7;
    /// Heals (its user, an ally or by draining).
    pub const HEAL: u16 = 1 << 8;
    /// Inflicts a major status as its main effect (Will-O-Wisp, Spore, Yawn).
    pub const STATUS: u16 = 1 << 9;
    /// Raises its user's (or its side's) stats.
    pub const BOOST: u16 = 1 << 10;
    /// Lowers its targets' stats for sure.
    pub const DROP: u16 = 1 << 11;
    /// Taunt, Encore, Disable, Torment, Imprison, Throat Chop, confusion.
    pub const DISRUPT: u16 = 1 << 12;
    /// Changes the turn's order or places (After You, Quash, Instruct, Ally Switch).
    pub const ORDER: u16 = 1 << 13;
    /// Forces its target out (Roar, Whirlwind, Dragon Tail).
    pub const FORCE: u16 = 1 << 14;
    /// How many kinds there are.
    pub const KINDS: usize = 15;
}

/// One active Pokémon as a search evaluation's matchup features see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveMember {
    /// Its index in the submitted team.
    pub index: u8,
    /// Its species now is a Mega forme (it has Mega Evolved, or Transformed into one).
    pub mega: bool,
    /// HP over max HP.
    pub hp_fraction: f64,
    /// Attack, Defense, Special Attack and Special Defense stages.
    pub stages: [i8; 4],
    /// Its major status, a [`status`] kind (the index into [`HitEstimate::by_status`]).
    pub status: u8,
    /// Its side's fainted Pokémon as its moves count them (Last Respects: all so far; a
    /// Supreme Overlord holder: those it counted as it came in): [`HitEstimate::by_fainted`].
    pub fainted: u8,
    /// Its stages raised, summed over all seven stats (Stored Power, Power Trip:
    /// [`HitEstimate::per_raise`]).
    pub raised: u8,
}

/// The major status kinds [`ActiveMember::status`] and [`HitEstimate::by_status`] count.
pub mod status {
    pub const NONE: u8 = 0;
    pub const BURN: u8 = 1;
    /// Poison or bad poison.
    pub const POISON: u8 = 2;
    pub const PARALYSIS: u8 = 3;
    /// Sleep or freeze.
    pub const SLEEP: u8 = 4;
    pub const KINDS: usize = 5;

    /// The kind of a status by its Showdown id (`brn`, `psn`, `tox`, `par`, `slp`, `frz`).
    pub fn of_id(id: Option<&str>) -> u8 {
        match id {
            Some("brn") => BURN,
            Some("psn" | "tox") => POISON,
            Some("par") => PARALYSIS,
            Some("slp" | "frz") => SLEEP,
            _ => NONE,
        }
    }
}

impl ActiveMember {
    pub fn burned(&self) -> bool {
        self.status == status::BURN
    }

    /// The active members as `dump` shows them (a Mega forme told by its species id, see
    /// `is_mega`).
    pub fn from_dump(dump: &StateDump, player: Player) -> [Option<ActiveMember>; 2] {
        let side = &dump.sides[player.index()];
        std::array::from_fn(|slot| {
            let index = (*side.active.get(slot)?)?;
            let pokemon = side.pokemon.get(&index)?;
            if pokemon.hp == 0 {
                return None;
            }
            let stage = |id: &str| pokemon.boosts.get(id).copied().unwrap_or(0);
            Some(ActiveMember {
                index,
                mega: is_mega(&pokemon.species),
                hp_fraction: f64::from(pokemon.hp) / f64::from(pokemon.max_hp.max(1)),
                stages: [stage("atk"), stage("def"), stage("spa"), stage("spd")],
                status: status::of_id(pokemon.status.as_deref()),
                // Those fainted now: a dump does not show a revived Pokémon's faint
                // (Revival Blessing), which the engines' own count keeps.
                fainted: side.pokemon.values().filter(|p| p.hp == 0).count() as u8,
                raised: pokemon.boosts.values().map(|&b| b.max(0) as u8).sum(),
            })
        })
    }
}

/// One active Pokémon's state for a search evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActiveDetails {
    /// Its Protect counter is up: it protected last turn, so another Protect may fail.
    pub protected: bool,
    /// It can still use Fake Out (it knows it and has not acted since switching in).
    pub fake_out: bool,
    pub substitute: bool,
    /// It holds no item (used up, eaten or lost).
    pub no_item: bool,
    /// Speed, accuracy and evasion stages ([`ActiveMember::stages`] has the other four).
    pub stages: [i8; 3],
    /// Its major status: 0 none, 1 burn, 2 paralysis, 3 sleep, 4 freeze, 5 poison, 6 toxic.
    pub status: u8,
    /// Sleep's or freeze's turns left (0 for the other statuses).
    pub status_turns: u8,
    pub confused: bool,
    /// The move slot it is locked into (a Choice item, a rampage such as Outrage, or
    /// Encore), if any.
    pub locked: Option<u8>,
    /// Taunt's turns left.
    pub taunt: u8,
    /// One of its moves is disabled.
    pub disabled: bool,
    /// Perish Song's count (0 when absent): it faints when the count runs out.
    pub perish: u8,
    /// Yawn's turns left before it falls asleep.
    pub yawn: u8,
    /// It is charging or semi-invulnerable in a two-turn move (Fly, Solar Beam...).
    pub charging: bool,
    /// It must recharge (after Hyper Beam and the like).
    pub recharge: bool,
    /// It cannot switch out (Shadow Tag, Mean Look, a binding move, Ingrain...).
    pub trapped: bool,
    pub leech_seed: bool,
    /// It can Mega Evolve this turn.
    pub can_mega: bool,
}

/// One living team member as a search evaluation's matchup features see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TeamMember {
    /// HP over max HP.
    pub hp_fraction: f64,
    /// Its species now is a Mega forme (as [`ActiveMember::mega`]).
    pub mega: bool,
    /// It is in an active slot.
    pub active: bool,
    /// It can still Mega Evolve: it holds its Mega Stone and its side has not Mega Evolved
    /// (the dump's `can_mega_evo`).
    pub can_mega: bool,
    /// It has a major status.
    pub statused: bool,
    /// Which, a [`status`] kind (as [`ActiveMember::status`]).
    pub status: u8,
}

impl TeamMember {
    /// The team members as `dump` shows them.
    pub fn from_dump(dump: &StateDump, player: Player) -> [Option<TeamMember>; 6] {
        let side = &dump.sides[player.index()];
        std::array::from_fn(|index| {
            let pokemon = side.pokemon.get(&(index as u8))?;
            (pokemon.hp > 0).then(|| TeamMember {
                hp_fraction: f64::from(pokemon.hp) / f64::from(pokemon.max_hp.max(1)),
                mega: is_mega(&pokemon.species),
                active: side.active.contains(&Some(index as u8)),
                can_mega: pokemon.can_mega_evo,
                statused: pokemon.status.is_some(),
                status: status::of_id(pokemon.status.as_deref()),
            })
        })
    }
}

/// The field for a search evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FieldSummary {
    /// The weather as it acts (none while an active Pokémon has Cloud Nine): 0 none, 1 rain,
    /// 2 sun, 3 sandstorm, 4 snow (an index into [`HitEstimate::weather`]).
    pub weather: u8,
    /// 0 none, 1 Electric, 2 Grassy, 3 Misty, 4 Psychic Terrain (an index into
    /// [`HitEstimate::terrain`]).
    pub terrain: u8,
    /// Trick Room's turns left, 0 when it is not up.
    pub trick_room: u8,
    /// Each side's Tailwind turns left.
    pub tailwind: [u8; 2],
    /// Each side can still Mega Evolve.
    pub mega_available: [bool; 2],
    /// Each side's Reflect, Light Screen and Aurora Veil turns left, summed.
    pub screens: [u8; 2],
}

impl FieldSummary {
    /// The field as `dump` shows it.
    pub fn from_dump(dump: &StateDump) -> FieldSummary {
        let cloud_nine = dump.sides.iter().any(|side| {
            side.active.iter().flatten().any(|i| {
                side.pokemon
                    .get(i)
                    .is_some_and(|p| p.hp > 0 && p.ability == "cloudnine")
            })
        });
        let weather = match dump.field.weather.as_deref() {
            _ if cloud_nine => 0,
            Some("raindance") => 1,
            Some("sunnyday") => 2,
            Some("sandstorm") => 3,
            Some("snowscape" | "snow") => 4,
            _ => 0,
        };
        let terrain = match dump.field.terrain.as_deref() {
            Some("electricterrain") => 1,
            Some("grassyterrain") => 2,
            Some("mistyterrain") => 3,
            Some("psychicterrain") => 4,
            _ => 0,
        };
        let turns = |conditions: &std::collections::BTreeMap<String, Option<u8>>, id: &str| {
            conditions.get(id).copied().flatten().unwrap_or(0)
        };
        FieldSummary {
            weather,
            terrain,
            trick_room: turns(&dump.field.pseudo_weather, "trickroom"),
            tailwind: [0, 1].map(|s| turns(&dump.sides[s].conditions, "tailwind")),
            mega_available: [0, 1].map(|s| dump.sides[s].pokemon.values().any(|p| p.can_mega_evo)),
            screens: [0, 1].map(|s| {
                ["reflect", "lightscreen", "auroraveil"]
                    .iter()
                    .map(|id| turns(&dump.sides[s].conditions, id))
                    .sum()
            }),
        }
    }
}

/// Is this Showdown species id a Mega forme? The base species' id followed by `mega` and at
/// most one more letter (`charizardmegax`); Yanmega is not one.
fn is_mega(species: &str) -> bool {
    species
        .rfind("mega")
        .is_some_and(|at| at > 0 && species.len() - at <= 5 && species != "yanmega")
}

/// One attacker's damage against one defender, estimated (see [`Battle::damage_estimate`]):
/// its best physical and best special move (best by damage times accuracy), each by its
/// first hit: no stage of the move's own, and a two-turn move halved whatever the weather.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DamageEstimate {
    pub physical: HitEstimate,
    pub special: HitEstimate,
}

/// One move's estimated damage: the mean over damage rolls with no critical hit, no stat
/// stages and no field effects, as a fraction of the defender's max HP (all hits of a
/// multi-hit move; 0.75 for a spread move in doubles; halved for a move that takes two turns).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitEstimate {
    pub fraction: f32,
    /// The chance it hits, 0 to 1.
    pub accuracy: f32,
    /// From full HP the defender survives it with HP to spare (Sturdy, Focus Sash).
    pub survived_from_full: bool,
    /// At full HP the defender takes half (Multiscale); `fraction` leaves that out.
    pub halved_at_full: bool,
    /// Its multiplier with no weather (1, except for Weather Ball), in rain, sun, sandstorm
    /// and snow ([`FieldSummary::weather`]'s order), which `fraction` leaves out. From
    /// [`Battle::move_estimates`], with what the weather does to a two-turn move's charge:
    /// doubled where it needs none (Electro Shot in rain, Solar Beam in sun: the halving
    /// undone), halved where the weather halves its power (Solar Beam in rain, sandstorm and
    /// snow).
    pub weather: [f32; 5],
    /// Its multiplier with no terrain (1), in Electric, Grassy, Misty and Psychic Terrain
    /// ([`FieldSummary::terrain`]'s order), which `fraction` leaves out (0 for a priority move
    /// Psychic Terrain stops).
    pub terrain: [f32; 5],
    /// What the move pays or earns later, which `fraction` leaves out; zero in a
    /// [`DamageEstimate`], which reads every move by its first hit. Stages its user's
    /// attacking stat (the one the move hits with) gains before the first hit: Electro Shot
    /// and Meteor Beam, +1 as they charge.
    pub stage_before: i8,
    /// Stages that stat gains with each use, once it has hit (Draco Meteor -2, Superpower -1;
    /// the sure ones only, and Electro Shot's +1 the next time it charges): the next use
    /// hits from there.
    pub stage_after: i8,
    /// Its multiplier by its user's major status ([`status`]'s kinds), which `fraction`
    /// leaves out: burn's halving of a physical move, and what Guts, Toxic Boost, Flare Boost
    /// and Facade make of a status.
    pub by_status: [f32; status::KINDS],
    /// Its multiplier when the defender has a major status (Hex doubled, Marvel Scale's
    /// Defense), which `fraction` leaves out.
    pub target_statused: f32,
    /// Its multiplier when its user has a third of its HP or less (Blaze, Torrent, Overgrow,
    /// Swarm), which `fraction` leaves out.
    pub pinch: f32,
    /// For a move whose power falls with its user's HP (Eruption, Water Spout, Dragon
    /// Energy): the share of its damage that does, `base / (base + 2)` in the damage formula,
    /// so at HP fraction `h` it takes `1 - s + s * h` of `fraction` (read at full HP); 0 for
    /// any other move.
    pub hp_power: f32,
    /// With [`Self::hp_power`], the category's best move whose power does not fall with HP,
    /// as a multiplier on this one (Heat Wave beside Eruption): the floor it falls to. Set by
    /// [`Self::take_state_bests`]; 0 when there is none.
    pub hp_floor: f32,
    /// Its multiplier by the user's side's fainted Pokémon ([`ActiveMember::fainted`], 0 to
    /// 5): Last Respects (+50 power each), Supreme Overlord (+10% power each).
    pub by_fainted: [f32; 6],
    /// Stored Power, Power Trip: the share of `fraction` each raised stage adds
    /// ([`ActiveMember::raised`]); 0 for any other move.
    pub per_raise: f32,
    /// Whose stage the move's attack and defense read, each a [`stage_ref`]: Body Press its
    /// user's Defense, Foul Play the target's Attack, Psyshock the target's Defense.
    pub attack_stage: u8,
    pub defense_stage: u8,
    /// The share of `fraction` the attacking and defending stats scale, `base / (base + 2)`
    /// in the damage formula: a stage multiplying the stats by `m` multiplies the hit by
    /// `1 - s + s * m` ([`Self::stage_factor`]); 0 for fixed damage.
    pub stat_share: f32,
    /// Its chance of a critical hit (1/24 for most moves, 1/8 for a high one, 1 for Flower
    /// Trick), which `fraction` counts: a critical hit ignores the user's lowered attacking
    /// stage and the target's raised defending one ([`Self::stage_factor`]).
    pub crit_chance: f32,
}

/// Which stat stage a hit reads ([`HitEstimate::attack_stage`], `defense_stage`): `USUAL`,
/// the category's (the user's Attack or Special Attack, the target's Defense or Special
/// Defense), or `1 + side * 4 + stat` with side 0 the user and 1 the target and stat the
/// index into [`ActiveMember::stages`].
pub mod stage_ref {
    pub const USUAL: u8 = 0;
    pub const fn of(target: bool, stat: u8) -> u8 {
        1 + 4 * target as u8 + stat
    }
}

/// A stat stage's multiplier on the stat.
pub fn stage_multiplier(stage: i8) -> f64 {
    let stage = f64::from(stage.clamp(-6, 6));
    if stage >= 0.0 {
        (2.0 + stage) / 2.0
    } else {
        2.0 / (2.0 - stage)
    }
}

impl Default for HitEstimate {
    /// Zero damage; the state multipliers at 1, and the stages on the whole damage.
    fn default() -> Self {
        HitEstimate {
            fraction: 0.0,
            accuracy: 0.0,
            survived_from_full: false,
            halved_at_full: false,
            weather: [0.0; 5],
            terrain: [0.0; 5],
            stage_before: 0,
            stage_after: 0,
            by_status: [1.0; status::KINDS],
            target_statused: 1.0,
            pinch: 1.0,
            hp_power: 0.0,
            hp_floor: 0.0,
            by_fainted: [1.0; 6],
            per_raise: 0.0,
            attack_stage: stage_ref::USUAL,
            defense_stage: stage_ref::USUAL,
            stat_share: 1.0,
            crit_chance: 0.0,
        }
    }
}

impl HitEstimate {
    /// For the best hit of a category among `hits` (that category's, by `value`), each state
    /// multiplier made the best of `hits` in that state, as a multiplier on this one: Facade
    /// once its user has a status, Hex on a statused foe, a pinch ability's move at a third.
    pub fn take_state_bests<'a>(
        &mut self,
        hits: impl Iterator<Item = &'a HitEstimate> + Clone,
        value: impl Fn(&HitEstimate) -> f32,
    ) {
        let top = value(self);
        if top <= 0.0 {
            return;
        }
        let best_by = |factor: &dyn Fn(&HitEstimate) -> f32| {
            hits.clone()
                .map(|h| value(h) * factor(h))
                .fold(0.0f32, f32::max)
                / top
        };
        self.by_status = std::array::from_fn(|k| best_by(&|h| h.by_status[k]));
        self.target_statused = best_by(&|h| h.target_statused);
        self.pinch = best_by(&|h| h.pinch);
        self.by_fainted = std::array::from_fn(|k| best_by(&|h| h.by_fainted[k]));
        if self.hp_power > 0.0 {
            self.hp_floor = best_by(&|h| if h.hp_power > 0.0 { 0.0 } else { 1.0 });
        }
    }

    /// Its multiplier for the state `a` and `d` are in: [`Self::by_status`] by the
    /// attacker's status, [`Self::target_statused`] if the defender has one, [`Self::pinch`]
    /// at a third of its HP or less, and for Eruption and the like its user's HP
    /// ([`Self::hp_power`], no lower than [`Self::hp_floor`]). Stages, field and the
    /// defender's HP left are the caller's.
    pub fn state_factor(&self, a: &ActiveMember, d: &ActiveMember) -> f64 {
        let mut factor = f64::from(self.by_status[usize::from(a.status) % status::KINDS]);
        if d.status != status::NONE {
            factor *= f64::from(self.target_statused);
        }
        if 3.0 * a.hp_fraction <= 1.0 + 1e-9 {
            factor *= f64::from(self.pinch);
        }
        if self.hp_power > 0.0 {
            let s = f64::from(self.hp_power);
            factor *= (1.0 - s + s * a.hp_fraction.clamp(0.0, 1.0)).max(f64::from(self.hp_floor));
        }
        factor *= f64::from(self.by_fainted[usize::from(a.fainted).min(5)]);
        factor * (1.0 + f64::from(self.per_raise) * f64::from(a.raised))
    }

    /// The stages' multiplier on the hit (of the `physical` category or not): the attacking
    /// stage's over the defending one's, each [`Self::attack_stage`]'s and
    /// [`Self::defense_stage`]'s.
    pub fn stage_factor(&self, physical: bool, a: &ActiveMember, d: &ActiveMember) -> f64 {
        let (attack, defense) = (
            self.attack_stage_in(physical, a, d),
            self.defense_stage_in(physical, a, d),
        );
        let m = stage_multiplier(attack) / stage_multiplier(defense);
        let s = f64::from(self.stat_share);
        let g = |m: f64| 1.0 - s + s * m;
        let p = f64::from(self.crit_chance);
        if p == 0.0 || (attack >= 0 && defense <= 0) {
            return g(m);
        }
        // A critical hit (1.5) reads the stages a lowered attack and a raised defense leave out.
        let crit = stage_multiplier(attack.max(0)) / stage_multiplier(defense.min(0));
        ((1.0 - p) * g(m) + p * 1.5 * g(crit)) / (1.0 - p + p * 1.5)
    }

    /// The stage of the stat the hit attacks with.
    pub fn attack_stage_in(&self, physical: bool, a: &ActiveMember, d: &ActiveMember) -> i8 {
        Self::read(self.attack_stage, if physical { 0 } else { 2 }, false, a, d)
    }

    /// The stage of the stat the hit is defended with.
    pub fn defense_stage_in(&self, physical: bool, a: &ActiveMember, d: &ActiveMember) -> i8 {
        Self::read(self.defense_stage, if physical { 1 } else { 3 }, true, a, d)
    }

    fn read(r: u8, usual: usize, target: bool, a: &ActiveMember, d: &ActiveMember) -> i8 {
        let (target, stat) = if r == stage_ref::USUAL {
            (target, usual)
        } else {
            (r > 4, usize::from((r - 1) % 4))
        };
        if target {
            d.stages[stat]
        } else {
            a.stages[stat]
        }
    }
}

/// One side's totals for a search evaluation (see [`Battle::side_summary`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SideSummary {
    /// Pokémon in the battle (brought) with HP above 0.
    pub alive: u8,
    /// Their HP fractions (HP over max HP), summed.
    pub hp_fraction: f64,
    /// Those of them with a major status.
    pub statused: u8,
    /// The active Pokémon's stat stages (all seven), summed.
    pub boosts: i8,
    /// Helpful side conditions up: Tailwind, Reflect, Light Screen, Aurora Veil, Safeguard.
    pub screens: u8,
    /// Entry hazards on the side: Stealth Rock, Spikes, Toxic Spikes, Sticky Web (one each).
    pub hazards: u8,
}

impl SideSummary {
    /// The summary as `dump` shows it.
    pub fn from_dump(dump: &StateDump, player: Player) -> SideSummary {
        let side = &dump.sides[player.index()];
        let mut summary = SideSummary::default();
        for pokemon in side.pokemon.values() {
            if pokemon.hp > 0 {
                summary.alive += 1;
                summary.hp_fraction += f64::from(pokemon.hp) / f64::from(pokemon.max_hp.max(1));
                summary.statused += u8::from(pokemon.status.is_some());
            }
        }
        for index in side.active.iter().flatten() {
            if let Some(pokemon) = side.pokemon.get(index) {
                summary.boosts += pokemon.boosts.values().sum::<i8>();
            }
        }
        for id in side.conditions.keys() {
            match id.as_str() {
                "tailwind" | "reflect" | "lightscreen" | "auroraveil" | "safeguard" => {
                    summary.screens += 1
                }
                "stealthrock" | "spikes" | "toxicspikes" | "stickyweb" => summary.hazards += 1,
                _ => {}
            }
        }
        summary
    }
}

/// Whether [`Battle::legal_choices_where`]'s `keep` accepts every slot action of `choice`.
pub fn keeps_choice(choice: &Choice, keep: &dyn Fn(usize, SlotAction) -> bool) -> bool {
    match choice {
        Choice::Slots(slots) => slots.iter().enumerate().all(|(slot, &a)| keep(slot, a)),
        Choice::Team(_) => true,
    }
}

/// The choices a turn's slot actions make ([`Battle::slot_choices`]), appended to `out`: every
/// left action with every right one, in that order, but the pairs [`slot_pair_allowed`] rules
/// out.
pub fn combine_slots(first: &[SlotAction], second: &[SlotAction], out: &mut Vec<Choice>) {
    out.reserve(first.len() * second.len());
    for a in first {
        if !matches!(a, SlotAction::Switch { .. }) && gimmick_of(a).is_none() {
            // Nothing to rule out: a plain move goes with every second action.
            out.extend(second.iter().map(|&b| Choice::Slots([*a, b])));
            continue;
        }
        for b in second {
            if slot_pair_allowed(a, b) {
                out.push(Choice::Slots([*a, *b]));
            }
        }
    }
}

/// Whether [`combine_slots`] makes at least one choice of these slot actions.
pub fn slots_combine(first: &[SlotAction], second: &[SlotAction]) -> bool {
    first
        .iter()
        .any(|a| second.iter().any(|b| slot_pair_allowed(a, b)))
}

/// Whether two slot actions go together: not two switches to one Pokémon, and not one gimmick
/// twice ("You can only mega-evolve once per battle", and Terastallize and Dynamax the same).
pub fn slot_pair_allowed(a: &SlotAction, b: &SlotAction) -> bool {
    let same_switch = matches!(
        (a, b),
        (SlotAction::Switch { team_index: x }, SlotAction::Switch { team_index: y }) if x == y
    );
    !same_switch && !(gimmick_of(a).is_some() && gimmick_of(a) == gimmick_of(b))
}

/// The gimmick a slot action uses, if any.
fn gimmick_of(s: &SlotAction) -> Option<Gimmick> {
    match s {
        SlotAction::Move { gimmick, .. } if *gimmick != Gimmick::None => Some(*gimmick),
        _ => None,
    }
}

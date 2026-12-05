//! Rules every [`Battle`] implementation must obey, checked by playing random battles.
//!
//! An engine's test suite calls [`check`] with a function that builds a setup from a seed. Each
//! battle is played with uniformly random legal choices, and every rule below is checked at every
//! decision point:
//!
//! - **Legal choices exist.** A player the decision needs has at least one legal choice; a player
//!   it does not need has none.
//! - **Legal choices are accepted.** `apply` never rejects choices taken from `legal_choices`.
//! - **Copies are independent.** Advancing a clone never changes the original.
//! - **Apply is deterministic.** Applying the same choices to two equal states gives equal states.
//! - **Setups are deterministic.** Replaying the same setup and choices gives the same dumps.
//! - **Reseeding is invisible.** `reseed` never changes the dump or the decision.
//! - **Dumps are well formed.** The version matches, HP stays within `0..=max_hp`, stat stages stay
//!   within -6 to 6, and active slots point at distinct Pokémon that exist.
//! - **Battles end** within the configured number of decisions.
//! - **Filtered choices match.** [`Battle::legal_choices_where`] gives the legal choices its
//!   filter keeps, in order (checked with filters that keep all and that drop some actions).
//! - **Slot choices combine to the legal choices.** Where [`Battle::slot_choices`] lists a
//!   turn's actions slot by slot, [`crate::combine_slots`] makes exactly the legal choices.
//! - **Summaries match the dump.** [`Battle::side_summary`], [`Battle::active_members`],
//!   [`Battle::team_members`] and [`Battle::field_summary`] agree with their defaults, which
//!   read the dump.
//!
//! [`check_odd_inputs`] checks what a stranger's program may send instead:
//!
//! - **Odd setups give an error or a sound battle.** Unknown names, empty or oversized teams and
//!   move lists, odd levels and stat values: never a panic.
//! - **Bad choices give an error and leave the battle unchanged.** Malformed, out-of-range,
//!   missing or unasked-for choices, and any choice after the end, are rejected without a panic
//!   or a change to the state (hidden state included); at a turn or a replacement, an accepted
//!   choice is one `legal_choices` lists.

use std::collections::BTreeSet;

use crate::{Battle, BattleSetup, Choice, Player, StateDump, dump::DUMP_VERSION};

#[derive(Debug, Clone, Copy)]
pub struct ContractConfig {
    /// Battles to play, with seeds `0..battles`.
    pub battles: u64,
    /// A battle that has not ended after this many decisions is a violation.
    pub max_decisions: u32,
}

impl Default for ContractConfig {
    fn default() -> Self {
        ContractConfig {
            battles: 50,
            max_decisions: 2_000,
        }
    }
}

/// A broken rule, with enough context to replay it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule: &'static str,
    pub seed: u64,
    /// Number of decisions applied before the violation was found.
    pub step: u32,
    pub detail: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "rule '{}' broken (seed {}, step {}): {}",
            self.rule, self.seed, self.step, self.detail
        )
    }
}

impl std::error::Error for Violation {}

pub const RULE_CHOICES_EXIST: &str = "legal choices exist";
pub const RULE_CHOICES_ACCEPTED: &str = "legal choices are accepted";
pub const RULE_COPIES_INDEPENDENT: &str = "copies are independent";
pub const RULE_APPLY_DETERMINISTIC: &str = "apply is deterministic";
pub const RULE_SETUP_DETERMINISTIC: &str = "setups are deterministic";
pub const RULE_DUMP_WELL_FORMED: &str = "dumps are well formed";
pub const RULE_RESEED_INVISIBLE: &str = "reseeding is invisible";
pub const RULE_BATTLES_END: &str = "battles end";
pub const RULE_SETUP_ACCEPTED: &str = "setups are accepted";
pub const RULE_SUMMARY_MATCHES: &str = "side summaries match the dump";
pub const RULE_MEMBERS_MATCH: &str = "active and team members match the dump";
pub const RULE_FIELD_MATCHES: &str = "the field summary matches the dump";
pub const RULE_FILTERED_CHOICES: &str = "filtered choices match the legal choices kept";
pub const RULE_SLOT_CHOICES: &str = "slot choices combine to the legal choices";

/// Plays `config.battles` random battles and checks every rule. Returns the first violation.
pub fn check<B: Battle>(
    setup: impl Fn(u64) -> BattleSetup,
    config: &ContractConfig,
) -> Result<(), Violation> {
    for seed in 0..config.battles {
        let first = play::<B>(&setup(seed), seed, config)?;
        let second = play::<B>(&setup(seed), seed, config)?;
        if let Some(step) = first.iter().zip(&second).position(|(a, b)| a != b) {
            return Err(violation(
                RULE_SETUP_DETERMINISTIC,
                seed,
                step as u32,
                "replay produced a different dump",
            ));
        }
    }
    Ok(())
}

fn violation(rule: &'static str, seed: u64, step: u32, detail: impl Into<String>) -> Violation {
    Violation {
        rule,
        seed,
        step,
        detail: detail.into(),
    }
}

/// Plays one battle and returns the dump after every decision point.
fn play<B: Battle>(
    setup: &BattleSetup,
    seed: u64,
    config: &ContractConfig,
) -> Result<Vec<StateDump>, Violation> {
    let mut battle =
        B::new(setup).map_err(|e| violation(RULE_SETUP_ACCEPTED, seed, 0, e.to_string()))?;
    let mut picker = SplitMix64(seed ^ 0x9e37_79b9_7f4a_7c15);
    let mut dumps = vec![battle.dump()];
    let mut choices = Vec::new();

    for step in 0..config.max_decisions {
        let before = battle.dump();
        check_dump(&before, seed, step)?;
        for player in Player::BOTH {
            let fast = battle.side_summary(player);
            let slow = crate::SideSummary::from_dump(&before, player);
            let same = fast.alive == slow.alive
                && (fast.hp_fraction - slow.hp_fraction).abs() < 1e-9
                && (fast.statused, fast.boosts, fast.screens, fast.hazards)
                    == (slow.statused, slow.boosts, slow.screens, slow.hazards);
            if !same {
                return Err(violation(
                    RULE_SUMMARY_MATCHES,
                    seed,
                    step,
                    format!("{player:?}: {fast:?}, the dump gives {slow:?}"),
                ));
            }
            let fast = battle.active_members(player);
            let slow = crate::ActiveMember::from_dump(&before, player);
            let same = fast.iter().zip(&slow).all(|(a, b)| match (a, b) {
                (Some(a), Some(b)) => {
                    (a.index, a.mega, a.stages, a.status, a.raised)
                        == (b.index, b.mega, b.stages, b.status, b.raised)
                        // `fainted` is left out: the dump shows who has fainted now, not a
                        // revived Pokémon's faint (Revival Blessing), which Last Respects counts.
                        && (a.hp_fraction - b.hp_fraction).abs() < 1e-9
                }
                (a, b) => a.is_none() && b.is_none(),
            });
            let fast_team = battle.team_members(player);
            let slow_team = crate::TeamMember::from_dump(&before, player);
            let same = same
                && fast_team.iter().zip(&slow_team).all(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => {
                        (a.mega, a.active, a.can_mega) == (b.mega, b.active, b.can_mega)
                            && (a.hp_fraction - b.hp_fraction).abs() < 1e-9
                    }
                    (a, b) => a.is_none() && b.is_none(),
                });
            if !same {
                return Err(violation(
                    RULE_MEMBERS_MATCH,
                    seed,
                    step,
                    format!(
                        "{player:?}: {fast:?} {fast_team:?}, the dump gives {slow:?} {slow_team:?}"
                    ),
                ));
            }
        }
        let (fast, slow) = (
            battle.field_summary(),
            crate::FieldSummary::from_dump(&before),
        );
        if fast != slow {
            return Err(violation(
                RULE_FIELD_MATCHES,
                seed,
                step,
                format!("{fast:?}, the dump gives {slow:?}"),
            ));
        }
        let decision = battle.decision();
        if decision.is_ended() {
            return Ok(dumps);
        }

        let mut picked: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            choices.clear();
            battle.legal_choices(player, &mut choices);
            let mut slots = [Vec::new(), Vec::new()];
            if battle.slot_choices(player, &mut slots) {
                let mut combined = Vec::new();
                crate::combine_slots(&slots[0], &slots[1], &mut combined);
                if combined != choices {
                    return Err(violation(
                        RULE_SLOT_CHOICES,
                        seed,
                        step,
                        format!("{player:?}: {slots:?} combine to {combined:?}, not {choices:?}"),
                    ));
                }
            }
            // Filters keeping everything, and dropping a varying share of the actions.
            for salt in [None, Some(step), Some(step.wrapping_mul(7) + 3)] {
                let keep = |slot: usize, action: crate::SlotAction| {
                    salt.is_none_or(|salt| {
                        let code = match action {
                            crate::SlotAction::Move { index, target, .. } => {
                                u32::from(index) * 5 + (target + 2) as u32
                            }
                            crate::SlotAction::Switch { team_index } => 20 + u32::from(team_index),
                            crate::SlotAction::Pass => 30,
                        };
                        !(code + 31 * slot as u32 + salt).is_multiple_of(3)
                    })
                };
                let expected: Vec<Choice> = choices
                    .iter()
                    .filter(|c| crate::keeps_choice(c, &keep))
                    .cloned()
                    .collect();
                let mut filtered = vec![Choice::team(&[9])];
                battle.legal_choices_where(player, &mut filtered, &keep);
                if filtered[0] != Choice::team(&[9]) || filtered[1..] != expected[..] {
                    return Err(violation(
                        RULE_FILTERED_CHOICES,
                        seed,
                        step,
                        format!("{player:?}: {filtered:?}, expected {expected:?} after a marker"),
                    ));
                }
            }
            match (decision.needs(player), choices.is_empty()) {
                (true, true) => {
                    return Err(violation(
                        RULE_CHOICES_EXIST,
                        seed,
                        step,
                        format!("{player:?} is needed for {decision:?} but has no legal choices"),
                    ));
                }
                (false, false) => {
                    return Err(violation(
                        RULE_CHOICES_EXIST,
                        seed,
                        step,
                        format!("{player:?} is not needed for {decision:?} but has legal choices"),
                    ));
                }
                (true, false) => {
                    picked[player.index()] = Some(choices[picker.below(choices.len())])
                }
                (false, true) => {}
            }
        }
        let refs = [picked[0].as_ref(), picked[1].as_ref()];

        let mut reseeded = battle.clone();
        reseeded.reseed(seed.wrapping_add(u64::from(step)));
        if reseeded.dump() != before || reseeded.decision() != decision {
            return Err(violation(
                RULE_RESEED_INVISIBLE,
                seed,
                step,
                "reseed changed the state",
            ));
        }

        let mut copy = battle.clone();
        copy.apply(refs).map_err(|e| {
            violation(
                RULE_CHOICES_ACCEPTED,
                seed,
                step,
                format!("{e} for choices {picked:?} at {decision:?}"),
            )
        })?;
        let mut trusted = battle.clone();
        trusted.apply_legal(refs);
        if trusted.dump() != copy.dump() || trusted.decision() != copy.decision() {
            return Err(violation(
                RULE_APPLY_DETERMINISTIC,
                seed,
                step,
                "apply_legal and apply gave different states",
            ));
        }
        if battle.dump() != before {
            return Err(violation(
                RULE_COPIES_INDEPENDENT,
                seed,
                step,
                "advancing a copy changed the original",
            ));
        }
        battle.apply(refs).map_err(|e| {
            violation(
                RULE_APPLY_DETERMINISTIC,
                seed,
                step,
                format!("the original rejected choices its copy accepted: {e}"),
            )
        })?;
        let after = battle.dump();
        if after != copy.dump() || battle.decision() != copy.decision() {
            return Err(violation(
                RULE_APPLY_DETERMINISTIC,
                seed,
                step,
                "the same choices gave different states",
            ));
        }
        dumps.push(after);
    }

    if battle.decision().is_ended() {
        Ok(dumps)
    } else {
        Err(violation(
            RULE_BATTLES_END,
            seed,
            config.max_decisions,
            "battle had not ended",
        ))
    }
}

fn check_dump(dump: &StateDump, seed: u64, step: u32) -> Result<(), Violation> {
    let fail = |detail: String| Err(violation(RULE_DUMP_WELL_FORMED, seed, step, detail));
    if dump.version != DUMP_VERSION {
        return fail(format!("version {} != {}", dump.version, DUMP_VERSION));
    }
    for (side_index, side) in dump.sides.iter().enumerate() {
        for (team_index, mon) in &side.pokemon {
            if mon.hp > mon.max_hp {
                return fail(format!(
                    "side {side_index} pokemon {team_index}: hp {} > max {}",
                    mon.hp, mon.max_hp
                ));
            }
            if let Some((stat, stage)) = mon.boosts.iter().find(|(_, s)| !(-6..=6).contains(*s)) {
                return fail(format!(
                    "side {side_index} pokemon {team_index}: {stat} stage {stage}"
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for index in side.active.iter().flatten() {
            if !side.pokemon.contains_key(index) {
                return fail(format!(
                    "side {side_index}: active team index {index} does not exist"
                ));
            }
            if !seen.insert(*index) {
                return fail(format!(
                    "side {side_index}: team index {index} is active twice"
                ));
            }
        }
    }
    Ok(())
}

pub const RULE_ODD_SETUPS: &str = "odd setups give an error or a sound battle, never a panic";
pub const RULE_BAD_CHOICES: &str = "bad choices give an error and leave the battle unchanged";

/// What a stranger's program may send: setups with unknown names, empty or
/// oversized teams and moves, odd levels and stat values, and choices that are malformed, out of
/// range, for the wrong decision or for a player not asked. An engine must answer each with an
/// error or play a sound battle: never panic, and a rejected `apply` must leave the battle
/// unchanged, hidden state included (the battle that saw every rejected choice plays on exactly
/// as a copy that saw none). `setup(seed)` gives a valid setup; each case alters it at random.
/// Panics are caught and returned as violations, so the first one names its seed.
pub fn check_odd_inputs<B: Battle>(
    setup: impl Fn(u64) -> BattleSetup,
    config: &ContractConfig,
) -> Result<(), Violation> {
    for seed in 0..config.battles {
        let valid = setup(seed);
        let odd = odd_setup(&valid, seed);
        guarded(RULE_ODD_SETUPS, seed, format!("{odd:?}"), || {
            play_odd_setup::<B>(&odd, seed, config)
        })?;
        guarded(RULE_BAD_CHOICES, seed, String::new(), || {
            play_bad_choices::<B>(&valid, seed, config)
        })?;
    }
    Ok(())
}

/// Runs `f`, turning a panic into a violation of `rule` (with `context` and the panic's message).
fn guarded(
    rule: &'static str,
    seed: u64,
    context: String,
    f: impl FnOnce() -> Result<(), Violation>,
) -> Result<(), Violation> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            let mut context = context;
            context.truncate(4_000);
            Err(violation(
                rule,
                seed,
                0,
                format!("panicked: {message}; {context}"),
            ))
        }
    }
}

/// `valid` with one to three random alterations.
fn odd_setup(valid: &BattleSetup, seed: u64) -> BattleSetup {
    const NAMES: [&str; 8] = [
        "",
        "Missingno",
        "zzzz",
        "Pok\u{e9}mon",
        "Charizard-Mega-X",
        "Hidden Power",
        " leftovers ",
        "Struggle",
    ];
    let mut rng = SplitMix64(seed ^ 0x0dd5_e7a1_2b3c_4d5e);
    let mut s = valid.clone();
    for _ in 0..1 + rng.below(3) {
        let side = rng.below(2);
        let team = &mut s.teams[side];
        if team.is_empty() {
            continue;
        }
        let m = rng.below(team.len());
        let name = NAMES[rng.below(NAMES.len())].to_string();
        let set = &mut team[m];
        match rng.below(20) {
            0 => set.species = name,
            1 => set.ability = name,
            2 => set.item = Some(name),
            3 => {
                if let Some(mv) = set.moves.first_mut() {
                    *mv = name;
                }
            }
            4 => set.nature = name,
            5 => set.moves.clear(),
            6 => {
                let first = set.moves.first().cloned().unwrap_or_default();
                set.moves.resize(5 + rng.below(4), first);
            }
            7 => team.clear(),
            8 => {
                let copy = team.clone();
                team.extend(copy.iter().cloned().cycle().take(1 + rng.below(8)));
            }
            9 => set.level = [0, 1, 2, 99, 100, 101, 255][rng.below(7)],
            10 => {
                let v = [0, 33, 200, 255][rng.below(4)];
                set.stat_points = crate::Stats::from_array([v; 6]);
            }
            11 => s.format = name,
            12 => set.extra.evs = Some(crate::Stats::from_array([[0, 255][rng.below(2)]; 6])),
            13 => set.extra.ivs = Some(crate::Stats::from_array([[0, 32, 255][rng.below(3)]; 6])),
            14 => set.extra.tera_type = Some(name),
            15 => {
                set.extra.dynamax_level = Some([0, 11, 255][rng.below(3)]);
                set.extra.gigantamax = true;
            }
            16 => {
                set.extra.hidden_power_type = Some(name);
                set.extra.happiness = Some(0);
                set.extra.tera_captain = true;
            }
            17 => set.gender = Some(["X", "", "N", "F"][rng.below(4)].to_string()),
            18 => {
                let copy = team[m].clone();
                let other = rng.below(team.len());
                team[other] = copy;
            }
            _ => {
                // Mixed levels across the team, the extremes included.
                for set in team.iter_mut() {
                    set.level = [1, 5, 50, 100][rng.below(4)];
                }
            }
        }
    }
    s
}

/// Starts an odd setup and, if accepted, plays it out with random legal choices, checking that
/// a needed player always has a choice and every dump is well formed.
fn play_odd_setup<B: Battle>(
    setup: &BattleSetup,
    seed: u64,
    config: &ContractConfig,
) -> Result<(), Violation> {
    let Ok(mut battle) = B::new(setup) else {
        return Ok(());
    };
    let mut picker = SplitMix64(seed ^ 0x5eed);
    let mut choices = Vec::new();
    for step in 0..config.max_decisions {
        check_dump(&battle.dump(), seed, step)
            .map_err(|v| violation(RULE_ODD_SETUPS, seed, step, v.detail))?;
        let decision = battle.decision();
        if decision.is_ended() {
            return Ok(());
        }
        let mut picked: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            choices.clear();
            battle.legal_choices(player, &mut choices);
            if decision.needs(player) {
                if choices.is_empty() {
                    return Err(violation(
                        RULE_ODD_SETUPS,
                        seed,
                        step,
                        format!("{player:?} is needed but has no legal choice"),
                    ));
                }
                picked[player.index()] = Some(choices[picker.below(choices.len())]);
            }
        }
        battle
            .apply([picked[0].as_ref(), picked[1].as_ref()])
            .map_err(|e| violation(RULE_ODD_SETUPS, seed, step, format!("legal choices: {e}")))?;
    }
    Ok(())
}

/// A malformed or out-of-range choice: team orders of any length with repeats and indices past
/// the team, moves past the fourth with any target and gimmick, switches to any index.
fn bad_choice(rng: &mut SplitMix64) -> Choice {
    use crate::{Gimmick, SlotAction};
    let index = |rng: &mut SplitMix64| [0, 1, 2, 3, 4, 5, 6, 7, 200, 255][rng.below(10)];
    let action = |rng: &mut SplitMix64| match rng.below(4) {
        0 => SlotAction::Pass,
        1 => SlotAction::Switch {
            team_index: index(rng),
        },
        _ => SlotAction::Move {
            index: index(rng),
            target: [-128, -3, -2, -1, 0, 1, 2, 3, 127][rng.below(9)],
            gimmick: [
                Gimmick::None,
                Gimmick::Mega,
                Gimmick::Tera,
                Gimmick::Dynamax,
                Gimmick::ZMove,
                Gimmick::UltraBurst,
            ][rng.below(6)],
        },
    };
    if rng.below(4) == 0 {
        // Draws up to 8 as before (the same random stream); an order holds at most 6.
        let len = rng.below(9).min(crate::TeamOrder::CAPACITY);
        Choice::Team((0..len).map(|_| index(rng)).collect())
    } else {
        Choice::Slots([action(rng), action(rng)])
    }
}

/// Plays a valid setup twice in step: `abused` is sent bad choices before every decision (and
/// after the end), `clean` never is. Every rejected `apply` must leave `abused` with the same
/// dump; a bad choice it accepts must be accepted by `clean` too; the two must stay equal.
fn play_bad_choices<B: Battle>(
    setup: &BattleSetup,
    seed: u64,
    config: &ContractConfig,
) -> Result<(), Violation> {
    let fail = |step: u32, detail: String| Err(violation(RULE_BAD_CHOICES, seed, step, detail));
    let mut abused = B::new(setup).map_err(|e| violation(RULE_SETUP_ACCEPTED, seed, 0, e.0))?;
    let mut clean = abused.clone();
    let mut rng = SplitMix64(seed ^ 0xbad);
    let mut legal = [Vec::new(), Vec::new()];
    for step in 0..config.max_decisions {
        let decision = abused.decision();
        for player in Player::BOTH {
            legal[player.index()].clear();
            abused.legal_choices(player, &mut legal[player.index()]);
        }
        let legal_pick = |player: Player, rng: &mut SplitMix64| {
            let list = &legal[player.index()];
            (!list.is_empty()).then(|| list[rng.below(list.len())])
        };
        for _ in 0..4 {
            // Each player: no choice, a legal one or a bad one, independently.
            let tries: [Option<Choice>; 2] = Player::BOTH.map(|p| match rng.below(3) {
                0 => None,
                1 => legal_pick(p, &mut rng),
                _ => Some(bad_choice(&mut rng)),
            });
            let before = abused.dump();
            let tried = [tries[0].as_ref(), tries[1].as_ref()];
            match abused.apply(tried) {
                Err(_) => {
                    if abused.dump() != before {
                        return fail(step, format!("{tries:?} was rejected but changed the dump"));
                    }
                }
                Ok(()) => {
                    if decision.is_ended() {
                        return fail(step, format!("{tries:?} was accepted after the end"));
                    }
                    // Team orders are exempt: an engine may list one order of each pick.
                    if decision != crate::Decision::TeamPreview {
                        for player in Player::BOTH {
                            if let Some(choice) = &tries[player.index()]
                                && !legal[player.index()].contains(choice)
                            {
                                return fail(
                                    step,
                                    format!("{player:?}'s unlisted {choice:?} was accepted"),
                                );
                            }
                        }
                    }
                    if let Err(e) = clean.apply(tried) {
                        return fail(step, format!("{tries:?} accepted once, then rejected: {e}"));
                    }
                    break;
                }
            }
        }
        if abused.dump() != clean.dump() {
            return fail(
                step,
                "the battle sent bad choices differs from its clean copy".into(),
            );
        }
        let decision = abused.decision();
        if decision.is_ended() {
            return Ok(());
        }
        // The decision may have moved on if a try was accepted: list again.
        for player in Player::BOTH {
            legal[player.index()].clear();
            abused.legal_choices(player, &mut legal[player.index()]);
        }
        let picks = Player::BOTH.map(|p| {
            decision
                .needs(p)
                .then(|| legal[p.index()][rng.below(legal[p.index()].len())])
        });
        let picked = [picks[0].as_ref(), picks[1].as_ref()];
        abused
            .apply(picked)
            .map_err(|e| violation(RULE_CHOICES_ACCEPTED, seed, step, e.0.clone()))?;
        clean
            .apply(picked)
            .map_err(|e| violation(RULE_CHOICES_ACCEPTED, seed, step, e.0))?;
        if abused.dump() != clean.dump() {
            return fail(
                step,
                "the battle sent bad choices plays on differently".into(),
            );
        }
    }
    Ok(())
}

/// A tiny deterministic generator for picking choices; independent of any engine's own RNG.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    //! The contract checker is tested against a toy engine and deliberately broken variants of it,
    //! so we know each rule actually catches what it claims to.

    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use crate::dump::{FieldDump, PokemonDump, SideDump};
    use crate::{ChanceMode, ChoiceError, Decision, SetupError, SlotAction};

    #[derive(Clone, Copy, PartialEq)]
    enum Flaw {
        None,
        RejectsSecondMove,
        DealsNoDamage,
        NoChoicesForP2,
        PanicsOnBadIndex,
        ChangesBeforeRejecting,
    }

    /// Each side has one Pokémon with 10 HP. Move 0 deals 1 damage, move 1 deals 2.
    #[derive(Clone)]
    struct Toy {
        hp: [u16; 2],
        turn: u32,
        flaw: Flaw,
        /// Only used by the leaky variant: a counter accidentally shared between copies.
        shared: Option<Rc<Cell<u32>>>,
    }

    impl Toy {
        fn with(flaw: Flaw, shared: bool) -> Self {
            Toy {
                hp: [10, 10],
                turn: 1,
                flaw,
                shared: shared.then(|| Rc::new(Cell::new(0))),
            }
        }
    }

    macro_rules! toy_variant {
        ($name:ident, $flaw:expr, $shared:expr) => {
            #[derive(Clone)]
            struct $name(Toy);
            impl Battle for $name {
                fn new(_: &BattleSetup) -> Result<Self, SetupError> {
                    Ok($name(Toy::with($flaw, $shared)))
                }
                fn decision(&self) -> Decision {
                    self.0.decision()
                }
                fn legal_choices(&self, player: Player, out: &mut Vec<Choice>) {
                    self.0.legal_choices(player, out)
                }
                fn apply(&mut self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError> {
                    self.0.apply(choices)
                }
                fn dump(&self) -> StateDump {
                    self.0.dump()
                }
            }
        };
    }

    toy_variant!(Sound, Flaw::None, false);
    toy_variant!(Leaky, Flaw::None, true);
    toy_variant!(Rejecting, Flaw::RejectsSecondMove, false);
    toy_variant!(Endless, Flaw::DealsNoDamage, false);
    toy_variant!(Mute, Flaw::NoChoicesForP2, false);
    toy_variant!(Fragile, Flaw::PanicsOnBadIndex, false);
    toy_variant!(Careless, Flaw::ChangesBeforeRejecting, false);

    /// Reseeding changes the visible state, which search could never undo.
    #[derive(Clone)]
    struct Noisy(Toy);
    impl Battle for Noisy {
        fn new(_: &BattleSetup) -> Result<Self, SetupError> {
            Ok(Noisy(Toy::with(Flaw::None, false)))
        }
        fn decision(&self) -> Decision {
            self.0.decision()
        }
        fn legal_choices(&self, player: Player, out: &mut Vec<Choice>) {
            self.0.legal_choices(player, out)
        }
        fn apply(&mut self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError> {
            self.0.apply(choices)
        }
        fn dump(&self) -> StateDump {
            self.0.dump()
        }
        fn reseed(&mut self, _seed: u64) {
            self.0.turn += 1;
        }
    }

    impl Toy {
        fn decision(&self) -> Decision {
            match self.hp {
                [0, 0] => Decision::Ended { winner: None },
                [0, _] => Decision::Ended {
                    winner: Some(Player::P2),
                },
                [_, 0] => Decision::Ended {
                    winner: Some(Player::P1),
                },
                _ => Decision::Turn,
            }
        }

        fn legal_choices(&self, player: Player, out: &mut Vec<Choice>) {
            if !self.decision().needs(player)
                || (self.flaw == Flaw::NoChoicesForP2 && player == Player::P2)
            {
                return;
            }
            for index in 0..2 {
                out.push(Choice::Slots([
                    SlotAction::plain_move(index, 1),
                    SlotAction::Pass,
                ]));
            }
        }

        fn apply(&mut self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError> {
            if self.decision().is_ended() {
                return Err(ChoiceError("the battle is over".into()));
            }
            let mut damage = [0u16; 2];
            for (i, choice) in choices.iter().enumerate() {
                if self.flaw == Flaw::ChangesBeforeRejecting {
                    self.turn += 1;
                }
                let Some(Choice::Slots([SlotAction::Move { index, .. }, SlotAction::Pass])) =
                    choice
                else {
                    return Err(ChoiceError("expected a move".into()));
                };
                assert!(
                    self.flaw != Flaw::PanicsOnBadIndex || *index <= 1,
                    "index {index}"
                );
                let mut legal = Vec::new();
                self.legal_choices(Player::BOTH[i], &mut legal);
                if !legal.iter().any(|c| Some(c) == *choice) {
                    return Err(ChoiceError("not a legal choice".into()));
                }
                if self.flaw == Flaw::RejectsSecondMove && *index == 1 {
                    return Err(ChoiceError("move 1 rejected".into()));
                }
                damage[1 - i] = if self.flaw == Flaw::DealsNoDamage {
                    0
                } else {
                    u16::from(*index) + 1
                };
            }
            for (hp, damage) in self.hp.iter_mut().zip(damage) {
                *hp = hp.saturating_sub(damage);
            }
            self.turn += 1;
            if let Some(shared) = &self.shared {
                shared.set(shared.get() + 1);
            }
            Ok(())
        }

        fn dump(&self) -> StateDump {
            let side = |hp: u16| {
                let mut s = SideDump::default();
                s.pokemon.insert(
                    0,
                    PokemonDump {
                        species: "toy".into(),
                        hp,
                        max_hp: 10,
                        ..Default::default()
                    },
                );
                s.active = vec![Some(0)];
                s
            };
            // The leaky variant reports its shared counter as the turn, so changes made through a
            // copy show up in the original.
            let turn = self.shared.as_ref().map_or(self.turn, |s| s.get());
            StateDump {
                version: DUMP_VERSION,
                turn,
                sides: [side(self.hp[0]), side(self.hp[1])],
                field: FieldDump::default(),
            }
        }
    }

    fn setup(_seed: u64) -> BattleSetup {
        BattleSetup {
            format: "toy".into(),
            chance: ChanceMode::Min,
            teams: [vec![], vec![]],
        }
    }

    fn rule_broken<B: Battle>() -> Option<&'static str> {
        check::<B>(
            setup,
            &ContractConfig {
                battles: 5,
                max_decisions: 100,
            },
        )
        .err()
        .map(|v| v.rule)
    }

    #[test]
    fn a_sound_engine_passes() {
        assert_eq!(rule_broken::<Sound>(), None);
    }

    #[test]
    fn shared_state_between_copies_is_caught() {
        assert_eq!(rule_broken::<Leaky>(), Some(RULE_COPIES_INDEPENDENT));
    }

    #[test]
    fn rejecting_a_legal_choice_is_caught() {
        assert_eq!(rule_broken::<Rejecting>(), Some(RULE_CHOICES_ACCEPTED));
    }

    #[test]
    fn a_battle_that_never_ends_is_caught() {
        assert_eq!(rule_broken::<Endless>(), Some(RULE_BATTLES_END));
    }

    #[test]
    fn a_visible_reseed_is_caught() {
        assert_eq!(rule_broken::<Noisy>(), Some(RULE_RESEED_INVISIBLE));
    }

    #[test]
    fn a_needed_player_without_choices_is_caught() {
        assert_eq!(rule_broken::<Mute>(), Some(RULE_CHOICES_EXIST));
    }

    fn odd_rule_broken<B: Battle>() -> Option<&'static str> {
        check_odd_inputs::<B>(
            setup,
            &ContractConfig {
                battles: 20,
                max_decisions: 100,
            },
        )
        .err()
        .map(|v| v.rule)
    }

    #[test]
    fn a_sound_engine_takes_odd_inputs() {
        assert_eq!(odd_rule_broken::<Sound>(), None);
    }

    #[test]
    fn a_panic_on_a_bad_choice_is_caught() {
        assert_eq!(odd_rule_broken::<Fragile>(), Some(RULE_BAD_CHOICES));
    }

    #[test]
    fn a_rejected_choice_that_changes_the_state_is_caught() {
        assert_eq!(odd_rule_broken::<Careless>(), Some(RULE_BAD_CHOICES));
    }
}

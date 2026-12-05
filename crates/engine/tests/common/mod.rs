//! Shared helpers for the engine's integration tests.
#![allow(dead_code)]

use poke_lockstep_api::dump::first_difference;
use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, PokemonSet, Stats};
use poke_lockstep_sleek::battle::Ability;
use poke_lockstep_sleek::battle::Battle;
use poke_lockstep_sleek::dex::{Dex, Item, MoveData, Species};
use poke_lockstep_sleek::support::{is_supported, is_supported_ability, is_supported_item};
use poke_lockstep_sleek::teams::{TeamSplit, sample_teams};
use std::sync::OnceLock;

pub const VGC: &str = poke_lockstep_sleek::FORMAT;
pub const BSS: &str = poke_lockstep_sleek::BSS_FORMAT;

/// A small deterministic generator, independent of the engine's own.
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// `RANDOM_FOCUS=<ids>` (comma-separated species, move, item and ability ids, any mix): random
/// teams draw each species, move, item and ability from the listed ones half the time, for a
/// sweep aimed at new mechanics (a new regulation's). Unset, the draws are as they always were.
fn focus() -> &'static Option<Vec<String>> {
    static FOCUS: OnceLock<Option<Vec<String>>> = OnceLock::new();
    FOCUS.get_or_init(|| {
        std::env::var("RANDOM_FOCUS").ok().map(|list| {
            list.split(',')
                .map(|id| id.trim().to_ascii_lowercase())
                .filter(|id| !id.is_empty())
                .collect()
        })
    })
}

/// One of `all`, or with `RANDOM_FOCUS` set, half the time one of those whose id is listed.
fn pick<'a, T>(rng: &mut SplitMix64, all: &[&'a T], id: impl Fn(&T) -> &str) -> &'a T {
    if let Some(focus) = focus() {
        let listed: Vec<&T> = all
            .iter()
            .copied()
            .filter(|x| focus.iter().any(|f| f == id(x)))
            .collect();
        if !listed.is_empty() && rng.below(2) == 0 {
            return listed[rng.below(listed.len())];
        }
    }
    all[rng.below(all.len())]
}

/// A random team of `min_size` to 6 distinct legal species, each with 1 to 4 supported moves,
/// a supported item three times in four (half of those its own Mega Stone, if it has one), a
/// supported ability, a random nature and random legal stat points. With `RANDOM_FOCUS` set,
/// see [`focus`]; a Tatsugiri then brings a Dondozo half the time, for Commander.
pub fn random_team(rng: &mut SplitMix64, min_size: usize) -> Vec<PokemonSet> {
    let dex = Dex::get();
    let legal: Vec<&Species> = dex.species.iter().filter(|s| s.legal).collect();
    let plain: Vec<&MoveData> = dex.moves.iter().filter(|m| is_supported(m)).collect();
    let ability_data: Vec<_> = dex
        .abilities
        .iter()
        .filter(|a| Ability::from_id(&a.id).is_some_and(is_supported_ability))
        .collect();
    let abilities: Vec<&str> = ability_data.iter().map(|a| a.name.as_str()).collect();
    let items: Vec<&Item> = dex.items.iter().filter(|i| is_supported_item(i)).collect();
    let size = min_size + rng.below(7 - min_size);
    let mut team: Vec<PokemonSet> = Vec::new();
    let mut next_species: Option<&Species> = None;
    while team.len() < size {
        let species = match next_species.take() {
            Some(s) => s,
            None => pick(rng, &legal, |s| s.id.as_str()),
        };
        if team.iter().any(|s| s.species == species.name) {
            continue;
        }
        if focus().is_some() && species.base_species == "Tatsugiri" && rng.below(2) == 0 {
            next_species = legal.iter().copied().find(|s| s.id == "dondozo");
        }
        let mut moves: Vec<String> = Vec::new();
        for _ in 0..1 + rng.below(4) {
            let m = &pick(rng, &plain, |m| m.id.as_str()).name;
            if !moves.contains(m) {
                moves.push(m.clone());
            }
        }
        let mut sp = [0u8; 6];
        for _ in 0..rng.below(67) {
            let i = rng.below(6);
            sp[i] = (sp[i] + 1).min(32);
        }
        let mut item =
            (rng.below(4) > 0).then(|| pick(rng, &items, |i| i.id.as_str()).name.clone());
        // A species that can Mega Evolve holds its own Mega Stone (if supported) half the times it
        // holds an item, so random battles reach Mega Evolution.
        if let Some(stone) = items
            .iter()
            .find(|i| i.mega_stone.contains_key(&species.name))
            && item.is_some()
            && rng.below(2) == 0
        {
            item = Some(stone.name.clone());
        }
        // Half the time any supported ability, otherwise one of the species' own if supported.
        let own: Vec<&str> = species
            .abilities
            .values()
            .map(String::as_str)
            .filter(|a| abilities.contains(a))
            .collect();
        let ability = if rng.below(2) == 0 {
            pick(rng, &ability_data, |a| a.id.as_str()).name.clone()
        } else if own.is_empty() {
            "No Ability".to_string()
        } else {
            own[rng.below(own.len())].to_string()
        };
        team.push(PokemonSet {
            species: species.name.clone(),
            item,
            ability,
            moves,
            nature: dex.natures[rng.below(dex.natures.len())].name.clone(),
            stat_points: Stats::from_array(sp),
            level: 50,
            gender: None,
            extra: Default::default(),
        });
    }
    team
}

/// A random setup in `format`; doubles teams have at least two Pokémon.
pub fn random_setup(rng: &mut SplitMix64, format: &str, chance: ChanceMode) -> BattleSetup {
    let min_size = if format == VGC { 2 } else { 1 };
    BattleSetup {
        format: format.into(),
        chance,
        teams: [random_team(rng, min_size), random_team(rng, min_size)],
    }
}

/// Two different sample teams, picked at random, in the VGC format.
pub fn sample_setup(rng: &mut SplitMix64, chance: ChanceMode) -> BattleSetup {
    static TEAMS: OnceLock<Vec<Vec<PokemonSet>>> = OnceLock::new();
    let teams = TEAMS.get_or_init(|| {
        sample_teams(TeamSplit::All)
            .into_iter()
            .map(|t| t.sets)
            .collect()
    });
    let first = rng.below(teams.len());
    let second = (first + 1 + rng.below(teams.len() - 1)) % teams.len();
    BattleSetup {
        format: VGC.into(),
        chance,
        teams: [teams[first].clone(), teams[second].clone()],
    }
}

/// Showdown errors that are bugs of Showdown's own, met by legal play: the battle is compared up to
/// the crash and counts as agreeing. Each entry: the error text, and why.
// (fa76963dc's champions getRandomTarget sampled an empty list when a commanding Tatsugiri was
// the only foe left; fixed upstream in 7aa073fb2.)
const KNOWN_SHOWDOWN_CRASHES: &[(&str, &str)] = &[];

fn known_showdown_crash(error: &str) -> Option<&'static str> {
    KNOWN_SHOWDOWN_CRASHES
        .iter()
        .find(|(text, _)| error.contains(text))
        .map(|&(_, why)| why)
}

/// The first step where the engine's state dump or decision differs from Showdown's, described
/// for a test failure, or `None` if they agree throughout. Every step Showdown reached is
/// compared, so a rejected choice is reported only when the states agreed up to it (otherwise the
/// first state difference is the real cause).
pub fn first_mismatch(
    label: &str,
    job: &poke_lockstep_oracle::Job,
    states: &[Battle],
    run: &poke_lockstep_oracle::OracleRun,
) -> Option<String> {
    for (step, state) in states.iter().enumerate() {
        let Some(theirs) = run.dumps.get(step) else {
            if let Some(error) = &run.error
                && let Some(why) = known_showdown_crash(error)
            {
                eprintln!("{label} step {step}: Showdown crashed ({why}); compared up to there");
                return None;
            }
            return Some(match &run.error {
                Some(error) => format!("{label} step {step}: Showdown rejected a choice: {error}"),
                None => format!("{label}: Showdown has no step {step}"),
            });
        };
        let diff = first_difference(&state.dump(), theirs, &[]);
        let decision_differs = state.decision() != run.decisions[step];
        if diff.is_some() || decision_differs {
            let last_choices = step.checked_sub(1).map(|s| &job.choices[s]);
            return Some(format!(
                "{label} step {step}: {} (engine decision {:?}, Showdown {:?}; choices {:?})",
                diff.map_or("dumps equal".to_string(), |d| d.to_string()),
                state.decision(),
                run.decisions[step],
                last_choices,
            ));
        }
    }
    None
}

/// With `ODD_TEAMS` set, alters a random battle's teams the way an unusual user
/// might, past what the format's validator allows but within what Showdown's simulator plays:
/// levels 1 to 255 (all one level, or mixed), teams cut to the fewest Pokémon the game type
/// allows (or one more), every stat point or EV at zero or the most, IVs at zero. Unset, nothing
/// changes, so the usual sweeps play the same battles.
pub fn odd_teams_if_asked(setup: &mut BattleSetup, doubles: bool, seed: u64) {
    if std::env::var_os("ODD_TEAMS").is_none() {
        return;
    }
    let rng = &mut SplitMix64(seed ^ 0x0dd7_ea35);
    const LEVELS: [u8; 8] = [1, 2, 5, 13, 50, 99, 100, 255];
    let level = LEVELS[rng.below(LEVELS.len())];
    let mixed = rng.below(2) == 0;
    for team in &mut setup.teams {
        if rng.below(3) == 0 {
            let fewest = if doubles { 2 } else { 1 };
            team.truncate(fewest + rng.below(2));
        }
        for set in team.iter_mut() {
            set.level = if mixed {
                LEVELS[rng.below(LEVELS.len())]
            } else {
                level
            };
            match rng.below(4) {
                0 => set.stat_points = Stats::from_array([0; 6]),
                1 => set.stat_points = Stats::from_array([32; 6]),
                _ => {}
            }
            if set.extra.evs.is_some() {
                match rng.below(3) {
                    0 => set.extra.evs = Some(Stats::from_array([0; 6])),
                    1 => set.extra.evs = Some(Stats::from_array([255; 6])),
                    _ => {}
                }
            }
            if rng.below(4) == 0 {
                set.extra.ivs = Some(Stats::from_array([0; 6]));
            }
        }
    }
}

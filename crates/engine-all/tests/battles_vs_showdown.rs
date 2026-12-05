//! Differential test: whole battles against the pinned Showdown, under both forced chance modes
//! and seeded, where the engine and Showdown draw the same random numbers.
//!
//! Each battle uses random teams (any supported move, ability and item) or two of the sample
//! teams (Showdown's rental sets, which combine mechanics random teams rarely do), and random
//! legal choices taken from the engine, played until it ends or hits the decision limit. After every
//! decision point the engine's full state dump and decision must equal Showdown's, ignoring
//! nothing. The first difference in each battle is reported. A battle whose every state matches
//! Showdown's earlier run of the same input (by digest) is not run again; any other runs fresh.

mod common;

use common::{BSS, SplitMix64, VGC, first_mismatch, random_setup, sample_setup};
use poke_lockstep::battle::Battle;
use poke_lockstep_api::{Battle as _, ChanceMode, Choice, Player};

const BATTLES_PER_CASE: u64 = 150;
const MAX_DECISIONS: usize = 400;

/// Plays one battle in the engine with random legal choices and records everything.
fn play(
    setup: poke_lockstep_api::BattleSetup,
    seed: u64,
) -> (poke_lockstep_oracle::Job, Vec<Battle>) {
    let mut rng = SplitMix64(seed ^ 0x0c40_1ce5);
    let mut battle = Battle::new(&setup).expect("supported setup");
    let mut states = vec![battle];
    let mut choices = Vec::new();
    let mut legal = Vec::new();
    while !battle.decision().is_ended() && choices.len() < MAX_DECISIONS {
        let mut picks: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            legal.clear();
            battle.legal_choices(player, &mut legal);
            if !legal.is_empty() {
                picks[player.index()] = Some(legal[rng.below(legal.len())]);
            }
        }
        battle
            .apply([picks[0].as_ref(), picks[1].as_ref()])
            .expect("legal choices are accepted");
        states.push(battle);
        choices.push(picks);
    }
    (poke_lockstep_oracle::Job { setup, choices }, states)
}

/// Where a case's teams come from.
#[derive(Clone, Copy)]
enum Teams {
    /// Random teams in this format.
    Random(&'static str),
    /// Teams from Showdown's own generator for this random format (Random Battle, Battle
    /// Factory, Challenge Cup), seeded per battle.
    Showdown(&'static str),
    /// Two sample teams, in the VGC format.
    Sample,
    /// `ORACLE_TEAMS=<paste>:<list>`: that team against each team of the list (a paste path a
    /// line) in turn, in the VGC format (a team's mechanics checked before trusting results
    /// played with it).
    Given,
}

impl Teams {
    /// The case's name in reports and in SAVE_JOB.
    fn name(self) -> &'static str {
        match self {
            Teams::Random(format) | Teams::Showdown(format) => format,
            Teams::Sample => "sample",
            Teams::Given => "given",
        }
    }
}

/// With `SAVE_JOB=<format or "sample">:<battle index or all>:<path>`, writes that battle's job as JSON,
/// to replay with `scripts/rng-diff.sh` (or the engine's `replay` example) when hunting a
/// divergence.
fn save_job_if_asked(format: &str, jobs: &[poke_lockstep_oracle::Job]) {
    let Ok(request) = std::env::var("SAVE_JOB") else {
        return;
    };
    let mut parts = request.splitn(3, ':');
    let (Some(wanted), Some(index), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
        panic!("SAVE_JOB must be <format or sample>:<battle index>:<path>");
    };
    if wanted != format {
        return;
    }
    let write = |path: &str, job: &poke_lockstep_oracle::Job| {
        std::fs::write(path, serde_json::to_string(job).expect("jobs serialize"))
            .expect("writable");
    };
    // `all`: every battle of the run, to <path>.<index>.json.
    if index == "all" {
        for (i, job) in jobs.iter().enumerate() {
            write(&format!("{path}.{i}.json"), job);
        }
    } else {
        write(path, &jobs[index.parse::<usize>().expect("a battle index")]);
    }
}

fn compare(teams: Teams, chance: ChanceMode, seed_base: u64) -> (usize, usize, Vec<String>) {
    let format = teams.name();
    // `BATTLE_SEED_OFFSET=<n>` plays a different set of battles, for a wider sweep by hand.
    let seed_base = seed_base
        + std::env::var("BATTLE_SEED_OFFSET")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
    // Showdown's generator draws every battle's two teams in one Node process.
    let generated = match teams {
        Teams::Showdown(format) => {
            let seed = |rng: &mut SplitMix64| std::array::from_fn(|_| rng.next() as u16);
            let jobs: Vec<poke_lockstep_oracle::RandomTeamJob> = (0..BATTLES_PER_CASE)
                .flat_map(|i| {
                    let rng = &mut SplitMix64(seed_base + i);
                    let format = format.to_string();
                    [seed(rng), seed(rng)].map(|seed| poke_lockstep_oracle::RandomTeamJob {
                        format: format.clone(),
                        seed,
                    })
                })
                .collect();
            poke_lockstep_oracle::random_teams(&jobs).expect("Showdown's team generator")
        }
        _ => Vec::new(),
    };
    let mut jobs = Vec::new();
    let mut engines = Vec::new();
    for i in 0..BATTLES_PER_CASE {
        // Seeded cases give each battle its own seed, below 2^53 so JSON carries it exactly.
        let chance = match chance {
            ChanceMode::Seeded { .. } => ChanceMode::Seeded {
                seed: (seed_base + i).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 11,
            },
            forced => forced,
        };
        let rng = &mut SplitMix64(seed_base + i);
        let mut setup = match teams {
            Teams::Random(format) => random_setup(rng, format, chance),
            Teams::Showdown(format) => poke_lockstep_api::BattleSetup {
                format: format.into(),
                chance,
                teams: [
                    generated[2 * i as usize].clone(),
                    generated[2 * i as usize + 1].clone(),
                ],
            },
            Teams::Sample => sample_setup(rng, chance),
            Teams::Given => given_setup(i as usize, chance),
        };
        let doubles =
            poke_lockstep::formats::get(&setup.format).is_some_and(|f| f.game_type == "doubles");
        common::odd_teams_if_asked(&mut setup, doubles, seed_base + i);
        let (job, states) = play(setup, seed_base + i);
        jobs.push(job);
        engines.push(states);
    }
    // Battles whose engine states match the digest of Showdown's earlier run of the same input
    // skip Showdown (see poke_lockstep_oracle::run_batch_unless_matched); the rest run and are compared.
    let digests: Vec<u128> = engines
        .iter()
        .map(|states| {
            let mut digest = poke_lockstep_oracle::Digest::default();
            for state in states {
                digest.step(&state.dump(), &state.decision());
            }
            digest.finish(None)
        })
        .collect();
    let name = format!("battles {format} {chance:?} {seed_base}");
    // Saved first, so a run whose Showdown output cannot be read still leaves its jobs.
    save_job_if_asked(format, &jobs);
    let runs = poke_lockstep_oracle::run_batch_unless_matched(&name, &jobs, &digests)
        .expect("Showdown runs");

    let mut failures = Vec::new();
    let mut decisions = 0;
    let mut ended = 0;
    for (i, (run, states)) in runs.iter().zip(&engines).enumerate() {
        decisions += states.len();
        if states.last().unwrap().decision().is_ended() {
            ended += 1;
        }
        let label = format!("{format} {chance:?} battle {i}");
        if let Some(run) = run
            && let Some(failure) = first_mismatch(&label, &jobs[i], states, run)
        {
            failures.push(failure);
        }
    }
    (decisions, ended, failures)
}

fn run_case(teams: Teams, chance: ChanceMode, seed_base: u64) {
    let format = teams.name();
    let (decisions, ended, failures) = compare(teams, chance, seed_base);
    eprintln!(
        "{format} {chance:?}: {BATTLES_PER_CASE} battles, {ended} finished, {decisions} decision points compared"
    );
    assert!(
        failures.is_empty(),
        "{} of {BATTLES_PER_CASE} battles differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // Gen 1 in Max mode stalls: `random(256)` draws 255, so its 255/256 accuracy check misses
    // every move that checks accuracy, and few battles end (4 to 14 of 150 at any offset). Its states are still compared.
    // (Gen 2's random sets stall in Max too: Rest and Sleep Talk, every roll below 255 a miss;
    // gen2randombattle Max 0-2,100 ends 116 of 150. The states are still compared.)
    let gen1_max =
        (format.starts_with("gen1") || format.starts_with("gen2")) && chance == ChanceMode::Max;
    assert!(
        gen1_max || ended as u64 * 10 >= BATTLES_PER_CASE * 9,
        "too few battles finished: {ended}"
    );
}

#[test]
fn doubles_min_matches_showdown() {
    run_case(Teams::Random(VGC), ChanceMode::Min, 10_000);
}

#[test]
fn doubles_max_matches_showdown() {
    run_case(Teams::Random(VGC), ChanceMode::Max, 20_000);
}

#[test]
fn singles_min_matches_showdown() {
    run_case(Teams::Random(BSS), ChanceMode::Min, 30_000);
}

#[test]
fn singles_max_matches_showdown() {
    run_case(Teams::Random(BSS), ChanceMode::Max, 40_000);
}

#[test]
fn doubles_seeded_matches_showdown() {
    run_case(Teams::Random(VGC), ChanceMode::Seeded { seed: 0 }, 50_000);
}

#[test]
fn singles_seeded_matches_showdown() {
    run_case(Teams::Random(BSS), ChanceMode::Seeded { seed: 0 }, 60_000);
}

#[test]
fn sample_teams_min_matches_showdown() {
    run_case(Teams::Sample, ChanceMode::Min, 70_000);
}

#[test]
fn sample_teams_max_matches_showdown() {
    run_case(Teams::Sample, ChanceMode::Max, 80_000);
}

#[test]
fn sample_teams_seeded_matches_showdown() {
    run_case(Teams::Sample, ChanceMode::Seeded { seed: 0 }, 90_000);
}

/// Any in-scope format (data/all/formats.json), named by `FORMAT=<id>`, in the chance mode
/// `CHANCE=min|max|seeded` (seeded by default): scripts/sweep-all.sh runs it over many seed
/// offsets. Random formats take their teams from Showdown's generator.
#[test]
#[ignore = "run with FORMAT=<format id> (scripts/sweep-all.sh)"]
fn chosen_format_matches_showdown() {
    let format: &'static str = std::env::var("FORMAT").expect("FORMAT=<format id>").leak();
    let entry = poke_lockstep::formats::get(format)
        .unwrap_or_else(|| panic!("{format} is not an in-scope format (data/all/formats.json)"));
    let chance = match std::env::var("CHANCE").as_deref() {
        Ok("min") => ChanceMode::Min,
        Ok("max") => ChanceMode::Max,
        Ok("seeded") | Err(_) => ChanceMode::Seeded { seed: 0 },
        Ok(other) => panic!("CHANCE must be min, max or seeded, not {other}"),
    };
    // Formats Showdown does not generate teams for get random sets from their mod's dex.
    let teams = if entry.random_teams {
        Teams::Showdown(format)
    } else {
        Teams::Random(format)
    };
    run_case(teams, chance, 100_000);
}

/// The team and opponents `ORACLE_TEAMS` names, read once; battle `i` meets opponent `i` (cycling).
fn given_setup(i: usize, chance: ChanceMode) -> poke_lockstep_api::BattleSetup {
    static TEAMS: std::sync::OnceLock<(
        Vec<poke_lockstep_api::PokemonSet>,
        Vec<Vec<poke_lockstep_api::PokemonSet>>,
    )> = std::sync::OnceLock::new();
    let (ours, theirs) = TEAMS.get_or_init(|| {
        let spec = std::env::var("ORACLE_TEAMS").expect("ORACLE_TEAMS=<paste>:<list of pastes>");
        let (paste, list) = spec
            .split_once(':')
            .expect("ORACLE_TEAMS=<paste>:<list of pastes>");
        let read = |path: &str| {
            let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
            let mut sets =
                poke_lockstep::teams::read_team(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
            sets.iter_mut()
                .for_each(poke_lockstep::teams::fill_stat_points);
            sets
        };
        let list = std::fs::read_to_string(list).expect("the list of pastes");
        (
            read(paste),
            list.lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| read(l.trim()))
                .collect(),
        )
    });
    poke_lockstep_api::BattleSetup {
        format: VGC.into(),
        chance,
        teams: [ours.clone(), theirs[i % theirs.len()].clone()],
    }
}

/// `ORACLE_TEAMS=<paste>:<list> cargo test --profile fast -p poke-lockstep --test battles_vs_showdown
/// given -- --ignored`: a given team against the list's teams, in all three chance modes.
#[test]
#[ignore = "run by hand with ORACLE_TEAMS=<paste>:<list>"]
fn given_teams_match_showdown() {
    run_case(Teams::Given, ChanceMode::Seeded { seed: 0 }, 100_000);
    run_case(Teams::Given, ChanceMode::Max, 110_000);
    run_case(Teams::Given, ChanceMode::Min, 120_000);
}

/// With `JOB=<path>` (a job the SAVE_JOB hook wrote, perhaps from another version of the
/// engine), replays its choices in the engine and in Showdown and reports the first difference:
/// `JOB=job.json cargo test -p poke-lockstep --test battles_vs_showdown saved_job -- --ignored`.
#[test]
#[ignore = "run by hand with JOB=<path>"]
fn saved_job_matches_showdown() {
    let path = std::env::var("JOB").expect("JOB=<path to a saved job>");
    let job: poke_lockstep_oracle::Job =
        serde_json::from_str(&std::fs::read_to_string(path).expect("readable job"))
            .expect("a saved job");
    let mut battle = Battle::new(&job.setup).expect("supported setup");
    let mut states = vec![battle];
    for picks in &job.choices {
        if battle
            .apply([picks[0].as_ref(), picks[1].as_ref()])
            .is_err()
        {
            break;
        }
        states.push(battle);
    }
    let run = poke_lockstep_oracle::run(&job.setup, &job.choices).expect("Showdown runs");
    if let Some(failure) = first_mismatch("saved job", &job, &states, &run) {
        panic!("{failure}");
    }
}

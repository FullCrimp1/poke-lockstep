//! Differential test: the engine's battle state against the pinned Showdown, up to the first turn.
//!
//! Random teams from the legal pool (plain damaging moves, no ability or item) and random legal
//! team-preview choices, in both supported formats. The engine's dumps before and after team
//! preview must equal Showdown's in every field, and so must the decisions.

use poke_lockstep::battle::Battle;
use poke_lockstep::dex::{Dex, MoveData, Species};
use poke_lockstep::support::is_supported;
use poke_lockstep_api::dump::first_difference;
use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Choice, Player, PokemonSet, Stats};

const BATTLES: usize = 200;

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

fn random_team(rng: &mut SplitMix64, min_size: usize) -> Vec<PokemonSet> {
    let dex = Dex::champions();
    let legal: Vec<&Species> = dex.species.iter().filter(|s| s.legal).collect();
    let plain: Vec<&MoveData> = dex.moves.iter().filter(|m| is_supported(m)).collect();
    let size = min_size + rng.below(7 - min_size);
    let mut team: Vec<PokemonSet> = Vec::new();
    while team.len() < size {
        let species = legal[rng.below(legal.len())];
        if team.iter().any(|s| s.species == species.name) {
            continue;
        }
        let mut moves: Vec<String> = Vec::new();
        for _ in 0..1 + rng.below(4) {
            let m = &plain[rng.below(plain.len())].name;
            if !moves.contains(m) {
                moves.push(m.clone());
            }
        }
        let mut sp = [0u8; 6];
        for _ in 0..rng.below(67) {
            let i = rng.below(6);
            sp[i] = (sp[i] + 1).min(32);
        }
        team.push(PokemonSet {
            species: species.name.clone(),
            item: None,
            ability: "No Ability".into(),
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

#[test]
fn state_matches_showdown_through_team_preview() {
    let mut rng = SplitMix64(0x7ea4);
    let mut jobs = Vec::new();
    let mut engines = Vec::new();
    for i in 0..BATTLES {
        // Doubles needs at least two Pokémon per team (see Battle::new).
        let (format, min_size) = if i % 2 == 0 {
            ("gen9championsvgc2026regmc", 2)
        } else {
            ("gen9championsbssregmc", 1)
        };
        let setup = BattleSetup {
            format: format.into(),
            chance: ChanceMode::Min,
            teams: [
                random_team(&mut rng, min_size),
                random_team(&mut rng, min_size),
            ],
        };
        let battle = Battle::new(&setup).expect("supported setup");
        let mut picks: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            let mut legal = Vec::new();
            battle.legal_choices(player, &mut legal);
            picks[player.index()] = Some(legal[rng.below(legal.len())]);
        }
        let mut after = battle;
        after
            .apply([picks[0].as_ref(), picks[1].as_ref()])
            .expect("legal choices are accepted");
        engines.push([battle, after]);
        jobs.push(poke_lockstep_oracle::Job {
            setup,
            choices: vec![picks],
        });
    }

    let runs = poke_lockstep_oracle::run_batch_cached(&jobs).expect("Showdown runs");
    let mut failures = Vec::new();
    for (i, (run, engine)) in runs.iter().zip(&engines).enumerate() {
        if let Some(error) = &run.error {
            failures.push(format!(
                "battle {i}: Showdown rejected the engine's choice: {error}"
            ));
            continue;
        }
        for (step, battle) in engine.iter().enumerate() {
            if let Some(diff) = first_difference(&battle.dump(), &run.dumps[step], &[]) {
                failures.push(format!(
                    "battle {i} step {step} ({}): {diff}",
                    jobs[i].setup.format
                ));
            }
            if battle.decision() != run.decisions[step] {
                failures.push(format!(
                    "battle {i} step {step}: decision {:?} != Showdown {:?}",
                    battle.decision(),
                    run.decisions[step]
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// engine-all's tests run its own Showdown pin, vendor/showdown-all (scripts/setup-showdown.sh):
/// the oracle picks the pin by the calling file's crate.
#[test]
fn the_oracle_runs_engine_alls_pin() {
    assert_eq!(
        poke_lockstep_oracle::Pin::of_caller(),
        poke_lockstep_oracle::Pin::All
    );
}

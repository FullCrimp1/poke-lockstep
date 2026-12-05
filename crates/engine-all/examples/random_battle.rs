//! Plays one battle in any format engine-all knows, each player picking a random legal choice at
//! every decision, and prints the active Pokémon's HP after every turn and the winner.
//!
//!     cargo run --release -p poke-lockstep --example random_battle -- [format] [seed] [--teams A B] [--job]
//!
//! Where the teams come from:
//! - a random format (gen9randombattle, the default, gen3randombattle, Battle Factory, Challenge
//!   Cup): Showdown's own generator, through the Showdown driver (needs Node and
//!   scripts/setup-showdown.sh);
//! - `--teams A B`: two team files in Showdown's export format, passed through Showdown's
//!   validator for the format (the driver again) so the battle gets the sets Showdown would;
//! - otherwise, a Champions format: two of the sample teams (Showdown's rental sets), no Node.
//!
//! `--job` prints the battle as a job instead (the setup and every choice, the driver's input),
//! for `node tools/showdown-driver/driver.js` and the lockstep example.

use poke_lockstep::battle::Battle;
use poke_lockstep::formats;
use poke_lockstep::teams::{TeamSplit, sample_teams};
use poke_lockstep_api::job::Job;
use poke_lockstep_api::{
    Battle as _, BattleSetup, ChanceMode, Choice, Decision, Player, PokemonSet,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let teams_at = args.iter().position(|a| a == "--teams");
    let plain: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|&(i, a)| !a.starts_with("--") && teams_at.is_none_or(|t| i <= t || i > t + 2))
        .map(|(_, a)| a)
        .collect();
    let format_id = plain
        .iter()
        .find(|a| a.parse::<u64>().is_err())
        .map_or("gen9randombattle", |a| a.as_str());
    let seed = plain
        .iter()
        .find_map(|a| a.parse::<u64>().ok())
        .unwrap_or(1);
    let format = formats::get(format_id).unwrap_or_else(|| {
        eprintln!("FAILED: {format_id} is not a format engine-all plays");
        std::process::exit(2)
    });
    let mut rng = SplitMix64(seed);

    let teams: [Vec<PokemonSet>; 2] = if let Some(t) = teams_at {
        let read = |i: usize| {
            let path = args.get(t + i).expect("--teams A B");
            std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
        };
        let jobs: Vec<poke_lockstep_oracle::ValidateJob> = [read(1), read(2)]
            .into_iter()
            .map(|text| poke_lockstep_oracle::ValidateJob {
                format: format_id.to_string(),
                team: poke_lockstep_oracle::TeamInput::Text(text),
            })
            .collect();
        let validated = poke_lockstep_oracle::validate(&jobs).expect("the Showdown driver runs");
        for (i, v) in validated.iter().enumerate() {
            if let Some(problems) = &v.problems {
                eprintln!(
                    "FAILED: team {} is not legal in {format_id}: {problems:?}",
                    i + 1
                );
                std::process::exit(2);
            }
        }
        [validated[0].team.clone(), validated[1].team.clone()]
    } else if format.random_teams {
        // The generator's own seeds, apart from the battle's.
        let jobs: Vec<poke_lockstep_oracle::RandomTeamJob> = (0..2u16)
            .map(|side| poke_lockstep_oracle::RandomTeamJob {
                format: format_id.to_string(),
                seed: [
                    side,
                    (seed & 0xffff) as u16,
                    (seed >> 16 & 0xffff) as u16,
                    1,
                ],
            })
            .collect();
        let teams = poke_lockstep_oracle::random_teams(&jobs).expect("the Showdown driver runs");
        [teams[0].clone(), teams[1].clone()]
    } else if format.module == "champions" {
        let sample = sample_teams(TeamSplit::All);
        let first = rng.below(sample.len());
        let second = (first + 1 + rng.below(sample.len() - 1)) % sample.len();
        [sample[first].sets.clone(), sample[second].sets.clone()]
    } else {
        eprintln!("FAILED: {format_id} needs teams: --teams A B (Showdown export format)");
        std::process::exit(2)
    };

    let setup = BattleSetup {
        format: format_id.to_string(),
        chance: ChanceMode::Seeded { seed },
        teams,
    };
    let mut battle = Battle::new(&setup).unwrap_or_else(|e| {
        eprintln!("FAILED: {e}");
        std::process::exit(2)
    });
    let mut job = Job {
        setup,
        choices: Vec::new(),
    };
    let mut legal = Vec::new();
    let mut turns = 0;
    while !battle.decision().is_ended() {
        // One choice per player the decision needs (a replacement may need only one).
        let mut pair: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            legal.clear();
            battle.legal_choices(player, &mut legal);
            if !legal.is_empty() {
                pair[player.index()] = Some(legal[rng.below(legal.len())]);
            }
        }
        let turn_ends = battle.decision() == Decision::Turn;
        battle
            .apply([pair[0].as_ref(), pair[1].as_ref()])
            .expect("legal choices are accepted");
        job.choices.push(pair);
        if turn_ends && !flag("--job") {
            turns += 1;
            let dump = battle.dump();
            let side = |s: usize| {
                let side = &dump.sides[s];
                let names: Vec<String> = side
                    .active
                    .iter()
                    .flatten()
                    .map(|i| {
                        format!(
                            "{} {}/{}",
                            side.pokemon[i].species, side.pokemon[i].hp, side.pokemon[i].max_hp
                        )
                    })
                    .collect();
                names.join(", ")
            };
            println!("turn {turns:>2}  p1 {}  |  p2 {}", side(0), side(1));
        }
    }
    if flag("--job") {
        println!("{}", serde_json::to_string(&job).expect("jobs serialize"));
    } else {
        println!(
            "{:?} after {} decisions",
            battle.decision(),
            job.choices.len()
        );
    }
}

/// A small seeded generator for the players' picks (any will do; the battle has its own).
struct SplitMix64(u64);

impl SplitMix64 {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

//! Replays a battle job (`{"setup": ..., "choices": [...]}`, as the oracle takes it) in the engine
//! and prints the decision and state dump after every step. Build with `--features trace-rng` to
//! interleave every random draw, for lining a battle up with Showdown's draws.
//!
//! cargo run -p poke-lockstep-sleek --example replay --features trace-rng -- job.json [steps]

use poke_lockstep_api::{Battle as _, BattleSetup, Choice};
use poke_lockstep_sleek::battle::Battle;
use serde::Deserialize;

#[derive(Deserialize)]
struct Job {
    setup: BattleSetup,
    choices: Vec<[Option<Choice>; 2]>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: replay job.json [steps]");
    let job: Job = serde_json::from_str(&std::fs::read_to_string(path).expect("readable job"))
        .expect("a valid job");
    let steps = args
        .next()
        .map_or(job.choices.len(), |s| s.parse().expect("a step count"));
    let mut battle = Battle::new(&job.setup).expect("supported setup");
    for (step, pair) in job.choices.iter().take(steps).enumerate() {
        eprintln!(
            "--- step {} choices {}",
            step + 1,
            serde_json::to_string(pair).unwrap()
        );
        if let Err(e) = battle.apply([pair[0].as_ref(), pair[1].as_ref()]) {
            eprintln!("rejected: {e:?}");
            return;
        }
        println!(
            "step {} {:?} {}",
            step + 1,
            battle.decision(),
            serde_json::to_string(&battle.dump()).unwrap()
        );
    }
}

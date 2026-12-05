//! Plays one battle between two of the sample teams (Showdown's own Champions rental sets), each
//! player picking a random legal choice at every decision, and prints the active Pokémon's HP
//! after every turn and the winner.
//!
//!     cargo run --release -p poke-lockstep-sleek --example random_battle [-- <seed>] [--singles] [--job]
//!
//! `--job` prints the battle as a job instead (the setup and every choice, the Showdown driver's
//! input): feed it to `node tools/showdown-driver/driver.js` and to the lockstep example, and
//! compare the two outputs with `lockstep --compare`.

use poke_lockstep_api::job::Job;
use poke_lockstep_api::{
    Battle as _, BattleSetup, ChanceMode, Choice, Decision, Player, StateDump,
};
use poke_lockstep_sleek::battle::Battle;
use poke_lockstep_sleek::teams::{TeamSplit, sample_teams};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed = args.iter().find_map(|a| a.parse::<u64>().ok()).unwrap_or(1);
    let flag = |name: &str| args.iter().any(|a| a == name);
    let mut rng = SplitMix64(seed);

    // Two different sample teams, chosen by the seed. Each battle's random numbers come from the
    // seed too: the same seed plays the same battle, here and in Showdown.
    let teams = sample_teams(TeamSplit::All);
    let first = rng.below(teams.len());
    let second = (first + 1 + rng.below(teams.len() - 1)) % teams.len();
    let setup = BattleSetup {
        format: if flag("--singles") {
            poke_lockstep_sleek::BSS_FORMAT
        } else {
            poke_lockstep_sleek::FORMAT
        }
        .to_string(),
        chance: ChanceMode::Seeded { seed },
        teams: [teams[first].sets.clone(), teams[second].sets.clone()],
    };

    let mut battle = Battle::new(&setup).expect("the sample teams are legal");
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
            println!(
                "turn {turns:>2}  p1 {}  |  p2 {}",
                actives(&dump, 0),
                actives(&dump, 1)
            );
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

/// A side's active Pokémon as `species hp/max`, from the state dump.
fn actives(dump: &StateDump, side: usize) -> String {
    let side = &dump.sides[side];
    let names: Vec<String> = side
        .active
        .iter()
        .flatten()
        .map(|index| {
            let p = &side.pokemon[index];
            format!("{} {}/{}", p.species, p.hp, p.max_hp)
        })
        .collect();
    names.join(", ")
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

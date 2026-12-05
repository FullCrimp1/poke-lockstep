//! Clone and branch: a minimal search player, flat Monte Carlo, against a random player.
//!
//! At each decision player 1 tries every legal choice: for each it copies the battle, gives the
//! copy fresh random numbers (`reseed`), lets player 2 answer at random and plays the copy out
//! with random choices, a few times over, and picks the choice that won most often. Player 2
//! always picks at random. A copy is a plain memory copy of the state (no heap), so a search can
//! make millions.
//!
//!     cargo run --release -p poke-lockstep-sleek --example search [-- <battles>] [<playouts a choice>]
//!
//! The search sees everything (both teams, the state, hidden counters): the engine is a perfect
//! information simulator; what a player may know is the search's business.

use std::time::Instant;

use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Choice, Decision, Player};
use poke_lockstep_sleek::battle::Battle;
use poke_lockstep_sleek::teams::{TeamSplit, sample_teams};

fn main() {
    let mut args = std::env::args()
        .skip(1)
        .map(|a| a.parse::<usize>().expect("a number"));
    let battles = args.next().unwrap_or(20);
    let playouts = args.next().unwrap_or(8);
    let teams = sample_teams(TeamSplit::All);
    let mut rng = SplitMix64(7);
    let (mut won, mut drawn, mut copies) = (0, 0, 0u64);
    let start = Instant::now();
    for game in 0..battles {
        let first = rng.below(teams.len());
        let second = (first + 1 + rng.below(teams.len() - 1)) % teams.len();
        let setup = BattleSetup {
            format: poke_lockstep_sleek::FORMAT.to_string(),
            chance: ChanceMode::Seeded { seed: game as u64 },
            teams: [teams[first].sets.clone(), teams[second].sets.clone()],
        };
        let mut battle = Battle::new(&setup).expect("the sample teams are legal");
        while !battle.decision().is_ended() {
            let ours = best_choice(&battle, playouts, &mut rng, &mut copies);
            let theirs = random_choice(&battle, Player::P2, &mut rng);
            battle.apply_legal([ours.as_ref(), theirs.as_ref()]);
        }
        match battle.decision() {
            Decision::Ended {
                winner: Some(Player::P1),
            } => won += 1,
            Decision::Ended { winner: None } => drawn += 1,
            _ => {}
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "flat Monte Carlo ({playouts} playouts a choice) against random: won {won}, drew {drawn}, \
         lost {} of {battles}; {copies} copies played out in {seconds:.1} s ({:.0} a second)",
        battles - won - drawn,
        copies as f64 / seconds
    );
}

/// Player 1's choice with the most playouts won, or `None` when player 1 is not asked.
fn best_choice(
    battle: &Battle,
    playouts: usize,
    rng: &mut SplitMix64,
    copies: &mut u64,
) -> Option<Choice> {
    let mut candidates = Vec::new();
    battle.legal_choices(Player::P1, &mut candidates);
    if candidates.len() <= 1 {
        return candidates.pop();
    }
    let mut best = (0, candidates[0]);
    for &choice in &candidates {
        let mut wins = 0;
        for _ in 0..playouts {
            // The branch: a copy of the state with its own future.
            let mut copy = *battle;
            copy.reseed(rng.next());
            let theirs = random_choice(&copy, Player::P2, rng);
            copy.apply_legal([Some(&choice), theirs.as_ref()]);
            if playout(copy, rng) == Some(Player::P1) {
                wins += 1;
            }
            *copies += 1;
        }
        if wins > best.0 {
            best = (wins, choice);
        }
    }
    Some(best.1)
}

/// Plays a copy to the end with random choices; the winner, `None` for a draw.
fn playout(mut battle: Battle, rng: &mut SplitMix64) -> Option<Player> {
    loop {
        if let Decision::Ended { winner } = battle.decision() {
            return winner;
        }
        let picks = [
            random_choice(&battle, Player::P1, rng),
            random_choice(&battle, Player::P2, rng),
        ];
        battle.apply_legal([picks[0].as_ref(), picks[1].as_ref()]);
    }
}

fn random_choice(battle: &Battle, player: Player, rng: &mut SplitMix64) -> Option<Choice> {
    let mut legal = Vec::new();
    battle.legal_choices(player, &mut legal);
    (!legal.is_empty()).then(|| legal[rng.below(legal.len())])
}

/// A small seeded generator for the players' picks and the copies' seeds.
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

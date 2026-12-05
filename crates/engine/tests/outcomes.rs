//! `Battle::outcomes` against seeded play: on random doubles battles, the listed
//! outcomes of a turn carry probabilities summing to 1, every seeded result of the same choices
//! is one of them, and seeded frequencies match the listed probabilities. 15 games on every
//! commit; `OUTCOMES_GAMES=60` (or more) after a change to the engine's draws.

mod common;

use common::{SplitMix64, VGC, random_setup};
use poke_lockstep_api::{Battle as _, ChanceMode, Choice, Player};
use poke_lockstep_sleek::battle::Battle;

/// Replays allowed per listing; turns with more branches than this are skipped.
const LIMIT: usize = 4000;

/// One game's turns: (listed, over the limit, frequency checks).
fn check_game(game: u64) -> (usize, usize, usize) {
    let mut listed = 0;
    let mut skipped = 0;
    let mut frequency_checks = 0;
    let mut rng = SplitMix64(0x00c7_c0e5 ^ game);
    let setup = random_setup(&mut rng, VGC, ChanceMode::Seeded { seed: game + 1 });
    let mut battle = Battle::new(&setup).expect("a supported setup");
    let mut legal = Vec::new();
    for _ in 0..30 {
        if battle.decision().is_ended() {
            break;
        }
        let picks: [Option<Choice>; 2] = Player::BOTH.map(|p| {
            legal.clear();
            battle.legal_choices(p, &mut legal);
            (!legal.is_empty()).then(|| legal[rng.below(legal.len())])
        });
        let choices = [picks[0].as_ref(), picks[1].as_ref()];
        match battle.outcomes(choices, LIMIT) {
            None => skipped += 1,
            Some(outcomes) => {
                listed += 1;
                let total: f64 = outcomes.iter().map(|(p, _)| p).sum();
                assert!((total - 1.0).abs() < 1e-9, "probabilities sum to {total}");
                // Seeded play lands on a listed outcome, as often as listed.
                let seeds = if outcomes.len() <= 8 { 2000 } else { 40 };
                let mut counts = vec![0u32; outcomes.len()];
                for seed in 0..seeds {
                    let mut played = battle;
                    played.reseed(seed * 0x9e37_79b9 + game);
                    played.apply_legal(choices);
                    played.rng = battle.rng;
                    let i = outcomes
                        .iter()
                        .position(|(_, b)| *b == played)
                        .unwrap_or_else(|| {
                            panic!("game {game}: a seeded result is not a listed outcome")
                        });
                    counts[i] += 1;
                }
                if seeds == 2000 {
                    frequency_checks += 1;
                    for ((p, _), &c) in outcomes.iter().zip(&counts) {
                        let f = f64::from(c) / seeds as f64;
                        // About four standard deviations of a frequency over 2000 draws.
                        let tolerance =
                            4.0 * (p * (1.0 - p)).max(0.0).sqrt() / (seeds as f64).sqrt() + 0.002;
                        assert!(
                            (f - p).abs() <= tolerance,
                            "game {game}: listed {p:.4}, seeded {f:.4}"
                        );
                    }
                }
            }
        }
        // Move on by one seeded turn.
        battle.apply_legal(choices);
    }
    (listed, skipped, frequency_checks)
}

#[test]
fn outcomes_cover_seeded_play_with_the_right_probabilities() {
    let games: u64 = std::env::var("OUTCOMES_GAMES")
        .ok()
        .and_then(|g| g.parse().ok())
        .unwrap_or(15);
    // Each game depends only on its number, so they run in parallel.
    let results: Vec<(usize, usize, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..games)
            .map(|game| scope.spawn(move || check_game(game)))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let (listed, skipped, frequency_checks) = results
        .iter()
        .fold((0, 0, 0), |a, r| (a.0 + r.0, a.1 + r.1, a.2 + r.2));
    eprintln!(
        "{listed} turns listed, {skipped} over the limit, {frequency_checks} frequency checks"
    );
    assert!(listed as u64 >= 3 * games, "only {listed} turns listed");
    assert!(
        frequency_checks as u64 >= games,
        "only {frequency_checks} frequency checks"
    );
}

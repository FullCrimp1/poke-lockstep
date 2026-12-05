//! `Battle::forget` against play: on random doubles battles, a position and the same
//! position with its unread records cleared offer the same choices and, under the same choices
//! and draws, stay the same position (cleared alike) turn after turn for as many turns as PP
//! was cleared for, and end the same way. 40 games on every commit; `FORGET_GAMES=2000` (or
//! more) after a change to what the engine remembers or to what reads it.

mod common;

use common::{SplitMix64, VGC, random_setup};
use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Choice, Decision, Player};
use poke_lockstep_sleek::battle::Battle;

/// Turns each fork is followed for.
const TURNS: u32 = 3;

/// Where two battles' printed states first differ.
fn difference(a: &Battle, b: &Battle) -> String {
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    let lines: Vec<(&str, &str)> = a.lines().zip(b.lines()).collect();
    match lines.iter().position(|(x, y)| x != y) {
        Some(i) => {
            let from = (0..i)
                .rev()
                .filter(|&j| lines[j].0.ends_with('{') || lines[j].0.ends_with('['))
                .take(3)
                .map(|j| lines[j].0.trim())
                .collect::<Vec<_>>();
            format!(
                "{:?}: {} against {}",
                from,
                lines[i].0.trim(),
                lines[i].1.trim()
            )
        }
        None => "a different shape".into(),
    }
}

/// With `FORGET_DEBUG` set, a failing game's teams and every line the two battles differ in.
fn explain(game: u64, setup: &BattleSetup, plain: &Battle, forgot: &Battle) {
    if std::env::var("FORGET_DEBUG").is_err() {
        return;
    }
    for set in setup.teams.iter().flatten() {
        eprintln!(
            "  game {game}: {} / {} / {} / {:?}",
            set.species,
            set.ability,
            set.item.clone().unwrap_or_default(),
            set.moves
        );
    }
    let (x, y) = (format!("{plain:#?}"), format!("{forgot:#?}"));
    for (l, r) in x.lines().zip(y.lines()).filter(|(l, r)| l != r) {
        eprintln!("  game {game}: {} | {}", l.trim(), r.trim());
    }
}

/// One game's forks followed, and how many of them a clearing changed something in.
fn check_game(game: u64) -> (usize, usize) {
    let mut rng = SplitMix64(0x00f0_26e7 ^ game);
    let setup = random_setup(&mut rng, VGC, ChanceMode::Seeded { seed: game + 1 });
    let mut battle = Battle::new(&setup).expect("a supported setup");
    let mut legal = Vec::new();
    let mut other = Vec::new();
    let (mut forks, mut cleared) = (0, 0);
    for _ in 0..40 {
        if battle.decision().is_ended() {
            break;
        }
        if battle.decision() == Decision::Turn {
            let (mut plain, mut forgot) = (battle, battle);
            forgot.forget(TURNS);
            forks += 1;
            cleared += usize::from(forgot != plain);
            let mut fork = SplitMix64(rng.next());
            let mut left = TURNS;
            for _ in 0..40 {
                assert_eq!(
                    plain.decision(),
                    forgot.decision(),
                    "game {game}: the decisions differ"
                );
                if plain.decision().is_ended() {
                    break;
                }
                if plain.decision() == Decision::Turn {
                    let (mut a, mut b) = (plain, forgot);
                    a.forget(left);
                    b.forget(left);
                    if a != b {
                        explain(game, &setup, &plain, &forgot);
                    }
                    assert!(
                        a == b,
                        "game {game}, turn {}, {left} turns left: {}",
                        plain.turn,
                        difference(&a, &b)
                    );
                    if left == 0 {
                        break;
                    }
                    left -= 1;
                }
                let picks: [Option<Choice>; 2] = Player::BOTH.map(|p| {
                    legal.clear();
                    other.clear();
                    plain.legal_choices(p, &mut legal);
                    forgot.legal_choices(p, &mut other);
                    if legal != other {
                        explain(game, &setup, &plain, &forgot);
                    }
                    assert!(
                        legal == other,
                        "game {game}, turn {}: the choices differ",
                        plain.turn
                    );
                    (!legal.is_empty()).then(|| legal[fork.below(legal.len())])
                });
                let choices = [picks[0].as_ref(), picks[1].as_ref()];
                plain.apply_legal(choices);
                forgot.apply_legal(choices);
            }
        }
        let picks: [Option<Choice>; 2] = Player::BOTH.map(|p| {
            legal.clear();
            battle.legal_choices(p, &mut legal);
            (!legal.is_empty()).then(|| legal[rng.below(legal.len())])
        });
        battle.apply_legal([picks[0].as_ref(), picks[1].as_ref()]);
    }
    (forks, cleared)
}

#[test]
fn a_position_with_its_unread_records_cleared_plays_the_same() {
    let games: u64 = std::env::var("FORGET_GAMES")
        .ok()
        .and_then(|g| g.parse().ok())
        .unwrap_or(40);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()) as u64;
    let results: Vec<(usize, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                scope.spawn(move || {
                    (t..games)
                        .step_by(threads as usize)
                        .map(check_game)
                        .fold((0, 0), |a, r| (a.0 + r.0, a.1 + r.1))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let (forks, cleared) = results.iter().fold((0, 0), |a, r| (a.0 + r.0, a.1 + r.1));
    eprintln!("{forks} forks followed, {cleared} with something cleared");
    assert!(forks as u64 >= 3 * games, "only {forks} forks");
    assert!(
        cleared * 2 >= forks,
        "only {cleared} of {forks} forks cleared anything"
    );
}

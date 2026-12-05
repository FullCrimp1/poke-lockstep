//! Engine-only fingerprint for refactors that must not change behaviour: plays many random
//! battles (the same generator as battles_vs_showdown, random legal choices) in each format and
//! chance mode, and hashes every state dump and decision. Showdown is not needed, so it covers far
//! more battles than a sweep in the same time.
//!
//!     cargo test --profile fast -p poke-lockstep --test fingerprint -- --ignored --nocapture
//!
//! Run it before and after the change; the printed hashes must be equal. `FINGERPRINT_BATTLES`
//! sets the battles per case (default 10000). The default cases are Champions only;
//! `FINGERPRINT_WIDE=1` adds one singles format a gen and the doubles custom games from gen 3,
//! in Min, Max and seeded (their own hash, `wide`, printed after the default one).

mod common;

use std::hash::{DefaultHasher, Hash, Hasher};

use common::{BSS, SplitMix64, VGC, random_setup};
use poke_lockstep::battle::Battle;
use poke_lockstep_api::{Battle as _, ChanceMode, Choice, Player};

const MAX_DECISIONS: usize = 400;

fn hash_battle(hasher: &mut DefaultHasher, setup: poke_lockstep_api::BattleSetup, seed: u64) {
    let mut rng = SplitMix64(seed ^ 0x0c40_1ce5);
    let mut battle = Battle::new(&setup).expect("supported setup");
    let mut legal = Vec::new();
    for _ in 0..MAX_DECISIONS {
        serde_json::to_string(&battle.dump())
            .expect("dumps serialize")
            .hash(hasher);
        format!("{:?}", battle.decision()).hash(hasher);
        if battle.decision().is_ended() {
            break;
        }
        let mut picks: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            legal.clear();
            battle.legal_choices(player, &mut legal);
            format!("{legal:?}").hash(hasher);
            if !legal.is_empty() {
                picks[player.index()] = Some(legal[rng.below(legal.len())]);
            }
        }
        battle
            .apply([picks[0].as_ref(), picks[1].as_ref()])
            .expect("legal choices are accepted");
    }
}

#[test]
#[ignore = "run by hand around a refactor"]
fn fingerprint() {
    let battles: u64 = std::env::var("FINGERPRINT_BATTLES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10_000);
    let mut all = DefaultHasher::new();
    let cases = [
        (VGC, ChanceMode::Min, 10_000u64),
        (VGC, ChanceMode::Max, 20_000),
        (BSS, ChanceMode::Min, 30_000),
        (BSS, ChanceMode::Max, 40_000),
        (VGC, ChanceMode::Seeded { seed: 0 }, 50_000),
        (BSS, ChanceMode::Seeded { seed: 0 }, 60_000),
    ];
    let wide_formats = [
        "gen1ou",
        "gen2ou",
        "gen3ou",
        "gen4ou",
        "gen5ou",
        "gen6ou",
        "gen7ou",
        "gen8ou",
        "gen9ou",
        "gen3doublescustomgame",
        "gen4doublescustomgame",
        "gen5doublescustomgame",
        "gen6doublescustomgame",
        "gen7doublescustomgame",
        "gen8doublescustomgame",
        "gen9doublescustomgame",
    ];
    let wide: Vec<(&str, ChanceMode, u64)> = if std::env::var("FINGERPRINT_WIDE").is_ok() {
        wide_formats
            .iter()
            .enumerate()
            .flat_map(|(n, &format)| {
                let base = 100_000 + 30_000 * n as u64;
                [
                    (format, ChanceMode::Min, base),
                    (format, ChanceMode::Max, base + 10_000),
                    (format, ChanceMode::Seeded { seed: 0 }, base + 20_000),
                ]
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut wide_hash = DefaultHasher::new();
    for (n, &(format, chance, base)) in cases.iter().chain(&wide).enumerate() {
        let is_wide = n >= cases.len();
        let mut hasher = DefaultHasher::new();
        for i in 0..battles {
            let seed = base + 1_000_000 + i;
            let chance = match chance {
                ChanceMode::Seeded { .. } => ChanceMode::Seeded {
                    seed: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 11,
                },
                forced => forced,
            };
            hash_battle(
                &mut hasher,
                random_setup(&mut SplitMix64(seed), format, chance),
                seed,
            );
        }
        let hash = hasher.finish();
        eprintln!("{format} {chance:?}: {hash:016x}");
        if is_wide {
            hash.hash(&mut wide_hash);
        } else {
            hash.hash(&mut all);
        }
        if n + 1 == cases.len() {
            eprintln!(
                "fingerprint {:016x} ({battles} battles per case)",
                all.finish()
            );
        }
    }
    if !wide.is_empty() {
        eprintln!(
            "wide {:016x} ({battles} battles per case, {} cases)",
            wide_hash.finish(),
            wide.len()
        );
    }
}

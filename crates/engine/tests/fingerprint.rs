//! Engine-only fingerprint for refactors that must not change behaviour: plays many random
//! battles (the same generator as battles_vs_showdown, random legal choices) in each format and
//! chance mode, and hashes every state dump and decision. Showdown is not needed, so it covers far
//! more battles than a sweep in the same time.
//!
//!     cargo test --profile fast -p poke-lockstep-sleek --test fingerprint -- --ignored --nocapture
//!
//! Run it before and after the change; the printed hashes must be equal. `FINGERPRINT_BATTLES`
//! sets the battles per case (default 10000).

mod common;

use std::hash::{DefaultHasher, Hash, Hasher};

use common::{BSS, SplitMix64, VGC, random_setup};
use poke_lockstep_api::{Battle as _, ChanceMode, Choice, Player};
use poke_lockstep_sleek::battle::Battle;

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
    for (format, chance, base) in [
        (VGC, ChanceMode::Min, 10_000u64),
        (VGC, ChanceMode::Max, 20_000),
        (BSS, ChanceMode::Min, 30_000),
        (BSS, ChanceMode::Max, 40_000),
        (VGC, ChanceMode::Seeded { seed: 0 }, 50_000),
        (BSS, ChanceMode::Seeded { seed: 0 }, 60_000),
    ] {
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
        hash.hash(&mut all);
    }
    eprintln!(
        "fingerprint {:016x} ({battles} battles per case)",
        all.finish()
    );
}

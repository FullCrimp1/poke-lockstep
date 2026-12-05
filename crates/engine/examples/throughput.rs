//! Measures how fast the engine plays random doubles battles and copies states, and the heap
//! its data takes at load.
//!
//!     cargo run --release -p poke-lockstep-sleek --example throughput
//!
//! Two fixed workloads are counted: "plain" battles (no items or abilities, plain damaging moves
//! only: the engine's core loop) and "full" battles (the scenario tests' random teams: supported
//! moves, items, abilities and Mega Stones, as a user's battles are). `PROF_SAMPLES=<file>` samples
//! the full workload for scripts/profile.py (every 4999 instructions; build with
//! CARGO_PROFILE_RELEASE_DEBUG=line-tables-only).
//!
//! Wall-clock numbers depend on machine load; compare runs on the same machine. The random
//! battles' instructions per turn (hardware counters, the `counters` module) barely
//! move with load: they compare two builds on a busy machine.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Counts heap allocations, to see how many a turn makes, and the bytes live.
struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        let live = LIVE.fetch_add(layout.size() as u64, Ordering::Relaxed) + layout.size() as u64;
        PEAK.fetch_max(live, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        if new_size >= layout.size() {
            let grow = (new_size - layout.size()) as u64;
            let live = LIVE.fetch_add(grow, Ordering::Relaxed) + grow;
            PEAK.fetch_max(live, Ordering::Relaxed);
        } else {
            LIVE.fetch_sub((layout.size() - new_size) as u64, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[path = "../tests/common/mod.rs"]
mod common;
#[path = "common/counters.rs"]
mod counters;
#[path = "common/sampler.rs"]
#[allow(dead_code)]
mod sampler;

use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Choice, Player, PokemonSet, Stats};
use poke_lockstep_sleek::battle::Battle;
use poke_lockstep_sleek::dex::{Dex, MoveData, Species};
use poke_lockstep_sleek::support::is_plain_damaging;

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

fn team(rng: &mut SplitMix64) -> Vec<PokemonSet> {
    let dex = Dex::get();
    let legal: Vec<&Species> = dex.species.iter().filter(|s| s.legal).collect();
    let plain: Vec<&MoveData> = dex.moves.iter().filter(|m| is_plain_damaging(m)).collect();
    (0..6)
        .map(|_| PokemonSet {
            species: legal[rng.below(legal.len())].name.clone(),
            item: None,
            ability: "No Ability".into(),
            moves: (0..4)
                .map(|_| plain[rng.below(plain.len())].name.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            nature: "Hardy".into(),
            stat_points: Stats::default(),
            level: 50,
            gender: None,
            extra: Default::default(),
        })
        .collect()
}

/// Plays `battles` battles from `setups` (in turn) with random choices from `seed`, counted:
/// prints instructions, cycles and heap allocations a turn.
fn counted(label: &str, setups: &[BattleSetup], battles: usize, seed: u64, sample: bool) {
    let mut rng = SplitMix64(seed);
    let mut legal = Vec::new();
    let profile = std::env::var("PROF_SAMPLES").ok().filter(|_| sample);
    let sampler = profile.as_ref().and_then(|_| sampler::Sampler::start(4999));
    let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
    let counters = counters::Counters::start();
    let mut turns = 0u64;
    for i in 0..battles {
        let mut battle = Battle::new(&setups[i % setups.len()]).unwrap();
        while !battle.decision().is_ended() {
            turns += u64::from(battle.decision() == poke_lockstep_api::Decision::Turn);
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
                .unwrap();
        }
    }
    let counts = counters.map(|c| c.stop());
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - allocations_before;
    if let (Some(sampler), Some(path)) = (sampler, profile) {
        sampler.stop(&path);
    }
    if let Some(c) = counts {
        println!(
            "  per turn ({label}, {battles} fixed battles, {turns} turns): {:.0} instructions, {:.0} cycles, {:.1} heap allocations",
            c.instructions as f64 / turns as f64,
            c.cycles as f64 / turns as f64,
            allocations as f64 / turns as f64,
        );
    }
}

fn main() {
    // The dex, read and indexed once (Dex::get), before anything else allocates.
    let (live_before, allocations_before) = (
        LIVE.load(Ordering::Relaxed),
        ALLOCATIONS.load(Ordering::Relaxed),
    );
    let start = Instant::now();
    black_box(Dex::get());
    println!(
        "dex at load: {:.1} ms, {} heap bytes live in {} allocations (peak {} bytes)",
        start.elapsed().as_secs_f64() * 1000.0,
        LIVE.load(Ordering::Relaxed) - live_before,
        ALLOCATIONS.load(Ordering::Relaxed) - allocations_before,
        PEAK.load(Ordering::Relaxed) - live_before,
    );

    let mut rng = SplitMix64(1);
    let setups: Vec<BattleSetup> = (0..64)
        .map(|i| BattleSetup {
            format: poke_lockstep_sleek::FORMAT.into(),
            chance: ChanceMode::Seeded { seed: i },
            teams: [team(&mut rng), team(&mut rng)],
        })
        .collect();

    // Setting up a battle from its sets.
    let start = Instant::now();
    let setup_runs = 2000;
    for i in 0..setup_runs {
        black_box(Battle::new(&setups[i % setups.len()]).unwrap());
    }
    let seconds = start.elapsed().as_secs_f64();
    println!("setups per second: {:.0}", setup_runs as f64 / seconds);
    let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
    let mut legal = Vec::new();
    for setup in &setups {
        let battle = Battle::new(setup).unwrap();
        black_box(&battle);
    }
    let after_new = ALLOCATIONS.load(Ordering::Relaxed);
    for setup in &setups {
        legal.clear();
        Battle::new(setup)
            .unwrap()
            .legal_choices(Player::P1, &mut legal);
    }
    println!(
        "  heap allocations per setup: {:.1}; team preview's choices for one player: {:.1}",
        (after_new - allocations_before) as f64 / setups.len() as f64,
        (ALLOCATIONS.load(Ordering::Relaxed) - after_new) as f64 / setups.len() as f64
            - (after_new - allocations_before) as f64 / setups.len() as f64,
    );

    let mut turns = 0u64;
    let mut decisions = 0u64;
    let mut legal = Vec::new();
    let mut setup_time = 0.0;
    let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
    let start = Instant::now();
    let mut battles = 0;
    while start.elapsed().as_secs_f64() < 3.0 {
        let setup_start = Instant::now();
        let mut battle = Battle::new(&setups[battles % setups.len()]).unwrap();
        setup_time += setup_start.elapsed().as_secs_f64();
        battles += 1;
        while !battle.decision().is_ended() {
            let is_turn = battle.decision() == poke_lockstep_api::Decision::Turn;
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
                .unwrap();
            decisions += 1;
            turns += u64::from(is_turn);
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - allocations_before;
    println!("random battles: {battles} in {seconds:.2}s ({setup_time:.2}s of it setting up)");
    println!("  turns per second:     {:.0}", turns as f64 / seconds);
    println!(
        "  turns per second, setups aside: {:.0}",
        turns as f64 / (seconds - setup_time)
    );
    println!("  decisions per second: {:.0}", decisions as f64 / seconds);
    println!(
        "  heap allocations per turn: {:.1}",
        allocations as f64 / turns as f64
    );

    // The same battles every run, counted: instructions and cycles per turn.
    counted("plain", &setups, 2000, 2, false);
    let mut team_rng = common::SplitMix64(3);
    let full: Vec<BattleSetup> = (0..64)
        .map(|i| {
            common::random_setup(
                &mut team_rng,
                poke_lockstep_sleek::FORMAT,
                ChanceMode::Seeded { seed: i },
            )
        })
        .collect();
    counted("full", &full, 2000, 4, true);

    let battle = Battle::new(&setups[0]).unwrap();
    let copies = 10_000_000u64;
    let start = Instant::now();
    for _ in 0..copies {
        black_box(*black_box(&battle));
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "state copies per second: {:.0} ({} bytes each)",
        copies as f64 / seconds,
        std::mem::size_of::<Battle>()
    );
    // Every distinct pair of teams is interned once for the life of the process (copies of a
    // battle share it): what a program that sets up many different teams keeps.
    println!(
        "team sheets: {} bytes kept per distinct pair of teams",
        std::mem::size_of::<poke_lockstep_sleek::battle::TeamSheet>()
    );
}

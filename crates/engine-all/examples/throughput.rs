//! Measures how fast engine-all plays random battles in one format of each family, what loading a
//! mod's dex costs, and how big a state is.
//!
//!     cargo run --release -p poke-lockstep --example throughput [-- <format> ...]
//!
//! Each format plays a fixed workload: `THROUGHPUT_BATTLES` battles (default 1,000) of the
//! scenario tests' random teams (tests/common: supported moves, items, abilities and gimmicks from
//! the format's mod; outside Champions random EVs, IVs and levels), random legal choices from a
//! fixed seed. In gen9randombattle the teams come from that generator too, not Showdown's random
//! sets (those need the driver). Counted per format: instructions, cycles and heap allocations a
//! turn, setups a second and allocations a setup, and turns a second.
//! `PROF_SAMPLES=<file>` samples the workloads for scripts/profile.py (every 4999 instructions;
//! build with CARGO_PROFILE_RELEASE_DEBUG=line-tables-only), one file per format
//! (`<file>.<format>`), or only `PROF_FORMAT`'s into `<file>`.
//!
//! Wall-clock numbers depend on machine load; compare runs on the same machine. Instructions a
//! turn (hardware counters, see counters.rs) barely move with load: they
//! compare two builds on a busy machine.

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

use poke_lockstep::battle::Battle;
use poke_lockstep::dex::Dex;
use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Choice, Player};

/// One format of each family: random singles (gen 9's whole dex), a doubles custom game, an old
/// gen with items and abilities, gen 1, and Champions VGC.
const FORMATS: [&str; 5] = [
    "gen9randombattle",
    "gen9doublescustomgame",
    "gen4ou",
    "gen1ou",
    "gen9championsvgc2026regmc",
];

/// The dex a format's random teams come from (as tests/common's random_setup picks it).
fn dex_of(format: &str) -> &'static Dex {
    let entry = poke_lockstep::formats::get(format).expect("an in-scope format");
    if entry.module == "champions" && !common::CHAMPIONS_BEYOND_REG_MC.contains(&format) {
        Dex::champions()
    } else {
        Dex::for_mod(&entry.module).expect("a mod with data")
    }
}

/// Loads `format`'s dex (if not loaded yet) and prints the time and heap it took.
fn load(format: &str) {
    let (live, allocations) = (
        LIVE.load(Ordering::Relaxed),
        ALLOCATIONS.load(Ordering::Relaxed),
    );
    PEAK.store(live, Ordering::Relaxed);
    let start = Instant::now();
    let dex = black_box(dex_of(format));
    println!(
        "  dex at load ({}): {:.1} ms, {:.1} MB live in {} allocations (peak {:.1} MB above)",
        dex.meta.format_id,
        start.elapsed().as_secs_f64() * 1000.0,
        (LIVE.load(Ordering::Relaxed) - live) as f64 / 1e6,
        ALLOCATIONS.load(Ordering::Relaxed) - allocations,
        (PEAK.load(Ordering::Relaxed) - live) as f64 / 1e6,
    );
}

/// Plays `battles` battles from `setups` (in turn) with random choices from `seed`, counted:
/// prints instructions, cycles and heap allocations a turn, and turns a second.
fn counted(format: &str, setups: &[BattleSetup], battles: usize, seed: u64) {
    let mut rng = common::SplitMix64(seed);
    let mut legal = Vec::new();
    let only = std::env::var("PROF_FORMAT").ok();
    let profile = std::env::var("PROF_SAMPLES")
        .ok()
        .filter(|_| only.as_deref().is_none_or(|f| f == format));
    let sampler = profile.as_ref().and_then(|_| sampler::Sampler::start(4999));
    let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
    let counters = counters::Counters::start();
    let start = Instant::now();
    let mut turns = 0u64;
    let mut decisions = 0u64;
    for i in 0..battles {
        let mut battle = Battle::new(&setups[i % setups.len()]).unwrap();
        while !battle.decision().is_ended() {
            turns += u64::from(battle.decision() == poke_lockstep_api::Decision::Turn);
            decisions += 1;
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
    let seconds = start.elapsed().as_secs_f64();
    let counts = counters.map(|c| c.stop());
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - allocations_before;
    if let (Some(sampler), Some(path)) = (sampler, profile) {
        let path = if only.is_some() {
            path
        } else {
            format!("{path}.{format}")
        };
        sampler.stop(&path);
    }
    println!(
        "  play ({battles} fixed battles, {turns} turns, {decisions} decisions): {:.0} turns a second, {:.1} heap allocations a turn",
        turns as f64 / seconds,
        allocations as f64 / turns as f64,
    );
    if let Some(c) = counts {
        println!(
            "  per turn ({format}): {:.0} instructions, {:.0} cycles",
            c.instructions as f64 / turns as f64,
            c.cycles as f64 / turns as f64,
        );
    }
}

fn main() {
    let battles: usize = std::env::var("THROUGHPUT_BATTLES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1000);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let formats: Vec<&str> = if args.is_empty() {
        FORMATS.to_vec()
    } else {
        args.iter().map(String::as_str).collect()
    };
    for (n, format) in formats.iter().enumerate() {
        println!("{format}:");
        load(format);
        let mut team_rng = common::SplitMix64(3 + n as u64);
        let setups: Vec<BattleSetup> = (0..64)
            .map(|i| common::random_setup(&mut team_rng, format, ChanceMode::Seeded { seed: i }))
            .collect();
        // Setting up a battle from its sets (the first round interns the team sheets).
        for setup in &setups {
            black_box(Battle::new(setup).unwrap());
        }
        let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
        let start = Instant::now();
        let setup_runs = 2000;
        for i in 0..setup_runs {
            black_box(Battle::new(&setups[i % setups.len()]).unwrap());
        }
        let seconds = start.elapsed().as_secs_f64();
        println!(
            "  setups: {:.0} a second, {:.1} heap allocations each",
            setup_runs as f64 / seconds,
            (ALLOCATIONS.load(Ordering::Relaxed) - allocations_before) as f64 / setup_runs as f64,
        );
        counted(format, &setups, battles, 4 + n as u64);
    }

    let setup = common::random_setup(
        &mut common::SplitMix64(1),
        "gen9championsvgc2026regmc",
        ChanceMode::Seeded { seed: 0 },
    );
    let battle = Battle::new(&setup).unwrap();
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
    println!(
        "team sheets: {} bytes kept per distinct pair of teams",
        std::mem::size_of::<poke_lockstep::battle::TeamSheet>()
    );
}

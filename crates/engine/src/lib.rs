//! A Pokémon battle engine for Pokémon Champions, exact against Pokémon Showdown and built for
//! search speed ("sleek"): VGC doubles and Battle Stadium Singles in one regulation, the one
//! `data/regulation.json` names ([`REGULATION`], [`FORMAT`], [`BSS_FORMAT`]).
//!
//! Exact means that for the same setup and the same choices it draws the same random numbers as
//! the pinned Showdown, for the same purposes and in the same order, so every state dump after
//! every decision equals Showdown's, field by field. The comparison tests and sweeps check that.
//!
//! [`battle::Battle`] implements the engine-neutral [`poke_lockstep_api::Battle`] trait: create it from a
//! [`poke_lockstep_api::BattleSetup`], ask [`decision`](poke_lockstep_api::Battle::decision) what it waits for,
//! list [`legal_choices`](poke_lockstep_api::Battle::legal_choices), [`apply`](poke_lockstep_api::Battle::apply)
//! one choice per player, read the state with [`dump`](poke_lockstep_api::Battle::dump). The state is a
//! plain `Copy` value of under 1 KB: a copy for a search branch is a memory copy, no heap.
//!
//! ```
//! use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Player};
//! use poke_lockstep_sleek::battle::Battle;
//! use poke_lockstep_sleek::teams::{TeamSplit, sample_teams};
//!
//! let teams = sample_teams(TeamSplit::Dev);
//! let setup = BattleSetup {
//!     format: poke_lockstep_sleek::FORMAT.to_string(),
//!     chance: ChanceMode::Seeded { seed: 1 },
//!     teams: [teams[0].sets.clone(), teams[1].sets.clone()],
//! };
//! let mut battle = Battle::new(&setup).unwrap();
//! let mut legal = Vec::new();
//! while !battle.decision().is_ended() {
//!     // Each player takes its first legal choice; a player not asked gets `None`.
//!     let mut pick = |player| {
//!         legal.clear();
//!         battle.legal_choices(player, &mut legal);
//!         legal.first().copied()
//!     };
//!     let choices = [pick(Player::P1), pick(Player::P2)];
//!     let branch = battle; // a copy: search would play this one differently
//!     battle.apply([choices[0].as_ref(), choices[1].as_ref()]).unwrap();
//!     assert_ne!(branch.dump(), battle.dump());
//! }
//! ```
//!
//! Team sheets are interned: each distinct pair of teams a battle starts with is kept for the
//! life of the process (about 600 bytes a pair), which keeps the state `Copy`. A program that
//! starts battles between millions of distinct random teams holds that much memory.
//!
//! The examples (`random_battle`, `search`, `lockstep`, `throughput`, `replay`) show the rest.

/// The regulation sleek plays (`regmd` for Reg M-D), set in `data/regulation.json` and read at
/// build time by `build.rs`. To switch regulation, edit that file.
pub const REGULATION: &str = env!("ENGINE_REGULATION");
/// The doubles (VGC) format id, `gen9championsvgc2026regmd` for Reg M-D. Showdown's best-of-three
/// and open sheet ladders add a suffix (`bo3`, `ots`, `otsrandom`).
pub const FORMAT: &str = env!("ENGINE_FORMAT");
/// The singles (Battle Stadium Singles) format id, `gen9championsbssregmd` for Reg M-D.
pub const BSS_FORMAT: &str = env!("ENGINE_BSS_FORMAT");
/// The legal pool exported from Showdown, relative to the crate's folder (`dex.rs` includes it).
pub const POOL_PATH: &str = concat!("data/", env!("ENGINE_FORMAT"), ".json");
/// The pool's learnsets, relative to the crate's folder.
pub const LEARNSETS_PATH: &str = concat!("data/", env!("ENGINE_FORMAT"), ".learnsets.json");

pub mod battle;
pub mod calc;
pub mod dex;
pub mod rng;
pub mod support;
pub mod teams;
pub mod turn;
pub mod types;

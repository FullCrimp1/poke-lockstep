//! A Pokémon battle engine exact against Pokémon Showdown in every normal format, gens 1 to 9:
//! each generation's singles and doubles tiers, the past VGCs, National Dex, the random formats
//! (Random Battle, Factory, Challenge Cup), the custom games and every Champions format. The list
//! is [`formats::all`], exported from the pinned Showdown's config/formats.ts; Hackmons, other
//! metagames, CAP, triples and free-for-all are out.
//!
//! The repository's docs and comments call this engine "engine-all", and the Champions-only one
//! (`poke-lockstep-sleek`) "sleek".
//!
//! Exact means that for the same setup and the same choices it draws the same random numbers as
//! the pinned Showdown, for the same purposes and in the same order, so every state dump after
//! every decision equals Showdown's, field by field. The comparison tests and sweeps check that.
//!
//! [`battle::Battle`] implements the engine-neutral [`poke_lockstep_api::Battle`] trait, the same as the
//! Champions-only engine (`poke-lockstep-sleek`), so code written against the trait runs on
//! either. The state is a plain `Copy` value (under 2 KB): a copy is a memory copy, no heap.
//! A mod's data (`data/all/<mod>.json`) is read on its first use.
//!
//! ```
//! use poke_lockstep_api::paste::parse_team_any;
//! use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Decision, Player};
//! use poke_lockstep::battle::Battle;
//!
//! let p1 = parse_team_any("Snorlax @ Leftovers\nAbility: Thick Fat\nEVs: 252 HP / 252 Atk\n\
//!     Adamant Nature\n- Body Slam\n- Earthquake\n- Rest\n- Sleep Talk").unwrap();
//! let p2 = parse_team_any("Metagross @ Choice Band\nAbility: Clear Body\nEVs: 252 HP / 252 Atk\n\
//!     Adamant Nature\n- Meteor Mash\n- Earthquake\n- Explosion\n- Bullet Punch").unwrap();
//! let setup = BattleSetup {
//!     format: "gen4ou".to_string(),
//!     chance: ChanceMode::Seeded { seed: 1 },
//!     teams: [p1, p2],
//! };
//! let mut battle = Battle::new(&setup).unwrap();
//! let mut legal = Vec::new();
//! while !battle.decision().is_ended() {
//!     let mut pick = |player| {
//!         legal.clear();
//!         battle.legal_choices(player, &mut legal);
//!         legal.first().copied()
//!     };
//!     let choices = [pick(Player::P1), pick(Player::P2)];
//!     battle.apply([choices[0].as_ref(), choices[1].as_ref()]).unwrap();
//! }
//! assert!(matches!(battle.decision(), Decision::Ended { .. }));
//! ```
//!
//! Sets are taken as given, as Showdown's simulator takes them: its validator's changes (levels,
//! formes) are the caller's, through [`formats::Format::validated_level`] or Showdown's own
//! validator (the oracle crate's `validate`). Random formats' teams come from Showdown's
//! generator, through the driver (the oracle crate's `random_teams`).
//!
//! Team sheets are interned: each distinct pair of teams a battle starts with is kept for the
//! life of the process (about 900 bytes a pair), which keeps the state `Copy`. A program that
//! starts battles between millions of distinct random teams holds that much memory.
//!
//! The examples (`random_battle`, `lockstep`, `throughput`, `replay`, `support_report`) show the
//! rest.

pub mod battle;
pub mod calc;
pub mod dex;
pub mod formats;
pub mod rng;
pub mod support;
pub mod teams;
pub mod turn;
pub mod types;

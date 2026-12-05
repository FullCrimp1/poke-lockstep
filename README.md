# poke-lockstep

Two Pokémon battle engines in Rust that are exact against [Pokémon Showdown](https://github.com/smogon/pokemon-showdown):
given the same teams, the same choices and the same seed, they reach the same state as Showdown
after every decision, field by field, hidden counters included. Use them to check your own engine
against Showdown, or as the simulator under a bot's search.

| Crate | Folder | What it is |
| --- | --- | --- |
| `poke-lockstep` | `crates/engine-all` | Every normal format, gens 1 to 9 (232 formats) |
| `poke-lockstep-sleek` | `crates/engine` | Pokémon Champions only (VGC doubles and Battle Stadium Singles, one regulation), built for search speed |
| `poke-lockstep-api` | `crates/battle-api` | The interface both engines implement: setup, choices, decisions, state dumps, contract tests |
| `poke-lockstep-oracle` | `crates/oracle` | Runs battles in the pinned Showdown through a Node driver, for comparison |

Provided as is. This repository is not maintained for outside requests: issues and pull requests
are off. Fork it freely.

## What exact means

Showdown resolves every random event (damage rolls, accuracy, critical hits, secondary effects,
speed ties, sleep turns, the order of tied handlers) by drawing from its random number generator.
These engines draw the same numbers **for the same purposes in the same order**, so a seeded
battle never drifts: after every pair of choices, the engine's state dump equals the one the
driver takes from Showdown. The dump (format in [docs/driver-protocol.md](docs/driver-protocol.md))
holds each Pokémon's species and forme, HP, status and its hidden counters, stat stages,
volatiles with their effect state and the order they were added, PP, item, ability and gimmick
flags, plus side, slot and field conditions with their turns left.

Battles run in one of three chance modes:

- **seeded**: ordinary randomness from Showdown's Gen 5 generator, from a 64-bit seed;
- **min**: every draw returns the lowest value of its range (top damage roll; every hit, critical
  hit and secondary effect lands; speed ties keep their order);
- **max**: every draw returns the highest value (bottom roll; nothing below certainty happens).

Min and max compare engines that do not share a generator; seeded battles check that the
generator is used exactly as Showdown uses it.

### The pin

Exact means exact against one Showdown commit, recorded as the submodules `vendor/pokemon-showdown`
(sleek's) and `vendor/showdown-all` (engine-all's). Both are at
[`7aa073fb2`](https://github.com/smogon/pokemon-showdown/commit/7aa073fb2e466ad984fa24619312f87e42543a46)
for this release. Showdown changes mechanics often, so a battle in a later Showdown may differ.
Each release names the commit it matches (see [Releases](#releases)).

### Formats

- **engine-all**: each generation's singles and doubles tiers (OU, Ubers, UU, LC, Monotype, 1v1,
  2v2 and the rest Showdown lists), the past VGCs (2010 to 2025), National Dex singles and doubles,
  the random formats (Random Battle, Random Doubles, Battle Factory, Challenge Cup, Baby and
  Monotype randoms), Draft, every generation's custom games and every Champions format. The list
  is `crates/engine-all/data/all/formats.json`, exported from the pin's `config/formats.ts`. Out:
  Hackmons, other metagames, CAP, triples, free-for-all, Let's Go, BDSP and Stadium. Every move,
  item and ability in each generation's data is supported.
- **sleek**: the Champions regulation named in `crates/engine/data/regulation.json` (Reg M-D:
  `gen9championsvgc2026regmd` and `gen9championsbssregmd`), with every move, item and ability in
  its pool.

### How it is checked

- **Scenario tests**: hand-built battles, each played in the engine and in Showdown and compared
  dump by dump (517 in sleek, 938 in engine-all), plus damage, stat and team tests against
  Showdown. `cargo test --workspace` runs over 1,600 tests in a few minutes.
- **Sweeps**: random teams and random legal choices, thousands of battles at a time, compared
  with Showdown in all three chance modes (`scripts/sweep.sh`, `scripts/sweep-all.sh`). Before
  this release, at seed offsets no earlier sweep had used: about 334,000 engine-all battles across
  96 formats, 225,000 sleek battles, and 70,000 more with odd teams (levels 1 to 255, one-Pokémon
  teams, zero and maximum EVs). The three bugs they found are fixed, with a scenario test each, and
  the reruns were clean.
- **Odd inputs**: unknown names, out-of-range values, malformed and out-of-turn choices (2.45
  million in one exploration run): each must be rejected with an error and leave the state
  unchanged (`poke_lockstep_api::contract`).
- **Mutation testing**: 1,226 (sleek) and 3,070 (engine-all) deliberate bugs, each planted in the
  source by `scripts/mutate.py`. The tests must catch every one, or its spec says why it cannot be
  caught (equivalent code, unreachable, invisible in a dump). The spec files are named after the
  batches of work that added them.
- **Fingerprints**: a hash of every dump of tens of thousands of engine-only battles, for changes
  that must not change behaviour (`tests/fingerprint.rs`).

## Using it

    git clone https://github.com/FullCrimp1/poke-lockstep && cd poke-lockstep
    cargo run --release -p poke-lockstep --example random_battle -- gen9championsvgc2026regmd 7

The engines need only Rust. Comparing with Showdown (the oracle crate, so most tests, the sweeps
and the driver) also needs Node 22.18 or later and the pinned Showdown, fetched and built once:

    scripts/setup-showdown.sh     # vendor/pokemon-showdown (and vendor/showdown-all if pinned apart)
    scripts/check.sh              # fmt, clippy, every test, the driver's own tests

The crates are not on crates.io yet. As a git dependency:

```toml
[dependencies]
poke-lockstep = { git = "https://github.com/FullCrimp1/poke-lockstep" }        # or poke-lockstep-sleek
poke-lockstep-api = { git = "https://github.com/FullCrimp1/poke-lockstep" }
```

### For bot builders

Both engines implement `poke_lockstep_api::Battle`:

```rust
use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Player};
use poke_lockstep_sleek::battle::Battle;

let mut battle = Battle::new(&setup)?;           // format, teams, chance mode
while !battle.decision().is_ended() {
    let mut mine = Vec::new();
    battle.legal_choices(Player::P1, &mut mine);  // team orders, moves with targets, switches
    // ... pick one per player the decision needs (None for a player it does not) ...
    battle.apply([p1_choice.as_ref(), p2_choice.as_ref()])?;
}
let dump = battle.dump();                         // the state, as Showdown would report it
```

The state is a plain `Copy` value (992 bytes in sleek, 1,856 in engine-all): a branch of a search
is a memory copy, and `reseed` gives the copy its own future. `poke_lockstep_api::paste` reads
teams in Showdown's export format. The examples:

| Example | Shows |
| --- | --- |
| `random_battle` (both engines) | one battle with random legal choices, turn by turn; `--job` prints it as a job for the driver |
| `search` (sleek) | clone and branch: a flat Monte Carlo player against a random one |
| `lockstep` (both) | the driver's JSON in and out, and `--compare` for two outputs |
| `throughput` (both) | the speed and memory figures below |
| `replay` (both) | a saved job step by step; `--features trace-rng` prints every random draw |

`cargo doc --open` documents the API; each engine's crate page has a runnable example.

### For engine authors

The harness is language-neutral. [docs/driver-protocol.md](docs/driver-protocol.md) documents
the driver's requests (battle jobs, batches, Showdown's team validator, Showdown's random team
generator), the setup, choice and decision shapes, the state dump field by field, and how the
chance modes and seeds map onto Showdown's generator. Write your engine's output in that format
and compare it with Showdown's, or with these engines' through the `lockstep` example (no Node
needed for that):

    cargo run --release -p poke-lockstep --example random_battle -- gen4ou 3 --teams a.txt b.txt --job > job.json
    node tools/showdown-driver/driver.js < job.json > showdown.json
    your-engine < job.json > yours.json
    cargo run --release -p poke-lockstep --example lockstep -- --compare yours.json showdown.json

[docs/engine-gotchas.md](docs/engine-gotchas.md) lists the traps that cost the most time while
porting Showdown: ties in event order, where Showdown reads a value, effect state that outlives
its effect, and more. `tools/showdown-driver/inspect.js` shows Showdown's log, state and every
random call at any step of a job; `scripts/rng-diff.sh` lines up an engine's draws with Showdown's.

## Speed

Random play on one core of an AMD Ryzen 7 9800X3D, quiet machine, release build (the `throughput`
examples; turns a second include each battle's setup; two runs each, both given):

| Engine, format | Turns a second | Instructions a turn |
| --- | --- | --- |
| sleek, Champions VGC (Reg M-D) | 154,000 to 162,000 | 77,300 |
| engine-all, Champions VGC (Reg M-D) | 87,000 to 94,000 | 131,900 |
| engine-all, gen 9 doubles custom game | 94,000 to 96,000 | 129,800 |
| engine-all, gen 9 Random Battle | 228,000 to 234,000 | 55,000 |
| engine-all, gen 4 OU | 237,000 to 242,000 | 54,400 |
| engine-all, gen 1 OU | 463,000 to 475,000 | 32,600 |

A state copy takes about 4 ns in sleek and 8 ns in engine-all. A battle's setup makes about ten
heap allocations, a turn one or two. Loading a generation's data takes 1 to 8 ms and 1 to 6 MB.

[docs/performance.md](docs/performance.md) says how these were measured and what made them
fast: the kinds of change, their measured effect, and what was tried and dropped.

**Sleek or engine-all?** For Champions, sleek: the same results in about 60% of the time, with
half the state size. For anything else, engine-all.

## Limits

- **State dumps, not Showdown's protocol log.** The engines write no battle log; the driver can
  return Showdown's for a job.
- **Perfect information.** The engines simulate the whole battle with both teams known. What a
  player may know (open or closed team sheets, revealed moves) is the caller's business.
- **Random teams come from Showdown.** The random formats' teams are drawn by Showdown's own
  generator through the driver (the oracle crate's `random_teams`); the engines do not port the
  generators. Likewise the team validator: sets are played as given, as Showdown's simulator plays
  them (the oracle crate's `validate` runs Showdown's).
- **Exact only at the pin** (above).
- **Team sheets are interned**: each distinct pair of teams a process starts battles with is kept
  until it exits (626 bytes a pair in sleek, 904 in engine-all), which keeps the state `Copy`. A
  program that plays millions of battles between distinct random teams holds that much memory.
- **A git dependency fetches the Showdown submodules too** (cargo checks out a git dependency's
  submodules).

## Releases

Each release matches one Showdown commit per engine, named in this README, in
[CHANGELOG.md](CHANGELOG.md) and in its tag's notes. To match an older Showdown, use the release
whose pin that is.

- **A pin move is a minor release** (0.1.0, then 0.2.0, ...): mechanics change with Showdown, so a
  battle may play differently. It is released only once the checks above pass at the new pin.
- **A fix at the same pin is a patch release** (0.1.1): the engines get closer to the same
  Showdown, and the changelog names each bug fixed.
- Before 1.0, a change to the API is a minor release too.
- Tags are `v<version>`. There is no schedule: new releases mostly follow new Champions
  regulations on Showdown.

## Repository layout

    crates/battle-api      the shared interface and the contract tests
    crates/engine          sleek; data/ holds its regulation's pool and the sample teams
    crates/engine-all      engine-all; data/all/ holds each generation's data, exported from Showdown
    crates/oracle          runs the driver
    tools/showdown-driver  driver.js (the oracle's Showdown side), inspect.js, rng-compare.js
    tools/datagen          exports the engines' data and the sample teams from the pinned Showdown
    scripts                sweeps, Showdown setup, the mutation runner, the profiler, check.sh
    docs                   driver-protocol.md, engine-gotchas.md, performance.md
    vendor                 the pinned Showdown checkouts (submodules)

The sample teams (`crates/engine/data/teams/`) are Showdown's own Champions rental sets.

## Legal

Licence: MIT (LICENSE), with Pokémon Showdown's MIT notice: the engines port Showdown's logic, and
their data is exported from it.

Not affiliated with or endorsed by Nintendo, Game Freak, Creatures, The Pokémon Company or
Smogon. Pokémon and its names are trademarks of their owners. This repository holds no sprites,
art or other game assets.

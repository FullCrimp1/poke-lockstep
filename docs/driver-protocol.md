# The driver protocol: checking any engine against Showdown

The comparison harness speaks JSON, so an engine in any language can use it. One side is
`tools/showdown-driver/driver.js`, which plays a battle in the pinned Pokémon Showdown; the other is
any engine that reads the same input and writes the same output. This repository's engines do it
through their `lockstep` example. Two outputs are then compared state dump by state dump.

    node tools/showdown-driver/driver.js < job.json > showdown.json
    cargo run --release -p poke-lockstep --example lockstep < job.json > ours.json
    cargo run --release -p poke-lockstep --example lockstep -- --compare ours.json showdown.json

`--compare` reads any two outputs in the format below, so it compares your engine's output with
Showdown's, or with ours (no Node needed for that), and prints the first field that differs.

## Running the driver

The driver needs Node (or Bun) and a built Showdown: `scripts/setup-showdown.sh` builds the
submodules. It loads `vendor/pokemon-showdown` by default; `SHOWDOWN_PIN=all` loads
`vendor/showdown-all` (engine-all's pin, when the two differ) and `SHOWDOWN_DIST=<dir>` any build's
`dist`. It reads one JSON object on stdin and writes one JSON line on stdout.

| Input | Output |
| --- | --- |
| a job: `{"setup": BattleSetup, "choices": [[Choice or null, Choice or null], ...]}` | a run: `{"dumps": [StateDump, ...], "decisions": [Decision, ...], "error": string or null}` |
| `{"batch": [job, ...]}` | `{"results": [run, ...]}` |
| `{"validate": [{"format": id, "team": [PokemonSet]} or {"format": id, "text": paste}, ...]}` | `{"validated": [{"problems": [string] or null, "team": [PokemonSet]}, ...]}` |
| `{"randteams": [{"format": id, "seed": [n, n, n, n]}, ...]}` | `{"teams": [[PokemonSet], ...]}` |

A run's `dumps[0]` and `decisions[0]` are the state before any choice; entry `k + 1` follows
`choices[k]`. On a rejected choice the driver stops and reports it in `error`, keeping what came
before; error texts are each engine's own, so compare only whether there is one. A job with
`"log": true` also returns Showdown's protocol log as player 1 sees it (`"log": [line, ...]`).

`validate` runs Showdown's validator for the format. It returns the team as the validator left it
(a Mega forme becomes its base forme, a level is adjusted) whether or not it found problems; a
`text` team is read by Showdown's own `Teams.import`. `randteams` draws a team from Showdown's
generator for a random format (Random Battle, Battle Factory, Challenge Cup), with the generator's
own Gen 5 seed (four 16-bit numbers): the same seed gives the same team.

The Rust types for every shape are in `crates/battle-api` (`BattleSetup`, `Choice`, `Decision`,
`StateDump`, `job::Job`, `job::Run`); their serde form is the JSON here.

## The setup

```json
{"format": "gen9championsvgc2026regmd",
 "chance": {"mode": "seeded", "seed": 12345},
 "teams": [[{"species": "Incineroar", "item": "Sitrus Berry", "ability": "Intimidate",
             "moves": ["Fake Out", "Parting Shot"], "nature": "Careful",
             "stat_points": {"hp": 32, "atk": 2, "def": 0, "spa": 0, "spd": 32, "spe": 0},
             "level": 50, "gender": "M"}, ...],
           [...]]}
```

- `format`: Showdown's format id.
- `teams`: player 1's sets, then player 2's, in the order submitted. Names use Showdown's
  spelling. `item` and `gender` may be null or absent, `level` defaults to 50 (0 also means 50).
  `stat_points` are Champions' stat points; Showdown keeps them in `set.evs`, and the driver sends
  them as the EVs unless `evs` is given.
- Optional members for other formats, each absent unless set: `evs` and `ivs` (stat tables; IVs
  default to 31, and in gens 1-2 hold DVs as Showdown does, twice the DV), `tera_type`,
  `gigantamax`, `dynamax_level` (default 10), `happiness` (default 255), `hidden_power_type`,
  `tera_captain`.
- The driver does not validate: the battle gets the sets as given, as Showdown's simulator does.
  Run them through `validate` first to get what a real battle would get.

### Chance modes

- `{"mode": "seeded", "seed": n}`: ordinary randomness from Showdown's Gen 5 generator. The driver
  splits the seed into four 16-bit words, lowest first (`n & 0xffff`, `n >> 16 & 0xffff`, ...),
  and seeds `new PRNG("w0,w1,w2,w3")`. Keep seeds below 2^53: JSON numbers above that lose bits,
  and the driver refuses them. (Showdown's own battles use its sodium generator; the Gen 5 one is
  chosen here because it is simple to port.)
- `{"mode": "min"}` and `{"mode": "max"}`: no randomness. Every draw in Showdown is
  `floor(next * n / 2^32)` of a 32-bit `next`; the driver fixes `next` at 0 (min) or 2^32 - 1
  (max), so every draw returns the lowest or highest value of its range, and a chance check
  `randomChance(num, den)`, which is `random(den) < num`, always passes in min and fails below
  certainty in max. Min gives the top damage roll, every hit, critical hit and secondary effect;
  max the bottom roll and none of them. These modes compare engines that do not share a generator,
  but an exact engine must still make every draw Showdown makes: shuffles of speed ties draw too.

## Choices

A choice is one player's answer to a decision. `null` stands for a player the decision does not
ask (a replacement only one side makes).

```json
{"team": [2, 0, 1, 3]}
{"slots": [{"move": {"index": 0, "target": 1, "gimmick": "none"}}, {"switch": {"team_index": 4}}]}
{"slots": [{"move": {"index": 3, "target": 0, "gimmick": "tera"}}, "pass"]}
```

- `team`: team preview; indices into the submitted team in the order to bring them; the first
  ones lead. The driver sends `team 3,1,2,4`.
- `slots`: one action per active slot, left first; singles uses the first and passes the second.
  - `move`: move slot `index` (0-3). `target` is Showdown's: `1` and `2` the opponent's left and
    right, `-1` and `-2` the user's own side, `0` for a move that picks its own targets.
    `gimmick` is `none`, `mega`, `tera`, `dynamax`, `z_move` or `ultra_burst`.
  - `switch`: the Pokémon at this index of the submitted team (not the current party order).
  - `pass`: an empty or fainted slot, or one not being replaced.

## Decisions

What the battle waits for after each step: `"team_preview"`, `"turn"`,
`{"switch": {"p1": bool, "p2": bool}}` (a replacement, mid-turn or after a faint; a player with
nothing to replace is not asked) or `{"ended": {"winner": "p1" | "p2" | null}}` (null: a draw).

## The state dump

The dump is the shared snapshot two engines must agree on after every step. It holds what
decides the rest of the battle, hidden counters included; it leaves out what is fixed by the setup
(stats, the move list) and what Showdown keeps only for messages.

```json
{"version": 8, "turn": 1,
 "sides": [{"pokemon": {"0": {...}, "3": {...}},
            "active": [0, 3],
            "conditions": {"tailwind": 3, "spikes": 2, "stealthrock": 0},
            "slot_conditions": [{}, {"wish": {"duration": 2, "hp": 85, "startingTurn": 1}}]},
           {...}],
 "field": {"weather": "raindance", "terrain": null, "pseudo_weather": {"trickroom": 4}}}
```

- `version`: the format's version (8); dumps of different versions never compare equal.
- `turn`: Showdown's `battle.turn` (0 at team preview).
- `sides[i].pokemon`: every Pokémon brought, keyed by its index in the submitted team (a JSON
  object, so its key order does not matter).
- `active`: per active slot, the team index of the Pokémon in it, or null.
- `conditions`: side conditions by Showdown id, with the turns left (`duration`), or for a hazard
  its layers (0 for one-layer hazards).
- `slot_conditions`: per active position, its slot conditions by id, each with the integer fields
  of its effect state.
- `field`: `weather` and `terrain` by Showdown id (as `field.weather`), `pseudo_weather` by id with
  the turns left or null.

Each Pokémon:

| Field | Showdown | Notes |
| --- | --- | --- |
| `species` | `species.id` | the current forme: `charizardmegay` |
| `hp`, `max_hp` | `hp`, `maxhp` | |
| `status` | `status` | `brn`, `par`, `slp`, `frz`, `psn`, `tox`, `fnt`, or null |
| `status_state` | `statusState` | `time`, `startTime` (sleep, freeze), `stage` (toxic); empty once fainted |
| `boosts` | `boosts` | non-zero stages only |
| `volatiles` | `volatiles` | by id, each with its effect state's integer fields (`effectOrder` left out) |
| `volatile_order` | `Object.keys(volatiles)` | insertion order: events gather handlers in it |
| `pp` | `moveSlots[].pp` | per move slot; signed (gen 1 custom games go below 0) |
| `item` | `item` | id, or null |
| `ability` | `ability` | id |
| `can_mega_evo` | `canMegaEvo` | |
| `terastallized` | `terastallized` | gen 9; absent unless set |
| `can_terastallize` | `canTerastallize` | gen 9; absent unless true |
| `modified_stats` | `modifiedStats` | gen 1 only |

Every other member of an object is compared exactly; every array is compared in order.
`dump::first_difference` in `crates/battle-api` (and `lockstep --compare`) reports the first
differing path, such as `sides/1/pokemon/3/hp`, and takes ignore patterns (`*` matches one path
segment) for what an engine does not model yet: `--ignore 'sides/*/pokemon/*/volatiles'`.

## Writing an engine against the harness

1. Read a job, play it, write a run: the dump after setup, then one after each pair of choices.
2. Start with min and max on simple teams: they need no generator. Then port the Gen 5 generator
   (a 64-bit linear congruential generator; see Showdown's `sim/prng.ts`) and compare seeded
   battles. A seeded battle that differs usually drew a number for a different purpose a step
   earlier.
3. Generate jobs at scale: the `random_battle` examples print one with `--job`; the comparison
   tests (`crates/*/tests/battles_vs_showdown.rs`) play thousands of random battles a run and save
   any that differ (`SAVE_JOB`).
4. To find where two engines part: `node tools/showdown-driver/inspect.js` shows Showdown's log,
   state and every random call at a step; `scripts/rng-diff.sh` lines up this repository's
   engines' random draws with Showdown's, labelled with what used each.

`docs/engine-gotchas.md` lists the traps that cost the most time while porting Showdown.

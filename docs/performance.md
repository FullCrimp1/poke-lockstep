# Speed and memory: what was done, and how it was measured

Both engines are built to be cloned and stepped millions of times a second by a search. This page
records the kinds of change that made them fast, with the measured effect of each, so that anyone
changing the engines (or writing their own) can see what paid and what did not. The current
figures are in the README's Speed section.

The last pass before release (December 2026) cut 10 to 16% of the instructions a turn from both
engines, doubled setup speed, and took heap allocations from dozens a turn to one or two. Every
change was exact: the same games, draw for draw, as before.

| Measure | Before | After |
| --- | --- | --- |
| sleek, plain teams: instructions a turn | 122,279 | 90,089 (-26%) |
| sleek, plain teams: heap allocations a turn | 47.7 | 1.4 |
| sleek, full teams: instructions a turn | 90,549 | 77,323 (-15%) |
| sleek: setups a second | 136,000 | 299,000 |
| sleek: heap allocations a setup | 146.5 | 10.0 |
| engine-all, five format families: instructions a turn | 37,700 to 149,900 | -9% to -15% each |
| engine-all, five format families: turns a second | 75,600 to 376,000 | +15% to +23% each |
| engine-all: heap allocations a setup | 109 to 204 | 9.6 to 10.0 |
| engine-all, Champions VGC: heap allocations a turn | 22.0 | 1.0 |

"Plain" teams have no items or abilities and only plain damaging moves; "full" teams are the
scenario tests' random teams (every supported move, item, ability and Mega Stone). The engine-all
families are gen 9 Random Battle, gen 9 doubles custom game, gen 4 OU, gen 1 OU and Champions VGC.

Earlier passes (October and November 2026) had already taken sleek from 339 heap allocations a
turn to about 50 on the benchmark of the time, and squeezed its state from 1,024 to 960 bytes.

## How it was measured

Instructions, not seconds. On a shared machine wall time moved 40% between runs while instruction
counts repeated to 0.03%, so every change was judged on counts and confirmed on cycles.

- **Hardware counters.** `perf_event_open` reads instructions, cycles and branch misses for the
  process's own thread, with no root and no valgrind. The `throughput` examples print them per turn.
- **Fixed workloads.** Each engine plays a fixed set of seeded battles: sleek its plain and full
  workloads (2,000 battles each), engine-all 1,000 battles per format family
  (`THROUGHPUT_BATTLES`).
- **A counting allocator.** The examples report heap allocations a turn and a setup, the dex's heap
  at load, and the bytes interned per distinct pair of teams.
- **Instruction-sampled profiles.** `PROF_SAMPLES=<file>` (and `PROF_FORMAT` in engine-all) samples
  on the instruction counter, and `scripts/profile.py` attributes the samples through inlining.
  Ordinary sampling profilers folded identical inlined bodies under one name, so hot spots were also
  found by exact call counts.
- **Interleaved timing.** Wall-clock and cycle comparisons ran the old and new binaries
  alternately, two runs each, in the same session on a quiet machine.

Every step also had to pass the exactness gates before it counted:

1. The fingerprint test (`tests/fingerprint.rs`): a digest over tens of thousands of seeded random
   battles, unchanged.
2. A sweep against Showdown itself at fresh seeds (`scripts/sweep.sh`, `scripts/sweep-all.sh`):
   zero differing battles, zero panics.
3. The mutation specs: every deliberate bug still placed in the rewritten lines and still caught
   by the tests (`scripts/mutate.py`, `scripts/mutation-placement.py`).

## The kinds of change

Nearly every gain came from doing less work rather than doing the same work faster. Eight kinds of
change account for it; the first two were the largest.

### 1. Keep the heap out of the hot path

A turn should not touch the allocator. Lists whose size the game bounds moved onto the stack, and
short-lived Strings went away.

- **Stack lists.** Event-handler lists, speed sorts, a move's targets and hits, switch-ins and the
  action queue became fixed-capacity lists: `Small` and `PerTarget` (room for every Pokémon on the
  field) and `Spill<T, N>` (stack up to N, heap past it, nothing allocated while empty).
  Allocations a turn fell 339 -> 110 -> 62 -> 52 over three changes.
- **Team order inline.** Team preview lists 180 choices a player in VGC, each a heap `Vec<u8>`:
  360 allocations a battle, about 5% of random play's instructions with the frees. `TeamOrder`
  holds up to six indices inline, so `Choice` became `Copy`. Sleek's plain workload went from 34.2
  to 1.4 allocations a turn (-13.4% instructions).
- **Ids built on the stack.** Dex lookups by name built a lowercase id String each time;
  `dex::with_id` builds it in a stack buffer. In engine-all, setup compared two new Strings for
  every move in the dex to find a typed Hidden Power: 66 of gen 9 doubles' 88 allocations a setup.
- **No collecting into Vecs.** Gen 1's no-progress check collected each team into a Vec three
  times an action, and the random target pick collected the foes. Both now iterate in place.

### 2. Validate a choice instead of enumerating every choice

Applying a turn's choice used to build every legal choice pair and scan for it. Now each slot's
action is checked against that slot's options, and the pair against the one rule that couples them
(`slot_pair_allowed`). A contract test checks that every candidate pair is accepted or rejected
exactly as before, in every format and gimmick. This was the last pass's largest single step.

Generating the legal list also got cheaper: pruning filters each slot's actions before the cross
product, and a plain move pairs with any second action without the pair checks, which cannot rule
it out.

### 3. Look each thing up once

The hottest lines were cheap accessors called thousands of times a turn. The fix was fewer calls,
not cheaper ones.

- Checking one move's usability found the move's data three times and the slot's state six times;
  now once each.
- `has_ability`, `ability`, `ignoring_item` and the slot options find the slot once (`ability_in`)
  and pass it down.
- Turn ordering reads the slot, ability and item once per action, and looks up the ability and item
  only when they can change a speed.

### 4. Cache what only changes at known points

- **The active slot.** `slot_of` scanned the active slots behind every state read: 7.1% of all
  instructions in a search. Each team member now stores its slot (`slot_by`), kept in step at the
  four places that write it. One load instead of a scan: -2.2% instructions, -7% cycles. Debug
  builds check the cache on every lookup.
- **Facts fixed at load.** Each move's support check runs once per dex (`is_supported_id`).
  `MoveData` keeps its own id. A team sheet records at interning whether any Pokémon on it can have
  Unaware, so the scan for Unaware holders on every stat read is skipped when none can.
- **Speeds.** Right after the speed update, a queued action's speed is the slot's cached one.

### 5. Test the cheap condition first

Many checks had an expensive half that rarely mattered. Reordering them is exact when the cheap
half settles the answer.

- Assault Vest's disable tests whether the move is a status move before reading the item; Gorilla
  Tactics tests the ability first.
- Trapping reads the foes' trapping abilities only when nothing cheaper traps, and only for a slot
  holding one.
- The event update skips Pokémon its handlers cannot touch; residual skips empty volatile groups;
  a sort returns at once on a list already in order; `Volatiles::present` returns at once when
  nothing is set.

### 6. Cheaper primitives

- Team-sheet interning hashes with FxHash, not the standard library's SipHash.
- Move-flag tests became an inlined match that folds away for a literal flag name, instead of a
  search through the name list.
- Volatile bits are set with constant shifts rather than built through a 46-entry table; sort keys
  are packed into one integer; handler fields shrank to `u8` and `i16`.

### 7. Keep the state small and Copy

A search copies the state at every branch, so `Battle` is a fixed-size `Copy` struct with no heap
pointers. In November 2026 sleek's was squeezed from 1,024 to 960 bytes, layout only:

- Eight volatile flags and three turn flags packed into a byte each (`flag_bits!`); small turn
  states into one `u16`.
- The faint queue's four entries packed into one `u64`, the turn order into a `u32`.
- The action queue cut from 16 entries to 15 (`QUEUE_CAPACITY`), after showing a turn never holds
  more than 14 (60,000 random battles peaked at 9).

A size test holds the bound, so a change that spends bytes says what took them. The Reg M-D
mechanics later raised it to 992; new state shares existing bytes where it can. A copy costs about
4 ns, under 0.1% of a turn, so engine-all's 1,856 bytes (about 8.5 ns a copy) were left alone.

### 8. Build settings

A profile-guided build gave about 21% more turns a second, with identical games. `target-cpu=native`
(+2%) and mimalloc (+1%) were measured and not adopted; native added nothing on top of profile
guidance. The published figures are from a plain release build.

## Tried and dropped, and what is left

The profiles are now flat: in sleek, `run_action` 8%, `use_move` 7% and `get_damage` 4% of random
play; in engine-all, `run_action` 5%, `use_move` 4%, item lookups 3% and `stat_speed` 3%.

| Idea | Outcome |
| --- | --- |
| A dense table of item effects | No change in cycles: the time in item lookups is calls, not cache misses |
| A branch-free `slot_of` | +4.8% instructions, cycles level; the slot cache replaced it |
| Inline handler lists of 4 or 16 | No gain |
| Move ids as flags instead of string matches | Not done: in random play they are under 1% together |
| Shrinking engine-all's `Battle` | Not done: a copy is under 0.1% of a turn |

Two memory costs remain by design:

- **Interned team sheets are kept until the process exits**: 626 bytes per distinct pair of teams
  in sleek, 904 in engine-all, about 0.65 GB per million distinct pairs. It keeps the state `Copy`;
  a program that plays millions of battles between distinct random teams holds that much memory.
- **Loading a dex** takes 0.8 to 7 ms and 0.8 to 6.3 MB per generation in engine-all, 2.9 ms and
  3.0 MB in sleek; this pass did not change it.

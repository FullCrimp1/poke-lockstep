# Engine gotchas: one index across both engines

Traps learned while making the two engines exact against Showdown: sleek (`crates/engine`, about 110
of these learned on Champions Reg M-C) and engine-all (`crates/engine-all`, every format from gen 1 to
gen 9).

Tags after each entry: **engines** (`both`, `sleek`, `all` = engine-all), **gens**, and **Ch** when it
matters for Champions (the sleek engine and any Reg M-D port) or **not Ch** when it cannot arise there.
`g9/Ch` means learned on gen 9 or Champions and not checked on the older mods: read the mod chain
(`data/mods/genN`, `inherit`) before assuming it holds in gens 1-8. "Showdown" means the pinned build.

Contents: [1 Scenario harness](#1-the-scenario-harness-and-mutation-runs) ·
[2 Oracle, driver, sweeps](#2-the-oracle-the-driver-and-sweeps) ·
[3 Event sorting and ties](#3-event-sorting-ties-and-shuffle-draws) ·
[4 Switching](#4-switching-replacements-hazards-and-slot-conditions) ·
[5 Faints and residual](#5-faints-the-residual-and-the-end-of-the-battle) ·
[6 Move flow](#6-move-flow-called-locked-two-turn-moves-and-targets) ·
[7 Secondaries, Substitute, results](#7-secondaries-sheer-force-substitute-and-move-results) ·
[8 Stats, types, formes](#8-stats-types-formes-and-transform) ·
[9 Abilities and items](#9-abilities-and-items) ·
[10 Field](#10-the-field-weather-pseudo-weathers-gravity-rooms) ·
[11 Custom Games, levels](#11-custom-games-levels-and-the-validator) ·
[12 Gen- and Champions-specific](#12-gen-specific-and-champions-specific) ·
[13 Engine state and data](#13-engine-state-and-data)

---

## 1. The scenario harness and mutation runs

- **An illegal scripted choice silently becomes the FIRST legal one.** Faints make some unavoidable; a
  scenario can then test something else without failing (Pollen Puff can only aim at foes under Heal
  Block). Use `check_legal` on the turns the scenario depends on; confirm with PRINT_TURNS or Showdown's
  log that it does what its comment says, and that its mutations fail it. When a script relies on a
  disabled move falling back (Belch before a berry), put a harmless move first, or the fallback may be
  the move under test (Stuff Cheeks eating the berry). `[both · any gen · Ch]`
  - *Engine forbids, Showdown allows:* goes unnoticed (both fall back; the sweeps only pick engine-legal
    choices). Check by hand with PRINT_TURNS (No Retreat traps, but not a Ghost type). The reverse shows
    as a rejected choice.
  - *A switch the engine wrongly refuses* goes unnoticed too: list the must-be-legal choices with
    `check_legal` (scenarios_vs_showdown.rs); keep such scenarios free of misses and faints.
  - *A first-turn KO* leaves the partner's scripted targets illegal for the rest of the script (the
    combined Water pledge KO'd a Fire-type foe). Check the dumps with the replay example when a mutation
    is not caught.
- **Scenarios cannot script switch decisions**: the first legal one is taken (Revival Blessing's pass
  with no healthy bench is left to the random battles). A slot locked into a move is sent with no target
  (`aim()`). `[both · any gen · Ch]`
- **Scenarios drift off their script without failing.** Later fixes change HP (the hazards scenario's
  Snorlax and Garchomp started fainting before the turn that mattered). Rerun the full mutation run after
  a stage, and rerun every NOT CAUGHT alone before believing it. `[both · any gen · Ch]`
- **A target that heals to full each turn hides all damage** (Recover, Soft-Boiled from a slower
  Pokémon; dumps come after the turn): damage mutations go uncaught, and it hid Weather Ball's power and
  Blizzard's misses. Give the target an inert move that leaves the attacker alone (Calm Mind against
  physical moves; Splash is not supported). `[both · any gen · Ch]`
- **Min mode** (`next()` = 0) crits every hit at max damage and always hits: faints come fast and
  scripted turns fall back. **Max mode** never crits, rolls min damage, fails every chance roll (stall
  rolls fail with any counter) and misses every move below 100 accuracy (Present 90, Rollout 90, Fury
  Cutter 95): such a scenario proves itself in Min and the seeded runs only. `[both · any gen · Ch]`
- **A scenario test stops at its first failing check**, so a mutation's "N of 42" counts only that
  check's runs: put the check meant to catch it first, or in its own test. `[both · any gen · Ch]`
- **Make a draw observable by tying speeds.** Effects through eachEvent('Update') only draw when two
  active Pokémon tie on speed: to observe "did the move hit", tie two of them (stat points on one). For a
  wrong residual order, give equal-speed Pokémon (same species) handlers of neighbouring orders.
  `[both · any gen · Ch]`
- **A move whose only effect is succeeding or failing** (Heal Bell with no status, Strength Sap at full
  HP) needs a Stomping Tantrum the next turn for a mutation to show. `[both · g5+ · Ch]`
- **Singles hides random-target draws** (getRandomTarget returns the one foe without a draw): a path that
  draws a random foe needs a doubles scenario. `[both · any gen · Ch]`
- **A note is a claim, and scenarios drift out from under it.** A re-run of all 239 noted specs found 21
  already caught (later scenarios), and "caught only by the random battles" often meant the scenario had
  drifted (the power items scenario's Muscle Band Snorlax faints before it attacks; the switch-in abilities
  scenario's Hospitality Indeedee never comes in). Notes saying "no Cute Charm yet" or "Truant is not
  implemented" outlived the code. Rerun the noted specs after a stage, and write notes that name the case
  they cannot reach and why. `[both · any gen · Ch]`
- **Rules checked twice, as in Showdown** (Stockpile's onTry and onRestart, Attract's onTryImmunity and
  onStart): a mutation of one copy goes uncaught; give the spec a note. `[both · any gen · Ch]`
- **mutate.py** reports a crashed test binary (stack overflow) as CRASHED, i.e. caught. It places a spec
  only in its own crate's files: battle-api code (slot_pair_allowed, combine_slots) cannot be mutated from
  `crates/engine-all/mutations`; the i6 and o8 specs naming `crates/battle-api/src/lib.rs` are always
  skipped (their mega_evolves was later renamed gimmick_of, in sleek's copies too). Never run two
  mutate.py at once: they share `target/mutants/<n>`. `[both · any gen · Ch]`
- **Duplicate species are fine in tests**: the driver does not enforce Species Clause. Seeds must be
  below 2^53 (they pass through JSON). `[both · any gen · Ch]`

## 2. The oracle, the driver and sweeps

- **Editing `tools/showdown-driver/driver.js` invalidates the whole oracle cache** (its stamp includes
  the driver): the next sweep reruns every battle (about 10 minutes for 0-25000), and a run under the new
  stamp deletes the old stamp's entries in that cache folder. Test driver changes against a copy of the
  cache, never the one in use. `[both · any gen · Ch]`
- **Don't build the battles_vs_showdown test binary during a sweep** (`cargo test -p poke-lockstep` without
  `--test`, or inspect-battle.sh after a source change): sweep-all.sh runs it from its build path, so
  later offsets would run, and draw teams with, the new code. Scenario tests and `cargo build` are safe.
  `[all; sleek's sweep.sh likewise · any gen]`
- **A sweep failure moves when support grows.** Supporting more abilities or items changes the random
  teams, so an old failure is not at the same offset afterwards: save its job with that build (a worktree
  at the old commit) and replay it with the saved_job test. Stress beyond the default 150 per case with
  `BATTLE_SEED_OFFSET=<n>` (sweep.sh runs a range). `[both · any gen · Ch]`
- **Chasing a scenario divergence:** `SAVE_JOB="<scenario>:<run index>:out/job.json"` on the scenario test
  (run 0 is Min, 1 Max, then the seeds; tests run in the crate dir, `out/` is ignored at any depth), then
  the replay example with trace-rng and `tools/showdown-driver/rng-compare.js`, as in
  `scripts/rng-diff.sh`. To see what a scenario really does: `PRINT_TURNS="<scenario>"` with
  `--nocapture`. `[both · any gen · Ch]`
- **The dump comparison treats a missing key and null as equal**: a condition dumped as null is
  invisible, so side conditions dump their duration, or a hazard's layers (0 for one layer). Types are not
  in the dumps: only their effects show. `[both · any gen · Ch]`
- **Random sets from a whole dex find species rules Champions lacks** (Arceus and Silvally type locks,
  Totem formes, Eternamax, Greninja-Bond): look at the species when a sweep's first difference is odd.
  Random-battle teams give any ability to any species, so species-bound abilities (Disguise only on
  Mimikyu) must check the species, as Showdown does. `[both · any gen · Ch for the ability check]`
- **`data/all/<mod>.json` carries Metronome's pool** (`metronome`), since the export drops `num` and
  `isNonstandard`; regenerate with `node tools/datagen/export.js --mod all`. `[all · any gen · not Ch]`
- **Teams.import** does not read `Dynamax Level:` (Teams.export writes it), and in text form never fills
  IVs from `Hidden Power [Type]`. `[all · g7-8 · not Ch]`
- **Read the Champions mod's own copy of a sim function** before relying on the base one; engine-all reads
  every mod through its `inherit` chain. `[both · any gen · Ch]`

## 3. Event sorting, ties and shuffle draws

- **Every runEvent sorts its handlers, so tied handlers draw a shuffle even when none acts**: DisableMove
  at each turn end (two or more restricting volatiles, or foes' Imprisons at equal speed), BeforeMove,
  ModifyMove (Throat Chop + Heal Block), Update (Attract's and Syrup Bomb's onUpdate), ModifyDamage
  (Glaive Rush's and Minimize's onSourceModifyDamage), Charge's and lockedmove's AfterMove, two Uproars'
  SetStatus, Pastel Veil's onSetStatus and its own onAllySetStatus (a shuffle at every status try).
  `[both · g9/Ch; Pastel Veil all only · Ch except Pastel Veil]`
- **runEvent gathers and sorts every handler before any runs**: a handler that ends another effect does
  not take that effect's handler out of the sort. Oblivious given by Entrainment ends Attract in the Update,
  but Attract's onUpdate was gathered first and still ties with Syrup Bomb's (a shuffle); both engines
  once counted the tie after the cure. `[both · g9/Ch · Ch]`
- **Gathering order matters, not just sort keys.** fieldEvent and speedSort use a selection sort whose
  swaps move tied handlers past each other before the shuffle: gather in Showdown's order (see
  `Battle::residual_rank` and `run_switch`). Showdown gathers a Pokémon's volatiles in insertion order; the
  engine keeps it (VolatileOrder) and the dump compares it. A volatile set outside addVolatile appears
  at the next reconcile; if an effect sets two on one Pokémon in one step against VOLATILE_IDS order (or
  removes and re-adds one, as Psych Up does), reconcile between them. Removing and re-adding moves a
  volatile to the end; onRestart keeps its place. `[both · any gen · Ch]`
- **onAny/onAlly/onFoe handlers** come from allies()/foes(), which leave out Pokémon at 0 HP (one being
  knocked out, not yet fainted, contributes none), and come in findEventHandlers' order: the target's own
  side first (alliesAndSelf, then foes), not side 0 first. With tied holders that decides the Min-mode
  winner and which holder a shuffle picks (Snatch's onAnyPrepareHit). `[both · any gen · Ch]`
- **Side conditions in runEvent** (Mist's TryBoost, Tailwind's and the swamp's ModifySpe) have the side as
  holder and no speed: they sort after every Pokémon's handler of the same priority, and two on one side
  tie (Tailwind and the swamp: a shuffle at each Speed calculation). Only fieldEvent gives a side
  condition's onResidual a Pokémon's speed (the sea of fire). `[all; Tailwind both · g5+ for pledges ·
  Ch for Tailwind/Mist]`
- **A pseudo-weather's state has no `target` until one of its handlers runs in a runEvent**; until then
  its handlers sort at a volatile's sub-order 2 with speed 0, then a field condition's 5. Gravity's and
  Wonder Room's ModifyMove handlers tie when both have run one (Gravity: BeforeMove, DisableMove,
  ModifyMove; Wonder Room: ModifyMove only) or neither has (`Field::gravity_ran`, `wonder_room_ran`);
  Echoed Voice's residual always sorts that way, Fairy Lock and Gravity until their first runEvent
  handler. `[both · any gen · Ch]`
- **runEvent sets each run handler's effectState.target to its holder.** A slot condition's state then
  points at a Pokémon and fieldEvent's stale-state check skips it: Healing Wish's onSwap run by Ally
  Switch leaves it dormant for later switch-ins (`SlotConditions.healing_wish_dormant`).
  `[both · any gen · Ch]`
- **Unaware's ModifyBoost handlers tie at every getStat** (speed updates, getActionSpeed, Gyro/Electro
  Ball, calculateStat, accuracy); a fainted Pokémon is not active (no handlers). Confusion's onBeforeMove
  sets activeTarget to the confused Pokémon, so Unaware never changes a self-hit (its ties still draw).
  `[both · any gen · Ch]`
- **activeTarget moves**: setActiveMove sets the move's own target, then hitStepAccuracy and
  getSpreadDamage set each target in turn; a Substitute's damage (TryPrimaryHit, before getSpreadDamage)
  keeps the last target the accuracy step set. Unaware acts only on hits on it. `[both · any gen · Ch]`
- **runStatusImmunity runs an Immunity event once the type check passes** (sandstorm damage, setStatus,
  every addVolatile, Yawn, tryTrap). Only Dig's/Dive's volatile and Magnet Rise's tie. addVolatile on a
  volatile already there goes straight to onRestart or fails: no Immunity or TryAddVolatile event, no
  draw. twoturnmove's onStart adds the move's own volatile: two TryAddVolatile events per charge.
  Linked volatiles (Mean Look's `trapper` on its user; the priority-charge volatiles of Focus Punch, Beak
  Blast, Chilly Reception) also go through addVolatile. `[both · any gen · Ch]`
  - *Superseded:* the "KNOWN GAP: tryTrap's Immunity event not modelled" is closed: both engines' end-of-
    turn TrapPokemon now runs it (`turn/flow.rs`, "Each handler that traps calls tryTrap").
- **endTurn runs DisableMove then TrapPokemon for each active Pokémon**: its trapping volatiles (trapped,
  partiallytrapped, octolock, noretreat, ingrain) tie and draw. `[both · any gen · Ch]`
- **DamagingHit handlers run left to right** (compareLeftToRightOrder), no speed shuffle.
  **priorityEvent (RedirectTarget)** sorts with compareRedirectOrder, no shuffle: priority, speed, then
  the holder's abilityState.effectOrder, which every setAbility (Transform, Skill Swap, Trace, Mega
  Evolution) renews (`Side::ability_order`). `[both · any gen · Ch]`
- **A move's own handler for an event its source effect runs** (`onEffect`: False Swipe's onDamage) joins
  the target's handlers in the sort, at its own priority. `[both · any gen · Ch]`
- **A suppressed item's handlers still join the sort**: runEvent gathers them and skips them only after
  sorting, so they take part in speed-tie shuffles (`Battle::held_item`). `[both · any gen · Ch]`
- **runEvent('SideConditionStart')** runs for every new side condition (not a restart such as a second
  Spikes layer), gathering the side's actives' handlers (Wind Power, Wind Rider): two equally fast holders
  draw whatever the condition. `[all · g9 · Ch if Wind Rider/Power enter]`
- **`random(2, 5)` and `sample([2, 3, 3])` are both one draw of random(3)**: a Champions/base difference
  in a value need not be one in the draws (Rest's sleep). `[both · any gen · Ch]`

## 4. Switching, replacements, hazards and slot conditions

- **Each chosen switch runs its own SwitchIn event**; only replacements after faints (instaswitch, order
  3) and the leads share one, which is where SwitchIn priority (Unnerve's 1) and speed order between
  Pokémon show. `[both · any gen · Ch]`
- **Hazards** are side conditions with SwitchIn handlers. runSwitch batches only switch-ins queued
  together; a switch action's runSwitch runs before the next switch action. Within a batch, Pokémon go in
  speed order, each's handlers by sub-order (slot conditions like Healing Wish, then side conditions in
  the order set), faints processed after each and a fainted Pokémon's handlers skipped. Stealth Rock:
  floor(maxhp * 2^typeMod / 8); Spikes: floor([0,3,4,6][layers] * maxhp / 24); both at least 1. Toxic
  Spikes and Sticky Web come from the foe in slot a (Safeguard applies). `[both · g9/Ch · Ch]`
- **switchIn runs the outgoing Pokémon's ability End before Baton Pass copies volatiles**: one its End
  removes (Unburden's `unburden`) never passes. Baton Pass passes stages and every volatile without
  noCopy (`baton_pass_state` in `turn/mod.rs`): check noCopy for each new volatile
  (`Dex.mod('champions').conditions.get(id).noCopy`). Gastro Acid passed by Baton Pass drops off a
  `cantsuppress` ability (its onCopy). `[both · any gen · Ch]`
- **A selfSwitch move succeeds whenever its side has someone to switch in** (moveHit's combineResults):
  Chilly Reception switches even when its snow fails. `[both · g9 · Ch]`
- **`switchFlag` is `true`** (Emergency Exit, Eject Button, Eject Pack, checkFainted) **or a move id**
  (U-turn, Baton Pass, Shed Tail, Chilly Reception): Eject Pack's onUseItem only refuses while some active
  has `switchFlag === true`, so a U-turn user's own Eject Pack still goes (`Pokemon::switch_flag_true`).
  `[all · g8+ · Ch if Eject Pack enters]`
- **Eject Button checks the same `switchFlag === true` on every active Pokémon**, not only another button
  this event: an attacker's Emergency Exit from its own recoil (or Rough Skin, Rocky Helmet) is set before
  the target's AfterMoveSecondary, so the button stays. A target's own Emergency Exit runs after
  AfterMoveSecondary, so a spread move never meets it (`Battle::switch_flag_true_on_field`).
  `[both · g7+ · Ch]`
- **Slot conditions stay with the position** (`Side.slot_conditions`, dumped per position): Wish heals
  whoever holds it; Healing Wish heals the next arrival that needs it (switch-in or Ally Switch). Revival
  Blessing's request lists fainted teammates; a revived ally still in its position switches back in from
  the end of the queue, and is not active until that instaswitch (after the residual): heal, damage,
  boost and setStatus skip it. `[both · g9 · Ch]`
- **Ingrain stops Roar and Dragon Tail at hit time** (forceSwitch runs DragOut): no replacement drawn,
  and its null does not fail the move. `[both · any gen · Ch]`
- **`trapped` (Mean Look, Block, Jaw Lock, Spirit Shackle) is linked to a `trapper`** on its source:
  either leaving frees the other (the engine keeps the trapper's identity and derives `trapper` in the
  dump). Binding moves and Octolock are not linked: they stop trapping once their user is inactive and
  end silently at the next residual (also if it just switched in, activeTurns 0). No Retreat used while
  trapped adds no volatile, so it can be used again. A commanding Tatsugiri's and a commanded Dondozo's
  TrapPokemon set `trapped = true` directly (priority -11): not freed by Shed Shell, Ghosts too.
  `[both; Commander all · g9 · Ch]`
- **Leads are switched in before the start's endTurn**, so they have activeTurns 1 on turn 1: Speed
  Boost and Slow Start count from turn 1 for leads; only a mid-turn switch-in waits. `[both · any gen ·
  Ch]`
- **Showdown keeps every attackedBy entry and drops foes that left at the turn start**, which can uncover
  an older attacker for Metal Burst/Comeuppance (their retarget can then draw): `ActiveState.foe_hits`
  keeps each foe's latest hit, newest first. `[both · g9/Ch; gen 4 has its own list · Ch]`

## 5. Faints, the residual and the end of the battle

- **A target a hit knocks out keeps its status and handlers until faint messages**: it still takes part
  in the events after the hit (AfterMoveSecondary's sort). `[both · any gen · Ch]`
- **Residual (fieldEvent) processes faints after every handler that runs**, but not after one whose
  duration ran out (it ends instead) or whose holder fainted: Perish Song's faints wait for the next
  handler that runs (Tailwind's countdown), which also runs before the win is decided. When the battle
  ends inside a residual handler (Future Sight's KO), the residual stops. `[both · any gen · Ch]`
- **fieldEvent decrements the state it gathered**: a field state replaced mid-residual (a terrain set as
  Future Sight hits) is not counted down, but the old state's end still runs if its duration runs out
  (clearing whatever terrain is current). `[both · any gen · Ch]`
- **Destiny Bond needs each faint's move user** (the faint queue keeps it); a faint queued while faints
  are processed makes faintMessages check for a winner even when asked not to. Future Sight's KO does not
  trigger Destiny Bond. `[both · any gen · Ch]`
- **Soul-Heart's onAnyFaint runs after pokemonLeft counted the faint**: a holder whose last foe just
  fainted gets no boost. `[all · g7+ · not Ch]`
- **Heal and damage are at least 1 HP** for any positive fraction: with levels below 50 a max HP under 16
  makes `max_hp / 16` zero, which Champions never met. Write `(max_hp / n).max(1)`. `[all · any gen ·
  not Ch]`

## 6. Move flow: called, locked, two-turn moves and targets

- **run_move is runMove** (target, BeforeMove, PP, lastMove, then AfterMove with the move that ran) and
  **use_move is useMove/useMoveInner** (ModifyMove through MoveFail). A calling move (Sleep Talk) calls
  use_move for the called move: no PP, no lastMove, a random target, its result becomes
  moveThisTurnResult and AfterMove sees it. Sleep-usable moves pass slp's BeforeMove (the other
  BeforeMove handlers still run); a multi-hit move called by Sleep Talk keeps hitting asleep. Sleep Talk
  skips nosleeptalk and charge moves (Solar Beam has both); most two-turn moves have nosleeptalk, but
  Meteor Beam and Electro Shot only `charge`, so they test the charge rule. `[both · g9/Ch · Ch]`
- **A called move takes the caller's `ignoreAbility`** (useMoveInner), not its own: Sleep Talk calling
  Sunsteel Strike does not ignore abilities. `[both · any gen · Ch]`
- **A called move gets ModifyMove from the user's conditions**: Throat Chop, Heal Block and Gravity stop
  it there (BeforeMove only saw the calling move), ending the event before abilities' and items' handlers
  (no choice lock, no Mold Breaker). `[both · g9/Ch · Ch]`
- **Copycat / battle.lastMove** is set at the end of each move action (clearActiveMove) to the move used,
  the called one for Sleep Talk and Copycat; a move stopped at BeforeMove, by Focus Punch's callback or
  for lack of PP leaves it. A calling move's own hit goes on after the called move: Update, faint
  messages, Update (draws when actives tie). getRandomTarget for the called move reads it as written (Curse
  aims at a foe before turning at a non-Ghost user). `[both · any gen · Ch]`
- **`lastSuccessfulMoveThisTurn`** is set after every useMove in runMove, to null when the move did
  nothing: any move between Fusion Flare and Fusion Bolt clears it; one stopped at BeforeMove leaves it.
  `[all · g5+ · not Ch]`
- **Dancer copies only moves run through runMove** (the user's action, Instruct, not a copy) and reads
  `battle.activeMove` (a dance Metronome called counts); a copy stopped at BeforeMove runs
  clearActiveMove(true), leaving `battle.lastMove` as before the whole action. A Choice item locks a copy
  into the move by id. `[all · g7+ · Ch if Dancer enters]`
- **A queued action holds its move** (Showdown's action.move): read it with `aimed_move_data`, never from
  the move slots, which Transform (or reverting) changes (`Action::move_id`). `[both · any gen · Ch]`
- **The recharge turn runs a move Showdown does not have ('recharge')**: no category, type or target.
  Category checks see neither Status nor non-Status (Prankster does not raise it, Quick Draw rolls for
  it): see `showdown_category` in `turn/queue.rs`. `[both · any gen · Ch]`
- **Locked moves** (recharge, rampage, uproar) are queued at lastMoveTargetLoc; Recharge has no target
  type, so getTarget draws a random foe unless tracksTarget (Stalwart) keeps it. `[both · any gen · Ch]`
- **lockedmove** (Outrage, Thrash, Petal Dance, Raging Fury; added only when it hits): duration 2 and a
  hidden trueDuration of 2 or 3 (a draw at onStart); onRestart keeps the duration at 2 while trueDuration
  >= 2; residual counts both down (falling asleep ends it silently); AfterMove ends it on duration 1. Its
  end confuses (stopped by Misty Terrain) only if trueDuration <= 1, so a turn that hit nothing can end it
  early without confusion. Locked: one move, no switch, no PP, at lastMoveTargetLoc. `[both · g9/Ch ·
  Ch]`
- **Uproar**: 3 turns (no onRestart), residual order 28 sub-order 1, ends under Throat Chop, locks like
  lockedmove. Its onTryHit wakes every active; onAnySetStatus blocks sleep (Rest, Yawn, sleep moves).
  `[both · g9/Ch · Ch]`
- **Two-turn moves**: the charge turn adds twoturnmove (2 turns, one move, no target, no switch) and the
  move's own volatile with its targetLoc; the attack turn spends no PP. twoturnmove's targetLoc is
  lastMoveTargetLoc for a direct use, the redirected target's loc for a called move. Semi-invulnerable
  Pokémon (Fly, Bounce, Dig, Dive, Phantom Force) are missed by all but a few moves (Invulnerability,
  before TryHit) and escape terrain effects, Perish Song and, for Dig and Dive, sandstorm.
  `[both · g9/Ch · Ch]`
- **Priority-charge actions** (Chilly Reception, Focus Punch, Beak Blast; order 107) and Counter/Mirror
  Coat's beforeTurnMove (order 5) resolve without a target location: a single-target move draws a random
  target in doubles before the move's own action. Metal Burst and Comeuppance aim with onModifyTarget.
  queue.insertChoice/changeAction resolve "not mid-turn": a re-queued move brings these actions, each
  drawing a target. `[both · any gen · Ch]`
- **Future Sight** (futuremove slot condition): onTry sets it on the target's position (fails if one is
  pending, even the turn it hits; otherwise succeeds with no accuracy check) to hit at residual order 3
  at the end of the turn after next. It hits whoever holds the position then (not a fainted one, not its
  own user), as the user (active or not, fainted or not) through trySpreadMoveHit(notActive), whose
  setActiveMove makes the user activePokemon (Mega Sol sees it): Invulnerability, Psychic immunity,
  accuracy, hit; Protect and Endure removed first. Counts for Rage Fist; getMoveTargets keeps a fainted
  ally as its target. futuremove's onEnd runs Life Orb's recoil for an active holder, even on a miss, and
  applies its user's ability if still active: Infiltrator makes it infiltrate (a sleek bug, fixed; moved
  both fingerprints from e065f7e698b26b54 to 441d437d11dfd682), and from gen 6 Normalize makes it
  Normal-type with no typeChangerBoosted. `[both · g9/Ch; Normalize g6+ · Ch]`
- **Dragon Darts' smartTarget** goes false on every Protect variant and Follow Me/Rage Powder, and on a
  failed check (immunity, a miss): both hits then go to one target (Rage Fist counts two). `[both · g8+ ·
  Ch]`
- **Disable can take a called move the Pokémon does not know**; it stops it when it goes on
  (`Locks::disable_called`). Gigaton Hammer (cantusetwice) is disabled while it is lastMove. Imprison
  disables "hidden": the last active on its side is shown such moves as usable, so when it must Struggle
  Showdown checks its first move's target (`slot_options`). Instruct fails on a Pokémon focusing or
  heating up. `[both · g9/Ch · Ch]`
- **moveThisTurnResult** (Stomping Tantrum, Temper Flare): BeforeMove's false, no PP, a failed Try,
  TryMove or PrepareHit, immunity, a miss, Psychic Terrain's block (TryHit null becomes false) and a field
  or side move that changed nothing all fail; a recharge turn (null) and a move stopped only by Protect or
  the guards (NOT_FAIL) do not (`ActiveState.move_failed`). Truant's onStart tells undefined (no move
  yet: `MoveResult::None`) from null (`MoveResult::Null`); useMove clears it to undefined, so Truant given
  during its own move (Role Play) gets `truant`; mustrecharge's onBeforeMove removes it.
  `[both; Truant all · g9/Ch · Ch]`
- **Side-condition (allySide) and field (all) moves skip accuracy and the hit loop.** A move's own
  onTryHit runs inside spreadMoveHit; Protect-like blocks run in the TryHit step. `[both · any gen · Ch]`
- **Sketch's single PP is spent even when it fails**; pledges and Sketch replace move slots, so a scripted
  move index can point at another move after Mimic or Sketch. `[all · any gen · not Ch]`
- **Curse.** Base: a `normal` move whose onModifyMove makes a Ghost's Curse `randomNormal` with no target
  or an ally target: a chosen foe sticks, an ally location becomes a random foe. Champions:
  resolveAction sets a non-Ghost user's Curse to target `self` on the stored move (`Battle::move_data`
  returns a self-targeted copy; scenario scripts give it no target), a Curse resolved while a Ghost keeps
  `normal`, and that target kind sticks whatever the types become; the current types decide the effect
  (a Ghost's Curse at itself goes at a random foe). Trick-or-Treat's Curse glitch is moot in Champions.
  `[both · base vs Ch differ · Ch]`
- **A `mustpressure` move** (Tera Blast, Imprison) charges Pressure only when it has targets: a fainted
  target gives no targets and no pressure targets. In Reg M-C every such move targets the user or a side,
  so sleek cannot show it. `[all · g9 · not observable in M-C]`
- **Showdown gives every move 3 PP Ups**: max PP is pp * 8 / 5. `[both · g3+ · Ch]`

## 7. Secondaries, Sheer Force, Substitute and move results

- **Substitute (TryPrimaryHit) takes the hit in target order, before any other target's damage**, unless
  the move has `bypasssub` or targets its user: damage (capped at its HP) goes to it with recoil and drain
  (rounded up) at once; the target is left alone (no effects; secondaries roll but only self boosts land;
  no forced switch, DamagingHit or AfterHit) but counts as hit with 0 damage (Rage Fist, U-turn's switch,
  thaws). A status move fails against it. AfterSubDamage: Ice Spinner, Rapid Spin, Ceaseless Edge still
  run their after-hit effect at once if the user stands; AfterHit runs per damaged target. Moves with
  their own Substitute check in onHit (Defog) let `move.infiltrates` through without bypasssub.
  `[both · g9/Ch · Ch]`
- **A source's `onSource...` handlers run even when runEvent's target is null** (a Substitute's hit in
  secondaries): findEventHandlers adds them for any target. `[both · any gen · Ch]`
- **`secondary: {}`** (Ceaseless Edge, Stone Axe, for Sheer Force) still runs ModifySecondaries and rolls
  the empty secondary. `[both · g9 · Ch]`
- **Stench's and King's Rock's flinch are added at ModifyMove**: a Mummy or Wandering Spirit taking Stench
  away after the first hit of a multi-hit move leaves later hits rolling it. Was a sleek bug: fixed in
  both, with the "stench lost mid-move" scenario. `[both · g9/Ch · Ch]`
- **Sparkling Aria cures a burn only on a target its secondary reached** (Shield Dust and Covert Cloak keep
  it off), unless it hit more than one target. Was a sleek bug (Vivillon): fixed and ported
  (`sparkling_aria_hits`). `[both · g7+ · Ch]`
- **Flash Fire's onTryHit sets `move.accuracy = true`**: a spread move it absorbed cannot miss the other
  targets. `[both · any gen · Ch]`
- **A commanding Tatsugiri is no target in the champions mod** (Showdown 7aa073fb2): getMoveTargets and
  getSmartTargets leave it out before the hit, so a spread move at its Dondozo alone has no spread
  penalty, and a move left aimed at it has no target (no crash for High Jump Kick, unlike a miss). The
  base mods still list it and miss it at the Invulnerability step. `[both · g9 · Ch]`
- **Ghosts escape trapping only from gen 6** (Showdown fa76963dc, runTrappingImmunity): a rule of its own,
  no longer the type chart's `trapped` immunity, which every mod had inherited (gens 2-5's Ghosts were
  untrappable before); tryTrap runs no Immunity event. Gens 2-7 pass Mean Look's `trapped` by Baton
  Pass. `[both · any gen · Ch]`
- **A false DragOut fails a status phazing move** (`commanding`, `commanded`, a Sky Drop holder or
  target return false; Dynamax, Ingrain, Guard Dog, Suction Cups return null and do not).
  `[both · g5+ · Ch]`
- **A lock's source revived in place is not active**: Octolock's and a binding move's onResidual end
  them when the source is not `isActive`, and a Pokémon Revival Blessing brings back in the position it
  fainted in is not (until it switches in after the residual). `[both · g9 · Ch]`
- **The champions Flash Fire outlives its ability** (7aa073fb2): no onEnd, and its volatile boosts Fire
  moves whatever the holder's ability (Skill Swap, Gastro Acid, Mega Evolution keep it); `noCopy`, so
  Baton Pass drops it. The base mods' ends with the ability and checks it. `[both · g9 · Ch]`
- **MoveResult**: only charging turns, Double Shock/Burn Up's TryMove null, Protect blocks, Teatime's
  NOT_FAIL and recharge turns are `None`; other non-failures are Success. In the hit loop a NOT_FAIL
  (failed onHit heal) or a status move a Substitute stops is not a failure: it becomes 0 damage, the move
  succeeds, but such targets get no secondaries (a Substitute target still rolls). `[both · g9/Ch · Ch]`
- **getDamage starts with runImmunity on every hit**, not only the first: a type changed between hits
  (Disguise's bust undoing Soak) fails later hits, and the failed hit's empty targetsCopy is what
  gotAttacked and afterMoveSecondaryEvent see. `[all · g7+ · Ch]`
- **`getMoveHitData(move).typeMod` is only written by getDamage's modifyDamage**: fixed damage,
  damageCallback moves and OHKOs leave it 0, so Weakness Policy and Enigma Berry ignore them.
  `[all · g6+ · not in M-C's pool]`
- **A one-hit KO at a semi-invulnerable target** (only No Guard or Lock-On reach it) skips
  hitStepAccuracy's level and type checks: No Guard's Sheer Cold KOs an Ice type in the air. Was a sleek
  bug: fixed in both (`mutations/ohko-future-sight.json`). Lock-On makes even an OHKO hit (after its level
  and immunity checks); Minimize's flag moves never miss and deal double. AfterMove (Spit Up's stockpile,
  Charge ending) runs whether or not the move worked. `[both · g9/Ch · Ch]`
- **Multi-accuracy (Population Bomb) runs ModifyAccuracy after the stages, on the fractional value**
  (Gravity's 6840/4096 by Showdown's modify). runEvent applies a chained modifier only to a whole
  non-negative number, so a fractional value is left alone. `[both · g9 · Ch]`
- **Metal Burst's damageCallback returns 1.5x unrounded**: a Substitute can hold half points
  (`Volatiles.substitute` is in half points; the dump omits a fractional hp). Struggle's recoil is
  directDamage and does not set hurtThisTurn (Assurance); other damage does. `[both · any gen · Ch]`
- **Present's heal returns from getDamage before the crit and damage rolls**: no draws. `[all · any gen ·
  not Ch]`

## 8. Stats, types, formes and Transform

- **A confusion self-hit reads its stats through calculateStat** (getConfusionDamage, gen 9): the stages
  and ModifyBoost (Unaware) count, but no ModifyAtk or ModifyDef handler runs, so no sand or snow boost and
  no Mega Sol sun matter to it (the mega-sol-active-pokemon spec's note was once wrong about this).
  `[both · g9/Ch · Ch]`
- **Read stats through `Battle::stored_stat`** (ActiveState::stats), never the sheet: Speed Swap, Power
  Split, Guard Split and Power Trick change storedStats, which switching out recalculates. A forme change
  (setSpecies) resets the types, the stored stats and the cached speed (to the raw Speed stat).
  `[both · any gen · Ch]`
- **Attack-stat modifiers follow the move's category** (ModifyAtk even for Body Press), but the defending
  stat keeps its override (Psyshock -> ModifyDef). Weather stat boosts (sandstorm SpD, snow Def) use
  this.modify directly at priority 10, not chainModify: apply them before chaining abilities (Fur Coat) or
  items. `[both · any gen · Ch]`
- **Wonder Room**: calculateStat swaps the Def and SpD values (stages stay); its ModifyMove swaps Body
  Press's stat (Defense's value with Sp. Def's stage); getStat(unmodified) (Shell Side Arm) keeps the
  value and swaps the stage. `[both · g9/Ch · Ch]`
- **Types**: read through `Battle::types` (getTypes), not the species. setType replaces the types and
  clears ??? and addedType (Burn Up, Double Shock remove one until switching; Trick-or-Treat's and Forest's
  Curse's added type goes); addType replaces the added type; getTypes appends it; getTypes(true) (Reflect
  Type) leaves it out. frz lets Burn Up thaw only a Fire-type user. `[both · any gen · Ch]`
- **Transform**: the user takes the target's species (dumped), types (getTypes(true), with ??? and the
  added type), stored stats, stages, Focus Energy and Dragon Cheer, Rage Fist count, ability, and moves at
  min(5, pp) PP (moveSlot.used cleared); setSpecies leaves the cached speed at the new species' Speed from
  the user's own stat points. Fails on a fainted target, one behind a Substitute, or if either has
  transformed; Protect does not stop it. Read species, moves and PP through `species_of`, `moves_of`,
  `pp_of`/`pp_mut`. Encore, Disable and lastMove move to the slot holding the same move or are marked gone.
  `[both · g9/Ch · Ch]`
- **Disguise's busted forme is permanent** (`Pokemon::disguise_busted`) and shows in the dump's species.
  Showdown's `illusion` belongs to the Pokémon: only Illusion's handlers and fainting clear it, so a Mega
  Evolution that drops Illusion keeps the disguise (`kept_illusion`). `[both · g7+ · Ch]`
- **Smack Down** applies to Flying types (not under Ingrain or Gravity) and to Pokémon in Fly/Bounce
  (cancelled) or Magnet Rise (ended); Magnet Rise fails on a smacked Pokémon. `[both · any gen · Ch]`
- **Ability moves under No Ability**: Role Play and Entrainment fail between equal abilities, Skill Swap
  succeeds (gen 9 swaps equal ones too), Simple Beam gives Simple, Worry Seed gives Insomnia (wakes a
  sleeper at Update; fails on Insomnia before accuracy). Gastro Acid's volatile suppresses both and Baton
  Pass passes it. The changed ability is dumped and resets on switching out. Unobserved: Role Play's
  equal-ability failure. `[both · g9/Ch · Ch]`
- **A stat can be 0 outside Custom Games** (the nature's 16-bit cut), and JavaScript's x / 0 is Infinity:
  `>>> 0` makes it 0, Math.floor keeps it. `[all · g8- · not Ch]`

## 9. Abilities and items

- **`notransform` is per mod**: gen9predlc adds Orichalcum Pulse, Hadron Engine and Commander to the usual
  list (an Imposter copy of Koraidon gets no Attack boost there; in gen 9 it does). engine-all reads the
  flags from the mod's data (`Dex::notransform`), never a fixed list. `[all · g9predlc]`

- **Mold Breaker only ignores `breakable` abilities, and only while its user's move goes on**: a Mold
  Breaker's Fire Fang can burn a Thermal Exchange holder, whose Update still cures it. `[both · any gen · Ch]`
- **Neutralizing Gas suppresses from the moment its holder is active** (its `ending` starts unset), not
  from its SwitchIn handler, which only drops Illusions and Ends strong weathers. Its End (run even
  suppressed: singleEvent skips no End) restarts the others' abilities in speed order; a Gastro Acid End
  leaves it `ending`, so its End on fainting does nothing again. The engine resets ability_state on every
  End; Gastro Acid sets `ending` back. `[all · g8+ · Ch if it enters]`
- **Strong weathers' End acts only for its `source`**: a later second holder takes over when the source
  leaves; a non-source holder leaving changes nothing (even if another strong weather replaced its own).
  Protosynthesis and Booster Energy check `isWeather('sunnyday')`, not desolateland; Orichalcum Pulse,
  Flower Gift, Chlorophyll and the other holder's-weather checks read both suns and both rains through
  `weather_of(...).base()`. `[all · g6+ · not Ch (no primals in M-C)]`
- **Items**: `Pokemon::item` is one byte (dex index + 1). `Battle::item` gives the effect whose handlers
  run (none under Magic Room or off the field: ignoringItem); `Battle::held_item` the one held. runEvent
  skips a suppressed item's handlers except Start, SwitchIn and TakeItem, but fieldEvent('SwitchIn') runs
  each through singleEvent, which skips them (all but Start, TakeItem, SetAbility): an onAnySwitchIn or an
  onStart-as-SwitchIn of a suppressed item does not run, so Booster Energy under Magic Room or Klutz is
  never `started`; setItem's singleEvent('Start') (Trick) is not suppressed. `[both · any gen · Ch]`
  - *Superseded:* "moves with hasItem checks for items not supported yet (Light Clay, Terrain Extender,
    Heavy-Duty Boots, Mental Herb, Ability Shield)": Light Clay, Terrain Extender and Mental Herb are
    supported now (`crates/engine/src/support.rs`); Heavy-Duty Boots is not in M-C's pool.
- **An item handler may be `false`, not a function** (inert berries' `onEat: false`): singleEvent returns
  it, so `if (this.singleEvent('Eat', ...))` skips EatItem for them, while an item with no onEat returns
  true. Stuff Cheeks eats its berry even under Magic Room (eatItem(true) skips ignoringItem), and its
  onDisableMove reads getItem(), suppressed or not. `[all · g8+ · Ch: Stuff Cheeks and Magic Room are in M-C]`
- **Adrenaline Orb** tells `boost.atk === 0` (Attack already at -6, kept by getCappedBoost) from a boost
  deleted by Hyper Cutter or Mirror Armor, and goes off for the latter. `[all · g7+ · not Ch]`
- **A Fling user knocked out before the Update keeps its item** (Innards Out, a Jaboca Berry): fling's
  onUpdate runs before the faint messages and setItem('') refuses at 0 HP, while `lastItem`,
  `usedItemThisTurn` and AfterUseItem go ahead. `[both · g4+ · Ch since M-D]`
- **Mega Stones have Fling data (80) in Champions**, but their onTakeItem (also run for the receiver by
  Trick and Thief) stops Fling, Knock Off's boost and every take from their own species.
  `[both · Ch, g6-7 · Ch]`
- **Pending staleness**: Trick's and Switcheroo's setItem pass no source, so their staleness is internal;
  only Heal Pulse, Floral Healing, Skill Swap, Entrainment and a Leppa taken or flung make a Pokémon
  externally stale. `[all · random formats · not Ch]`
- **Baneful Bunker's poison names the move** (`getActiveMove('Baneful Bunker')`): effects keyed on
  `effectType === 'Move'` (Poison Puppeteer) treat it as a move's. `[all · g9 · Ch: Baneful Bunker is in M-C, Poison Puppeteer is not]`

## 10. The field: weather, pseudo-weathers, Gravity, rooms

- **Gravity**: grounds everyone, accuracy x6840/4096 (ModifyAccuracy, before stages), `gravity` moves
  disabled (DisableMove), stopped at BeforeMove (priority 6, sub-order 5 after Throat Chop and Heal Block)
  and at ModifyMove (a move Sleep Talk called): that false move makes useMoveInner draw a random foe before
  failing. Starting, it ends Fly and Bounce (cancelled) and Magnet Rise. Wonder Room and Magic Room end
  when used again. Field residual order 27: Trick Room 1, Gravity 2, Wonder Room 5, Magic Room 6.
  `[both · g9/Ch · Ch]`
- Pseudo-weather sorting, fieldEvent's countdown and Wonder Room's stat swap: see sections 3, 5 and 8.

## 11. Custom Games, levels and the validator

- **Custom Games set `battle: {trunc: Math.trunc}`**: trunc(num, bits) drops the bits there (no 13-bit
  speed, 16-bit nature or damage wrap). A behaviour pinned in a Custom Game says nothing about the wrap:
  test it in a plain format too (gen9anythinggoes: only Team Preview and the Endless Battle Clause). The
  battle rule `mathtrunc` marks them. `[all · any gen · not Ch]`
- **Showdown's battle never applies Adjust Level / Adjust Level Down / Default Level**: the validator
  does, and the Pokemon constructor takes `set.adjustLevel || set.level || 100`. The driver does not
  validate, so a set must arrive at its battle level (`formats::Format::validated_level`).
  `[all · any gen · not Ch]`
- **The Pokemon constructor rewrites the set it is given** (`set.ivs[stat] &= 30` in gens 1-2, clamps,
  defaults): copy a set before reusing it or recording its IVs (stats.js once tested nothing).
  `[all · g1-2 mainly · not Ch]`
- **Clauses are per format**: gen9ou and gen9doublesou have no Sleep Clause Mod (`!Sleep Clause Mod` with
  the validator's Sleep Moves Clause): test it in gen9ubers, the LC tiers (gen9doubleslc), NatDex or the
  random formats; `formats.json`'s battle_rules say which. `[all · g9 · not Ch]`

## 12. Gen-specific and Champions-specific

- **Champions' stats ignore the set's level** (stats from stat points; the battle still reads the level for
  the damage formula and Seismic Toss, and the validator's Adjust Level Down = 50 never reaches the
  driver): weaken an attacker with a weaker move; a Champions twin of a gen 9 scenario that orders Pokémon by level must order them by stat
  points. `[both · Ch]`
- **Champions' exported data only has the pool's moves** (no Tackle or Pound; Slash exists).
  `[sleek · Ch]`. engine-all reads the full dex per mod (`data/all/<mod>.json`).
- **Axe Kick's confusion lasts 3 to 5 moves**, not 2 to 5 (confusion's onStart reads sourceEffect).
  `[both · g9 · Ch]`
- **Gens 1-2**: SpA and SpD are separate stats with equal base stats; the HP DV, equal Special DVs and EVs,
  gender from the Atk DV and "no nature" are validator rules only, and the battle still applies a nature a
  gen 1-2 set carries. `[all · g1-2 · not Ch]`
- **Champions Curse, Mega Stone Fling, Mega Evolution renewing effectOrder, kept_illusion**: sections 6, 8,
  9 and 3.
- **A Champions bug found by engine-all's sweeps is fixed in `crates/engine` first**, with its scenario and
  mutation specs in both crates (Stench mid-move, Sparkling Aria, No Guard OHKO, Future Sight's
  Infiltrator). A fix that moves sleek's fingerprint (`tests/fingerprint.rs`) needs a fresh sweep of
  both engines.

## 13. Engine state and data

- **sleek's Battle must stay within 1,024 bytes** (`battle::tests`, which holds it at 992: raise that bound
  when new state needs the 32 free bytes): Action keeps its flags in one byte,
  foe hits are 4 bytes and 2 per slot. Measure with `std::mem::size_of` before adding state; repack first
  and confirm with `tests/fingerprint.rs` (ignored by default: run `--release -- --ignored`) that
  behaviour is unchanged. `[sleek]`
  - engine-all has no such cap: its size test records growth (1,856 bytes) as a sign of state in the
    wrong place (`crates/engine-all/src/battle.rs`).
- **The oracle runs Showdown in Bun when installed**; `NODE=node` forces Node (try it if a mismatch looks
  like a runtime quirk). `[both]`

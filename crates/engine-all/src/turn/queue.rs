//! The action queue: resolving actions, their speed, and sorting.

use super::*;

impl Battle {
    /// Fills in an action's target, priority and speed (`resolveAction` + `getActionSpeed`).
    pub(super) fn resolve(&mut self, action: Action) -> Action {
        self.resolve_with(action, false)
    }

    /// [`Battle::resolve`], `cached` as for [`Battle::get_action_speed`].
    pub(super) fn resolve_with(&mut self, action: Action, cached: bool) -> Action {
        self.resolve_action(action, cached, true)
    }

    /// `resolveAction` with or without its `getActionSpeed` (gen 7's `deferPriority`: a Mega
    /// Evolving Pokémon's move gets no priority or speed until the Mega Evolution has run).
    pub(super) fn resolve_action(
        &mut self,
        mut action: Action,
        cached: bool,
        speed: bool,
    ) -> Action {
        let side = usize::from(action.side);
        match action.kind {
            ActionKind::Move | ActionKind::BeforeTurnMove | ActionKind::PriorityChargeMove => {
                let data = self.move_data(side, action.pokemon, action.move_slot);
                // Champions' resolveAction aims a non-Ghost user's Curse at itself; the base game
                // leaves it a `normal` move, which may draw a random foe below.
                if data.script == Script::Curse
                    && data.target == MoveTarget::SelfTarget
                    && self.champions()
                {
                    action.set(Action::SELF_CURSE, true);
                }
                if action.move_slot < 4 {
                    action.move_id =
                        self.moves_of(side, action.pokemon)[usize::from(action.move_slot)];
                } else if action.move_slot == CALLED {
                    // A move a calling move used (an uproar or a rampage it started goes on): its
                    // slot state can be cleared (by fainting) while the action waits.
                    action.move_id = self.st(side, action.pokemon).called_move;
                }
                // FractionalPriority, as a move action is resolved (before its random target): at
                // the turn's start, and again for one Encore re-queues or Instruct adds (both
                // resolve as at the turn's start). Stall's and Lagging Tail's (and Full
                // Incense's) are a flat -0.1; then Quick Draw's (onFractionalPriorityPriority -1)
                // rolls 3 in 10 for a non-Status move, +0.1; Mycelium Might's (-1) makes a Status
                // move -0.1.
                // Gen 4's (data/mods/gen4): Lagging Tail and Full Incense -0.2 (priority 1), then
                // Stall -0.1 unless lower already; Quick Claw and Custap Berry act at BeforeTurn
                // instead (`before_turn_gen4`).
                if action.kind == ActionKind::Move && self.rules.generation <= 4 {
                    if self.item(side, action.pokemon) == ItemEffect::LaggingTail {
                        action.set_fraction(-2);
                    } else if self.ability(side, action.pokemon) == Ability::Stall {
                        action.set_fraction(-1);
                    }
                } else if action.kind == ActionKind::Move {
                    if self.item(side, action.pokemon) == ItemEffect::LaggingTail {
                        action.set(Action::FRACTION_DOWN, true);
                    }
                    let status_move = showdown_category(data) == Some(Category::Status);
                    let mycelium = self.ability(side, action.pokemon) == Ability::MyceliumMight;
                    match self.ability(side, action.pokemon) {
                        Ability::QuickDraw
                            if showdown_category(data) != Some(Category::Status)
                                && self.rng.chance(3, 10) =>
                        {
                            action.set(Action::FRACTION_UP, true);
                            action.set(Action::FRACTION_DOWN, false);
                        }
                        Ability::Stall => action.set(Action::FRACTION_DOWN, true),
                        Ability::MyceliumMight if status_move => {
                            action.set(Action::FRACTION_DOWN, true)
                        }
                        _ => {}
                    }
                    // Quick Claw's (-2, last): unless the fraction is already up, rolls 1 in 5 to
                    // make it +0.1 (even over Stall's -0.1). Custap Berry's (-2 too; one item, so
                    // no tie): unless it is up, a holder in a pinch eats it for +0.1. Neither for
                    // a Mycelium Might holder's Status move.
                    let mycelium_status = status_move && mycelium;
                    let up = match self.item(side, action.pokemon) {
                        ItemEffect::QuickClaw => {
                            !action.has(Action::FRACTION_UP)
                                && !mycelium_status
                                && self.rng.chance(1, 5)
                        }
                        ItemEffect::Berry(Berry::Custap) => {
                            !action.has(Action::FRACTION_UP)
                                && !mycelium_status
                                && self.in_pinch(side, action.pokemon)
                                && self.eat_item(side, action.pokemon, false)
                        }
                        _ => false,
                    };
                    if up {
                        action.set(Action::FRACTION_UP, true);
                        action.set(Action::FRACTION_DOWN, false);
                    }
                }
                let aim = self.aimed_move_data(&action);
                if action.target == 0
                    && let Some(loc) = self.random_target_loc(side, action.pokemon, aim.target)
                {
                    action.target = loc;
                }
                action.original_target = self
                    .at_loc(side, action.target)
                    .map_or(0, |(s, p)| (1 + s * MAX_TEAM + usize::from(p)) as u8);
                if action.kind == ActionKind::Move {
                    action.priority = self.gen1_action_priority(side).unwrap_or(data.priority);
                }
            }
            // resolveAction for gen 4's Custap event: a move with no target location draws one.
            ActionKind::Custap => {
                let aim = self.aimed_move_data(&action);
                if action.target == 0
                    && let Some(loc) = self.random_target_loc(side, action.pokemon, aim.target)
                {
                    action.target = loc;
                }
            }
            ActionKind::Switch | ActionKind::InstaSwitch | ActionKind::RevivalBlessing => {
                let mon = self.mon_mut(side, action.pokemon);
                action.set(Action::BATON_PASS, mon.baton_pass_flag());
                action.set(Action::SHED_TAIL, mon.shed_tail_flag());
                action.set(
                    Action::FROM_MOVE,
                    mon.switch_flag() && !mon.switch_flag_true(),
                );
                mon.set_switch_flag(false);
            }
            _ => {}
        }
        if speed {
            self.get_action_speed(&mut action, cached);
        }
        action
    }

    /// `getActionSpeed`. For a move, Showdown first finds the move's target to run priority
    /// modifiers, which draws a random target when the chosen one is gone or the move has none.
    /// `cached`: [`Battle::update_speed`] has just run, found no Unaware ties and nothing has
    /// changed since (a random target draws only), so an active Pokémon's speed event is its
    /// cached speed.
    pub(super) fn get_action_speed(&mut self, action: &mut Action, cached: bool) {
        let side = usize::from(action.side);
        if action.kind == ActionKind::Move {
            let data = self.aimed_move_data(action);
            self.get_target(side, action.pokemon, data, action.target);
            // A Max Move's priority is its own (Max Guard's +4, the others' 0), and so are the
            // ModifyPriority handlers it meets (getActiveMaxMove of the move as written); a
            // Z-Move's likewise (a status move's Z-Move is the move itself).
            let data = if action.max && action.move_slot < STRUGGLE {
                self.max_move_data(side, action.pokemon, data, data.move_type)
            } else if action.z {
                self.chosen_z_move(side, action.pokemon, data)
            } else {
                data
            };
            // ModifyPriority: Grassy Glide. Gen 6+ also gives the move itself this priority, which
            // Quick Guard, Psychic Terrain and Upper Hand read from the action.
            action.priority = self.gen1_action_priority(side).unwrap_or(data.priority);
            if data.script == Script::GrassyGlide
                && self.field.terrain == Terrain::Grassy
                && self.grounded(side, action.pokemon)
            {
                action.priority += 1;
            }
            // runEvent('ModifyPriority'): Prankster's +1 for a Status move, which also marks the
            // move pranksterBoosted (never unmarked); Gale Wings' +1 for a Flying move at full HP;
            // Triage's +3 for a healing move.
            let mon = self.mon(side, action.pokemon);
            match self.ability(side, action.pokemon) {
                Ability::Prankster if showdown_category(data) == Some(Category::Status) => {
                    action.priority += 1;
                    action.set(Action::PRANKSTER, true);
                }
                // Gen 6's (data/mods/gen6/abilities.ts) at any HP.
                Ability::GaleWings
                    if data.move_type == Type::Flying
                        && (mon.hp == mon.max_hp() || self.rules.generation <= 6) =>
                {
                    action.priority += 1;
                }
                // Triage's +3 for a healing move.
                Ability::Triage if data.flags.has("heal") => action.priority += 3,
                _ => {}
            }
        }
        action.speed = if !action.kind.has_pokemon() {
            1
        } else if self.rules.generation <= 4
            && action.kind == ActionKind::Move
            && action.fraction() < 0
        {
            // Gen 4: a move with a lowered fractional priority (Stall, Lagging Tail, Full
            // Incense) goes in reverse speed order, `-getStat('spe')`, Trick Room or not.
            if !cached {
                self.speed_stat_ties((side, action.pokemon));
            }
            -(self.stat_speed(side, action.pokemon) as i16)
        } else if cached
            && let Some(slot) = self.slot_of(side, action.pokemon)
            && !self.mon(side, action.pokemon).fainted()
        {
            self.sides[side].slots[slot].speed
        } else {
            self.speed_event(side, action.pokemon) as i16
        };
    }

    /// The rest of a calling move's own hit (Sleep Talk, Copycat) once its onHit has used the
    /// called move: the hit loop's Update, faint messages and the Update after it.
    /// (Gen 3's tryMoveHit returns before any of it for a status move's hit.)
    pub(super) fn calling_move_hit_ends(&mut self, side: usize, user: u8) {
        if self.rules.generation <= 3 {
            return;
        }
        self.update();
        self.faint_messages(self.mon(side, user).hp == 0);
        self.update();
    }

    /// The move an action aims with: Champions fixes Curse's target when the action is resolved
    /// (`self` for a user that is not a Ghost type), so a Curse aims as it was resolved, whatever
    /// the user's types are by the time it acts.
    pub(super) fn aimed_move_data(&self, action: &Action) -> &'static MoveData {
        let side = usize::from(action.side);
        let data = match action.move_id {
            Some(id) => self.dex().move_data(id),
            None => self.move_data(side, action.pokemon, action.move_slot),
        };
        if data.script != Script::Curse {
            return data;
        }
        let dex = self.dex();
        if action.has(Action::SELF_CURSE) {
            dex.self_curse.as_ref().expect("Curse is in the pool")
        } else {
            dex.move_data(dex.move_id("curse").expect("Curse is in the pool"))
        }
    }

    /// Showdown's `speedSort` on the queue: a selection sort that shuffles each group of ties.
    pub(super) fn sort_queue(&mut self) {
        // Already strictly in order: `speed_sort` would change nothing and draw nothing.
        if self.queue.strictly_sorted() {
            return;
        }
        let (mut list, len) = self.queue.unpacked();
        speed_sort(&mut self.rng, &mut list[..len], compare_priority);
        self.queue.replace(&list[..len]);
    }

    /// Showdown's `insertChoice`: place an action among equals without re-sorting the rest.
    /// resolveAction (not mid-turn) puts a move's before-turn action (Counter, Mirror Coat) and
    /// then its priority-charge action (Focus Punch, Beak Blast, Chilly Reception) in front,
    /// resolved in that order before the move, and all go in together where the first belongs.
    pub(super) fn insert_action(&mut self, action: Action) {
        if action.kind.has_pokemon() {
            let (side, pokemon) = (usize::from(action.side), action.pokemon);
            let speed = self.speed_event(side, pokemon) as i16;
            self.st_mut(side, pokemon).speed = speed;
        }
        let script = (action.kind == ActionKind::Move).then(|| {
            self.move_data(usize::from(action.side), action.pokemon, action.move_slot)
                .script
        });
        // Gen 4's Focus Punch has a beforeTurnCallback, not a priorityChargeCallback: a
        // before-turn action with its target (data/mods/gen4/moves.ts).
        let gen4_focus = script == Some(Script::FocusPunch) && self.rules.generation <= 4;
        // (Gens 1-2's Counter and Mirror Coat have no beforeTurnCallback: data/mods/gen2/moves.ts.)
        let counter = script == Some(Script::Counter) && self.rules.generation >= 3;
        let before = (counter || script == Some(Script::Pursuit) || gen4_focus).then(|| {
            self.resolve(Action {
                kind: ActionKind::BeforeTurnMove,
                ..action
            })
        });
        let charge = (matches!(
            script,
            Some(
                Script::ChillyReception
                    | Script::FocusPunch
                    | Script::BeakBlast
                    | Script::ShellTrap
            )
        ) && !gen4_focus)
            .then(|| {
                self.resolve(Action {
                    kind: ActionKind::PriorityChargeMove,
                    target: 0,
                    ..action
                })
            });
        let main = self.resolve(action);
        let actions = [charge, before, Some(main)];
        let action = charge.or(before).unwrap_or(main);
        let mut first = None;
        let mut last = None;
        for (i, current) in self.queue.iter().enumerate() {
            let compared = compare_priority(&action, &current);
            if compared <= 0 && first.is_none() {
                first = Some(i);
            }
            if compared < 0 {
                last = Some(i);
                break;
            }
        }
        match first {
            None => actions
                .into_iter()
                .flatten()
                .for_each(|a| self.queue.push(a)),
            Some(first) => {
                let last = last.unwrap_or(self.queue.len());
                let index = if first == last {
                    first
                } else {
                    self.rng.random_range(first as u32, last as u32 + 1) as usize
                };
                for (i, a) in actions.into_iter().flatten().enumerate() {
                    self.queue.insert(index + i, a);
                }
            }
        }
    }

    /// Gen 4's onBeforeTurn of Quick Claw (a 1 in 5 roll, whether or not the holder will move)
    /// and Custap Berry (at a quarter of max HP or less, half with Gluttony as its ability):
    /// with a move action of its own and another Pokémon's move action in the queue, the
    /// holder gets a `Custap` event action at its move's priority plus a tenth
    /// (data/mods/gen4/items.ts), inserted as insertChoice does.
    pub(super) fn before_turn_gen4(&mut self, side: usize, pokemon: u8) {
        let goes = match self.item(side, pokemon) {
            ItemEffect::QuickClaw => self.rng.chance(1, 5),
            ItemEffect::Berry(Berry::Custap) => {
                let mon = self.mon(side, pokemon);
                let (hp, max_hp) = (u32::from(mon.hp), u32::from(mon.max_hp()));
                4 * hp <= max_hp
                    || 2 * hp <= max_hp && self.st(side, pokemon).ability == Ability::Gluttony
            }
            _ => false,
        };
        let Some(index) = self.queued_move_index(side, pokemon).filter(|_| goes) else {
            return;
        };
        let other = self.queue.iter().any(|a| {
            a.kind == ActionKind::Move && (usize::from(a.side), a.pokemon) != (side, pokemon)
        });
        if !other {
            return;
        }
        let moving = self.queue.get(index);
        let mut event = Action {
            kind: ActionKind::Custap,
            ..moving
        };
        event.set_fraction(moving.fraction() + 1);
        self.insert_action(event);
    }

    /// Gen 7's re-sort after Mega Evolution: the Pokémon's move action leaves the queue and
    /// `insertChoice` (mid-turn: no priority-charge or before-turn actions) puts it back by
    /// its speed now, among equals at a random place.
    pub(super) fn requeue_after_mega(&mut self, side: usize, pokemon: u8) {
        let Some(i) = (0..self.queue.len()).find(|&i| {
            let a = self.queue.get(i);
            a.kind == ActionKind::Move && usize::from(a.side) == side && a.pokemon == pokemon
        }) else {
            return;
        };
        let action = self.queue.get(i);
        self.queue.remove(i);
        let speed = self.speed_event(side, pokemon) as i16;
        self.st_mut(side, pokemon).speed = speed;
        // resolveAction keeps the target it already has: only the priority and speed are
        // worked out now.
        let mut action = action;
        self.get_action_speed(&mut action, false);
        let mut first = None;
        let mut last = None;
        for (i, current) in self.queue.iter().enumerate() {
            let compared = compare_priority(&action, &current);
            if compared <= 0 && first.is_none() {
                first = Some(i);
            }
            if compared < 0 {
                last = Some(i);
                break;
            }
        }
        match first {
            None => self.queue.push(action),
            Some(first) => {
                let last = last.unwrap_or(self.queue.len());
                let index = if first == last {
                    first
                } else {
                    self.rng.random_range(first as u32, last as u32 + 1) as usize
                };
                self.queue.insert(index, action);
            }
        }
    }

    /// `getActionSpeed` as an event: `getStat('spe')` runs ModifyBoost for an active Pokémon
    /// (a fainted one is no longer active), where Unaware's handlers tie (see
    /// [`Battle::unaware_ties`]).
    pub(super) fn speed_event(&mut self, side: usize, pokemon: u8) -> i32 {
        self.speed_stat_ties((side, pokemon));
        self.action_speed(side, pokemon)
    }

    /// The draws of `getStat('spe')` for an active Pokémon that has not fainted: ModifyBoost's
    /// (Unaware's ties, see [`Battle::unaware_ties`]), then ModifySpe's, where Tailwind's and
    /// the swamp's onModifySpe tie with both up on the Pokémon's side (side conditions both:
    /// sub-order 4, no priority, no speed), a shuffle of two. Their order changes nothing (2 and
    /// 0.25 chain exactly), so it is one draw that nothing reads.
    pub(super) fn speed_stat_ties(&mut self, (side, pokemon): (usize, u8)) {
        self.unaware_ties((side, pokemon));
        if self.side_speed_ties(side)
            && self.slot_of(side, pokemon).is_some()
            && !self.mon(side, pokemon).fainted()
        {
            self.rng.skip(2);
        }
    }

    /// Whether `side`'s ModifySpe side-condition handlers tie: Tailwind and the swamp both up
    /// (see [`Battle::speed_stat_ties`]).
    pub(super) fn side_speed_ties(&self, side: usize) -> bool {
        self.sides[side].tailwind > 0 && self.sides[side].grass_pledge > 0
    }

    /// `getActionSpeed`: [`Battle::stat_speed`], then negated under Trick Room (Champions) or
    /// turned and truncated to 13 bits (the base game).
    pub(crate) fn action_speed(&self, side: usize, pokemon: u8) -> i32 {
        let speed = self.stat_speed(side, pokemon) as i32;
        let trick_room = self.field.trick_room > 0;
        if self.rules.generation <= 4 {
            // Gens 3 and 4's (data/mods/gen4, gen3 scripts.ts): no 13 bits, negated under Trick
            // Room; gen 3's Quick Claw holder 65535 while the turn's roll is set (here 16383, the
            // queue's 15-bit maximum: above any speed, and holders tie as Showdown's do).
            if self.quick_claw_roll && self.item(side, pokemon) == ItemEffect::QuickClaw {
                return 16_383;
            }
            return if trick_room { -speed } else { speed };
        }
        if self.champions() {
            if trick_room { -speed } else { speed }
        } else {
            // The base game: 10000 - speed under Trick Room, then `trunc(speed, 13)` either way,
            // so speeds above 8191 wrap (under Trick Room, those below 1809 do). A Custom Game's
            // `battle.trunc` is Math.trunc, which ignores the 13 bits.
            let speed = if trick_room { 10_000 - speed } else { speed };
            if self.rules.math_trunc() {
                speed
            } else {
                speed % 8192
            }
        }
    }

    /// `getStat('spe')`: Speed after its stage and the `ModifySpe` modifiers, which only an
    /// active Pokémon that has not fainted has, capped at 10000 (what Gyro Ball and Electro Ball
    /// compare).
    pub(crate) fn stat_speed(&self, side: usize, pokemon: u8) -> u32 {
        // Gen 1's getStat: the modified Speed (stage and paralysis already in it).
        if self.rules.generation == 1 {
            return u32::from(match self.slot_of(side, pokemon) {
                Some(slot) => self.sides[side].slots[slot].modified[stat::SPE - stat::ATK],
                None => self.fresh_state(side, pokemon).modified[stat::SPE - stat::ATK],
            });
        }
        // Gen 2's getStat (data/mods/gen2/scripts.ts): its stage table, paralysis /4.
        if self.rules.generation == 2 {
            if self.slot_of(side, pokemon).is_some() {
                return self.gen2_get_stat((side, pokemon), stat::SPE, false, false);
            }
            let speed = self.stored_stat(side, pokemon, stat::SPE);
            return if self.mon(side, pokemon).status == Status::Paralysis {
                (speed / 4).max(1)
            } else {
                speed
            };
        }
        let mon = self.mon(side, pokemon);
        // The slot, ability and item are looked up once (each lookup finds the slot again).
        let slot = self.slot_of(side, pokemon);
        let spe = match slot {
            Some(slot) => u32::from(self.sides[side].slots[slot].stats[stat::SPE - stat::ATK]),
            None => self.stored_stat(side, pokemon, stat::SPE),
        };
        let state = slot.map_or(&NOT_ACTIVE, |slot| &self.sides[side].slots[slot]);
        let stage = if slot.is_some() {
            self.read_stage((side, pokemon), i32::from(state.boosts[4]))
        } else {
            i32::from(state.boosts[4])
        };
        let mut speed = calc::boosted_stat(spe, stage as i8);
        if !mon.fainted() && slot.is_some() {
            // ModifySpe: the ability's (Chlorophyll and Swift Swim 2 in sun or rain, Sand Rush
            // and Slush Rush 2 in sandstorm or snow, Surge Surfer 2 in Electric Terrain, Quick
            // Feet 1.5 with a status, Slow Start 0.5 while it counts), the unburden volatile's (2 without an item, unless the
            // ability is ignored; Unburden's End removes it, even before Baton Pass), the item's
            // (Choice Scarf 1.5, Iron Ball 0.5, Quick Powder 2), Tailwind's 2 and the swamp's 0.25 chain. Every
            // modifier is 0.25, 0.5, 1.5 or 2 and there are at most five, so they chain exactly in
            // any order, and a Pokémon's own handlers cannot tie (distinct sub-orders): no sort is
            // needed.
            // Paralysis (priority -101) then applies the modifier so far and halves, rounding
            // down, unless the Pokémon has Quick Feet.
            // Suppression only takes an ability away, so one that changes no speed (the slot's
            // own) is not looked up; nor is an item that changes none.
            let ability = if matches!(
                state.ability,
                Ability::Chlorophyll
                    | Ability::SwiftSwim
                    | Ability::SandRush
                    | Ability::SlushRush
                    | Ability::SurgeSurfer
                    | Ability::QuickFeet
                    | Ability::SlowStart
            ) {
                self.ability(side, pokemon)
            } else {
                Ability::NoAbility
            };
            let doubled = match ability {
                Ability::Chlorophyll => self.weather_is_sun((side, pokemon)),
                Ability::SwiftSwim => self.weather_is_rain((side, pokemon)),
                Ability::SandRush => self.weather() == Weather::Sand,
                Ability::SlushRush => self.weather().icy(),
                Ability::SurgeSurfer => self.field.terrain == Terrain::Electric,
                _ => false,
            };
            let item = match self.held_item(side, pokemon) {
                ItemEffect::ChoiceScarf
                | ItemEffect::IronBall
                | ItemEffect::PowerItem
                | ItemEffect::QuickPowder => self.item(side, pokemon),
                _ => ItemEffect::Other,
            };
            let mut modifier = calc::MOD_1;
            for (applies, next) in [
                (doubled, 2 * calc::MOD_1),
                (
                    ability == Ability::QuickFeet && mon.status != Status::None,
                    calc::MOD_1_5,
                ),
                (
                    state.volatiles.unburden
                        && mon.item().is_none()
                        && self.ability(side, pokemon) != Ability::NoAbility,
                    2 * calc::MOD_1,
                ),
                // Slow Start's 0.5 while its counter runs.
                (
                    ability == Ability::SlowStart && state.ability_state > 0,
                    calc::MOD_0_5,
                ),
                // Not while Dynamaxed.
                (
                    item == ItemEffect::ChoiceScarf && state.volatiles.dynamax == 0,
                    calc::MOD_1_5,
                ),
                (item == ItemEffect::IronBall, calc::MOD_0_5),
                (item == ItemEffect::PowerItem, calc::MOD_0_5),
                // Quick Powder's 2 for an untransformed Ditto (gen 4's, data/mods/gen4/items.ts:
                // for any Pokémon whose species is Ditto, one transformed into a Ditto too).
                (
                    item == ItemEffect::QuickPowder
                        && if self.rules.generation == 4 {
                            self.dex().species(self.species_of(side, pokemon)).name == "Ditto"
                        } else {
                            self.untransformed_ditto(side, pokemon)
                        },
                    2 * calc::MOD_1,
                ),
                (self.sides[side].tailwind > 0, 2 * calc::MOD_1),
                // The Protosynthesis or Quark Drive volatile's, for its boosted Speed (unless
                // the ability is ignored).
                (
                    state.volatiles.paradox_stat() == Some(stat::SPE)
                        && (self.gen9_predlc()
                            || self.ability(side, pokemon) != Ability::NoAbility),
                    calc::MOD_1_5,
                ),
                // The swamp's (a side condition's, as Tailwind's: with both up their handlers
                // tie, a shuffle at every Speed calculation, see [`Battle::speed_stat_ties`]).
                (self.sides[side].grass_pledge > 0, calc::MOD_1 / 4),
            ] {
                if applies {
                    modifier = calc::chain_modify(modifier, next);
                }
            }
            // Gen 4's paralysis chains 0.25 with the rest (data/mods/gen4/conditions.ts).
            let gen4_par = self.rules.generation <= 4
                && mon.status == Status::Paralysis
                && ability != Ability::QuickFeet;
            if gen4_par {
                modifier = calc::chain_modify(modifier, 1024);
            }
            if modifier != calc::MOD_1 {
                speed = calc::modify(speed, modifier);
            }
            // Gen 6's paralysis (data/mods/gen6/conditions.ts) quarters it.
            if mon.status == Status::Paralysis && ability != Ability::QuickFeet && !gen4_par {
                let kept = if self.rules.generation <= 6 { 25 } else { 50 };
                speed = speed * kept / 100;
            }
        }
        speed.min(10_000)
    }
}

/// A move's category as Showdown's handlers see it: the recharge turn runs a move that does not
/// exist and has none (so Prankster does not raise it, and Quick Draw rolls for it).
fn showdown_category(data: &MoveData) -> Option<Category> {
    (data.id != "recharge").then_some(data.category)
}

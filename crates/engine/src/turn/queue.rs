//! The action queue: resolving actions, their speed, and sorting.

use super::*;

impl Battle {
    /// Fills in an action's target, priority and speed (`resolveAction` + `getActionSpeed`).
    pub(super) fn resolve(&mut self, action: Action) -> Action {
        self.resolve_with(action, false)
    }

    /// [`Battle::resolve`], `cached` as for [`Battle::get_action_speed`].
    pub(super) fn resolve_with(&mut self, mut action: Action, cached: bool) -> Action {
        let side = usize::from(action.side);
        match action.kind {
            ActionKind::Move | ActionKind::BeforeTurnMove | ActionKind::PriorityChargeMove => {
                let data = self.move_data(side, action.pokemon, action.move_slot);
                if data.script == Script::Curse && data.target == MoveTarget::SelfTarget {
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
                // resolve as at the turn's start). Quick Draw's (onFractionalPriorityPriority -1)
                // rolls 3 in 10 for a non-Status move, +0.1; Stall's is a flat -0.1.
                if action.kind == ActionKind::Move {
                    match self.ability(side, action.pokemon) {
                        Ability::QuickDraw
                            if showdown_category(data) != Some(Category::Status)
                                && self.rng.chance(3, 10) =>
                        {
                            action.set(Action::FRACTION_UP, true);
                        }
                        Ability::Stall => action.set(Action::FRACTION_DOWN, true),
                        _ => {}
                    }
                    // Quick Claw's (-2, last): unless the fraction is already up, rolls 1 in 5 to
                    // make it +0.1 (even over Stall's -0.1).
                    if self.item(side, action.pokemon) == ItemEffect::QuickClaw
                        && !action.has(Action::FRACTION_UP)
                        && self.rng.chance(1, 5)
                    {
                        action.set(Action::FRACTION_UP, true);
                        action.set(Action::FRACTION_DOWN, false);
                    }
                }
                if action.target == 0
                    && let Some(loc) = self.random_target_loc(side, action.pokemon, data.target)
                {
                    action.target = loc;
                }
                action.original_target = self
                    .at_loc(side, action.target)
                    .map_or(0, |(s, p)| (1 + s * MAX_TEAM + usize::from(p)) as u8);
                if action.kind == ActionKind::Move {
                    action.priority = data.priority;
                }
            }
            ActionKind::Switch | ActionKind::InstaSwitch | ActionKind::RevivalBlessing => {
                let mon = self.mon_mut(side, action.pokemon);
                action.set(Action::BATON_PASS, mon.baton_pass_flag());
                action.set(Action::SHED_TAIL, mon.shed_tail_flag());
                mon.set_switch_flag(false);
            }
            _ => {}
        }
        self.get_action_speed(&mut action, cached);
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
            // ModifyPriority: Grassy Glide. Gen 6+ also gives the move itself this priority, which
            // Quick Guard, Psychic Terrain and Upper Hand read from the action.
            action.priority = data.priority;
            if data.script == Script::GrassyGlide
                && self.field.terrain == Terrain::Grassy
                && self.grounded(side, action.pokemon)
            {
                action.priority += 1;
            }
            // runEvent('ModifyPriority'): Prankster's +1 for a Status move, which also marks the
            // move pranksterBoosted (never unmarked); Gale Wings' +1 for a Flying move at full HP.
            let mon = self.mon(side, action.pokemon);
            match self.ability(side, action.pokemon) {
                Ability::Prankster if showdown_category(data) == Some(Category::Status) => {
                    action.priority += 1;
                    action.set(Action::PRANKSTER, true);
                }
                Ability::GaleWings if data.move_type == Type::Flying && mon.hp == mon.max_hp() => {
                    action.priority += 1;
                }
                _ => {}
            }
        }
        action.speed = if !action.kind.has_pokemon() {
            1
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
    pub(super) fn calling_move_hit_ends(&mut self, side: usize, user: u8) {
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
            Some(id) => Dex::get().move_data(id),
            None => self.move_data(side, action.pokemon, action.move_slot),
        };
        if data.script != Script::Curse {
            return data;
        }
        let dex = Dex::get();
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
        let before = (script == Some(Script::Counter)).then(|| {
            self.resolve(Action {
                kind: ActionKind::BeforeTurnMove,
                ..action
            })
        });
        let charge = matches!(
            script,
            Some(Script::ChillyReception | Script::FocusPunch | Script::BeakBlast)
        )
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

    /// `getActionSpeed` as an event: `getStat('spe')` runs ModifyBoost for an active Pokémon
    /// (a fainted one is no longer active), where Unaware's handlers tie (see
    /// [`Battle::unaware_ties`]).
    pub(super) fn speed_event(&mut self, side: usize, pokemon: u8) -> i32 {
        self.unaware_ties((side, pokemon));
        self.action_speed(side, pokemon)
    }

    /// `getActionSpeed` (Champions): Speed after its stage and the `ModifySpe` modifiers, which
    /// only an active Pokémon that has not fainted has, capped at 10000, then negated under Trick
    /// Room.
    pub(crate) fn action_speed(&self, side: usize, pokemon: u8) -> i32 {
        let mon = self.mon(side, pokemon);
        // The slot, ability and item are looked up once (each lookup finds the slot again).
        let slot = self.slot_of(side, pokemon);
        let spe = match slot {
            Some(slot) => u32::from(self.sides[side].slots[slot].stats[stat::SPE - stat::ATK]),
            None => self.stored_stat(side, pokemon, stat::SPE),
        };
        let state = slot.map_or(&NOT_ACTIVE, |slot| &self.sides[side].slots[slot]);
        let mut speed = calc::boosted_stat(spe, state.boosts[4]);
        if !mon.fainted() && slot.is_some() {
            // ModifySpe: the ability's (Chlorophyll and Swift Swim 2 in sun or rain, Sand Rush
            // and Slush Rush 2 in sandstorm or snow, Surge Surfer 2 in Electric Terrain, Quick
            // Feet 1.5 with a status), the unburden volatile's (2 without an item, unless the
            // ability is ignored; Unburden's End removes it, even before Baton Pass), the item's
            // (Choice Scarf 1.5, Iron Ball 0.5) and Tailwind's 2 chain. Every modifier is 0.5,
            // 1.5 or 2 and there are at most four, so they chain exactly in any order, and a
            // Pokémon's own handlers cannot tie (distinct sub-orders): no sort is needed.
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
                Ability::Chlorophyll => self.weather() == Weather::Sun,
                Ability::SwiftSwim => self.weather() == Weather::Rain,
                Ability::SandRush => self.weather() == Weather::Sand,
                Ability::SlushRush => self.weather() == Weather::Snow,
                Ability::SurgeSurfer => self.field.terrain == Terrain::Electric,
                _ => false,
            };
            let item = match self.held_item(side, pokemon) {
                ItemEffect::ChoiceScarf | ItemEffect::IronBall => self.item(side, pokemon),
                _ => ItemEffect::Other,
            };
            let mut modifier = calc::MOD_1;
            for (applies, next) in [
                (doubled, 2 * calc::MOD_1),
                (
                    ability == Ability::QuickFeet && mon.status != Status::None,
                    calc::MOD_1_5,
                ),
                // Slow Start's 0.5 while its counter runs.
                (
                    ability == Ability::SlowStart && state.ability_state > 0,
                    calc::MOD_0_5,
                ),
                (
                    state.volatiles.unburden()
                        && mon.item().is_none()
                        && !state.volatiles.gastro_acid(),
                    2 * calc::MOD_1,
                ),
                (item == ItemEffect::ChoiceScarf, calc::MOD_1_5),
                (item == ItemEffect::IronBall, calc::MOD_0_5),
                (self.sides[side].tailwind > 0, 2 * calc::MOD_1),
            ] {
                if applies {
                    modifier = calc::chain_modify(modifier, next);
                }
            }
            if modifier != calc::MOD_1 {
                speed = calc::modify(speed, modifier);
            }
            if mon.status == Status::Paralysis && ability != Ability::QuickFeet {
                speed = speed * 50 / 100;
            }
        }
        let speed = speed.min(10_000) as i32;
        if self.field.trick_room > 0 {
            -speed
        } else {
            speed
        }
    }
}

/// A move's category as Showdown's handlers see it: the recharge turn runs a move that does not
/// exist and has none (so Prankster does not raise it, and Quick Draw rolls for it).
fn showdown_category(data: &MoveData) -> Option<Category> {
    (data.id != "recharge").then_some(data.category)
}

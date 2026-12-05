//! Switching in and out, Transform, hazards on switch-in, fainting and the win check.

use super::*;

impl Battle {
    /// `switchIn`: replace the Pokémon in `slot`. A Pokémon dragged in (`drag`, by Roar or
    /// Dragon Tail) runs its `runSwitch` at once; otherwise one is queued.
    pub(super) fn switch_in(
        &mut self,
        side: usize,
        slot: usize,
        incoming: u8,
        drag: bool,
        copy: Copy,
    ) {
        let outgoing = self.active(side, slot);
        self.ovgc_switch(side, slot, incoming, outgoing);
        if self.mon(side, outgoing).hp > 0 {
            if !self.mon(side, outgoing).skip_switch_out_event() && !drag {
                self.update(); // eachEvent('Update') after BeforeSwitchOut
            }
            self.mon_mut(side, outgoing)
                .set_skip_switch_out_event(false);
            self.switch_out_event(side, outgoing);
            // Switching out, its ability Ends (Cloud Nine's sorts for WeatherChange).
            self.ability_end(side, outgoing);
            self.queue.cancel(side as u8, outgoing);
            let out = self.mon_mut(side, outgoing);
            out.clear_switch_flags();
            out.set_times_attacked(0);
        }
        let out = self.mon_mut(side, outgoing);
        if out.fainted() {
            out.status = Status::None;
        }
        // Showdown swaps the two Pokémon's positions in its team list, which orders the random
        // choice of a dragged-in replacement; `brought` mirrors that list.
        let brought = &mut self.sides[side].brought;
        if let Some(position) = brought.iter().position(|&p| p == incoming) {
            brought.swap(slot, position);
        }
        self.sides[side].set_active(slot, incoming);
        // The slot's state was the outgoing Pokémon's (its clearVolatile): start afresh, or with
        // what Baton Pass passes on.
        self.release_trapped(side, outgoing);
        let passed = self.sides[side].slots[slot];
        let fresh = self.fresh_state(side, incoming);
        self.sides[side].slots[slot] = match copy {
            Copy::BatonPass => {
                self.mon_mut(side, incoming).set_times_attacked(0);
                baton_pass_state(&passed, fresh)
            }
            // copyVolatileFrom for Shed Tail: only the Substitute.
            Copy::ShedTail => {
                self.mon_mut(side, incoming).set_times_attacked(0);
                let mut state = fresh;
                state.volatiles.substitute = passed.volatiles.substitute;
                state
            }
            Copy::Nothing => fresh,
        };
        self.note_switch_in(side, slot);
        self.before_switch_in(side, slot);
        let incoming_mon = self.mon_mut(side, incoming);
        incoming_mon.set_revived_in_place(false);
        if drag {
            self.run_switch((side, incoming));
        } else {
            self.insert_action(Action {
                kind: ActionKind::RunSwitch,
                side: side as u8,
                pokemon: incoming,
                ..Action::default()
            });
        }
    }

    /// `runEvent('SwitchOut')` for a Pokémon with HP leaving: Regenerator heals a third of its
    /// max HP (Champions: `Pokemon.heal`, so no TryHeal and no Heal Block); Natural Cure cures
    /// its status; Zero to Hero turns Palafin into Palafin-Hero.
    fn switch_out_event(&mut self, side: usize, pokemon: u8) {
        match self.ability(side, pokemon) {
            Ability::Regenerator => {
                let mon = self.mon_mut(side, pokemon);
                let max_hp = mon.max_hp();
                mon.hp = (mon.hp + max_hp / 3).min(max_hp);
            }
            Ability::NaturalCure => {
                self.clear_status(side, pokemon);
            }
            // Zero to Hero's: Palafin becomes Palafin-Hero for the rest of the battle (a
            // permanent formeChange, keeping the ability).
            Ability::ZeroToHero => {
                let base = self
                    .mon(side, pokemon)
                    .base_species(self.sheet(side, pokemon));
                if Dex::get().species(base).id == "palafin" {
                    self.mon_mut(side, pokemon).set_forme_changed();
                }
            }
            _ => {}
        }
    }

    /// Receiver's onAllyFaint, in the Faint event for a fainting Pokémon: each live ally with
    /// Receiver takes its ability (`setAbility`: not a `noreceiver` or `cantsuppress` one, or No
    /// Ability), which Starts. The
    /// event gathers the allies' Receiver and the Pokémon's own Illusion (onFaint), suppressed
    /// or not: equally fast ones tie.
    fn receiver(&mut self, side: usize, pokemon: u8) {
        let receivers: Vec<(usize, u8)> = self
            .live_actives(side)
            .into_iter()
            .filter(|&(s, p)| p != pokemon && self.st(s, p).ability == Ability::Receiver)
            .collect();
        if receivers.is_empty() {
            return;
        }
        let ability = self.st(side, pokemon).ability;
        let mut holders = receivers.clone();
        if ability == Ability::Illusion {
            holders.push((side, pokemon));
        }
        self.ability_handler_ties(&holders);
        for ally in receivers {
            if self.ability(ally.0, ally.1) == Ability::Receiver
                && ability != Ability::NoAbility
                && !ability_flag(ability, "noreceiver")
                && !ability_flag(ability, "cantsuppress")
            {
                self.set_ability(ally, ability);
            }
        }
    }

    /// `runSwitch`: handles every queued switch-in at once, after sorting every active Pokémon,
    /// fainted or not, by cached speed. The `SwitchIn` handlers then run in that order, so they
    /// draw nothing more.
    pub(super) fn run_switch(&mut self, first: (usize, u8)) {
        let mut switchers = PerTarget::from_slice(&[first], first);
        while let Some(next) = self
            .queue
            .peek()
            .filter(|a| a.kind == ActionKind::RunSwitch)
        {
            self.queue.shift();
            switchers.push((usize::from(next.side), next.pokemon));
        }
        // `speedOrder`: every active Pokémon, fainted or not, by cached speed.
        let mut speeds: Handlers<(usize, u8)> = Handlers::new();
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[s].active[slot] {
                    speeds.push(self.handler((s, p), 0, 0, (s, p)));
                }
            }
        }
        self.sort_handlers(&mut speeds);
        // fieldEvent('SwitchIn') sorts every switcher's handlers by priority, then by the
        // switcher's place in that order (`speedOrder`), then by sub-order: tox's (a status),
        // Healing Wish's (a slot condition), the hazards on its side in the order they were set (side
        // conditions), its ability's, its item's. Faints are processed after each; a fainted
        // Pokémon's handlers are skipped, as is a hazard gone by then (Toxic Spikes absorbed).
        // Each switcher with its place in that order.
        let order: PerTarget<(usize, (usize, u8))> = speeds
            .iter()
            .map(|h| h.effect)
            .enumerate()
            .filter(|(_, t)| switchers.contains(t))
            .collect();
        // (priority, place in speed order, sub-order, holder, handler): no ties, so no draws.
        type SwitchInHandler = (i8, usize, u8, (usize, u8), SwitchIn);
        let mut handlers: Spill<SwitchInHandler, 16> = Spill::new();
        // White Herb's onAnySwitchIn (priority -2) from every live holder, switching in or not,
        // at its place in the speed order.
        for (rank, h) in speeds.iter().enumerate() {
            let (side, pokemon) = h.effect;
            let mon = self.mon(side, pokemon);
            if mon.hp > 0
                && !mon.fainted()
                && self.held_item(side, pokemon) == ItemEffect::WhiteHerb
            {
                handlers.push((-2, rank, 8, (side, pokemon), SwitchIn::WhiteHerb));
            }
            // Opportunist's onAnySwitchIn (priority -3), likewise.
            if mon.hp > 0
                && !mon.fainted()
                && self.st(side, pokemon).ability == Ability::Opportunist
            {
                handlers.push((-3, rank, 7, (side, pokemon), SwitchIn::Opportunist));
            }
            // Mirror Herb's onAnySwitchIn (priority -3), likewise.
            if mon.hp > 0
                && !mon.fainted()
                && self.held_item(side, pokemon) == ItemEffect::MirrorHerb
            {
                handlers.push((-3, rank, 8, (side, pokemon), SwitchIn::MirrorHerb));
            }
            // Commander's onAnySwitchIn (priority -2), likewise (fainted or not at 0 HP).
            if !mon.fainted() && self.st(side, pokemon).ability == Ability::Commander {
                handlers.push((-2, rank, 7, (side, pokemon), SwitchIn::Commander));
            }
        }
        for &(rank, (side, pokemon)) in &order {
            // tox's onSwitchIn (a status: sub-order 0, first of the switcher's own).
            if self.mon(side, pokemon).status == Status::Toxic {
                handlers.push((0, rank, 0, (side, pokemon), SwitchIn::Toxic));
            }
            // Healing Wish's slot condition, only while there is one (a gathered handler counts:
            // faints are processed after it, and an ended battle stops the rest).
            let slot = self.slot_of(side, pokemon).expect("switchers are active");
            if self.sides[side].slot_conditions[slot].healing_wish {
                handlers.push((0, rank, 3, (side, pokemon), SwitchIn::HealingWish));
            }
            for hazard in self.sides[side].hazards.in_order() {
                handlers.push((0, rank, 4, (side, pokemon), SwitchIn::Hazard(hazard)));
            }
            if let Some(priority) = ability_switch_in_priority(self.st(side, pokemon).ability) {
                handlers.push((priority, rank, 7, (side, pokemon), SwitchIn::Ability));
            }
            match self.held_item(side, pokemon) {
                // (White Herb's onStart is not one: an item with onAnySwitchIn keeps only that.)
                ItemEffect::Metronome => {
                    handlers.push((0, rank, 8, (side, pokemon), SwitchIn::Item));
                }
                // A seed's onStart runs as a SwitchIn handler of priority -1.
                ItemEffect::Seed(_) => {
                    handlers.push((-1, rank, 8, (side, pokemon), SwitchIn::Item));
                }
                _ => {}
            }
        }
        handlers.sort_by_key(|&(priority, rank, sub_order, _, _)| (-priority, rank, sub_order));
        for &(_, _, _, (side, pokemon), handler) in &handlers {
            match handler {
                SwitchIn::HealingWish => self.healing_wish_swap(side, pokemon, false),
                _ if self.mon(side, pokemon).fainted() => continue,
                SwitchIn::Toxic => self.mon_mut(side, pokemon).set_toxic_stage(0),
                SwitchIn::Hazard(hazard) => {
                    if !self.sides[side].hazards.has(hazard) {
                        continue;
                    }
                    self.hazard_switch_in(side, pokemon, hazard);
                }
                SwitchIn::Ability => self.ability_switch_in(side, pokemon),
                SwitchIn::WhiteHerb => self.white_herb(side, pokemon),
                SwitchIn::Opportunist => self.opportunist_copy((side, pokemon)),
                SwitchIn::MirrorHerb => self.mirror_herb((side, pokemon), (side, pokemon)),
                SwitchIn::Commander => {
                    if self.ability(side, pokemon) == Ability::Commander {
                        self.commander_update(side, pokemon);
                    }
                }
                // The item's onStart runs as its SwitchIn handler: Metronome adds its volatile
                // (unless it is there already, from Baton Pass).
                SwitchIn::Item if matches!(self.item(side, pokemon), ItemEffect::Seed(_)) => {
                    self.seed(side, pokemon);
                }
                SwitchIn::Item => {
                    if self.item(side, pokemon) == ItemEffect::Metronome
                        && !self.st(side, pokemon).volatiles.assorted.metronome()
                    {
                        let state = self.st_mut(side, pokemon);
                        state.volatiles.assorted.set_metronome(true);
                        state.metronome = MetronomeState::EMPTY;
                    }
                }
            }
            self.faint_messages(true);
            if self.is_ended() {
                return;
            }
        }
    }

    /// `BeforeSwitchIn`, once the Pokémon has taken its position: Illusion disguises it as the
    /// last Pokémon after it in the team list that has not fainted, if there is one.
    pub(super) fn before_switch_in(&mut self, side: usize, slot: usize) {
        let pokemon = self.active(side, slot);
        if self.st(side, pokemon).ability != Ability::Illusion {
            return;
        }
        let count = usize::from(self.sides[side].brought_count);
        let disguise = self.sides[side].brought[slot + 1..count]
            .iter()
            .any(|&p| !self.mon(side, p).fainted());
        self.st_mut(side, pokemon)
            .volatiles
            .assorted
            .set_illusion(disguise);
    }

    /// `Pokemon.transformInto`: fails on a fainted target, one behind a Substitute, or if either
    /// is already transformed or disguised by Illusion. The user takes the target's species (and
    /// weight), types, stored stats, moves (5 PP each at most), stat stages, Focus Energy and
    /// Dragon Cheer, Rage Fist count and ability (its old one Ends, a different one Starts).
    /// setSpecies leaves the cached speed at the species' Speed with the user's own stat points.
    pub(super) fn transform_into(
        &mut self,
        (side, user): (usize, u8),
        (s, p): (usize, u8),
    ) -> bool {
        let (them, me) = (*self.st(s, p), *self.st(side, user));
        if self.mon(s, p).fainted()
            || them.volatiles.substitute > 0
            || them.transform.species.is_some()
            || me.transform.species.is_some()
            || them.volatiles.assorted.illusion()
            || me.volatiles.assorted.illusion()
            || self.mon(s, p).kept_illusion()
            || self.mon(side, user).kept_illusion()
        {
            return false;
        }
        let dex = Dex::get();
        let species = self.species_of(s, p);
        let moves = self.moves_of(s, p);
        let sheet = self.sheet(side, user);
        let speed = calc::champions_stats(
            dex.species(species).base_stats,
            sheet.stat_points,
            dex.nature(sheet.nature),
        )[stat::SPE];
        let species_types: Vec<u8> = dex
            .species(species)
            .types
            .iter()
            .map(|&t| t as u8 + 1)
            .collect();
        let times_attacked = self.mon(s, p).times_attacked();
        // Encore, Disable and lastMove name moves, which may sit in another slot of
        // the new moves, or in none.
        let old_moves = self.moves_of(side, user);
        let new_slot = |slot: u8| {
            let id = old_moves.get(usize::from(slot)).copied().flatten()?;
            moves.iter().position(|&m| m == Some(id)).map(|i| i as u8)
        };
        let mut locks = me.volatiles.locks;
        if let Some(slot) = locks.last_move().filter(|&slot| slot < STRUGGLE) {
            locks.set_last_move(new_slot(slot).unwrap_or(CALLED));
        }
        if locks.encore() > 0 && !locks.encore_gone() {
            locks.move_encore(new_slot(locks.encore_slot()));
        }
        if locks.disable() > 0 && !locks.disable_gone() && !locks.disable_called() {
            locks.move_disable(new_slot(locks.disable_slot()));
        }
        let mut assorted = me.volatiles.assorted;
        if let Some(lock) = assorted.choice_lock().filter(|&l| l < STRUGGLE) {
            assorted.set_choice_lock(Some(new_slot(lock).unwrap_or(Assorted::CHOICE_GONE)));
        }
        let state = self.st_mut(side, user);
        state.volatiles.locks = locks;
        state.volatiles.assorted = assorted;
        state.transform.species = Some(species);
        state.transform.moves = moves;
        for (pp, m) in state.transform.pp.iter_mut().zip(moves) {
            *pp = m.map_or(0, |m| dex.move_data(m).pp.min(5));
        }
        state.set_moves_used(0);
        // getTypes(true): the target's types without the added one (Roost's Flying
        // kept), then its added type.
        state.set_types = if them.set_types[0] != 0 {
            them.set_types
        } else {
            let mut set = [0; 2];
            for (slot, &t) in set.iter_mut().zip(&species_types) {
                *slot = t;
            }
            set
        };
        state.removed_types = them.removed_types;
        state.set_added_type(them.added_type());
        state.stats = them.stats;
        state.speed = speed as i16;
        state.boosts = them.boosts;
        // `knownType = this.isAlly(pokemon) && pokemon.knownType`: unknown after copying a foe.
        if s != side || them.unknown_type() {
            state.attacked_by |= ActiveState::TYPE_NOT_KNOWN;
        } else {
            state.attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
        }
        let (theirs, mine) = (them.volatiles.assorted, &mut state.volatiles.assorted);
        mine.set_focus_energy(theirs.focus_energy());
        mine.set_dragon_cheer(theirs.dragon_cheer());
        let gained = state.ability != them.ability;
        self.mon_mut(side, user).set_times_attacked(times_attacked);
        // setAbility: the old ability Ends, and a different one Starts (Intimidate acts again).
        self.ability_end(side, user);
        self.st_mut(side, user).ability = them.ability;
        self.renew_ability_state(side, user);
        if gained {
            self.ability_start(side, user);
        }
        true
    }

    /// A hazard's `onSwitchIn` on a Pokémon arriving on its side. Stealth Rock deals 1/8 of max
    /// HP scaled by the Rock type's effectiveness; Spikes 1/8, 1/6 or 1/4 by layers, Toxic Spikes
    /// poison (badly with 2 layers) and Sticky Web -1 Speed, to grounded Pokémon only. A grounded
    /// Poison type absorbs Toxic Spikes; Steel types are immune to them.
    pub(super) fn hazard_switch_in(&mut self, side: usize, pokemon: u8, hazard: Hazard) {
        let max_hp = u32::from(self.mon(side, pokemon).max_hp());
        let grounded = self.grounded(side, pokemon);
        let types = self.types(side, pokemon);
        let foe = (1 - side, self.sides[1 - side].active[0].unwrap_or(pokemon));
        match hazard {
            Hazard::StealthRock => {
                let chart = &Dex::get().type_chart;
                let type_mod = chart.effectiveness(Type::Rock, &types).clamp(-6, 6);
                let damage = if type_mod >= 0 {
                    (max_hp << type_mod) / 8
                } else {
                    max_hp / (8 << -type_mod)
                };
                self.deal_damage(side, pokemon, damage.max(1));
            }
            Hazard::Spikes if grounded => {
                let layers = self.sides[side].hazards.spikes();
                let share = [0, 3, 4, 6][usize::from(layers)];
                self.deal_damage(side, pokemon, (share * max_hp / 24).max(1));
            }
            Hazard::ToxicSpikes if grounded => {
                if types.contains(&Type::Poison) {
                    self.sides[side].hazards.remove(Hazard::ToxicSpikes);
                } else if !types.contains(&Type::Steel) {
                    let status = if self.sides[side].hazards.toxic_spikes() >= 2 {
                        Status::Toxic
                    } else {
                        Status::Poison
                    };
                    self.try_set_status_by((side, pokemon), status, foe, true);
                }
            }
            Hazard::StickyWeb if grounded => {
                let mut boosts = [0; 7];
                boosts[4] = -1;
                // From the foe's first active Pokémon (`side.foe.active[0]`).
                let source = self.sides[1 - side].active[0].map(|p| (1 - side, p));
                self.boost_by((side, pokemon), &boosts, source, BoostCause::Other);
            }
            _ => {}
        }
    }

    /// Healing Wish's `onSwap`: a Pokémon arriving in its position (switching in, or by Ally
    /// Switch when `swap`) that is hurt or has a status is fully healed and cured, and the wish
    /// is used up. A swap leaves it dormant for switch-ins (see `healing_wish_dormant`).
    pub(super) fn healing_wish_swap(&mut self, side: usize, pokemon: u8, swap: bool) {
        let Some(slot) = self.slot_of(side, pokemon) else {
            return;
        };
        let conditions = &mut self.sides[side].slot_conditions[slot];
        if !conditions.healing_wish || !swap && conditions.healing_wish_dormant {
            return;
        }
        conditions.healing_wish_dormant |= swap;
        let mon = self.mon(side, pokemon);
        if mon.fainted() || mon.hp >= mon.max_hp() && mon.status == Status::None {
            return;
        }
        let max_hp = mon.max_hp();
        self.mon_mut(side, pokemon).hp = max_hp;
        self.clear_status(side, pokemon);
        let conditions = &mut self.sides[side].slot_conditions[slot];
        conditions.healing_wish = false;
        conditions.healing_wish_dormant = false;
    }

    /// The `revivalblessing` action: the chosen fainted Pokémon comes back with half its HP and
    /// no status. If it is still in its position (a fainted ally), an instaswitch at the end of
    /// the queue brings it back in.
    pub(super) fn revive(&mut self, side: usize, user: u8, target: u8) {
        if self.slot_of(side, target).is_some() {
            let action = self.resolve(Action {
                kind: ActionKind::InstaSwitch,
                side: side as u8,
                pokemon: target,
                switch_to: target,
                ..Action::default()
            });
            self.queue.push(action);
        }
        let in_place = self.slot_of(side, target).is_some();
        let mon = self.mon_mut(side, target);
        mon.set_revived_in_place(in_place);
        mon.set_fainted(false);
        mon.set_faint_queued(false);
        mon.status = Status::None;
        mon.status_time = 0;
        mon.status_start = 0;
        mon.set_toxic_stage(0);
        mon.hp = (mon.max_hp() / 2).max(1);
        if let Some(slot) = self.slot_of(side, user) {
            self.sides[side].slot_conditions[slot].revival_blessing = false;
        }
    }

    /// `dragIn`: a random Pokémon that could switch in replaces the one in `slot`, in Showdown's
    /// team-list order (the benched part of `brought`).
    pub(super) fn drag_in(&mut self, side: usize, slot: usize) {
        let count = usize::from(self.sides[side].brought_count);
        let candidates: Vec<u8> = self.sides[side].brought
            [self.active_per_side().min(count)..count]
            .iter()
            .copied()
            .filter(|&p| !self.mon(side, p).fainted() && !self.switch_queued(side, p))
            .collect();
        if self.pokemon_left(side) == 0 || candidates.is_empty() {
            return;
        }
        let incoming = candidates[self.rng.sample(candidates.len())];
        let outgoing = self.active(side, slot);
        if self.mon(side, outgoing).hp == 0 || self.drag_out_stopped(side, outgoing) {
            return;
        }
        self.switch_in(side, slot, incoming, true, Copy::Nothing);
    }

    /// `commanding`'s and `commanded`'s onDragOut (priority 2, first): DragOut returns false,
    /// not the others' null, so a status move that would drag the Pokémon out fails.
    pub(super) fn drag_out_refused(&self, side: usize, pokemon: u8) -> bool {
        let lingering = self.st(side, pokemon).volatiles.lingering;
        lingering.commanding() || lingering.commanded() != 0
    }

    /// `runEvent('DragOut')`, run when a move would drag the Pokémon out and again as it is
    /// dragged: Ingrain's onDragOut and Guard Dog's and Suction Cups' (breakable, and the move
    /// that drags is still the active move) keep it in. Their nulls do not fail the move. One
    /// Pokémon's handlers, of different priorities: no ties.
    pub(super) fn drag_out_stopped(&self, side: usize, pokemon: u8) -> bool {
        self.drag_out_refused(side, pokemon)
            || self.st(side, pokemon).volatiles.lingering.ingrain()
            || matches!(
                self.breakable_ability(side, pokemon),
                Ability::GuardDog | Ability::SuctionCups
            )
    }

    /// `checkFainted`: mark fainted active Pokémon `fnt` and flag them for replacement.
    pub(super) fn check_fainted(&mut self) {
        for side in 0..2 {
            // A side with no one to switch in is skipped (Showdown 437926906): its fainted
            // Pokémon keep their status and get no switch flag.
            if self.bench(side).is_empty() {
                continue;
            }
            for slot in 0..self.active_per_side() {
                let p = self.active(side, slot);
                let mon = self.mon_mut(side, p);
                if mon.fainted() {
                    mon.status = Status::Fainted;
                    mon.set_switch_flag(true);
                }
            }
        }
    }

    /// `faintMessages`: process queued faints, then check for a winner if asked to, or if a
    /// faint queued another (Destiny Bond).
    pub(super) fn faint_messages(&mut self, mut check_win: bool) -> bool {
        if self.is_ended() || self.faint_queue.len() == 0 {
            return false;
        }
        let mut last = None;
        let length = self.faint_queue.len();
        let mut last_source = None;
        while let Some((side, pokemon, source, future)) = self.faint_queue.shift() {
            last_source = source;
            if !self.mon(side, pokemon).fainted() {
                let left = self.faint_queue.len();
                let total = &mut self.sides[side].total_fainted;
                *total = (*total + 1).min(100);
                if let Some(slot) = self.slot_of(side, pokemon) {
                    // Destiny Bond's onFaint: a foe's move that knocked it out takes the foe too,
                    // if the foe still has HP (Showdown 437926906).
                    let bonded = self.sides[side].slots[slot]
                        .volatiles
                        .lingering
                        .destiny_bond();
                    if let Some((s, p)) = source
                        .filter(|&(s, p)| bonded && s != side && !future && self.mon(s, p).hp > 0)
                    {
                        self.faint(s, p);
                    }
                    self.receiver(side, pokemon);
                    // Its ability Ends before it counts as fainted (Cloud Nine's WeatherChange
                    // sort still includes it).
                    self.ability_end(side, pokemon);
                }
                self.ovgc_faint(side, pokemon);
                let mon = self.mon_mut(side, pokemon);
                mon.set_fainted(true);
                mon.set_times_attacked(0);
                mon.set_kept_illusion(false);
                if let Some(slot) = self.slot_of(side, pokemon) {
                    // clearVolatile(false): the slot's state goes, the switch flags stay.
                    self.release_trapped(side, pokemon);
                    self.sides[side].slots[slot] = self.fresh_state(side, pokemon);
                }
                check_win |= self.faint_queue.len() > left;
            }
            last = Some(side);
        }
        if check_win && self.check_win(last) {
            return true;
        }
        // AfterFaint, for the last Pokémon to faint: Moxie's onSourceAfterFaint raises the
        // Attack of the move user that knocked it out by the number that fainted.
        if let Some((s, p)) = last_source
            && self.has_ability(s, p, Ability::Moxie)
        {
            let mut boosts = [0; 7];
            boosts[0] = length as i8;
            self.boost((s, p), &boosts, (s, p));
        }
        // Battle Bond's: once a battle, Greninja-Bond (not transformed, with HP, its foes with
        // Pokémon left) gets +1 Attack, Special Attack and Speed.
        if let Some((s, p)) = last_source
            && self.has_ability(s, p, Ability::BattleBond)
            && !self.mon(s, p).bond_triggered()
            && self.mon(s, p).hp > 0
            && Dex::get().species(self.species_of(s, p)).id == "greninjabond"
            && !self
                .slot_of(s, p)
                .is_some_and(|slot| self.sides[s].slots[slot].transform.species.is_some())
            // `foePokemonLeft`: the foes' brought Pokémon not yet fainted (`pokemonLeft`).
            && self.sides[1 - s]
                .in_battle()
                .any(|i| !self.mon(1 - s, i).fainted() && self.mon(1 - s, i).hp > 0)
        {
            let mut boosts = [0; 7];
            boosts[0] = 1;
            boosts[2] = 1;
            boosts[4] = 1;
            self.boost((s, p), &boosts, (s, p));
            self.mon_mut(s, p).set_bond_triggered();
        }
        // Eelevate's raises the best stat (unboosted) the same way.
        if let Some((s, p)) = last_source
            && self.has_ability(s, p, Ability::Eelevate)
        {
            let stats = self.st(s, p).stats;
            let mut best = 0;
            for i in 1..5 {
                if stats[i] > stats[best] {
                    best = i;
                }
            }
            let mut boosts = [0; 7];
            boosts[best] = length as i8;
            self.boost((s, p), &boosts, (s, p));
        }
        false
    }

    /// `checkWin`. When both sides run out at once, the side whose Pokémon fainted last wins.
    pub(super) fn check_win(&mut self, last_fainted: Option<usize>) -> bool {
        if self.is_ended() {
            return false;
        }
        let left = [self.pokemon_left(0), self.pokemon_left(1)];
        if left == [0, 0] {
            self.phase = Phase::Ended {
                winner: last_fainted.map(player),
            };
            return true;
        }
        for side in 0..2 {
            if left[1 - side] == 0 {
                self.phase = Phase::Ended {
                    winner: Some(player(side)),
                };
                return true;
            }
        }
        false
    }
}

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
        let mut copy = copy;
        if self.mon(side, outgoing).hp > 0 {
            // `beingCalledBack`, then runPursuitActivation (BeforeSwitchOut: Pursuit).
            self.called_back = pokemon_code(side, outgoing);
            if !drag {
                self.run_pursuit_activation(side, outgoing);
            }
            self.switch_out_event(side, outgoing);
        }
        if self.called_back != 0 && self.mon(side, outgoing).hp == 0 {
            // A Pokémon Pursuit knocked out before it could switch: from gen 5 the switch is
            // cancelled; in gens 2-4 it goes on (Showdown 437926906: no longer put back in the
            // queue), with nothing of the Pokémon's to pass or end.
            if self.rules.generation >= 5 {
                self.called_back = 0;
                return;
            }
            copy = Copy::Nothing;
        } else if self.called_back != 0 {
            // Switching out, its ability Ends (Cloud Nine's sorts for WeatherChange).
            self.ability_end(side, outgoing);
            self.queue.cancel(side as u8, outgoing);
            let bit = !(1 << (side * MAX_TEAM + usize::from(outgoing)));
            self.sash_volatile &= bit;
            self.sash_activated &= bit;
            self.life_orb_volatile &= bit;
            // Champions' clearVolatile resets timesAttacked (Rage Fist); the base game keeps it.
            let champions = self.champions();
            let out = self.mon_mut(side, outgoing);
            out.clear_switch_flags();
            if champions {
                out.set_times_attacked(0);
            }
        }
        self.called_back = 0;
        let out = self.mon_mut(side, outgoing);
        out.set_pursuit_activated(false);
        out.set_skip_switch_out_event(false);
        if out.fainted() {
            out.status = Status::None;
        }
        // clearVolatile: no `volatileStaleness` once off the field.
        out.set_volatile_staleness(false);
        // Gen 4's switchIn hands the outgoing Pokémon's `lastItem` (Recycle's) to the incoming
        // one, whatever it was.
        if self.rules.generation <= 4 {
            let last = self.mon(side, outgoing).last_item();
            self.mon_mut(side, outgoing).set_last_item(None);
            self.mon_mut(side, incoming).set_last_item(last);
        }
        // Showdown swaps the two Pokémon's positions in its team list, which orders the random
        // choice of a dragged-in replacement; `brought` mirrors that list.
        let brought = &mut self.sides[side].brought;
        if let Some(position) = brought.iter().position(|&p| p == incoming) {
            brought.swap(slot, position);
        }
        // Gen 4's switchIn from a move (Baton Pass, U-turn: a Pokémon that has moved this turn)
        // gives the incoming Pokémon the outgoing one's `lastMove`.
        // (`gen === 4`: not gen 3's.)
        let gen4_last = if self.rules.generation == 4
            && !drag
            && self.mon(side, outgoing).hp > 0
            && self.st(side, outgoing).move_result != MoveResult::None
        {
            let state = self.st(side, outgoing);
            match state.volatiles.locks.last_move() {
                Some(s) if s < STRUGGLE => self.moves_of(side, outgoing)[usize::from(s)],
                Some(CALLED) => state.called_move,
                _ => None,
            }
        } else {
            None
        };
        self.sides[side].set_active(slot, incoming);
        // The slot's state was the outgoing Pokémon's (its clearVolatile): start afresh, or with
        // what Baton Pass passes on. Gens 3 and 4's Baton Pass passes `trapper` too: the Pokémon it
        // trapped stay trapped, now by the incoming one.
        if copy == Copy::BatonPass && self.rules.generation <= 4 {
            self.retarget_trapped(side, outgoing, incoming);
        } else {
            self.release_trapped(side, outgoing);
        }
        let passed = self.sides[side].slots[slot];
        let fresh = self.fresh_state(side, incoming);
        let champions = self.champions();
        self.sides[side].slots[slot] = match copy {
            Copy::BatonPass => {
                if champions {
                    self.mon_mut(side, incoming).set_times_attacked(0);
                }
                baton_pass_state(self.dex(), &passed, fresh)
            }
            // copyVolatileFrom for Shed Tail: only the Substitute.
            Copy::ShedTail => {
                if champions {
                    self.mon_mut(side, incoming).set_times_attacked(0);
                }
                let mut state = fresh;
                state.volatiles.substitute = passed.volatiles.substitute;
                state
            }
            Copy::Nothing => fresh,
        };
        if let Some(id) = gen4_last {
            let state = &mut self.sides[side].slots[slot];
            state.volatiles.locks.set_last_move(CALLED);
            state.called_move = Some(id);
        }
        self.note_switch_in(side, slot);
        let generation = self.rules.generation;
        if generation <= 4 {
            // Gens 3-4: a Pokémon whose item Knock Off took loses any item it has since got
            // (gen 3's by Thief or Covet, gen 4's by Recycle).
            if self.mon(side, incoming).item_knocked_off()
                && self.mon(side, incoming).item().is_some()
            {
                self.mon_mut(side, incoming).set_item(None);
            }
            // Gens 1-2: every active Pokémon's `lastMove` is cleared (Mirror Move); gen 1's last
            // selected move slot goes back to 0, and a foe's partial-trapping Metronome is fixed
            // up (Showdown 437926906 moved these from runSwitch).
            if generation <= 2 {
                for s in 0..2 {
                    for k in 0..self.active_per_side() {
                        if let Some(p) = self.sides[s].active[k] {
                            self.st_mut(s, p).volatiles.locks.clear_last_move();
                        }
                    }
                }
                if generation == 1 {
                    self.sides[side].gen1.slot = 0;
                    self.gen1_metronome_trapper(side);
                }
            }
        }
        self.before_switch_in(side, slot);
        let incoming_mon = self.mon_mut(side, incoming);
        incoming_mon.set_revived_in_place(false);
        // switchIn's new itemState: Booster Energy starts again.
        incoming_mon.clear_booster_started();
        // Gens 1-4 (Showdown 437926906): the EntryHazard event here, before the next Pokémon
        // switches in; gens 1-2's AfterSwitchInSelf (not for a drag, nor on a side that had a
        // faint this turn); a Pokémon the hazards knocked out gets no runSwitch; gen 3's weather
        // abilities start after its hazards (AfterEntryHazard, after turn 0). No faints are
        // processed in between.
        if generation <= 4 {
            self.entry_hazard(side, incoming);
            if generation <= 2 && !self.sides[side].fainted_this_turn && !drag {
                if generation == 2 {
                    self.gen2_after_switch_in_self(side, incoming);
                } else {
                    self.gen1_after_switch_in_self(side, incoming);
                }
            }
            if self.mon(side, incoming).hp == 0 {
                return;
            }
            if generation == 3
                && self.turn > 0
                && matches!(
                    self.ability(side, incoming),
                    Ability::AirLock
                        | Ability::CloudNine
                        | Ability::Drizzle
                        | Ability::Drought
                        | Ability::SandStream
                        | Ability::Forecast
                )
            {
                self.ability_start(side, incoming);
            }
        }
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

    /// Gens 1-4's `runEvent('EntryHazard')` in switchIn: the side's hazards and the slot's
    /// Healing Wish and Lunar Dance, by `onEntryHazardPriority` (Toxic Spikes 3, Spikes 2,
    /// Stealth Rock 1, the wishes -1; left to right, no draws). No faints are processed.
    fn entry_hazard(&mut self, side: usize, pokemon: u8) {
        let mut handlers: Spill<(i8, SwitchIn), 8> = Spill::new();
        for hazard in self.sides[side].hazards.in_order() {
            let priority = match hazard {
                Hazard::ToxicSpikes => 3,
                Hazard::Spikes => 2,
                _ => 1,
            };
            handlers.push((priority, SwitchIn::Hazard(hazard)));
        }
        let slot = self.slot_of(side, pokemon).expect("switching in");
        let c = self.sides[side].slot_conditions[slot];
        let mut wishes = [
            (c.healing_wish, SwitchIn::HealingWish),
            (c.lunar_dance, SwitchIn::LunarDance),
        ];
        if c.lunar_dance_first {
            wishes.swap(0, 1);
        }
        for (present, wish) in wishes {
            if present {
                handlers.push((-1, wish));
            }
        }
        handlers.sort_by_key(|&(priority, _)| -priority);
        for &(_, handler) in handlers.iter() {
            self.switch_in_handler(side, pokemon, handler);
        }
    }

    /// `runPursuitActivation` (Showdown 437926906), for a Pokémon about to switch out (a chosen
    /// switch, or one asked to switch while it still has HP): unless `skipPursuit` (Baton Pass,
    /// Shed Tail, or it ran already), runEvent('BeforeSwitchOut') (Pursuit; Dynamax ends) and
    /// clearActiveMove, then gen 5's eachEvent('Update'), and if Pursuit activated the faints
    /// (a win check only from gen 5). Then `skipPursuit` for a switch that goes on; both flags
    /// are cleared if the switch was called off (Emergency Exit).
    pub(super) fn run_pursuit_activation(&mut self, side: usize, pokemon: u8) {
        if self.mon(side, pokemon).skip_switch_out_event() {
            return;
        }
        self.before_switch_out(side, pokemon);
        // runEvent('BeforeSwitchOut'): Dynamax ends.
        self.end_dynamax(side, pokemon);
        self.clear_active_move();
        let generation = self.rules.generation;
        if generation >= 5 {
            self.update(); // eachEvent('Update')
        }
        if self.mon(side, pokemon).pursuit_activated() {
            self.resolve_faints(generation >= 5, false);
        }
        let mon = self.mon_mut(side, pokemon);
        if mon.hp > 0 && !mon.switch_flag() {
            mon.set_pursuit_activated(false);
            mon.set_skip_switch_out_event(false);
        } else {
            mon.set_skip_switch_out_event(true);
        }
    }

    /// `runEvent('BeforeSwitchOut')` for a Pokémon about to switch out: each foe with HP holding
    /// `pursuit` (onFoeBeforeSwitchOut; faster first, ties shuffled) whose Pursuit is still
    /// queued (and not overridden by an Encore) uses it now: the queued move is cancelled, a
    /// queued Mega Evolution or Terastallization comes first, the switching Pokémon's Destiny
    /// Bond ends, and runMove uses Pursuit at it.
    pub(super) fn before_switch_out(&mut self, side: usize, pokemon: u8) {
        let mut pursuers: Handlers<(usize, u8)> = Handlers::new();
        for (s, p) in self.live_actives(1 - side) {
            if self.st(s, p).volatiles.one_turn.has(OneTurn::PURSUIT) {
                pursuers.push(self.handler((s, p), 0, sub_order::CONDITION, (s, p)));
            }
        }
        if pursuers.is_empty() {
            return;
        }
        self.sort_handlers(&mut pursuers);
        for (s, p) in pursuers.iter().map(|h| h.effect) {
            if self.mon(s, p).hp == 0 || self.mon(side, pokemon).hp == 0 {
                continue;
            }
            let locks = self.st(s, p).volatiles.locks;
            if locks.encore() > 0 {
                let encored = self.moves_of(s, p)[usize::from(locks.encore_slot())];
                if encored.is_none_or(|m| self.dex().move_data(m).id != "pursuit") {
                    continue;
                }
            }
            // Gen 4's: not from a frozen or sleeping user, nor one loafing with Truant
            // (data/mods/gen4/moves.ts). (Gen 2's own runs the whole runMove instead.)
            let gen4 = (3..=4).contains(&self.rules.generation);
            // Gen 3's: only at the Pokémon it was aimed at (`targetLoc`, data/mods/gen3/moves.ts).
            if self.rules.generation <= 3
                && self.st(s, p).volatiles.pursuit_loc != self.loc_of(s, (side, pokemon))
            {
                continue;
            }
            if gen4
                && (matches!(self.mon(s, p).status, Status::Freeze | Status::Sleep)
                    || self.has_ability(s, p, Ability::Truant) && self.st(s, p).volatiles.truant)
            {
                continue;
            }
            let queued = self.queue.iter().position(|a| {
                a.kind == ActionKind::Move && usize::from(a.side) == s && a.pokemon == p
            });
            let Some(index) = queued else {
                continue;
            };
            // `pursuitActivated`, on the Pokémon switching out.
            self.mon_mut(side, pokemon).set_pursuit_activated(true);
            let queued = self.queue.remove(index);
            let gimmick = self.queue.iter().position(|a| {
                matches!(a.kind, ActionKind::MegaEvo | ActionKind::Terastallize)
                    && usize::from(a.side) == s
                    && a.pokemon == p
            });
            if let Some(index) = gimmick {
                let first = self.queue.remove(index);
                if first.kind == ActionKind::MegaEvo {
                    self.run_mega_evo(s, p);
                } else {
                    self.terastallize(s, p);
                }
            }
            // (Gens 3's and 4's onFoeBeforeSwitchOut, data/mods/gen3 and gen4 moves.ts, leave
            // Destiny Bond on; gen 2's own removes it only if the switching Pokémon is faster, a
            // tie by a coin flip; the base one removes it.)
            let ends_bond = match self.rules.generation {
                3 | 4 => false,
                2 => {
                    let (theirs, ours) = (self.st(s, p).speed, self.st(side, pokemon).speed);
                    theirs < ours || theirs == ours && self.rng.chance(1, 2)
                }
                _ => true,
            };
            if ends_bond {
                self.st_mut(side, pokemon)
                    .volatiles
                    .lingering
                    .set_destiny_bond(false);
            }
            let slot = self
                .moves_of(s, p)
                .iter()
                .position(|m| m.is_some_and(|m| self.dex().move_data(m).id == "pursuit"))
                .map_or(queued.move_slot, |slot| slot as u8);
            let target = self.loc_of(s, (side, pokemon));
            let action = Action {
                move_slot: slot,
                target,
                original_target: 1 + (side * MAX_TEAM) as u8 + pokemon,
                ..queued
            };
            // Gen 4's: deductPP, moveUsed, then useMove (no BeforeMove: no confusion, paralysis
            // or flinch), and a Choice item's choicelock if it worked.
            if gen4 {
                if slot < STRUGGLE {
                    let pp = self.pp_mut(s, p, slot);
                    *pp = pp.saturating_sub(1);
                    self.st_mut(s, p).moves_used |= 1 << slot;
                }
                let locks = &mut self.st_mut(s, p).volatiles.locks;
                locks.set_last_move(slot);
                locks.set_last_move_target(target);
                let data = self.move_data(s, p, slot);
                let (_, result) =
                    self.use_move(&action, data, Some((side, pokemon)), false, false, None);
                // useMove's `moveThisTurnResult` (a handler's own kept), which the gen 4
                // Metronome item reads next turn.
                let recorded = match std::mem::take(&mut self.move_result_set) {
                    MoveResult::None => result,
                    set => set,
                };
                self.set_move_result(s, p, recorded);
                if result == MoveResult::Success {
                    self.choice_lock_gen4(s, p);
                }
                // useMove leaves Pursuit the activeMove, which the switch action's
                // clearActiveMove makes `battle.lastMove` (Copycat's).
                if self.rules.generation == 4 {
                    self.last_move = data.move_id.map_or(LastMove::None, LastMove::Move);
                }
                continue;
            }
            self.run_move(action);
        }
    }

    /// `runEvent('SwitchOut')` for a Pokémon with HP leaving: Regenerator heals a third of its
    /// max HP (Champions: `Pokemon.heal`, so no TryHeal and no Heal Block); Natural Cure cures
    /// its status; Zero to Hero turns Palafin into Palafin-Hero.
    fn switch_out_event(&mut self, side: usize, pokemon: u8) {
        // The status's onSwitchOut first (Showdown 437926906 moved them from onSwitchIn): gens
        // 1-2's tox becomes plain poison (data/mods/gen2/conditions.ts); gen 3's slp takes back
        // the turns Sleep Talk or Snore went on (`skippedTime`, data/mods/gen3/conditions.ts).
        let generation = self.rules.generation;
        let mon = self.mon_mut(side, pokemon);
        if generation <= 2 && mon.status == Status::Toxic {
            mon.status = Status::Poison;
        } else if generation == 3 && mon.status == Status::Sleep {
            mon.status_time = mon.status_time.saturating_add(mon.skipped_time());
            mon.set_skipped_time(0);
        }
        match self.ability(side, pokemon) {
            // (Not at 0 HP: heal and cureStatus do nothing to a Pokémon Pursuit knocked out.)
            Ability::Regenerator if self.mon(side, pokemon).hp > 0 => {
                let mon = self.mon_mut(side, pokemon);
                let max_hp = mon.max_hp();
                mon.hp = (mon.hp + max_hp / 3).min(max_hp);
            }
            Ability::NaturalCure if self.mon(side, pokemon).hp > 0 => {
                self.clear_status(side, pokemon);
            }
            // Zero to Hero's: Palafin becomes Palafin-Hero for the rest of the battle (a
            // permanent formeChange, keeping the ability).
            Ability::ZeroToHero => {
                let base = self
                    .mon(side, pokemon)
                    .base_species(self.dex(), self.sheet(side, pokemon));
                if self.dex().species(base).id == "palafin" {
                    self.mon_mut(side, pokemon).set_forme_changed();
                }
            }
            _ => {}
        }
    }

    /// Receiver's and Power of Alchemy's onAllyFaint, in the Faint event for a fainting Pokémon:
    /// each live ally with either takes its ability (`setAbility`: not a `noreceiver` or
    /// `cantsuppress` one, or No Ability), which Starts. The event gathers the allies' Receiver
    /// and Power of Alchemy and the Pokémon's own Illusion (onFaint), suppressed or not:
    /// equally fast ones tie.
    fn receiver(&mut self, side: usize, pokemon: u8) {
        let receivers: Vec<(usize, u8)> = self
            .live_actives(side)
            .into_iter()
            .filter(|&(s, p)| {
                p != pokemon
                    && matches!(
                        self.st(s, p).ability,
                        Ability::Receiver | Ability::PowerOfAlchemy
                    )
            })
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
            if matches!(
                self.ability(ally.0, ally.1),
                Ability::Receiver | Ability::PowerOfAlchemy
            ) && ability != Ability::NoAbility
                && !ability_flag(self.dex(), ability, "noreceiver")
                && !ability_flag(self.dex(), ability, "cantsuppress")
            {
                self.set_ability_event(ally, ability);
            }
        }
    }

    /// `runSwitch`: handles every queued switch-in at once, after sorting every active Pokémon,
    /// fainted or not, by cached speed. The `SwitchIn` handlers then run in that order, so they
    /// draw nothing more.
    pub(super) fn run_switch(&mut self, first: (usize, u8)) {
        let generation = self.rules.generation;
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
        // White Herb's onAnySwitchIn (priority -2; gens 1-4's 0, no priority of their own) from
        // every live holder, switching in or not, at its place in the speed order (fieldEvent's
        // singleEvent: not while the item is suppressed).
        for (rank, h) in speeds.iter().enumerate() {
            let (side, pokemon) = h.effect;
            let mon = self.mon(side, pokemon);
            if mon.hp > 0
                && !mon.fainted()
                && self.held_item(side, pokemon) == ItemEffect::WhiteHerb
            {
                let priority = if generation <= 4 { 0 } else { -2 };
                handlers.push((priority, rank, 8, (side, pokemon), SwitchIn::WhiteHerb));
            }
            // Mirror Herb's (priority -3) and Eject Pack's (-4) onAnySwitchIn, likewise.
            let held = self.held_item(side, pokemon);
            if mon.hp > 0 && !mon.fainted() {
                match held {
                    ItemEffect::MirrorHerb => {
                        handlers.push((-3, rank, 8, (side, pokemon), SwitchIn::WaitingItem(held)));
                    }
                    ItemEffect::EjectPack => {
                        handlers.push((-4, rank, 8, (side, pokemon), SwitchIn::WaitingItem(held)));
                    }
                    _ => {}
                }
            }
            // Opportunist's onAnySwitchIn (priority -3), likewise.
            if mon.hp > 0
                && !mon.fainted()
                && self.st(side, pokemon).ability == Ability::Opportunist
            {
                handlers.push((-3, rank, 7, (side, pokemon), SwitchIn::Opportunist));
            }
            // Pastel Veil's onAnySwitchIn (priority 0: its onStart, so not a SwitchIn handler of
            // its own) and Commander's (priority -2), likewise.
            if !mon.fainted() {
                match self.st(side, pokemon).ability {
                    Ability::PastelVeil => {
                        handlers.push((0, rank, 7, (side, pokemon), SwitchIn::PastelVeil));
                    }
                    Ability::Commander => {
                        handlers.push((-2, rank, 7, (side, pokemon), SwitchIn::Commander));
                    }
                    _ => {}
                }
            }
        }
        for &(rank, (side, pokemon)) in &order {
            // tox's onSwitchIn (a status: sub-order 0, first of the switcher's own). (Gens 1-2's
            // tox has none: data/mods/gen2/conditions.ts, onSwitchOut.)
            if self.mon(side, pokemon).status == Status::Toxic && generation >= 3 {
                handlers.push((0, rank, 0, (side, pokemon), SwitchIn::Toxic));
            }
            // Gen 4's arceus species condition's onSwitchIn (the forme of its Plate).
            if generation == 4
                && self
                    .dex()
                    .species(self.species_of(side, pokemon))
                    .base_species
                    == "Arceus"
            {
                handlers.push((0, rank, 1, (side, pokemon), SwitchIn::ArceusForme));
            }
            if let Some(priority) = self.ability_switch_in_priority(side, pokemon) {
                handlers.push((priority, rank, 7, (side, pokemon), SwitchIn::Ability));
            }
            // (Gens 1-4: the hazards and the wishes are EntryHazard handlers, run in switchIn.)
            if generation <= 4 {
                if self.held_item(side, pokemon) == ItemEffect::Metronome {
                    handlers.push((0, rank, 8, (side, pokemon), SwitchIn::Item));
                }
                continue;
            }
            // Gen 5's slp onSwitchIn (data/mods/gen5/conditions.ts): the counter starts over.
            // (Gen 3's: see `run_switch_gen4`.)
            if self.rules.generation == 5 && self.mon(side, pokemon).status == Status::Sleep {
                handlers.push((0, rank, 0, (side, pokemon), SwitchIn::SleepReset));
            }
            // Healing Wish's slot condition, only while there is one (a gathered handler counts:
            // faints are processed after it, and an ended battle stops the rest).
            // Lunar Dance's likewise, in the order the two were made (SwitchIn handlers tie
            // by `effectOrder`).
            let slot = self.slot_of(side, pokemon).expect("switchers are active");
            let c = self.sides[side].slot_conditions[slot];
            let mut wishes = [
                (c.healing_wish, SwitchIn::HealingWish),
                (c.lunar_dance, SwitchIn::LunarDance),
            ];
            if c.lunar_dance_first {
                wishes.swap(0, 1);
            }
            for (present, wish) in wishes {
                if present {
                    handlers.push((0, rank, 3, (side, pokemon), wish));
                }
            }
            if c.heal_replacement {
                handlers.push((0, rank, 3, (side, pokemon), SwitchIn::HealReplacement));
            }
            for hazard in self.sides[side].hazards.in_order() {
                handlers.push((0, rank, 4, (side, pokemon), SwitchIn::Hazard(hazard)));
            }
            match self.held_item(side, pokemon) {
                // (White Herb's onStart is not one: an item with onAnySwitchIn keeps only that.)
                ItemEffect::Metronome => {
                    handlers.push((0, rank, 8, (side, pokemon), SwitchIn::Item));
                }
                // A seed's and Room Service's onStart run as SwitchIn handlers of priority -1,
                // Booster Energy's as one of -2.
                ItemEffect::Seed(_) | ItemEffect::RoomService => {
                    handlers.push((-1, rank, 8, (side, pokemon), SwitchIn::Item));
                }
                ItemEffect::BoosterEnergy => {
                    handlers.push((-2, rank, 8, (side, pokemon), SwitchIn::Item));
                }
                ItemEffect::PrimalOrb => {
                    handlers.push((-1, rank, 8, (side, pokemon), SwitchIn::Primal));
                }
                _ => {}
            }
        }
        handlers.sort_by_key(|&(priority, rank, sub_order, _, _)| (-priority, rank, sub_order));
        for &(_, _, _, (side, pokemon), handler) in &handlers {
            if !self.switch_in_handler(side, pokemon, handler) {
                continue;
            }
            self.faint_messages(true);
            if self.is_ended() {
                return;
            }
        }
        // Gen 4: every active Pokémon's `substitutebroken` goes (Showdown 437926906; it was the
        // switcher's foes').
        if generation == 4 {
            for s in 0..2 {
                for (s, p) in self.live_actives(s) {
                    self.st_mut(s, p).volatiles.substitute_broken = 0;
                }
            }
        }
    }

    /// The priority of the Pokémon's ability's SwitchIn handler (its `onSwitchIn`, or its
    /// `onStart` run as one), `None` without one. Gens 3 and 4 have their own (Showdown
    /// 437926906); gen 3's weather abilities have one only on turn 0 (later they start in
    /// switchIn's AfterEntryHazard).
    fn ability_switch_in_priority(&self, side: usize, pokemon: u8) -> Option<i8> {
        let ability = self.st(side, pokemon).ability;
        match self.rules.generation {
            ..=2 => None,
            3 => match ability {
                Ability::AirLock | Ability::CloudNine if self.turn == 0 => Some(4),
                Ability::Drizzle | Ability::Drought | Ability::SandStream | Ability::Forecast
                    if self.turn == 0 =>
                {
                    Some(3)
                }
                Ability::Pressure => Some(3),
                Ability::Intimidate => Some(2),
                Ability::Trace => Some(1),
                Ability::Truant => Some(0),
                _ => None,
            },
            4 => match ability {
                Ability::AirLock | Ability::CloudNine => Some(13),
                Ability::Trace => Some(12),
                Ability::Drizzle
                | Ability::Drought
                | Ability::SandStream
                | Ability::SnowWarning => Some(11),
                Ability::Intimidate => Some(10),
                Ability::Download => Some(9),
                Ability::Anticipation => Some(8),
                Ability::Forewarn => Some(7),
                Ability::Frisk => Some(6),
                Ability::SlowStart => Some(5),
                Ability::MoldBreaker => Some(4),
                Ability::Pressure => Some(3),
                Ability::FlowerGift | Ability::Forecast => Some(2),
                Ability::Klutz => Some(1),
                Ability::Gluttony | Ability::Truant => Some(0),
                _ => None,
            },
            _ => ability_switch_in_priority(ability),
        }
    }

    /// Gen 4's arceus species condition's onSwitchIn: an Arceus with Multitype (raw `ability`)
    /// takes the forme of its Plate (`onPlate`), Arceus without one. Not for one the hazards
    /// knocked out: Showdown changes its forme, but the faint's clearVolatile (after runSwitch,
    /// here before) sets its species back.
    fn arceus_forme_gen4(&mut self, side: usize, pokemon: u8) -> bool {
        if self.st(side, pokemon).ability != Ability::Multitype || self.mon(side, pokemon).fainted()
        {
            return false;
        }
        let dex = self.dex();
        let plate = self
            .mon(side, pokemon)
            .item()
            .map(|id| dex.item(id))
            .and_then(|i| i.extra.get("onPlate"))
            .and_then(serde_json::Value::as_str);
        let target = plate.map_or_else(|| "Arceus".to_string(), |t| format!("Arceus-{t}"));
        if dex.species(self.species_of(side, pokemon)).name != target
            && let Some(forme) = dex.species_id(&target)
        {
            self.forme_change(side, pokemon, forme);
        }
        true
    }

    /// Runs one SwitchIn handler; false if it was skipped (its holder fainted, its hazard gone).
    fn switch_in_handler(&mut self, side: usize, pokemon: u8, handler: SwitchIn) -> bool {
        match handler {
            SwitchIn::ArceusForme => return self.arceus_forme_gen4(side, pokemon),
            SwitchIn::HealingWish => self.healing_wish_swap(side, pokemon, false, false),
            SwitchIn::LunarDance => self.healing_wish_swap(side, pokemon, false, true),
            SwitchIn::HealReplacement => self.heal_replacement(side, pokemon),
            _ if self.mon(side, pokemon).fainted() => return false,
            SwitchIn::Toxic => {
                self.mon_mut(side, pokemon).set_toxic_stage(0);
            }
            SwitchIn::SleepReset => {
                let mon = self.mon_mut(side, pokemon);
                mon.status_time = mon.status_start;
            }
            SwitchIn::Hazard(hazard) => {
                if !self.sides[side].hazards.has(hazard) {
                    return false;
                }
                self.hazard_switch_in(side, pokemon, hazard);
            }
            SwitchIn::Ability => self.ability_switch_in(side, pokemon),
            SwitchIn::WhiteHerb => self.white_herb(side, pokemon),
            SwitchIn::Opportunist => self.opportunist_copy((side, pokemon)),
            SwitchIn::PastelVeil => {
                if self.ability(side, pokemon) == Ability::PastelVeil {
                    self.pastel_veil_start(side);
                }
            }
            SwitchIn::Commander => {
                if self.ability(side, pokemon) == Ability::Commander {
                    self.commander_update(side, pokemon);
                }
            }
            SwitchIn::Primal => self.primal_reversion(side, pokemon),
            SwitchIn::WaitingItem(kind) => {
                self.waiting_item((side, pokemon), kind, (side, pokemon));
            }
            // The item's onStart runs as its SwitchIn handler: Metronome adds its volatile
            // (unless it is there already, from Baton Pass).
            SwitchIn::Item if matches!(self.item(side, pokemon), ItemEffect::Seed(_)) => {
                self.seed(side, pokemon);
            }
            SwitchIn::Item if self.item(side, pokemon) == ItemEffect::RoomService => {
                self.room_service(side, pokemon);
            }
            // Booster Energy's onStart (fieldEvent's singleEvent: not under Klutz or Magic
            // Room, and then it is never started, so its Update never uses it) starts it,
            // then runs its Update.
            SwitchIn::Item if self.held_item(side, pokemon) == ItemEffect::BoosterEnergy => {
                if self.item(side, pokemon) == ItemEffect::BoosterEnergy {
                    self.booster_energy_start(side, pokemon);
                }
            }
            SwitchIn::Item => {
                // fieldEvent's SwitchIn is suppressed by Klutz and Embargo (gen 4's too since
                // Showdown 437926906: no more singleEvent('Start')).
                let item = self.item(side, pokemon);
                if item == ItemEffect::Metronome
                    && !self.st(side, pokemon).volatiles.assorted.metronome()
                {
                    // addVolatile('metronome'): its Immunity and TryAddVolatile events, whose
                    // sorts can draw (gens 3+; nothing stops it).
                    if self.rules.generation >= 3 && self.mon(side, pokemon).hp > 0 {
                        self.immunity_event((side, pokemon));
                        self.try_add_volatile_abilities((side, pokemon), "metronome");
                    }
                    let state = self.st_mut(side, pokemon);
                    state.volatiles.assorted.set_metronome(true);
                    state.metronome = MetronomeState::EMPTY;
                }
            }
        }
        true
    }

    /// `BeforeSwitchIn`, once the Pokémon has taken its position: Illusion disguises it as the
    /// last Pokémon after it in the team list that has not fainted, if there is one. Gen 4's
    /// arceus condition (onBeforeSwitchIn) makes an Arceus Normal-type (setType: refused with
    /// Multitype, which keeps its forme's type).
    pub(super) fn before_switch_in(&mut self, side: usize, slot: usize) {
        let pokemon = self.active(side, slot);
        if self.rules.generation == 4
            && self
                .dex()
                .species(self.species_of(side, pokemon))
                .base_species
                == "Arceus"
        {
            self.set_types(side, pokemon, &[Type::Normal]);
        }
        // A runEvent: not while the ability is suppressed (Neutralizing Gas, a passed Gastro
        // Acid).
        if self.ability(side, pokemon) != Ability::Illusion {
            return;
        }
        let count = usize::from(self.sides[side].brought_count);
        let disguise = self.sides[side].brought[slot + 1..count]
            .iter()
            .rev()
            .find(|&&p| !self.mon(side, p).fainted())
            .copied();
        let state = self.st_mut(side, pokemon);
        state.volatiles.assorted.set_illusion(disguise.is_some());
        state.illusion_of = disguise.unwrap_or(0);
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
        let generation = self.rules.generation;
        // (A target behind a Substitute, and a user already transformed, only from gen 5; a
        // transformed target from gen 2.)
        if self.mon(s, p).fainted()
            || them.volatiles.substitute > 0 && generation >= 5
            || self.transformed(s, p) && generation >= 2
            || self.transformed(side, user) && generation >= 5
            || them.volatiles.assorted.illusion()
            || me.volatiles.assorted.illusion()
            || self.mon(s, p).kept_illusion()
            || self.mon(side, user).kept_illusion()
            // Nothing transforms into Eternatus-Eternamax; a Stellar Pokémon transforms into
            // nothing; Ogerpon and Terapagos do not transform into each other, or from or into a
            // Pokémon, while either has Terastallized.
            || self.dex().species(self.species_of(s, p)).id == "eternatuseternamax"
            || self.terastallized_type(side, user) == Some(Type::Stellar)
            || ["Ogerpon", "Terapagos"]
                .contains(&self.dex().species(self.species_of(s, p)).base_species.as_str())
                && (self.mon(side, user).terastallized() || self.mon(s, p).terastallized())
        {
            return false;
        }
        let dex = self.dex();
        let species = self.species_of(s, p);
        let moves = self.moves_of(s, p);
        let sheet = self.sheet(side, user);
        let speed = calc::stored_stats(
            self.rules.stat_formula(),
            dex.species(species),
            sheet.spread,
            sheet.level,
            dex.nature(sheet.nature),
        )[stat::SPE];
        // getTypes runs the Type event: an Arceus's or Silvally's onType first.
        let species_types: Vec<u8> = match self.multitype_type(&them, s, p, dex.species(species)) {
            Some(t) => vec![t as u8 + 1],
            None => dex
                .species(species)
                .types
                .iter()
                .map(|&t| t as u8 + 1)
                .collect(),
        };
        let times_attacked = self.mon(s, p).times_attacked();
        // Encore, Disable and lastMove name moves, which may sit in another slot of
        // the new moves, or in none.
        let old_moves = self.moves_of(side, user);
        let new_slot = |slot: u8| {
            let id = old_moves.get(usize::from(slot)).copied().flatten()?;
            moves.iter().position(|&m| m == Some(id)).map(|i| i as u8)
        };
        let mut locks = me.volatiles.locks;
        // A last move not among the new moves (Transform itself, nearly always) is kept by id as
        // a called move is (Sketch and Mimic copy it).
        let mut called_move = me.called_move;
        if let Some(slot) = locks.last_move().filter(|&slot| slot < STRUGGLE) {
            locks.set_last_move(new_slot(slot).unwrap_or(CALLED));
            if new_slot(slot).is_none() {
                called_move = old_moves[usize::from(slot)];
            }
        }
        if locks.encore() > 0 && !locks.encore_gone() {
            locks.move_encore(new_slot(locks.encore_slot()));
        }
        // (Gen 1's Disable names a slot, not a move: data/mods/gen1/moves.ts.)
        if locks.disable() > 0
            && !locks.disable_gone()
            && !locks.disable_called()
            && self.rules.generation != 1
        {
            locks.move_disable(new_slot(locks.disable_slot()));
        }
        let mut assorted = me.volatiles.assorted;
        if let Some(lock) = assorted.choice_lock().filter(|&l| l < STRUGGLE) {
            assorted.set_choice_lock(Some(new_slot(lock).unwrap_or(Assorted::CHOICE_GONE)));
        }
        let gen6 = self.rules.generation >= 6;
        // Gens 1-4 keep a max PP for each copied move (pokemon.ts transformInto, `gen >= 5`):
        // `calculatePP(move, this.ppUps[i] || 0)`, the copied move with the user's own PP Ups
        // for that slot (none for a slot it has no move in, nor one of Trump Card or a
        // noPPBoosts move); gen 4's Leppa Berry fills to it (gen4doublescustomgame 53550
        // battle 44).
        let mut max_pp: [u8; 4] = if generation <= 4 {
            let own = self.sheet(side, user).moves;
            std::array::from_fn(|i| {
                let ups = own[i].map_or(0, |m| {
                    let d = dex.move_data(m);
                    if d.no_pp_boosts || d.id == "trumpcard" {
                        0
                    } else {
                        3
                    }
                });
                moves[i].map_or(0, |m| {
                    let d = dex.move_data(m);
                    crate::calc::calculate_pp(generation, d.pp, d.no_pp_boosts, ups)
                })
            })
        } else {
            [0; 4]
        };
        if generation <= 4 {
            let target_mon = self.mon(s, p);
            let target_transform = self.st(s, p).transform;
            for i in 0..4u8 {
                let sketched = target_mon.sketched.is_some()
                    && target_mon.sketch_slot == i
                    && target_transform.species.is_none();
                let copied = target_transform.species.is_some()
                    && target_transform.max_pp[usize::from(i)]
                        & crate::battle::Transformed::NO_TARGET
                        != 0;
                if self.mimicked(s, p, i) || sketched || copied {
                    max_pp[usize::from(i)] |= crate::battle::Transformed::NO_TARGET;
                }
            }
        }
        let terastallized = self.mon(side, user).terastallized();
        let state = self.st_mut(side, user);
        state.transform.max_pp = max_pp;
        state.volatiles.locks = locks;
        state.called_move = called_move;
        state.volatiles.assorted = assorted;
        state.transform.species = Some(species);
        state.transform.flag_cleared = false;
        // pokemon.ts transformInto: `hpType` and `hpPower` are the target's before gen 5.
        state.transform.hp_from = if generation >= 5 {
            0
        } else {
            pokemon_code(s, p)
        };
        state.transform.moves = moves;
        for (pp, m) in state.transform.pp.iter_mut().zip(moves) {
            *pp = m.map_or(0, |m| dex.move_data(m).pp.min(5));
        }
        state.moves_used = 0;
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
        state.added_type = them.added_type;
        state.stats = them.stats;
        state.speed = speed as i16;
        state.boosts = them.boosts;
        // `knownType = this.isAlly(pokemon) && pokemon.knownType`: unknown after copying a foe,
        // known again if the Pokémon is Terastallized.
        if (s != side || them.unknown_type()) && !terastallized {
            state.attacked_by |= ActiveState::TYPE_NOT_KNOWN;
        } else {
            state.attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
        }
        // The critical-hit volatiles (gen 6 on: before, the user keeps its own and copies none).
        if gen6 {
            let (theirs, mine) = (them.volatiles.assorted, &mut state.volatiles.assorted);
            mine.set_focus_energy(theirs.focus_energy());
            mine.set_dragon_cheer(theirs.dragon_cheer());
            state.volatiles.chi_strike = them.volatiles.chi_strike;
            // Laser Focus is removed and added afresh (duration 2), as the others are.
            state.volatiles.laser_focus = if them.volatiles.laser_focus > 0 { 2 } else { 0 };
        }
        // `weighthg` is the target's (as Autotomize left it).
        state.weight = them.weight.filter(|&(set_for, _)| set_for == species);
        // (Gen 4 and before: the same ability Starts again too, pokemon.ts setAbility; gen 3:
        // none Starts.)
        let gained = (state.ability != them.ability || self.rules.generation <= 4)
            && self.rules.generation > 3;
        // The critical-hit volatiles' addVolatile events (before setAbility).
        if gen6 {
            self.crit_volatile_copy_events((side, user), &them);
        }
        self.mon_mut(side, user).set_times_attacked(times_attacked);
        // Gen 1: the modified stats are copied too.
        if generation == 1 {
            self.st_mut(side, user).modified = them.modified;
        }
        // setAbility: the old ability Ends, and a different one Starts (Intimidate acts again).
        self.ability_end(side, user);
        self.st_mut(side, user).ability = them.ability;
        self.renew_ability_state(side, user);
        if gained {
            self.ability_start(side, user);
        }
        // Gen 1: the side's last selected move slot goes back to 0 (Showdown 035c1a1f3).
        if generation == 1 {
            self.sides[side].gen1.slot = 0;
        }
        if self.rules.generation == 4 {
            self.transform_forme_gen4(side, user);
        }
        true
    }

    /// Gen 4's transformInto ends with Giratina's and Arceus's formes following the user's own
    /// held item (Griseous Orb; a Plate's `onPlate`): formeChange, whose setSpecies gives the
    /// user its own stats on that forme and the forme's types.
    fn transform_forme_gen4(&mut self, side: usize, user: u8) {
        let dex = self.dex();
        let species = dex.species(self.species_of(side, user));
        let item = self.mon(side, user).item().map(|id| dex.item(id));
        let forme = match species.base_species.as_str() {
            "Giratina" => {
                let orb = item.is_some_and(|i| i.id == "griseousorb");
                match species.name.as_str() {
                    "Giratina" if orb => Some("Giratina-Origin".to_string()),
                    "Giratina-Origin" if !orb => Some("Giratina".to_string()),
                    _ => None,
                }
            }
            "Arceus" => {
                let plate = item
                    .and_then(|i| i.extra.get("onPlate"))
                    .and_then(serde_json::Value::as_str);
                let forme = plate.map_or_else(|| "Arceus".to_string(), |t| format!("Arceus-{t}"));
                (species.name != forme).then_some(forme)
            }
            _ => None,
        };
        let Some(forme) = forme.and_then(|name| dex.species_id(&name)) else {
            return;
        };
        let stats = self.species_stats(side, user, forme);
        let state = self.st_mut(side, user);
        state.transform.species = Some(forme);
        state.stats.copy_from_slice(&stats[stat::ATK..=stat::SPE]);
        state.speed = stats[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.added_type = 0;
        state.removed_types = 0;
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
        // Heavy-Duty Boots: every hazard but a Poison type's absorbing of Toxic Spikes passes it.
        let boots = self.item(side, pokemon) == ItemEffect::HeavyDutyBoots;
        match hazard {
            // G-Max Steelsurge's onSwitchIn: a Steel-typed Stealth Rock.
            Hazard::StealthRock | Hazard::GmaxSteelsurge if !boots => {
                let chart = &self.dex().type_chart;
                let rock = if hazard == Hazard::StealthRock {
                    Type::Rock
                } else {
                    Type::Steel
                };
                let type_mod = chart.effectiveness(rock, &types).clamp(-6, 6);
                let damage = if type_mod >= 0 {
                    (max_hp << type_mod) / 8
                } else {
                    max_hp / (8 << -type_mod)
                };
                self.deal_damage(side, pokemon, damage.max(1));
            }
            Hazard::Spikes if grounded && !boots => {
                let layers = self.sides[side].hazards.spikes();
                let share = [0, 3, 4, 6][usize::from(layers)];
                self.deal_damage(side, pokemon, (share * max_hp / 24).max(1));
            }
            Hazard::ToxicSpikes if grounded => {
                if types.contains(&Type::Poison) {
                    self.sides[side].hazards.remove(Hazard::ToxicSpikes);
                } else if !types.contains(&Type::Steel) && !boots {
                    let status = if self.sides[side].hazards.toxic_spikes() >= 2 {
                        Status::Toxic
                    } else {
                        Status::Poison
                    };
                    let effect = StatusEffect::ToxicSpikes;
                    self.try_set_status_by((side, pokemon), status, foe, effect);
                }
            }
            Hazard::StickyWeb if grounded && !boots => {
                let mut boosts = [0; 7];
                boosts[4] = -1;
                // From the foe's first active Pokémon (`side.foe.active[0]`); gen 8's (data/mods/
                // gen8/moves.ts) from the Pokémon that set it (`effectState.source`, still the
                // setter after Court Change: an ally then, for Defiant and Competitive).
                let source = if self.rules.generation <= 8 {
                    self.sides[side].hazards.web_source()
                } else {
                    self.sides[1 - side].active[0].map(|p| (1 - side, p))
                };
                self.boost_by((side, pokemon), &boosts, source, BoostCause::Other);
            }
            _ => {}
        }
    }

    /// `runEvent('Swap')` for a Pokémon Ally Switch put in a position: Healing Wish's and Lunar
    /// Dance's onSwap (slot conditions of the same holder: with both up they tie, a shuffle).
    pub(super) fn wishes_swap(&mut self, side: usize, pokemon: u8) {
        let Some(slot) = self.slot_of(side, pokemon) else {
            return;
        };
        let c = self.sides[side].slot_conditions[slot];
        let mut handlers: Handlers<bool> = [(c.healing_wish, false), (c.lunar_dance, true)]
            .into_iter()
            .filter(|&(present, _)| present)
            .map(|(_, lunar)| self.handler((side, pokemon), 0, sub_order::SLOT_CONDITION, lunar))
            .collect();
        self.sort_handlers(&mut handlers);
        for h in handlers {
            self.healing_wish_swap(side, pokemon, true, h.effect);
        }
    }

    /// Healing Wish's `onSwap` (Lunar Dance's when `lunar`): a Pokémon arriving in its position
    /// (switching in, or by Ally Switch when `swap`) that is hurt or has a status (or, for Lunar
    /// Dance, a move short of its max PP) is fully healed and cured (and its PP restored), and
    /// the wish is used up. A swap leaves it dormant for switch-ins (see
    /// `healing_wish_dormant`).
    pub(super) fn healing_wish_swap(&mut self, side: usize, pokemon: u8, swap: bool, lunar: bool) {
        let Some(slot) = self.slot_of(side, pokemon) else {
            return;
        };
        let c = &mut self.sides[side].slot_conditions[slot];
        let (present, dormant) = if lunar {
            (&mut c.lunar_dance, &mut c.lunar_dance_dormant)
        } else {
            (&mut c.healing_wish, &mut c.healing_wish_dormant)
        };
        // Gen 7's conditions (data/mods/gen7/moves.ts) have only onSwitchIn, used up by any
        // Pokémon that has not fainted, full HP or not.
        let gen7 = self.rules.generation <= 7;
        if !*present || !swap && *dormant || gen7 && swap {
            return;
        }
        *dormant |= swap;
        let mon = self.mon(side, pokemon);
        let pp_used = lunar
            && (0..4u8).any(|i| {
                self.moves_of(side, pokemon)[usize::from(i)].is_some()
                    && self.pp_of(side, pokemon, i) < self.max_pp_of(side, pokemon, i)
            });
        // Gen 4's (data/mods/gen4/moves.ts): a Pokémon the hazards knocked out is asked to
        // switch out (`switchFlag`), the wish staying for the next one in.
        if mon.hp == 0 && self.rules.generation <= 4 && !swap {
            self.mon_mut(side, pokemon).set_switch_flag(true);
            return;
        }
        if mon.fainted()
            || !gen7 && mon.hp >= mon.max_hp() && mon.status == Status::None && !pp_used
        {
            return;
        }
        let max_hp = mon.max_hp();
        self.mon_mut(side, pokemon).hp = max_hp;
        self.clear_status(side, pokemon);
        if lunar {
            for i in 0..4u8 {
                if self.moves_of(side, pokemon)[usize::from(i)].is_some() {
                    *self.pp_mut(side, pokemon, i) = self.max_pp_of(side, pokemon, i);
                }
            }
        }
        // Gen 4's onSwitchIn also sets `target.lastMove = this.lastMove` (Mimic reads it).
        if self.rules.generation == 4
            && let LastMove::Move(id) = self.last_move
        {
            let state = &mut self.sides[side].slots[slot];
            state.volatiles.locks.set_last_move(CALLED);
            state.called_move = Some(id);
        }
        let c = &mut self.sides[side].slot_conditions[slot];
        if lunar {
            c.lunar_dance = false;
            c.lunar_dance_dormant = false;
        } else {
            c.healing_wish = false;
            c.healing_wish_dormant = false;
        }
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

    /// `runEvent('DragOut')`, run when a move would drag the Pokémon out and again as it is
    /// dragged: Ingrain's onDragOut and Guard Dog's and Suction Cups' (breakable, and the move
    /// that drags is still the active move) keep it in. Their nulls do not fail the move. The
    /// handlers are sorted first: Ingrain's onDragOut and every `skydrop` holder's onAnyDragOut
    /// (volatiles at priority 0) tie when equally fast, a shuffle; the others are one
    /// each at their own priorities.
    pub(super) fn drag_out_stopped(&mut self, side: usize, pokemon: u8) -> bool {
        let mut handlers: Handlers<()> = Handlers::new();
        if self.st(side, pokemon).volatiles.lingering.ingrain() {
            handlers.push(self.handler((side, pokemon), 0, sub_order::CONDITION, ()));
        }
        let holders: Vec<(usize, u8)> = self.sky_drops().map(|(holder, _)| holder).collect();
        for holder in holders {
            handlers.push(self.handler(holder, 0, sub_order::CONDITION, ()));
        }
        if handlers.len() >= 2 {
            self.sort_handlers(&mut handlers);
        }
        let volatiles = &self.st(side, pokemon).volatiles;
        // `commanding`'s and `commanded`'s onDragOut (priority 2) too, and Dynamax's; a
        // `skydrop` holder's onAnyDragOut keeps it and the Pokémon it lifted in.
        volatiles.commanding
            || volatiles.commanded != 0
            || volatiles.dynamax > 0
            || self
                .sky_drops()
                .any(|(holder, lifted)| holder == (side, pokemon) || lifted == (side, pokemon))
            || volatiles.lingering.ingrain()
            || matches!(
                self.breakable_ability(side, pokemon),
                Ability::GuardDog | Ability::SuctionCups
            )
    }

    /// `checkFainted`: mark fainted active Pokémon `fnt` and flag them for replacement.
    ///
    /// Since Showdown 437926906 a side with no one to switch in (`canSwitch`) is skipped: its
    /// fainted Pokémon keep their status and get no switch flag. Gen 4's (data/mods/gen4
    /// scripts.ts) flags only the first fainted Pokémon of each side; gens 1-3's
    /// (data/mods/gen3) leave out a fainted Pokémon whose own switch is still queued (a
    /// Pursuit knockout's), and flag only the first when only one side has any.
    pub(super) fn check_fainted(&mut self) {
        let generation = self.rules.generation;
        let candidates: [Small<usize, MAX_ACTIVE>; 2] = std::array::from_fn(|side| {
            let mut slots = Small::filled(0);
            if self.bench(side).is_empty() {
                return slots;
            }
            for slot in 0..self.active_per_side() {
                let p = self.active(side, slot);
                if self.mon(side, p).fainted()
                    && !(generation <= 3 && self.queued_switch_out(side, p))
                {
                    slots.push(slot);
                }
            }
            slots
        });
        let sides_with = candidates.iter().filter(|c| !c.is_empty()).count();
        let one_per_side = generation == 4 || generation <= 3 && sides_with == 1;
        for (side, slots) in candidates.iter().enumerate() {
            for &slot in slots.iter().take(if one_per_side { 1 } else { MAX_ACTIVE }) {
                let p = self.active(side, slot);
                let gen1 = generation == 1;
                let mon = self.mon_mut(side, p);
                // Gen 1: the faint's clearVolatile reset the modified stats with the status it
                // had then; kept in the unused `status_start` for the dump.
                if gen1 && mon.status != Status::Fainted {
                    mon.status_start = mon.status as u8;
                }
                mon.status = Status::Fainted;
                mon.set_switch_flag(true);
            }
        }
    }

    /// Whether `pokemon` of `side` is the one leaving in a queued switch (`queue.getSwitches()`'s
    /// `action.pokemon`).
    fn queued_switch_out(&self, side: usize, pokemon: u8) -> bool {
        (0..self.queue.len()).any(|i| {
            let a = self.queue.get(i);
            matches!(a.kind, ActionKind::Switch | ActionKind::InstaSwitch)
                && usize::from(a.side) == side
                && a.pokemon == pokemon
        })
    }

    /// `faintMessages`: process queued faints, then check for a winner if asked to, or if a
    /// faint queued another (Destiny Bond).
    /// Gen 6's contact-damage handlers (data/mods/gen6: Aftermath, Iron Barbs, Rough Skin,
    /// Rocky Helmet, Jaboca and Rowap Berry) and Liquid Ooze damage with `instafaint`: a Pokémon they knock out
    /// faints at once, `faintMessages(true)` (the last queued first).
    pub(super) fn instafaint(&mut self, side: usize, pokemon: u8) {
        if self.rules.generation <= 6
            && self.mon(side, pokemon).hp == 0
            && self.faint_queue.len > 0
            && !self.pivot_pending()
        {
            self.faint_queue.last_first();
            self.faint_messages(true);
        }
    }

    /// runEvent('Faint') for a fainting Pokémon: Soul-Heart's onAnyFaint, Destiny Bond's and
    /// Grudge's onFaint, Receiver's and Power of Alchemy's onAllyFaint.
    fn faint_event(
        &mut self,
        (side, pokemon): (usize, u8),
        source: Option<(usize, u8)>,
        future: bool,
    ) {
        // Soul-Heart's onAnyFaint (priority 1, first): each live active holder, by speed
        // (equally fast ones tie), gets +1 Special Attack (none once the faint leaves its foes
        // with no Pokémon: pokemonLeft has already counted it).
        self.soul_heart(side);
        let Some(slot) = self.slot_of(side, pokemon) else {
            return;
        };
        // Destiny Bond's onFaint: a foe's move that knocked it out takes the foe too, unless the
        // foe is Dynamaxed, and (Showdown 437926906; not gen 2's, data/mods/gen2/moves.ts) if
        // the foe still has HP.
        let bonded = self.sides[side].slots[slot]
            .volatiles
            .lingering
            .destiny_bond();
        let gen2 = self.rules.generation <= 2;
        if let Some((s, p)) = source.filter(|&(s, p)| {
            bonded
                && s != side
                && !future
                && !self.dynamaxed(s, p)
                && (gen2 || self.mon(s, p).hp > 0)
        }) {
            self.faint(s, p);
        }
        // Grudge's onFaint: the move (not a future move) of a user with HP (`!source?.hp`,
        // Showdown 437926906), ally or foe, loses all its PP (`lastMove`, in its move slots).
        let grudge = self.sides[side].slots[slot].volatiles.grudge;
        if let Some((s, p)) = source.filter(|&(s, p)| {
            grudge && !future && self.mon(s, p).hp > 0 && self.slot_of(s, p).is_some()
        }) && let Some(last) = self.st(s, p).volatiles.locks.last_move()
            && last < STRUGGLE
            && !self.last_z_off_slots(s, p)
        {
            *self.pp_mut(s, p, last) = 0;
        }
        self.receiver(side, pokemon);
    }

    /// Gens 1-4's runMove before its resolveFaints (Showdown 437926906): runEvent('Faint') for
    /// each queued faint whose event has not run (`faintEventDone`), those it queues included
    /// (Destiny Bond's), even while a pivot keeps the faints themselves pending.
    pub(super) fn faint_events_early(&mut self) {
        let mut index = 0;
        while let Some((side, pokemon, source, future, done)) = self.faint_queue.get(index) {
            if !done {
                self.faint_queue.set_event_done(index);
                self.faint_event((side, pokemon), source, future);
            }
            index += 1;
        }
    }

    /// Gens 1-4's resolveFaints keeps the faints pending while an active Pokémon has a move's
    /// switch flag (a pivot: U-turn, Baton Pass; `typeof switchFlag === 'string'`), except
    /// during that pivot's own move (its user still with HP) once every foe has no HP left.
    fn pivot_pending(&self) -> bool {
        if self.rules.generation > 4 {
            return false;
        }
        let pivot = (0..2)
            .flat_map(|s| self.live_actives(s))
            .any(|(s, p)| self.mon(s, p).switch_flag() && !self.mon(s, p).switch_flag_true());
        if !pivot {
            return false;
        }
        if self.active_pokemon == 0 {
            return true;
        }
        let (side, user) = pokemon_from_code(self.active_pokemon);
        let mon = self.mon(side, user);
        let own = mon.hp > 0 && mon.switch_flag() && !mon.switch_flag_true();
        let foes_down = self.sides[1 - side]
            .in_battle()
            .all(|p| self.mon(1 - side, p).hp == 0);
        !(own && foes_down)
    }

    /// `resolveFaints({checkWin, checkWinIfNoFaints})`.
    pub(super) fn resolve_faints(&mut self, check_win: bool, check_win_if_no_faints: bool) -> bool {
        if self.is_ended() || self.pivot_pending() {
            return false;
        }
        if self.faint_queue.len == 0 {
            return check_win_if_no_faints && self.check_win(None);
        }
        self.faint_messages(check_win)
    }

    pub(super) fn faint_messages(&mut self, mut check_win: bool) -> bool {
        if self.is_ended() || self.faint_queue.len == 0 || self.pivot_pending() {
            return false;
        }
        let mut last = None;
        let length = self.faint_queue.len;
        let mut last_source = None;
        let gen4 = self.rules.generation <= 4;
        while let Some((side, pokemon, source, future, done)) = self.faint_queue.shift() {
            last_source = source;
            if !self.mon(side, pokemon).fainted() {
                let left = self.faint_queue.len;
                // (Gens 1-4 run the Faint event before the faint counts, Showdown 437926906.)
                if gen4 && !done {
                    self.faint_event((side, pokemon), source, future);
                }
                let total = &mut self.sides[side].total_fainted;
                *total = (*total + 1).min(100);
                self.sides[side].fainted_this_turn = true;
                if !gen4 && !done {
                    self.faint_event((side, pokemon), source, future);
                }
                if self.slot_of(side, pokemon).is_some() {
                    // Its ability Ends before it counts as fainted (Cloud Nine's WeatherChange
                    // sort still includes it), but after `pokemonLeft` has counted it (no boosts
                    // once its side has none left: Neutralizing Gas's End restarting Intrepid
                    // Sword).
                    self.mon_mut(side, pokemon).set_left_counted();
                    self.ability_end(side, pokemon);
                }
                // The base game's formeRegression: a Mega Evolved Pokémon that is not transformed
                // faints in its submitted forme, with its submitted ability (Champions keeps the
                // Mega forme). Champions' clearVolatile also resets timesAttacked; the base
                // game's does not.
                let champions = self.champions();
                let morpeko = self.dex().species(self.sheet(side, pokemon).species).id == "morpeko";
                // Power Construct's formeRegression: a Zygarde-Complete (not transformed) faints
                // as its submitted forme, with that forme's max HP (updateMaxHp).
                let zygarde = matches!(
                    self.dex()
                        .species(self.sheet(side, pokemon).species)
                        .id
                        .as_str(),
                    "zygarde" | "zygarde10"
                );
                let sheet_max_hp = self.sheet(side, pokemon).stats[stat::HP];
                let perm_forme_regresses = self.mon(side, pokemon).perm_forme().is_some_and(|f| {
                    let id = self.dex().species(f).id.as_str();
                    id == "terapagosstellar" || id.starts_with("ogerpon") || id == "greninjaash"
                });
                // updateMaxHp does nothing when the submitted forme's base HP is the forme's
                // (Greninja-Ash's and Greninja-Bond's, Ogerpon's): a Dynamaxed Greninja-Ash
                // keeps its Dynamax max HP (clearVolatile does not End Dynamax).
                let regressed_hp_changes = self.mon(side, pokemon).perm_forme().is_some_and(|f| {
                    let dex = self.dex();
                    dex.species(f).base_stats[stat::HP]
                        != dex.species(self.sheet(side, pokemon).species).base_stats[stat::HP]
                });
                // Gen 8's Disguise (data/mods/gen8/abilities.ts) sets formeRegression: a busted
                // Mimikyu faints as Mimikyu.
                let mimikyu = self.rules.generation <= 8
                    && matches!(
                        self.dex()
                            .species(self.sheet(side, pokemon).species)
                            .id
                            .as_str(),
                        "mimikyu" | "mimikyutotem"
                    );
                let transformed = self
                    .slot_of(side, pokemon)
                    .is_some_and(|slot| self.sides[side].slots[slot].transform.species.is_some());
                let mon = self.mon_mut(side, pokemon);
                mon.set_fainted(true);
                // `delete pokemon.terastallized`: a fainted Pokémon is no longer Terastallized; a
                // Morpeko that Terastallized Hangry reverts (formeRegression) unless transformed.
                if mon.terastallized() && morpeko && !transformed {
                    mon.clear_forme_changed();
                }
                if zygarde && mon.forme_changed() && !transformed {
                    mon.clear_forme_changed();
                    mon.set_max_hp(sheet_max_hp);
                }
                if mimikyu && mon.forme_changed() && !transformed {
                    mon.clear_forme_changed();
                }
                // The Tera formes' formeRegression (not Tera Shift's Terapagos-Terastal, which
                // has none), and gen 8's Greninja-Ash's: the submitted forme and ability, and
                // its max HP.
                if perm_forme_regresses && !transformed {
                    mon.set_perm_forme(None);
                    if regressed_hp_changes {
                        mon.set_max_hp(sheet_max_hp);
                    }
                }
                mon.set_terastallized(false);
                if champions {
                    mon.set_times_attacked(0);
                } else if !transformed {
                    mon.clear_mega_evolved();
                }
                mon.set_kept_illusion(false);
                mon.set_volatile_staleness(false);
                if let Some(slot) = self.slot_of(side, pokemon) {
                    // clearVolatile(false): the slot's state goes, the switch flags stay. Its
                    // setSpecies makes `speed` the stored Speed (a fainted Pokémon still in its
                    // slot sorts its handlers by that: SideConditionStart).
                    self.release_trapped(side, pokemon);
                    self.sides[side].slots[slot] = self.fresh_state(side, pokemon);
                }
                if self.faint_queue.len > left {
                    let pursued = self.mon(side, pokemon).pursuit_activated();
                    // Gen 2: when Destiny Bond activates during Pursuit, only the target faints
                    // now; gens 3-4: no win check for it (Showdown 437926906).
                    if pursued && self.rules.generation <= 2 {
                        last = Some(side);
                        break;
                    }
                    check_win |= !(pursued && gen4);
                }
            }
            last = Some(side);
        }
        // Gen 1: a faint skips the rest of the turn (there are no residuals).
        if self.rules.generation == 1 {
            self.queue.clear();
        // Gen 3 singles: fainting skips to the residual, every active Pokémon's actions
        // cancelled (battle.ts faintMessages, `queue.cancelAction`; gen 2's cancels only the
        // moves).
        } else if self.rules.generation <= 3 && self.active_per_side() == 1 {
            let gen2 = self.rules.generation == 2;
            for s in 0..2 {
                for (_, p) in self.live_actives(s) {
                    if gen2 {
                        self.queue.cancel_move(s as u8, p);
                    } else {
                        self.queue.cancel(s as u8, p);
                    }
                }
            }
        }
        if check_win && self.check_win(last) {
            return true;
        }
        // AfterFaint, for the last Pokémon to faint: Moxie's, Chilling Neigh's and As One
        // (Glastrier)'s onSourceAfterFaint raise the Attack of the move user that knocked it out
        // by the number that fainted; Grim Neigh's and As One (Spectrier)'s its Special Attack;
        // Beast Boost's its best stat (unboosted, the first of equals).
        if let Some((s, p)) = last_source {
            let stat = match self.ability(s, p) {
                Ability::Moxie | Ability::ChillingNeigh | Ability::AsOneGlastrier => Some(0),
                Ability::GrimNeigh | Ability::AsOneSpectrier => Some(2),
                Ability::BeastBoost => Some(self.best_unboosted_stat(s, p)),
                _ => None,
            };
            if let Some(stat) = stat {
                let mut boosts = [0; 7];
                boosts[stat] = length as i8;
                self.boost((s, p), &boosts, (s, p));
            }
        }
        // Battle Bond's: once a battle, Greninja-Bond (not transformed, with HP, its foes with
        // Pokémon left) gets +1 Attack, Special Attack and Speed; gen 8's (data/mods/gen8/
        // abilities.ts) makes it Greninja-Ash instead (a permanent formeChange, with
        // formeRegression: it faints as Greninja-Bond).
        if let Some((s, p)) = last_source
            && self.has_ability(s, p, Ability::BattleBond)
            && !self.mon(s, p).bond_triggered()
            && self.mon(s, p).hp > 0
            && self.dex().species(self.species_of(s, p)).id == "greninjabond"
            && !self
                .slot_of(s, p)
                .is_some_and(|slot| self.sides[s].slots[slot].transform.species.is_some())
            // `foePokemonLeft`: the foes' brought Pokémon not yet fainted (`pokemonLeft`).
            && self.sides[1 - s]
                .in_battle()
                .any(|i| !self.mon(1 - s, i).fainted() && self.mon(1 - s, i).hp > 0)
        {
            if self.rules.generation <= 8 {
                let ash = self.dex().species_id("greninjaash").expect("in the dex");
                self.perm_forme_change(s, p, ash);
            } else {
                let mut boosts = [0; 7];
                boosts[0] = 1;
                boosts[2] = 1;
                boosts[4] = 1;
                self.boost((s, p), &boosts, (s, p));
            }
            self.mon_mut(s, p).set_bond_triggered();
        }
        // Eelevate's raises the best stat (unboosted) the same way.
        if let Some((s, p)) = last_source
            && self.has_ability(s, p, Ability::Eelevate)
        {
            let mut boosts = [0; 7];
            boosts[self.best_unboosted_stat(s, p)] = length as i8;
            self.boost((s, p), &boosts, (s, p));
        }
        false
    }

    /// `getBestStat(true, true)`: the highest stored stat but HP, the first of equals, as a
    /// boost index (0 Attack to 4 Speed).
    fn best_unboosted_stat(&self, side: usize, pokemon: u8) -> usize {
        let stats = self.st(side, pokemon).stats;
        let mut best = 0;
        for i in 1..5 {
            if stats[i] > stats[best] {
                best = i;
            }
        }
        best
    }

    /// The Faint event's Soul-Heart handlers for a Pokémon of `side` fainting (see
    /// [`Battle::faint_messages`]).
    fn soul_heart(&mut self, side: usize) {
        let mut handlers: Handlers<(usize, u8)> = Handlers::new();
        for s in [side, 1 - side] {
            for holder in self.live_actives(s) {
                if self.st(holder.0, holder.1).ability == Ability::SoulHeart {
                    handlers.push(self.handler(holder, 1, sub_order::ABILITY, holder));
                }
            }
        }
        if handlers.is_empty() {
            return;
        }
        self.sort_handlers(&mut handlers);
        for h in handlers {
            let (s, p) = h.effect;
            // The fainting Pokémon still counts in pokemon_left until its faint is marked.
            if self.ability(s, p) != Ability::SoulHeart || s != side && self.pokemon_left(side) <= 1
            {
                continue;
            }
            let mut boosts = [0; 7];
            boosts[2] = 1;
            self.boost((s, p), &boosts, (s, p));
        }
    }

    /// `checkWin`. When both sides run out at once, the side whose Pokémon fainted last wins
    /// (`this.gen > 4`); gen 4 and before call it a tie.
    pub(super) fn check_win(&mut self, last_fainted: Option<usize>) -> bool {
        if self.is_ended() {
            return false;
        }
        let left = [self.pokemon_left(0), self.pokemon_left(1)];
        if left == [0, 0] {
            let last_fainted = last_fainted.filter(|_| self.rules.generation > 4);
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

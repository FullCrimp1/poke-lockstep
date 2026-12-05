//! Legal choices: valid targets, usable moves, trapping, and applying a decision.

use super::*;

impl Battle {
    /// Showdown's `validTargetLoc` for a user in `slot`.
    pub(super) fn valid_target_loc(
        &self,
        target: i8,
        slot: usize,
        move_target: MoveTarget,
    ) -> bool {
        if target == 0 {
            return true;
        }
        let slots = self.active_per_side() as i8;
        let source = -(slot as i8 + 1);
        if target.abs() > slots {
            return false;
        }
        let is_self = source == target;
        let is_foe = target > 0;
        let across = -(slots + 1 - target);
        let adjacent = if target > 0 {
            (across - source).abs() <= 1
        } else {
            (target - source).abs() == 1
        };
        match move_target {
            MoveTarget::RandomNormal | MoveTarget::Scripted | MoveTarget::Normal => adjacent,
            MoveTarget::AdjacentAlly => adjacent && !is_foe,
            MoveTarget::AdjacentAllyOrSelf => adjacent && !is_foe || is_self,
            MoveTarget::AdjacentFoe => adjacent && is_foe,
            MoveTarget::Any => !is_self,
            _ => false,
        }
    }

    /// The Pokémon at a target location relative to a user on `side`.
    pub(super) fn at_loc(&self, side: usize, loc: i8) -> Option<(usize, u8)> {
        let (target_side, slot) = if loc > 0 {
            (1 - side, (loc - 1) as usize)
        } else {
            (side, (-loc - 1) as usize)
        };
        if slot >= self.active_per_side() {
            return None;
        }
        self.sides[target_side].active[slot].map(|p| (target_side, p))
    }

    /// The actions one active slot can take at a turn decision.
    /// The target locations a move slot can be chosen with: 0 alone in singles or for a move
    /// that takes no target.
    pub(super) fn target_locs(
        &self,
        side: usize,
        slot: usize,
        pokemon: u8,
        index: u8,
    ) -> Small<i8, 4> {
        self.target_locs_of(side, slot, pokemon, self.move_data(side, pokemon, index))
    }

    /// [`Battle::target_locs`] for the move in the slot, `data`.
    pub(super) fn target_locs_of(
        &self,
        side: usize,
        slot: usize,
        pokemon: u8,
        data: &MoveData,
    ) -> Small<i8, 4> {
        match self.target_kind(side, pokemon, data) {
            None => Small::from_slice(&[0], 0),
            Some(kind) => self.target_locs_for(side, slot, kind),
        }
    }

    /// The target kind a move slot is chosen with, `None` when it takes no target (singles, or
    /// a move that picks its own).
    fn target_kind(&self, side: usize, pokemon: u8, data: &MoveData) -> Option<MoveTarget> {
        // getMoves: Terapagos-Stellar's Tera Starstorm hits all adjacent foes, with no target.
        let spread_starstorm =
            data.script == Script::TeraStarstorm && self.terapagos_stellar(side, pokemon);
        if self.active_per_side() == 1 || !data.target.needs_choice() || spread_starstorm {
            return None;
        }
        // getMoves: a Pokémon under Heal Block may only aim Pollen Puff at foes.
        Some(
            if data.script == Script::PollenPuff
                && self.st(side, pokemon).volatiles.locks.heal_block() > 0
            {
                MoveTarget::AdjacentFoe
            } else {
                data.target
            },
        )
    }

    /// [`Battle::target_locs_of`] for a move of target kind `target_kind` (one that takes a
    /// target).
    fn target_locs_for(&self, side: usize, slot: usize, target_kind: MoveTarget) -> Small<i8, 4> {
        let mut valid = Small::filled(0);
        // Live targets are offered. If none is live (an ally move with the ally fainted), every
        // valid slot is offered instead: Showdown accepts them and the move fails.
        let mut live = Small::filled(0);
        for loc in [1i8, 2, -1, -2] {
            if loc == -(slot as i8 + 1) && target_kind != MoveTarget::AdjacentAllyOrSelf {
                continue;
            }
            let Some((s, p)) = self.at_loc(side, loc) else {
                continue;
            };
            if self.valid_target_loc(loc, slot, target_kind) {
                valid.push(loc);
                let m = self.mon(s, p);
                if m.hp > 0 && !m.fainted() {
                    live.push(loc);
                }
            }
        }
        if live.is_empty() { valid } else { live }
    }

    pub(super) fn slot_options(&self, side: usize, slot: usize) -> SlotOptions {
        let mut options = SlotOptions::filled(SlotAction::Pass);
        self.slot_options_into(side, slot, &mut options);
        options
    }

    /// [`Battle::slot_options`], pushed onto `options`.
    pub(crate) fn slot_options_into(&self, side: usize, slot: usize, options: &mut impl SlotList) {
        let pokemon = self.active(side, slot);
        let mon = self.mon(side, pokemon);
        // The active Pokémon's slot state (`st`, the slot known).
        let state = &self.sides[side].slots[slot];
        // A fainted Pokémon passes, as does a Tatsugiri commanding from inside its Dondozo
        // (getChoiceIndex's auto-pass).
        if mon.fainted() || state.volatiles.commanding {
            options.push_action(SlotAction::Pass);
            return;
        }
        // Gen 1's semi-locked moves (a binding move's lock, Bide): the one move, and switches.
        if self.gen1_lock_slot(side, pokemon).is_some()
            || self.rules.generation == 1 && state.volatiles.bide.duration() > 0
        {
            options.push_action(SlotAction::plain_move(0, 0));
            if !self.trapped(side, pokemon) {
                for team_index in self.bench(side) {
                    options.push_action(SlotAction::Switch { team_index });
                }
            }
            return;
        }
        // A Pokémon that must recharge is locked into it and trapped: Showdown offers one move.
        if state.volatiles.must_recharge > 0 {
            options.push_action(SlotAction::plain_move(0, 0));
            return;
        }
        // So is one locked into the second turn of a two-turn move (`twoturnmove`'s onLockMove),
        // or into a rampage, an uproar or a Rollout (`lockedmove`'s, `uproar`'s, `rollout`'s).
        if state.volatiles.charging.two_turn() > 0 || state.volatiles.locked_slot().is_some() {
            options.push_action(SlotAction::plain_move(0, 0));
            return;
        }
        // Gen 1: a raging Pokémon is locked into Rage (and trapped); a frozen or sleeping one
        // has only the Fight button (getMoveRequestData), but may switch.
        if self.gen1_rage_slot(side, pokemon).is_some() {
            options.push_action(SlotAction::plain_move(0, 0));
            return;
        }
        if self.gen1_fights(side, pokemon) {
            options.push_action(SlotAction::plain_move(0, 0));
            if !self.trapped(side, pokemon) {
                for team_index in self.bench(side) {
                    options.push_action(SlotAction::Switch { team_index });
                }
            }
            return;
        }
        // A Dynamaxed Pokémon chooses among its moves as Max Moves (getMoves' and chooseMove's
        // rules for them), each aimed as its Max Move is.
        if self.dynamaxed(side, pokemon) {
            match self.dynamaxed_slots(side, pokemon) {
                Some(slots) => {
                    for index in slots {
                        let max = self.chosen_max_move(side, pokemon, index);
                        for loc in self.target_locs_of(side, slot, pokemon, max) {
                            options.push_action(SlotAction::plain_move(index, loc));
                        }
                    }
                }
                None => options.push_action(SlotAction::plain_move(0, 0)),
            }
            if !self.trapped(side, pokemon) {
                for team_index in self.bench(side) {
                    options.push_action(SlotAction::Switch { team_index });
                }
            }
            return;
        }
        let mut usable: Small<u8, 4> = Small::filled(0);
        let mut moves: [Option<&'static MoveData>; 4] = [None; 4];
        for i in 0..4u8 {
            if let Some(data) = self.usable_move(side, pokemon, i) {
                usable.push(i);
                moves[usize::from(i)] = Some(data);
            }
        }
        if usable.is_empty() {
            // Struggle. getMoveRequestData shows the last active Pokémon on its side the moves
            // only Imprison disables as enabled (`restrictData`), and chooseMove checks the target
            // of the first move against those before switching to Struggle.
            let last_active = (slot + 1..self.active_per_side())
                .all(|s| self.sides[side].active[s].is_none_or(|p| self.mon(side, p).fainted()));
            if last_active && (0..4).any(|i| self.only_imprisoned(side, pokemon, i)) {
                for loc in self.target_locs(side, slot, pokemon, 0) {
                    options.push_action(SlotAction::plain_move(0, loc));
                }
            } else {
                options.push_action(SlotAction::plain_move(0, 0));
            }
        }
        // Each move also with Mega Evolution while the Pokémon can (`canMegaEvo`), with Ultra
        // Burst (`canUltraBurst`), or with Terastallization (`canTerastallize`; never two: a
        // Pokémon that can Mega Evolve, or holds a Z-Crystal, cannot Terastallize).
        let gimmicks: &[Gimmick] = if self.can_mega_evo(side, pokemon) {
            &[Gimmick::None, Gimmick::Mega]
        } else if self.can_ultra_burst(side, pokemon) {
            &[Gimmick::None, Gimmick::UltraBurst]
        } else if self.can_terastallize(side, pokemon) {
            &[Gimmick::None, Gimmick::Tera]
        } else {
            &[Gimmick::None]
        };
        // Each target kind's locations, found once (moves mostly share a kind or two).
        let mut found: [Option<(MoveTarget, Small<i8, 4>)>; 4] = [None; 4];
        for index in usable {
            let data = moves[usize::from(index)].expect("a usable move");
            // getMoves: a move Mimic or Sketch copied keeps the target kind it was copied with.
            // Gen 4's Mimic and Sketch give their slot no `target`: no target can be chosen, and
            // resolving the move draws one (data/mods/gen4/moves.ts).
            let mon = self.mon(side, pokemon);
            let sketched = mon.sketched.is_some()
                && mon.sketch_slot == index
                && state.transform.species.is_none();
            // (Gens 3's and 4's Transform copy such a slot's missing `target`.)
            let transform = state.transform;
            let copied = self.rules.generation <= 4
                && transform.species.is_some()
                && transform.max_pp[usize::from(index)] & crate::battle::Transformed::NO_TARGET
                    != 0;
            let gen4_mimic = self.rules.generation <= 4
                && (self.mimicked(side, pokemon, index) || sketched || copied);
            let locs = match self.copied_target(side, pokemon, index) {
                _ if gen4_mimic => Small::from_slice(&[0], 0),
                Some(kind) if !kind.needs_choice() => Small::from_slice(&[0], 0),
                _ => match self.target_kind(side, pokemon, data) {
                    None => Small::from_slice(&[0], 0),
                    Some(kind) => match found.iter().flatten().find(|(k, _)| *k == kind) {
                        Some(&(_, locs)) => locs,
                        None => {
                            let locs = self.target_locs_for(side, slot, kind);
                            found[usize::from(index)] = Some((kind, locs));
                            locs
                        }
                    },
                },
            };
            for loc in locs {
                for &gimmick in gimmicks {
                    options.push_action(SlotAction::Move {
                        index,
                        target: loc,
                        gimmick,
                    });
                }
            }
        }
        // Z-Moves (`canZMove`), only with a move that can be chosen (`mustStruggle`).
        if !usable.is_empty() {
            self.z_options(side, slot, pokemon, options);
        }
        // Dynamax (`canDynamax`, only offered with a move the Pokémon may choose): any move not
        // disabled as a Max Move (chooseMove checks nothing else), aimed as its Max Move is.
        if !usable.is_empty() && self.can_dynamax(side, pokemon) {
            let count = self.moves_of(side, pokemon).iter().flatten().count() as u8;
            for index in (0..count).filter(|&i| !self.max_move_disabled(side, pokemon, i)) {
                let max = self.chosen_max_move(side, pokemon, index);
                for loc in self.target_locs_of(side, slot, pokemon, max) {
                    options.push_action(SlotAction::Move {
                        index,
                        target: loc,
                        gimmick: Gimmick::Dynamax,
                    });
                }
            }
        }
        let trapped = self.trapped(side, pokemon);

        for team_index in self.bench(side).into_iter().filter(|_| !trapped) {
            options.push_action(SlotAction::Switch { team_index });
        }
    }

    /// `canMegaEvo`: the Pokémon has a Mega forme (its set's species holding its Mega Stone)
    /// and no Pokémon on its side has Mega Evolved.
    pub(super) fn can_mega_evo(&self, side: usize, pokemon: u8) -> bool {
        self.sheet(side, pokemon)
            .mega
            .is_some_and(|m| !m.primal && !m.ultra)
            && !self.sides[side].mega_used
    }

    /// `canTerastallize` (see [`Rules::can_terastallize`]).
    pub(crate) fn can_terastallize(&self, side: usize, pokemon: u8) -> bool {
        self.rules
            .can_terastallize(self.sheet(side, pokemon), self.sides[side].tera_used)
            // Primal Reversion's formeChange takes it away.
            && !self.mon(side, pokemon).tera_lost()
            // transformInto: not while transformed into Ogerpon or Terapagos.
            && !self.st(side, pokemon).transform.species.is_some_and(|f| {
                ["Ogerpon", "Terapagos"].contains(&self.dex().species(f).base_species.as_str())
            })
    }

    /// The `TrapPokemon` handlers (No Retreat, Ingrain, `trapped`, Fairy Lock, and binding moves
    /// and Octolock while their user is active): whether one traps the Pokémon. Ghost types are
    /// never trapped (`tryTrap`), and Shed Shell's handler (priority -10, last) frees its holder.
    pub(super) fn trapped(&self, side: usize, pokemon: u8) -> bool {
        let volatiles = &self.st(side, pokemon).volatiles;
        // `commanding`'s and `commanded`'s (priority -11, after Shed Shell's; `trapped = true`
        // directly, so a Ghost type too), and a foe's `skydrop` holding the Pokémon
        // (onFoeTrapPokemon, -15).
        if volatiles.commanding
            || volatiles.commanded != 0
            || self
                .sky_drops()
                .any(|(holder, lifted)| holder.0 != side && lifted == (side, pokemon))
        {
            return true;
        }
        let traps = volatiles.traps;
        let active = |code: u8| {
            code != 0 && {
                let (s, p) = pokemon_from_code(code);
                self.slot_of(s, p).is_some() && !self.mon(s, p).fainted()
            }
        };
        // The onFoeTrapPokemon of an adjacent foe (every foe, here): Shadow Tag traps a Pokémon
        // without it, Arena Trap a grounded one, Magnet Pull a Steel type.
        // Gen 3's (data/mods/gen3/abilities.ts): Shadow Tag traps every foe (a Shadow Tag too),
        // and Magnet Pull's onAnyTrapPokemon traps any Steel type adjacent to its holder (an
        // ally too).
        let gen3 = self.rules.generation <= 3;
        // (Worked out last, only when nothing cheaper traps: [`Battle::ability`] is the slot's
        // ability or none, so a foe whose slot holds none of the three is skipped unread.)
        let foe_trap = || {
            self.live_actives(1 - side).iter().any(|&(s, p)| {
                matches!(
                    self.st(s, p).ability,
                    Ability::ShadowTag | Ability::ArenaTrap | Ability::MagnetPull
                ) && match self.ability(s, p) {
                    Ability::ShadowTag => {
                        gen3 || !self.has_ability(side, pokemon, Ability::ShadowTag)
                    }
                    Ability::ArenaTrap => self.grounded(side, pokemon),
                    Ability::MagnetPull => self.types(side, pokemon).contains(&Type::Steel),
                    _ => false,
                }
            }) || gen3
                && self.types(side, pokemon).contains(&Type::Steel)
                && self
                    .live_actives(side)
                    .iter()
                    .any(|&(s, p)| p != pokemon && self.ability(s, p) == Ability::MagnetPull)
        };
        let trapping = volatiles.lingering.ingrain()
            || traps.trapped_by() != 0
            // (Gen 1's partiallytrapped has no onTrapPokemon: data/mods/gen1/conditions.ts.)
            || traps.bind() > 0
                && self.rules.generation != 1
                && (active(traps.bind_source()) || traps.bind_gmax())
            || active(traps.octolock())
            || self.field.fairy_lock > 0
            || foe_trap();
        // Shed Shell's and (Champions) Run Away's handlers (priority -10, last) free it.
        trapping
            && self.item(side, pokemon) != ItemEffect::ShedShell
            && !(self.champions() && self.ability(side, pokemon) == Ability::RunAway)
            && !self.trapping_immune(side, pokemon)
    }

    /// Whether a binding move's or Octolock's user still holds its target at the end of a turn:
    /// active, with HP, and on the field since before the turn began (`activeTurns`). A Pokémon
    /// Revival Blessing brought back in the position it fainted in is not `isActive`.
    pub(super) fn still_holds(&self, code: u8) -> bool {
        let (s, p) = pokemon_from_code(code);
        let mon = self.mon(s, p);
        self.slot_of(s, p).is_some()
            && !mon.fainted()
            && mon.hp > 0
            && !mon.revived_in_place()
            && !self.newly_switched(s, p)
    }

    /// `removeLinkedVolatiles` when a Pokémon leaves the field: the Pokémon it trapped (with HP
    /// left) are free.
    /// Gen 4's Baton Pass of a `trapper`: whoever `pokemon` trapped is trapped by `incoming`.
    pub(super) fn retarget_trapped(&mut self, side: usize, pokemon: u8, incoming: u8) {
        let (code, new) = (pokemon_code(side, pokemon), pokemon_code(side, incoming));
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let traps = &mut self.sides[s].slots[slot].volatiles.traps;
                if traps.trapped_by() == code {
                    traps.set_trapped_by(new);
                }
            }
        }
    }

    pub(super) fn release_trapped(&mut self, side: usize, pokemon: u8) {
        let code = pokemon_code(side, pokemon);
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let Some(p) = self.sides[s].active[slot] else {
                    continue;
                };
                let traps = &mut self.sides[s].slots[slot].volatiles.traps;
                if traps.trapped_by() == code && self.sides[s].team[usize::from(p)].hp > 0 {
                    traps.set_trapped_by(0);
                }
            }
        }
    }

    /// A move slot that can be chosen: it has PP and is not disabled. Champions disables Fake Out
    /// and First Impression once the Pokémon has acted since switching in (`onDisableMove`).
    /// Disabled: one of the `DisableMove` handlers of Taunt, Encore, Disable, Torment, Throat
    /// Chop, Heal Block and the foes' Imprison disables the slot. (Imprison disables moves
    /// "hidden", but choosing one is refused all the same, so it is simply unavailable; see
    /// [`Battle::only_imprisoned`] for where the difference shows.)
    pub(super) fn move_usable(&self, side: usize, pokemon: u8, slot: u8) -> bool {
        self.usable_move(side, pokemon, slot).is_some()
    }

    /// The move in the slot if it is usable ([`Battle::move_usable`]).
    fn usable_move(&self, side: usize, pokemon: u8, slot: u8) -> Option<&'static MoveData> {
        // pp_of and move_data with the slot state looked up once (each lookup finds the slot
        // again): a transformed Pokémon's copies, else its own.
        let state = self.st(side, pokemon);
        let transformed = state.transform.species.is_some();
        let i = usize::from(slot);
        // Mimic's and Sketch's moves go through the general lookups.
        let replaced = state.mimic.is_some() || self.mon(side, pokemon).sketched.is_some();
        let pp = if replaced {
            self.pp_of(side, pokemon, slot)
        } else if transformed {
            state.transform.pp[i]
        } else {
            self.mon(side, pokemon).pp[i]
        };
        // (128 and up: below 0, as in `pp_of`.)
        if pp == 0 || pp >= 128 {
            return None;
        }
        let id = if replaced {
            self.moves_of(side, pokemon)[i]
        } else if transformed {
            state.transform.moves[i]
        } else {
            self.sheet(side, pokemon).moves[i]
        };
        let data = self.move_data_of(side, pokemon, id.expect("chosen move slot exists"));
        let usable = !self.first_turn_over(state, data)
            && !self.openly_restricted(state, (side, pokemon), slot, data)
            && !self.imprisoned_move(side, data);
        usable.then_some(data)
    }

    /// Champions' Fake Out and First Impression onDisableMove: they cannot be chosen after the
    /// user's first action since switching in. (In the base game they can, and fail: onTry.)
    fn first_turn_over(&self, state: &ActiveState, data: &MoveData) -> bool {
        self.champions() && data.script == Script::FirstTurnOnly && state.active_move_actions > 0
    }

    /// A move slot with PP that only a foe's Imprison disables (`disabled: 'hidden'`).
    pub(super) fn only_imprisoned(&self, side: usize, pokemon: u8, slot: u8) -> bool {
        self.pp_of(side, pokemon, slot) > 0
            && !self.first_turn_over(self.st(side, pokemon), self.move_data(side, pokemon, slot))
            && !self.move_openly_restricted(side, pokemon, slot)
            && self.imprisoned(side, pokemon, slot)
    }

    /// The `DisableMove` handlers other than Imprison's.
    pub(super) fn move_openly_restricted(&self, side: usize, pokemon: u8, slot: u8) -> bool {
        let data = self.move_data(side, pokemon, slot);
        self.openly_restricted(self.st(side, pokemon), (side, pokemon), slot, data)
    }

    /// [`Battle::move_openly_restricted`] for the Pokémon's slot state and the move in the slot.
    fn openly_restricted(
        &self,
        state: &ActiveState,
        (side, pokemon): (usize, u8),
        slot: u8,
        data: &MoveData,
    ) -> bool {
        let locks = state.volatiles.locks;
        // Taunt's onDisableMove: status moves but Me First (gen 4's: Me First too).
        locks.taunt() > 0
            && data.category == Category::Status
            && (data.id != "mefirst" || self.rules.generation <= 4)
            || locks.encore() > 0 && !locks.encore_gone() && slot != locks.encore_slot()
            || locks.disable() > 0
                && !locks.disable_gone()
                && !locks.disable_called()
                && slot == locks.disable_slot()
            || locks.torment()
                && locks.last_move() == Some(slot)
                && !self.last_move_off_slots(side, pokemon)
            || locks.throat_chop() > 0 && data.flags.has("sound")
            || locks.heal_block() > 0 && data.flags.has("heal")
            // Gigaton Hammer (`cantusetwice`) cannot be chosen right after it was used.
            || data.flags.has("cantusetwice")
                && locks.last_move() == Some(slot)
                && !self.last_move_off_slots(side, pokemon)
            // Gravity's onDisableMove.
            || self.field.gravity > 0 && data.flags.has("gravity")
            // Assault Vest's onDisableMove: status moves but Me First.
            || data.category == Category::Status
                && self.item(side, pokemon) == ItemEffect::AssaultVest
                && data.id != "mefirst"
            // The base game's Belch and Stuff Cheeks onDisableMove (Champions has neither):
            // Belch until the user has eaten a berry, Stuff Cheeks without a berry held
            // (suppressed or not).
            || !self.champions()
                && data.script == Script::NeedsItem
                && match data.id.as_str() {
                    "belch" => !self.mon(side, pokemon).ate_berry(),
                    "stuffcheeks" => !matches!(self.held_item(side, pokemon), ItemEffect::Berry(_)),
                    _ => false,
                }
            || self.choice_locked_out(state, (side, pokemon), slot)
            // The champions mod's Last Resort onDisableMove (Showdown 41ba4797f): disabled until
            // the user has used each of its other moves, or with no other move.
            || self.champions()
                && data.script == Script::LastResort
                && !self.last_resort_ready(side, pokemon).0
            // Gorilla Tactics' onDisableMove: every move but the locked one.
            // ([`Battle::ability`] is the slot's ability or none: another is not looked up.)
            || state.ability == Ability::GorillaTactics
                && self.ability(side, pokemon) == Ability::GorillaTactics
                && self.gorilla_tactics_lock(side, pokemon).is_some()
                && state.ability_state != slot + 1
    }

    /// Last Resort's conditions: (the champions onDisableMove's: another move, each other move
    /// used since switching in; onTry's: those and Last Resort among the moves).
    pub(super) fn last_resort_ready(&self, side: usize, pokemon: u8) -> (bool, bool) {
        let moves = self.moves_of(side, pokemon);
        let used = self.st(side, pokemon).moves_used;
        let mut known = 0;
        let mut has_last_resort = false;
        let mut all_used = true;
        for (slot, m) in moves.iter().enumerate() {
            let Some(m) = m else { continue };
            known += 1;
            if self.dex().move_data(*m).id == "lastresort" {
                has_last_resort = true;
            } else if used & (1 << slot) == 0 {
                all_used = false;
            }
        }
        let ready = known >= 2 && all_used;
        (ready, ready && has_last_resort)
    }

    /// choicelock's onDisableMove: a Pokémon locked into a move slot by a Choice item it still
    /// holds, and that is not suppressed, can choose only that slot. (A lock on Struggle or on a
    /// move Transform replaced is lifted instead, see `disable_move_event`.)
    fn choice_locked_out(
        &self,
        state: &ActiveState,
        (side, pokemon): (usize, u8),
        slot: u8,
    ) -> bool {
        state
            .volatiles
            .assorted
            .choice_lock()
            .is_some_and(|lock| lock < STRUGGLE && lock != slot)
            && self.item(side, pokemon).is_choice()
    }

    /// A foe's Imprison disables the move slot.
    pub(super) fn imprisoned(&self, side: usize, pokemon: u8, slot: u8) -> bool {
        self.imprisoned_move(side, self.move_data(side, pokemon, slot))
    }

    /// [`Battle::imprisoned`] for the move itself.
    fn imprisoned_move(&self, side: usize, data: &MoveData) -> bool {
        // (Imprison's onFoeDisableMove skips Struggle, even a Struggle held in a slot.)
        if data.id == "struggle" {
            return false;
        }
        let foe = 1 - side;
        (0..self.active_per_side()).any(|foe_slot| {
            let Some(p) = self.sides[foe].active[foe_slot] else {
                return false;
            };
            // The slot's state is the Pokémon's (`st` would find the slot again).
            !self.mon(foe, p).fainted()
                && self.sides[foe].slots[foe_slot].volatiles.locks.imprison()
                && self.knows_move(foe, p, &data.id)
        })
    }

    pub(crate) fn turn_choices(&self, player: Player, out: &mut Vec<Choice>) {
        self.turn_choices_where(player, out, |_, _| true);
    }

    /// [`Battle::turn_choices`] without the choices that have an action `keep` rejects: each
    /// slot's options are filtered first (see `poke_lockstep_api::Battle::legal_choices_where`).
    pub(crate) fn turn_choices_where(
        &self,
        player: Player,
        out: &mut Vec<Choice>,
        keep: impl Fn(usize, SlotAction) -> bool,
    ) {
        let [mut first, mut second] = self.turn_slot_options(player.index());
        first.retain(|&a| keep(0, a));
        second.retain(|&a| keep(1, a));
        poke_lockstep_api::combine_slots(&first, &second, out);
    }

    /// [`Battle::turn_slot_options`], straight into `out`'s lists (cleared first).
    pub(crate) fn turn_slot_options_into(&self, side: usize, out: &mut [Vec<SlotAction>; 2]) {
        for (slot, list) in out.iter_mut().enumerate() {
            list.clear();
            if slot < self.active_per_side() {
                self.slot_options_into(side, slot, list);
            } else {
                list.push(SlotAction::Pass);
            }
        }
    }

    /// Each slot's actions at a turn: `[Pass]` for a second slot in singles.
    pub(crate) fn turn_slot_options(&self, side: usize) -> [SlotOptions; 2] {
        let first = self.slot_options(side, 0);
        let second = if self.active_per_side() > 1 {
            self.slot_options(side, 1)
        } else {
            let mut pass = SlotOptions::filled(SlotAction::Pass);
            pass.push(SlotAction::Pass);
            pass
        };
        [first, second]
    }

    pub(crate) fn switch_choices(&self, player: Player, out: &mut Vec<Choice>) {
        let side = player.index();
        let needed = match self.phase {
            Phase::Switch { p1, p2 } => [p1, p2][side],
            _ => false,
        };
        if !needed {
            return;
        }
        let flagged: Small<usize, MAX_ACTIVE> = (0..self.active_per_side())
            .filter(|&slot| self.mon(side, self.active(side, slot)).switch_flag())
            .collect();
        let bench = self.bench(side);
        // A position under Revival Blessing picks a fainted Pokémon to revive instead.
        let fainted: Small<u8, MAX_TEAM> = self.sides[side]
            .in_battle()
            .filter(|&p| self.mon(side, p).fainted())
            .collect();
        let candidates: Small<&[u8], MAX_ACTIVE> = flagged
            .iter()
            .map(|&slot| {
                if self.sides[side].slot_conditions[slot].revival_blessing {
                    &fainted[..]
                } else {
                    &bench[..]
                }
            })
            .collect();
        // Showdown's forcedPasses: the flagged positions the bench cannot fill. A position may
        // pass while any are left.
        let passes = flagged.len() - flagged.len().min(bench.len());

        let mut slots = [SlotAction::Pass; MAX_ACTIVE];
        fn assign(
            k: usize,
            flagged: &[usize],
            candidates: &[&[u8]],
            passes_left: usize,
            slots: &mut [SlotAction; MAX_ACTIVE],
            out: &mut Vec<Choice>,
        ) {
            if k == flagged.len() {
                out.push(Choice::Slots(*slots));
                return;
            }
            let slot = flagged[k];
            for &b in candidates[k] {
                if slots[..slot].contains(&SlotAction::Switch { team_index: b }) {
                    continue;
                }
                slots[slot] = SlotAction::Switch { team_index: b };
                assign(k + 1, flagged, candidates, passes_left, slots, out);
            }
            if passes_left > 0 {
                slots[slot] = SlotAction::Pass;
                assign(k + 1, flagged, candidates, passes_left - 1, slots, out);
            }
            slots[slot] = SlotAction::Pass;
        }
        assign(0, &flagged, &candidates, passes, &mut slots, out);
    }

    /// Applies a turn or switch decision. Choices are checked against the legal list, so a
    /// rejected call leaves the battle unchanged.
    pub(crate) fn apply_choices(
        &mut self,
        choices: [Option<&Choice>; 2],
    ) -> Result<(), ChoiceError> {
        self.check_choices(choices)?;
        self.apply_checked_choices(choices);
        Ok(())
    }

    /// Whether each player that is needed made a legal choice and no other player made one.
    fn check_choices(&self, choices: [Option<&Choice>; 2]) -> Result<(), ChoiceError> {
        let decision = poke_lockstep_api::Battle::decision(self);
        let mut legal = Vec::new();
        for p in Player::BOTH {
            let given = choices[p.index()];
            if decision.needs(p) != given.is_some() {
                return Err(ChoiceError(format!(
                    "{p:?} {} a choice for {decision:?}",
                    if given.is_some() {
                        "made"
                    } else {
                        "did not make"
                    }
                )));
            }
            if let Some(choice) = given {
                let is_legal = match (self.phase, choice) {
                    // At a turn the legal list is every pair of the slots' options that
                    // `combine_slots` keeps: checked pair-wise, without building the list.
                    (Phase::Turn, Choice::Slots([a, b])) => {
                        let [first, second] = self.turn_slot_options(p.index());
                        first.contains(a)
                            && second.contains(b)
                            && poke_lockstep_api::slot_pair_allowed(a, b)
                    }
                    (Phase::Turn, Choice::Team(_)) => false,
                    _ => {
                        legal.clear();
                        poke_lockstep_api::Battle::legal_choices(self, p, &mut legal);
                        legal.contains(choice)
                    }
                };
                if !is_legal {
                    return Err(ChoiceError(format!(
                        "{p:?} choice {choice:?} is not legal at {decision:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Plays choices already known to be legal (see [`Battle::check_choices`]).
    pub(crate) fn apply_checked_choices(&mut self, choices: [Option<&Choice>; 2]) {
        let insta = matches!(self.phase, Phase::Switch { .. });
        if !insta {
            self.turn_order.clear();
        }
        let mut actions: Spill<Action, 8> = Spill::new();
        for (side, choice) in choices.iter().enumerate() {
            let Some(Choice::Slots(slots)) = choice else {
                continue;
            };
            for (slot, action) in slots.iter().enumerate().take(self.active_per_side()) {
                let pokemon = self.active(side, slot);
                let base = Action {
                    side: side as u8,
                    pokemon,
                    ..Action::default()
                };
                match *action {
                    SlotAction::Pass => {}
                    SlotAction::Move {
                        index,
                        target,
                        gimmick,
                    } => {
                        let state = self.st(side, pokemon);
                        let dynamaxed = self.dynamaxed(side, pokemon);
                        let struggle = if dynamaxed {
                            self.dynamaxed_slots(side, pokemon).is_none()
                        } else {
                            gimmick != Gimmick::Dynamax
                                && !(0..4).any(|i| self.move_usable(side, pokemon, i))
                        };
                        let mut max = false;
                        // The recharge turn keeps the last move's target location
                        // (`lastMoveTargetLoc`, never 0 after a recharge move, so no target is
                        // drawn when it is queued); a Stalwart user keeps to the Pokémon there.
                        let charging = state.volatiles.charging;
                        let (move_slot, target) = if self.gen1_soft_locked(side, pokemon) {
                            (RECHARGE, 0)
                        } else if state.volatiles.must_recharge > 0 && self.rules.generation == 1 {
                            (self.gen1_recharge_slot(side, pokemon), 0)
                        } else if state.volatiles.must_recharge > 0 {
                            (
                                RECHARGE,
                                match state.volatiles.locks.last_move_target() {
                                    0 => 1,
                                    loc => loc,
                                },
                            )
                        } else if let Some(slot) = if self.rules.generation == 1 {
                            charging.gen1_lock_slot()
                        } else {
                            charging.slot()
                        }
                        .filter(|_| charging.two_turn() > 0)
                        {
                            // The locked move goes at the location it was aimed at.
                            (slot, charging.target())
                        } else if let Some(slot) = state.volatiles.locked_slot() {
                            // A rampage, an uproar or a Rollout goes on at the last move's
                            // target location (`lastMoveTargetLoc`).
                            (slot, state.volatiles.locks.last_move_target())
                        } else if let Some(slot) = self.gen1_rage_slot(side, pokemon) {
                            (slot, 0)
                        } else if let Some(slot) = self.gen1_lock_slot(side, pokemon) {
                            (slot, 0)
                        } else if self.gen1_fight_choice(side, pokemon) {
                            // Gen 1's Fight replays the side's last selected move.
                            (self.gen1_fight_slot(side, pokemon), 0)
                        } else if struggle {
                            // chooseMove queues Struggle with no target location.
                            (STRUGGLE, 0)
                        } else {
                            // chooseMove ignores a gimmick for a locked move or Struggle, so the
                            // legal choices offer Mega Evolution only here (Ultra Burst is
                            // runMegaEvo too).
                            if matches!(gimmick, Gimmick::Mega | Gimmick::UltraBurst) {
                                actions.push(Action {
                                    kind: ActionKind::MegaEvo,
                                    ..base
                                });
                            }
                            if gimmick == Gimmick::Tera {
                                actions.push(Action {
                                    kind: ActionKind::Terastallize,
                                    ..base
                                });
                            }
                            if gimmick == Gimmick::Dynamax {
                                actions.push(Action {
                                    kind: ActionKind::RunDynamax,
                                    ..base
                                });
                            }
                            // chooseMove's `maxMove`: with Dynamax, or from a Dynamaxed Pokémon.
                            max = gimmick == Gimmick::Dynamax || dynamaxed;
                            (index, target)
                        };
                        if self.rules.generation == 1 {
                            self.gen1_commit_choice(side, pokemon, move_slot);
                        }
                        // `zmove`, only for the move chosen (not a locked one, nor Struggle).
                        let z = gimmick == Gimmick::ZMove && move_slot == index && !struggle;
                        actions.push(Action {
                            kind: ActionKind::Move,
                            move_slot,
                            target,
                            z,
                            max,
                            ..base
                        });
                    }
                    SlotAction::Switch { team_index } => {
                        let kind =
                            if insta && self.sides[side].slot_conditions[slot].revival_blessing {
                                ActionKind::RevivalBlessing
                            } else if insta {
                                ActionKind::InstaSwitch
                            } else {
                                ActionKind::Switch
                            };
                        actions.push(Action {
                            kind,
                            switch_to: team_index,
                            ..base
                        });
                    }
                }
            }
        }
        self.commit_choices(&actions);
    }
}

/// One position's options: at most 4 moves at 4 targets, with and without Mega Evolution (or
/// Dynamax, at up to 2 targets), as Z-Moves, and 4 Pokémon to switch to.
pub(super) type SlotOptions = Small<SlotAction, 56>;

/// Where [`Battle::slot_options_into`] puts a slot's actions.
pub(crate) trait SlotList {
    fn push_action(&mut self, action: SlotAction);
}

impl SlotList for SlotOptions {
    fn push_action(&mut self, action: SlotAction) {
        self.push(action);
    }
}

impl SlotList for Vec<SlotAction> {
    fn push_action(&mut self, action: SlotAction) {
        self.push(action);
    }
}

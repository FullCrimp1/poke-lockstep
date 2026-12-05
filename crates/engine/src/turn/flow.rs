//! The turn flow: starting the battle, committing choices, the turn loop, running actions and
//! ending the turn; speed updates and the Update event.

use super::*;

impl Battle {
    /// The battle start after team preview. `commitChoices` sorts the team actions (order 1,
    /// priority `-index`, then speed, ties shuffled); they only reorder the team. The `start` action
    /// then switches in each side's leads left to right, and their `runSwitch` actions run before
    /// the first turn.
    pub(crate) fn start_battle(&mut self) {
        let mut team = Vec::new();
        for side in 0..2 {
            let count = usize::from(self.sides[side].brought_count);
            for index in 0..count {
                let p = self.sides[side].brought[index];
                team.push((-(index as i64), self.action_speed(side, p)));
            }
        }
        speed_sort(&mut self.rng, &mut team, |a, b| {
            let priority = b.0 - a.0;
            if priority != 0 {
                priority
            } else {
                i64::from(b.1) - i64::from(a.1)
            }
        });
        self.mid_turn = true;
        for side in 0..2 {
            let leads = self
                .active_per_side()
                .min(usize::from(self.sides[side].brought_count));
            for slot in 0..leads {
                let p = self.sides[side].brought[slot];
                self.sides[side].set_active(slot, p);
                self.sides[side].slots[slot] = self.fresh_state(side, p);
                self.note_switch_in(side, slot);
                self.before_switch_in(side, slot);
                self.insert_action(Action {
                    kind: ActionKind::RunSwitch,
                    side: side as u8,
                    pokemon: p,
                    ..Action::default()
                });
            }
        }
        self.turn_loop();
    }

    /// Records the order of a switch-in into `slot` (see [`crate::battle::Side::switch_order`]).
    pub(super) fn note_switch_in(&mut self, side: usize, slot: usize) {
        if let Some(p) = self.sides[side].active[slot] {
            self.sides[side].seen |= 1 << p;
        }
        self.sides[side].switch_order[slot] = self.switch_count;
        self.sides[side].ability_order[slot] = self.switch_count;
        self.switch_count = self.switch_count.wrapping_add(1);
    }

    /// A new ability state (`initEffectState`) for an active Pokémon whose ability is set: it
    /// comes after every earlier one (see [`crate::battle::Side::ability_order`]).
    pub(super) fn renew_ability_state(&mut self, side: usize, pokemon: u8) {
        if let Some(slot) = self.slot_of(side, pokemon) {
            self.sides[side].ability_order[slot] = self.switch_count;
            self.switch_count = self.switch_count.wrapping_add(1);
        }
    }

    /// `updateSpeed`: refresh the cached speed of every active Pokémon that has not fainted.
    /// Returns whether a speed event can draw (two or more Unaware holders tie, see
    /// [`Battle::unaware_ties`]). If not, until the battle changes, an active Pokémon's speed
    /// event gives its cached speed with no draws (see [`Battle::get_action_speed`]).
    pub(super) fn update_speed(&mut self) -> bool {
        // The holders are the same for every Pokémon: fewer than two draw nothing.
        let ties = self.unaware_holders() >= 2;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    if ties {
                        self.unaware_ties((side, p));
                    }
                    let speed = self.action_speed(side, p) as i16;
                    self.sides[side].slots[slot].speed = speed;
                }
            }
        }
        ties
    }

    /// `eachEvent`: no event handlers run yet, but Showdown first sorts the active Pokémon that
    /// have not fainted by cached speed, which shuffles ties.
    /// Returns the Pokémon in the order the event visits them, with their count.
    pub(super) fn each_event(&mut self) -> ([(usize, u8); 2 * MAX_ACTIVE], usize) {
        // Each Pokémon's handler differs from the others only by its speed (the slot's cached
        // one), so they sort by speed alone, as (speed, side, Pokémon).
        let mut actives = [(0i16, 0u8, 0u8); 2 * MAX_ACTIVE];
        let mut n = 0;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    actives[n] = (self.sides[side].slots[slot].speed, side as u8, p);
                    n += 1;
                }
            }
        }
        speed_sort(&mut self.rng, &mut actives[..n], |a, b| {
            i64::from(b.0) - i64::from(a.0)
        });
        (actives.map(|(_, side, p)| (usize::from(side), p)), n)
    }

    /// `eachEvent('Update')`: the active Pokémon in speed order (see [`Battle::each_event`]), and
    /// Attract's and Syrup Bomb's onUpdate, which end them once the Pokémon that caused them is
    /// no longer active.
    pub(super) fn update(&mut self) {
        if self.update_is_quiet() {
            return;
        }
        let (order, n) = self.each_event();
        for &(side, pokemon) in &order[..n] {
            // Most Pokémon have none of what the handlers below act on (they run several times
            // an action): skip them.
            if self.update_does_nothing(side, pokemon) {
                continue;
            }
            // runEvent('Update') gathers and sorts the Pokémon's handlers before any runs:
            // Attract's, Syrup Bomb's and Fling's tie (each only affects itself, so they run in a
            // fixed order), which draws only the shuffle; an Attract that the ability's handler
            // ends below (Oblivious given by Entrainment) still takes part.
            let gathered = self.st(side, pokemon).volatiles;
            let tied = [
                gathered.assorted.attract() != 0,
                gathered.lingering.syrup_bomb() > 0,
                gathered.assorted.fling(),
            ]
            .into_iter()
            .filter(|&h| h)
            .count();
            // The ability's onUpdate (sub-order 7, after the volatiles', which do nothing to these)
            // cures what it guards against, gained before the ability: Insomnia and Vital Spirit
            // wake, Limber cures paralysis, Immunity poison, Magma Armor freezing, Water Bubble
            // and Thermal Exchange burns; Oblivious ends Attract and Taunt, Own Tempo confusion.
            match (
                self.breakable_ability(side, pokemon),
                self.mon(side, pokemon).status,
            ) {
                (Ability::Insomnia | Ability::VitalSpirit, Status::Sleep)
                | (Ability::Limber, Status::Paralysis)
                | (Ability::Immunity, Status::Poison | Status::Toxic)
                | (Ability::MagmaArmor, Status::Freeze)
                | (
                    Ability::WaterBubble | Ability::ThermalExchange | Ability::WaterVeil,
                    Status::Burn,
                ) => {
                    self.clear_status(side, pokemon);
                }
                (Ability::Oblivious, _) => {
                    let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                    volatiles.assorted.set_attract(0);
                    volatiles.locks.set_taunt(0);
                }
                (Ability::OwnTempo, _) => self.st_mut(side, pokemon).volatiles.confusion = 0,
                _ => {}
            }
            // Disguise's: once a move has busted it, Mimikyu becomes Mimikyu-Busted and loses
            // 1/8 of its max HP.
            if self.disguised(side, pokemon) && self.st(side, pokemon).ability_state != 0 {
                self.bust_disguise(side, pokemon);
            }
            // The tie among the volatiles' handlers gathered above.
            let volatiles = self.st(side, pokemon).volatiles;
            self.tie_draw(tied);
            // fling's onUpdate: the thrown item is gone (it becomes `lastItem`). A user knocked
            // out before this Update (the target's Innards Out) keeps it: setItem('') refuses at
            // 0 HP, while `lastItem`, `usedItemThisTurn` and AfterUseItem go ahead (found by
            // engine-all).
            if volatiles.assorted.fling() {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_fling(false);
                if self.mon(side, pokemon).hp == 0 {
                    let mon = self.mon_mut(side, pokemon);
                    let item = mon.item();
                    mon.set_last_item(item);
                    if let Some(slot) = self.slot_of(side, pokemon) {
                        self.sides[side].slots[slot].set_used_item(true);
                    }
                    self.after_use_item(side, pokemon);
                } else {
                    self.use_item(side, pokemon);
                }
            }
            // attract's onUpdate: it ends once its source is no longer active.
            let attract = self.st(side, pokemon).volatiles.assorted.attract();
            if attract != 0 {
                let (s, p) = pokemon_from_code(attract);
                if self.slot_of(s, p).is_none() || self.mon(s, p).fainted() {
                    self.st_mut(side, pokemon).volatiles.assorted.set_attract(0);
                }
            }
            let lingering = self.st(side, pokemon).volatiles.lingering;
            if lingering.syrup_bomb() > 0 {
                let (s, p) = lingering.syrup_source();
                if self.slot_of(s, p).is_none() || self.mon(s, p).fainted() {
                    self.st_mut(side, pokemon)
                        .volatiles
                        .lingering
                        .set_syrup_bomb_duration(0);
                }
            }
            // Trace's and Commander's onUpdate (an ability's, after the volatiles').
            self.trace_update(side, pokemon);
            if self.ability(side, pokemon) == Ability::Commander {
                self.commander_update(side, pokemon);
            }
            // The item's onUpdate (sub-order 8, last): a berry whose condition holds is eaten.
            if let ItemEffect::Berry(berry) = self.item(side, pokemon)
                && self.berry_condition(side, pokemon, berry)
            {
                self.eat_item(side, pokemon, false);
            }
            // Mental Herb's onUpdate: Attract, Taunt, Encore, Torment, Disable or Heal Block uses
            // it up, ending all of them.
            if self.item(side, pokemon) == ItemEffect::MentalHerb
                && self.mental_herb_conditions(side, pokemon)
            {
                self.use_item(side, pokemon);
                self.cure_mental_herb_conditions(side, pokemon);
            }
        }
    }

    /// [`Battle::update`] would do nothing and draw nothing (a shortcut): no active Pokémon has
    /// anything its handlers act on ([`Battle::update_does_nothing`]; with no handler running,
    /// none can give another something), and no two have the same speed, so `each_event`'s
    /// sort, which only orders them, has no tie to shuffle.
    fn update_is_quiet(&self) -> bool {
        let mut speeds = [0i16; 2 * MAX_ACTIVE];
        let mut n = 0;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    if !self.update_does_nothing_in(side, slot, p) {
                        return false;
                    }
                    speeds[n] = self.sides[side].slots[slot].speed;
                    n += 1;
                }
            }
        }
        (0..n).all(|i| (i + 1..n).all(|j| speeds[i] != speeds[j]))
    }

    /// Two of the Pokémon [`Battle::each_event`] sorts have the same speed: without that its
    /// sort draws nothing (`speed_sort` shuffles only groups of equal items).
    fn active_speeds_tie(&self) -> bool {
        let mut speeds = [0i16; 2 * MAX_ACTIVE];
        let mut n = 0;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    speeds[n] = self.sides[side].slots[slot].speed;
                    n += 1;
                }
            }
        }
        !(0..n).all(|i| (i + 1..n).all(|j| speeds[i] != speeds[j]))
    }

    /// [`Battle::update`]'s handlers would do nothing to the Pokémon (and draw nothing): its
    /// ability (as held, so whether or not it is suppressed) is none they act on, it has no
    /// Attract, Syrup Bomb or Fling volatile, and it holds neither a Mental Herb nor a berry
    /// whose condition holds.
    fn update_does_nothing(&self, side: usize, pokemon: u8) -> bool {
        match self.slot_of(side, pokemon) {
            Some(slot) => self.update_does_nothing_in(side, slot, pokemon),
            None => self.update_does_nothing_state(&NOT_ACTIVE, side, pokemon),
        }
    }

    /// [`Battle::update_does_nothing`] for the Pokémon active in `slot`.
    fn update_does_nothing_in(&self, side: usize, slot: usize, pokemon: u8) -> bool {
        self.update_does_nothing_state(&self.sides[side].slots[slot], side, pokemon)
    }

    fn update_does_nothing_state(&self, state: &ActiveState, side: usize, pokemon: u8) -> bool {
        let volatiles = &state.volatiles;
        !matches!(
            state.ability,
            Ability::Insomnia
                | Ability::VitalSpirit
                | Ability::Limber
                | Ability::Immunity
                | Ability::MagmaArmor
                | Ability::WaterBubble
                | Ability::ThermalExchange
                | Ability::WaterVeil
                | Ability::Oblivious
                | Ability::OwnTempo
                | Ability::Disguise
                | Ability::Trace
                | Ability::Commander
        ) && volatiles.assorted.attract() == 0
            && volatiles.lingering.syrup_bomb() == 0
            && !volatiles.assorted.fling()
            && match self.held_item(side, pokemon) {
                ItemEffect::MentalHerb => false,
                // A berry is eaten here only when its condition holds (a Sitrus Berry
                // above half HP does nothing, and most berries wait).
                ItemEffect::Berry(berry) => !self.berry_condition(side, pokemon, berry),
                _ => true,
            }
    }

    /// Disguise's forme change to Mimikyu-Busted (permanent: `setSpecies`, which resets the
    /// types, the stored stats and the cached speed, to the raw Speed stat), then
    /// `damage(baseMaxhp / 8)` from the species, truncated and at least 1.
    pub(super) fn bust_disguise(&mut self, side: usize, pokemon: u8) {
        let sheet = self.sheet(side, pokemon);
        self.mon_mut(side, pokemon).set_forme_changed();
        let stored = *sheet.forme_stats(self.mon(side, pokemon).mega_evolved());
        let state = self.st_mut(side, pokemon);
        state.stats.copy_from_slice(&stored[1..]);
        state.speed = stored[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.set_added_type(0);
        state.removed_types = 0;
        let damage = (u32::from(self.mon(side, pokemon).max_hp()) / 8).max(1);
        self.deal_damage(side, pokemon, damage);
    }

    /// `formeChange` to `forme` for as long as the Pokémon stays in (`setSpecies`): the types,
    /// the stored stats and the cached speed become the forme's.
    pub(super) fn forme_change(&mut self, side: usize, pokemon: u8, forme: crate::dex::SpeciesId) {
        let stats = self.species_stats(side, pokemon, forme);
        let base = self
            .mon(side, pokemon)
            .base_species(self.sheet(side, pokemon));
        let state = self.st_mut(side, pokemon);
        state.forme = (forme != base).then_some(forme);
        state.stats.copy_from_slice(&stats[stat::ATK..=stat::SPE]);
        state.speed = stats[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.set_added_type(0);
        state.removed_types = 0;
    }

    /// `runMegaEvo`: `formeChange` to the Mega forme (permanent, from the Mega Stone), the side's
    /// one Mega Evolution used, then AfterMega.
    ///
    /// formeChange: `setSpecies` resets the types, the stored stats and the cached speed (the
    /// Mega forme's raw Speed); a transformed Pokémon becomes the Mega forme but keeps its copied
    /// moves. The Mega forme keeps the base forme's HP stat, so `updateMaxHp` changes nothing.
    /// Mega Evolution counts as acting this turn (`moveThisTurnResult`). Champions clears the
    /// ability of a Pokémon disguised by Illusion first, so no End runs and the disguise stays;
    /// then `setAbility` (from a forme change: no SetAbility event) Ends the old ability and
    /// Starts the Mega forme's, which becomes the base ability too.
    pub(super) fn run_mega_evo(&mut self, side: usize, pokemon: u8) {
        let mega = self
            .sheet(side, pokemon)
            .mega
            .expect("only a Pokémon with a Mega forme chooses Mega Evolution");
        debug_assert_eq!(
            mega.stats[stat::HP],
            self.sheet(side, pokemon).stats[stat::HP]
        );
        self.mon_mut(side, pokemon).set_mega_evolved();
        let state = self.st_mut(side, pokemon);
        if state.transform.species.is_some() {
            state.transform.species = Some(mega.species);
        }
        state
            .stats
            .copy_from_slice(&mega.stats[stat::ATK..=stat::SPE]);
        state.speed = mega.stats[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.set_added_type(0);
        state.removed_types = 0;
        state.set_move_result(MoveResult::Success);
        if state.volatiles.assorted.illusion() {
            state.ability = Ability::NoAbility;
            self.mon_mut(side, pokemon).set_kept_illusion(true);
        }
        if self.mon(side, pokemon).hp > 0 {
            self.set_ability((side, pokemon), mega.ability);
        }
        self.sides[side].mega_used = true;
        // runEvent('AfterMega'): White Herb's, Mirror Herb's and Opportunist's onAnyAfterMega, from every
        // live holder.
        let mut handlers = self.waiting_item_handlers(|t, kind| (t, Some(kind)));
        handlers.extend(self.opportunist_handlers(|t| (t, None)));
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            match h.effect {
                (t, Some(ItemEffect::MirrorHerb)) => self.mirror_herb(t, (side, pokemon)),
                (t, Some(_)) => self.white_herb(t.0, t.1),
                (t, None) => self.opportunist_copy(t),
            }
        }
    }

    /// `commitChoices`: queue and sort the new actions ahead of any left over, then run the turn.
    /// A [`ActionKind::MegaEvo`] action goes just before the move it was chosen with.
    pub(super) fn commit_choices(&mut self, actions: &[Action]) {
        // Resolving changes nothing a speed depends on (see `get_action_speed`).
        let cached = !self.update_speed();
        let old = self.queue;
        self.queue.clear();
        let mut mega = None;
        for &action in actions {
            if action.kind == ActionKind::MegaEvo {
                mega = Some(action);
                continue;
            }
            // resolveAction: a move with a priorityChargeCallback first queues that.
            if action.kind == ActionKind::Move
                && matches!(
                    self.move_data(usize::from(action.side), action.pokemon, action.move_slot)
                        .script,
                    Script::ChillyReception | Script::FocusPunch | Script::BeakBlast
                )
            {
                // It has no target location, so resolving it draws a random target.
                let charge = self.resolve_with(
                    Action {
                        kind: ActionKind::PriorityChargeMove,
                        target: 0,
                        ..action
                    },
                    cached,
                );
                self.queue.push(charge);
            }
            // resolveAction: a move chosen with Mega Evolution queues `megaEvo` (after the
            // priority-charge action, before the before-turn one).
            if let Some(mega) = mega.take() {
                let mega = self.resolve_with(mega, cached);
                self.queue.push(mega);
            }
            // resolveAction: a move with a beforeTurnCallback first queues that, resolved first.
            if action.kind == ActionKind::Move
                && self
                    .move_data(usize::from(action.side), action.pokemon, action.move_slot)
                    .script
                    == Script::Counter
            {
                let before = self.resolve_with(
                    Action {
                        kind: ActionKind::BeforeTurnMove,
                        ..action
                    },
                    cached,
                );
                self.queue.push(before);
            }
            let resolved = self.resolve_with(action, cached);
            self.queue.push(resolved);
        }
        self.sort_queue();
        for action in old.iter() {
            self.queue.push(action);
        }
        self.turn_loop();
    }

    /// `runEvent('DisableMove')`, then `runEvent('TrapPokemon')`, for every active Pokémon at the
    /// end of a turn. The engine derives the disabled moves when choices are listed, but the
    /// event still sorts its handlers (the Pokémon's own Taunt, Encore, Disable, Torment, Throat
    /// Chop, Heal Block and choicelock, its foes' Imprison, and Gravity's), and each tie draws a
    /// shuffle.
    pub(super) fn disable_move_event(&mut self) {
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let Some(pokemon) = self.sides[side].active[slot] else {
                    continue;
                };
                let mon = self.mon(side, pokemon);
                if mon.fainted() {
                    continue;
                }
                let state = self.st(side, pokemon);
                let locks = state.volatiles.locks;
                let choice_lock = state.volatiles.assorted.choice_lock();
                let own = [
                    locks.taunt() > 0,
                    locks.encore() > 0,
                    locks.disable() > 0,
                    locks.torment(),
                    locks.throat_chop() > 0,
                    locks.heal_block() > 0,
                    choice_lock.is_some(),
                ];
                let imprisoners = (0..self.active_per_side()).filter(|&foe_slot| {
                    self.sides[1 - side].active[foe_slot].is_some_and(|p| {
                        !self.mon(1 - side, p).fainted()
                            && self.st(1 - side, p).volatiles.locks.imprison()
                    })
                });
                // Fewer than two handlers sort with no draw (most Pokémon have none, so the
                // list is not built).
                // Assault Vest's onDisableMove (an item's: gathered even if suppressed).
                let vest = self.held_item(side, pokemon) == ItemEffect::AssaultVest;
                let count = own.iter().filter(|&&h| h).count()
                    + imprisoners.clone().count()
                    + usize::from(self.field.gravity > 0)
                    + usize::from(vest);
                if count >= 2 {
                    let mut handlers: Handlers<()> = own
                        .into_iter()
                        .filter(|&h| h)
                        .map(|_| self.handler((side, pokemon), 0, sub_order::CONDITION, ()))
                        .collect();
                    if vest {
                        handlers.push(self.handler((side, pokemon), 0, sub_order::ITEM, ()));
                    }
                    for foe_slot in imprisoners {
                        let p = self.sides[1 - side].active[foe_slot].expect("an imprisoner");
                        handlers.push(self.handler((1 - side, p), 0, sub_order::CONDITION, ()));
                    }
                    if self.field.gravity > 0 {
                        handlers.push(self.gravity_handler(0, ()));
                    }
                    self.sort_handlers(&mut handlers);
                }
                // Gravity's onDisableMove runs for each (see `Field::gravity_ran`).
                self.field.gravity_ran |= self.field.gravity > 0;
                // choicelock's onDisableMove ends it without a Choice item, or locked into a move
                // the Pokémon does not have (Struggle, or one Transform replaced).
                if choice_lock.is_some_and(|lock| {
                    lock >= STRUGGLE || !self.held_item(side, pokemon).is_choice()
                }) {
                    self.st_mut(side, pokemon)
                        .volatiles
                        .assorted
                        .set_choice_lock(None);
                }
                // From gen 7 an `attackedBy` entry makes knownType true (getLastAttackedBy);
                // then the entries of attackers no longer active go.
                let attacked = self.st(side, pokemon).attacked_by;
                if attacked != 0 {
                    let mut kept = if attacked & !ActiveState::TYPE_NOT_KNOWN != 0 {
                        0
                    } else {
                        attacked & ActiveState::TYPE_NOT_KNOWN
                    };
                    for s in 0..2 {
                        for (s, p) in self.live_actives(s) {
                            kept |= attacked & ActiveState::attacker_bit(s, p);
                        }
                    }
                    self.st_mut(side, pokemon).attacked_by = kept;
                }
                // runEvent('TrapPokemon'): the Pokémon's trapping volatiles tie (Fairy Lock's
                // field handler does not), and so do equally fast foes' Shadow Tag handlers
                // (onFoeTrapPokemon, gathered whether or not suppressed).
                let state = self.st(side, pokemon);
                let traps = state.volatiles.traps;
                // (No Retreat traps through the `trapped` it adds, since Showdown d12b9c1e9.)
                let holders = [
                    traps.trapped_by() != 0,
                    traps.bind() > 0,
                    traps.octolock() != 0,
                    state.volatiles.lingering.ingrain(),
                ];
                self.tie_draw(holders.iter().filter(|&&h| h).count());
                // Each handler that traps calls tryTrap, whose runTrappingImmunity (Showdown
                // fa76963dc; runStatusImmunity('trapped') before) runs no Immunity event.
                let shadow_tags: Vec<(usize, u8)> = self
                    .live_actives(1 - side)
                    .into_iter()
                    .filter(|&(s, p)| self.st(s, p).ability == Ability::ShadowTag)
                    .collect();
                // Fewer than two holders cannot tie (ability_handler_ties draws nothing), so
                // the Pokémon's types are looked at only for two.
                if shadow_tags.len() >= 2 {
                    self.ability_handler_ties(&shadow_tags);
                    // runEvent('MaybeTrapPokemon') for a Pokémon that can be trapped (not a
                    // Ghost type), or whose type is not known (transformed into a foe): the
                    // same Shadow Tag holders (onFoeMaybeTrapPokemon) tie again.
                    if !self.trapping_immune(side, pokemon) || self.st(side, pokemon).unknown_type()
                    {
                        self.ability_handler_ties(&shadow_tags);
                    }
                }
            }
        }
    }

    pub(super) fn turn_loop(&mut self) {
        if !self.mid_turn {
            self.insert_action(Action {
                kind: ActionKind::BeforeTurn,
                ..Action::default()
            });
            let residual = self.resolve(Action {
                kind: ActionKind::Residual,
                ..Action::default()
            });
            self.queue.push(residual);
            self.mid_turn = true;
        }
        while let Some(action) = self.queue.shift() {
            // What the last action (or the choices before the first) added goes ahead of what
            // this one adds.
            self.reconcile_volatile_order();
            if self.run_action(action) {
                return;
            }
        }
        self.end_turn();
        self.mid_turn = false;
        self.queue.clear();
    }

    /// Runs one action and its aftermath. Returns true when the battle needs a decision or ended.
    pub(super) fn run_action(&mut self, action: Action) -> bool {
        let side = usize::from(action.side);
        // For Emergency Exit after the action: every active Pokémon's HP before the residual,
        // and a switching-in Pokémon's before its SwitchIn handlers (hazards).
        let hp_before: PerTarget<((usize, u8), u32)> = match action.kind {
            ActionKind::Residual => (0..2)
                .flat_map(|s| self.live_actives(s))
                .filter(|&(s, p)| !self.mon(s, p).fainted())
                .map(|t| (t, u32::from(self.mon(t.0, t.1).hp)))
                .collect(),
            ActionKind::RunSwitch => [(
                (side, action.pokemon),
                u32::from(self.mon(side, action.pokemon).hp),
            )]
            .into_iter()
            .collect(),
            _ => PerTarget::default(),
        };
        match action.kind {
            ActionKind::BeforeTurn => {
                // Only for its draws: none unless two active Pokémon tie on speed.
                if self.active_speeds_tie() {
                    self.each_event();
                }
            }
            ActionKind::Residual => {
                if self.residual() {
                    return true;
                }
            }
            ActionKind::Move => {
                if self.slot_of(side, action.pokemon).is_none()
                    || self.mon(side, action.pokemon).fainted()
                {
                    return false;
                }
                if let Some(slot) = self.slot_of(side, action.pokemon) {
                    self.turn_order
                        .push(side, slot, poke_lockstep_api::Acted::Move);
                }
                self.ovgc_action_start(side, action.pokemon);
                self.run_move(action);
                self.ovgc_action_end();
            }
            // Counter's and Mirror Coat's beforeTurnCallback, if the user is still in and has a
            // target: addVolatile, with no hit to answer yet.
            ActionKind::BeforeTurnMove => {
                let pokemon = action.pokemon;
                if self.slot_of(side, pokemon).is_none() || self.mon(side, pokemon).fainted() {
                    return false;
                }
                let data = self.move_data(side, pokemon, action.move_slot);
                if self
                    .get_target(side, pokemon, data, action.target)
                    .is_none()
                {
                    return false;
                }
                // addVolatile: onStart clears the remembered hit, but only for a new volatile (an
                // instructed Counter finds its own already there).
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                if !volatiles.one_turn.has(counter_volatile(data)) {
                    volatiles.one_turn.insert(counter_volatile(data));
                    volatiles.counter_slot = 0;
                    volatiles.counter_damage = 0;
                }
            }
            ActionKind::Switch | ActionKind::InstaSwitch => {
                let slot = self
                    .slot_of(side, action.pokemon)
                    .expect("a switching Pokémon is active");
                if action.kind == ActionKind::Switch {
                    self.turn_order
                        .push(side, slot, poke_lockstep_api::Acted::Switch);
                }
                let copy = if action.has(Action::BATON_PASS) {
                    Copy::BatonPass
                } else if action.has(Action::SHED_TAIL) {
                    Copy::ShedTail
                } else {
                    Copy::Nothing
                };
                // switchIn: a Pokémon already in (brought in meanwhile by a mid-turn switch, for
                // Emergency Exit or Eject Pack) cannot switch in again; the switch fails. (One
                // revived in place is not `isActive`.)
                if self.slot_of(side, action.switch_to).is_none()
                    || self.mon(side, action.switch_to).revived_in_place()
                {
                    self.switch_in(side, slot, action.switch_to, false, copy);
                }
            }
            // The priorityChargeCallback of Chilly Reception, Focus Punch or Beak Blast, if its
            // user is still in: its one-turn volatile.
            ActionKind::PriorityChargeMove => {
                if self.slot_of(side, action.pokemon).is_some()
                    && !self.mon(side, action.pokemon).fainted()
                {
                    let (volatile, id) = match self
                        .move_data(side, action.pokemon, action.move_slot)
                        .script
                    {
                        Script::FocusPunch => (OneTurn::FOCUS_PUNCH, "focuspunch"),
                        Script::BeakBlast => (OneTurn::BEAK_BLAST, "beakblast"),
                        _ => (OneTurn::CHILLY_RECEPTION, "chillyreception"),
                    };
                    // priorityChargeCallback's addVolatile: with HP, an Immunity event, then
                    // TryAddVolatile (whose sorts can draw; nothing stops these volatiles).
                    let target = (side, action.pokemon);
                    if self.mon(side, action.pokemon).hp > 0 {
                        self.immunity_event(target);
                        if self.try_add_volatile_abilities(target, id) {
                            self.st_mut(side, action.pokemon)
                                .volatiles
                                .one_turn
                                .insert(volatile);
                        }
                    }
                }
            }
            ActionKind::RevivalBlessing => self.revive(side, action.pokemon, action.switch_to),
            ActionKind::MegaEvo => {
                if let Some(slot) = self.slot_of(side, action.pokemon) {
                    self.turn_order
                        .push(side, slot, poke_lockstep_api::Acted::Mega);
                }
                self.run_mega_evo(side, action.pokemon);
            }
            ActionKind::RunSwitch => self.run_switch((side, action.pokemon)),
        }

        // Phazing: Roar and Dragon Tail drag their targets out now.
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let p = self.active(s, slot);
                if self.mon(s, p).force_switch_flag() {
                    if self.mon(s, p).hp > 0 {
                        self.drag_in(s, slot);
                    }
                    self.mon_mut(s, p).set_force_switch_flag(false);
                }
            }
        }
        // clearActiveMove: no move is ignoring abilities or has a target any more.
        self.ability_breaker = 0;
        self.active_target = 0;
        self.active_pokemon = 0;
        self.crit_hits = 0;
        self.sparkling_aria_hits = 0;
        self.move_multihit = false;
        self.move_facts = crate::battle::MoveFacts::default();
        self.move_total_damage = 0;
        self.move_sheer_force = false;
        self.move_stench_flinch = false;

        // resolveFaints({checkWinIfNoFaints: true}): with no faint queued, a winner is checked
        // all the same (Showdown 437926906), so a battle ends with the action that left a side
        // with no Pokémon (the hit loop's faint processing checks only when its user is down).
        let no_faints = self.faint_queue.len() == 0;
        self.faint_messages(true);
        if no_faints {
            self.check_win(None);
        }
        if self.is_ended() {
            return true;
        }
        match self.queue.peek() {
            None => self.check_fainted(),
            Some(next) if next.kind == ActionKind::InstaSwitch => return false,
            Some(_) => {}
        }
        self.update(); // eachEvent('Update')
        for &(t, before) in &hp_before {
            self.emergency_exit_if_crossed(t, before);
        }

        let mut switches = [false; 2];
        for (s, needs) in switches.iter_mut().enumerate() {
            let flagged = (0..self.active_per_side())
                .any(|slot| self.mon(s, self.active(s, slot)).switch_flag());
            let reviving =
                |b: &Battle, slot: usize| b.sides[s].slot_conditions[slot].revival_blessing;
            if flagged && self.bench(s).is_empty() {
                // With no one to switch in, only Revival Blessing's request stays.
                let mut revive = false;
                for slot in 0..self.active_per_side() {
                    if reviving(self, slot) {
                        revive = true;
                        continue;
                    }
                    let p = self.active(s, slot);
                    self.mon_mut(s, p).set_switch_flag(false);
                }
                *needs = revive;
            } else {
                *needs = flagged;
                // runPursuitActivation for a Pokémon asked to switch while it still has HP (not
                // Revival Blessing's user, which stays in): unless Baton Pass or Shed Tail set
                // skipPursuit, BeforeSwitchOut (no handler in Champions), then
                // eachEvent('Update') (Showdown 437926906); either way it skips them later.
                for slot in 0..self.active_per_side() {
                    let skip = !reviving(self, slot);
                    let mon = self.mon_mut(s, self.active(s, slot));
                    if mon.hp > 0 && mon.switch_flag() && skip {
                        let passing = mon.baton_pass_flag() || mon.shed_tail_flag();
                        mon.set_skip_switch_out_event(true);
                        if !passing {
                            self.update(); // eachEvent('Update')
                        }
                    }
                }
            }
        }
        if switches[0] || switches[1] {
            // A side with no Pokémon left gets no request (Showdown's getRequests).
            self.phase = Phase::Switch {
                p1: switches[0] && self.pokemon_left(0) > 0,
                p2: switches[1] && self.pokemon_left(1) > 0,
            };
            return true;
        }

        // Gen 8+: speeds are dynamic, so the rest of the queue is re-sorted before each move.
        if self
            .queue
            .peek()
            .is_some_and(|a| a.kind == ActionKind::Move)
        {
            let cached = !self.update_speed();
            for i in 0..self.queue.len() {
                let mut a = self.queue.get(i);
                if a.kind.has_pokemon() {
                    // getActionSpeed also works the priority out again (Grassy Glide's depends
                    // on the terrain now, Prankster's on an ability Skill Swap just gave), for the
                    // move as well, and can mark it pranksterBoosted.
                    self.get_action_speed(&mut a, cached);
                    self.queue.set(i, a);
                }
            }
            self.sort_queue();
        }
        false
    }

    pub(super) fn end_turn(&mut self) {
        self.turn += 1;
        // openVGCengine's turns_active: one more for each Pokémon standing.
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    let t = &mut self.sides[side].slots[slot].turns_active;
                    *t = t.saturating_add(1);
                }
            }
        }
        // nextTurn: this turn's move result becomes last turn's, and attacks stop counting as this
        // turn's; from turn 2, stat changes and damage taken start over too.
        for side in &mut self.sides {
            for state in &mut side.slots {
                state.set_move_result_last_turn(state.move_result());
                state.set_move_result(MoveResult::None);
                state.damaged_by = 0;
                for hit in &mut state.foe_hits {
                    hit.end_turn();
                }
                if self.turn != 1 {
                    state.set_stats_raised(false);
                    state.set_stats_lowered(false);
                    state.set_used_item(false);
                    state.hurt = 0;
                }
            }
        }
        // ...and drops the attacks of Pokémon no longer on the field (fainted or switched out).
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let foe = 1 - side;
                let mut hits = self.sides[side].slots[slot];
                hits.retain_foe_hits(|h| {
                    self.slot_of(foe, h.source()).is_some() && !self.mon(foe, h.source()).fainted()
                });
                self.sides[side].slots[slot].foe_hits = hits.foe_hits;
            }
        }
        self.disable_move_event();
        self.turn_switch_count = self.switch_count;
        // maybeTriggerEndlessBattleClause: Showdown ties any battle that passes turn 1000.
        if self.turn > 1000 {
            self.phase = Phase::Ended { winner: None };
            return;
        }
        self.phase = Phase::Turn;
    }

    pub(super) fn is_ended(&self) -> bool {
        matches!(self.phase, Phase::Ended { .. })
    }
}

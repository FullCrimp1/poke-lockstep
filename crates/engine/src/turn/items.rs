//! Held items: using, eating berries, giving.

use super::*;

impl Battle {
    /// `Pokemon.useItem`: the held item is used up, and becomes its `lastItem`
    /// (`usedItemThisTurn`); then AfterUseItem.
    pub(super) fn use_item(&mut self, side: usize, pokemon: u8) {
        self.st_mut(side, pokemon).item_data = 0;
        let mon = self.mon_mut(side, pokemon);
        let item = mon.item();
        mon.set_last_item(item);
        mon.set_item(None);
        if let Some(slot) = self.slot_of(side, pokemon) {
            self.sides[side].slots[slot].set_used_item(true);
        }
        self.after_use_item(side, pokemon);
    }

    /// `Pokemon.useItem` for an item with an effect of its own, by `source` (the event's source;
    /// the holder for Weakness Policy and Adrenaline Orb): not at 0 HP, not off the field. The
    /// item's `boosts` are made, then its onUse (Mirror Herb: the raises it noted, from
    /// `source`; not while suppressed), then the item is used up.
    pub(super) fn use_item_by(&mut self, holder: (usize, u8), source: (usize, u8)) -> bool {
        let (side, pokemon) = holder;
        let mon = self.mon(side, pokemon);
        let Some(item) = mon.item() else {
            return false;
        };
        if mon.hp == 0 || mon.revived_in_place() || self.slot_of(side, pokemon).is_none() {
            return false;
        }
        let data = Dex::get().item(item);
        let suppressed = self.item(side, pokemon) != data.effect;
        if let Some(boosts) = data.extra.get("boosts").and_then(|b| b.as_object()) {
            let mut table = [0; 7];
            for (key, slot) in ["atk", "def", "spa", "spd", "spe", "accuracy", "evasion"]
                .iter()
                .zip(table.iter_mut())
            {
                *slot = boosts.get(*key).and_then(|v| v.as_i64()).unwrap_or(0) as i8;
            }
            self.boost(holder, &table, source);
        }
        // Mirror Herb's onUse: this.boost(effectState.boosts), from the event's source.
        if !suppressed && data.effect == ItemEffect::MirrorHerb {
            let noted = self.st(side, pokemon).item_data;
            let mut boosts = [0; 7];
            for (i, b) in boosts.iter_mut().enumerate() {
                *b = (noted >> (4 * i) & 15) as i8;
            }
            self.boost_by(holder, &boosts, Some(source), BoostCause::MirrorHerb);
        }
        self.use_item(side, pokemon);
        true
    }

    /// Mirror Herb's onAnySwitchIn, onAnyAfterMega, onAnyAfterMove and onResidual: once it has
    /// noted a foe's raise (`ready`), it is used up (`source`: the event's target).
    pub(super) fn mirror_herb(&mut self, holder: (usize, u8), source: (usize, u8)) {
        if self.item(holder.0, holder.1) == ItemEffect::MirrorHerb
            && self.st(holder.0, holder.1).item_data & MIRROR_HERB_READY != 0
        {
            self.use_item_by(holder, source);
        }
    }

    /// `runEvent('AfterUseItem')` once a Pokémon's item is gone: Unburden's on the Pokémon and
    /// Symbiosis's onAllyAfterUseItem from each live Pokémon on its side, itself included
    /// (gathered even while suppressed: equally fast ones tie).
    pub(super) fn after_use_item(&mut self, side: usize, pokemon: u8) {
        let symbiosis: Vec<(usize, u8)> = self
            .live_actives(side)
            .into_iter()
            .filter(|&(s, p)| self.st(s, p).ability == Ability::Symbiosis)
            .collect();
        let mut holders = symbiosis.clone();
        if self.st(side, pokemon).ability == Ability::Unburden {
            holders.push((side, pokemon));
        }
        self.ability_handler_ties(&holders);
        self.unburden_on_item_gone(side, pokemon);
        for holder in symbiosis {
            self.symbiosis(holder, (side, pokemon));
        }
    }

    /// Symbiosis's onAllyAfterUseItem: unless the Pokémon that used its item is about to switch
    /// out, the holder passes its own item over (`takeItem`); the item goes back to the holder if
    /// its TakeItem keeps it from the receiver (a Mega Stone of the receiver's species) or the
    /// receiver cannot take it (`setItem`: no HP).
    fn symbiosis(&mut self, holder: (usize, u8), receiver: (usize, u8)) {
        if self.ability(holder.0, holder.1) != Ability::Symbiosis
            || self.mon(receiver.0, receiver.1).switch_flag()
        {
            return;
        }
        let Some(item) = self.take_item(holder, holder, false) else {
            return;
        };
        if self.item_stays_with(item, receiver) || !self.give_item(receiver.0, receiver.1, item) {
            self.mon_mut(holder.0, holder.1).set_item(Some(item));
        }
    }

    /// `Pokemon.takeItem` by `source` (the holder itself if none is given): a held item is taken
    /// (no `lastItem`) unless the TakeItem event stops it; nothing happens without one, and
    /// `None` also means the item stayed. The event, ability before item (no ties): Sticky
    /// Hold's onTakeItem (breakable) keeps the item of a holder with HP from another Pokémon,
    /// and from Knock Off (which passes no source: `knock_off`); Unburden's adds its volatile;
    /// then a Mega Stone stays with its species ([`Item::stays_with`]).
    pub(super) fn take_item(
        &mut self,
        (side, pokemon): (usize, u8),
        source: (usize, u8),
        knock_off: bool,
    ) -> Option<crate::dex::ItemId> {
        let item = self.mon(side, pokemon).item()?;
        if self.breakable_ability(side, pokemon) == Ability::StickyHold
            && self.mon(side, pokemon).hp > 0
            && (source != (side, pokemon) || knock_off)
        {
            return None;
        }
        self.unburden_on_item_gone(side, pokemon);
        if self.item_stays_with(item, (side, pokemon)) {
            return None;
        }
        self.mon_mut(side, pokemon).set_item(None);
        self.st_mut(side, pokemon).item_data = 0;
        Some(item)
    }

    /// The item's own onTakeItem (`singleEvent('TakeItem')`) for a Pokémon holding or about to
    /// receive it: a Mega Stone stays with (and cannot go to) a Pokémon of its species.
    pub(super) fn item_stays_with(
        &self,
        item: crate::dex::ItemId,
        (side, pokemon): (usize, u8),
    ) -> bool {
        let dex = Dex::get();
        let base = self
            .mon(side, pokemon)
            .base_species(self.sheet(side, pokemon));
        dex.item(item).stays_with(dex.species(base))
    }

    /// Unburden's onAfterUseItem and onTakeItem: its holder (not suppressed) gains the
    /// `unburden` volatile, which doubles its Speed while it holds no item.
    pub(super) fn unburden_on_item_gone(&mut self, side: usize, pokemon: u8) {
        if self.ability(side, pokemon) == Ability::Unburden {
            // addVolatile('unburden'): nothing at 0 HP or when already there (no onRestart);
            // otherwise its Immunity and TryAddVolatile events, whose sorts can draw.
            if self.mon(side, pokemon).hp > 0 && !self.st(side, pokemon).volatiles.unburden() {
                self.immunity_event((side, pokemon));
                self.try_add_volatile_abilities((side, pokemon), "unburden");
            }
            self.st_mut(side, pokemon).volatiles.set_unburden(true);
        }
    }

    /// White Herb's check (its onStart, run from SwitchIn, AfterMove and the residual): with any
    /// stage below 0, it is used up and those stages return to 0.
    pub(super) fn white_herb(&mut self, side: usize, pokemon: u8) {
        if self.item(side, pokemon) != ItemEffect::WhiteHerb
            || self.mon(side, pokemon).hp == 0
            || !self.st(side, pokemon).boosts.iter().any(|&b| b < 0)
        {
            return;
        }
        self.use_item(side, pokemon);
        for stage in &mut self.st_mut(side, pokemon).boosts {
            *stage = (*stage).max(0);
        }
    }

    /// White Herb's onStart when the Pokémon is given it: a singleEvent('Start') runs even while
    /// the item is suppressed (Magic Room), so with any stage below 0 it is used up; its onUse,
    /// which resets the stages, does not run while suppressed.
    fn white_herb_start(&mut self, side: usize, pokemon: u8) {
        if self.mon(side, pokemon).hp == 0 || !self.st(side, pokemon).boosts.iter().any(|&b| b < 0)
        {
            return;
        }
        let suppressed = self.item(side, pokemon) != ItemEffect::WhiteHerb;
        self.use_item(side, pokemon);
        if !suppressed {
            for stage in &mut self.st_mut(side, pokemon).boosts {
                *stage = (*stage).max(0);
            }
        }
    }

    /// The White Herb and Mirror Herb holders' handlers for an event every active Pokémon's
    /// onAny handlers join (AfterMove, AfterMega): one per live holder (suppressed or not), at
    /// its speed, gathered in one pass.
    pub(super) fn waiting_item_handlers<E: std::marker::Copy>(
        &self,
        effect: impl Fn((usize, u8), ItemEffect) -> E,
    ) -> Handlers<E> {
        (0..2)
            .flat_map(|s| self.live_actives(s))
            .filter_map(|(s, p)| {
                let held = self.held_item(s, p);
                matches!(held, ItemEffect::WhiteHerb | ItemEffect::MirrorHerb)
                    .then(|| self.handler((s, p), 0, sub_order::ITEM, effect((s, p), held)))
            })
            .collect()
    }

    /// runEvent('EmergencyExit') on a Pokémon whose HP just fell to half or less from above
    /// half (`before`): Emergency Exit (Champions) flags its holder to switch out, if its side
    /// has someone to switch in and it is not already leaving.
    pub(super) fn emergency_exit_if_crossed(&mut self, t: (usize, u8), before: u32) {
        let mon = self.mon(t.0, t.1);
        let (hp, max) = (u32::from(mon.hp), u32::from(mon.max_hp()));
        if hp == 0 || 2 * hp > max || 2 * before <= max {
            return;
        }
        if self.ability(t.0, t.1) == Ability::EmergencyExit
            && !self.bench(t.0).is_empty()
            && !mon.force_switch_flag()
            && !mon.switch_flag()
        {
            self.mon_mut(t.0, t.1).set_switch_flag(true);
        }
    }

    /// The Opportunist holders' handlers for an event every active Pokémon's onAny handlers
    /// join (AfterMove, AfterMega): one per live holder (suppressed or not), at its speed.
    pub(super) fn opportunist_handlers<E: std::marker::Copy>(
        &self,
        effect: impl Fn((usize, u8)) -> E,
    ) -> Handlers<E> {
        (0..2)
            .flat_map(|s| self.live_actives(s))
            .filter(|&(s, p)| self.st(s, p).ability == Ability::Opportunist)
            .map(|t| self.handler(t, 0, sub_order::ABILITY, effect(t)))
            .collect()
    }

    /// Whether the Pokémon has any of the conditions Mental Herb cures: Attract, Taunt, Encore,
    /// Torment, Disable, Heal Block.
    pub(super) fn mental_herb_conditions(&self, side: usize, pokemon: u8) -> bool {
        let volatiles = self.st(side, pokemon).volatiles;
        let locks = volatiles.locks;
        volatiles.assorted.attract() != 0
            || locks.taunt() > 0
            || locks.encore() > 0
            || locks.torment()
            || locks.disable() > 0
            || locks.heal_block() > 0
    }

    /// Mental Herb's effect (onUpdate, or flung): all of those conditions end.
    pub(super) fn cure_mental_herb_conditions(&mut self, side: usize, pokemon: u8) {
        let volatiles = &mut self.st_mut(side, pokemon).volatiles;
        volatiles.assorted.set_attract(0);
        volatiles.locks.set_taunt(0);
        volatiles.locks.set_encore(0, 0);
        volatiles.locks.set_torment(false);
        volatiles.locks.set_disable(0, 0);
        volatiles.locks.set_heal_block(0);
    }

    /// Air Balloon pops (onDamagingHit, or onAfterSubDamage for a move's hit on a Substitute):
    /// the item goes (no `lastItem`), then AfterUseItem.
    pub(super) fn pop_air_balloon(&mut self, side: usize, pokemon: u8) {
        if self.item(side, pokemon) == ItemEffect::AirBalloon {
            self.mon_mut(side, pokemon).set_item(None);
            self.after_use_item(side, pokemon);
        }
    }

    /// `Pokemon.eatItem`: the holder of a berry, active with HP, eats it unless (not `force`d)
    /// TryEatItem stops it. The berry's Eat runs, it becomes `lastItem`, and the holder has
    /// eaten a berry (`ateBerry`).
    pub(super) fn eat_item(&mut self, side: usize, pokemon: u8, force: bool) -> bool {
        let Some(item) = self.mon(side, pokemon).item() else {
            return false;
        };
        let ItemEffect::Berry(berry) = Dex::get().item(item).effect else {
            return false;
        };
        let mon = self.mon(side, pokemon);
        if mon.hp == 0 || mon.revived_in_place() || self.slot_of(side, pokemon).is_none() {
            return false;
        }
        if !force && !self.try_eat_item(side, pokemon, berry) {
            return false;
        }
        self.berry_eaten(side, pokemon, berry);
        self.eat_item_event(side, pokemon, item, EatEffect::Own);
        self.use_item(side, pokemon);
        self.mon_mut(side, pokemon).set_ate_berry();
        true
    }

    /// `runEvent('EatItem')` for a Pokémon that has just eaten `item` (after the berry's Eat):
    /// Cheek Pouch heals a third of its max HP; Cud Chew keeps the berry (not one stolen by
    /// Bug Bite or Pluck) to eat again at the end of the next turn (this turn's if eaten once
    /// the turn's actions are over); Ripen notes whether it was a damage-halving berry
    /// (`berryWeaken`).
    pub(super) fn eat_item_event(
        &mut self,
        side: usize,
        pokemon: u8,
        item: crate::dex::ItemId,
        effect: EatEffect,
    ) {
        match self.ability(side, pokemon) {
            Ability::CheekPouch => {
                let third = u32::from(self.mon(side, pokemon).max_hp()) / 3;
                self.heal(side, pokemon, third.max(1));
            }
            Ability::CudChew if effect != EatEffect::Stolen => {
                self.cud_chew_keep(side, pokemon, item)
            }
            Ability::Ripen => {
                let weaken = matches!(
                    Dex::get().item(item).effect,
                    ItemEffect::Berry(Berry::Resist(_))
                );
                self.st_mut(side, pokemon).ability_state = u8::from(weaken);
            }
            _ => {}
        }
    }

    /// Cud Chew's onEatItem: the berry (as `ability_data`: its id + 1, and the counter above
    /// bit 16) is eaten again when the counter, 2 (1 once the turn's actions are over), runs out.
    pub(super) fn cud_chew_keep(&mut self, side: usize, pokemon: u8, item: crate::dex::ItemId) {
        let counter = if self.queue.peek().is_none() { 1 } else { 2 };
        self.st_mut(side, pokemon).ability_data = (item.index() as u32 + 1) | counter << 16;
    }

    /// Cud Chew's onResidual: with a kept berry, the counter goes down, and at 0 the berry is
    /// eaten again (its Eat, then EatItem) and forgotten.
    pub(super) fn cud_chew(&mut self, side: usize, pokemon: u8) {
        let data = self.st(side, pokemon).ability_data;
        if data & 0xffff == 0 || self.mon(side, pokemon).hp == 0 {
            return;
        }
        let counter = (data >> 16).saturating_sub(1);
        self.st_mut(side, pokemon).ability_data = data & 0xffff | counter << 16;
        if counter > 0 {
            return;
        }
        let item = crate::dex::ItemId::new((data & 0xffff) as u16 - 1);
        if let ItemEffect::Berry(berry) = Dex::get().item(item).effect {
            self.berry_eaten(side, pokemon, berry);
        }
        self.eat_item_event(side, pokemon, item, EatEffect::Own);
        self.mon_mut(side, pokemon).set_ate_berry();
        self.st_mut(side, pokemon).ability_data = 0;
    }

    /// The TryEatItem event: Sitrus's and Oran's onTryEatItem ask TryHeal (Heal Block says no),
    /// a foe's Unnerve that has started says no, and the holder's Berserk says no to Sitrus and
    /// Oran between a single-hit move's damage and its AfterMoveSecondary. The event gathers
    /// every live foe's Unnerve handler (onFoeTryEatItem) and the holder's Berserk (suppressed
    /// or not); equally fast ones tie.
    pub(super) fn try_eat_item(&mut self, side: usize, pokemon: u8, berry: Berry) -> bool {
        let mut holders: Vec<(usize, u8)> = self
            .live_actives(1 - side)
            .into_iter()
            .filter(|&(s, p)| self.st(s, p).ability == Ability::Unnerve)
            .collect();
        // (Ripen's onTryEatItem has priority -1: it never ties with Unnerve.)
        if self.st(side, pokemon).ability == Ability::Berserk {
            holders.push((side, pokemon));
        }
        self.ability_handler_ties(&holders);
        let healing = matches!(berry, Berry::Sitrus | Berry::Oran);
        if healing && self.st(side, pokemon).volatiles.locks.heal_block() > 0 {
            return false;
        }
        if healing
            && self.ability(side, pokemon) == Ability::Berserk
            && self.st(side, pokemon).ability_state != 0
        {
            return false;
        }
        !self.live_actives(1 - side).iter().any(|&(s, p)| {
            self.has_ability(s, p, Ability::Unnerve) && self.st(s, p).ability_state != 0
        })
    }

    /// A berry's onUpdate condition: whether its holder eats it now.
    pub(super) fn berry_condition(&self, side: usize, pokemon: u8, berry: Berry) -> bool {
        let mon = self.mon(side, pokemon);
        let confused = self.st(side, pokemon).volatiles.confusion > 0;
        match berry {
            Berry::Sitrus | Berry::Oran => 2 * u32::from(mon.hp) <= u32::from(mon.max_hp()),
            Berry::Lum => mon.status != Status::None || confused,
            Berry::Aspear => mon.status == Status::Freeze,
            Berry::Cheri => mon.status == Status::Paralysis,
            Berry::Chesto => mon.status == Status::Sleep,
            Berry::Pecha => matches!(mon.status, Status::Poison | Status::Toxic),
            Berry::Rawst => mon.status == Status::Burn,
            Berry::Persim => confused,
            // The damage-reducing berries have no onUpdate.
            Berry::Resist(_) => false,
            Berry::Leppa => {
                let moves = self.moves_of(side, pokemon);
                mon.hp > 0
                    && (0..4u8).any(|slot| {
                        moves[usize::from(slot)].is_some() && self.pp_of(side, pokemon, slot) == 0
                    })
            }
        }
    }

    /// A berry's onEat for whoever eats it (Bug Bite's user, Fling's target). `ignoringItem`
    /// (Magic Room, Klutz) stops singleEvent('Eat'), so the berry is gone for nothing.
    pub(super) fn berry_eaten(&mut self, side: usize, pokemon: u8, berry: Berry) {
        if self.ignoring_item(side, pokemon) {
            return;
        }
        let status = self.mon(side, pokemon).status;
        let max_hp = u32::from(self.mon(side, pokemon).max_hp());
        // Ripen: its onTryHeal doubles a berry's healing, and Leppa gives 20 PP.
        let ripen = if self.has_ability(side, pokemon, Ability::Ripen) {
            2
        } else {
            1
        };
        match berry {
            Berry::Sitrus => {
                self.heal(side, pokemon, (max_hp / 4).max(1) * ripen);
            }
            Berry::Oran => {
                self.heal(side, pokemon, 10 * ripen);
            }
            Berry::Lum => {
                self.clear_status(side, pokemon);
                self.st_mut(side, pokemon).volatiles.confusion = 0;
            }
            Berry::Persim => self.st_mut(side, pokemon).volatiles.confusion = 0,
            // The damage-reducing berries' onEat does nothing.
            Berry::Resist(_) => {}
            Berry::Aspear | Berry::Cheri | Berry::Chesto | Berry::Pecha | Berry::Rawst => {
                let cures = match berry {
                    Berry::Aspear => status == Status::Freeze,
                    Berry::Cheri => status == Status::Paralysis,
                    Berry::Chesto => status == Status::Sleep,
                    Berry::Pecha => matches!(status, Status::Poison | Status::Toxic),
                    _ => status == Status::Burn,
                };
                if cures {
                    self.clear_status(side, pokemon);
                }
            }
            // Leppa: 10 PP back to the first move with none left, else the first missing some.
            Berry::Leppa => {
                let moves = self.moves_of(side, pokemon);
                let slots: Vec<u8> = (0..4u8)
                    .filter(|&slot| moves[usize::from(slot)].is_some())
                    .collect();
                let slot = slots
                    .iter()
                    .copied()
                    .find(|&slot| self.pp_of(side, pokemon, slot) == 0)
                    .or_else(|| {
                        slots.iter().copied().find(|&slot| {
                            self.pp_of(side, pokemon, slot) < self.max_pp_of(side, pokemon, slot)
                        })
                    });
                if let Some(slot) = slot {
                    let max = self.max_pp_of(side, pokemon, slot);
                    let pp = self.pp_mut(side, pokemon, slot);
                    *pp = (*pp + 10 * ripen as u8).min(max);
                }
            }
        }
    }

    /// `Pokemon.setItem` for a Pokémon that has just got an item (it must be active and have HP),
    /// with the item's Start handler, which runs even when the item is suppressed: a Choice item
    /// ends choicelock, and Metronome adds its volatile; a seed and White Herb check whether to
    /// be used up (only if the item is not suppressed).
    pub(super) fn give_item(&mut self, side: usize, pokemon: u8, item: crate::dex::ItemId) -> bool {
        let mon = self.mon(side, pokemon);
        if mon.hp == 0 || mon.fainted() || self.slot_of(side, pokemon).is_none() {
            return false;
        }
        self.mon_mut(side, pokemon).set_item(Some(item));
        self.st_mut(side, pokemon).item_data = 0;
        match Dex::get().item(item).effect {
            ItemEffect::ChoiceScarf | ItemEffect::ChoiceBand | ItemEffect::ChoiceSpecs => {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_choice_lock(None);
            }
            ItemEffect::Metronome if !self.st(side, pokemon).volatiles.assorted.metronome() => {
                let state = self.st_mut(side, pokemon);
                state.volatiles.assorted.set_metronome(true);
                state.metronome = MetronomeState::EMPTY;
            }
            // The item's onStart: a seed in its terrain and White Herb with lowered stages are
            // used up at once.
            ItemEffect::Seed(_) => self.seed(side, pokemon),
            ItemEffect::WhiteHerb => self.white_herb_start(side, pokemon),
            _ => {}
        }
        true
    }

    /// The effect of the held item, whether or not it is suppressed: its handlers are gathered
    /// (and take part in speed-tie shuffles) either way.
    pub(super) fn held_item(&self, side: usize, pokemon: u8) -> ItemEffect {
        self.mon(side, pokemon)
            .item()
            .map_or(ItemEffect::Other, |id| Dex::get().item(id).effect)
    }

    /// The effect of the held item where its handlers run: `ignoringItem` silences them while
    /// the holder is not active (gen 5+), under Magic Room and for a Klutz holder (no item in
    /// the pool has `ignoreKlutz`).
    pub(super) fn item(&self, side: usize, pokemon: u8) -> ItemEffect {
        // No item, or one with no modelled effect, is `Other` whether ignored or not, so the
        // checks for ignoring it (which read the ability) are skipped.
        let held = self.held_item(side, pokemon);
        if held == ItemEffect::Other || self.ignoring_item(side, pokemon) {
            return ItemEffect::Other;
        }
        held
    }

    /// `ignoringItem` (see [`Battle::item`]).
    pub(super) fn ignoring_item(&self, side: usize, pokemon: u8) -> bool {
        let mon = self.mon(side, pokemon);
        self.field.magic_room > 0
            || mon.fainted()
            || mon.revived_in_place()
            || self.slot_of(side, pokemon).is_none_or(|slot| {
                // `has_ability(Klutz)`, the slot already looked up.
                self.sides[side].slots[slot].ability == Ability::Klutz
                    && self.ability_in(side, slot, pokemon) == Ability::Klutz
            })
    }
}

/// What a Pokémon ate a berry by, as EatItem's handlers see it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EatEffect {
    /// Its own (eatItem), or one flung at it.
    Own,
    /// One it took with Bug Bite or Pluck.
    Stolen,
}

/// [`ActiveState::item_data`]'s Mirror Herb `ready` bit (its noted raises below).
pub(super) const MIRROR_HERB_READY: u32 = 1 << 28;
/// [`ActiveState::item_data`]'s bit 29: the move in use hit the Pokémon super effectively.
pub(super) const SUPER_EFFECTIVE: u32 = 1 << 29;

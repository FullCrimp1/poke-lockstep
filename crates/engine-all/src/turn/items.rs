//! Held items: using, eating berries, giving.

use super::*;

/// `RESTORATIVE_BERRIES`: berries that restore HP or PP, whose eating makes a Pokémon's pending
/// staleness its own (the Endless Battle Clause).
pub(super) const RESTORATIVE_BERRIES: [&str; 9] = [
    "leppaberry",
    "aguavberry",
    "enigmaberry",
    "figyberry",
    "iapapaberry",
    "magoberry",
    "sitrusberry",
    "wikiberry",
    "oranberry",
];

impl Battle {
    /// `Pokemon.useItem`: the held item is used up, and becomes its `lastItem`
    /// (`usedItemThisTurn`); then AfterUseItem.
    pub(super) fn use_item(&mut self, side: usize, pokemon: u8) {
        let mon = self.mon_mut(side, pokemon);
        let item = mon.item();
        mon.set_last_item(item);
        mon.set_item(None);
        if let Some(slot) = self.slot_of(side, pokemon) {
            let state = &mut self.sides[side].slots[slot];
            state.used_item = true;
            state.item_data = 0;
        }
        self.after_use_item(side, pokemon);
    }

    /// `Pokemon.useItem` for an item its own handler uses up, with `source` (the event's target,
    /// as useItem takes it) for its boosts: nothing without HP or out of play. runEvent('UseItem')
    /// (Eject Pack's onUseItem may refuse), the item's `boosts` (even while suppressed), its Use
    /// (not while suppressed: Mirror Herb raises the stats it noted, Eject Pack flags its holder
    /// to switch out), then [`Battle::use_item`]. Returns whether the item was used.
    pub(super) fn use_item_by(&mut self, holder: (usize, u8), source: (usize, u8)) -> bool {
        let (side, pokemon) = holder;
        let mon = self.mon(side, pokemon);
        let Some(item) = mon.item() else {
            return false;
        };
        if mon.hp == 0 || mon.revived_in_place() || self.slot_of(side, pokemon).is_none() {
            return false;
        }
        let data = self.dex().item(item);
        let suppressed = self.item(side, pokemon) != data.effect;
        if data.effect == ItemEffect::EjectPack
            && !suppressed
            && !self.eject_pack_may_go(side, pokemon)
        {
            return false;
        }
        if let Some(boosts) = data.boosts {
            self.boost(holder, &boosts, source);
        }
        if !suppressed {
            match data.effect {
                // Mirror Herb's onUse: this.boost(effectState.boosts), from the event's source.
                ItemEffect::MirrorHerb => {
                    let noted = self.st(side, pokemon).item_data;
                    let mut boosts = [0; 7];
                    for (i, b) in boosts.iter_mut().enumerate() {
                        *b = (noted >> (4 * i) & 15) as i8;
                    }
                    self.boost_by(holder, &boosts, Some(source), BoostCause::MirrorHerb);
                }
                // Eject Pack's onUse: `switchFlag = true`.
                ItemEffect::EjectPack => self.mon_mut(side, pokemon).set_switch_flag(true),
                _ => {}
            }
        }
        self.use_item(side, pokemon);
        true
    }

    /// Eject Pack's onUseItem: its holder's side has a Pokémon to switch in, and no active
    /// Pokémon is already flagged to switch by `switchFlag = true` (a U-turn's move id does not
    /// count).
    fn eject_pack_may_go(&self, side: usize, pokemon: u8) -> bool {
        let volatiles = &self.st(side, pokemon).volatiles;
        !self.bench(side).is_empty()
            && !volatiles.commanding
            && volatiles.commanded == 0
            && !self.switch_flag_true_on_field()
    }

    /// `getAllActive().some(pokemon => pokemon.switchFlag === true)`, which Eject Pack and Eject
    /// Button check: an active Pokémon not yet fainted is flagged to switch, and not by a move's
    /// `selfSwitch` (an Emergency Exit, an Eject Button or Eject Pack gone off).
    pub(super) fn switch_flag_true_on_field(&self) -> bool {
        (0..2).any(|s| {
            (0..self.active_per_side()).any(|slot| {
                self.sides[s].active[slot].is_some_and(|p| {
                    let mon = self.mon(s, p);
                    !mon.fainted() && mon.switch_flag_true()
                })
            })
        })
    }

    /// The onAny handlers (AfterMove, AfterMega, AfterTerastallization, SwitchIn) and onResidual
    /// of the items that wait for one: `kind` is the holder's item as gathered. White Herb
    /// checks its stages; Mirror Herb, once `ready`, and Eject Pack, once `eject`, are used up
    /// (`source`: the event's target), and Eject Pack forgets `eject` either way.
    pub(super) fn waiting_item(
        &mut self,
        holder: (usize, u8),
        kind: ItemEffect,
        source: (usize, u8),
    ) {
        let (side, pokemon) = holder;
        match kind {
            ItemEffect::WhiteHerb => self.white_herb(side, pokemon),
            ItemEffect::MirrorHerb => {
                if self.item(side, pokemon) == ItemEffect::MirrorHerb
                    && self.st(side, pokemon).item_data & MIRROR_HERB_READY != 0
                {
                    self.use_item_by(holder, source);
                }
            }
            ItemEffect::EjectPack => {
                if self.item(side, pokemon) == ItemEffect::EjectPack
                    && self.st(side, pokemon).item_data & EJECT_PACK_EJECT != 0
                {
                    self.use_item_by(holder, source);
                    if self.slot_of(side, pokemon).is_some() {
                        self.st_mut(side, pokemon).item_data &= !EJECT_PACK_EJECT;
                    }
                }
            }
            _ => unreachable!("{kind:?} waits for no event"),
        }
    }

    /// The handlers of the waiting items in `kinds` (see [`Battle::waiting_item`]) for an event
    /// every active Pokémon's onAny handlers join: one per live holder (suppressed or not), at
    /// its speed.
    pub(super) fn waiting_item_handlers<E: std::marker::Copy>(
        &self,
        kinds: &[ItemEffect],
        effect: impl Fn((usize, u8), ItemEffect) -> E,
    ) -> Handlers<E> {
        (0..2)
            .flat_map(|s| self.live_actives(s))
            .filter_map(|(s, p)| {
                let held = self.held_item(s, p);
                kinds
                    .contains(&held)
                    .then(|| self.handler((s, p), 0, sub_order::ITEM, effect((s, p), held)))
            })
            .collect()
    }

    /// Whether any live active Pokémon holds one of `kinds` (suppressed or not).
    pub(super) fn any_holds(&self, kinds: &[ItemEffect]) -> bool {
        (0..2)
            .flat_map(|s| self.live_actives(s))
            .any(|(s, p)| kinds.contains(&self.held_item(s, p)))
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
        // Gen 6's has no switchFlag check (data/mods/gen6/abilities.ts).
        if self.ability(holder.0, holder.1) != Ability::Symbiosis
            || self.mon(receiver.0, receiver.1).switch_flag() && self.rules.generation >= 7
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
    /// then a species item or Mega Stone stays with its species ([`Item::stays_with`]), and a
    /// Plate, Origin forme item or Rusted Sword (Shield) from a taker of its species
    /// ([`Item::kept_from`]).
    pub(super) fn take_item(
        &mut self,
        (side, pokemon): (usize, u8),
        source: (usize, u8),
        knock_off: bool,
    ) -> Option<crate::dex::ItemId> {
        // Gen 4: nothing is taken from or by a Pokémon whose item Knock Off took (takeItem's
        // check, gen 4 only since Showdown 437926906; gen 4's Knock Off runs TakeItem itself).
        let gen4 = self.rules.generation <= 4;
        if self.rules.generation == 4
            && !knock_off
            && (self.mon(side, pokemon).item_knocked_off()
                || self.mon(source.0, source.1).item_knocked_off())
        {
            return None;
        }
        let item = self.mon(side, pokemon).item()?;
        // (Sticky Hold lets a Sticky Barb go; gen 4's does not, and holds on at 0 HP too.) Gen
        // 4's Multitype keeps any item (onTakeItem: false).
        if self.breakable_ability(side, pokemon) == Ability::StickyHold
            && (gen4
                || self.mon(side, pokemon).hp > 0
                    && self.dex().item(item).effect != ItemEffect::StickyBarb)
            && (source != (side, pokemon) || knock_off)
            || gen4 && self.ability(side, pokemon) == Ability::Multitype
        {
            return None;
        }
        self.unburden_on_item_gone(side, pokemon);
        if self.item_stays_with(item, (side, pokemon))
            || !knock_off && source != (side, pokemon) && self.item_kept_from(item, source)
        {
            return None;
        }
        let mon = self.mon_mut(side, pokemon);
        mon.set_item(None);
        mon.set_pending_staleness(0);
        self.clear_item_data(side, pokemon);
        Some(item)
    }

    /// The item's own onTakeItem (`singleEvent('TakeItem')`) for a Pokémon holding or about to
    /// receive it: a Mega Stone stays with (and cannot go to) a Pokémon of its species.
    /// [`Item::kept_from`] for the Pokémon taking the item.
    pub(super) fn item_kept_from(
        &self,
        item: crate::dex::ItemId,
        (side, pokemon): (usize, u8),
    ) -> bool {
        let dex = self.dex();
        if let Some(kept) = self.gen4_take_item(item) {
            return kept;
        }
        let base = self
            .mon(side, pokemon)
            .base_species(dex, self.sheet(side, pokemon));
        dex.item(item).kept_from(dex.species(base))
    }

    /// Gen 4's item onTakeItem (data/mods/gen4/items.ts) where it differs: a Plate can be taken
    /// from anyone (`true`), a Griseous Orb from no one (`false`).
    fn gen4_take_item(&self, item: crate::dex::ItemId) -> Option<bool> {
        if self.rules.generation > 4 {
            return None;
        }
        let data = self.dex().item(item);
        if data.id == "griseousorb" {
            Some(true)
        } else if data.effect != ItemEffect::Other && data.extra.contains_key("onPlate") {
            Some(false)
        } else {
            None
        }
    }

    pub(super) fn item_stays_with(
        &self,
        item: crate::dex::ItemId,
        (side, pokemon): (usize, u8),
    ) -> bool {
        let dex = self.dex();
        // Mail's onTakeItem: only Knock Off, Thief and Covet (the active move) take it.
        if dex.item(item).effect == ItemEffect::Mail {
            return !self.active_move.is_some_and(|id| {
                matches!(
                    dex.move_data(id).id.as_str(),
                    "knockoff" | "thief" | "covet"
                )
            });
        }
        if let Some(kept) = self.gen4_take_item(item) {
            return kept;
        }
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        dex.item(item).stays_with(dex.species(base))
    }

    /// Unburden's onAfterUseItem and onTakeItem: its holder (not suppressed) gains the
    /// `unburden` volatile, which doubles its Speed while it holds no item.
    pub(super) fn unburden_on_item_gone(&mut self, side: usize, pokemon: u8) {
        if self.ability(side, pokemon) == Ability::Unburden {
            // addVolatile('unburden'): nothing at 0 HP or when already there (no onRestart);
            // otherwise its Immunity and TryAddVolatile events, whose sorts can draw.
            if self.mon(side, pokemon).hp > 0 && !self.st(side, pokemon).volatiles.unburden {
                self.immunity_event((side, pokemon));
                self.try_add_volatile_abilities((side, pokemon), "unburden");
            }
            self.st_mut(side, pokemon).volatiles.unburden = true;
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
    pub(super) fn white_herb_start(&mut self, side: usize, pokemon: u8) {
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

    /// runEvent('EmergencyExit', t, ..., originalHp): Emergency Exit (Champions) and Wimp Out
    /// flag their holder to switch out when it has HP, at half or less, from above half before
    /// (`before`), if its side has someone to switch in and it is not already leaving. Since
    /// Showdown a7ce30c06 the handler checks the crossing itself (its `!target.hp` too: a
    /// Pokémon that took itself to 0 by recoil no longer flags), from raw HP (the residual's no
    /// longer undoes Dynamax).
    pub(super) fn emergency_exit_if_crossed(&mut self, t: (usize, u8), before: u32) {
        let mon = self.mon(t.0, t.1);
        let (hp, max) = (u32::from(mon.hp), u32::from(mon.max_hp()));
        if hp == 0 || 2 * hp > max || 2 * before <= max {
            return;
        }
        let ability = self.ability(t.0, t.1);
        if matches!(ability, Ability::EmergencyExit | Ability::WimpOut)
            && !self.bench(t.0).is_empty()
            && !mon.force_switch_flag()
            && !mon.switch_flag()
        {
            // The base game first takes back every active Pokémon's switch (a U-turn's
            // included); Champions' Emergency Exit and Wimp Out do not (data/mods/champions
            // abilities.ts; Wimp Out is outside Reg M-C, in its Custom Games).
            if !self.champions() {
                for side in 0..2 {
                    for slot in 0..self.active_per_side() {
                        if let Some(p) = self.sides[side].active[slot] {
                            self.mon_mut(side, p).set_switch_flag(false);
                        }
                    }
                }
            }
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
        // (Gen 4's: Attract only, data/mods/gen4/items.ts.)
        if self.rules.generation <= 4 {
            return volatiles.assorted.attract() != 0;
        }
        volatiles.assorted.attract() != 0
            || locks.taunt() > 0
            || locks.encore() > 0
            || locks.torment()
            || locks.disable() > 0
            || locks.heal_block() > 0
    }

    /// Mental Herb's effect (onUpdate, or flung): all of those conditions end.
    pub(super) fn cure_mental_herb_conditions(&mut self, side: usize, pokemon: u8) {
        let gen4 = self.rules.generation <= 4;
        let volatiles = &mut self.st_mut(side, pokemon).volatiles;
        volatiles.assorted.set_attract(0);
        if gen4 {
            return;
        }
        volatiles.locks.set_taunt(0);
        volatiles.locks.set_encore(0, 0);
        volatiles.locks.set_torment(false);
        volatiles.torment_turns = 0;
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

    /// `Pokemon.eatItem`: the holder of a berry, active with HP (Jaboca's or Rowap's even at 0
    /// HP), eats it unless (not `force`d) TryEatItem stops it. The berry's Eat runs, it becomes
    /// `lastItem`, and the holder has eaten a berry (`ateBerry`).
    pub(super) fn eat_item(&mut self, side: usize, pokemon: u8, force: bool) -> bool {
        let Some(item) = self.mon(side, pokemon).item() else {
            return false;
        };
        let ItemEffect::Berry(berry) = self.dex().item(item).effect else {
            return false;
        };
        // Jaboca and Rowap are eaten even by a holder the hit knocked out, but not once its
        // faint has been processed (`!this.isActive`: an Aftermath's instafaint took the
        // holder with the attacker, gen4doublescustomgame 50250 battle 112).
        let mon = self.mon(side, pokemon);
        if mon.hp == 0 && !matches!(berry, Berry::Jaboca | Berry::Rowap)
            || mon.fainted()
            || mon.revived_in_place()
            || self.slot_of(side, pokemon).is_none()
        {
            return false;
        }
        if !force && !self.try_eat_item(side, pokemon, berry) {
            return false;
        }
        self.berry_eaten(side, pokemon, berry);
        self.eat_item_event(side, pokemon, item, EatEffect::Own);
        // A restorative berry eaten makes the pending staleness its eater's.
        if RESTORATIVE_BERRIES.contains(&self.dex().item(item).id.as_str()) {
            self.mon_mut(side, pokemon).apply_pending_staleness();
        }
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
                let third = u32::from(self.base_max_hp(side, pokemon)) / 3;
                self.heal(side, pokemon, third.max(1));
            }
            Ability::CudChew if effect != EatEffect::Stolen => {
                self.cud_chew_keep(side, pokemon, item)
            }
            Ability::Ripen => {
                let weaken = matches!(
                    self.dex().item(item).effect,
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
        let effect = self.dex().item(item).effect;
        if let ItemEffect::Berry(berry) = effect {
            self.berry_eaten(side, pokemon, berry);
        }
        // `if (this.singleEvent('Eat', ...)) runEvent('EatItem')` and `if (item.onEat)
        // pokemon.ateBerry = true`: an inert berry's `onEat: false` stops both.
        if effect != ItemEffect::Berry(Berry::Inert) {
            self.eat_item_event(side, pokemon, item, EatEffect::Own);
            self.mon_mut(side, pokemon).set_ate_berry();
        }
        self.st_mut(side, pokemon).ability_data = 0;
    }

    /// The TryEatItem event: the healing berries' onTryEatItem (Sitrus, Oran, the pinch heals,
    /// Enigma) ask TryHeal (Heal Block says no), a foe's Unnerve or As One that has started says
    /// no, and the holder's Berserk or Anger Shell says no to them between a single-hit move's
    /// damage and its AfterMoveSecondary. The event gathers every live foe's Unnerve or As One
    /// handler (onFoeTryEatItem) and the holder's Berserk or Anger Shell (suppressed or not);
    /// equally fast ones tie.
    pub(super) fn try_eat_item(&mut self, side: usize, pokemon: u8, berry: Berry) -> bool {
        let mut holders: Vec<(usize, u8)> = self
            .live_actives(1 - side)
            .into_iter()
            .filter(|&(s, p)| is_unnerve(self.st(s, p).ability))
            .collect();
        // (Ripen's onTryEatItem has priority -1: it never ties with these.)
        if matches!(
            self.st(side, pokemon).ability,
            Ability::Berserk | Ability::AngerShell
        ) {
            holders.push((side, pokemon));
        }
        self.ability_handler_ties(&holders);
        let healing = matches!(
            berry,
            Berry::Sitrus | Berry::Oran | Berry::PinchHeal(_) | Berry::Enigma | Berry::Gen2Heal(_)
        );
        // Their onTryEatItem's TryHeal: Heal Block says no (gen 4's lets a berry through).
        if healing
            && self.rules.generation >= 5
            && self.st(side, pokemon).volatiles.locks.heal_block() > 0
        {
            return false;
        }
        if healing
            && matches!(
                self.ability(side, pokemon),
                Ability::Berserk | Ability::AngerShell
            )
            && self.st(side, pokemon).ability_state != 0
        {
            return false;
        }
        !self
            .live_actives(1 - side)
            .iter()
            .any(|&(s, p)| is_unnerve(self.ability(s, p)) && self.st(s, p).ability_state != 0)
    }

    /// The pinch berries' condition: a quarter of max HP or less, or half with Gluttony (once
    /// its `abilityState.gluttony` is set).
    pub(super) fn in_pinch(&self, side: usize, pokemon: u8) -> bool {
        let mon = self.mon(side, pokemon);
        let (hp, max_hp) = (u32::from(mon.hp), u32::from(mon.max_hp()));
        4 * hp <= max_hp
            || 2 * hp <= max_hp
                && self.has_ability(side, pokemon, Ability::Gluttony)
                && self.st(side, pokemon).ability_state != 0
    }

    /// A berry's onUpdate condition: whether its holder eats it now.
    pub(super) fn berry_condition(&self, side: usize, pokemon: u8, berry: Berry) -> bool {
        let mon = self.mon(side, pokemon);
        let confused = self.st(side, pokemon).volatiles.confusion > 0;
        match berry {
            // Gen 3's healing and pinch berries have no onUpdate (eaten at the residual).
            _ if self.rules.generation == 3 && super::residual::gen3_residual_berry(berry) => false,
            Berry::Sitrus | Berry::Oran => 2 * u32::from(mon.hp) <= u32::from(mon.max_hp()),
            Berry::Lum | Berry::Miracle => mon.status != Status::None || confused,
            Berry::Aspear => mon.status == Status::Freeze,
            Berry::Cheri => mon.status == Status::Paralysis,
            Berry::Chesto => mon.status == Status::Sleep,
            Berry::Pecha => matches!(mon.status, Status::Poison | Status::Toxic),
            Berry::Rawst => mon.status == Status::Burn,
            Berry::Persim => confused,
            // Gen 6's healing ones are eaten at half HP (data/mods/gen6/items.ts).
            Berry::PinchHeal(_) if self.rules.generation <= 6 => {
                2 * u32::from(mon.hp) <= u32::from(mon.max_hp())
            }
            Berry::PinchHeal(_) | Berry::PinchBoost(_) | Berry::Lansat | Berry::Starf => {
                self.in_pinch(side, pokemon)
            }
            // The damage-reducing berries, those with no effect and those eaten by other events
            // have no onUpdate.
            Berry::Resist(_)
            | Berry::Inert
            | Berry::Micle
            | Berry::Jaboca
            | Berry::Rowap
            | Berry::Kee
            | Berry::Maranga
            | Berry::Enigma
            | Berry::Custap => false,
            Berry::Leppa => {
                let moves = self.moves_of(side, pokemon);
                mon.hp > 0
                    && (0..4u8).any(|slot| {
                        moves[usize::from(slot)].is_some() && self.pp_of(side, pokemon, slot) == 0
                    })
            }
            Berry::Mystery => mon.hp > 0 && self.mystery_berry_slot(side, pokemon).is_some(),
            // Berry and Gold Berry are eaten at the end of the turn (their onResidual).
            Berry::Gen2Heal(_) => false,
        }
    }

    /// The type and power Natural Gift takes from the Pokémon's item (`naturalGift`), unless it
    /// ignores its item (`ignoringItem`: Klutz, Embargo, Magic Room).
    pub(super) fn natural_gift_of(&self, side: usize, pokemon: u8) -> Option<(Type, u8)> {
        if self.ignoring_item(side, pokemon) {
            return None;
        }
        let gift = self
            .dex()
            .item(self.mon(side, pokemon).item()?)
            .extra
            .get("naturalGift")?;
        Some((
            Type::from_name(gift.get("type")?.as_str()?)?,
            u8::try_from(gift.get("basePower")?.as_u64()?).ok()?,
        ))
    }

    /// Mystery Berry's onUpdate condition: the move slot of the Pokémon's `lastMove`
    /// (`getMoveData`), if it has no PP left. A Max Move from Dynamax or a Z-Move chosen as one
    /// is in no slot; a G-Max move held as a move is in its own.
    pub(super) fn mystery_berry_slot(&self, side: usize, pokemon: u8) -> Option<u8> {
        let locks = self.st(side, pokemon).volatiles.locks;
        let mut slot = locks.last_move()?;
        // A Struggle for want of PP finds the slot that holds Struggle, if one does
        // (`getMoveData('struggle')`).
        if slot == STRUGGLE {
            let dex = self.dex();
            slot = self
                .moves_of(side, pokemon)
                .iter()
                .position(|&m| m.is_some_and(|id| dex.move_data(id).id == "struggle"))?
                as u8;
        }
        let id = self
            .moves_of(side, pokemon)
            .get(usize::from(slot))
            .copied()
            .flatten();
        let max_in_slot = id.is_some_and(|m| self.dex().move_data(m).is_max);
        (slot < 4
            && (!locks.last_move_max() || max_in_slot)
            && !locks.last_move_z()
            && id.is_some()
            && self.pp_of(side, pokemon, slot) == 0)
            .then_some(slot)
    }

    /// A berry's onEat for whoever eats it (Bug Bite's user, Fling's target). `ignoringItem`
    /// (Magic Room, Klutz) stops singleEvent('Eat'), so the berry is gone for nothing.
    pub(super) fn berry_eaten(&mut self, side: usize, pokemon: u8, berry: Berry) {
        if self.ignoring_item(side, pokemon) {
            return;
        }
        let status = self.mon(side, pokemon).status;
        let max_hp = u32::from(self.base_max_hp(side, pokemon));
        // Ripen: its onTryHeal doubles a berry's healing, and Leppa gives 20 PP.
        let ripen = if self.has_ability(side, pokemon, Ability::Ripen) {
            2
        } else {
            1
        };
        match berry {
            // Gen 3's heals 30 (data/mods/gen3/items.ts).
            Berry::Sitrus if self.rules.generation <= 3 => {
                self.heal(side, pokemon, 30);
            }
            Berry::Sitrus => {
                self.heal(side, pokemon, (max_hp / 4).max(1) * ripen);
            }
            Berry::Oran => {
                self.heal(side, pokemon, 10 * ripen);
            }
            Berry::Lum | Berry::Miracle => {
                self.clear_status(side, pokemon);
                self.st_mut(side, pokemon).volatiles.confusion = 0;
            }
            Berry::Persim => self.st_mut(side, pokemon).volatiles.confusion = 0,
            // The damage-reducing berries' onEat does nothing, nor do Jaboca's, Rowap's and
            // Enigma's (their handlers act once it is eaten); the others have none.
            Berry::Resist(_)
            | Berry::Inert
            | Berry::Jaboca
            | Berry::Rowap
            | Berry::Enigma
            | Berry::Custap => {}
            // heal(baseMaxhp / 3) (gen 7's: / 2, data/mods/gen7/items.ts; gen 6's: / 8), then
            // confusion for a nature that lowers the berry's stat.
            Berry::PinchHeal(stat) => {
                let part = match self.rules.generation {
                    ..=6 => 8,
                    7 => 2,
                    _ => 3,
                };
                self.heal(side, pokemon, (max_hp / part).max(1) * ripen);
                let nature = self.sheet(side, pokemon).nature;
                if self.dex().nature(nature).minus == Some(usize::from(stat)) {
                    self.add_volatile((side, pokemon), "confusion", (side, pokemon));
                }
            }
            // boost: Ripen's onChangeBoost doubles a berry's.
            Berry::PinchBoost(_) | Berry::Kee | Berry::Maranga => {
                let i = match berry {
                    Berry::PinchBoost(stat) => usize::from(stat) - 1,
                    Berry::Kee => 1,
                    _ => 3,
                };
                let mut boosts = [0; 7];
                boosts[i] = 1;
                self.boost_by((side, pokemon), &boosts, None, BoostCause::Berry);
            }
            Berry::Lansat => {
                self.add_volatile((side, pokemon), "focusenergy", (side, pokemon));
            }
            // +2 to a random stat (not accuracy or evasion) below +6, if there is one.
            Berry::Starf => {
                let stages = self.st(side, pokemon).boosts;
                let stats: Vec<usize> = (0..5).filter(|&i| stages[i] < 6).collect();
                if !stats.is_empty() {
                    let mut boosts = [0; 7];
                    boosts[stats[self.rng.sample(stats.len())]] = 2;
                    self.boost_by((side, pokemon), &boosts, None, BoostCause::Berry);
                }
            }
            Berry::Micle => {
                self.add_volatile((side, pokemon), "micleberry", (side, pokemon));
            }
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
            // Gen 2's Berry and Gold Berry: heal(10) or heal(30), which Ripen doubles.
            Berry::Gen2Heal(amount) => {
                self.heal(side, pokemon, u32::from(amount) * ripen);
            }
            // Mystery Berry: 5 PP back (Ripen aside) to the slot its onUpdate found (the
            // `leppaberry` volatile's `moveSlot`), else to the first with the least PP.
            Berry::Mystery => {
                // onEat removes `leppaberry`.
                if self.st(side, pokemon).volatiles.leppa_berry {
                    self.st_mut(side, pokemon).volatiles.leppa_berry = false;
                    self.reconcile_volatile_order();
                }
                let moves = self.moves_of(side, pokemon);
                let slot = self.mystery_slot.take().or_else(|| {
                    (0..4u8)
                        .filter(|&slot| moves[usize::from(slot)].is_some())
                        .min_by_key(|&slot| self.pp_of(side, pokemon, slot))
                });
                if let Some(slot) = slot {
                    let max = self.max_pp_of(side, pokemon, slot);
                    let pp = self.pp_mut(side, pokemon, slot);
                    *pp = (*pp + 5).min(max);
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
        // `pendingStaleness`: internal (only Trick and Switcheroo with a foe source would make it
        // external, and they pass none).
        let mon = self.mon_mut(side, pokemon);
        mon.set_pending_staleness(Pokemon::STALE_INTERNAL);
        mon.set_item(Some(item));
        self.clear_item_data(side, pokemon);
        match self.dex().item(item).effect {
            // (Gens 3 and 4's Choice items have no onStart, data/mods/gen4/items.ts: a Trick
            // leaves choicelock.)
            ItemEffect::ChoiceScarf | ItemEffect::ChoiceBand | ItemEffect::ChoiceSpecs
                if !matches!(self.rules.generation, 3 | 4) =>
            {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_choice_lock(None);
            }
            ItemEffect::Metronome if !self.st(side, pokemon).volatiles.assorted.metronome() => {
                // addVolatile('metronome'): Immunity, then TryAddVolatile (gens 3+).
                if self.rules.generation >= 3 {
                    self.immunity_event((side, pokemon));
                    self.try_add_volatile_abilities((side, pokemon), "metronome");
                }
                let state = self.st_mut(side, pokemon);
                state.volatiles.assorted.set_metronome(true);
                state.metronome = MetronomeState::EMPTY;
            }
            // The item's onStart: a seed in its terrain and White Herb with lowered stages are
            // used up at once.
            ItemEffect::Seed(_) => self.seed(side, pokemon),
            ItemEffect::WhiteHerb => self.white_herb_start(side, pokemon),
            // Room Service's onStart: under Trick Room, unless ignored, it is used up.
            ItemEffect::RoomService => self.room_service(side, pokemon),
            ItemEffect::BoosterEnergy => self.booster_energy_start(side, pokemon),
            _ => {}
        }
        true
    }

    /// A new item's `effectState` (setItem, takeItem): nothing noted.
    fn clear_item_data(&mut self, side: usize, pokemon: u8) {
        if self.slot_of(side, pokemon).is_some() {
            self.st_mut(side, pokemon).item_data = 0;
        }
    }

    /// Room Service's onStart (as a SwitchIn handler, or given the item): unless its holder
    /// ignores it, used up under Trick Room.
    pub(super) fn room_service(&mut self, side: usize, pokemon: u8) {
        if self.item(side, pokemon) == ItemEffect::RoomService && self.field.trick_room > 0 {
            self.use_item_by((side, pokemon), (side, pokemon));
        }
    }

    /// `runEvent('PseudoWeatherChange')` once a pseudo-weather has started (Trick Room, Gravity,
    /// Magic Room, Wonder Room, Fairy Lock, Echoed Voice): Room Service's
    /// onAnyPseudoWeatherChange from every live holder, sorted (equally fast ones tie): under
    /// Trick Room it is used up.
    pub(super) fn pseudo_weather_change(&mut self) {
        let mut handlers = self.waiting_item_handlers(&[ItemEffect::RoomService], |t, _| t);
        if handlers.is_empty() {
            return;
        }
        self.sort_handlers(&mut handlers);
        for h in handlers {
            let (s, p) = h.effect;
            if self.item(s, p) == ItemEffect::RoomService && self.field.trick_room > 0 {
                self.use_item_by((s, p), (s, p));
            }
        }
    }

    /// Throat Spray's onAfterMoveSecondarySelf: after a sound move, used up.
    pub(super) fn throat_spray(&mut self, side: usize, user: u8, data: &MoveData) {
        if self.item(side, user) == ItemEffect::ThroatSpray && data.flags.has("sound") {
            self.use_item_by((side, user), (side, user));
        }
    }

    /// Booster Energy's onStart: it is started (`effectState.started`), and its onUpdate runs
    /// at once, even if the item is suppressed.
    pub(super) fn booster_energy_start(&mut self, side: usize, pokemon: u8) {
        self.mon_mut(side, pokemon).set_booster_started();
        self.booster_energy_update(side, pokemon);
    }

    /// Booster Energy's onUpdate, once started, for a holder that is not transformed: a
    /// Protosynthesis holder without sun, or a Quark Drive holder without Electric Terrain (by
    /// `isWeather` and `isTerrain`), uses it up for the ability's volatile (`fromBooster`).
    pub(super) fn booster_energy_update(&mut self, side: usize, pokemon: u8) {
        if !self.mon(side, pokemon).booster_started()
            || self.held_item(side, pokemon) != ItemEffect::BoosterEnergy
            || self.transformed(side, pokemon)
        {
            return;
        }
        let id = match self.ability(side, pokemon) {
            Ability::Protosynthesis if self.weather() != Weather::Sun => "protosynthesis",
            Ability::QuarkDrive if self.field.terrain != Terrain::Electric => "quarkdrive",
            _ => return,
        };
        // useItem: not at 0 HP or off the field.
        let mon = self.mon(side, pokemon);
        if mon.hp == 0 || mon.fainted() || self.slot_of(side, pokemon).is_none() {
            return;
        }
        self.use_item(side, pokemon);
        self.add_volatile_from((side, pokemon), id, (side, pokemon), "boosterenergy");
    }

    /// The effect of the held item, whether or not it is suppressed: its handlers are gathered
    /// (and take part in speed-tie shuffles) either way.
    pub(super) fn held_item(&self, side: usize, pokemon: u8) -> ItemEffect {
        self.mon(side, pokemon)
            .item()
            .map_or(ItemEffect::Other, |id| self.dex().item(id).effect)
    }

    /// The effect of the held item where its handlers run: `ignoringItem` silences them while
    /// the holder is not active (gen 5+), under Magic Room and for a Klutz holder (but not an
    /// item with `ignoreKlutz`: the Power items, Macho Brace and Ability Shield).
    pub(super) fn item(&self, side: usize, pokemon: u8) -> ItemEffect {
        // No item, or one with no modelled effect, is `Other` whether ignored or not, so the
        // checks for ignoring it (which read the ability) are skipped.
        let held = self.held_item(side, pokemon);
        if matches!(held, ItemEffect::Other | ItemEffect::PrimalOrb) {
            return held;
        }
        let ignored = if matches!(held, ItemEffect::PowerItem | ItemEffect::AbilityShield) {
            let mon = self.mon(side, pokemon);
            self.field.magic_room > 0
                || self.st(side, pokemon).volatiles.embargo > 0
                || mon.fainted()
                || mon.revived_in_place()
                || self.slot_of(side, pokemon).is_none()
        } else {
            self.ignoring_held_item(side, pokemon, held)
        };
        if ignored {
            return ItemEffect::Other;
        }
        held
    }

    /// Berry Juice's onUpdate condition: `pokemon.hp <= pokemon.maxhp / 2` (gen 3's has none:
    /// it acts at the residual).
    pub(super) fn berry_juice_condition(&self, side: usize, pokemon: u8) -> bool {
        let mon = self.mon(side, pokemon);
        // (Gens 2-3 drink it at the residual instead.)
        self.rules.generation > 3 && 2 * u32::from(mon.hp) <= u32::from(mon.max_hp())
    }

    /// Metal Powder's and Quick Powder's condition: `species.name === 'Ditto' &&
    /// !pokemon.transformed`.
    pub(super) fn untransformed_ditto(&self, side: usize, pokemon: u8) -> bool {
        !self.transformed(side, pokemon)
            && self.dex().species(self.species_of(side, pokemon)).name == "Ditto"
    }

    /// `ignoringItem` (see [`Battle::item`]). Klutz spares a held item with `ignoreKlutz` (a
    /// Power item or Ability Shield: a flung berry is still eaten), in every gen; Fling's own
    /// check (`ignoringItem(true)`) is the user's Klutz whatever the item, from gen 5.
    pub(super) fn ignoring_item(&self, side: usize, pokemon: u8) -> bool {
        self.ignoring_held_item(side, pokemon, self.held_item(side, pokemon))
    }

    /// [`Battle::ignoring_item`] with the held item's effect known (`held`), the slot looked
    /// up once.
    fn ignoring_held_item(&self, side: usize, pokemon: u8, held: ItemEffect) -> bool {
        // A primal orb is never ignored.
        if held == ItemEffect::PrimalOrb {
            return false;
        }
        let mon = self.mon(side, pokemon);
        let slot = self.slot_of(side, pokemon);
        let state = slot.map_or(&NOT_ACTIVE, |slot| &self.sides[side].slots[slot]);
        // (Gen 4's holds for a Pokémon not active too: sim/pokemon.ts ignoringItem.)
        let inactive = self.rules.generation >= 5
            && (mon.fainted() || mon.revived_in_place() || slot.is_none());
        self.field.magic_room > 0
            || state.volatiles.embargo > 0
            || inactive
            // `has_ability(Klutz)`, the slot already looked up.
            || slot.is_some_and(|slot| {
                state.ability == Ability::Klutz
                    && self.ability_in(side, slot, pokemon) == Ability::Klutz
            }) && !matches!(held, ItemEffect::PowerItem | ItemEffect::AbilityShield)
    }
}

/// [`ActiveState::item_data`]'s Mirror Herb `ready` bit (its noted raises below).
pub(super) const MIRROR_HERB_READY: u32 = 1 << 28;
/// [`ActiveState::item_data`]'s Eject Pack `eject` bit.
pub(super) const EJECT_PACK_EJECT: u32 = 1 << 29;

/// What a Pokémon ate a berry by, as EatItem's handlers see it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EatEffect {
    /// Its own (eatItem), or one flung at it.
    Own,
    /// One it took with Bug Bite or Pluck.
    Stolen,
}

/// Unnerve or As One (either), whose onFoeTryEatItem stops foes eating berries once started.
fn is_unnerve(ability: Ability) -> bool {
    matches!(
        ability,
        Ability::Unnerve | Ability::AsOneGlastrier | Ability::AsOneSpectrier
    )
}

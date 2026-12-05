//! HP changes: damage, healing, fainting.

use super::*;

impl Battle {
    /// `Battle.damage` from anything but a move (weather, a status, recoil, an item): the Damage
    /// event (see [`Battle::damage_event`]), then `directDamage`, and the Pokémon counts as hurt
    /// this turn if it lost HP.
    pub(super) fn deal_damage(&mut self, side: usize, pokemon: u8, damage: u32) -> u32 {
        self.deal_damage_from(side, pokemon, damage, DamageEffect::Other)
    }

    /// [`Battle::deal_damage`] for an `effect` the Damage event's handlers single out.
    pub(super) fn deal_damage_from(
        &mut self,
        side: usize,
        pokemon: u8,
        damage: u32,
        effect: DamageEffect,
    ) -> u32 {
        let Some(damage) = self.damage_event((side, pokemon), effect, damage) else {
            return 0;
        };
        self.deal_damage_after_event(side, pokemon, damage)
    }

    /// [`Battle::deal_damage`] for a move's recoil (the `recoil` effect, which Rock Head stops).
    pub(super) fn deal_recoil(&mut self, side: usize, pokemon: u8, damage: u32) -> u32 {
        let Some(damage) = self.damage_event((side, pokemon), DamageEffect::Recoil, damage) else {
            return 0;
        };
        self.deal_damage_after_event(side, pokemon, damage)
    }

    /// [`Battle::deal_damage`] once the Damage event has run.
    fn deal_damage_after_event(&mut self, side: usize, pokemon: u8, damage: u32) -> u32 {
        // spreadDamage: nothing happens to a Pokémon that is not active (Innards Out's
        // damage to a Future Sight user that has left, for one).
        if self.mon(side, pokemon).revived_in_place() || self.slot_of(side, pokemon).is_none() {
            return 0;
        }
        let dealt = self.direct_damage(side, pokemon, damage);
        if dealt > 0
            && let Some(slot) = self.slot_of(side, pokemon)
        {
            self.sides[side].slots[slot].hurt = self.mon(side, pokemon).hp + 1;
        }
        dealt
    }

    /// `Pokemon.damage`: lower HP and queue a faint at 0 (`faint`, which also drops a switch flag:
    /// a U-turn user that Life Orb knocks out asks for no switch).
    /// Returns the HP actually lost (Showdown's return value, which recoil and drain use).
    pub(super) fn direct_damage(&mut self, side: usize, pokemon: u8, damage: u32) -> u32 {
        let mon = self.mon_mut(side, pokemon);
        if mon.hp == 0 || damage == 0 {
            return 0;
        }
        let damage = damage.min(u32::from(mon.hp)) as u16;
        mon.hp -= damage;
        if mon.hp == 0 && !mon.fainted() && !mon.faint_queued() {
            mon.set_switch_flag(false);
            mon.set_faint_queued(true);
            self.faint_queue.push(side, pokemon);
        }
        u32::from(damage)
    }

    /// Damage from `source`'s move (or a confusion self-hit, which Showdown deals as one; a future
    /// move's knockout records no source, so Destiny Bond ignores it), through the `Damage`
    /// event (see [`Battle::damage_event`]).
    pub(super) fn move_damage(
        &mut self,
        side: usize,
        pokemon: u8,
        damage: u32,
        source: Option<(usize, u8)>,
        future: bool,
    ) -> u32 {
        let damage = self
            .damage_event((side, pokemon), DamageEffect::Move, damage)
            .expect("only indirect damage is stopped");
        let queued = self.mon(side, pokemon).faint_queued();
        let dealt = self.deal_damage_after_event(side, pokemon, damage);
        // A knockout by a move remembers its user, for Destiny Bond and AfterFaint (Eelevate).
        if let Some(source) = source
            && !queued
            && self.mon(side, pokemon).faint_queued()
        {
            self.faint_queue.set_last_source(source, future);
        }
        dealt
    }

    /// `runEvent('Damage')`, which spreadDamage runs for an active target with HP before any
    /// damage but Struggle's recoil. Its handlers, sorted first (equally fast ones tie and draw a
    /// shuffle), then run in order, each seeing the damage as the ones before left it; a handler
    /// that returns null or 0 stops the event:
    /// - Disguise (1): a move's damage busts the disguise instead (0; it busts at the next
    ///   Update). Poison Heal (1): poison heals instead (false).
    /// - Rock Head (0): no recoil (null). Magic Guard (0): no damage but from a move (null).
    ///   Heatproof (0, its halving of a burn is worked out with the burn), Gluttony (0, which
    ///   only notes damage for berries not in the pool) and every active Damp holder's
    ///   onAnyDamage (0, which only stops Aftermath) change nothing here.
    /// - Endure (-10): a move leaves its Pokémon at least 1 HP; so does Sturdy (-30) from full
    ///   HP, and Focus Sash (-40, item: used up) from full HP.
    /// - Focus Band (-40, item): rolls 1 in 10 whatever the damage (a draw), and if it comes up
    ///   a move leaves its holder at least 1 HP.
    ///
    /// Returns the damage to deal, or `None` if a handler stopped it with null.
    pub(super) fn damage_event(
        &mut self,
        (side, pokemon): (usize, u8),
        effect: DamageEffect,
        damage: u32,
    ) -> Option<u32> {
        #[derive(Clone, Copy)]
        enum OnDamage {
            Disguise,
            RockHead,
            MagicGuard,
            None,
            Endure,
            Sturdy,
            FocusSash,
            FocusBand,
            Berserk,
            PoisonHeal,
            Damp((usize, u8)),
        }
        let mon = self.mon(side, pokemon);
        if mon.hp == 0 || mon.revived_in_place() || self.slot_of(side, pokemon).is_none() {
            return Some(damage);
        }
        let target = (side, pokemon);
        let mut handlers: Handlers<OnDamage> = Handlers::new();
        let ability = match self.st(side, pokemon).ability {
            Ability::Disguise => Some((1, OnDamage::Disguise)),
            Ability::RockHead => Some((0, OnDamage::RockHead)),
            Ability::MagicGuard => Some((0, OnDamage::MagicGuard)),
            Ability::Heatproof | Ability::Gluttony => Some((0, OnDamage::None)),
            Ability::Sturdy => Some((-30, OnDamage::Sturdy)),
            Ability::Berserk => Some((0, OnDamage::Berserk)),
            Ability::PoisonHeal => Some((1, OnDamage::PoisonHeal)),
            _ => None,
        };
        if let Some((priority, on)) = ability {
            handlers.push(self.handler(target, priority, sub_order::ABILITY, on));
        }
        if self
            .st(side, pokemon)
            .volatiles
            .one_turn
            .has(OneTurn::ENDURE)
        {
            handlers.push(self.handler(target, -10, sub_order::CONDITION, OnDamage::Endure));
        }
        match self.held_item(side, pokemon) {
            ItemEffect::FocusSash => {
                handlers.push(self.handler(target, -40, sub_order::ITEM, OnDamage::FocusSash));
            }
            ItemEffect::FocusBand => {
                handlers.push(self.handler(target, -40, sub_order::ITEM, OnDamage::FocusBand));
            }
            _ => {}
        }
        for s in 0..2 {
            for holder in self.live_actives(s) {
                if self.st(holder.0, holder.1).ability == Ability::Damp {
                    handlers.push(self.handler(
                        holder,
                        0,
                        sub_order::ABILITY,
                        OnDamage::Damp(holder),
                    ));
                }
            }
        }
        self.sort_handlers(&mut handlers);
        let by_move = effect == DamageEffect::Move;
        let mut damage = damage;
        for &h in &handlers {
            let mon = self.mon(side, pokemon);
            let (hp, full) = (u32::from(mon.hp), mon.hp == mon.max_hp());
            let survives = match h.effect {
                OnDamage::Disguise => {
                    if by_move && self.disguised(side, pokemon) {
                        self.st_mut(side, pokemon).ability_state = 1;
                        return Some(0);
                    }
                    false
                }
                OnDamage::RockHead
                    if effect == DamageEffect::Recoil
                        && self.ability(side, pokemon) == Ability::RockHead =>
                {
                    return None;
                }
                OnDamage::MagicGuard
                    if !by_move && self.ability(side, pokemon) == Ability::MagicGuard =>
                {
                    return None;
                }
                // Berserk's: whether the hit was a single-hit move (checkedBerserk false: Sitrus
                // and Oran wait for its AfterMoveSecondary).
                OnDamage::Berserk => {
                    if self.ability(side, pokemon) == Ability::Berserk {
                        let waits = by_move && !self.move_multihit;
                        self.st_mut(side, pokemon).ability_state = u8::from(waits);
                    }
                    false
                }
                // Poison Heal's: poison heals 1/8 of max HP instead (through TryHeal: not under
                // Heal Block), and the damage is stopped either way.
                OnDamage::PoisonHeal => {
                    if effect == DamageEffect::Poison
                        && self.ability(side, pokemon) == Ability::PoisonHeal
                    {
                        let max_hp = u32::from(self.mon(side, pokemon).max_hp());
                        self.heal(side, pokemon, (max_hp / 8).max(1));
                        return None;
                    }
                    false
                }
                // Damp's onAnyDamage (breakable: a Mold Breaker move that knocks out an
                // Aftermath holder gets past it): no Aftermath.
                OnDamage::Damp((s, p)) => {
                    if effect == DamageEffect::Aftermath
                        && self.breakable_ability(s, p) == Ability::Damp
                    {
                        return None;
                    }
                    false
                }
                OnDamage::Endure => by_move && damage >= hp,
                OnDamage::Sturdy => {
                    by_move
                        && full
                        && damage >= hp
                        && self.breakable_ability(side, pokemon) == Ability::Sturdy
                }
                OnDamage::FocusSash => {
                    by_move
                        && full
                        && damage >= hp
                        && self.item(side, pokemon) == ItemEffect::FocusSash
                        && {
                            self.use_item(side, pokemon);
                            true
                        }
                }
                OnDamage::FocusBand => {
                    self.item(side, pokemon) == ItemEffect::FocusBand
                        && self.rng.chance(1, 10)
                        && damage >= hp
                        && by_move
                }
                _ => false,
            };
            if survives {
                damage = hp - 1;
                if damage == 0 {
                    return Some(0);
                }
            }
        }
        Some(damage)
    }

    /// `Pokemon.faint`: drop to 0 HP and queue the faint, unless already fainting.
    pub(super) fn faint(&mut self, side: usize, pokemon: u8) {
        let mon = self.mon_mut(side, pokemon);
        if mon.fainted() || mon.faint_queued() {
            return;
        }
        mon.hp = 0;
        mon.set_switch_flag(false);
        mon.set_faint_queued(true);
        self.faint_queue.push(side, pokemon);
    }

    /// `Battle.heal` + `Pokemon.heal`. Returns whether any HP was restored.
    pub(super) fn heal(&mut self, side: usize, pokemon: u8, amount: u32) -> bool {
        let amount = if amount > 0 && amount <= 1 { 1 } else { amount };
        if self.mon(side, pokemon).revived_in_place() {
            return false;
        }
        // Heal Block's onTryHeal.
        if self.st(side, pokemon).volatiles.locks.heal_block() > 0 {
            return false;
        }
        let mon = self.mon_mut(side, pokemon);
        if amount == 0 || mon.hp == 0 || mon.hp >= mon.max_hp() {
            return false;
        }
        mon.hp = (u32::from(mon.hp) + amount).min(u32::from(mon.max_hp())) as u16;
        true
    }

    /// [`Battle::heal`] of HP taken from `source` (a draining move's, Leech Seed's, Strength
    /// Sap's), through TryHeal: Big Root's (priority 1) chains its modifier, applied when the
    /// event ends; then Heal Block's on the healer and Liquid Ooze's on `source` (priority 0,
    /// gathered even while suppressed) run by their holders' speed. Liquid Ooze deals the healer
    /// the amount (without Big Root's modifier) instead and stops the heal.
    pub(super) fn heal_from(
        &mut self,
        (side, pokemon): (usize, u8),
        amount: u32,
        source: (usize, u8),
    ) -> bool {
        let amount = if amount > 0 && amount <= 1 { 1 } else { amount };
        if self.mon(side, pokemon).revived_in_place() {
            return false;
        }
        let mut handlers = Vec::new();
        if self.st(side, pokemon).volatiles.locks.heal_block() > 0 {
            handlers.push(self.handler((side, pokemon), 0, sub_order::CONDITION, false));
        }
        if self.st(source.0, source.1).ability == Ability::LiquidOoze {
            handlers.push(self.handler(source, 0, sub_order::ABILITY, true));
        }
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            if !h.effect {
                return false;
            }
            if self.ability(source.0, source.1) == Ability::LiquidOoze {
                self.deal_damage(side, pokemon, amount);
                return false;
            }
        }
        let amount = self.big_root(side, pokemon, amount);
        self.heal(side, pokemon, amount)
    }

    /// Big Root's onTryHeal (priority 1, before Heal Block's): 5324/4096 of a heal from a
    /// draining move, Leech Seed, Ingrain, Aqua Ring or Strength Sap.
    pub(super) fn big_root(&self, side: usize, pokemon: u8, amount: u32) -> u32 {
        if self.item(side, pokemon) != ItemEffect::BigRoot {
            return amount;
        }
        calc::modify(amount, 5324)
    }

    /// `Pokemon.sethp`: sets HP directly (not damage or healing), between 1 and the max.
    pub(super) fn set_hp(&mut self, side: usize, pokemon: u8, hp: u32) {
        let mon = self.mon_mut(side, pokemon);
        if mon.hp == 0 {
            return;
        }
        mon.hp = hp.clamp(1, u32::from(mon.max_hp())) as u16;
    }
}

/// What deals damage, as the Damage handlers see it (`effect`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DamageEffect {
    /// A move's hit (or a confusion self-hit).
    Move,
    /// A move's recoil (`recoil`).
    Recoil,
    /// Anything else: weather, a status, an item, a move's other self-damage.
    Other,
    /// Aftermath's, which Damp stops.
    Aftermath,
    /// Poison's or bad poison's, which Poison Heal turns into healing.
    Poison,
}

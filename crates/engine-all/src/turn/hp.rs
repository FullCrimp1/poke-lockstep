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
    pub(super) fn deal_damage_after_event(&mut self, side: usize, pokemon: u8, damage: u32) -> u32 {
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
        effect: DamageEffect,
    ) -> u32 {
        let damage = self
            .damage_event((side, pokemon), effect, damage)
            .expect("only indirect damage is stopped");
        // bide's onDamage (priority -101, after every other handler: no tie, and the ones
        // that stop the event return 0 or null first): a move's damage from a Pokémon is
        // stored, with its source.
        let mon = self.mon(side, pokemon);
        // (Gen 1's Bide adds `lastDamage` before each move instead.)
        if let Some(source) = source
            && damage > 0
            && mon.hp > 0
            && self.rules.generation != 1
            && !mon.revived_in_place()
            && let Some(slot) = self.slot_of(side, pokemon)
            && self.sides[side].slots[slot].volatiles.bide.duration() > 0
        {
            self.sides[side].slots[slot]
                .volatiles
                .bide
                .record(damage, pokemon_code(source.0, source.1));
        }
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
    ///   notes `abilityState.gluttony` for the pinch berries) and every active Damp holder's
    ///   onAnyDamage (0, which only stops Aftermath) change nothing here.
    /// - Endure (-10): a move leaves its Pokémon at least 1 HP; so do False Swipe's own (-20),
    ///   Sturdy (-30) from full HP, and Focus Sash (-40, item: used up) from full HP, each
    ///   only if the damage would still knock it out.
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
            IceFace,
            RockHead,
            MagicGuard,
            None,
            Gluttony,
            Endure,
            FalseSwipe,
            Sturdy,
            FocusSash,
            SashVolatile,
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
            Ability::IceFace => Some((1, OnDamage::IceFace)),
            Ability::RockHead => Some((0, OnDamage::RockHead)),
            Ability::MagicGuard => Some((0, OnDamage::MagicGuard)),
            Ability::Heatproof => Some((0, OnDamage::None)),
            Ability::Gluttony => Some((0, OnDamage::Gluttony)),
            // (Gen 4's has none: data/mods/gen4/abilities.ts.)
            Ability::Sturdy if self.rules.generation >= 5 => Some((-30, OnDamage::Sturdy)),
            Ability::Berserk | Ability::AngerShell => Some((0, OnDamage::Berserk)),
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
        // The move's own (`onEffect`): False Swipe's (-20).
        if effect == DamageEffect::FalseSwipe {
            handlers.push(self.handler(target, -20, 0, OnDamage::FalseSwipe));
        }
        // Gen 4's `focussash` volatile's (priority 0) in place of the item's.
        let bit = 1 << (side * MAX_TEAM + usize::from(pokemon));
        if self.sash_volatile & bit != 0 {
            handlers.push(self.handler(target, 0, sub_order::CONDITION, OnDamage::SashVolatile));
        }
        match self.held_item(side, pokemon) {
            ItemEffect::FocusSash if self.rules.generation >= 5 => {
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
        let by_move = matches!(
            effect,
            DamageEffect::Move | DamageEffect::FutureMove | DamageEffect::FalseSwipe
        );
        let mut damage = damage;
        for &h in &handlers {
            let mon = self.mon(side, pokemon);
            let (hp, full) = (u32::from(mon.hp), mon.hp == mon.max_hp());
            let survives = match h.effect {
                // Ice Face's: a physical move's damage breaks the ice instead (0).
                OnDamage::IceFace => {
                    if by_move
                        && self.move_physical
                        && self.ice_faced(side, pokemon)
                        && !(self.gen8_dlc1() && self.transformed(side, pokemon))
                    {
                        // gen8dlc1's (data/mods/gen8dlc1/abilities.ts): as its Disguise's.
                        if self.gen8_dlc1() {
                            self.miss_rollout_contact();
                        }
                        self.st_mut(side, pokemon).ability_state = 1;
                        return Some(0);
                    }
                    false
                }
                OnDamage::Disguise => {
                    if by_move
                        && self.disguised(side, pokemon)
                        && !(self.gen8_dlc1() && self.transformed(side, pokemon))
                    {
                        // Gen 7's and gen8dlc1's (data/mods/gen7/abilities.ts,
                        // data/mods/gen8dlc1/abilities.ts): Rollout's and Ice Ball's
                        // `contactHitCount--`.
                        if self.rules.generation <= 7 || self.gen8_dlc1() {
                            self.miss_rollout_contact();
                        }
                        self.st_mut(side, pokemon).ability_state = 1;
                        return Some(0);
                    }
                    false
                }
                // (Gen 3's Struggle recoil, which it lets through, is not dealt as a recoil here:
                // see `recoil_scaled`.)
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
                // Gluttony's notes `abilityState.gluttony` (as its onStart does).
                OnDamage::Gluttony => {
                    if self.ability(side, pokemon) == Ability::Gluttony {
                        self.st_mut(side, pokemon).ability_state = 1;
                    }
                    false
                }
                // Berserk's and Anger Shell's: whether the hit was a single-hit move
                // (checkedBerserk false: Sitrus and Oran wait for its AfterMoveSecondary). In the
                // base game a Sheer Force move from a Sheer Force user does not wait either (its
                // AfterMoveSecondary does not run there).
                OnDamage::Berserk => {
                    if matches!(
                        self.ability(side, pokemon),
                        Ability::Berserk | Ability::AngerShell
                    ) {
                        let sheer_force = !self.champions()
                            && by_move
                            && self.move_sheer_force
                            && self.active_pokemon != 0
                            && {
                                let (s, p) = pokemon_from_code(self.active_pokemon);
                                self.has_ability(s, p, Ability::SheerForce)
                            };
                        let waits = by_move && !self.move_multihit && !sheer_force;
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
                        let max_hp = u32::from(self.base_max_hp(side, pokemon));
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
                // (Gens 2-4's ignores a future move's hit, Showdown 0ac140354: from gen 5 Endure
                // holds against it.)
                OnDamage::Endure => {
                    by_move
                        && damage >= hp
                        && !(effect == DamageEffect::FutureMove && self.rules.generation <= 4)
                }
                OnDamage::FalseSwipe => damage >= hp,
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
                OnDamage::SashVolatile => {
                    let saves = by_move && damage >= hp;
                    if saves {
                        self.sash_activated |= bit;
                    }
                    saves
                }
                // (Gen 2's: 30 in 256, data/mods/gen2/items.ts.)
                OnDamage::FocusBand => {
                    let (n, d) = if self.rules.generation == 2 {
                        (30, 256)
                    } else {
                        (1, 10)
                    };
                    self.item(side, pokemon) == ItemEffect::FocusBand
                        && self.rng.chance(n, d)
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
        self.heal_through(side, pokemon, amount, false)
    }

    /// [`Battle::heal`]; with `z`, Heal Block's onTryHeal lets it through (a heal from Z-Power
    /// or a Z-Move).
    pub(super) fn heal_through(&mut self, side: usize, pokemon: u8, amount: u32, z: bool) -> bool {
        let amount = if amount > 0 && amount <= 1 { 1 } else { amount };
        if self.mon(side, pokemon).revived_in_place() {
            return false;
        }
        // Heal Block's onTryHeal. Gen 4's (data/mods/gen4/moves.ts) stops only drain, Leech
        // Seed and Wish (heal_from, heal_wish).
        if !z
            && self.rules.generation >= 5
            && self.st(side, pokemon).volatiles.locks.heal_block() > 0
        {
            return false;
        }
        let mon = self.mon_mut(side, pokemon);
        if amount == 0 || mon.hp == 0 || mon.hp >= mon.max_hp() {
            return false;
        }
        mon.hp = (u32::from(mon.hp) + amount).min(u32::from(mon.max_hp())) as u16;
        true
    }

    /// [`Battle::heal`] by Wish's slot condition: Heal Block stops it in every gen.
    pub(super) fn heal_wish(&mut self, side: usize, pokemon: u8, amount: u32) -> bool {
        if self.st(side, pokemon).volatiles.locks.heal_block() > 0 {
            return false;
        }
        self.heal(side, pokemon, amount)
    }

    /// [`Battle::heal`] by a move's own effect: Heal Block's onTryHeal lets a Z-Move's heal
    /// through (`isZ`).
    pub(super) fn heal_by_move(
        &mut self,
        side: usize,
        pokemon: u8,
        amount: u32,
        data: &MoveData,
    ) -> bool {
        self.heal_through(side, pokemon, amount, data.is_z)
    }

    /// [`Battle::heal`] of HP taken from `source` (a draining move's, Leech Seed's, Strength
    /// Sap's), through TryHeal: Big Root's (priority 1) chains its modifier, applied when the
    /// event ends; then Heal Block's on the healer and Liquid Ooze's on `source` (priority 0,
    /// gathered even while suppressed) run by their holders' speed. Liquid Ooze deals the healer
    /// the amount (without Big Root's modifier) instead and stops the heal; before gen 7 it
    /// knocks out at once (see [`Battle::instafaint`]).
    pub(super) fn heal_from(
        &mut self,
        (side, pokemon): (usize, u8),
        amount: u32,
        source: (usize, u8),
    ) -> bool {
        self.heal_from_by((side, pokemon), amount, source, false)
    }

    /// [`Battle::heal_from`] by a Z-Move (`z`: Z-Strength Sap): Heal Block's onTryHeal lets a
    /// Z-Move's heal through (`effect.isZ`), though its handler is still sorted.
    pub(super) fn heal_from_by(
        &mut self,
        (side, pokemon): (usize, u8),
        amount: u32,
        source: (usize, u8),
        z: bool,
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
        // Gen 4's Liquid Ooze lets Dream Eater's heal through (data/mods/gen4/abilities.ts),
        // and its Big Root returns its amount at once (Liquid Ooze deals that).
        let gen4 = self.rules.generation <= 4;
        let dream_eater = gen4
            && self
                .active_move
                .is_some_and(|m| self.dex().move_data(m).id == "dreameater");
        let amount = if gen4 {
            self.big_root(side, pokemon, amount)
        } else {
            amount
        };
        for &h in &handlers {
            if !h.effect {
                if z {
                    continue;
                }
                return false;
            }
            if self.ability(source.0, source.1) == Ability::LiquidOoze && !dream_eater {
                // Gens 4-6 (data/mods/gen4 and gen6/abilities.ts) with `instafaint`.
                if self.deal_damage(side, pokemon, amount) > 0 {
                    self.instafaint(side, pokemon);
                }
                return false;
            }
        }
        let amount = if gen4 {
            amount
        } else {
            self.big_root(side, pokemon, amount)
        };
        self.heal_through(side, pokemon, amount, z)
    }

    /// Big Root's onTryHeal (priority 1, before Heal Block's): 5324/4096 of a heal from a
    /// draining move, Leech Seed, Ingrain, Aqua Ring or Strength Sap.
    pub(super) fn big_root(&self, side: usize, pokemon: u8, amount: u32) -> u32 {
        if self.item(side, pokemon) != ItemEffect::BigRoot {
            return amount;
        }
        // Gen 4's: Math.floor(damage * 1.3) (data/mods/gen4/items.ts).
        if self.rules.generation <= 4 {
            return (f64::from(amount) * 1.3) as u32;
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
    /// A future move's delayed hit (Future Sight, Doom Desire): a move's hit that gens 2-4's
    /// Endure lets through (`!effect.flags['futuremove']`, data/mods/gen4/moves.ts).
    FutureMove,
    /// False Swipe's hit, whose own onDamage (priority -20) leaves the target 1 HP.
    FalseSwipe,
    /// A move's recoil (`recoil`).
    Recoil,
    /// Anything else: weather, a status, an item, a move's other self-damage.
    Other,
    /// Aftermath's, which Damp stops.
    Aftermath,
    /// Poison's or bad poison's, which Poison Heal turns into healing.
    Poison,
}

impl Battle {
    /// Gen 7's and gen8dlc1's Disguise (and gen8dlc1's Ice Face): the Rollout or Ice Ball that
    /// hit it takes one off its `contactHitCount`.
    fn miss_rollout_contact(&mut self) {
        if self.move_rollout && self.active_pokemon != 0 {
            let (s, p) = pokemon_from_code(self.active_pokemon);
            self.st_mut(s, p).volatiles.repeats.miss_rollout_contact();
        }
    }
}

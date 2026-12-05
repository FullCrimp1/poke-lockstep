//! Hitting targets: `trySpreadMoveHit`, accuracy, and after-hit effects.

use super::*;

impl Battle {
    /// The `AfterHit` (and `AfterSubDamage`) handlers of moves: Ice Spinner ends the terrain;
    /// Rapid Spin and Mortal Spin free the user of Leech Seed, the hazards on its side and
    /// binding; Ceaseless Edge and Stone Axe set Spikes and Stealth Rock on the foes' side.
    pub(super) fn after_hit(&mut self, side: usize, user: u8, data: &MoveData) {
        // With Sheer Force (`move.hasSheerForce`) Rapid Spin, Mortal Spin, Ceaseless Edge and
        // Stone Axe do nothing more.
        if matches!(data.script, Script::RapidSpin | Script::HazardHit)
            && self.sheer_force(side, user, data)
        {
            return;
        }
        match data.script {
            Script::IceSpinner => self.clear_terrain(),
            Script::RapidSpin => {
                let volatiles = &mut self.st_mut(side, user).volatiles;
                volatiles.lingering.set_leech_seed(0);
                self.sides[side].hazards.clear();
                self.st_mut(side, user).volatiles.traps.set_bind(0, 0);
            }
            Script::HazardHit => {
                let hazard = if data.id == "ceaselessedge" {
                    Hazard::Spikes
                } else {
                    Hazard::StealthRock
                };
                self.sides[1 - side].hazards.add(hazard);
            }
            _ => {}
        }
    }

    /// The item moves' onAfterHit: Knock Off knocks off the target's item (even a fainted
    /// target's); Thief and Covet take it for an itemless user that has not used a Gem this turn
    /// (if the user cannot hold it, the target keeps it).
    pub(super) fn item_after_hit(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        (s, p): (usize, u8),
    ) {
        match data.script {
            Script::KnockOff => {
                self.take_item((s, p), (s, p), true);
            }
            Script::Steal => {
                if self.mon(side, user).item().is_some()
                    || self.st(side, user).volatiles.one_turn.has(OneTurn::GEM)
                {
                    return;
                }
                // The target loses it (TakeItem) even if the user then cannot hold it (the item's
                // TakeItem for the user: a Mega Stone of its species; or setItem fails).
                let Some(item) = self.take_item((s, p), (side, user), false) else {
                    return;
                };
                if self.item_stays_with(item, (side, user)) || !self.give_item(side, user, item) {
                    self.mon_mut(s, p).set_item(Some(item));
                }
            }
            _ => {}
        }
    }

    /// A target's ability's onDamagingHit (see the DamagingHit handlers in `spread_move_hit`).
    /// Illusion's ends the disguise; Toxic Debris lays Toxic Spikes on the attacker's side
    /// (its foes' if an ally hit it) for a physical hit, up to two layers; Thermal Exchange
    /// (breakable) raises Attack for a Fire move; Justified raises Attack for a Dark move,
    /// Rattled Speed for a Dark, Bug or Ghost move, Stamina Defense for any; Weak Armor lowers
    /// Defense and raises Speed by 2 for a physical move (the holder's own change).
    fn damaging_hit_ability(
        &mut self,
        (s, p): (usize, u8),
        attacker: (usize, u8),
        used: MoveUse,
        contact: bool,
    ) {
        let (move_type, physical) = (used.move_type, used.physical);
        // Typeless means Struggle.
        let struggle = move_type.is_none();
        let futuremove = used.data.flags.has("futuremove");
        let raise = |stat: usize, by: i8| {
            let mut boosts = [0; 7];
            boosts[stat] = by;
            boosts
        };
        match self.ability(s, p) {
            Ability::Illusion => {
                self.st_mut(s, p).volatiles.assorted.set_illusion(false);
            }
            Ability::ToxicDebris if physical => {
                let hazard_side = if s == attacker.0 { 1 - s } else { attacker.0 };
                self.sides[hazard_side].hazards.add(Hazard::ToxicSpikes);
            }
            Ability::ThermalExchange
                if move_type == Some(Type::Fire)
                    && self.breakable_ability(s, p) == Ability::ThermalExchange =>
            {
                self.boost((s, p), &raise(0, 1), attacker);
            }
            Ability::Justified if move_type == Some(Type::Dark) => {
                self.boost((s, p), &raise(0, 1), attacker);
            }
            Ability::Rattled if matches!(move_type, Some(Type::Dark | Type::Bug | Type::Ghost)) => {
                self.boost((s, p), &raise(4, 1), attacker);
            }
            Ability::Stamina => {
                self.boost((s, p), &raise(1, 1), attacker);
            }
            // Water Compaction (Heatran-Mega's): +2 Defense for a Water move.
            Ability::WaterCompaction if move_type == Some(Type::Water) => {
                self.boost((s, p), &raise(1, 2), attacker);
            }
            Ability::WeakArmor if physical => {
                let mut boosts = [0; 7];
                boosts[1] = -1;
                boosts[4] = 2;
                self.boost((s, p), &boosts, (s, p));
            }
            // Static, Flame Body, Poison Point: a contact move gives the attacker a status 3
            // times in 10 (drawn whatever its status).
            Ability::Static | Ability::FlameBody | Ability::PoisonPoint
                if contact && self.rng.chance(3, 10) =>
            {
                let status = match self.ability(s, p) {
                    Ability::Static => Status::Paralysis,
                    Ability::FlameBody => Status::Burn,
                    _ => Status::Poison,
                };
                self.try_set_status(attacker, status, (s, p));
            }
            // Effect Spore: a contact move, against an attacker not immune to powder, draws
            // 0-99: sleep under 11, paralysis under 21, poison under 30.
            Ability::EffectSpore if contact && self.powder_affects(attacker) => {
                let status = match self.rng.interval(100, &[11, 21, 30]) {
                    0 => Some(Status::Sleep),
                    1 => Some(Status::Paralysis),
                    2 => Some(Status::Poison),
                    _ => None,
                };
                if let Some(status) = status {
                    self.try_set_status(attacker, status, (s, p));
                }
            }
            // Gooey: a contact move lowers the attacker's Speed.
            Ability::Gooey if contact => {
                let mut boosts = [0; 7];
                boosts[4] = -1;
                self.boost(attacker, &boosts, (s, p));
            }
            // Cute Charm: a contact move infatuates the attacker 3 times in 10.
            Ability::CuteCharm if contact && self.rng.chance(3, 10) => {
                self.add_volatile_from(attacker, "attract", (s, p), "cutecharm");
            }
            // Cursed Body: unless the attacker is already disabled, any move but a future move or
            // Struggle disables it 3 times in 10.
            Ability::CursedBody
                if self.st(attacker.0, attacker.1).volatiles.locks.disable() == 0
                    && !struggle
                    && !futuremove
                    && self.rng.chance(3, 10) =>
            {
                self.add_volatile_from(attacker, "disable", (s, p), "cursedbody");
            }
            // Seed Sower and Sand Spit: Grassy Terrain or sandstorm, set by the holder.
            Ability::SeedSower => self.set_terrain(Terrain::Grassy, (s, p)),
            Ability::SandSpit => self.set_weather(Weather::Sand, (s, p)),
            // Mummy: a contact move gives the attacker (with HP) Mummy, unless its ability cannot
            // be suppressed or is Mummy already.
            Ability::Mummy
                if contact
                    && self.mon(attacker.0, attacker.1).hp > 0
                    && !matches!(self.st(attacker.0, attacker.1).ability, Ability::Mummy)
                    && !ability_flag(self.st(attacker.0, attacker.1).ability, "cantsuppress") =>
            {
                self.set_ability(attacker, Ability::Mummy);
            }
            // Wandering Spirit: a contact move swaps the abilities (skillSwap, the attacker as
            // its source).
            Ability::WanderingSpirit if contact => {
                self.skill_swap(attacker, (s, p));
            }
            // Spicy Spray: the attacker is burned.
            Ability::SpicySpray => {
                self.try_set_status(attacker, Status::Burn, (s, p));
            }
            _ => {}
        }
    }

    /// `Battle.skillSwap` (Skill Swap, Wandering Spirit): fails if either has fainted or has a
    /// `failskillswap` ability. Both abilities End, they swap, new ability states (the
    /// source's first), then the target's new one Starts before the source's.
    pub(super) fn skill_swap(&mut self, source: (usize, u8), target: (usize, u8)) -> bool {
        let (own, theirs) = (
            self.st(source.0, source.1).ability,
            self.st(target.0, target.1).ability,
        );
        if self.mon(source.0, source.1).fainted()
            || self.mon(target.0, target.1).fainted()
            || ability_flag(own, "failskillswap")
            || ability_flag(theirs, "failskillswap")
        {
            return false;
        }
        self.ability_end(source.0, source.1);
        self.ability_end(target.0, target.1);
        self.st_mut(source.0, source.1).ability = theirs;
        self.st_mut(target.0, target.1).ability = own;
        self.renew_ability_state(source.0, source.1);
        self.renew_ability_state(target.0, target.1);
        self.ability_start_any_hp(target.0, target.1);
        self.ability_start_any_hp(source.0, source.1);
        true
    }

    /// lockedmove's end: unless more than one turn of rampage was left (`trueDuration`), the
    /// Pokémon becomes confused from fatigue.
    pub(super) fn end_locked_move(&mut self, side: usize, pokemon: u8) {
        let rampage = &mut self.st_mut(side, pokemon).volatiles.rampage;
        let left = rampage.true_duration();
        rampage.end_locked();
        if left <= 1 {
            self.add_volatile_from((side, pokemon), "confusion", (side, pokemon), "lockedmove");
        }
    }

    /// `applyRecoilDamage` after `dealt` HP of damage: Struggle's recoil (Math.round(baseMaxhp
    /// / 4), at least 1, as direct damage), Steel Beam's cost (Math.round(maxhp / 2)), or a
    /// recoil move's share of the damage.
    pub(super) fn recoil(&mut self, side: usize, user: u8, data: &MoveData, dealt: u32) {
        self.recoil_scaled(side, user, data, dealt, 1);
    }

    /// [`Battle::recoil`] for damage dealt in `1 / scale` points (a Substitute's half points).
    pub(super) fn recoil_scaled(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        dealt: u32,
        scale: u32,
    ) {
        let max_hp = u32::from(self.mon(side, user).max_hp());
        let before = u32::from(self.mon(side, user).hp);
        if data.id == "struggle" {
            self.direct_damage(side, user, round_fraction(max_hp, 1, 4).max(1));
        } else if data.script == Script::SteelBeam {
            self.deal_damage(side, user, round_fraction(max_hp, 1, 2).max(1));
        } else if let Some((n, d)) = data.effects.recoil {
            // Through the Damage event as `recoil` (Rock Head stops it).
            self.deal_recoil(side, user, round_fraction(dealt, n, d * scale).max(1));
        } else {
            return;
        }
        self.emergency_exit_if_crossed((side, user), before);
    }

    /// `spreadMoveHit` for one hit of a move: damage, then `runMoveEffects`, self-drops,
    /// secondaries and `DamagingHit`. Returns the targets still affected, the HP each lost to the
    /// hit (`None` if it was not damaged), and the total damage dealt.
    pub(super) fn spread_move_hit(
        &mut self,
        used: MoveUse,
        targets: &[(usize, u8)],
        hit_number: u8,
    ) -> HitResult {
        let MoveUse {
            side,
            user,
            data,
            move_type,
            ..
        } = used;
        let effects = &data.effects;
        // Uproar's onTryHit: every Pokémon on the field wakes up.
        if data.script == Script::Uproar {
            for s in 0..2 {
                for slot in 0..self.active_per_side() {
                    if let Some(p) = self.sides[s].active[slot]
                        && self.mon(s, p).status == Status::Sleep
                    {
                        self.clear_status(s, p);
                    }
                }
            }
        }
        // Role Play's, Entrainment's, Simple Beam's, Worry Seed's and Gastro Acid's onTryHit:
        // Role Play and Entrainment fail between Pokémon with the same ability (Entrainment also
        // on its user), Role Play to copy a `failroleplay` ability or replace a `cantsuppress`
        // one, Entrainment to pass on a `noentrain` one, Simple Beam on a Pokémon that already
        // has Simple; Entrainment, Simple Beam, Worry Seed and Gastro Acid on a `cantsuppress`
        // ability (Disguise).
        if matches!(data.script, Script::AbilityChange | Script::GastroAcid) {
            let (s, p) = targets[0];
            let (own, theirs) = (self.st(side, user).ability, self.st(s, p).ability);
            let fails = match data.id.as_str() {
                "roleplay" => {
                    own == theirs
                        || ability_flag(theirs, "failroleplay")
                        || ability_flag(own, "cantsuppress")
                }
                "entrainment" => {
                    (s, p) == (side, user)
                        || own == theirs
                        || ability_flag(theirs, "cantsuppress")
                        || ability_flag(own, "noentrain")
                }
                "simplebeam" => theirs == Ability::Simple || ability_flag(theirs, "cantsuppress"),
                "worryseed" | "gastroacid" => ability_flag(theirs, "cantsuppress"),
                _ => false,
            };
            if fails {
                return HitResult::default();
            }
        }
        // The move's own TryHit: Helping Hand fails unless its target will still move this turn
        // or has just switched in.
        if data.script == Script::HelpingHand {
            let (s, p) = targets[0];
            if !self.newly_switched(s, p) && !self.will_move(s, p) {
                return HitResult::default();
            }
        }
        // Disable's onTryHit: fails on a target with no last move, or Struggle (before
        // TryAddVolatile).
        if data.id == "disable" {
            let (s, p) = targets[0];
            let last = self.st(s, p).volatiles.locks.last_move();
            if last.is_none_or(|slot| slot == STRUGGLE) {
                return HitResult::default();
            }
        }
        // Healing Wish's onTryHit: fails without a Pokémon to switch in; Revival Blessing's
        // without a fainted teammate.
        if data.script == Script::HealingWish && self.bench(side).is_empty()
            || data.script == Script::RevivalBlessing
                && !self.sides[side]
                    .in_battle()
                    .any(|p| self.mon(side, p).fainted())
        {
            return HitResult::default();
        }
        // Substitute's onTryHit: fails with one already up, or at a quarter of max HP or less.
        // Shed Tail's: with no one to switch in, with a Substitute up, or at half of max HP
        // (rounded up) or less.
        if matches!(data.script, Script::Substitute | Script::ShedTail) {
            let mon = self.mon(side, user);
            let (hp, max_hp) = (u32::from(mon.hp), u32::from(mon.max_hp()));
            let failed = self.st(side, user).volatiles.substitute > 0
                || if data.script == Script::Substitute {
                    4 * hp <= max_hp || max_hp == 1
                } else {
                    self.bench(side).is_empty()
                        || self.st(side, user).volatiles.lingering.commanded() != 0
                        || hp <= max_hp.div_ceil(2)
                };
            if failed {
                return HitResult::default();
            }
        }
        // Lock-On's onTryHit: fails while the user is already locked on. Electrify's: fails on
        // a target that will not move this turn, unless it has just come in.
        if data.script == Script::LockOn && self.st(side, user).volatiles.assorted.lock_on().0 > 0
            || data.script == Script::Electrify
                && !self.will_move(targets[0].0, targets[0].1)
                && !self.newly_switched(targets[0].0, targets[0].1)
        {
            return HitResult::default();
        }
        // Yawn's onTryHit: fails on a target that already has a status (or cannot sleep).
        if data.script == Script::Yawn {
            let (s, p) = targets[0];
            let types = self.types(s, p);
            if self.mon(s, p).status != Status::None
                || Dex::get().type_chart.immune_to_effect("slp", &types)
            {
                return HitResult::default();
            }
            self.immunity_event((s, p));
        }
        // Curse's onTryHit: a Ghost type's Curse (by its type now: Protean or Libero may have
        // just made it one) fails on a target already cursed.
        if data.script == Script::Curse
            && self.types(side, user).contains(&Type::Ghost)
            && self
                .st(targets[0].0, targets[0].1)
                .volatiles
                .lingering
                .curse()
        {
            return HitResult::default();
        }
        // Clangorous Soul's onTryHit: the boosts come first, and the move fails if none rose.
        if data.script == Script::ClangorousSoul {
            let boosts = data.effects.boosts.expect("Clangorous Soul raises stats");
            if !self
                .boost((side, user), &boosts, (side, user))
                .unwrap_or(false)
            {
                return HitResult::default();
            }
        }
        // The move's own TryHit: Brick Break, Psychic Fangs and Raging Bull remove the target
        // side's screens before hitting.
        if matches!(data.script, Script::BreakScreens | Script::RagingBull) {
            let s = &mut self.sides[targets[0].0];
            s.reflect = 0;
            s.light_screen = 0;
            s.aurora_veil = 0;
        }
        // spreadMoveHit, primary: damage, then effects, self-drops and secondaries.
        // Fixed-damage and one-hit KO moves have no base power but still deal damage.
        let damaging = data.category != Category::Status;
        // TryPrimaryHit: a Substitute takes the hit for its holder (unless the user is the
        // target or the move has `bypasssub`), in target order before any other target's damage:
        // the damage (at most its HP) goes to it, with the user's recoil and drain (rounded up)
        // at once. The target is then left alone, though the move counts as hitting it. A move
        // that would deal no damage fails against it.
        // TryPrimaryHit: first the Gem's onSourceTryPrimaryHit (priority 0, before
        // Substitute's): a damaging Normal move at a target other than the user uses it up and
        // gives the user `gem`.
        if self.item(side, user) == ItemEffect::NormalGem
            && damaging
            && move_type == Some(Type::Normal)
            && targets.iter().any(|&t| t != (side, user))
        {
            self.use_item(side, user);
            // useItem's AfterUseItem (Unburden's volatile) comes before `gem`.
            self.reconcile_volatile_order();
            // addVolatile('gem'): its Immunity and TryAddVolatile events, whose sorts can draw
            // (nothing stops it).
            self.immunity_event((side, user));
            self.try_add_volatile_abilities((side, user), "gem");
            self.st_mut(side, user)
                .volatiles
                .one_turn
                .insert(OneTurn::GEM);
        }
        let mut behind_sub = [false; 2 * MAX_ACTIVE];
        let mut sub_blocked = [false; 2 * MAX_ACTIVE];
        if !self.bypasses_sub(side, user, data) {
            for (i, &t) in targets.iter().enumerate() {
                let sub = self.st(t.0, t.1).volatiles.substitute;
                if t == (side, user) || sub == 0 {
                    continue;
                }
                // Pollen Puff's onTryHit makes it infiltrate when aimed at an ally.
                if data.script == Script::PollenPuff && t.0 == side {
                    continue;
                }
                if !damaging {
                    sub_blocked[i] = true;
                    continue;
                }
                // In half points: Metal Burst's damageCallback returns 1.5 times the damage
                // taken, unrounded.
                let halves = if data.script == Script::MetalBurst {
                    let taken = self.st(side, user).last_foe_hit().map_or(0, |h| h.damage());
                    if taken > 0 { 3 * u32::from(taken) } else { 2 }
                } else {
                    2 * self.get_damage(used, t, hit_number)
                };
                let halves = halves.min(u32::from(sub));
                self.st_mut(t.0, t.1).volatiles.substitute = sub - halves as u16;
                // AfterSubDamage: Air Balloon pops for a move's hit on the Substitute.
                self.pop_air_balloon(t.0, t.1);
                if halves > 0 {
                    self.recoil_scaled(side, user, data, halves, 2);
                }
                if let Some((n, d)) = effects.drain {
                    self.heal_from((side, user), (halves * n).div_ceil(2 * d), t);
                }
                // The move's AfterSubDamage: Steel Roller's ends the terrain; the others act if
                // the user still stands.
                if data.script == Script::SteelRoller {
                    self.clear_terrain();
                }
                if self.mon(side, user).hp > 0 {
                    self.after_hit(side, user, data);
                }
                behind_sub[i] = true;
            }
        }
        // Pollen Puff's onTryHit sets its base power to 0 against an ally, so getDamage returns
        // before its rolls. getSpreadDamage makes each target not behind a Substitute the
        // `activeTarget` in turn (a Substitute's damage above kept the one before).
        let mut damages = PerTarget::<Option<u32>>::default();
        for (i, &t) in targets.iter().enumerate() {
            if !behind_sub[i] && !sub_blocked[i] {
                self.active_target = pokemon_code(t.0, t.1);
            }
            let heals = data.script == Script::PollenPuff && t.0 == side;
            damages.push(
                (damaging && !heals && !behind_sub[i] && !sub_blocked[i])
                    .then(|| self.get_damage(used, t, hit_number)),
            );
        }
        let mut total = 0;
        let mut lost = [None; 2 * MAX_ACTIVE];
        let mut hit_hp = [false; 2 * MAX_ACTIVE];
        for (i, ((&(s, p), &damage), lost)) in
            targets.iter().zip(&damages).zip(&mut lost).enumerate()
        {
            let Some(damage) = damage else { continue };
            *lost = Some(0);
            if self.mon(s, p).hp == 0 {
                continue;
            }
            hit_hp[i] = true;
            let future = data.flags.has("futuremove");
            let dealt = self.move_damage(s, p, damage, Some((side, user)), future);
            *lost = Some(dealt);
            total += dealt;
            if dealt > 0
                && let Some((n, d)) = effects.drain
            {
                self.heal_from((side, user), round_fraction(dealt, n, d), (s, p));
            }
        }
        // openVGCengine's history: the first target, in order, the hit damaged (or its
        // Substitute).
        if let Some(i) = (0..targets.len()).find(|&i| behind_sub[i] || hit_hp[i]) {
            self.ovgc_hit(targets[i]);
        }

        // runMoveEffects: a status move keeps a target only if it did something to it.
        let mut kept = PerTarget::default();
        let mut parting_shot_dropped = false;
        let mut kept_lost = PerTarget::default();
        // The targets a Substitute shielded, in `kept` order: no effect reaches them.
        let mut kept_sub = PerTarget::default();
        // The targets an onHit's NOT_FAIL left (also shielded): they do not even roll for
        // secondaries.
        let mut kept_not_fail = PerTarget::default();
        for (i, (&(s, p), &lost)) in targets.iter().zip(&lost).enumerate() {
            if sub_blocked[i] {
                continue;
            }
            // A hit on a Substitute counts as hitting its holder, but gotAttacked records it
            // with no damage value (`true`), so Rage Fist, Metal Burst and Comeuppance ignore it.
            if behind_sub[i] {
                kept.push((s, p));
                kept_lost.push(None);
                kept_sub.push(true);
                kept_not_fail.push(false);
                continue;
            }
            let mut did = None;
            // An onHit that returned NOT_FAIL (a failed heal): the hit still counts (its damage
            // becomes 0), but nothing more reaches the target (secondaries, AfterHit).
            let mut not_fail = false;
            if let Some(boosts) = &effects.boosts
                && !self.mon(s, p).fainted()
                && data.script != Script::ClangorousSoul
            {
                // Growth's onModifyMove: +2 to both stats in sun.
                let sunny_growth;
                let boosts = if data.script == Script::Growth && self.move_weather() == Weather::Sun
                {
                    sunny_growth = boosts.map(|b| 2 * b);
                    &sunny_growth
                } else {
                    boosts
                };
                did = Some(self.boost((s, p), boosts, (side, user)).unwrap_or(true));
            }
            // onHit: Pollen Puff heals an ally by floor(maxhp / 2), Heal Pulse any target by
            // ceil(maxhp / 2) (3/4, modified, from a user with Mega Launcher). A failed heal
            // returns NOT_FAIL.
            if matches!(data.script, Script::PollenPuff | Script::HealPulse)
                && !self.mon(s, p).fainted()
            {
                let max_hp = u32::from(self.mon(s, p).max_hp());
                if data.script == Script::HealPulse {
                    let amount = if self.has_ability(side, user, Ability::MegaLauncher) {
                        calc::modify(max_hp, 3072)
                    } else {
                        max_hp.div_ceil(2)
                    };
                    not_fail = !self.heal(s, p, amount);
                    did = Some(true);
                } else if s == side {
                    not_fail = !self.heal(s, p, max_hp / 2);
                }
            }
            // Ally Switch's onHit (a failure returns NOT_FAIL).
            if data.script == Script::AllySwitch {
                self.ally_switch(side, user);
                did = Some(true);
            }
            // After You's and Quash's onHit: fail in singles or if the target has no move left
            // this turn. After You makes the target's move next (prioritizeAction, order 3);
            // Quash makes it order 201, after every move, once the queue is sorted again.
            if matches!(data.script, Script::AfterYou | Script::Quash) {
                if self.active_per_side() == 1 {
                    continue;
                }
                let Some(index) = self.queued_move_index(s, p) else {
                    continue;
                };
                if data.script == Script::AfterYou {
                    let mut action = self.queue.remove(index);
                    action.order = 3;
                    action.set(Action::AFTER_ROUND, false);
                    self.queue.insert(0, action);
                } else {
                    let mut action = self.queue.get(index);
                    action.order = 201;
                    self.queue.set(index, action);
                }
                did = Some(true);
            }
            // Instruct's onHit: the target uses its last move again next, at the same target
            // location, unless that move cannot be instructed or is out of PP, or the target is
            // focusing (Focus Punch) or heating up (Beak Blast).
            if data.script == Script::Instruct {
                let one_turn = self.st(s, p).volatiles.one_turn;
                if one_turn.has(OneTurn::FOCUS_PUNCH) || one_turn.has(OneTurn::BEAK_BLAST) {
                    continue;
                }
                let locks = self.st(s, p).volatiles.locks;
                // A last move the target does not know (one a calling move used) is instructed
                // all the same: it goes as far as deductPP, after BeforeMove.
                let Some(slot) = locks.last_move().filter(|&slot| {
                    slot < STRUGGLE || (slot == CALLED && self.st(s, p).called_move.is_some())
                }) else {
                    continue;
                };
                let last = self.move_data(s, p, slot);
                if ["failinstruct", "charge", "recharge"]
                    .iter()
                    .any(|f| last.flags.has(f))
                    || (slot < STRUGGLE && self.pp_of(s, p, slot) == 0)
                {
                    continue;
                }
                let instructed = Action {
                    kind: ActionKind::Move,
                    side: s as u8,
                    pokemon: p,
                    move_slot: slot,
                    target: locks.last_move_target(),
                    ..Action::default()
                };
                // resolveAction puts a move's priority-charge action (Focus Punch, Beak Blast,
                // Chilly Reception) or before-turn action (Counter, Mirror Coat) first, resolved
                // first, and Instruct prioritizes only that first action: the move itself is
                // never used.
                let first = match last.script {
                    Script::FocusPunch | Script::BeakBlast | Script::ChillyReception => {
                        Some(Action {
                            kind: ActionKind::PriorityChargeMove,
                            target: 0,
                            ..instructed
                        })
                    }
                    Script::Counter => Some(Action {
                        kind: ActionKind::BeforeTurnMove,
                        ..instructed
                    }),
                    _ => None,
                };
                let mut action = match first {
                    Some(first) => {
                        let first = self.resolve(first);
                        self.resolve(instructed);
                        first
                    }
                    None => self.resolve(instructed),
                };
                action.order = 3;
                self.queue.insert(0, action);
                did = Some(true);
            }
            // Belly Drum's onHit: fails at half HP or less or at +6 Attack; otherwise half the max
            // HP (direct damage) for +12 Attack. Clangorous Soul's: a third of the max HP.
            if data.script == Script::BellyDrum {
                let (mon, attack) = (self.mon(s, p), self.st(s, p).boosts[0]);
                let max_hp = u32::from(mon.max_hp());
                if 2 * u32::from(mon.hp) <= max_hp || attack >= 6 || max_hp == 1 {
                    continue;
                }
                self.direct_damage(s, p, (max_hp / 2).max(1));
                let mut boosts = [0; 7];
                boosts[0] = 12;
                self.boost((s, p), &boosts, (side, user));
                did = Some(true);
            }
            if data.script == Script::ClangorousSoul {
                let max_hp = u32::from(self.mon(s, p).max_hp());
                self.direct_damage(s, p, (max_hp * 33 / 100).max(1));
            }
            // Rest's onHit: setStatus replaces any other status, unless Electric or Misty Terrain
            // keeps the grounded user awake. slp's onStart draws a sleep length (Champions) that
            // Rest then fixes at 3 (2 turns asleep). The full heal comes after.
            if data.script == Script::Rest {
                // The SetStatus event (see set_status_event).
                if !self.set_status_event((s, p), Status::Sleep, (side, user)) {
                    continue;
                }
                self.rng.sample(3);
                let mon = self.mon_mut(s, p);
                mon.status = Status::Sleep;
                mon.status_time = 3;
                mon.status_start = 3;
                mon.set_toxic_stage(0);
                let max_hp = u32::from(mon.max_hp());
                // AfterSetStatus comes before the heal: a Lum Berry wakes the user at once.
                self.after_set_status((s, p), Status::Sleep, (side, user), false);
                self.heal(s, p, max_hp);
                did = Some(true);
            }
            // addSlotCondition on the user's position, which fails if the condition is already
            // there. Wish remembers the user's max HP and the turn.
            if matches!(
                data.script,
                Script::Wish | Script::HealingWish | Script::RevivalBlessing
            ) && let Some(slot) = self.slot_of(s, p)
            {
                let max_hp = self.mon(s, p).max_hp();
                let turn = self.overflowed_turn();
                let c = &mut self.sides[s].slot_conditions[slot];
                let added = match data.script {
                    Script::Wish => {
                        let free = c.wish_max_hp == 0;
                        if free {
                            c.wish_max_hp = max_hp;
                            c.wish_turn = turn;
                        }
                        free
                    }
                    Script::HealingWish => {
                        c.healing_wish_dormant &= c.healing_wish;
                        !std::mem::replace(&mut c.healing_wish, true)
                    }
                    _ => !std::mem::replace(&mut c.revival_blessing, true),
                };
                did = Some(added);
            }
            // Pain Split's onHit: both take the average of their HP, rounded down (sethp, so
            // not damage), the target first. Neither goes above its max HP or below 1.
            if data.script == Script::PainSplit {
                let total = u32::from(self.mon(s, p).hp) + u32::from(self.mon(side, user).hp);
                let average = (total / 2).max(1);
                self.set_hp(s, p, average);
                self.set_hp(side, user, average);
                did = Some(true);
            }
            // Strength Sap's onHit: fails at -6 Attack; otherwise heals the user by the target's
            // Attack (with stages, before the drop), then lowers it. Fails only if neither
            // happened.
            if data.script == Script::StrengthSap {
                let stage = self.st(s, p).boosts[0];
                if stage == -6 {
                    continue;
                }
                let attack = calc::boosted_stat(self.stored_stat(s, p, stat::ATK), stage);
                let mut drop = [0; 7];
                drop[0] = -1;
                let lowered = self.boost((s, p), &drop, (side, user)).unwrap_or(false);
                let healed = self.heal_from((side, user), attack, (s, p));
                if !(lowered || healed) {
                    continue;
                }
                did = Some(true);
            }
            // Curse's onHit (Champions): a Ghost type (now) pays half its max HP (direct damage)
            // to curse the target; any other user changes its own stats, failing if none changed.
            if data.script == Script::Curse {
                if !self.types(side, user).contains(&Type::Ghost) {
                    let boosts = [1, 1, 0, 0, -1, 0, 0];
                    did = Some(
                        self.boost((side, user), &boosts, (side, user))
                            .unwrap_or(false),
                    );
                } else {
                    let max_hp = u32::from(self.mon(side, user).max_hp());
                    self.direct_damage(side, user, (max_hp / 2).max(1));
                    // A Ghost type's Curse at itself (resolved before it became one) goes at a
                    // random foe instead, which it curses afresh.
                    let target = if (s, p) == (side, user) {
                        self.random_target(side, user, MoveTarget::Normal)
                    } else {
                        Some((s, p))
                    };
                    match target {
                        Some((s, p)) => {
                            self.st_mut(s, p).volatiles.lingering.set_curse(false);
                            self.add_volatile((s, p), "curse", (side, user));
                            did = Some(true);
                        }
                        None => did = Some(false),
                    }
                }
            }
            // Baton Pass's onHit: with no one to switch in it fails (NOT_FAIL, then its
            // selfSwitch's false); otherwise the user switches out, passing things on.
            if data.script == Script::BatonPass {
                // (Not from a commanded Dondozo either.)
                let can_switch = !self.bench(side).is_empty()
                    && self.st(side, user).volatiles.lingering.commanded() == 0;
                if can_switch && self.mon(side, user).hp > 0 {
                    let mon = self.mon_mut(side, user);
                    mon.set_switch_flag(true);
                    mon.set_baton_pass_flag(true);
                }
                did = Some(can_switch);
            }
            // Parting Shot's onHit: -1 Attack and Special Attack; the user switches out only if
            // either fell, or the target has Mirror Armor (hasAbility) to send them back.
            if data.script == Script::PartingShot {
                let mut drops = [0; 7];
                drops[0] = -1;
                drops[2] = -1;
                parting_shot_dropped = self.boost((s, p), &drops, (side, user)) == Some(true)
                    || self.has_ability(s, p, Ability::MirrorArmor);
            }
            // Psych Up's onHit: the user copies the target's stages, and its critical-hit
            // volatiles in place of its own: it removes its own, then adds the target's (Dragon
            // Cheer first), so a kept one moves to the end of the order.
            if data.script == Script::PsychUp {
                self.copy_boosts_and_crit_volatiles((side, user), (s, p));
                did = Some(true);
            }
            // Lock-On's onHit: the user locks on to the target for this turn and the next.
            if data.script == Script::LockOn {
                let code = pokemon_code(s, p);
                self.st_mut(side, user)
                    .volatiles
                    .assorted
                    .set_lock_on(2, code);
                did = Some(true);
            }
            // Swallow's onHit: heals by the layers (1/4, 1/2, all), which then go; a failed heal
            // is NOT_FAIL.
            if data.script == Script::Swallow {
                let layers = self.st(s, p).volatiles.assorted.stockpile().0.max(1);
                let max_hp = u32::from(self.mon(s, p).max_hp());
                let share = [1024, 2048, 4096][usize::from(layers) - 1];
                self.heal(s, p, calc::modify(max_hp, share));
                self.end_stockpile(s, p);
                did = Some(true);
            }
            // Transform's onHit (transformInto): fails on a fainted target, one behind a
            // Substitute, or if either is already transformed. The user takes the target's
            // species (and weight), types, stored stats, moves (5 PP each at most), stat stages,
            // Focus Energy and Dragon Cheer, Rage Fist count and ability. setSpecies leaves the
            // cached speed at the species' Speed with the user's own stat points.
            // Bug Bite's and Pluck's onHit: a user with HP takes the target's berry (takeItem: no
            // lastItem for the target), if it can, and eats it, with no TryEatItem.
            if data.script == Script::ItemNoop
                && self.mon(side, user).hp > 0
                && self.slot_of(s, p).is_some()
                && let Some(item) = self.mon(s, p).item()
                && let ItemEffect::Berry(berry) = Dex::get().item(item).effect
                && self.take_item((s, p), (side, user), false).is_some()
            {
                self.berry_eaten(side, user, berry);
                self.eat_item_event(side, user, item, EatEffect::Stolen);
                self.mon_mut(side, user).set_ate_berry();
            }
            // Fling's onHit for a berry: the target eats it (the user's `fling` throws it away
            // at the next Update).
            if data.script == Script::Fling
                && let Some(item) = self.mon(side, user).item()
                && let ItemEffect::Berry(berry) = Dex::get().item(item).effect
            {
                self.berry_eaten(s, p, berry);
                self.eat_item_event(s, p, item, EatEffect::Own);
                self.mon_mut(s, p).set_ate_berry();
            }
            // Fling's onHit for an herb (its `fling.effect`): Mental Herb cures the target's
            // Attract, Taunt and the rest; White Herb resets its lowered stages.
            if data.script == Script::Fling {
                match self.held_item(side, user) {
                    ItemEffect::MentalHerb => self.cure_mental_herb_conditions(s, p),
                    ItemEffect::WhiteHerb => {
                        for stage in &mut self.st_mut(s, p).boosts {
                            *stage = (*stage).max(0);
                        }
                    }
                    _ => {}
                }
            }
            // Stuff Cheeks' onHit: +2 Defense, then the berry is eaten (eatItem(true)); if the
            // Defense cannot rise it fails and the berry stays.
            if data.script == Script::NeedsItem && data.id == "stuffcheeks" {
                let mut boosts = [0; 7];
                boosts[1] = 2;
                if !self.boost((s, p), &boosts, (side, user)).unwrap_or(false) {
                    continue;
                }
                self.eat_item(s, p, true);
                did = Some(true);
            }
            // Transform's onHit.
            if data.script == Script::Transform && !self.transform_into((side, user), (s, p)) {
                did = Some(false);
            }
            // The ability moves' onHit. Skill Swap swaps the abilities (failing if either Pokémon
            // has fainted or has a `failskillswap` ability); Role Play copies the target's to the user and Entrainment the user's
            // to the target (setAbility fails at 0 HP); Simple Beam gives Simple, Worry Seed
            // Insomnia, which wakes the target.
            if data.script == Script::AbilityChange {
                let own = self.st(side, user).ability;
                let theirs = self.st(s, p).ability;
                match data.id.as_str() {
                    // Skill Swap: both abilities End, then they swap, then the target's new one
                    // Starts before the user's.
                    "skillswap" => {
                        if !self.skill_swap((side, user), (s, p)) {
                            did = Some(false);
                        }
                    }
                    "roleplay" if self.mon(side, user).hp > 0 => {
                        self.set_ability((side, user), theirs)
                    }
                    "entrainment" if self.mon(s, p).hp > 0 => self.set_ability((s, p), own),
                    "simplebeam" if self.mon(s, p).hp > 0 => {
                        self.set_ability((s, p), Ability::Simple)
                    }
                    "worryseed" if self.mon(s, p).hp > 0 => {
                        self.set_ability((s, p), Ability::Insomnia);
                        if self.mon(s, p).status == Status::Sleep {
                            self.clear_status(s, p);
                        }
                    }
                    _ => did = Some(false),
                }
            }
            // Soak's and Magic Powder's onHit: setType, failing on a Pokémon already of only that
            // type.
            if data.script == Script::SetType {
                let new = if data.id == "soak" {
                    Type::Water
                } else {
                    Type::Psychic
                };
                if *self.types(s, p) == [new] {
                    did = Some(false);
                } else {
                    self.set_types(s, p, &[new]);
                }
            }
            // Forest's Curse's and Trick-or-Treat's onHit: addType (replacing any added type),
            // failing on a Pokémon that has the type. Trick-or-Treat's Curse glitch: in doubles, a
            // target in the right position that will use Curse aims it at location -1.
            if data.script == Script::AddType {
                let new = if data.id == "forestscurse" {
                    Type::Grass
                } else {
                    Type::Ghost
                };
                if self.types(s, p).contains(&new) {
                    did = Some(false);
                } else {
                    self.st_mut(s, p).set_added_type(new as u8 + 1);
                    if new == Type::Ghost
                        && self.active_per_side() == 2
                        && self.slot_of(s, p) == Some(1)
                    {
                        let curse = self.queue.iter().position(|a| {
                            a.kind == ActionKind::Move
                                && usize::from(a.side) == s
                                && a.pokemon == p
                                && a.move_slot < STRUGGLE
                                && self.aimed_move_data(&a).id == "curse"
                        });
                        if let Some(index) = curse {
                            let mut action = self.queue.get(index);
                            action.target = -1;
                            self.queue.set(index, action);
                        }
                    }
                }
            }
            // Reflect Type's onHit: the user takes the target's types (without the added one and
            // any `???`; Normal if only an added type is left) and its added type.
            if data.script == Script::ReflectType {
                let base = self.base_types(s, p);
                let added = self.st(s, p).added_type();
                if base.is_empty() && added == 0 {
                    did = Some(false);
                } else {
                    let types: Vec<Type> = if base.is_empty() {
                        vec![Type::Normal]
                    } else {
                        base.to_vec()
                    };
                    self.set_types(side, user, &types);
                    self.st_mut(side, user).set_added_type(added);
                }
            }
            // Conversion's onHit: the type of the user's first move, failing if it has that type
            // already or setType fails.
            if data.script == Script::Conversion {
                let first = self.moves_of(s, p)[0].map(|m| Dex::get().move_data(m).move_type);
                did = Some(first.is_some_and(|t| {
                    !self.types(s, p).contains(&t) && {
                        self.set_types(s, p, &[t]);
                        true
                    }
                }));
            }
            // Conversion 2's onHit: a type the user does not have that resists (or is immune
            // to) the type of the target's last move used, drawn (in `types.names()` order, the
            // alphabetical one); fails without a last move or such a type.
            if data.script == Script::Conversion2 {
                let used = self.st(s, p).last_used_type;
                let attack = (used != 0 && used < ActiveState::TYPELESS)
                    .then(|| Type::ALL[usize::from(used - 1)]);
                let chart = &Dex::get().type_chart;
                let own = self.types(side, user);
                let resisting: Vec<Type> = attack.map_or(Vec::new(), |a| {
                    Type::ALL
                        .into_iter()
                        .filter(|&t| {
                            !own.contains(&t)
                                && (chart.effectiveness(a, &[t]) < 0 || chart.immune(a, &[t]))
                        })
                        .collect()
                });
                did = Some(
                    !resisting.is_empty() && {
                        let t = resisting[self.rng.sample(resisting.len())];
                        self.set_types(side, user, &[t]);
                        true
                    },
                );
            }
            // Doodle's onHit: unless the target's ability cannot be copied (`failroleplay`), the
            // user and its ally (in position order) take it, each that does not have it and
            // whose own can be replaced (setAbility). With none it returns NOT_FAIL.
            if data.script == Script::Doodle {
                let theirs = self.st(s, p).ability;
                let mut success = false;
                if !ability_flag(theirs, "failroleplay") {
                    for ally in self.live_actives(side) {
                        let own = self.st(ally.0, ally.1).ability;
                        if own == theirs
                            || ability_flag(own, "cantsuppress")
                            || ability_flag(theirs, "cantsuppress")
                        {
                            continue;
                        }
                        self.set_ability(ally, theirs);
                        success = true;
                    }
                }
                not_fail = !success;
                did = Some(true);
            }
            // Trick's and Switcheroo's onHit: both items are taken (the target's first); if
            // either stays (a Mega Stone with its species), neither has one, or either item's
            // TakeItem refuses its new holder, both go back where they were (no setItem) and it
            // fails. Otherwise they swap (the target gets its new item first).
            if data.script == Script::ItemSwap {
                let (had_yours, had_mine) = (self.mon(s, p).item(), self.mon(side, user).item());
                let yours = self.take_item((s, p), (side, user), false);
                let mine = self.take_item((side, user), (side, user), false);
                let kept = had_yours.is_some() && yours.is_none()
                    || had_mine.is_some() && mine.is_none()
                    || yours.is_none() && mine.is_none();
                if kept
                    || mine.is_some_and(|item| self.item_stays_with(item, (s, p)))
                    || yours.is_some_and(|item| self.item_stays_with(item, (side, user)))
                {
                    if yours.is_some() {
                        self.mon_mut(s, p).set_item(yours);
                    }
                    if mine.is_some() {
                        self.mon_mut(side, user).set_item(mine);
                    }
                    did = Some(false);
                } else {
                    if let Some(item) = mine {
                        self.give_item(s, p, item);
                    }
                    if let Some(item) = yours {
                        self.give_item(side, user, item);
                    }
                    did = Some(true);
                }
            }
            // Recycle's onHit: an itemless user gets back its `lastItem`; fails otherwise.
            if data.script == Script::Recycle {
                let mon = self.mon(side, user);
                match mon.last_item().filter(|_| mon.item().is_none()) {
                    Some(item) => {
                        self.mon_mut(side, user).set_last_item(None);
                        self.give_item(side, user, item);
                        did = Some(true);
                    }
                    None => did = Some(false),
                }
            }
            // Corrosive Gas's onHit: the target loses its item (without one, only a message).
            if data.script == Script::CorrosiveGas {
                self.take_item((s, p), (side, user), false);
            }
            // Tidy Up's onHit: every active Pokémon's Substitute goes, then the hazards on both
            // sides, then +1 Attack and Speed; fails if nothing happened.
            if data.script == Script::TidyUp {
                let mut removed = false;
                for side in &mut self.sides {
                    for state in &mut side.slots {
                        removed |= std::mem::take(&mut state.volatiles.substitute) > 0;
                    }
                }
                removed |= self.sides[side].hazards.clear();
                removed |= self.sides[1 - side].hazards.clear();
                let mut boosts = [0; 7];
                boosts[0] = 1;
                boosts[4] = 1;
                did = Some(self.boost((s, p), &boosts, (side, user)).unwrap_or(false) || removed);
            }
            // Defog's onHit: -1 evasion for the target (not behind a Substitute, unless the user
            // has Infiltrator); the screens, Safeguard and hazards on its side, and the hazards on
            // the user's side, go, then the terrain. Only the evasion drop and the hazards count
            // as success.
            if data.script == Script::Defog {
                let mut success = false;
                if self.st(s, p).volatiles.substitute == 0
                    || self.infiltrator == pokemon_code(side, user)
                {
                    let mut boosts = [0; 7];
                    boosts[6] = -1;
                    success = self.boost((s, p), &boosts, (side, user)).unwrap_or(false);
                }
                let target_side = &mut self.sides[s];
                target_side.reflect = 0;
                target_side.light_screen = 0;
                target_side.aurora_veil = 0;
                target_side.safeguard = 0;
                success |= target_side.hazards.clear();
                success |= self.sides[side].hazards.clear();
                self.clear_terrain();
                did = Some(success);
            }
            // Clear Smog's onHit: the target's stat stages return to 0.
            if data.script == Script::ClearSmog {
                self.st_mut(s, p).boosts = [0; 7];
            }
            // Power Swap's and Guard Swap's onHit: the user and target swap those stages.
            if data.script == Script::StageSwap {
                let stages = if data.id == "powerswap" {
                    [0, 2]
                } else {
                    [1, 3]
                };
                for i in stages {
                    let theirs = self.st(s, p).boosts[i];
                    let mine = self.st(side, user).boosts[i];
                    self.st_mut(s, p).boosts[i] = mine;
                    self.st_mut(side, user).boosts[i] = theirs;
                }
                did = Some(true);
            }
            // Speed Swap's onHit: the user and target swap their Speed stats.
            if data.script == Script::SpeedSwap {
                let i = stat::SPE - stat::ATK;
                let theirs = self.st(s, p).stats[i];
                let mine = self.st(side, user).stats[i];
                self.st_mut(s, p).stats[i] = mine;
                self.st_mut(side, user).stats[i] = theirs;
                did = Some(true);
            }
            // Power Split's and Guard Split's onHit: both take the average of those stats,
            // rounded down.
            if data.script == Script::StatSplit {
                let stats = if data.id == "powersplit" {
                    [stat::ATK, stat::SPA]
                } else {
                    [stat::DEF, stat::SPD]
                };
                for i in stats.map(|i| i - stat::ATK) {
                    let total =
                        u32::from(self.st(s, p).stats[i]) + u32::from(self.st(side, user).stats[i]);
                    let average = (total / 2) as u16;
                    self.st_mut(s, p).stats[i] = average;
                    self.st_mut(side, user).stats[i] = average;
                }
                did = Some(true);
            }
            // Topsy-Turvy's onHit: inverts the target's stages; fails if all are 0.
            if data.script == Script::TopsyTurvy {
                let boosts = &mut self.st_mut(s, p).boosts;
                let any = boosts.iter().any(|&b| b != 0);
                for b in boosts.iter_mut() {
                    *b = -*b;
                }
                did = Some(any);
            }
            // Acupressure's onHit: +2 to one of the target's stages below +6, drawn; fails if
            // none is.
            if data.script == Script::Acupressure {
                let below: Vec<usize> = (0..7).filter(|&i| self.st(s, p).boosts[i] < 6).collect();
                if below.is_empty() {
                    continue;
                }
                let mut boosts = [0; 7];
                boosts[below[self.rng.sample(below.len())]] = 2;
                self.boost((s, p), &boosts, (side, user));
                did = Some(true);
            }
            // Mean Look's and Block's onHit: trap the target, failing if that fails.
            if data.script == Script::MeanLook {
                did = Some(self.add_volatile((s, p), "trapped", (side, user)));
            }
            // Jaw Lock's onHit: the user and the target trap each other, unless either is a Ghost
            // type (runTrappingImmunity) or already trapped.
            if data.script == Script::JawLock
                && !self.trapping_immune(side, user)
                && !self.trapping_immune(s, p)
                && self.st(side, user).volatiles.traps.trapped_by() == 0
                && self.st(s, p).volatiles.traps.trapped_by() == 0
            {
                self.add_volatile((side, user), "trapped", (s, p));
                self.add_volatile((s, p), "trapped", (side, user));
            }
            // Spite's onHit: cut 4 PP from the target's last move; fails if that takes none.
            if data.script == Script::Spite {
                did = Some(self.deduct_last_move_pp(s, p, 4) > 0);
            }
            // Moonlight, Synthesis and Morning Sun's onHit: heal by a weather-dependent fraction.
            // A failed heal returns NOT_FAIL.
            if data.script == Script::WeatherHeal && !self.mon(s, p).fainted() {
                let factor = match self.move_weather() {
                    Weather::None => calc::MOD_0_5,
                    Weather::Sun => 2732, // modify(maxhp, 0.667)
                    Weather::Rain | Weather::Sand | Weather::Snow => 1024,
                };
                let amount = calc::modify(u32::from(self.mon(s, p).max_hp()), factor);
                not_fail = !self.heal(s, p, amount);
                did = Some(true);
            }
            if let Some((n, d)) = effects.heal
                && !self.mon(s, p).fainted()
            {
                let mon = self.mon(s, p);
                if mon.hp >= mon.max_hp() {
                    continue; // The heal fails and the target is dropped.
                }
                let amount = round_fraction(u32::from(mon.max_hp()), n, d);
                // A heal stopped by Heal Block (TryHeal) fails, and the target is dropped.
                if !self.heal(s, p, amount) {
                    continue;
                }
                did = Some(true);
            }
            if let Some(status) = effects.status.as_deref().and_then(Status::from_showdown_id) {
                if !self.try_set_status((s, p), status, (side, user)) {
                    continue; // A failed primary status drops the target.
                }
                did = Some(true);
            }
            if let Some(id) = effects.volatile_status.as_deref() {
                let added = self.add_volatile((s, p), id, (side, user));
                did = Some(did.unwrap_or(false) || added);
            }
            // Substitute's onHit: a quarter of max HP (direct damage). Shed Tail's: half of it,
            // rounded up, then the user switches out, leaving the Substitute behind.
            if data.script == Script::Substitute {
                let max_hp = u32::from(self.mon(s, p).max_hp());
                self.direct_damage(s, p, (max_hp / 4).max(1));
            }
            if data.script == Script::ShedTail {
                let max_hp = u32::from(self.mon(s, p).max_hp());
                self.direct_damage(s, p, max_hp.div_ceil(2));
                if self.mon(side, user).hp > 0 {
                    let mon = self.mon_mut(side, user);
                    mon.set_switch_flag(true);
                    mon.set_shed_tail_flag(true);
                }
            }
            // Protect's onHit: start or extend the stall counter. Its result (undefined, so
            // true) counts as doing something even when the volatile was already there (a
            // second Endure the same turn, through Instruct).
            if data.script == Script::Protect {
                self.add_volatile((s, p), "stall", (side, user));
                did = Some(true);
            }
            // Roar succeeds only if the target's side has a Pokémon to bring in.
            if effects.force_switch {
                let can_switch = !self.bench(s).is_empty();
                did = Some(did.unwrap_or(false) || can_switch);
            }
            // Steel Roller's onHit: the terrain ends.
            if data.script == Script::SteelRoller {
                self.clear_terrain();
            }
            // Memento: the user faints for a target it reached, whatever the effects did.
            if effects.selfdestruct == Some(SelfDestruct::IfHit) {
                self.faint(side, user);
            }
            // runEvent('Hit') on the target: Focus Punch's onHit loses focus to a damaging move;
            // Beak Blast's burns a user that made contact; then the ability's: Anger Point
            // maxes Attack after a critical hit, if the holder has HP.
            let held = self.st(s, p).volatiles.one_turn;
            if held.has(OneTurn::FOCUS_PUNCH) && damaging {
                self.st_mut(s, p).volatiles.set_lost_focus(true);
            }
            if held.has(OneTurn::BEAK_BLAST) && self.makes_contact(side, user, data, used.physical)
            {
                self.try_set_status((side, user), Status::Burn, (s, p));
            }
            if self.ability(s, p) == Ability::AngerPoint
                && self.mon(s, p).hp > 0
                && self.crit_hits & 1 << (s * MAX_TEAM + usize::from(p)) != 0
            {
                let mut raise = [0; 7];
                raise[0] = 12;
                self.boost((s, p), &raise, (s, p));
            }
            if damaging || did.unwrap_or(true) || not_fail {
                kept.push((s, p));
                kept_lost.push(lost);
                kept_sub.push(not_fail);
                kept_not_fail.push(not_fail);
            }
        }

        // U-turn: the user is flagged to switch out once the move did anything (not a
        // commanded Dondozo), if its side has someone to switch in (Revival Blessing whatever
        // the bench; Showdown 437926906).
        if effects.self_switch
            && !kept.is_empty()
            && self.mon(side, user).hp > 0
            && self.st(side, user).volatiles.lingering.commanded() == 0
            && (!self.bench(side).is_empty() || data.script == Script::RevivalBlessing)
            && (data.script != Script::PartingShot || parting_shot_dropped)
        {
            self.mon_mut(side, user).set_switch_flag(true);
        }

        // selfDrops: one roll per hit (so once for a single-hit spread move), if any target is
        // left.
        if let Some((chance, boosts)) = &effects.self_boosts
            && !kept.is_empty()
        {
            let lands = match chance {
                Some(c) => self.rng.roll_below(100, u32::from(*c)),
                None => {
                    self.rng.skip(100);
                    true
                }
            };
            if lands {
                self.boost((side, user), boosts, (side, user));
            }
        }
        // Double Shock's and Burn Up's self onHit: setType turns the move's type into `???`, and
        // drops an added type (Trick-or-Treat's, Forest's Curse's).
        if data.script == Script::LoseType && !kept.is_empty() && self.slot_of(side, user).is_some()
        {
            let bit = data.move_type as u8;
            debug_assert!(bit < 8, "only Fire and Electric are removed");
            let state = self.st_mut(side, user);
            state.removed_types |= 1 << bit;
            state.set_added_type(0);
            state.attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
        }
        // A self effect without boosts applies once per target, with no roll (Hyper Beam's
        // mustrecharge).
        if let Some(id) = effects.self_volatile.as_deref() {
            for _ in &kept {
                self.add_volatile_from((side, user), id, (side, user), &data.id);
            }
        }

        // secondaries: one roll per secondary per target. Behind a Substitute only the user's
        // own boosts happen. King's Rock's onModifyMove (priority -1) adds a 10% flinch, rolled
        // last, to a damaging move without one (not to Future Sight's hit, which skips
        // ModifyMove).
        // Sheer Force's onModifyMove (priority 0) drops the move's own secondaries first.
        let sheer_force = self.sheer_force(side, user, data);
        let own_secondaries: &[crate::dex::Secondary] = if sheer_force {
            &[]
        } else {
            &effects.secondaries
        };
        // Stench's onModifyMove (priority -1, an ability's, so before King's Rock's) adds the
        // same flinch; whichever comes second finds it there. Both were added at ModifyMove
        // (`move_stench_flinch`), so every hit of the move rolls it even if Mummy or Wandering
        // Spirit took Stench away after the first.
        let kings_rock = self.move_stench_flinch
            && data.category != Category::Status
            && !data.flags.has("futuremove")
            && !own_secondaries
                .iter()
                .any(|s| s.volatile_status.as_deref() == Some("flinch"));
        // Fling's onPrepareHit adds the thrown item's status or volatile, with no chance roll
        // needed, after King's Rock's (added at ModifyMove).
        let fling = (data.script == Script::Fling)
            .then(|| self.mon(side, user).item())
            .flatten()
            .and_then(|id| Dex::get().item(id).fling.as_ref())
            .filter(|f| f.status.is_some() || f.volatile_status.is_some())
            .map(fling_secondary);
        let secondaries = own_secondaries
            .iter()
            .map(|s| (s, true))
            .chain(kings_rock.then(|| (kings_rock_flinch(), false)))
            .chain(fling.as_ref().map(|s| (s, false)));
        for ((&(s, p), &shielded), _) in kept
            .iter()
            .zip(&kept_sub)
            .zip(&kept_not_fail)
            .filter(|(_, not_fail)| !**not_fail)
        {
            // ModifySecondaries: Shield Dust (breakable) keeps only the user's own effects (`self`)
            // of the secondaries aimed at its holder; the others are not even rolled. A target
            // whose Substitute took the hit is no target (null) here: no handlers, all rolled.
            // The handlers (the target's Shield Dust, the user's Parental Bond, gathered whether
            // or not suppressed) tie when their holders are equally fast; the event runs only
            // for a move with secondaries (Ceaseless Edge's empty one counts).
            if !shielded && secondaries.clone().next().is_some() {
                let mut holders = Small::filled((0, 0));
                for (holder, ability) in [
                    ((s, p), Ability::ShieldDust),
                    ((side, user), Ability::ParentalBond),
                ] {
                    if self.st(holder.0, holder.1).ability == ability {
                        holders.push(holder);
                    }
                }
                let holders: Small<(usize, u8), 2> = holders;
                self.ability_handler_ties(&holders);
            }
            let dusted = !shielded && self.breakable_ability(s, p) == Ability::ShieldDust;
            for (secondary, own) in secondaries.clone() {
                if dusted && secondary.self_boosts.is_none() {
                    continue;
                }
                let lands = match secondary.chance {
                    Some(c) => self.rng.roll_below(100, u32::from(c)),
                    None => {
                        self.rng.skip(100);
                        true
                    }
                };
                if !lands {
                    continue;
                }
                if shielded {
                    if let Some(boosts) = &secondary.self_boosts {
                        self.boost((side, user), boosts, (side, user));
                    }
                    continue;
                }
                if let Some(boosts) = &secondary.boosts
                    && !self.mon(s, p).fainted()
                {
                    self.boost((s, p), boosts, (side, user));
                }
                if let Some(status) = secondary
                    .status
                    .as_deref()
                    .and_then(Status::from_showdown_id)
                {
                    self.try_set_status((s, p), status, (side, user));
                }
                // Sparkling Aria's own secondary volatile does nothing here (see its onAfterMove),
                // but adding it to a target with HP runs TryAddVolatile, whose sort can draw;
                // an added one (King's Rock's flinch) still lands.
                if let Some(id) = secondary.volatile_status.as_deref() {
                    if !(own && data.script == Script::SparklingAria) {
                        self.add_volatile_from((s, p), id, (side, user), &data.id);
                    } else if self.mon(s, p).hp > 0 && self.try_add_volatile_abilities((s, p), id) {
                        self.sparkling_aria_hits |= 1 << (s * MAX_TEAM + usize::from(p));
                    }
                }
                if !own {
                    continue;
                }
                // Tri Attack's and Dire Claw's onHit: one of three statuses, drawn even if it
                // cannot land.
                if data.script == Script::RandomStatus {
                    let statuses = if data.id == "triattack" {
                        [Status::Burn, Status::Paralysis, Status::Freeze]
                    } else {
                        [Status::Poison, Status::Paralysis, Status::Sleep]
                    };
                    let status = statuses[self.rng.sample(3)];
                    // trySetStatus with no effect: the secondary is not a Move, so an
                    // Infiltrator's status does not get past Safeguard.
                    let infiltrator = std::mem::take(&mut self.infiltrator);
                    self.try_set_status((s, p), status, (side, user));
                    self.infiltrator = infiltrator;
                }
                // Eerie Spell's onHit: cut 3 PP from the target's last move, if it still stands.
                if data.script == Script::EerieSpell && self.mon(s, p).hp > 0 {
                    self.deduct_last_move_pp(s, p, 3);
                }
                // Spirit Shackle's onHit: traps the target if the user is still in and the target
                // is not a Ghost type (runTrappingImmunity).
                if data.script == Script::SpiritShackle
                    && self.slot_of(side, user).is_some()
                    && !self.mon(side, user).fainted()
                    && !self.trapping_immune(s, p)
                {
                    self.add_volatile((s, p), "trapped", (side, user));
                }
                // Throat Chop's onHit.
                if data.script == Script::ThroatChop {
                    self.add_volatile((s, p), "throatchop", (side, user));
                }
                // The secondary's onHit: Burning Jealousy burns and Alluring Voice confuses a
                // target whose stats rose this turn.
                if self.st(s, p).stats_raised() {
                    if data.script == Script::BurningJealousy {
                        self.try_set_status((s, p), Status::Burn, (side, user));
                    } else if data.script == Script::AlluringVoice {
                        self.add_volatile((s, p), "confusion", (side, user));
                    }
                }
                if let Some(boosts) = &secondary.self_boosts {
                    self.boost((side, user), boosts, (side, user));
                }
            }
        }

        // forceSwitch: each target still standing is dragged out at the end of the action, if its
        // side has a replacement, the user still stands and DragOut lets it go.
        // A false DragOut (a commanded Dondozo's) fails a status move at that target.
        if effects.force_switch {
            let mut failed = [false; 2 * MAX_ACTIVE];
            for (i, (&(s, p), _)) in kept
                .iter()
                .zip(&kept_sub)
                .enumerate()
                .filter(|(_, (_, sub))| !**sub)
            {
                if self.mon(s, p).hp > 0 && self.mon(side, user).hp > 0 && !self.bench(s).is_empty()
                {
                    if !self.drag_out_stopped(s, p) {
                        self.mon_mut(s, p).set_force_switch_flag(true);
                    } else if data.category == Category::Status && self.drag_out_refused(s, p) {
                        failed[i] = true;
                    }
                }
            }
            if failed.contains(&true) {
                fn keep<T: std::marker::Copy>(list: &mut PerTarget<T>, failed: &[bool]) {
                    let mut i = 0;
                    list.retain(|_| {
                        i += 1;
                        !failed[i - 1]
                    });
                }
                keep(&mut kept, &failed);
                keep(&mut kept_lost, &failed);
                keep(&mut kept_sub, &failed);
                keep(&mut kept_not_fail, &failed);
            }
        }

        // DamagingHit, once for every target the move damaged (not one whose Substitute took
        // it), handlers left to right: the order-1 abilities for each (Electromorphosis, Rough
        // Skin, Aftermath, Innards Out), then Rocky Helmet (order 2), then target by target in
        // the order they are gathered: its status (frz), its volatiles (Counter, Mirror Coat),
        // its ability, its item, then the user's Poison Touch (onSourceDamagingHit). A target the
        // hit knocked out still counts (it faints later), though a boost or volatile needs HP.
        let mut damaged = PerTarget::<((usize, u8), u32)>::filled(((0, 0), 0));
        for ((&t, &lost), _) in kept
            .iter()
            .zip(&kept_lost)
            .zip(&kept_sub)
            .filter(|(_, sub)| !**sub)
        {
            if let Some(lost) = lost {
                damaged.push((t, lost));
            }
        }
        let contact = self.makes_contact(side, user, data, used.physical);
        // The user's HP before DamagingHit, for Emergency Exit after the move's onAfterHit.
        let user_hp_before = u32::from(self.mon(side, user).hp);
        // The user's Poison Touch handler is gathered as the event starts: a Mummy that changes
        // the user's ability on the way does not stop it (only suppression would).
        let poison_touch = self.st(side, user).ability == Ability::PoisonTouch;
        for &((s, p), lost) in &damaged {
            let user_hp = self.mon(side, user).hp > 0;
            let max_hp = u32::from(self.mon(side, user).max_hp());
            let holder_down = self.mon(s, p).hp == 0;
            match self.ability(s, p) {
                // Electromorphosis: the holder gets `charge`.
                Ability::Electromorphosis => {
                    self.add_volatile_from((s, p), "charge", (side, user), "electromorphosis");
                }
                // Rough Skin: a contact move costs the attacker 1/8 of its max HP.
                Ability::RoughSkin if contact && user_hp => {
                    self.deal_damage(side, user, (max_hp / 8).max(1));
                }
                // Aftermath: a contact move that knocked out the holder costs the attacker 1/4
                // (Damp stops it).
                Ability::Aftermath if contact && holder_down && user_hp => {
                    self.deal_damage_from(
                        side,
                        user,
                        (max_hp / 4).max(1),
                        super::hp::DamageEffect::Aftermath,
                    );
                }
                // Innards Out: a move that knocked out the holder costs the attacker the HP the
                // holder lost to it (to this hit and, but for Dragon Darts, the hits before).
                Ability::InnardsOut if holder_down && user_hp => {
                    let before = if self.move_facts.smart_target() {
                        0
                    } else {
                        self.move_total_damage
                    };
                    let damage = lost + before;
                    if damage > 0 {
                        self.deal_damage(side, user, damage);
                    }
                }
                _ => {}
            }
        }
        // Rocky Helmet: a contact move costs the attacker (with HP) 1/6 of its max HP.
        for &((s, p), _) in &damaged {
            if self.item(s, p) == ItemEffect::RockyHelmet && self.mon(side, user).hp > 0 && contact
            {
                let sixth = (u32::from(self.mon(side, user).max_hp()) / 6).max(1);
                self.deal_damage(side, user, sixth);
            }
        }
        for &((s, p), lost) in &damaged {
            // frz: a damaging Fire move thaws the target.
            if damaging && move_type == Some(Type::Fire) && self.mon(s, p).status == Status::Freeze
            {
                self.clear_status(s, p);
            }
            // Counter's and Mirror Coat's: a foe's hit of the matching category (the last one
            // counts) is remembered.
            if s != side
                && let Some(user_slot) = self.slot_of(side, user)
                && self.slot_of(s, p).is_some()
            {
                let wanted = if used.physical {
                    OneTurn::COUNTER
                } else {
                    OneTurn::MIRROR_COAT
                };
                let volatiles = &mut self.st_mut(s, p).volatiles;
                if volatiles.one_turn.has(wanted) {
                    volatiles.counter_slot = slot_code(side, user_slot);
                    volatiles.counter_damage = (2 * lost).min(u32::from(u16::MAX)) as u16;
                }
            }
            // The ability's.
            if self.slot_of(s, p).is_some() {
                self.damaging_hit_ability((s, p), (side, user), used, contact);
            }
            // Air Balloon's: it pops.
            self.pop_air_balloon(s, p);
            // Weakness Policy: used up by a super-effective hit (`typeMod`, which fixed damage
            // and one-hit KOs never set: see get_damage), for +2 Attack and Special Attack.
            if self.item(s, p) == ItemEffect::WeaknessPolicy
                && self.st(s, p).item_data & SUPER_EFFECTIVE != 0
            {
                self.use_item_by((s, p), (s, p));
            }
            // The user's Poison Touch: a contact move poisons the target 3 times in 10, unless
            // it has Shield Dust.
            let suppressed = self.ability(side, user) == Ability::NoAbility;
            if poison_touch
                && !suppressed
                && !self.has_ability(s, p, Ability::ShieldDust)
                && contact
                && self.rng.chance(3, 10)
            {
                self.try_set_status((s, p), Status::Poison, (side, user));
            }
        }

        // The move's onAfterHit, for each target it damaged (not a Substitute). Champions drops
        // the base game's check that the user still stands: a user Rocky Helmet knocked out still
        // knocks off or steals (which its own 0 HP then undoes) and spins.
        if damaging {
            for (&target, _) in kept.iter().zip(&kept_sub).filter(|(_, sub)| !**sub) {
                self.after_hit(side, user, data);
                self.item_after_hit(side, user, data, target);
            }
        }
        // A user that DamagingHit (Rocky Helmet, Rough Skin) took to half HP or less:
        // EmergencyExit.
        if !damaged.is_empty() {
            self.emergency_exit_if_crossed((side, user), user_hp_before);
        }
        HitResult {
            kept,
            dealt: kept_lost,
            total,
            blocked_by_sub: sub_blocked.iter().any(|&b| b),
            shielded: kept_sub,
        }
    }

    /// The per-hit accuracy check of a `multiaccuracy` move, in Showdown's floating point: the
    /// user's accuracy stage and the target's evasion stage scale the accuracy one after the other.
    pub(super) fn multi_accuracy_check(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        physical: bool,
        target: (usize, u8),
        sure_hit: bool,
    ) -> bool {
        let Some(accuracy) = data.accuracy.filter(|_| !sure_hit) else {
            return true;
        };
        let table = [1.0, 4.0 / 3.0, 5.0 / 3.0, 2.0, 7.0 / 3.0, 8.0 / 3.0, 3.0];
        let mut accuracy = f64::from(accuracy);
        // ModifyBoost for the user's accuracy, then the target's evasion (Unaware's).
        self.unaware_ties((side, user));
        let boost = if self.unaware_ignores((side, user), target, true) {
            0
        } else {
            self.st(side, user).boosts[5].clamp(-6, 6)
        };
        if boost > 0 {
            accuracy *= table[boost as usize];
        } else {
            accuracy /= table[boost.unsigned_abs() as usize];
        }
        if !self.ignores_evasion(side, user, data) {
            self.unaware_ties(target);
        }
        let boost = if self.ignores_evasion(side, user, data)
            || self.unaware_ignores((side, user), target, false)
        {
            0
        } else {
            self.st(target.0, target.1).boosts[6].clamp(-6, 6)
        };
        if boost > 0 {
            accuracy /= table[boost as usize];
        } else if boost < 0 {
            accuracy *= table[boost.unsigned_abs() as usize];
        }
        // ModifyAccuracy, after the stages here. runEvent applies the modifier only to a whole
        // number, so a fractional accuracy is left alone.
        let modifier = self.accuracy_modifier(side, user, target, physical);
        if modifier != calc::MOD_1 && accuracy == accuracy.trunc() {
            accuracy = ((accuracy * f64::from(modifier)).trunc() + 2047.0) / 4096.0;
            accuracy = accuracy.trunc();
        }
        // The Accuracy event: glaiverush and Lock-On never miss, nor do moves that stomp on a
        // Minimized target.
        self.accuracy_event_ties(side, user, target);
        if self.st(target.0, target.1).volatiles.glaive_rush()
            || self.locked_on(side, user, target)
            || self.minimized_for(data, target)
            || self.no_guard(side, user, target)
        {
            return true;
        }
        // r < accuracy for an integer roll r: the integers below its ceiling.
        self.rng
            .roll_below(100, accuracy.ceil().clamp(0.0, 100.0) as u32)
    }

    /// The semi-invulnerable charging move of a Pokémon (Fly, Bounce, Dig, Dive, Phantom
    /// Force), by Showdown id.
    pub(super) fn semi_invulnerable(&self, side: usize, pokemon: u8) -> Option<&'static str> {
        let charging = self.st(side, pokemon).volatiles.charging;
        let slot = charging.slot().filter(|_| charging.duration() > 0)?;
        Some(self.move_data(side, pokemon, slot).id.as_str())
    }

    /// The `Invulnerability` event: whether a move misses a target that is semi-invulnerable.
    /// A few moves reach each hiding place; Lock-On's lock reaches any (its handler returns 0),
    /// as do Helping Hand and a Poison type's Toxic.
    pub(super) fn misses_invulnerable(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        t: (usize, u8),
    ) -> bool {
        // A Tatsugiri commanding from inside its Dondozo is missed by everything but Helping
        // Hand (before the event runs).
        if self.st(t.0, t.1).volatiles.lingering.commanding() {
            return data.id != "helpinghand";
        }
        let Some(hiding) = self.semi_invulnerable(t.0, t.1) else {
            return false;
        };
        // No Guard's onAnyInvulnerability: its holder hits and is hit.
        if self.no_guard(side, user, t) {
            return false;
        }
        if data.id == "helpinghand"
            || data.id == "toxic" && self.types(side, user).contains(&Type::Poison)
            || self.locked_on(side, user, t)
        {
            return false;
        }
        let reaches: &[&str] = match hiding {
            "fly" | "bounce" => &[
                "gust",
                "twister",
                "skyuppercut",
                "thunder",
                "hurricane",
                "smackdown",
                "thousandarrows",
            ],
            "dig" => &["earthquake", "magnitude"],
            "dive" => &["surf", "whirlpool"],
            _ => &[],
        };
        !reaches.contains(&data.id.as_str())
    }

    /// `ignoreEvasion`: Sacred Sword's and Darkest Lariat's, and Keen Eye's and Illuminate's
    /// onModifyMove for their holder's moves (not a future move's delayed hit, which uses a copy
    /// of the move that ModifyMove never saw).
    pub(super) fn ignores_evasion(&self, side: usize, user: u8, data: &MoveData) -> bool {
        data.effects.ignore_evasion
            || !data.flags.has("futuremove")
                && matches!(
                    self.ability(side, user),
                    Ability::KeenEye | Ability::Illuminate
                )
    }

    /// `ModifyAccuracy` against one target, as a chained modifier: Gravity's 6840/4096 (priority
    /// 0), the user's and the target's abilities (-1), then the target's Bright Powder and the
    /// user's Wide Lens or Zoom Lens (priority -2). Their handlers are gathered whatever the
    /// accuracy, so a speed tie is shuffled even for a move that cannot miss.
    pub(super) fn accuracy_modifier(
        &mut self,
        side: usize,
        user: u8,
        target: (usize, u8),
        physical: bool,
    ) -> calc::Modifier {
        let mut handlers: Handlers<Option<calc::Modifier>> = Handlers::new();
        if self.field.gravity > 0 {
            handlers.push(self.gravity_handler(0, Some(6840)));
        }
        // The user's ability (priority -1): Hustle's 3277/4096 for a physical move, Compound
        // Eyes' 5325/4096.
        if matches!(
            self.st(side, user).ability,
            Ability::Hustle | Ability::CompoundEyes
        ) {
            let next = match self.ability(side, user) {
                Ability::Hustle if physical => Some(3277),
                Ability::CompoundEyes => Some(5325),
                _ => None,
            };
            handlers.push(self.handler((side, user), -1, sub_order::ABILITY, next));
        }
        // The target's ability (priority -1, breakable): Sand Veil's 3277/4096 in sandstorm,
        // Snow Cloak's in snow, Tangled Feet's 1/2 while it is confused.
        if matches!(
            self.st(target.0, target.1).ability,
            Ability::SandVeil | Ability::SnowCloak | Ability::TangledFeet
        ) {
            let weather = self.weather();
            let next = match self.breakable_ability(target.0, target.1) {
                Ability::SandVeil if weather == Weather::Sand => Some(3277),
                Ability::SnowCloak if weather == Weather::Snow => Some(3277),
                Ability::TangledFeet if self.st(target.0, target.1).volatiles.confusion > 0 => {
                    Some(2048)
                }
                _ => None,
            };
            handlers.push(self.handler(target, -1, sub_order::ABILITY, next));
        }
        if self.held_item(target.0, target.1) == ItemEffect::BrightPowder {
            let next = (self.item(target.0, target.1) == ItemEffect::BrightPowder).then_some(3686);
            handlers.push(self.handler(target, -2, sub_order::ITEM, next));
        }
        if matches!(
            self.held_item(side, user),
            ItemEffect::WideLens | ItemEffect::ZoomLens
        ) {
            let next = match self.item(side, user) {
                ItemEffect::WideLens => Some(4505),
                ItemEffect::ZoomLens if !self.will_move(target.0, target.1) => Some(4915),
                _ => None,
            };
            handlers.push(self.handler((side, user), -2, sub_order::ITEM, next));
        }
        self.sort_handlers(&mut handlers);
        handlers
            .into_iter()
            .filter_map(|h| h.effect)
            .fold(calc::MOD_1, calc::chain_modify)
    }

    /// runEvent('Accuracy') sorts its handlers before any returns: the target's Glaive Rush and
    /// Minimize volatiles and the user's Lock-On (all priority 0, sub-order 2), and No Guard's
    /// onAnyAccuracy from every active Pokémon with it, suppressed or not (sub-order 7); faster
    /// holder first, ties shuffled, whether or not a handler applies.
    pub(super) fn accuracy_event_ties(&mut self, side: usize, user: u8, target: (usize, u8)) {
        let (holder, user_state) = (self.st(target.0, target.1), self.st(side, user));
        let mut handlers: Handlers<()> = Handlers::new();
        for (present, owner) in [
            (holder.volatiles.glaive_rush(), target),
            (holder.volatiles.assorted.minimize(), target),
            (user_state.volatiles.assorted.lock_on().0 > 0, (side, user)),
        ] {
            if present {
                handlers.push(self.handler(owner, 0, sub_order::CONDITION, ()));
            }
        }
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[s].active[slot]
                    && !self.mon(s, p).fainted()
                    && self.mon(s, p).hp > 0
                    && self.st(s, p).ability == Ability::NoGuard
                {
                    handlers.push(self.handler((s, p), 0, sub_order::ABILITY, ()));
                }
            }
        }
        self.sort_handlers(&mut handlers);
    }

    /// No Guard's onAnyAccuracy (and onAnyInvulnerability): a move from or at its holder never
    /// misses. onAny handlers come only from Pokémon with HP, so a Self-Destruct user's (already
    /// at 0 HP) does not count.
    pub(super) fn no_guard(&self, side: usize, user: u8, target: (usize, u8)) -> bool {
        [(side, user), target]
            .iter()
            .any(|&(s, p)| self.mon(s, p).hp > 0 && self.has_ability(s, p, Ability::NoGuard))
    }

    /// Lock-On's onSourceAccuracy: the user locked on to this target.
    pub(super) fn locked_on(&self, side: usize, user: u8, target: (usize, u8)) -> bool {
        let (turns, code) = self.st(side, user).volatiles.assorted.lock_on();
        turns > 0 && code == pokemon_code(target.0, target.1)
    }

    /// Minimize's onAccuracy: a move with the `minimize` flag always hits its holder.
    pub(super) fn minimized_for(&self, data: &MoveData, target: (usize, u8)) -> bool {
        data.flags.has("minimize") && self.st(target.0, target.1).volatiles.assorted.minimize()
    }

    /// The weather for a move's accuracy: Thunder's and Hurricane's onModifyMove read the
    /// target's effectiveWeather (Mega Sol makes it sun), Blizzard's `field.isWeather`.
    fn accuracy_weather(&self, data: &MoveData) -> Weather {
        if data.script == Script::RainAccuracy {
            self.move_weather()
        } else {
            self.weather()
        }
    }

    /// `hitStepAccuracy` for one target, which becomes the `activeTarget`.
    pub(super) fn accuracy_check(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        physical: bool,
        target: (usize, u8),
        sure_hit: bool,
    ) -> bool {
        self.active_target = pokemon_code(target.0, target.1);
        // One-hit KOs ignore accuracy stages: 30%, or 20% for Sheer Cold from a non-Ice user,
        // plus the level difference. A lower-level user or an immune type cannot hit. A
        // semi-invulnerable target (reached through No Guard or Lock-On) skips all that: the
        // move's own accuracy, no level or type check.
        if let Some(immune_type) = data.effects.ohko {
            let (attacker, defender) = (self.sheet(side, user), self.sheet(target.0, target.1));
            let hidden = self.semi_invulnerable(target.0, target.1).is_some();
            let mut accuracy = if hidden {
                u32::from(data.accuracy.unwrap_or(30))
            } else {
                30
            };
            if !hidden
                && immune_type == Some(Type::Ice)
                && !self.types(side, user).contains(&Type::Ice)
            {
                accuracy = 20;
            }
            let immune = immune_type.is_some_and(|t| self.types(target.0, target.1).contains(&t));
            if !hidden && (attacker.level < defender.level || immune) {
                return false;
            }
            self.accuracy_event_ties(side, user, target);
            // glaiverush's onAccuracy: never misses its holder, with no roll; nor does Lock-On's,
            // nor No Guard's for its holder.
            if self.st(target.0, target.1).volatiles.glaive_rush()
                || self.locked_on(side, user, target)
                || self.no_guard(side, user, target)
            {
                return true;
            }
            if !hidden {
                accuracy += u32::from(attacker.level - defender.level);
            }
            return self.rng.chance(accuracy, 100);
        }
        // ModifyAccuracy runs before the moves that skip the roll are let through.
        let modifier = self.accuracy_modifier(side, user, target, physical);
        // Then, for a move whose accuracy is a number, ModifyBoost for the user's accuracy and
        // the target's evasion.
        let weather_hits = matches!(
            (data.script, self.accuracy_weather(data)),
            (Script::RainAccuracy, Weather::Rain) | (Script::SnowAccuracy, Weather::Snow)
        );
        // `sure_hit`: Flash Fire made the move's accuracy `true` for the targets left.
        let move_accuracy = data.accuracy.filter(|_| !sure_hit);
        if move_accuracy.is_some() && !weather_hits {
            self.unaware_ties((side, user));
            if !self.ignores_evasion(side, user, data) {
                self.unaware_ties(target);
            }
        }
        // A self-targeting status move and a Poison type's Toxic skip the Accuracy event.
        if data.target == MoveTarget::SelfTarget && data.category == Category::Status {
            return true;
        }
        if data.id == "toxic" && self.types(side, user).contains(&Type::Poison) {
            return true;
        }
        // The Accuracy event (even for a move that cannot miss): glaiverush and Lock-On never
        // miss, nor do moves that stomp on a Minimized target.
        self.accuracy_event_ties(side, user, target);
        if self.st(target.0, target.1).volatiles.glaive_rush()
            || self.locked_on(side, user, target)
            || self.minimized_for(data, target)
            || self.no_guard(side, user, target)
        {
            return true;
        }
        let Some(accuracy) = move_accuracy else {
            return true;
        };
        // onModifyMove: Thunder and Hurricane never miss in rain and have 50% accuracy in sun;
        // Blizzard never misses in snow.
        let accuracy = match (data.script, self.accuracy_weather(data)) {
            (Script::RainAccuracy, Weather::Rain) | (Script::SnowAccuracy, Weather::Snow) => {
                return true;
            }
            (Script::RainAccuracy, Weather::Sun) => 50,
            _ => accuracy,
        };
        let mut accuracy = u32::from(accuracy);
        if modifier != calc::MOD_1 {
            accuracy = calc::modify(accuracy, modifier);
        }
        // Sacred Sword and Darkest Lariat (and Keen Eye's and Illuminate's holders) ignore the
        // target's evasion (`ignoreEvasion`). Unaware's onAnyModifyBoost ignores the user's accuracy against its holder, and the
        // target's evasion for its holder's moves.
        let evasion = if self.ignores_evasion(side, user, data)
            || self.unaware_ignores((side, user), target, false)
        {
            0
        } else {
            i32::from(self.st(target.0, target.1).boosts[6])
        };
        let accuracy_stage = if self.unaware_ignores((side, user), target, true) {
            0
        } else {
            i32::from(self.st(side, user).boosts[5])
        };
        let boost = (accuracy_stage.clamp(-6, 6) - evasion).clamp(-6, 6);
        if boost > 0 {
            accuracy = accuracy * (3 + boost as u32) / 3;
        } else if boost < 0 {
            accuracy = accuracy * 3 / (3 + boost.unsigned_abs());
        }
        self.rng.chance(accuracy, 100)
    }
}

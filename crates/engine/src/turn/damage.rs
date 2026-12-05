//! The damage calculation (`getDamage`) and its modifier events.

use super::*;

/// A BasePower handler, as gathered in [`Battle::get_damage`].
#[derive(Debug, Clone, Copy)]
enum BasePower {
    /// Chains this modifier, if any.
    Chain(Option<calc::Modifier>),
    /// The move's own onBasePower, worked out when it runs (Fickle Beam rolls).
    Move,
}

impl Battle {
    /// Reflect (physical moves), Light Screen (special) and Aurora Veil (both, unless the matching
    /// screen is up) on the target's side: 0.5 in singles, 2732/4096 in doubles, except on a
    /// critical hit or when the Pokémon hits itself.
    pub(super) fn screen_modifier(
        &self,
        used: MoveUse,
        target: (usize, u8),
        crit: bool,
    ) -> calc::Modifier {
        let side = &self.sides[target.0];
        let screen = match used.data.category {
            Category::Status => false,
            _ if used.physical => side.reflect > 0 || side.aurora_veil > 0,
            _ => side.light_screen > 0 || side.aurora_veil > 0,
        };
        if !screen
            || crit
            || target == (used.side, used.user)
            || self.infiltrator == pokemon_code(used.side, used.user)
        {
            calc::MOD_1
        } else if self.active_per_side() > 1 {
            2732
        } else {
            calc::MOD_0_5
        }
    }

    /// The move's own onBasePower: Grav Apple 1.5 under Gravity; Expanding Force and Misty
    /// Explosion 1.5 from a grounded user in their terrain; Facade doubled with a status other
    /// than sleep; Venoshock and Barb Barrage doubled on a poisoned target; Lash Out doubled after
    /// the user's stats fell this turn; Knock Off 1.5 against a target holding an item (suppressed
    /// or not); Solar Beam and Solar Blade halved in rain, sandstorm or snow; Fickle Beam doubled
    /// 3 times in 10 (it rolls each time).
    fn move_base_power(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
    ) -> Option<calc::Modifier> {
        let fickle = data.script == Script::FickleBeam && self.rng.chance(3, 10);
        let terrain = self.field.terrain;
        let user_grounded = self.grounded(side, user);
        let (user_mon, target_mon) = (self.mon(side, user), self.mon(target.0, target.1));
        match data.script {
            Script::GravApple if self.field.gravity > 0 => Some(calc::MOD_1_5),
            Script::ExpandingForce if terrain == Terrain::Psychic && user_grounded => {
                Some(calc::MOD_1_5)
            }
            Script::MistyExplosion if terrain == Terrain::Misty && user_grounded => {
                Some(calc::MOD_1_5)
            }
            Script::Facade if !matches!(user_mon.status, Status::None | Status::Sleep) => {
                Some(2 * calc::MOD_1)
            }
            Script::Venoshock if matches!(target_mon.status, Status::Poison | Status::Toxic) => {
                Some(2 * calc::MOD_1)
            }
            Script::LashOut if self.st(side, user).stats_lowered() => Some(2 * calc::MOD_1),
            // Knock Off's onBasePower: 1.5x unless the item's TakeItem keeps it (a Mega Stone).
            Script::KnockOff
                if target_mon
                    .item()
                    .is_some_and(|item| !self.item_stays_with(item, target)) =>
            {
                Some(calc::MOD_1_5)
            }
            Script::TwoTurn
                if matches!(data.id.as_str(), "solarbeam" | "solarblade")
                    && matches!(
                        self.move_weather(),
                        Weather::Rain | Weather::Sand | Weather::Snow
                    ) =>
            {
                Some(calc::MOD_0_5)
            }
            Script::FickleBeam if fickle => Some(2 * calc::MOD_1),
            _ => None,
        }
    }

    /// `getDamage` for one target: critical hit, then the damage formula with its roll.
    pub(super) fn get_damage(&mut self, used: MoveUse, target: (usize, u8), hit_number: u8) -> u32 {
        let MoveUse {
            side,
            user,
            data,
            move_type,
            spread,
            after_round,
            physical,
            beat_up,
            ..
        } = used;
        let effects = &data.effects;
        // `getMoveHitData(move).typeMod`, which only the formula sets (see below).
        self.st_mut(target.0, target.1).item_data &= !SUPER_EFFECTIVE;
        // One-hit KOs and fixed damage skip the formula and its rolls.
        if effects.ohko.is_some() {
            return u32::from(self.mon(target.0, target.1).max_hp());
        }
        match effects.fixed_damage {
            Some(FixedDamage::Level) => return u32::from(self.sheet(side, user).level),
            Some(FixedDamage::Amount(hp)) => return u32::from(hp),
            None => {}
        }
        // damageCallback, also with no rolls. Fractions are floored, and damage is at least 1.
        let (user_hp, target_hp) = (self.mon(side, user).hp, self.mon(target.0, target.1).hp);
        match data.script {
            Script::SuperFang => return u32::from(target_hp / 2).max(1),
            Script::Endeavor => return u32::from(target_hp.saturating_sub(user_hp)),
            // The user faints as it deals its HP.
            Script::FinalGambit => {
                self.faint(side, user);
                return u32::from(user_hp);
            }
            Script::Counter => {
                return u32::from(self.st(side, user).volatiles.counter_damage).max(1);
            }
            Script::MetalBurst => {
                let damage = self.st(side, user).last_foe_hit().map_or(0, |h| h.damage());
                return (u32::from(damage) * 3 / 2).max(1);
            }
            _ => {}
        }
        // basePowerCallback, before the critical hit: Gyro Ball's and Electro Ball's getStat('spe')
        // for both Pokémon run ModifyBoost.
        if matches!(data.script, Script::GyroBall | Script::ElectroBall) {
            self.unaware_ties(target);
            self.unaware_ties((side, user));
        }
        // ModifyCritRatio: Focus Energy +2, Dragon Cheer +1 (+2 for a Dragon type), Scope Lens
        // +1, and Leek +2 for Farfetch'd and Sirfetch'd (by original species).
        let crit = effects.will_crit || {
            let assorted = self.st(side, user).volatiles.assorted;
            let item_bonus = match self.item(side, user) {
                ItemEffect::ScopeLens => 1,
                ItemEffect::Leek => {
                    let dex = Dex::get();
                    let base = &dex.species(self.sheet(side, user).species).base_species;
                    2 * u8::from(matches!(
                        crate::dex::to_id(base).as_str(),
                        "farfetchd" | "sirfetchd"
                    ))
                }
                _ => 0,
            };
            // Super Luck's onModifyCritRatio: +1.
            let ability_bonus = u8::from(self.ability(side, user) == Ability::SuperLuck);
            let bonus = 2 * u8::from(assorted.focus_energy())
                + assorted.dragon_cheer()
                + item_bonus
                + ability_bonus;
            // Merciless's (an ability's, after the volatiles' and before the item's) sets the
            // ratio to 5 against a poisoned target: a critical hit (still drawn).
            let merciless = self.ability(side, user) == Ability::Merciless
                && matches!(
                    self.mon(target.0, target.1).status,
                    Status::Poison | Status::Toxic
                );
            let ratio = if merciless {
                4
            } else {
                (data.crit_ratio + bonus).min(4)
            };
            let crit_odds = CRIT_DENOMINATORS[usize::from(ratio)];
            crit_odds > 0 && self.rng.chance(1, crit_odds)
        };
        // Disguise's onCriticalHit and onEffectiveness, while it is up and the hit is not on a
        // Substitute: no critical hit, and neutral on each type.
        let disguised = self.disguised(target.0, target.1)
            && !(target != (side, user)
                && self.st(target.0, target.1).volatiles.substitute > 0
                && !self.bypasses_sub(side, user, data));
        // CriticalHit: Battle Armor and Shell Armor stop it.
        let crit = crit
            && !disguised
            && !matches!(
                self.breakable_ability(target.0, target.1),
                Ability::BattleArmor | Ability::ShellArmor
            );
        let bit = 1 << (target.0 * MAX_TEAM + usize::from(target.1));
        if crit {
            self.crit_hits |= bit;
        } else {
            self.crit_hits &= !bit;
        }

        let source = *self.st(side, user);
        // Foul Play attacks with the target's stat and stages.
        let attacker = if effects.offense_from_target {
            *self.st(target.0, target.1)
        } else {
            source
        };
        let defender = *self.st(target.0, target.1);
        // Wonder Room's onModifyMove: a defense used to attack (Body Press) becomes the other
        // one, whose value calculateStat then swaps back; the defending stat keeps its stage
        // but takes the other's value.
        let atk = match effects.offensive_stat {
            Some(defense @ (stat::DEF | stat::SPD)) => self.wonder_room_stat(defense),
            Some(atk) => atk,
            None if physical => stat::ATK,
            None => stat::SPA,
        };
        let def = effects
            .defensive_stat
            .unwrap_or(if physical { stat::DEF } else { stat::SPD });
        // Stat stages are indexed without HP.
        let mut atk_stage = attacker.boosts[atk - 1];
        let mut def_stage = defender.boosts[def - 1];
        if crit {
            atk_stage = atk_stage.max(0);
            def_stage = def_stage.min(0);
        }
        if effects.ignore_defensive {
            def_stage = 0;
        }
        // ModifyBoost: Unaware's onAnyModifyBoost.
        if self.unaware_ignores((side, user), target, true) {
            atk_stage = 0;
        }
        if self.unaware_ignores((side, user), target, false) {
            def_stage = 0;
        }
        let dex = Dex::get();
        let source_sheet = self.sheet(side, user);
        let attacker = if effects.offense_from_target {
            target
        } else {
            (side, user)
        };
        let source_types = self.types(side, user);
        let defender_types = self.types(target.0, target.1);
        let terrain = self.field.terrain;
        // Only the terrains ask whether the Pokémon are grounded (each use below needs one up).
        let terrain_up = terrain != Terrain::None;
        let user_grounded = terrain_up && self.grounded(side, user);
        let target_grounded = terrain_up && self.grounded(target.0, target.1);
        // Grassy Terrain's and Misty Terrain's weakening skips a semi-invulnerable target.
        let target_terrain_grounded = terrain_up && self.terrain_grounded(target.0, target.1);
        // basePowerCallback and onModifyMove: Triple Axel 20, 40, then 60; Rising Voltage doubled
        // on a grounded target in Electric Terrain; Terrain Pulse doubled in any terrain; Weather
        // Ball doubled in any weather; and the HP, stat, weight and status formulas.
        let base = u32::from(data.base_power);
        let (user_mon, target_mon) = (*self.mon(side, user), *self.mon(target.0, target.1));
        let (user_hp, user_max) = (u32::from(user_mon.hp), u32::from(user_mon.max_hp()));
        // getStat('spe'): the action speed without Trick Room's inversion.
        let speed = |b: &Battle, (s, p): (usize, u8)| b.action_speed(s, p).unsigned_abs();
        // weighthg: a transformed Pokémon weighs what its target does. ModifyWeight: Heavy Metal
        // doubles it, Light Metal halves it (rounded down); getWeight makes it at least 1.
        let weight = |b: &Battle, (s, p): (usize, u8)| {
            let weight = dex.species(b.species_of(s, p)).weight_hg;
            match b.breakable_ability(s, p) {
                Ability::HeavyMetal => 2 * weight,
                Ability::LightMetal => weight / 2,
                _ => weight,
            }
            .max(1)
        };
        let mut base_power = match data.script {
            Script::TripleAxel => 20 * u32::from(hit_number),
            Script::RisingVoltage if terrain == Terrain::Electric && target_grounded => 2 * base,
            Script::TerrainPulse
                if terrain != Terrain::None && self.move_user_grounded(side, user) =>
            {
                2 * base
            }
            Script::WeatherBall if self.move_weather() != Weather::None => 2 * base,
            Script::Hex if target_mon.status != Status::None => 2 * base,
            Script::Acrobatics if user_mon.item().is_none() => 2 * base,
            // Fling's onPrepareHit: the thrown item's power.
            Script::Fling => user_mon
                .item()
                .and_then(|id| dex.item(id).fling.as_ref())
                .map_or(0, |f| u32::from(f.base_power)),
            Script::Payback
                if !self.newly_switched(target.0, target.1)
                    && !self.will_move(target.0, target.1) =>
            {
                2 * base
            }
            Script::Assurance if defender.hurt > 1 => 2 * base,
            Script::Avalanche
                if source.damaged_by & ActiveState::attacker_bit(target.0, target.1) != 0 =>
            {
                2 * base
            }
            Script::StompingTantrum if source.move_result_last_turn() == MoveResult::Failure => {
                2 * base
            }
            // Spit Up's basePowerCallback: 100 per Stockpile layer.
            Script::SpitUp => 100 * u32::from(source.volatiles.assorted.stockpile().0),
            Script::RageFist => {
                (base + 50 * u32::from(self.mon(side, user).times_attacked())).min(350)
            }
            Script::LastRespects => base + 50 * u32::from(self.sides[side].total_fainted),
            Script::Round if after_round => 2 * base,
            Script::BeatUp => u32::from(beat_up[usize::from(hit_number) - 1]),
            Script::StoredPower => {
                let raised: i32 = source.boosts.iter().map(|&b| i32::from(b.max(0))).sum();
                base + 20 * raised as u32
            }
            Script::Reversal => match (user_hp * 48 / user_max).max(1) {
                ..2 => 200,
                2..5 => 150,
                5..10 => 100,
                10..17 => 80,
                17..33 => 40,
                _ => 20,
            },
            // Floating point, then clampIntRange: floored, at least 1.
            Script::Eruption => (base * user_hp / user_max).max(1),
            Script::HardPress | Script::CrushGrip => {
                let top = if data.script == Script::CrushGrip {
                    120
                } else {
                    100
                };
                let ratio = u32::from(target_mon.hp) * 4096 / u32::from(target_mon.max_hp());
                ((top * 100 * ratio + 2047) / 4096 / 100).max(1)
            }
            Script::GyroBall => (25 * speed(self, target) / speed(self, (side, user)) + 1).min(150),
            Script::ElectroBall => {
                let ratio = speed(self, (side, user)) / speed(self, target);
                [40, 60, 80, 120, 150][ratio.min(4) as usize]
            }
            Script::LowKick => match weight(self, target) {
                2000.. => 120,
                1000.. => 100,
                500.. => 80,
                250.. => 60,
                100.. => 40,
                _ => 20,
            },
            Script::HeavySlam => {
                let (mine, theirs) = (weight(self, (side, user)), weight(self, target));
                match (1..=5).rev().find(|&k| mine >= theirs * k) {
                    Some(5) => 120,
                    Some(4) => 100,
                    Some(3) => 80,
                    Some(2) => 60,
                    _ => 40,
                }
            }
            _ => base,
        };
        // BasePower: the handlers chain in priority order (onBasePowerPriority).
        // - The user's ability: Technician (30) on a move of 60 power or less; Rivalry (24): 1.25
        //   against the same gender, 0.75 against the other; Iron Fist, the -ate abilities and
        //   Reckless (23); Tough Claws, Sheer Force, Analytic (no one else left to move), Sand
        //   Force and Supreme Overlord (21); Strong Jaw, Mega Launcher and Sharpness (19); Punk
        //   Rock (7): 5325/4096 for a sound move.
        // - Steely Spirit (onAllyBasePower, 22) from the user and each ally: 1.5 for Steel moves.
        // - Fairy Aura (onAnyBasePower, 20) from any Pokémon, once: 5448/4096 for a Fairy move at
        //   another Pokémon.
        // - The target's Dry Skin (onSourceBasePower, 17): 1.25 for a Fire move.
        // - The item: Muscle Band and Wise Glasses (16) for their category, the type boosters
        //   (15) for their type.
        // - The gem (14): 5325/4096; Helping Hand (10): 1.5, times 1.5 again for each restart;
        //   Charge (9): double for an Electric move.
        // - The terrain (6): a grounded user's matching type 5325/4096; Earthquake and Bulldoze
        //   on a grounded target in Grassy Terrain, or Dragon moves in Misty Terrain, 0.5.
        // - The move's own (0, first among equals as the event's source effect).
        let user_ability = self.ability(side, user);
        let own_ability_modifier = |b: &Battle| -> Option<calc::Modifier> {
            let flag = |f: &str| data.flags.has(f);
            match user_ability {
                Ability::Technician if base_power <= 60 => Some(calc::MOD_1_5),
                Ability::Rivalry => {
                    let (a, d) = (user_mon.gender(), target_mon.gender());
                    (a != Gender::Genderless && d != Gender::Genderless).then_some(if a == d {
                        5120
                    } else {
                        3072
                    })
                }
                Ability::IronFist if flag("punch") => Some(4915),
                Ability::Aerilate
                | Ability::Pixilate
                | Ability::Refrigerate
                | Ability::Dragonize
                    if b.type_changer_boosted(side, user, data) =>
                {
                    Some(4915)
                }
                Ability::Reckless if effects.recoil.is_some() || data.script == Script::Crash => {
                    Some(4915)
                }
                // A physical Shell Side Arm makes contact too (its onModifyMove).
                Ability::ToughClaws
                    if flag("contact") || data.script == Script::ShellSideArm && physical =>
                {
                    Some(5325)
                }
                Ability::SheerForce
                    if b.sheer_force(side, user, data) || has_sheer_force_boost(data) =>
                {
                    Some(5325)
                }
                Ability::Analytic => {
                    // getAllActive: fainted Pokémon are left out (one at 0 HP still counts).
                    let others = (0..2).flat_map(|s| {
                        b.sides[s].active[..b.active_per_side()]
                            .iter()
                            .flatten()
                            .map(move |&p| (s, p))
                    });
                    let last = others
                        .filter(|&t| t != (side, user) && !b.mon(t.0, t.1).fainted())
                        .all(|(s, p)| !b.will_move(s, p));
                    last.then_some(5325)
                }
                Ability::SandForce
                    if b.weather() == Weather::Sand
                        && matches!(move_type, Some(Type::Rock | Type::Ground | Type::Steel)) =>
                {
                    Some(5325)
                }
                Ability::SupremeOverlord => {
                    let fallen = b.st(side, user).ability_state;
                    (fallen > 0).then(|| [4096, 4506, 4915, 5325, 5734, 6144][usize::from(fallen)])
                }
                Ability::StrongJaw if flag("bite") => Some(calc::MOD_1_5),
                Ability::MegaLauncher if flag("pulse") => Some(calc::MOD_1_5),
                Ability::Sharpness if flag("slicing") => Some(calc::MOD_1_5),
                Ability::PunkRock if flag("sound") => Some(5325),
                // Champions' Toxic Boost: double (1.5 in the mainline games) for a poisoned user.
                Ability::ToxicBoost
                    if physical && matches!(user_mon.status, Status::Poison | Status::Toxic) =>
                {
                    Some(2 * calc::MOD_1)
                }
                _ => None,
            }
        };
        let mut handlers: Handlers<BasePower> = Handlers::new();
        let own_ability_priority = match source.ability {
            Ability::Technician => Some(30),
            Ability::Rivalry => Some(24),
            Ability::IronFist
            | Ability::Aerilate
            | Ability::Pixilate
            | Ability::Refrigerate
            | Ability::Dragonize
            | Ability::Reckless => Some(23),
            Ability::ToughClaws
            | Ability::SheerForce
            | Ability::Analytic
            | Ability::SandForce
            | Ability::SupremeOverlord => Some(21),
            Ability::StrongJaw
            | Ability::MegaLauncher
            | Ability::Sharpness
            | Ability::ToxicBoost => Some(19),
            Ability::PunkRock => Some(7),
            _ => None,
        };
        if let Some(priority) = own_ability_priority {
            let effect = BasePower::Chain(own_ability_modifier(self));
            handlers.push(self.handler((side, user), priority, sub_order::ABILITY, effect));
        }
        for (s, p) in self.live_actives(side) {
            if self.st(s, p).ability == Ability::SteelySpirit {
                let applies =
                    self.ability(s, p) == Ability::SteelySpirit && move_type == Some(Type::Steel);
                let effect = BasePower::Chain(applies.then_some(calc::MOD_1_5));
                handlers.push(self.handler((s, p), 22, sub_order::ABILITY, effect));
            }
        }
        let mut aura = move_type == Some(Type::Fairy)
            && data.category != Category::Status
            && target != (side, user);
        for (s, p) in (0..2).flat_map(|s| self.live_actives(s)) {
            if self.st(s, p).ability == Ability::FairyAura {
                let applies = aura && self.ability(s, p) == Ability::FairyAura;
                aura &= !applies;
                let effect = BasePower::Chain(applies.then_some(5448));
                handlers.push(self.handler((s, p), 20, sub_order::ABILITY, effect));
            }
        }
        if self.st(target.0, target.1).ability == Ability::DrySkin {
            let applies = move_type == Some(Type::Fire)
                && self.breakable_ability(target.0, target.1) == Ability::DrySkin;
            let effect = BasePower::Chain(applies.then_some(5120));
            handlers.push(self.handler(target, 17, sub_order::ABILITY, effect));
        }
        let item_priority = match self.held_item(side, user) {
            ItemEffect::CategoryBoost(_) => Some(16),
            ItemEffect::TypeBoost(_) => Some(15),
            _ => None,
        };
        if let Some(priority) = item_priority {
            let next = match self.item(side, user) {
                ItemEffect::CategoryBoost(Category::Physical) if physical => Some(4505),
                ItemEffect::CategoryBoost(Category::Special) if !physical => Some(4505),
                ItemEffect::TypeBoost(t) if move_type == Some(t) => Some(4915),
                _ => None,
            };
            handlers.push(self.handler(
                (side, user),
                priority,
                sub_order::ITEM,
                BasePower::Chain(next),
            ));
        }
        let volatiles = source.volatiles;
        if volatiles.one_turn.has(OneTurn::GEM) {
            let effect = BasePower::Chain(Some(5325));
            handlers.push(self.handler((side, user), 14, sub_order::CONDITION, effect));
        }
        if volatiles.one_turn.has(OneTurn::HELPING_HAND) {
            let multiplier = 1.5f64.powi(1 + i32::from(volatiles.helping_hand_restarts));
            let effect = BasePower::Chain(Some((multiplier * 4096.0) as calc::Modifier));
            handlers.push(self.handler((side, user), 10, sub_order::CONDITION, effect));
        }
        if volatiles.assorted.charge() {
            let doubles = move_type == Some(Type::Electric);
            let effect = BasePower::Chain(doubles.then_some(2 * calc::MOD_1));
            handlers.push(self.handler((side, user), 9, sub_order::CONDITION, effect));
        }
        if terrain != Terrain::None {
            let terrain_modifier = match terrain {
                Terrain::Grassy
                    if ["earthquake", "bulldoze", "magnitude"].contains(&data.id.as_str())
                        && target_terrain_grounded =>
                {
                    Some(calc::MOD_0_5)
                }
                Terrain::Misty if move_type == Some(Type::Dragon) && target_terrain_grounded => {
                    Some(calc::MOD_0_5)
                }
                // Electric's and Psychic's boosts also skip a semi-invulnerable user (a Future
                // Sight landing while its user is in the air); Grassy's does not.
                Terrain::Electric
                    if move_type == Some(Type::Electric) && self.terrain_grounded(side, user) =>
                {
                    Some(5325)
                }
                Terrain::Grassy if move_type == Some(Type::Grass) && user_grounded => Some(5325),
                Terrain::Psychic
                    if move_type == Some(Type::Psychic) && self.terrain_grounded(side, user) =>
                {
                    Some(5325)
                }
                _ => None,
            };
            let effect = BasePower::Chain(terrain_modifier);
            handlers.push(Handler::unheld(6, sub_order::FIELD_CONDITION, effect));
        }
        handlers.push(self.handler((side, user), 0, 0, BasePower::Move));
        self.sort_handlers(&mut handlers);
        let mut modifier = calc::MOD_1;
        for &h in &handlers {
            let next = match h.effect {
                BasePower::Chain(next) => next,
                BasePower::Move => self.move_base_power(side, user, data, target),
            };
            if let Some(next) = next {
                modifier = calc::chain_modify(modifier, next);
            }
        }
        if modifier != calc::MOD_1 {
            base_power = calc::modify(base_power, modifier);
        }
        // `if (!basePower) return 0`: a base power of 1 that a modifier halves (Eruption or Dragon
        // Energy from a Pokémon at very low HP, into Misty Terrain) rounds to 0, and the move does
        // no damage, with no stat calculation and no damage roll.
        if base_power == 0 {
            return 0;
        }
        // calculateStat for the attacking stat (for the user, even with Foul Play), then the
        // defending one: each runs ModifyBoost.
        self.unaware_ties((side, user));
        self.unaware_ties(target);
        let attack = calc::boosted_stat(
            self.stored_stat(attacker.0, attacker.1, self.wonder_room_stat(atk)),
            atk_stage,
        );
        // ModifyAtk or ModifySpA, by the move's category (ModifyAtk even for Body Press), on the
        // user even for Foul Play:
        // - The target's ability (onSourceModifyAtk 6, onSourceModifySpA 5; Water Bubble 5 for
        //   both): Thick Fat halves Fire and Ice moves, Heatproof and Water Bubble Fire moves,
        //   Purifying Salt Ghost moves.
        // - The user's ability (5): Hustle modifies the stat itself; Huge Power and Pure Power
        //   double Attack, Guts makes it 1.5 with a status; Blaze, Overgrow, Torrent and Swarm
        //   1.5 for their type at a third of max HP or less; Champions' Fire Mane 1.5 for Fire
        //   moves at any HP; Stakeout doubles against a Pokémon that switched in this turn;
        //   Solar Power 1.5 Special Attack in sun, Plus and Minus with an ally that has either.
        //   Transistor's (5) 5325/4096 for an Electric move; Dragon's Maw's (5) 1.5 for a Dragon
        //   move. Water Bubble's own (0) doubles a Water move.
        // - Flash Fire's volatile (5): 1.5 for a Fire move while the user has Flash Fire.
        // - Light Ball (1) doubles a Pikachu's.
        let mut handlers: Handlers<StatModifier> = Handlers::new();
        let target_priority = match self.st(target.0, target.1).ability {
            Ability::ThickFat | Ability::Heatproof | Ability::PurifyingSalt => {
                Some(if physical { 6 } else { 5 })
            }
            Ability::WaterBubble => Some(5),
            _ => None,
        };
        if let Some(priority) = target_priority {
            let halves = matches!(
                (self.breakable_ability(target.0, target.1), move_type),
                (Ability::ThickFat, Some(Type::Fire | Type::Ice))
                    | (Ability::Heatproof | Ability::WaterBubble, Some(Type::Fire))
                    | (Ability::PurifyingSalt, Some(Type::Ghost))
            );
            let effect = StatModifier::chain_if(halves, calc::MOD_0_5);
            handlers.push(self.handler(target, priority, sub_order::ABILITY, effect));
        }
        let user_priority = match source.ability {
            Ability::FireMane
            | Ability::Blaze
            | Ability::Overgrow
            | Ability::Torrent
            | Ability::Swarm
            | Ability::Stakeout => Some(5),
            Ability::Guts | Ability::HugePower | Ability::PurePower | Ability::Hustle
                if physical =>
            {
                Some(5)
            }
            Ability::SolarPower | Ability::Plus | Ability::Minus if !physical => Some(5),
            Ability::WaterBubble => Some(0),
            Ability::Transistor | Ability::DragonsMaw => Some(5),
            Ability::SlowStart if physical => Some(5),
            _ => None,
        };
        // Plus's and Minus's: an ally (with HP) has Plus or Minus (looked for only for them).
        let plus_ally = || {
            self.live_actives(side).iter().any(|&(s, p)| {
                p != user
                    && (self.has_ability(s, p, Ability::Plus)
                        || self.has_ability(s, p, Ability::Minus))
            })
        };
        if let Some(priority) = user_priority {
            let pinch = |t: Type| move_type == Some(t) && 3 * user_hp <= user_max;
            let effect = match user_ability {
                Ability::Hustle if physical => StatModifier::Modify(calc::MOD_1_5),
                // Slow Start's: half Attack (a physical move) while its counter runs.
                Ability::SlowStart if physical && source.ability_state > 0 => {
                    StatModifier::Chain(calc::MOD_0_5)
                }
                Ability::HugePower | Ability::PurePower if physical => {
                    StatModifier::Chain(2 * calc::MOD_1)
                }
                Ability::Guts if physical && user_mon.status != Status::None => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::Blaze if pinch(Type::Fire) => StatModifier::Chain(calc::MOD_1_5),
                Ability::Overgrow if pinch(Type::Grass) => StatModifier::Chain(calc::MOD_1_5),
                Ability::Torrent if pinch(Type::Water) => StatModifier::Chain(calc::MOD_1_5),
                Ability::Swarm if pinch(Type::Bug) => StatModifier::Chain(calc::MOD_1_5),
                Ability::FireMane if move_type == Some(Type::Fire) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::Stakeout if self.newly_switched(target.0, target.1) => {
                    StatModifier::Chain(2 * calc::MOD_1)
                }
                Ability::SolarPower if !physical && self.weather() == Weather::Sun => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::Plus | Ability::Minus if !physical && plus_ally() => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::WaterBubble if move_type == Some(Type::Water) => {
                    StatModifier::Chain(2 * calc::MOD_1)
                }
                Ability::Transistor if move_type == Some(Type::Electric) => {
                    StatModifier::Chain(5325)
                }
                Ability::DragonsMaw if move_type == Some(Type::Dragon) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                _ => StatModifier::None,
            };
            handlers.push(self.handler((side, user), priority, sub_order::ABILITY, effect));
        }
        // The flashfire volatile's (the champions mod's, 7aa073fb2: the base priority 5, and no
        // check of the user's ability): 1.5 for a Fire move.
        if source.volatiles.flash_fire() {
            let effect = StatModifier::chain_if(move_type == Some(Type::Fire), calc::MOD_1_5);
            handlers.push(self.handler((side, user), 5, sub_order::CONDITION, effect));
        }
        if self.held_item(side, user) == ItemEffect::LightBall {
            let doubles = self.item(side, user) == ItemEffect::LightBall
                && dex.species(source_sheet.species).base_species == "Pikachu";
            let effect = StatModifier::chain_if(doubles, 2 * calc::MOD_1);
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        // Choice Band's onModifyAtk and Choice Specs' onModifySpA (1): 1.5.
        if matches!(
            self.held_item(side, user),
            ItemEffect::ChoiceBand | ItemEffect::ChoiceSpecs
        ) {
            let applies = match self.item(side, user) {
                ItemEffect::ChoiceBand => physical,
                ItemEffect::ChoiceSpecs => !physical,
                _ => false,
            };
            let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        let attack = self.run_stat_event(attack, handlers);
        let defense = calc::boosted_stat(
            self.stored_stat(target.0, target.1, self.wonder_room_stat(def)),
            def_stage,
        );
        // ModifyDef or ModifySpD, by the stat used (Psyshock's runs ModifyDef):
        // - Sandstorm's (onModifySpD, 10) and snow's (onModifyDef, 10) make a Rock type's
        //   Special Defense, or an Ice type's Defense, 1.5 times as high.
        // - The target's ability (onModifyDef, 6): Fur Coat doubles Defense, Marvel Scale makes it
        //   1.5 with a status, Grass Pelt 1.5 in Grassy Terrain.
        let mut handlers: Handlers<StatModifier> = Handlers::new();
        let weather_type = match self.field.weather {
            Weather::Sand if def == stat::SPD => Some(Type::Rock),
            Weather::Snow if def == stat::DEF => Some(Type::Ice),
            _ => None,
        };
        if let Some(t) = weather_type {
            // The weather condition's own handler: Mega Sol turns it into sun.
            let applies = self.move_weather() == self.field.weather && defender_types.contains(&t);
            let effect = StatModifier::modify_if(applies, calc::MOD_1_5);
            handlers.push(Handler::unheld(10, sub_order::FIELD_CONDITION, effect));
        }
        if def == stat::DEF
            && matches!(
                self.st(target.0, target.1).ability,
                Ability::FurCoat | Ability::MarvelScale | Ability::GrassPelt
            )
        {
            let effect = match self.breakable_ability(target.0, target.1) {
                Ability::FurCoat => StatModifier::Chain(2 * calc::MOD_1),
                Ability::MarvelScale if target_mon.status != Status::None => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::GrassPelt if terrain == Terrain::Grassy => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                _ => StatModifier::None,
            };
            handlers.push(self.handler(target, 6, sub_order::ABILITY, effect));
        }
        // Assault Vest's onModifySpD (1): 1.5.
        if self.held_item(target.0, target.1) == ItemEffect::AssaultVest {
            let applies =
                def == stat::SPD && self.item(target.0, target.1) == ItemEffect::AssaultVest;
            let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
            handlers.push(self.handler(target, 1, sub_order::ITEM, effect));
        }
        let defense = self.run_stat_event(defense, handlers);
        let roll = self.rng.random(16);
        // WeatherModifyDamage: rain and sun strengthen Water or Fire moves and weaken the other.
        // Mega Sol's handler (priority 1) runs sun's and ends the event.
        let weather = match (self.move_weather(), move_type) {
            (Weather::Rain, Some(Type::Water)) | (Weather::Sun, Some(Type::Fire)) => calc::MOD_1_5,
            (Weather::Rain, Some(Type::Fire)) | (Weather::Sun, Some(Type::Water)) => calc::MOD_0_5,
            _ => calc::MOD_1,
        };
        // runEffectiveness, type by type: Freeze-Dry's onEffectiveness makes Water weak to it, and
        // Flying Press's adds Flying's matchup.
        // Iron Ball's onEffectiveness: a Ground move is neutral on each type of a Flying holder
        // (unless already grounded by Ingrain, Smack Down or Gravity).
        let iron_ball = move_type == Some(Type::Ground)
            && self.item(target.0, target.1) == ItemEffect::IronBall
            && defender_types.contains(&Type::Flying)
            && !defender.volatiles.lingering.ingrain()
            && !defender.volatiles.smack_down()
            && self.field.gravity == 0;
        let effectiveness: i8 = move_type
            .filter(|_| !iron_ball && !disguised)
            .map_or(0, |t| {
                let chart = &dex.type_chart;
                defender_types
                    .iter()
                    .map(|&d| match data.script {
                        Script::FreezeDry if d == Type::Water => 1,
                        Script::FlyingPress => {
                            chart.effectiveness(t, &[d]) + chart.effectiveness(Type::Flying, &[d])
                        }
                        _ => chart.effectiveness(t, &[d]),
                    })
                    .sum()
            });
        if effectiveness > 0 {
            self.st_mut(target.0, target.1).item_data |= SUPER_EFFECTIVE;
        }
        let modify_damage = self.modify_damage(used, target, crit, effectiveness.clamp(-6, 6));
        calc::damage(&DamageInput {
            level: source_sheet.level,
            base_power,
            attack,
            defense,
            weather,
            spread,
            parental_bond_hit: used.parental_bond && hit_number > 1,
            protect_pierced: self.protect_pierced & (1 << (pokemon_code(target.0, target.1) - 1))
                != 0,
            crit,
            roll,
            // ModifySTAB: Adaptability makes STAB double.
            stab: if move_type.is_some_and(|t| source_types.contains(&t)) {
                if user_ability == Ability::Adaptability {
                    2 * calc::MOD_1
                } else {
                    calc::MOD_1_5
                }
            } else {
                calc::MOD_1
            },
            effectiveness,
            // Gen 6+: Facade ignores the burn's halving; so does a user with Guts.
            burned_physical: physical
                && self.mon(side, user).status == Status::Burn
                && data.script != Script::Facade
                && user_ability != Ability::Guts,
            screen: modify_damage,
        })
    }

    /// `runEvent('ModifyDamage')` for one hit: every handler is gathered (whether or not it
    /// applies), sorted by its holder's speed (screens, as side conditions, have none) then
    /// sub-order, ties shuffled, and the modifiers chain in that order.
    /// - The user's: its Metronome volatile's (sub-order 2; by how many times in a row the move
    ///   was used, double from 5), Sniper's (7: 1.5 on a critical hit), its item's (8: Life Orb,
    ///   and Expert Belt on a super-effective hit).
    /// - The target's (onSourceModifyDamage): Glaive Rush's, Minimize's (moves that stomp on
    ///   small targets) and Dig's or Dive's (Earthquake and Magnitude, or Surf and Whirlpool)
    ///   double (2); then its ability (7): Multiscale halves at full HP, Filter and Solid Rock
    ///   make a super-effective hit 0.75, Fluffy doubles Fire and halves contact, Punk Rock
    ///   halves sound, Aura Guard halves contact; then its item (8): a damage-reducing berry halves a super-effective hit
    ///   of its type (Chilan Berry: any Normal hit) not taken by a Substitute, if the target
    ///   eats it (`eatItem`, when its handler runs: Unnerve can stop it).
    /// - Friend Guard's (onAnyModifyDamage, 7), from any live holder: 0.75 against its allies.
    /// - The screens' (4), on either side: Reflect, Light Screen or Aurora Veil's modifier.
    pub(super) fn modify_damage(
        &mut self,
        used: MoveUse,
        target: (usize, u8),
        crit: bool,
        effectiveness: i8,
    ) -> calc::Modifier {
        use DamageModifier::{Fixed, ResistBerry, RipenWeaken};
        let MoveUse {
            side, user, data, ..
        } = used;
        let move_type = used.move_type;
        let source = self.st(side, user);
        let defender = self.st(target.0, target.1);
        let mut handlers: Handlers<DamageModifier> = Handlers::new();
        let attacker = (side, user);
        if source.volatiles.assorted.metronome() {
            let boost =
                [4096, 4915, 5734, 6553, 7372, 8192][usize::from(source.metronome.count.min(5))];
            handlers.push(self.handler(attacker, 0, sub_order::CONDITION, Fixed(boost)));
        }
        if source.ability == Ability::Sniper {
            let applies = crit && self.ability(side, user) == Ability::Sniper;
            let modifier = if applies { calc::MOD_1_5 } else { calc::MOD_1 };
            handlers.push(self.handler(attacker, 0, sub_order::ABILITY, Fixed(modifier)));
        }
        let item = self.item(side, user);
        let item_modifier = match self.held_item(side, user) {
            ItemEffect::LifeOrb => Some(if item == ItemEffect::LifeOrb {
                5324
            } else {
                calc::MOD_1
            }),
            ItemEffect::ExpertBelt => {
                Some(if item == ItemEffect::ExpertBelt && effectiveness > 0 {
                    4915
                } else {
                    calc::MOD_1
                })
            }
            _ => None,
        };
        if let Some(modifier) = item_modifier {
            handlers.push(self.handler(attacker, 0, sub_order::ITEM, Fixed(modifier)));
        }
        let hiding = self.semi_invulnerable(target.0, target.1);
        let doubled = |applies: bool| {
            if applies {
                2 * calc::MOD_1
            } else {
                calc::MOD_1
            }
        };
        if defender.volatiles.glaive_rush() {
            handlers.push(self.handler(target, 0, sub_order::CONDITION, Fixed(doubled(true))));
        }
        if defender.volatiles.assorted.minimize() {
            let modifier = doubled(data.flags.has("minimize"));
            handlers.push(self.handler(target, 0, sub_order::CONDITION, Fixed(modifier)));
        }
        if let Some(state @ ("fly" | "dig" | "dive")) = hiding {
            let applies = state == "dig" && matches!(data.id.as_str(), "earthquake" | "magnitude")
                || state == "dive" && matches!(data.id.as_str(), "surf" | "whirlpool");
            handlers.push(self.handler(target, 0, sub_order::CONDITION, Fixed(doubled(applies))));
        }
        if matches!(
            defender.ability,
            Ability::Multiscale
                | Ability::Filter
                | Ability::SolidRock
                | Ability::Fluffy
                | Ability::PunkRock
                | Ability::AuraGuard
        ) {
            let target_mon = self.mon(target.0, target.1);
            let modifier = match self.breakable_ability(target.0, target.1) {
                Ability::Multiscale if target_mon.hp >= target_mon.max_hp() => calc::MOD_0_5,
                Ability::Filter | Ability::SolidRock if effectiveness > 0 => calc::MOD_0_75,
                Ability::Fluffy => {
                    let mut modifier = calc::MOD_1;
                    if move_type == Some(Type::Fire) {
                        modifier *= 2;
                    }
                    if self.makes_contact(side, user, data, used.physical) {
                        modifier /= 2;
                    }
                    modifier
                }
                Ability::PunkRock if data.flags.has("sound") => calc::MOD_0_5,
                Ability::AuraGuard if self.makes_contact(side, user, data, used.physical) => {
                    calc::MOD_0_5
                }
                _ => calc::MOD_1,
            };
            handlers.push(self.handler(target, 0, sub_order::ABILITY, Fixed(modifier)));
        }
        if let ItemEffect::Berry(Berry::Resist(t)) = self.held_item(target.0, target.1) {
            let applies = self.item(target.0, target.1) == ItemEffect::Berry(Berry::Resist(t))
                && move_type == Some(t)
                && (t == Type::Normal || effectiveness > 0)
                && (defender.volatiles.substitute == 0 || self.bypasses_sub(side, user, data));
            let effect = if applies {
                ResistBerry
            } else {
                Fixed(calc::MOD_1)
            };
            handlers.push(self.handler(target, 0, sub_order::ITEM, effect));
        }
        // Ripen's onSourceModifyDamage (priority -1): after a damage-halving berry it ate
        // (`berryWeaken`), the damage halves again, once.
        if defender.ability == Ability::Ripen {
            handlers.push(self.handler(target, -1, sub_order::ABILITY, RipenWeaken));
        }
        for (s, p) in (0..2).flat_map(|s| self.live_actives(s)) {
            let state = self.st(s, p);
            if state.ability == Ability::FriendGuard && !self.mon(s, p).fainted() {
                let applies = s == target.0
                    && p != target.1
                    && self.breakable_ability(s, p) == Ability::FriendGuard;
                let modifier = if applies { calc::MOD_0_75 } else { calc::MOD_1 };
                handlers.push(self.handler((s, p), 0, sub_order::ABILITY, Fixed(modifier)));
            }
        }
        // The screens' (onAnyModifyDamage, side conditions), on either side: at most one applies,
        // so it goes with the first of them.
        let mut screen = Some(self.screen_modifier(used, target, crit));
        for s in &self.sides {
            for turns in [s.reflect, s.light_screen, s.aurora_veil] {
                if turns > 0 {
                    let modifier = screen.take().unwrap_or(calc::MOD_1);
                    handlers.push(Handler::unheld(
                        0,
                        sub_order::SIDE_CONDITION,
                        Fixed(modifier),
                    ));
                }
            }
        }
        self.sort_handlers(&mut handlers);
        let mut modifier = calc::MOD_1;
        for &h in &handlers {
            let next = match h.effect {
                Fixed(next) => next,
                ResistBerry if self.eat_item(target.0, target.1, false) => calc::MOD_0_5,
                ResistBerry => calc::MOD_1,
                RipenWeaken => {
                    if self.ability(target.0, target.1) == Ability::Ripen
                        && self.st(target.0, target.1).ability_state != 0
                    {
                        self.st_mut(target.0, target.1).ability_state = 0;
                        calc::MOD_0_5
                    } else {
                        calc::MOD_1
                    }
                }
            };
            modifier = calc::chain_modify(modifier, next);
        }
        modifier
    }
}

/// A ModifyDamage handler's effect: a modifier known when the handlers are gathered, or a
/// damage-reducing berry's, which depends on whether the target eats it when its turn comes.
#[derive(Clone, Copy)]
enum DamageModifier {
    Fixed(calc::Modifier),
    ResistBerry,
    RipenWeaken,
}

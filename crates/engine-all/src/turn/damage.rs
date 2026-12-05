//! The damage calculation (`getDamage`) and its modifier events.

use super::*;
use crate::dex::SpeciesItem;

/// A BasePower handler, as gathered in [`Battle::get_damage`].
#[derive(Debug, Clone, Copy)]
enum BasePower {
    /// Chains this modifier, if any.
    Chain(Option<calc::Modifier>),
    /// The move's own onBasePower, worked out when it runs (Fickle Beam rolls).
    Move,
    /// Technician's: 1.5 when the power with the modifier so far (`basePowerAfterMultiplier`)
    /// is 60 or less (gen 7's runs after Battery's and the others above 19).
    Technician,
    /// `rolloutstorage`'s: the move's base power (at least 1) doubled for each contact hit it
    /// kept, and again under Defense Curl, in place of the power so far; it then ends.
    RolloutStorage,
}

impl Battle {
    /// Gen 6's Soul Dew raises its holder's stats: held (suppressed or not) by Latias or Latios
    /// (`baseSpecies.num` 380 or 381).
    fn soul_dew_stats(&self, side: usize, pokemon: u8) -> bool {
        self.rules.generation <= 6
            && self.held_item(side, pokemon) == ItemEffect::SpeciesBoost(SpeciesItem::Lati)
            && {
                let dex = self.dex();
                let base = self
                    .mon(side, pokemon)
                    .base_species(dex, self.sheet(side, pokemon));
                matches!(dex.species(base).base_species.as_str(), "Latias" | "Latios")
            }
    }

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
            // Gen 5's doubles screens: 2703/4096 (data/mods/gen5/moves.ts).
            if self.rules.generation <= 5 {
                2703
            } else {
                2732
            }
        } else {
            calc::MOD_0_5
        }
    }

    /// The move's own onBasePower: Grav Apple 1.5 under Gravity; Expanding Force and Misty
    /// Explosion 1.5 from a grounded user in their terrain; Facade doubled with a status other
    /// than sleep; Venoshock and Barb Barrage doubled on a poisoned target; Lash Out doubled after
    /// the user's stats fell this turn; Knock Off 1.5 against a target holding an item (suppressed
    /// or not); Solar Beam and Solar Blade halved in rain, sandstorm or snow; Fickle Beam doubled
    /// 3 times in 10 (it rolls each time); Brine doubled against a target at half its max HP or
    /// less; Collision Course and Electro Drift 5461/4096 when super effective
    /// (`runEffectiveness`, here `effectiveness`); Psyblade 1.5 in Electric Terrain (grounded
    /// or not); Retaliate doubled after a faint on its side last turn; Fusion Bolt and Fusion
    /// Flare doubled when the other was this turn's last move to work.
    fn move_base_power(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
        effectiveness: i8,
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
            Script::LashOut if self.st(side, user).stats_lowered => Some(2 * calc::MOD_1),
            // Knock Off's onBasePower: 1.5x unless the item's TakeItem keeps it (a Mega Stone).
            // Gen 5's has none (data/mods/gen5/moves.ts).
            Script::KnockOff
                if self.rules.generation >= 6
                    && target_mon
                        .item()
                        .is_some_and(|item| !self.item_stays_with(item, target)) =>
            {
                Some(calc::MOD_1_5)
            }
            Script::TwoTurn
                if matches!(data.id.as_str(), "solarbeam" | "solarblade")
                    && matches!(
                        self.weather_of((side, user), true).base(),
                        Weather::Rain | Weather::Sand | Weather::Snow | Weather::Hail
                    ) =>
            {
                Some(calc::MOD_0_5)
            }
            Script::FickleBeam if fickle => Some(2 * calc::MOD_1),
            Script::Brine if 2 * u32::from(target_mon.hp) <= u32::from(target_mon.max_hp()) => {
                Some(2 * calc::MOD_1)
            }
            Script::SuperEffectiveBoost if effectiveness > 0 => Some(5461),
            Script::Psyblade if terrain == Terrain::Electric => Some(calc::MOD_1_5),
            Script::Retaliate if self.sides[side].fainted_last_turn => Some(2 * calc::MOD_1),
            Script::Fusion
                if self.field.last_successful_move.is_some_and(|id| {
                    let other = if data.id == "fusionbolt" {
                        "fusionflare"
                    } else {
                        "fusionbolt"
                    };
                    self.dex().move_data(id).id == other
                }) =>
            {
                Some(2 * calc::MOD_1)
            }
            _ => None,
        }
    }

    /// Fury Cutter's basePowerCallback: addVolatile('furycutter') on the move's first hit (its
    /// onRestart doubles the multiplier, up to 4; Parental Bond's second hit leaves it), then
    /// its 40 power times the multiplier, at most 160.
    /// Gen 3's tryMoveHit sets no `move.hit` for a single-hit move, so `move.hit === 1` never
    /// holds there: only a user without the volatile gets it (its onHit adds it again).
    pub(super) fn fury_cutter_power(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        hit: u8,
    ) -> u32 {
        if hit == 1 && self.rules.generation > 3
            || self.st(side, user).volatiles.repeats.fury_cutter() == 0
        {
            self.add_volatile((side, user), "furycutter", (side, user));
        }
        let multiplier = self
            .st(side, user)
            .volatiles
            .repeats
            .fury_multiplier()
            .max(1);
        (u32::from(data.base_power) * u32::from(multiplier)).clamp(1, 160)
    }

    /// Rollout's basePowerCallback: its power doubles for each contact hit `rollout` counted
    /// (`contactHitCount`, which gen 7's Disguise takes hits off); an awake
    /// user counts this one, which keeps it locked in (duration 2) until the fifth; Defense
    /// Curl's volatile doubles the power again.
    pub(super) fn rollout_power(&mut self, side: usize, user: u8, data: &MoveData) -> u32 {
        let asleep = self.mon(side, user).status == Status::Sleep;
        let volatiles = &mut self.st_mut(side, user).volatiles;
        let repeats = volatiles.repeats;
        let mut power = u32::from(data.base_power);
        if repeats.rollout() > 0 {
            let hits = repeats.rollout_hits();
            power <<= repeats.rollout_contact_hits();
            if !asleep {
                let hits = (hits + 1).min(7);
                let duration = if hits < 5 { 2 } else { repeats.rollout() };
                volatiles
                    .repeats
                    .set_rollout(duration, hits, repeats.rollout_slot());
            }
        }
        if volatiles.repeats.defense_curl() {
            power *= 2;
        }
        power
    }

    /// `getDamage` for one target: critical hit, then the damage formula with its roll.
    /// `getWeight`: weighthg (a transformed Pokémon weighs what its target does), then
    /// ModifyWeight: Heavy Metal doubles it, Light Metal halves it (rounded down), then Float
    /// Stone (an item's, after the ability's); at least 1.
    pub(super) fn get_weight(&self, s: usize, p: u8) -> u32 {
        let weight = self.weight_hg(s, p);
        let weight = match self.breakable_ability(s, p) {
            Ability::HeavyMetal => 2 * weight,
            Ability::LightMetal => weight / 2,
            _ => weight,
        };
        if self.item(s, p) == ItemEffect::FloatStone {
            weight / 2
        } else {
            weight
        }
        .max(1)
    }

    /// Psywave's damageCallback, `random(50, 151) * level / 100`, in hundredths of a point: a
    /// hit floors it (spreadDamage's clampIntRange), a Substitute takes it whole.
    pub(super) fn psywave_roll(&mut self, side: usize, user: u8) -> u32 {
        let level = u32::from(self.sheet(side, user).level);
        // Gen 2's damageCallback: random(1, level * 1.5), whole (data/mods/gen2/moves.ts).
        if self.rules.generation == 2 {
            return 100 * self.rng.random_range(1, level + level / 2);
        }
        self.rng.random_range(50, 151) * level
    }

    /// [`Battle::get_damage`] in hundredths of a point, as a Substitute takes it: Metal Burst's
    /// 1.5 times the damage taken and Psywave's roll are not whole numbers.
    pub(super) fn get_sub_damage(
        &mut self,
        used: MoveUse,
        target: (usize, u8),
        hit_number: u8,
    ) -> u32 {
        let (side, user, data) = (used.side, used.user, used.data);
        match data.script {
            Script::MetalBurst => {
                let taken = self.st(side, user).last_foe_hit().map_or(0, |h| h.damage());
                if taken > 0 {
                    150 * u32::from(taken)
                } else {
                    100
                }
            }
            Script::Psywave => {
                let target_bit = 1 << (target.0 * MAX_TEAM + usize::from(target.1));
                self.super_effective_hits &= !target_bit;
                self.psywave_roll(side, user)
            }
            _ => 100 * self.get_damage(used, target, hit_number),
        }
    }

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
        // (Set only by this call: see Battle::gen2_damage_failed.)
        self.gen2_damage_failed = false;
        // `getMoveHitData(move).typeMod`, which only the formula sets (see below).
        let target_bit = 1 << (target.0 * MAX_TEAM + usize::from(target.1));
        self.super_effective_hits &= !target_bit;
        // One-hit KOs and fixed damage skip the formula and its rolls.
        if effects.ohko.is_some() {
            // Gen 3's is the target's HP (battle-actions getDamage).
            if self.rules.generation == 3 {
                return u32::from(self.mon(target.0, target.1).hp);
            }
            return u32::from(self.mon(target.0, target.1).max_hp());
        }
        if self.move_fixed_damage > 0 {
            return u32::from(self.move_fixed_damage);
        }
        match effects.fixed_damage {
            Some(FixedDamage::Level) => return u32::from(self.sheet(side, user).level),
            Some(FixedDamage::Amount(hp)) => return u32::from(hp),
            None => {}
        }
        // damageCallback, also with no rolls. Fractions are floored, and damage is at least 1.
        let (user_hp, target_hp) = (self.mon(side, user).hp, self.mon(target.0, target.1).hp);
        // Of a Dynamaxed target's HP, the part before Dynamax (`getUndynamaxedHP`).
        let target_hp = self.undynamaxed_hp(target.0, target.1, target_hp);
        match data.script {
            Script::SuperFang => return u32::from(target_hp / 2).max(1),
            // spreadDamage makes a negative amount 1.
            Script::Endeavor => {
                return match i32::from(target_hp) - i32::from(user_hp) {
                    d if d < 0 => 1,
                    d => d as u32,
                };
            }
            // The user faints as it deals its HP.
            Script::FinalGambit => {
                self.faint(side, user);
                return u32::from(user_hp);
            }
            Script::Counter if self.rules.generation == 2 => {
                return self.gen2_counter(side, user, data);
            }
            Script::Counter => {
                return u32::from(self.st(side, user).volatiles.counter_damage).max(1);
            }
            // Guardian of Alola: 3/4 of the target's HP, rounded down; through the Protect family
            // (not Obstruct, Silk Trap nor Burning Bulwark) or Mat Block, a quarter of that,
            // rounded half down. At least 1.
            Script::GuardianOfAlola => {
                let hp75 = u32::from(target_hp) * 3 / 4;
                let shields = self.st(target.0, target.1).volatiles.one_turn;
                let protected = [
                    OneTurn::PROTECT,
                    OneTurn::BANEFUL_BUNKER,
                    OneTurn::KINGS_SHIELD,
                    OneTurn::SPIKY_SHIELD,
                ]
                .iter()
                .any(|&v| shields.has(v))
                    || self.sides[target.0].mat_block;
                return if protected { (hp75 + 1) / 4 } else { hp75 }.max(1);
            }
            Script::MetalBurst => {
                let damage = self.st(side, user).last_foe_hit().map_or(0, |h| h.damage());
                return (u32::from(damage) * 3 / 2).max(1);
            }
            Script::Psywave => return (self.psywave_roll(side, user) / 100).max(1),
            // Bide's unleashed hit: `damage`, twice what its volatile stored.
            Script::BideHit => return 2 * u32::from(self.st(side, user).volatiles.bide.total()),
            _ => {}
        }
        // Gen 2's getDamage (data/mods/gen2/scripts.ts) from the base power on.
        if self.rules.generation == 2 {
            return self.gen2_formula(used, target, hit_number);
        }
        // basePowerCallback, before the critical hit: Gyro Ball's and Electro Ball's getStat('spe')
        // for both Pokémon run ModifyBoost and ModifySpe; Fury Cutter's and Rollout's change their volatiles.
        if matches!(data.script, Script::GyroBall | Script::ElectroBall) {
            self.speed_stat_ties(target);
            self.speed_stat_ties((side, user));
        }
        let repeat_power = match data.script {
            Script::FuryCutter => Some(self.fury_cutter_power(side, user, data, hit_number)),
            Script::Rollout => Some(self.rollout_power(side, user, data)),
            _ => None,
        };
        // ModifyCritRatio: Focus Energy +2, Dragon Cheer +1 (+2 for a Dragon type), Scope Lens
        // +1, and Leek +2 for Farfetch'd and Sirfetch'd (by original species). The event runs
        // even for a move sure to crit: Laser Focus's handler ties with Focus Energy's or Dragon
        // Cheer's (the user's volatiles all), a shuffle that draws.
        let volatiles = self.st(side, user).volatiles;
        self.tie_draw(
            usize::from(volatiles.laser_focus > 0)
                + usize::from(volatiles.chi_strike > 0)
                + usize::from(volatiles.assorted.focus_energy())
                + usize::from(volatiles.assorted.dragon_cheer() > 0),
        );
        let crit = !self.move_no_crit
            && (effects.will_crit || {
                let assorted = self.st(side, user).volatiles.assorted;
                let item_bonus = match self.item(side, user) {
                    ItemEffect::ScopeLens | ItemEffect::RazorClaw => 1,
                    ItemEffect::Leek => {
                        let dex = self.dex();
                        let base = &dex.species(self.sheet(side, user).species).base_species;
                        2 * u8::from(matches!(
                            crate::dex::to_id(base).as_str(),
                            "farfetchd" | "sirfetchd"
                        ))
                    }
                    // Stick's: Farfetch'd only; Lucky Punch's: Chansey (`baseSpecies.name`).
                    ItemEffect::Stick => {
                        let dex = self.dex();
                        let base = &dex.species(self.sheet(side, user).species).base_species;
                        2 * u8::from(crate::dex::to_id(base) == "farfetchd")
                    }
                    ItemEffect::LuckyPunch => {
                        let dex = self.dex();
                        let base = self
                            .mon(side, user)
                            .base_species(dex, self.sheet(side, user));
                        2 * u8::from(dex.species(base).name == "Chansey")
                    }
                    _ => 0,
                };
                // Super Luck's onModifyCritRatio: +1.
                let ability_bonus = u8::from(self.ability(side, user) == Ability::SuperLuck);
                // G-Max Chi Strike's: + its layers.
                let bonus = 2 * u8::from(assorted.focus_energy())
                    + assorted.dragon_cheer()
                    + self.st(side, user).volatiles.chi_strike
                    + item_bonus
                    + ability_bonus;
                // Merciless's (an ability's, after the volatiles' and before the item's) sets the
                // ratio to 5 against a poisoned target: a critical hit (still drawn).
                let merciless = self.ability(side, user) == Ability::Merciless
                    && matches!(
                        self.mon(target.0, target.1).status,
                        Status::Poison | Status::Toxic
                    );
                // Laser Focus's (a volatile's) sets it to 5 too.
                let laser_focus = self.st(side, user).volatiles.laser_focus > 0;
                // Gens 5 and before clamp the ratio to 5, the others to 4.
                let top = if self.rules.generation <= 5 { 5 } else { 4 };
                let ratio = if merciless || laser_focus {
                    4
                } else {
                    (data.crit_ratio + bonus).min(top)
                };
                // Gen 6's table is [0, 16, 8, 2, 1], gen 5's [0, 16, 8, 4, 3, 2]
                // (sim/battle-actions.ts getDamage).
                let crit_odds = match self.rules.generation {
                    ..=5 => [0, 16, 8, 4, 3, 2][usize::from(ratio)],
                    6 => [0, 16, 8, 2, 1][usize::from(ratio)],
                    _ => CRIT_DENOMINATORS[usize::from(ratio)],
                };
                crit_odds > 0 && self.rng.chance(1, crit_odds)
            });
        // Disguise's onCriticalHit and onEffectiveness, while it is up and the hit is not on a
        // Substitute: no critical hit, and neutral on each type.
        // Ice Face's do the same against a physical move.
        let disguised = (self.disguised(target.0, target.1)
            || physical && self.ice_faced(target.0, target.1))
            && !(target != (side, user)
                && self.st(target.0, target.1).volatiles.substitute > 0
                && !self.bypasses_sub(side, user, data));
        // CriticalHit: Battle Armor and Shell Armor stop it.
        // Lucky Chant's (a side condition's) too.
        let crit = crit
            && !disguised
            && self.sides[target.0].lucky_chant == 0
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
        // Gen 4's confusion self-hit (getDamage(pokemon, pokemon, 40)): the defender is the
        // activePokemon, so an Unaware activeTarget ignores its Defense stages too.
        if self.unaware_ignores((side, user), target, false)
            || target == (side, user) && self.unaware_ignores((side, user), target, true)
        {
            def_stage = 0;
        }
        // Gen 4's Simple doubles each stage as calculateStat reads it.
        let atk_stage = self.read_stage((side, user), i32::from(atk_stage)) as i8;
        let def_stage = self.read_stage(target, i32::from(def_stage)) as i8;
        let dex = self.dex();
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
        // basePowerCallback and onModifyMove: Triple Axel 20, 40, then 60 (Triple Kick 10, 20,
        // then 30); Crush Grip like Hard Press, from 120; Rising Voltage doubled
        // on a grounded target in Electric Terrain; Terrain Pulse doubled in any terrain; Weather
        // Ball doubled in any weather; and the HP, stat, weight and status formulas.
        let base = u32::from(data.base_power);
        let (user_mon, target_mon) = (*self.mon(side, user), *self.mon(target.0, target.1));
        let (user_hp, user_max) = (u32::from(user_mon.hp), u32::from(user_mon.max_hp()));
        // getStat('spe'): the action speed without Trick Room's inversion.
        let speed = |b: &Battle, (s, p): (usize, u8)| b.stat_speed(s, p);
        let weight = |b: &Battle, (s, p): (usize, u8)| b.get_weight(s, p);
        let mut base_power = match data.script {
            Script::TripleAxel => base * u32::from(hit_number),
            // basePowerCallback: a Stellar user's is 100.
            Script::TeraBlast if self.terastallized_type(side, user) == Some(Type::Stellar) => 100,
            // Present's onModifyMove rolled it.
            // Magnitude's onModifyMove drew its power (in `present` too).
            Script::Present | Script::Magnitude => used.present.map_or(base, u32::from),
            // Gen 5's basePowerCallback: `hpPower` (data/mods/gen5/moves.ts; it is the user's
            // own, even transformed).
            Script::HiddenPower if self.rules.generation <= 5 => {
                u32::from(self.hp_sheet(side, user).hp_power)
            }
            // Pursuit's: doubled on a target switching out (`beingCalledBack` or `switchFlag`).
            Script::Pursuit if self.switching_out(target.0, target.1) => 2 * base,
            // Natural Gift's onPrepareHit set it from the berry.
            Script::NaturalGift => self
                .natural_gift
                .map_or(base, |(_, _, power)| u32::from(power)),
            // Return's and Frustration's: from happiness, at least 1.
            Script::Happiness => {
                let happiness = u32::from(source_sheet.happiness);
                let happiness = if data.id == "frustration" {
                    255 - happiness
                } else {
                    happiness
                };
                (happiness * 10 / 25).max(1)
            }
            // Trump Card's: by the PP left in the slot of the move that called it (its
            // `sourceEffect`, Instruct aside), else its own; 40 without such a slot.
            Script::TrumpCard => {
                let paid_by = self.move_caller.or(data.move_id);
                let moves = self.moves_of(side, user);
                match moves.iter().position(|&m| m.is_some() && m == paid_by) {
                    Some(slot) => match self.pp_of(side, user, slot as u8) {
                        0 => 200,
                        1 => 80,
                        2 => 60,
                        3 => 50,
                        _ => 40,
                    },
                    None => 40,
                }
            }
            // Punishment's: 60, plus 20 per raised stage of the target, up to 200.
            Script::Punishment => {
                let raised: u32 = defender.boosts.iter().map(|&b| b.max(0) as u32).sum();
                (60 + 20 * raised).min(200)
            }
            Script::WakeUp
                if if data.id == "smellingsalts" {
                    target_mon.status == Status::Paralysis
                } else {
                    target_mon.status == Status::Sleep
                        || self.has_ability(target.0, target.1, Ability::Comatose)
                } =>
            {
                2 * base
            }
            Script::FuryCutter | Script::Rollout => repeat_power.unwrap_or(base),
            // basePowerCallback: 150 for a combined pledge.
            Script::Pledge if self.move_pledge_combo(side, user, data).is_some() => 150,
            // Echoed Voice's: the `echoedvoice` multiplier while it is up.
            Script::EchoedVoice if self.field.echoed_voice > 0 => {
                base * u32::from(self.field.echoed_voice_multiplier)
            }
            Script::RisingVoltage if terrain == Terrain::Electric && target_grounded => 2 * base,
            Script::TerrainPulse
                if terrain != Terrain::None && self.move_user_grounded(side, user) =>
            {
                2 * base
            }
            Script::WeatherBall
                if !matches!(
                    self.weather_of((side, user), true),
                    Weather::None | Weather::StrongWinds
                ) =>
            {
                2 * base
            }
            // Hex's and Infernal Parade's: any status, or Comatose.
            Script::Hex
                if target_mon.status != Status::None
                    || self.has_ability(target.0, target.1, Ability::Comatose) =>
            {
                2 * base
            }
            Script::Acrobatics if user_mon.item().is_none() => 2 * base,
            // Fling's onPrepareHit: the thrown item's power.
            Script::Fling => user_mon
                .item()
                .and_then(|id| dex.item(id).fling.as_ref())
                .map_or(0, |f| u32::from(f.base_power)),
            // (Gen 4's doubles whenever the target has moved: data/mods/gen4/moves.ts.)
            Script::Payback
                if (self.rules.generation <= 4 || !self.newly_switched(target.0, target.1))
                    && !self.will_move(target.0, target.1) =>
            {
                2 * base
            }
            Script::BoltBeak
                if self.newly_switched(target.0, target.1)
                    || self.will_move(target.0, target.1) =>
            {
                2 * base
            }
            Script::Assurance if defender.hurt > 1 => 2 * base,
            Script::Avalanche
                if source.damaged_by & ActiveState::attacker_bit(target.0, target.1) != 0 =>
            {
                2 * base
            }
            Script::StompingTantrum if source.move_result_last_turn == MoveResult::Failure => {
                2 * base
            }
            // basePowerCallback: Greninja-Ash's (gen 8's Battle Bond) is 20.
            Script::WaterShuriken if self.ash_greninja(side, user) => base + 5,
            // Spit Up's basePowerCallback: 100 per Stockpile layer.
            Script::SpitUp => 100 * u32::from(source.volatiles.assorted.stockpile().0),
            Script::RageFist => {
                (base + 50 * u32::from(self.mon(side, user).times_attacked())).min(350)
            }
            Script::LastRespects => base + 50 * u32::from(self.sides[side].total_fainted),
            Script::Round if after_round => 2 * base,
            // (Gen 4's: 10 for each member, the array holding their indices.)
            Script::BeatUp if self.rules.generation == 4 => 10,
            // Gen 3's (gen 4's basePowerCallback): 10, the ally's base Attack coming in as the
            // attacking stat (`beat_up` holds the allies' team indexes plus 1 there).
            Script::BeatUp if self.rules.generation == 3 => {
                if beat_up[usize::from(hit_number) - 1] > 0 {
                    10
                } else {
                    0
                }
            }
            Script::BeatUp => u32::from(beat_up[usize::from(hit_number) - 1]),
            Script::StoredPower => {
                let raised: i32 = source.boosts.iter().map(|&b| i32::from(b.max(0))).sum();
                base + 20 * raised as u32
            }
            // Gen 4's: out of 64 (data/mods/gen4/moves.ts); gen 3's is out of 48 again
            // (data/mods/gen3/moves.ts).
            Script::Reversal if self.rules.generation == 4 => {
                match (user_hp * 64 / user_max).max(1) {
                    ..2 => 200,
                    2..6 => 150,
                    6..13 => 100,
                    13..22 => 80,
                    22..43 => 40,
                    _ => 20,
                }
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
            // Gen 4's Crush Grip and Wring Out: floor(120 * hp / max HP) + 1.
            Script::CrushGrip if self.rules.generation <= 4 => {
                u32::from(target_mon.hp) * 120 / u32::from(target_mon.max_hp()) + 1
            }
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
        //   against the same gender, 0.75 against the other; Iron Fist, the -ates, Normalize and
        //   Reckless (23); Tough Claws, Sheer Force, Analytic (no one else left to move), Sand
        //   Force and Supreme Overlord (21); Strong Jaw, Mega Launcher and Sharpness (19), Toxic
        //   Boost (a poisoned user's physical moves) and Flare Boost (a burned user's special
        //   ones) 1.5 (19); Punk Rock (7): 5325/4096 for a sound move.
        // - Steely Spirit (onAllyBasePower, 22) from the user and each ally: 1.5 for Steel moves;
        //   Battery's (an ally's special moves) and Power Spot's (an ally's moves) 5325/4096.
        // - Fairy Aura and Dark Aura (onAnyBasePower, 20) from any Pokémon, once: 5448/4096 for a
        //   move of their type at another Pokémon (3072/4096 after Aura Break).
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
                | Ability::Galvanize
                | Ability::Normalize
                    if b.type_changer_boosted(side, user, data) =>
                {
                    // Gen 6's -ates (data/mods/gen6/abilities.ts): 5325/4096.
                    Some(if b.rules.generation <= 6 { 5325 } else { 4915 })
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
                // (The champions mod's Toxic Boost doubles, Showdown d5a4a8f1e.)
                Ability::ToxicBoost
                    if physical && matches!(user_mon.status, Status::Poison | Status::Toxic) =>
                {
                    Some(if b.champions() {
                        2 * calc::MOD_1
                    } else {
                        calc::MOD_1_5
                    })
                }
                Ability::FlareBoost if !physical && user_mon.status == Status::Burn => {
                    Some(calc::MOD_1_5)
                }
                Ability::Sharpness if flag("slicing") => Some(calc::MOD_1_5),
                Ability::PunkRock if flag("sound") => Some(5325),
                _ => None,
            }
        };
        let mut type_mod = self.run_effectiveness(data, move_type, target);
        // Tera Shell (in runEffectiveness, unless a Mold Breaker ignores it): a Terapagos-
        // Terastal at full HP takes a damaging move (not Struggle) that is not already resisted
        // as not very effective, and so every hit of that move (`resisted`, reset on its first).
        if self.has_ability(target.0, target.1, Ability::TeraShell)
            && !self.ability_broken(target.0, target.1)
            && self.dex().species(self.species_of(target.0, target.1)).id == "terapagosterastal"
        {
            if hit_number == 1 {
                self.st_mut(target.0, target.1).ability_state = 0;
            }
            let mon = self.mon(target.0, target.1);
            if self.st(target.0, target.1).ability_state != 0 {
                type_mod = -1;
            } else if move_type.is_some() && type_mod >= 0 && mon.hp == mon.max_hp() {
                self.st_mut(target.0, target.1).ability_state = 1;
                type_mod = -1;
            }
        }
        // Disguise's and Ice Face's onEffectiveness make it neutral; modifyDamage records the
        // result as `typeMod` (Enigma Berry reads it).
        let effectiveness = if disguised { 0 } else { type_mod };
        if effectiveness > 0 {
            self.super_effective_hits |= target_bit;
        }
        let mut handlers: Handlers<BasePower> = Handlers::new();
        let own_ability_priority = match source.ability {
            // Gen 7's Technician has priority 19 (data/mods/gen7/abilities.ts).
            Ability::Technician if self.rules.generation <= 7 => Some(19),
            Ability::Technician => Some(30),
            Ability::Rivalry => Some(24),
            Ability::IronFist
            | Ability::Aerilate
            | Ability::Pixilate
            | Ability::Refrigerate
            | Ability::Dragonize
            | Ability::Galvanize
            | Ability::Normalize
            | Ability::Reckless => Some(23),
            Ability::ToughClaws
            | Ability::SheerForce
            | Ability::Analytic
            | Ability::SandForce
            | Ability::SupremeOverlord => Some(21),
            Ability::StrongJaw
            | Ability::MegaLauncher
            | Ability::Sharpness
            | Ability::ToxicBoost
            | Ability::FlareBoost => Some(19),
            Ability::PunkRock => Some(7),
            _ => None,
        };
        if let Some(priority) = own_ability_priority {
            let effect = if source.ability == Ability::Technician {
                BasePower::Technician
            } else {
                BasePower::Chain(own_ability_modifier(self))
            };
            handlers.push(self.handler((side, user), priority, sub_order::ABILITY, effect));
        }
        for (s, p) in self.live_actives(side) {
            let held = self.st(s, p).ability;
            if matches!(
                held,
                Ability::SteelySpirit | Ability::Battery | Ability::PowerSpot
            ) {
                let ally = p != user;
                let next = match self.ability(s, p) {
                    Ability::SteelySpirit if move_type == Some(Type::Steel) => Some(calc::MOD_1_5),
                    Ability::Battery if ally && !physical => Some(5325),
                    Ability::PowerSpot if ally => Some(5325),
                    _ => None,
                };
                handlers.push(self.handler((s, p), 22, sub_order::ABILITY, BasePower::Chain(next)));
            }
        }
        // The auras: the first holder whose handler runs boosts the move (`auraBooster`), by
        // 3072/4096 instead once an Aura Break has acted on it (`hasAuraBreak`). Gen 7's are
        // breakable (data/mods/gen7/abilities.ts).
        let aura_modifier = if self.move_aura_break { 3072 } else { 5448 };
        let aura_move = data.category != Category::Status && target != (side, user);
        let mut fairy = aura_move && move_type == Some(Type::Fairy);
        let mut dark = aura_move && move_type == Some(Type::Dark);
        for (s, p) in (0..2).flat_map(|s| self.live_actives(s)) {
            let (aura, ability) = match self.st(s, p).ability {
                Ability::FairyAura => (&mut fairy, Ability::FairyAura),
                Ability::DarkAura => (&mut dark, Ability::DarkAura),
                _ => continue,
            };
            let holds = if self.rules.generation <= 7 {
                self.breakable_ability(s, p)
            } else {
                self.ability(s, p)
            };
            let applies = *aura && holds == ability;
            *aura &= !applies;
            let effect = BasePower::Chain(applies.then_some(aura_modifier));
            handlers.push(self.handler((s, p), 20, sub_order::ABILITY, effect));
        }
        if self.st(target.0, target.1).ability == Ability::DrySkin {
            let applies = move_type == Some(Type::Fire)
                && self.breakable_ability(target.0, target.1) == Ability::DrySkin;
            let effect = BasePower::Chain(applies.then_some(5120));
            handlers.push(self.handler(target, 17, sub_order::ABILITY, effect));
        }
        // Gen 8's Heatproof (data/mods/gen8/abilities.ts): the target's onSourceBasePower (18)
        // halves a Fire move's power, in place of gen 9's halved Attack and Special Attack.
        if self.rules.generation <= 8 && self.st(target.0, target.1).ability == Ability::Heatproof {
            let applies = move_type == Some(Type::Fire)
                && self.breakable_ability(target.0, target.1) == Ability::Heatproof;
            let effect = BasePower::Chain(applies.then_some(calc::MOD_0_5));
            handlers.push(self.handler(target, 18, sub_order::ABILITY, effect));
        }
        // Bounce's onSourceBasePower (the target's condition): Gust and Twister double.
        if self.semi_invulnerable(target.0, target.1) == Some("bounce") {
            let doubles = matches!(data.id.as_str(), "gust" | "twister");
            let effect = BasePower::Chain(doubles.then_some(2 * calc::MOD_1));
            handlers.push(self.handler(target, 0, sub_order::CONDITION, effect));
        }
        // Each live `skydrop` holder's onAnyBasePower: Gust and Twister double. Its `target` is
        // the event's, the move's user: a move by the holder or the Pokémon it lifted (but the
        // lifted one's at the holder).
        let sky_drops: Spill<_, 2> = self.sky_drops().collect();
        for (holder, lifted) in sky_drops {
            let doubles = matches!(data.id.as_str(), "gust" | "twister")
                && ((side, user) == holder || (side, user) == lifted)
                && !(target == holder && (side, user) == lifted);
            let effect = BasePower::Chain(doubles.then_some(2 * calc::MOD_1));
            handlers.push(self.handler(holder, 0, sub_order::CONDITION, effect));
        }
        // Gen 4 (data/mods/gen4/abilities.ts, items.ts): Blaze, Overgrow, Torrent and Swarm
        // (2) 1.5 for their type at a third of max HP or less; the target's Thick Fat
        // (onSourceBasePower, 1) halves a Fire or Ice move; Light Ball (0) doubles a Pikachu's.
        if self.rules.generation <= 4 {
            if matches!(
                source.ability,
                Ability::Blaze | Ability::Overgrow | Ability::Torrent | Ability::Swarm
            ) {
                let pinch_type = match user_ability {
                    Ability::Blaze => Some(Type::Fire),
                    Ability::Overgrow => Some(Type::Grass),
                    Ability::Torrent => Some(Type::Water),
                    Ability::Swarm => Some(Type::Bug),
                    _ => None,
                };
                let applies =
                    pinch_type.is_some() && move_type == pinch_type && 3 * user_hp <= user_max;
                let effect = BasePower::Chain(applies.then_some(calc::MOD_1_5));
                handlers.push(self.handler((side, user), 2, sub_order::ABILITY, effect));
            }
            if self.st(target.0, target.1).ability == Ability::ThickFat {
                let applies = matches!(move_type, Some(Type::Fire | Type::Ice))
                    && self.breakable_ability(target.0, target.1) == Ability::ThickFat;
                let effect = BasePower::Chain(applies.then_some(calc::MOD_0_5));
                handlers.push(self.handler(target, 1, sub_order::ABILITY, effect));
            }
            // (Gen 3's Light Ball raises Special Attack instead, below.)
            if self.held_item(side, user) == ItemEffect::LightBall && self.rules.generation >= 4 {
                let applies = self.item(side, user) == ItemEffect::LightBall
                    && dex.species(self.species_of(side, user)).name == "Pikachu";
                let effect = BasePower::Chain(applies.then_some(2 * calc::MOD_1));
                handlers.push(self.handler((side, user), 0, sub_order::ITEM, effect));
            }
        }
        let item_priority = match self.held_item(side, user) {
            ItemEffect::PunchingGlove => Some(23),
            ItemEffect::CategoryBoost(_) => Some(16),
            // Gen 6's Soul Dew has no onBasePower (it raises the stats instead, below).
            ItemEffect::SpeciesBoost(SpeciesItem::Lati) if self.rules.generation <= 6 => None,
            // Gen 3's type items raise Attack or Special Attack instead (below).
            ItemEffect::TypeBoost(_) if self.rules.generation <= 3 => None,
            ItemEffect::TypeBoost(_) | ItemEffect::SpeciesBoost(_) => Some(15),
            _ => None,
        };
        if let Some(priority) = item_priority {
            let next = match self.item(side, user) {
                ItemEffect::CategoryBoost(Category::Physical) if physical => Some(4505),
                ItemEffect::CategoryBoost(Category::Special) if !physical => Some(4505),
                ItemEffect::TypeBoost(t) if move_type == Some(t) => Some(4915),
                // The orbs and Soul Dew, for their species (`user.baseSpecies.num`) and types;
                // the masks for Ogerpon's forme, any move (typeless Struggle too).
                ItemEffect::SpeciesBoost(species)
                    if species.boosts(
                        dex.species(
                            self.mon(side, user)
                                .base_species(dex, self.sheet(side, user)),
                        ),
                        move_type,
                    ) =>
                {
                    Some(4915)
                }
                ItemEffect::PunchingGlove if data.flags.has("punch") => Some(4506),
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
        // gem's onBasePower: 1.3 (gen 5's 1.5, data/mods/gen5/conditions.ts).
        if volatiles.one_turn.has(OneTurn::GEM) {
            let gem = if self.rules.generation <= 5 {
                calc::MOD_1_5
            } else {
                5325
            };
            let effect = BasePower::Chain(Some(gem));
            handlers.push(self.handler((side, user), 14, sub_order::CONDITION, effect));
        }
        // Me First's volatile (12): 1.5x (gen 4's is in ModifyDamagePhase2).
        if volatiles.one_turn.has(OneTurn::ME_FIRST) && self.rules.generation >= 5 {
            let effect = BasePower::Chain(Some(calc::MOD_1_5));
            handlers.push(self.handler((side, user), 12, sub_order::CONDITION, effect));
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
            // Gen 7's terrains boost 1.5 (data/mods/gen7/moves.ts), later ones 5325/4096.
            let boost = if self.rules.generation <= 7 {
                calc::MOD_1_5
            } else {
                5325
            };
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
                    Some(boost)
                }
                Terrain::Grassy if move_type == Some(Type::Grass) && user_grounded => Some(boost),
                Terrain::Psychic
                    if move_type == Some(Type::Psychic) && self.terrain_grounded(side, user) =>
                {
                    Some(boost)
                }
                _ => None,
            };
            let effect = BasePower::Chain(terrain_modifier);
            handlers.push(Handler::unheld(6, sub_order::TERRAIN, effect));
        }
        // Mud Sport's and Water Sport's (pseudo-weathers, 1): 1352/4096 for Electric (Fire)
        // moves.
        for (turns, ran, weakened) in [
            (
                self.field.mud_sport,
                self.field.mud_sport_ran,
                Type::Electric,
            ),
            (
                self.field.water_sport,
                self.field.water_sport_ran,
                Type::Fire,
            ),
        ] {
            if turns > 0 {
                let effect = BasePower::Chain((move_type == Some(weakened)).then_some(1352));
                handlers.push(Handler::unheld(1, field_sub_order(ran), effect));
            }
        }
        // Gen 5's `mudsport` and `watersport` holders' onAnyBasePower (priority 1), one for
        // each live holder: 1352/4096 for an Electric (Fire) move.
        if self.rules.generation <= 5 {
            let holders = self.live_actives(side).into_iter();
            for holder in holders.chain(self.live_actives(1 - side)) {
                let v = &self.st(holder.0, holder.1).volatiles;
                for (held, weakened) in [(v.mud_sport, Type::Electric), (v.water_sport, Type::Fire)]
                {
                    if held {
                        // (Gen 4's: priority 3, half: data/mods/gen4/moves.ts.)
                        let gen4 = self.rules.generation <= 4;
                        let (priority, modifier) = if gen4 { (3, 2048) } else { (1, 1352) };
                        let weakens = move_type == Some(weakened);
                        let effect = BasePower::Chain(weakens.then_some(modifier));
                        handlers.push(self.handler(holder, priority, sub_order::CONDITION, effect));
                    }
                }
            }
        }
        handlers.push(self.handler((side, user), 0, 0, BasePower::Move));
        if volatiles.repeats.rollout_storage().0 > 0 {
            let effect = BasePower::RolloutStorage;
            handlers.push(self.handler((side, user), 0, sub_order::CONDITION, effect));
        }
        self.sort_handlers(&mut handlers);
        // Their handlers have run: their states have a target now.
        self.field.mud_sport_ran |= self.field.mud_sport > 0;
        self.field.water_sport_ran |= self.field.water_sport > 0;
        let mut modifier = calc::MOD_1;
        for &h in &handlers {
            let next = match h.effect {
                BasePower::Chain(next) => next,
                BasePower::Move => self.move_base_power(side, user, data, target, effectiveness),
                BasePower::Technician => (self.ability(side, user) == Ability::Technician
                    && calc::modify(base_power, modifier) <= 60)
                    .then_some(calc::MOD_1_5),
                BasePower::RolloutStorage => {
                    let repeats = &mut self.st_mut(side, user).volatiles.repeats;
                    let (_, contact_hits) = repeats.rollout_storage();
                    base_power = u32::from(data.base_power).max(1) << contact_hits;
                    if repeats.defense_curl() {
                        base_power *= 2;
                    }
                    repeats.set_rollout_storage(0, 0);
                    self.reconcile_volatile_order();
                    None
                }
            };
            if let Some(next) = next {
                modifier = calc::chain_modify(modifier, next);
            }
        }
        // Pink Bow's and Polkadot Bow's onBasePower (an item's, 0) returns `basePower * 1.1` for
        // a Normal move. runEvent applies the chained modifier only to a whole number: when the
        // product is not one (85 * 1.1), the others' modifiers are lost and clampIntRange floors
        // it.
        let bow = move_type == Some(Type::Normal) && self.item(side, user) == ItemEffect::Bow;
        let bowed = f64::from(base_power) * 1.1;
        if bow && bowed.fract() != 0.0 {
            base_power = bowed as u32;
        } else {
            if bow {
                base_power = bowed as u32;
            }
            if modifier != calc::MOD_1 {
                base_power = calc::modify(base_power, modifier);
            }
        }
        // `if (!basePower) return 0`: a power the BasePower event took to 0 (Misty Terrain's
        // halving of a 1-power Dragon Energy) deals nothing, with no further draws.
        if base_power == 0 {
            return 0;
        }
        // Hacked Max Moves have 0 base power: a Max Move from a Pokémon that is not Dynamaxed,
        // or one whose base move is itself a Max Move (the formula still runs).
        if data.is_max
            && (!self.dynamaxed(side, user)
                || data
                    .base_move
                    .is_some_and(|b| self.dex().move_data(b).is_max))
        {
            base_power = 0;
        }
        // Terastallization: a move of its Tera type (for a Stellar Pokémon, of a type not yet
        // boosted) under 60 power gets 60, unless it has priority or several hits, or a
        // basePowerCallback with a base power of 0 or 150 (variable power, Dragon Energy).
        // (A typeless move, `???` like Struggle's, is no boosted type: a Stellar Pokémon's gets
        // 60 too, while no Tera type matches it.)
        if let Some(tera) = self.terastallized_type(side, user) {
            let t = move_type.unwrap_or(Type::Unknown);
            let matches = if tera == Type::Stellar {
                t == Type::Unknown || self.mon(side, user).stellar_boosted & (1 << t as u32) == 0
            } else {
                source_types.contains(&t)
            };
            let callback = data.handlers.iter().any(|h| h == "basePowerCallback")
                && matches!(data.base_power, 0 | 150);
            if matches
                && base_power < 60
                && data.priority <= 0
                && data.effects.multihit.is_none()
                && !callback
            {
                base_power = 60;
            }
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
        //   Solar Power 1.5 Special Attack in sun, Plus and Minus with an ally that has either;
        //   Steelworker, Dragon's Maw and Rocky Payload 1.5 for their type, Transistor
        //   5325/4096; Defeatist halves at half HP or less; Orichalcum Pulse 5461/4096 Attack in
        //   sun, Hadron Engine Special Attack in Electric Terrain. Gorilla Tactics' (1) makes
        //   Attack 1.5. Water Bubble's own (0) doubles a Water move.
        // - The Ruin abilities (0, from any Pokémon: see `push_ruin_handlers`).
        // - Flash Fire's volatile (5): 1.5 for a Fire move while the user has Flash Fire.
        // - Light Ball (1) doubles a Pikachu's.
        let mut handlers: Handlers<StatModifier> = Handlers::new();
        let target_priority = match self.st(target.0, target.1).ability {
            // Gen 8's Heatproof weakens the base power instead (see `move_base_power`), as
            // does gen 4's Thick Fat.
            Ability::Heatproof if self.rules.generation <= 8 => None,
            Ability::ThickFat if self.rules.generation <= 4 => None,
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
        let gen4 = self.rules.generation <= 4;
        let user_priority = match source.ability {
            // Gen 4's pinch abilities raise the power instead (onBasePower), and its Plus and
            // Minus have no priority (data/mods/gen4/abilities.ts).
            Ability::Blaze | Ability::Overgrow | Ability::Torrent | Ability::Swarm if gen4 => None,
            Ability::Plus | Ability::Minus if gen4 && !physical => Some(0),
            Ability::FireMane
            | Ability::Blaze
            | Ability::Overgrow
            | Ability::Torrent
            | Ability::Swarm
            | Ability::Stakeout
            | Ability::Steelworker
            | Ability::Transistor
            | Ability::DragonsMaw
            | Ability::RockyPayload
            | Ability::Defeatist => Some(5),
            Ability::Guts
            | Ability::HugePower
            | Ability::PurePower
            | Ability::Hustle
            | Ability::OrichalcumPulse
                if physical =>
            {
                Some(5)
            }
            // Gen 7's Slow Start has an onModifySpA too.
            Ability::SlowStart if physical || self.rules.generation <= 7 => Some(5),
            Ability::GorillaTactics if physical => Some(1),
            Ability::SolarPower | Ability::Plus | Ability::Minus | Ability::HadronEngine
                if !physical =>
            {
                Some(5)
            }
            Ability::WaterBubble => Some(0),
            _ => None,
        };
        // Plus's and Minus's: an ally (with HP) has Plus or Minus (looked for only for them).
        // Gen 4's: the other one of the two. Gen 3's: any active Pokémon with the other, foes
        // too (getAllActive, data/mods/gen3/abilities.ts).
        let gen3 = self.rules.generation <= 3;
        let plus_ally = || {
            (0..2)
                .filter(|&s| gen3 || s == side)
                .flat_map(|s| self.live_actives(s))
                .any(|(s, p)| {
                    (s, p) != (side, user)
                        && match (gen4, user_ability) {
                            (true, Ability::Plus) => self.has_ability(s, p, Ability::Minus),
                            (true, _) => self.has_ability(s, p, Ability::Plus),
                            (false, _) => {
                                self.has_ability(s, p, Ability::Plus)
                                    || self.has_ability(s, p, Ability::Minus)
                            }
                        }
                })
        };
        if let Some(priority) = user_priority {
            let pinch = |t: Type| move_type == Some(t) && 3 * user_hp <= user_max;
            let effect = match user_ability {
                Ability::Hustle if physical => StatModifier::Modify(calc::MOD_1_5),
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
                Ability::SolarPower if !physical && self.weather_is_sun((side, user)) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::Plus | Ability::Minus if !physical && plus_ally() => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::WaterBubble if move_type == Some(Type::Water) => {
                    StatModifier::Chain(2 * calc::MOD_1)
                }
                Ability::Steelworker if move_type == Some(Type::Steel) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                // Gen 8's 1.5 (data/mods/gen8/abilities.ts), gen 9's 5325/4096.
                Ability::Transistor if move_type == Some(Type::Electric) => {
                    StatModifier::Chain(if self.rules.generation <= 8 {
                        calc::MOD_1_5
                    } else {
                        5325
                    })
                }
                Ability::DragonsMaw if move_type == Some(Type::Dragon) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::RockyPayload if move_type == Some(Type::Rock) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                Ability::Defeatist if 2 * user_hp <= user_max => StatModifier::Chain(calc::MOD_0_5),
                Ability::GorillaTactics if physical && !self.dynamaxed(side, user) => {
                    StatModifier::Chain(calc::MOD_1_5)
                }
                // Slow Start's: half while its counter runs. Gen 7's halves Attack or Special
                // Attack for a move physical in its data (Photon Geyser made physical is not; a
                // type's Z-Move, Physical in the dex, is, whatever its base move). Confusion's
                // self-hit (`getDamage(pokemon, pokemon, 40)`: a move with no id, which
                // `dex.moves.get('')` finds no category for) is not.
                Ability::SlowStart
                    if source.ability_state > 0
                        && if self.rules.generation <= 7 {
                            data.move_id.map_or(
                                // Struggle, loaded apart, has no move id but its own.
                                !data.id.is_empty() && data.category == Category::Physical,
                                |id| self.dex().move_data(id).category == Category::Physical,
                            )
                        } else {
                            physical
                        } =>
                {
                    StatModifier::Chain(calc::MOD_0_5)
                }
                Ability::OrichalcumPulse if physical && self.weather_is_sun((side, user)) => {
                    StatModifier::Chain(5461)
                }
                Ability::HadronEngine if !physical && self.field.terrain == Terrain::Electric => {
                    StatModifier::Chain(5461)
                }
                _ => StatModifier::None,
            };
            handlers.push(self.handler((side, user), priority, sub_order::ABILITY, effect));
        }
        // The flashfire volatile's (5): 1.5 for a Fire move while the user has Flash Fire (gen
        // 4's is in ModifyDamagePhase1); the champions mod's whatever the ability (Showdown
        // 7aa073fb2).
        if source.volatiles.flash_fire && self.rules.generation >= 5 {
            let boosted = move_type == Some(Type::Fire)
                && (self.champions() || user_ability == Ability::FlashFire);
            let effect = StatModifier::chain_if(boosted, calc::MOD_1_5);
            handlers.push(self.handler((side, user), 5, sub_order::CONDITION, effect));
        }
        // Gen 3's Light Ball (data/mods/gen3/items.ts): onModifySpA only (priority 1), for a
        // Pikachu by `species.name`.
        if self.held_item(side, user) == ItemEffect::LightBall && gen3 && !physical {
            let doubles = self.item(side, user) == ItemEffect::LightBall
                && dex.species(self.species_of(side, user)).name == "Pikachu";
            let effect = StatModifier::chain_if(doubles, 2 * calc::MOD_1);
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        // Gen 3's type items (data/mods/gen3/items.ts): onModifyAtk or onModifySpA (priority 1)
        // by their type, physical or special as every move of it is: 1.1 for a move of the
        // type (`chainModify(1.1)`: 4505/4096), Sea Incense 1.05 (4300/4096).
        if let ItemEffect::TypeBoost(t) = self.held_item(side, user)
            && gen3
            && super::moves::gen3_special_type(t) != physical
        {
            let applies = self.item(side, user) == ItemEffect::TypeBoost(t) && move_type == Some(t);
            let sea_incense = self
                .mon(side, user)
                .item()
                .is_some_and(|i| dex.item(i).id == "seaincense");
            let effect = StatModifier::chain_if(applies, if sea_incense { 4300 } else { 4505 });
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        // (Gen 4's raises the power instead.)
        if self.held_item(side, user) == ItemEffect::LightBall && !gen4 {
            let doubles = self.item(side, user) == ItemEffect::LightBall
                && dex.species(source_sheet.species).base_species == "Pikachu";
            let effect = StatModifier::chain_if(doubles, 2 * calc::MOD_1);
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        // Thick Club's onModifyAtk (1) doubles a Cubone's or Marowak's (`baseSpecies
        // .baseSpecies`), Deep Sea Tooth's onModifySpA (1) a Clamperl's (`baseSpecies.name`).
        let species_item = match self.held_item(side, user) {
            ItemEffect::ThickClub if physical => Some(ItemEffect::ThickClub),
            ItemEffect::DeepSeaTooth if !physical => Some(ItemEffect::DeepSeaTooth),
            _ => None,
        };
        if let Some(species_item) = species_item {
            let base = dex.species(self.mon(side, user).base_species(dex, source_sheet));
            let doubles = self.item(side, user) == species_item
                && match species_item {
                    ItemEffect::ThickClub => {
                        ["Cubone", "Marowak"].contains(&base.base_species.as_str())
                    }
                    _ => base.name == "Clamperl",
                };
            let effect = StatModifier::chain_if(doubles, 2 * calc::MOD_1);
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        self.push_paradox_handler(
            &mut handlers,
            (side, user),
            if physical { stat::ATK } else { stat::SPA },
        );
        if physical {
            self.push_flower_gift_handlers(&mut handlers, (side, user), if gen4 { 0 } else { 3 });
        }
        self.push_ruin_handlers(&mut handlers, (side, user), if physical { 0 } else { 1 });
        // Choice Band's onModifyAtk and Choice Specs' onModifySpA (1): 1.5.
        let choice = match self.held_item(side, user) {
            ItemEffect::ChoiceBand if physical => Some(ItemEffect::ChoiceBand),
            ItemEffect::ChoiceSpecs if !physical => Some(ItemEffect::ChoiceSpecs),
            _ => None,
        };
        if let Some(choice) = choice {
            // Not while Dynamaxed.
            let applies = self.item(side, user) == choice && !self.dynamaxed(side, user);
            let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        // Gen 6's Soul Dew's onModifySpA (1): 1.5 for Latias and Latios (data/mods/gen6/items.ts).
        if !physical && self.soul_dew_stats(side, user) {
            let effect = StatModifier::chain_if(
                self.item(side, user) == ItemEffect::SpeciesBoost(SpeciesItem::Lati),
                calc::MOD_1_5,
            );
            handlers.push(self.handler((side, user), 1, sub_order::ITEM, effect));
        }
        let mut attack = self.run_stat_event(attack, handlers);
        // Gen 4's Beat Up: the `beatup` volatile's onModifyAtk (-101, last) puts in the hit's
        // member's set species' base Attack, its modifier set back to 1.
        let gen4_beat_up = data.script == Script::BeatUp && self.rules.generation == 4;
        if gen4_beat_up {
            let member = used.beat_up[usize::from(hit_number) - 1].saturating_sub(1);
            attack =
                u32::from(dex.species(self.sheet(side, member).set_species).base_stats[stat::ATK]);
        }
        // Gen 3's Beat Up's volatile's onModifySpA (priority -101, last; `event.modifier = 1`
        // drops the others): the next ally's base Attack (its set's species).
        let ally = beat_up
            .get(usize::from(hit_number.max(1)) - 1)
            .copied()
            .unwrap_or(0);
        let attack = match ally {
            ally if ally > 0
                && self.rules.generation == 3
                && data.script == Script::BeatUp
                && !physical =>
            {
                let species = self.sheet(side, ally - 1).set_species;
                u32::from(self.dex().species(species).base_stats[stat::ATK])
            }
            _ => attack,
        };
        let defense = calc::boosted_stat(
            self.stored_stat(target.0, target.1, self.wonder_room_stat(def)),
            def_stage,
        );
        // ModifyDef or ModifySpD, by the stat used (Psyshock's runs ModifyDef):
        // - Sandstorm's (onModifySpD, 10) and snow's (onModifyDef, 10) make a Rock type's
        //   Special Defense, or an Ice type's Defense, 1.5 times as high.
        // - The target's ability (onModifyDef, 6): Fur Coat doubles Defense, Marvel Scale makes it
        //   1.5 with a status, Grass Pelt 1.5 in Grassy Terrain.
        // - Sword of Ruin and Beads of Ruin (0, from any Pokémon).
        let mut handlers: Handlers<StatModifier> = Handlers::new();
        // (Gen 3's sandstorm has no onModifySpD: data/mods/gen3/conditions.ts.)
        let weather_type = match self.field.weather {
            Weather::Sand if def == stat::SPD && self.rules.generation >= 4 => Some(Type::Rock),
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
        self.push_paradox_handler(&mut handlers, target, def);
        if def == stat::SPD {
            let priority = if self.rules.generation <= 4 { 0 } else { 4 };
            self.push_flower_gift_handlers(&mut handlers, target, priority);
        }
        let ruin = if def == stat::DEF { 2 } else { 3 };
        self.push_ruin_handlers(&mut handlers, target, ruin);
        // The target's item: Assault Vest's onModifySpD (1) 1.5; Eviolite's onModifyDef and
        // onModifySpD (2) 1.5 if its base species can still evolve.
        match self.held_item(target.0, target.1) {
            ItemEffect::AssaultVest if def == stat::SPD => {
                let applies = self.item(target.0, target.1) == ItemEffect::AssaultVest;
                let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
                handlers.push(self.handler(target, 1, sub_order::ITEM, effect));
            }
            ItemEffect::Eviolite => {
                let base = self
                    .mon(target.0, target.1)
                    .base_species(dex, self.sheet(target.0, target.1));
                let applies =
                    self.item(target.0, target.1) == ItemEffect::Eviolite && dex.species(base).nfe;
                let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
                handlers.push(self.handler(target, 2, sub_order::ITEM, effect));
            }
            // Deep Sea Scale's onModifySpD (2) doubles a Clamperl's (`baseSpecies.name`).
            ItemEffect::DeepSeaScale if def == stat::SPD => {
                let base = self
                    .mon(target.0, target.1)
                    .base_species(dex, self.sheet(target.0, target.1));
                let applies = self.item(target.0, target.1) == ItemEffect::DeepSeaScale
                    && dex.species(base).name == "Clamperl";
                let effect = StatModifier::chain_if(applies, 2 * calc::MOD_1);
                handlers.push(self.handler(target, 2, sub_order::ITEM, effect));
            }
            // Gen 6's Soul Dew's onModifySpD (2): 1.5 for Latias and Latios.
            ItemEffect::SpeciesBoost(SpeciesItem::Lati)
                if def == stat::SPD && self.soul_dew_stats(target.0, target.1) =>
            {
                let applies =
                    self.item(target.0, target.1) == ItemEffect::SpeciesBoost(SpeciesItem::Lati);
                let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
                handlers.push(self.handler(target, 2, sub_order::ITEM, effect));
            }
            // Metal Powder's onModifyDef (2) doubles an untransformed Ditto's (`species.name`).
            ItemEffect::MetalPowder if def == stat::DEF => {
                let applies = self.item(target.0, target.1) == ItemEffect::MetalPowder
                    && self.untransformed_ditto(target.0, target.1);
                let effect = StatModifier::chain_if(applies, 2 * calc::MOD_1);
                handlers.push(self.handler(target, 2, sub_order::ITEM, effect));
            }
            _ => {}
        }
        // Gen 4's `beatup` holders' onFoeModifyDef (-101), below: gathered here so that equally
        // fast holders tie in the event's sort.
        let beat_up_holders: Vec<(usize, u8)> = if self.rules.generation == 4 && def == stat::DEF {
            self.live_actives(1 - target.0)
                .into_iter()
                .filter(|&(s, p)| self.st(s, p).volatiles.one_turn.has(OneTurn::BEAT_UP))
                .collect()
        } else {
            Vec::new()
        };
        for &holder in &beat_up_holders {
            handlers.push(self.handler(holder, -101, sub_order::CONDITION, StatModifier::None));
        }
        let mut defense = self.run_stat_event(defense, handlers);
        // ...and its onFoeModifyDef (-101) the target's set species' base Defense: for any
        // physical hit on a foe of a `beatup` holder while it lasts (to the residual), whoever
        // attacks; an ally of the holder keeps its own Defense.
        if !beat_up_holders.is_empty() {
            defense = u32::from(
                dex.species(self.sheet(target.0, target.1).set_species)
                    .base_stats[stat::DEF],
            );
        }
        // Gen 3's Beat Up's volatile's onFoeModifySpD (priority -101, last): a special move at
        // a foe of a live Beat Up user this turn meets the target's base Defense (its set's
        // species), whoever's move it is. Two equally fast holders tie in the sort.
        if self.rules.generation == 3 && def == stat::SPD {
            let holders: Vec<i16> = self
                .live_actives(1 - target.0)
                .into_iter()
                .filter(|&(s, p)| self.st(s, p).volatiles.one_turn.has(OneTurn::BEAT_UP))
                .map(|(s, p)| self.st(s, p).speed)
                .collect();
            if !holders.is_empty() {
                if holders.len() > 1 && holders[0] == holders[1] {
                    self.tie_draw(2);
                }
                let species = self.sheet(target.0, target.1).set_species;
                defense = u32::from(self.dex().species(species).base_stats[stat::DEF]);
            }
        }
        // Gen 4 and before: Explosion and Self-Destruct halve the Defense they hit.
        if self.rules.generation <= 4
            && def == stat::DEF
            && matches!(data.id.as_str(), "explosion" | "selfdestruct")
        {
            defense = (defense / 2).max(1);
        }
        // Gen 4's ModifyDamagePhase1 and Phase2 run before the random factor (their ties draw).
        let gen4 = (self.rules.generation <= 4).then(|| self.gen4_stages(used, target, crit));
        // Gen 3's ModifyDamage runs before the random factor too (data/mods/gen3/scripts.ts
        // modifyDamage; gen 4's after it): its ties draw first (gen3doublescustomgame 51450
        // battle 91, a confusion self-hit in Fly's charge turn on a Minimized Pokémon).
        let gen3_modify_damage = (self.rules.generation == 3)
            .then(|| self.modify_damage(used, target, crit, effectiveness.clamp(-6, 6)));
        let roll = self.rng.random(16);
        // WeatherModifyDamage: rain and sun strengthen Water or Fire moves and weaken the other.
        // Mega Sol's handler (priority 1) runs sun's and ends the event.
        // Sun's handler first makes Hydro Steam stronger, not weaker, from a user in the sun; the
        // rest read the target's weather (Utility Umbrella). Primordial Sea's and Desolate
        // Land's strengthen theirs (the other type fails).
        let hydro_steam =
            data.id == "hydrosteam" && self.weather_of((side, user), true) == Weather::Sun;
        let weather = match (self.weather_of(target, true), move_type) {
            _ if hydro_steam => calc::MOD_1_5,
            (Weather::Rain | Weather::HeavyRain, Some(Type::Water))
            | (Weather::Sun | Weather::HarshSun, Some(Type::Fire)) => calc::MOD_1_5,
            (Weather::Rain, Some(Type::Fire)) | (Weather::Sun, Some(Type::Water)) => calc::MOD_0_5,
            _ => calc::MOD_1,
        };
        let modify_damage = match gen3_modify_damage {
            Some(modifier) => modifier,
            None => self.modify_damage(used, target, crit, effectiveness.clamp(-6, 6)),
        };
        calc::damage(&DamageInput {
            level: source_sheet.level,
            base_power,
            attack,
            defense,
            weather,
            // Gen 3's spread modifier is only for an allAdjacentFoes move (Earthquake and
            // Explosion, which hit the ally too, have none).
            spread: spread
                && (self.rules.generation != 3 || data.target == MoveTarget::AllAdjacentFoes),
            // `this.battle.gen > 6 ? 0.25 : 0.5`.
            parental_bond_hit: (used.parental_bond && hit_number > 1).then_some(
                if self.rules.generation <= 6 {
                    calc::MOD_0_5
                } else {
                    1024
                },
            ),
            protect_pierced: self.protect_pierced & (1 << (pokemon_code(target.0, target.1) - 1))
                != 0,
            crit,
            crit_double: self.rules.generation <= 5,
            roll,
            stab: self.stab(side, user, data, move_type, user_ability),
            effectiveness,
            // Gen 6+: Facade ignores the burn's halving; so does a user with Guts.
            burned_physical: physical
                && self.mon(side, user).status == Status::Burn
                && (data.script != Script::Facade || self.rules.generation <= 5)
                && user_ability != Ability::Guts,
            min_one: self.rules.generation == 5,
            screen: modify_damage,
            wraps: !self.rules.math_trunc(),
            gen4,
        })
    }

    /// Gen 4's ModifyDamagePhase1 and ModifyDamagePhase2 (data/mods/gen4): the flashfire
    /// volatile's 1.5 for a Fire move and the screens' (onAnyModifyDamagePhase1: not on a
    /// critical hit, 2/3 with an ally beside the target), chained; then the user's Metronome
    /// volatile's 1 + its count / 10, Me First's 1.5 and Life Orb's 1.3 (not for a future move),
    /// each a float. Life Orb's onBasePower also gives the user its `lifeorb` volatile against a
    /// target with no Substitute (the recoil).
    /// Ties: every Reflect and Light Screen on the field gathers an onAnyModifyDamagePhase1
    /// handler (a side condition: no speed, sub-order 4), so two or more draw a shuffle; the
    /// user's Metronome and Me First volatiles tie in ModifyDamagePhase2.
    fn gen4_stages(&mut self, used: MoveUse, target: (usize, u8), crit: bool) -> calc::Gen4Stages {
        let MoveUse {
            side, user, data, ..
        } = used;
        let screens = self
            .sides
            .iter()
            .map(|s| usize::from(s.reflect > 0) + usize::from(s.light_screen > 0))
            .sum();
        self.tie_draw(screens);
        let source = self.st(side, user);
        if source.volatiles.assorted.metronome() && source.volatiles.one_turn.has(OneTurn::ME_FIRST)
        {
            self.tie_draw(2);
        }
        let source = self.st(side, user);
        let mut phase1 = calc::MOD_1;
        if source.volatiles.flash_fire
            && used.move_type == Some(Type::Fire)
            && self.ability(side, user) == Ability::FlashFire
        {
            phase1 = calc::chain_modify(phase1, calc::MOD_1_5);
        }
        let side_state = &self.sides[target.0];
        let screen = match data.category {
            Category::Status => false,
            _ if used.physical => side_state.reflect > 0,
            _ => side_state.light_screen > 0,
        };
        if screen && !crit && target != (side, user) {
            let allies = self.live_actives(target.0).len();
            let modifier = if allies > 1 { 2730 } else { calc::MOD_0_5 };
            phase1 = calc::chain_modify(phase1, modifier);
        }
        let mut phase2 = [1.0; 3];
        if source.volatiles.assorted.metronome() {
            phase2[0] = 1.0 + f64::from(source.metronome.count) / 10.0;
        }
        if source.volatiles.one_turn.has(OneTurn::ME_FIRST) {
            phase2[1] = 1.5;
        }
        if self.item(side, user) == ItemEffect::LifeOrb {
            if self.st(target.0, target.1).volatiles.substitute == 0 {
                self.move_life_orb = true;
                self.life_orb_volatile |= 1 << (side * MAX_TEAM + usize::from(user));
            }
            if !data.flags.has("futuremove") {
                phase2[2] = 1.3;
            }
        }
        calc::Gen4Stages {
            phase1,
            phase2,
            gen3: self.rules.generation == 3,
            physical: used.physical,
        }
    }

    /// `Pokemon.runEffectiveness` of a move of `move_type` (`None`: typeless) at `target`, type by
    /// type: Freeze-Dry's onEffectiveness makes Water weak to it, Flying Press's adds Flying's
    /// matchup, and Thousand Arrows' makes it neutral on an ungrounded Flying type. Delta
    /// Stream's (priority -1, after those): nothing is super effective on the Flying type (Cloud
    /// Nine suppresses it). Tar Shot's (priority -2, last) makes a Fire move one step more
    /// effective on the first type, `???` too (a pure Electric or Fire type that lost it to
    /// Double Shock or Burn Up has only that), so a tarred Flying type takes Fire moves super
    /// effectively even in the strong winds. Iron Ball's: a Ground move is neutral on each type
    /// of a Flying holder (unless already grounded by Ingrain, Smack Down or Gravity). A Stellar
    /// move is super effective on a Terastallized target.
    pub(super) fn run_effectiveness(
        &self,
        data: &MoveData,
        move_type: Option<Type>,
        target: (usize, u8),
    ) -> i8 {
        let defender = self.st(target.0, target.1);
        let types = self.types(target.0, target.1);
        // A Pokémon whose only type became `???` (the engine keeps no `???`) has that one type.
        let typeless = [Type::Unknown];
        let defender_types: &[Type] = if types.is_empty() { &typeless } else { &types };
        // (Gen 4's Iron Ball has no onEffectiveness: data/mods/gen4/items.ts.)
        let iron_ball = move_type == Some(Type::Ground)
            && self.rules.generation >= 5
            && self.item(target.0, target.1) == ItemEffect::IronBall
            && defender_types.contains(&Type::Flying)
            && !defender.volatiles.lingering.ingrain()
            && !defender.volatiles.smack_down
            && self.field.gravity == 0;
        // Thousand Arrows' onEffectiveness: a Ground move is neutral on each type of a Flying
        // type that is not grounded (`runImmunity('Ground')`: Ring Target's onNegateImmunity
        // grounds it).
        let ring_target = self.item(target.0, target.1) == ItemEffect::RingTarget;
        let thousand_arrows_neutral = move_type == Some(Type::Ground)
            && defender_types.contains(&Type::Flying)
            && !self.grounded_negated(target.0, target.1, ring_target);
        let strong_winds = self.weather() == Weather::StrongWinds;
        let stellar_on_tera =
            move_type == Some(Type::Stellar) && self.mon(target.0, target.1).terastallized();
        move_type.filter(|_| !iron_ball).map_or(0, |t| {
            if stellar_on_tera {
                return 1;
            }
            let chart = &self.dex().type_chart;
            let tar_shot = t == Type::Fire && defender.volatiles.tar_shot;
            defender_types
                .iter()
                .enumerate()
                .map(|(i, &d)| {
                    let e = match data.script {
                        Script::FreezeDry if d == Type::Water => 1,
                        Script::ThousandArrows if thousand_arrows_neutral => 0,
                        Script::FlyingPress => {
                            chart.effectiveness(t, &[d]) + chart.effectiveness(Type::Flying, &[d])
                        }
                        _ => chart.effectiveness(t, &[d]),
                    };
                    // Delta Stream's runs before Tar Shot's: a Fire move on a tarred Flying type
                    // is super effective in the strong winds.
                    let e = if strong_winds && d == Type::Flying && e > 0 {
                        0
                    } else {
                        e
                    };
                    e + i8::from(tar_shot && i == 0)
                })
                .sum()
        })
    }

    /// The Protosynthesis or Quark Drive volatile's handler for `stat` on `pokemon` (onModifyAtk
    /// and onModifySpA 5, onModifyDef and onModifySpD 6): 5325/4096 if it is the boosted stat,
    /// unless the ability is ignored.
    fn push_paradox_handler(
        &self,
        handlers: &mut Handlers<StatModifier>,
        (side, pokemon): (usize, u8),
        stat: usize,
    ) {
        let Some(best) = self.st(side, pokemon).volatiles.paradox_stat() else {
            return;
        };
        let priority = if matches!(stat, stat::ATK | stat::SPA) {
            5
        } else {
            6
        };
        // (gen9dlc1's condition reads no ignoringAbility.)
        let applies = best == stat
            && (self.gen9_predlc() || self.ability(side, pokemon) != Ability::NoAbility);
        let effect = StatModifier::chain_if(applies, 5325);
        handlers.push(self.handler((side, pokemon), priority, sub_order::CONDITION, effect));
    }

    /// Flower Gift's onAllyModifyAtk (priority 3) and onAllyModifySpD (4) from each live holder
    /// on `pokemon`'s side, itself included (breakable): 1.5 in `pokemon`'s sun
    /// (`effectiveWeather`: Utility Umbrella) from a Cherrim.
    fn push_flower_gift_handlers(
        &self,
        handlers: &mut Handlers<StatModifier>,
        pokemon: (usize, u8),
        priority: i16,
    ) {
        for (s, p) in self.live_actives(pokemon.0) {
            if self.st(s, p).ability == Ability::FlowerGift {
                let dex = self.dex();
                let base = self.mon(s, p).base_species(dex, self.sheet(s, p));
                // (Gen 4's for any holder: data/mods/gen4/abilities.ts.)
                let applies = self.breakable_ability(s, p) == Ability::FlowerGift
                    && (self.rules.generation <= 4 || dex.species(base).base_species == "Cherrim")
                    && self.weather_is_sun(pokemon);
                let effect = StatModifier::chain_if(applies, calc::MOD_1_5);
                handlers.push(self.handler((s, p), priority, sub_order::ABILITY, effect));
            }
        }
    }

    /// The Ruin abilities' onAnyModifyAtk, onAnyModifySpA, onAnyModifyDef and onAnyModifySpD
    /// (`stat` 0 to 3: Tablets, Vessel, Sword and Beads of Ruin), from every live holder (equally
    /// fast ones tie): 0.75 for a Pokémon without the ability itself, from the first holder whose
    /// handler runs for the move (`move.ruinedAtk`; for Defense and Special Defense, the first
    /// that still has the ability). Not breakable.
    fn push_ruin_handlers(
        &self,
        handlers: &mut Handlers<StatModifier>,
        (side, pokemon): (usize, u8),
        stat: u8,
    ) {
        let ruin = RUINS[usize::from(stat)];
        let immune = self.has_ability(side, pokemon, ruin);
        for (s, p) in (0..2).flat_map(|s| self.live_actives(s)) {
            if self.st(s, p).ability == ruin {
                let effect = if immune || self.ability(s, p) != ruin {
                    StatModifier::None
                } else {
                    StatModifier::Ruin {
                        holder: pokemon_code(s, p),
                        stat,
                    }
                };
                handlers.push(self.handler((s, p), 0, sub_order::ABILITY, effect));
            }
        }
    }

    /// The STAB modifier (modifyDamage): 1.5 for a move of the user's types, counting the ones it
    /// had before Terastallizing; 2 for its Tera type when that was one of them. A Stellar
    /// Pokémon's first move of each type gets 2 (STAB) or 4915/4096 (not), once per type
    /// (Terapagos-Stellar every time), and every hit of that move. Then ModifySTAB:
    /// Adaptability makes STAB of its current types 2, or 2.25 from 2. The `???` type never
    /// gets STAB.
    fn stab(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        move_type: Option<Type>,
        ability: Ability,
    ) -> calc::Modifier {
        let Some(t) = move_type.filter(|&t| t != Type::Unknown) else {
            return calc::MOD_1;
        };
        // A combined pledge's onModifyMove sets `forceSTAB`.
        let force = data.extra.get("forceSTAB").is_some_and(|v| v == true)
            || self.move_pledge_combo(side, user, data).is_some();
        let current = self.types(side, user).contains(&t);
        let is_stab = force || current || self.pre_tera_types(side, user).contains(&t);
        let mut stab = if is_stab { calc::MOD_1_5 } else { calc::MOD_1 };
        match self.terastallized_type(side, user) {
            Some(Type::Stellar) => {
                let bit = 1 << t as u32;
                if self.mon(side, user).stellar_boosted & bit == 0 || self.move_stellar_boosted {
                    stab = if is_stab { 2 * calc::MOD_1 } else { 4915 };
                    self.move_stellar_boosted = true;
                    if self.dex().species(self.species_of(side, user)).id != "terapagosstellar" {
                        self.mon_mut(side, user).stellar_boosted |= bit;
                    }
                }
            }
            tera => {
                if tera == Some(t) && self.pre_tera_types(side, user).contains(&t) {
                    stab = 2 * calc::MOD_1;
                }
                if ability == Ability::Adaptability && (force || current) {
                    stab = if stab == 2 * calc::MOD_1 {
                        9216
                    } else {
                        2 * calc::MOD_1
                    };
                }
            }
        }
        stab
    }

    /// `runEvent('ModifyDamage')` for one hit: every handler is gathered (whether or not it
    /// applies), sorted by its holder's speed (screens, as side conditions, have none) then
    /// sub-order, ties shuffled, and the modifiers chain in that order.
    /// - The user's: its Metronome volatile's (sub-order 2; by how many times in a row the move
    ///   was used, double from 5), its ability's (7: Sniper 1.5 on a critical hit, Tinted Lens
    ///   doubles a resisted hit, Neuroforce 5120/4096 on a super-effective one), its item's (8:
    ///   Life Orb, and Expert Belt on a super-effective hit).
    /// - The target's (onSourceModifyDamage): Glaive Rush's, Minimize's (moves that stomp on
    ///   small targets) and Dig's or Dive's (Earthquake and Magnitude, or Surf and Whirlpool)
    ///   double (2); then its ability (7): Multiscale halves at full HP, Filter and Solid Rock
    ///   make a super-effective hit 0.75, Fluffy doubles Fire and halves contact, Punk Rock
    ///   halves sound, Aura Guard halves contact, Ice Scales halves special hits, and (not
    ///   breakable) Prism Armor makes a super-effective hit 0.75 and Shadow Shield halves at
    ///   full HP; then its item (8): a damage-reducing berry halves a super-effective hit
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
        let gen4 = self.rules.generation <= 4;
        if source.volatiles.assorted.metronome() && !gen4 {
            let boost =
                [4096, 4915, 5734, 6553, 7372, 8192][usize::from(source.metronome.count.min(5))];
            handlers.push(self.handler(attacker, 0, sub_order::CONDITION, Fixed(boost)));
        }
        if matches!(
            source.ability,
            Ability::Sniper | Ability::TintedLens | Ability::Neuroforce
        ) {
            let modifier = match self.ability(side, user) {
                Ability::Sniper if crit => calc::MOD_1_5,
                Ability::TintedLens if effectiveness < 0 => 2 * calc::MOD_1,
                Ability::Neuroforce if effectiveness > 0 => 5120,
                _ => calc::MOD_1,
            };
            handlers.push(self.handler(attacker, 0, sub_order::ABILITY, Fixed(modifier)));
        }
        let item = self.item(side, user);
        let item_modifier = match self.held_item(side, user) {
            // (Gen 4's is in ModifyDamagePhase2.)
            ItemEffect::LifeOrb if gen4 => None,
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
        if defender.volatiles.glaive_rush {
            handlers.push(self.handler(target, 0, sub_order::CONDITION, Fixed(doubled(true))));
        }
        // Dynamax's onSourceModifyDamage: Behemoth Blade, Behemoth Bash and Dynamax Cannon deal
        // double to a Dynamaxed target.
        if defender.volatiles.dynamax > 0 {
            let modifier = doubled(matches!(
                data.id.as_str(),
                "behemothbash" | "behemothblade" | "dynamaxcannon"
            ));
            handlers.push(self.handler(target, 0, sub_order::CONDITION, Fixed(modifier)));
        }
        if defender.volatiles.assorted.minimize() {
            let modifier = doubled(data.flags.has("minimize"));
            handlers.push(self.handler(target, 0, sub_order::CONDITION, Fixed(modifier)));
        }
        if let Some(state @ ("fly" | "dig" | "dive")) = hiding {
            let applies = state == "dig" && matches!(data.id.as_str(), "earthquake" | "magnitude")
                || state == "dive" && matches!(data.id.as_str(), "surf" | "whirlpool")
                || state == "fly" && matches!(data.id.as_str(), "gust" | "twister");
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
                | Ability::IceScales
                | Ability::PrismArmor
                | Ability::ShadowShield
        ) {
            let target_mon = self.mon(target.0, target.1);
            // Prism Armor and Shadow Shield are not breakable.
            let ability = match self.ability(target.0, target.1) {
                ability @ (Ability::PrismArmor | Ability::ShadowShield) => ability,
                _ => self.breakable_ability(target.0, target.1),
            };
            let modifier = match ability {
                Ability::Multiscale | Ability::ShadowShield
                    if target_mon.hp >= target_mon.max_hp() =>
                {
                    calc::MOD_0_5
                }
                Ability::Filter | Ability::SolidRock | Ability::PrismArmor if effectiveness > 0 => {
                    calc::MOD_0_75
                }
                Ability::IceScales if !used.physical => calc::MOD_0_5,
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
            // (Gen 4's Chople Berry returns at once for a crash move's damage, and only it can
            // meet one: data/mods/gen4/items.ts.)
            let applies = self.item(target.0, target.1) == ItemEffect::Berry(Berry::Resist(t))
                && !self.move_crash_damage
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
        // (Gen 4's are in ModifyDamagePhase1.)
        let mut screen = Some(self.screen_modifier(used, target, crit));
        for s in self.sides.iter().filter(|_| !gen4) {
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

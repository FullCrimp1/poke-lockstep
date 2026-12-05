//! Gen 2's own versions of the functions data/mods/gen2/scripts.ts replaces (a mod that replaces
//! a whole function gets a per-gen mirror): getStat, getDamage, boostBy, runMove, tryMoveHit and
//! moveHit.

use super::*;
use crate::types::Matchup;

/// Gen 2's stage multipliers (getStat): `[1, 1.5, 2, 2.5, 3, 3.5, 4]` up,
/// `[100, 66, 50, 40, 33, 28, 25] / 100` down.
const RAISED: [f64; 7] = [1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0];
const LOWERED: [u32; 7] = [100, 66, 50, 40, 33, 28, 25];

/// getDamage's critical hit odds out of 256 by crit stage (`critMult`).
const CRIT_MULT: [u32; 6] = [0, 17, 32, 64, 85, 128];

/// tryMoveHit's accuracy stage multipliers: `positiveBoostTable` and `negativeBoostTable`.
const ACCURACY_UP: [f64; 7] = [1.0, 1.33, 1.66, 2.0, 2.33, 2.66, 3.0];
const ACCURACY_DOWN: [f64; 7] = [1.0, 0.75, 0.6, 0.5, 0.43, 0.36, 0.33];

/// The moves gen 2's King's Rock adds its 12% flinch to (data/mods/gen2/items.ts), whether or
/// not they flinch already.
pub(super) const GEN2_KINGS_ROCK: [&str; 92] = [
    "absorb",
    "aeroblast",
    "barrage",
    "beatup",
    "bide",
    "bonerush",
    "bonemerang",
    "cometpunch",
    "counter",
    "crabhammer",
    "crosschop",
    "cut",
    "dig",
    "doublekick",
    "doubleslap",
    "doubleedge",
    "dragonrage",
    "drillpeck",
    "eggbomb",
    "explosion",
    "extremespeed",
    "falseswipe",
    "feintattack",
    "flail",
    "fly",
    "frustration",
    "furyattack",
    "furycutter",
    "furyswipes",
    "gigadrain",
    "hiddenpower",
    "highjumpkick",
    "hornattack",
    "hydropump",
    "jumpkick",
    "karatechop",
    "leechlife",
    "machpunch",
    "magnitude",
    "megadrain",
    "megakick",
    "megapunch",
    "megahorn",
    "mirrorcoat",
    "nightshade",
    "outrage",
    "payday",
    "peck",
    "petaldance",
    "pinmissile",
    "pound",
    "present",
    "pursuit",
    "psywave",
    "quickattack",
    "rage",
    "rapidspin",
    "razorleaf",
    "razorwind",
    "return",
    "reversal",
    "rockthrow",
    "rollout",
    "scratch",
    "seismictoss",
    "selfdestruct",
    "skullbash",
    "skyattack",
    "slam",
    "slash",
    "snore",
    "solarbeam",
    "sonicboom",
    "spikecannon",
    "strength",
    "struggle",
    "submission",
    "superfang",
    "surf",
    "swift",
    "tackle",
    "takedown",
    "thief",
    "thrash",
    "triplekick",
    "twineedle",
    "visegrip",
    "vinewhip",
    "vitalthrow",
    "watergun",
    "waterfall",
    "wingattack",
];

/// Gen 2's King's Rock flinch: 12% (`kingsrock`, which a sleeping or frozen target does not
/// escape).
pub(super) fn gen2_kings_rock_flinch() -> &'static crate::dex::Secondary {
    static FLINCH: std::sync::OnceLock<crate::dex::Secondary> = std::sync::OnceLock::new();
    FLINCH.get_or_init(|| crate::dex::Secondary {
        chance: Some(12),
        boosts: None,
        self_boosts: None,
        status: None,
        volatile_status: Some("flinch".into()),
    })
}

impl Battle {
    /// Gen 2's `residualdmg` helper (data/mods/gen2/conditions.ts) for burn and poison: 1/16 of
    /// max HP times the Toxic counter (at least 1) with a `residualdmg` volatile, else 1/8.
    fn gen2_residual_damage(&mut self, side: usize, pokemon: u8) {
        let max_hp = u32::from(self.mon(side, pokemon).max_hp());
        let residual = self.st(side, pokemon).volatiles.gen1_residual;
        let damage = if residual > 0 {
            (max_hp / 16 * u32::from(residual - 1)).max(1)
        } else {
            (max_hp / 8).max(1)
        };
        self.deal_damage(side, pokemon, damage);
    }

    /// Gen 2's AfterMoveSelf (runMove: after the move, unless it switches its user out or the
    /// foe has fainted; or after BeforeMove stopped it), by priority: residualdmg's counter
    /// (100) rises for a burned or poisoned Pokémon; burn and poison (3) through
    /// [`Battle::gen2_residual_damage`], Toxic 1/16 times the counter; Leech Seed (2) drains
    /// 1/8 to the Pokémon in the seeder's slot; Nightmare (1) a quarter while asleep; Curse (0) a
    /// quarter.
    pub(super) fn gen2_after_move_self(&mut self, side: usize, user: u8) {
        if self.slot_of(side, user).is_none() {
            return;
        }
        let status = self.mon(side, user).status;
        let poisoned = matches!(status, Status::Burn | Status::Poison | Status::Toxic);
        if poisoned && self.st(side, user).volatiles.gen1_residual > 0 {
            let v = &mut self.st_mut(side, user).volatiles;
            v.gen1_residual = v.gen1_residual.saturating_add(1);
        }
        match status {
            Status::Burn | Status::Poison => self.gen2_residual_damage(side, user),
            Status::Toxic => {
                let max_hp = u32::from(self.mon(side, user).max_hp());
                let counter = u32::from(self.st(side, user).volatiles.gen1_residual.max(1) - 1);
                self.deal_damage(side, user, (max_hp / 16).max(1) * counter);
            }
            _ => {}
        }
        let lingering = self.st(side, user).volatiles.lingering;
        let seed = lingering.leech_seed();
        if seed != 0 && self.mon(side, user).hp > 0 {
            let (s, position) = crate::battle::slot_from_code(seed);
            if let Some(leecher) = self.sides[s].active[position]
                && !self.mon(s, leecher).fainted()
                && self.mon(s, leecher).hp > 0
            {
                let max_hp = u32::from(self.mon(side, user).max_hp());
                let dealt = self.deal_damage(side, user, (max_hp / 8).max(1));
                if dealt > 0 {
                    self.heal_from((s, leecher), dealt, (side, user));
                }
            }
        }
        let base_max = u32::from(self.base_max_hp(side, user));
        if self.st(side, user).volatiles.nightmare && self.mon(side, user).status == Status::Sleep {
            self.deal_damage(side, user, (base_max / 4).max(1));
        }
        if self.st(side, user).volatiles.lingering.curse() {
            self.deal_damage(side, user, (base_max / 4).max(1));
        }
    }

    /// Gen 2's AfterSwitchInSelf (runSwitch, unless the side lost a Pokémon this turn or this
    /// one was dragged in): a burned or poisoned Pokémon (a badly poisoned one is plain poisoned
    /// by now) takes [`Battle::gen2_residual_damage`] (a status's handler, before the
    /// volatile's); then residualdmg's counter rises, if it came through Baton Pass.
    pub(super) fn gen2_after_switch_in_self(&mut self, side: usize, pokemon: u8) {
        let status = self.mon(side, pokemon).status;
        if matches!(status, Status::Burn | Status::Poison) && self.mon(side, pokemon).hp > 0 {
            self.gen2_residual_damage(side, pokemon);
        }
        let status = self.mon(side, pokemon).status;
        if matches!(status, Status::Burn | Status::Poison | Status::Toxic)
            && self.st(side, pokemon).volatiles.gen1_residual > 0
        {
            let v = &mut self.st_mut(side, pokemon).volatiles;
            v.gen1_residual = v.gen1_residual.saturating_add(1);
        }
    }

    /// Gen 2's confusion self-hit (data/mods/gen2/conditions.ts): getDamage of a typeless
    /// 40-power physical move at the user itself, with no critical hit, no damage roll, and the
    /// chosen move's `selfdestruct` halving Defense; then directDamage (no Damage event).
    pub(super) fn gen2_confusion_hit(&mut self, side: usize, user: u8, selfdestruct: bool) {
        let level = u32::from(self.sheet(side, user).level);
        let mut attack = self.gen2_get_stat((side, user), stat::ATK, false, false);
        let mut defense = self.gen2_get_stat((side, user), stat::DEF, false, false);
        let wrap = if self.rules.math_trunc() {
            u32::MAX
        } else {
            0xff
        };
        if attack >= 256 || defense >= 256 {
            attack = ((attack / 4) & wrap).max(1);
            defense = ((defense / 4) & wrap).max(1);
        }
        if selfdestruct {
            defense = (defense / 2).max(1);
        }
        let damage = ((level * 2 / 5 + 2) * 40 * attack / defense / 50).clamp(1, 997) + 2;
        self.deal_damage_after_event(side, user, damage);
    }

    /// Gen 2's Belly Drum (data/mods/gen2/moves.ts), which always fails as a move ("did
    /// nothing"): at +6 Attack nothing; at half HP or less, +2 Attack anyway; otherwise half
    /// the max HP (direct damage), then as many stages, two at a time, as keep Attack (unmodified)
    /// under 999.
    pub(super) fn gen2_belly_drum(&mut self, (s, p): (usize, u8)) {
        let original = self.st(s, p).boosts[0];
        if original >= 6 {
            return;
        }
        let mut raise = [0; 7];
        let (hp, max_hp) = (self.mon(s, p).hp, self.mon(s, p).max_hp());
        if 2 * u32::from(hp) <= u32::from(max_hp) {
            raise[0] = 2;
            self.boost_by((s, p), &raise, None, BoostCause::Other);
            return;
        }
        self.direct_damage(s, p, (u32::from(max_hp) / 2).max(1));
        let mut current = original;
        let reached = loop {
            if current >= 6 {
                break current;
            }
            let at = current;
            current += 1;
            if current < 6 {
                current += 1;
            }
            self.st_mut(s, p).boosts[0] = at;
            let attack = self.gen2_get_stat((s, p), stat::ATK, false, true);
            self.st_mut(s, p).boosts[0] = original;
            if attack >= 999 {
                break current - 1;
            }
        };
        raise[0] = reached - original;
        self.boost_by((s, p), &raise, None, BoostCause::Other);
    }

    /// Gen 2's Counter and Mirror Coat damageCallback (no beforeTurnCallback; it runs in
    /// getDamage, after the accuracy roll): the newest attack this turn, by the move its
    /// attacker last used, of the move's category (the dex's: Hidden Power is physical), for
    /// twice its damage (0 for none); otherwise false, which fails the hit.
    pub(super) fn gen2_counter(&mut self, side: usize, user: u8, data: &MoveData) -> u32 {
        let (code, id, damage) = self.st(side, user).gen2_attacked;
        let (s, p) = pokemon_from_code(code.max(1));
        let dex = self.dex();
        let last = if code != 0 && self.slot_of(s, p).is_some() {
            match self.st(s, p).volatiles.locks.last_move() {
                Some(STRUGGLE) => dex.move_id("struggle"),
                _ => self.gen1_last_move_id(s, p),
            }
        } else {
            None
        };
        let wanted = if data.id == "counter" {
            Category::Physical
        } else {
            Category::Special
        };
        if code == 0
            || id.is_none()
            || last != id
            || id.is_some_and(|m| dex.move_data(m).category != wanted)
        {
            self.gen2_damage_failed = true;
            return 0;
        }
        2 * u32::from(damage)
    }

    /// Gen 2's lockedmove onEnd (its duration out): confusion starts afresh, unless Safeguard
    /// guards the side (data/mods/gen2/conditions.ts).
    pub(super) fn gen2_end_locked_move(&mut self, side: usize, pokemon: u8) {
        let v = &mut self.st_mut(side, pokemon).volatiles;
        v.rampage.end_locked();
        v.confusion = 0;
        self.reconcile_volatile_order();
        if self.sides[side].safeguard == 0 {
            self.add_volatile_from((side, pokemon), "confusion", (side, pokemon), "lockedmove");
        }
    }

    /// Gen 2's getStat (`stat` an index without HP's offset: [`stat::ATK`] and up): the stored
    /// stat by its stage unless `unboosted`; paralysis quarters Speed; burn halves Attack unless
    /// `unmodified`; 1 to 999; then, unless `unboosted`, Reflect and Light Screen double Defense
    /// and Special Defense; Thick Club (Cubone, Marowak) and Light Ball (Pikachu) double, Metal
    /// Powder (Ditto) adds half.
    pub(super) fn gen2_get_stat(
        &self,
        (side, pokemon): (usize, u8),
        stat_index: usize,
        unboosted: bool,
        unmodified: bool,
    ) -> u32 {
        let mut value = u32::from(self.st(side, pokemon).stats[stat_index - stat::ATK]);
        if !unboosted {
            let boost = self.st(side, pokemon).boosts[stat_index - 1].clamp(-6, 6);
            value = if boost >= 0 {
                (f64::from(value) * RAISED[boost as usize]) as u32
            } else {
                value * LOWERED[(-boost) as usize] / 100
            };
        }
        let status = self.mon(side, pokemon).status;
        if status == Status::Paralysis && stat_index == stat::SPE {
            value /= 4;
        }
        if !unmodified && status == Status::Burn && stat_index == stat::ATK {
            value /= 2;
        }
        value = value.clamp(1, 999);
        if !unboosted
            && (stat_index == stat::DEF && self.sides[side].reflect > 0
                || stat_index == stat::SPD && self.sides[side].light_screen > 0)
        {
            value *= 2;
        }
        let dex = self.dex();
        let base = dex
            .species(
                self.mon(side, pokemon)
                    .base_species(dex, self.sheet(side, pokemon)),
            )
            .name
            .as_str();
        let item = self
            .mon(side, pokemon)
            .item()
            .map(|id| dex.item(id).id.as_str());
        match (base, item, stat_index) {
            ("Cubone" | "Marowak", Some("thickclub"), stat::ATK)
            | ("Pikachu", Some("lightball"), stat::SPA) => value *= 2,
            ("Ditto", Some("metalpowder"), stat::DEF | stat::SPD) => value = value * 3 / 2,
            _ => {}
        }
        value
    }

    /// Gen 2's accuracy (tryMoveHit): out of 255 (`accuracy * 255 / 100`, a one-hit KO 2 more
    /// per level above the target's, which a lower level fails), the user's accuracy and the
    /// target's evasion stages by their tables, 1 to 255; Bright Powder takes 20; Lock-On's
    /// Accuracy makes it sure; 255 never misses (no draw), else randomChance(accuracy, 256).
    pub(super) fn gen2_accuracy_check(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
        sure_hit: bool,
    ) -> bool {
        let level = |b: &Battle, (s, p): (usize, u8)| i32::from(b.sheet(s, p).level);
        let ohko = data.effects.ohko.is_some();
        if ohko && level(self, (side, user)) < level(self, target) {
            return false;
        }
        // onModifyMove: Thunder never misses in rain and has 50% accuracy in sun.
        let accuracy = match (data.script, self.accuracy_weather(data)) {
            _ if sure_hit => None,
            (Script::RainAccuracy, Weather::Rain) => None,
            (Script::RainAccuracy, Weather::Sun) => data.accuracy.map(|_| 50),
            _ => data.accuracy.map(i32::from),
        };
        if self.locked_on(side, user, target) {
            return true;
        }
        let Some(accuracy) = accuracy else {
            return true;
        };
        let mut accuracy = accuracy * 255 / 100;
        if ohko {
            accuracy = (accuracy + 2 * (level(self, (side, user)) - level(self, target))).min(255);
        }
        let mut scaled = f64::from(accuracy);
        let boost = self.st(side, user).boosts[5].clamp(-6, 6);
        scaled *= if boost > 0 {
            ACCURACY_UP[boost as usize]
        } else {
            ACCURACY_DOWN[boost.unsigned_abs() as usize]
        };
        if !data.effects.ignore_evasion {
            let evasion = self.st(target.0, target.1).boosts[6].clamp(-6, 6);
            if evasion > 0 {
                scaled *= ACCURACY_DOWN[evasion as usize];
            } else if evasion < 0 {
                scaled *= ACCURACY_UP[evasion.unsigned_abs() as usize];
            }
        }
        let mut accuracy = (scaled as i32).clamp(1, 255);
        // ModifyAccuracy: the target's Bright Powder.
        if self.item(target.0, target.1) == ItemEffect::BrightPowder {
            accuracy -= 20;
        }
        let accuracy = accuracy.max(0) as u32;
        accuracy == 255 || self.rng.chance(accuracy, 256)
    }

    /// Gen 2's crit stage: ModifyCritRatio on `move.critRatio` (1 for most moves): Focus
    /// Energy +1, Scope Lens +1, then (priority -1) Stick (Farfetch'd) and Lucky Punch
    /// (Chansey) make it 3 whatever it was; 0 to 5.
    fn gen2_crit_ratio(&self, side: usize, user: u8, data: &MoveData) -> usize {
        let dex = self.dex();
        let species = &dex.species(self.species_of(side, user)).name;
        let focus = u8::from(self.st(side, user).volatiles.assorted.focus_energy());
        let ratio = match self.item(side, user) {
            ItemEffect::Stick if species == "Farfetch\u{2019}d" => 3,
            ItemEffect::LuckyPunch if species == "Chansey" => 3,
            ItemEffect::ScopeLens => data.crit_ratio + focus + 1,
            _ => data.crit_ratio + focus,
        };
        usize::from(ratio.min(5))
    }

    /// Gen 2's getDamage from the base power on (the OHKO, fixed and callback damage before it
    /// are [`Battle::get_damage`]'s): the power callbacks, the crit by stage out of 256, BasePower
    /// (Dig's and Fly's doubling), the stats (a crit ignores the stages, the burn drop and the
    /// screens only when the attacker's stage is no higher than the defender's), Present's
    /// glitch, the /4 and 8-bit roll-over for a stat of 256 or more, Self-Destruct's halved
    /// Defense, the formula (crit x2, ModifyDamage's type items x1.1, 1 to 997, + 2), weather,
    /// STAB, effectiveness in steps and the 217-255 roll (not for Flail and Reversal).
    pub(super) fn gen2_formula(
        &mut self,
        used: MoveUse,
        target: (usize, u8),
        hit_number: u8,
    ) -> u32 {
        let MoveUse {
            side,
            user,
            data,
            move_type,
            physical,
            ..
        } = used;
        let effects = &data.effects;
        let base = u32::from(data.base_power);
        let (user_hp, user_max) = (
            u32::from(self.mon(side, user).hp),
            u32::from(self.mon(side, user).max_hp()),
        );
        let mut base_power = match data.script {
            Script::Present | Script::Magnitude => used.present.map_or(base, u32::from),
            Script::HiddenPower => u32::from(self.hp_sheet(side, user).hp_power),
            Script::Pursuit if self.switching_out(target.0, target.1) => 2 * base,
            Script::Happiness => {
                let happiness = u32::from(self.sheet(side, user).happiness);
                let happiness = if data.id == "frustration" {
                    255 - happiness
                } else {
                    happiness
                };
                // `|| null`: no power fails the hit.
                happiness * 10 / 25
            }
            Script::FuryCutter => self.fury_cutter_power(side, user, data, hit_number),
            Script::Rollout => self.rollout_power(side, user, data),
            Script::TripleAxel => base * u32::from(hit_number),
            Script::Reversal => match (user_hp * 48 / user_max).max(1) {
                ..2 => 200,
                2..5 => 150,
                5..10 => 100,
                10..17 => 80,
                17..33 => 40,
                _ => 20,
            },
            _ => base,
        };
        if base_power == 0 {
            // A basePowerCallback's null (Return, Frustration) fails; a 0 (Present's heal) is
            // no damage.
            if data.script == Script::Happiness {
                self.gen2_damage_failed = true;
            }
            return 0;
        }
        // Flail and Reversal (gen 2's willCrit false) never crit and draw nothing.
        let no_variance = data.script == Script::Reversal;
        // (No critical hit for Future Sight's damage, worked out as it is used.)
        let crit = effects.will_crit
            || !no_variance && !self.move_no_crit && {
                let ratio = self.gen2_crit_ratio(side, user, data);
                ratio > 0 && self.rng.chance(CRIT_MULT[ratio], 256)
            };
        let bit = 1 << (target.0 * MAX_TEAM + usize::from(target.1));
        if crit {
            self.crit_hits |= bit;
        } else {
            self.crit_hits &= !bit;
        }
        // BasePower: Dig's and Fly's onSourceBasePower double Earthquake and Magnitude, and
        // Gust and Twister, on a target hiding there.
        match self.semi_invulnerable(target.0, target.1) {
            Some("dig") if matches!(data.id.as_str(), "earthquake" | "magnitude") => {
                base_power *= 2
            }
            Some("fly") if matches!(data.id.as_str(), "gust" | "twister") => base_power *= 2,
            _ => {}
        }
        let mut level = u32::from(self.sheet(side, user).level);
        let (atk, def) = if physical {
            (stat::ATK, stat::DEF)
        } else {
            (stat::SPA, stat::SPD)
        };
        let ignored = crit
            && self.st(side, user).boosts[atk - 1] <= self.st(target.0, target.1).boosts[def - 1];
        let mut attack = self.gen2_get_stat((side, user), atk, ignored, ignored);
        let mut defense = self.gen2_get_stat(target, def, ignored, false);
        if effects.ignore_defensive {
            defense = self.gen2_get_stat(target, def, true, true);
        }
        // Beat Up (`move.allies`): the next ally's level and base Attack against the
        // defender's base Defense (the species' own).
        if data.script == Script::BeatUp
            && let Some(ally) = used.beat_up[usize::from(hit_number.max(1)) - 1].checked_sub(1)
        {
            let dex = self.dex();
            level = u32::from(self.sheet(side, ally).level);
            attack = u32::from(dex.species(self.species_of(side, ally)).base_stats[stat::ATK]);
            defense =
                u32::from(dex.species(self.species_of(target.0, target.1)).base_stats[stat::DEF]);
        }
        // Present's glitch: Attack 10, the Defense and level from the index of the attacker's
        // and the defender's last type.
        if data.id == "present" {
            let index = |t: Type| match t {
                Type::Normal => 0,
                Type::Fighting => 1,
                Type::Flying => 2,
                Type::Poison => 3,
                Type::Ground => 4,
                Type::Rock => 5,
                Type::Bug => 7,
                Type::Ghost => 8,
                Type::Steel => 9,
                Type::Fire => 20,
                Type::Water => 21,
                Type::Grass => 22,
                Type::Electric => 23,
                Type::Psychic => 24,
                Type::Ice => 25,
                Type::Dragon => 26,
                Type::Dark => 27,
                _ => 0,
            };
            let last = |types: Types| types.iter().last().copied().map_or(0, index);
            attack = 10;
            defense = last(self.types(side, user)).max(1);
            level = last(self.types(target.0, target.1)).max(1);
        }
        // trunc(x, 8), which a Custom Game's Math.trunc leaves whole (no roll-over).
        let wrap = if self.rules.math_trunc() {
            u32::MAX
        } else {
            0xff
        };
        if attack >= 256 || defense >= 256 {
            attack = ((attack / 4) & wrap).max(1);
            defense = ((defense / 4) & wrap).max(1);
        }
        if effects.selfdestruct.is_some() && def == stat::DEF {
            defense = (defense / 2).max(1);
        }
        let mut damage = level * 2 / 5 + 2;
        damage = damage * base_power * attack / defense / 50;
        if crit {
            damage *= 2;
        }
        // ModifyDamage: the type items (and Pink and Polkadot Bow for Normal) x1.1. Gen 2's
        // Dragon Fang has none (data/mods/gen2/items.ts: only its onModifySpA goes); Dragon
        // Scale is the Dragon one.
        let boosted = match self.item(side, user) {
            ItemEffect::TypeBoost(Type::Dragon)
                if self
                    .mon(side, user)
                    .item()
                    .is_some_and(|id| self.dex().item(id).id == "dragonfang") =>
            {
                None
            }
            ItemEffect::TypeBoost(t) => Some(t),
            ItemEffect::Bow => Some(Type::Normal),
            _ => None,
        };
        let mut modified = f64::from(damage);
        if boosted.is_some() && boosted == move_type {
            modified *= 1.1;
        }
        // Minimize's onSourceModifyDamage: x2 (a chained modifier, applied to the event's
        // result) for a `minimize` move (Stomp). runEvent applies a chained modifier only to a
        // whole, non-negative result: after a type item's x1.1 left a fraction (12 to 13.2, and
        // in floating point even 10 to 11.000000000000002), the x2 is lost.
        damage = if self.st(target.0, target.1).volatiles.assorted.minimize()
            && data.flags.has("minimize")
            && modified == modified.floor()
        {
            ((((modified * 8192.0) as u64) + 2047) / 4096) as u32
        } else {
            modified as u32
        };
        damage = damage.clamp(1, 997) + 2;
        let fire_or_beam = move_type == Some(Type::Fire) || data.id == "solarbeam";
        match self.weather() {
            Weather::Rain if move_type == Some(Type::Water) => damage = damage * 3 / 2,
            Weather::Sun if move_type == Some(Type::Fire) => damage = damage * 3 / 2,
            Weather::Rain if fire_or_beam => damage /= 2,
            Weather::Sun if move_type == Some(Type::Water) => damage /= 2,
            _ => {}
        }
        if let Some(t) = move_type {
            if self.types(side, user).contains(&t) {
                damage += damage / 2;
            }
            let type_mod: i32 = self
                .types(target.0, target.1)
                .iter()
                .map(
                    |&target_type| match self.dex().type_chart.matchup(t, target_type) {
                        Matchup::Weak => 1,
                        Matchup::Resists => -1,
                        Matchup::Neutral | Matchup::Immune => 0,
                    },
                )
                .sum();
            if type_mod > 0 {
                self.super_effective_hits |= bit;
                damage *= if type_mod >= 2 { 4 } else { 2 };
            } else if type_mod < 0 {
                damage /= 2;
                if type_mod <= -2 {
                    damage /= 2;
                }
            }
        }
        if !no_variance && damage > 1 {
            damage = damage * self.rng.random_range(217, 256) / 255;
        }
        damage.max(1)
    }
}

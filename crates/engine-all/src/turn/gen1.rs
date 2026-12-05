//! Gen 1's own versions of the functions data/mods/gen1/scripts.ts replaces (a mod that replaces
//! a whole function gets a per-gen mirror): stat stages through `modifiedStats`, getDamage, and
//! the move pipeline (runMove, useMove, useMoveInner, tryMoveHit, moveHit) for plain moves, then
//! the multi-turn conditions and the special moves.

use super::*;
use crate::battle::{Gen1Lock, Gen1Selection, Volatiles};
use crate::dex::MoveEffects;
use crate::types::Matchup;
use hp::DamageEffect;

/// What gen 1's getDamage returns: false (the move fails), undefined (no damage, the move goes
/// on: a move of no power), or an amount (before moveHit caps it at the target's HP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gen1Damage {
    Fail,
    Nothing,
    Amount(u32),
}

/// Gen 1's stage multipliers (boostBy): `[1, 1.5, 2, 2.5, 3, 3.5, 4]` up,
/// `[100, 66, 50, 40, 33, 28, 25] / 100` down.
const RAISED: [f64; 7] = [1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0];
const LOWERED: [u8; 7] = [100, 66, 50, 40, 33, 28, 25];

/// scripts.ts's SKIP_LASTDAMAGE: moves that leave `lastDamage` as it was.
const SKIP_LASTDAMAGE: [&str; 24] = [
    "confuseray",
    "conversion",
    "counter",
    "focusenergy",
    "glare",
    "haze",
    "leechseed",
    "lightscreen",
    "mimic",
    "mist",
    "poisongas",
    "poisonpowder",
    "recover",
    "reflect",
    "rest",
    "softboiled",
    "splash",
    "stunspore",
    "substitute",
    "supersonic",
    "teleport",
    "thunderwave",
    "toxic",
    "transform",
];

/// The binding moves: their `self` volatile is partialtrappinglock.
const TRAPPING_MOVES: [&str; 4] = ["wrap", "bind", "clamp", "firespin"];

/// scripts.ts's TWO_TURN_MOVES: no PP and no `lastMove` on the charging turn.
const TWO_TURN_MOVES: [&str; 6] = [
    "dig",
    "fly",
    "razorwind",
    "skullbash",
    "skyattack",
    "solarbeam",
];

impl Battle {
    /// Gen 1's `Battle.boost`: TryBoost (Mist's, not yet: no gen 1 move sets it), then stat by
    /// stat (in stat order) `boostBy`, with no getCappedBoost first. `None` at 0 HP (Showdown's
    /// 0), otherwise whether any stat moved (a stat at 999 raised, or at 1 lowered, does not
    /// count).
    pub(super) fn gen1_boost(
        &mut self,
        (side, pokemon): (usize, u8),
        boosts: &Boosts,
    ) -> Option<bool> {
        if self.mon(side, pokemon).hp == 0 {
            return None;
        }
        let mut success = false;
        for (i, &delta) in boosts.iter().enumerate() {
            if delta != 0 && self.gen1_boost_by(side, pokemon, i, delta) == Some(true) {
                success = true;
            }
        }
        Some(success)
    }

    /// Gen 1's `pokemon.boostBy` for one stat (a [`Boosts`] index): `Some(true)` if it moved,
    /// `Some(false)` (`changed = 0`) if a stat at 999 was raised or one at 1 lowered (the stage
    /// moves, then back by one), `None` if the stage was already at the end. Accuracy and
    /// evasion only move their stage; any other stat is worked out again from the stored stat
    /// (modifyStat), capped at 999 when raised.
    fn gen1_boost_by(&mut self, side: usize, pokemon: u8, i: usize, delta: i8) -> Option<bool> {
        let state = self.st_mut(side, pokemon);
        let stage = state.boosts[i];
        if delta > 0 && stage >= 6 || delta < 0 && stage <= -6 {
            return None;
        }
        state.boosts[i] = (stage + delta).clamp(-6, 6);
        // Accuracy and evasion (`boosts` indices 5 and 6) have no modified stat.
        if i >= 5 {
            return Some(true);
        }
        let m = i; // `modified` index (Attack to Speed).
        let at_end = if delta > 0 {
            state.modified[m] == 999
        } else {
            state.modified[m] == 1
        };
        if at_end {
            state.boosts[i] -= delta.signum();
            return Some(false);
        }
        let stat = stat::ATK + m;
        state.modified[m] = state.stats[m];
        let stage = state.boosts[i];
        if stage >= 0 {
            state.gen1_modify_stat(stat, RAISED[stage as usize]);
        } else {
            state.gen1_modify_stat(stat, f64::from(LOWERED[(-stage) as usize]) / 100.0);
        }
        if delta > 0 && state.modified[m] > 999 {
            state.modified[m] = 999;
        }
        Some(true)
    }

    /// Gen 1's `pokemon.clearBoosts` (Haze): every stage to 0 and the modified stats back to
    /// the stored ones (the paralysis and burn drops go too).
    pub(super) fn gen1_clear_boosts(&mut self, side: usize, pokemon: u8) {
        let state = self.st_mut(side, pokemon);
        state.boosts = [0; 7];
        state.modified = state.stats;
    }

    /// Gen 1's `getDamage` for `data` (as `move_type`, `None` for typeless) from `user` on
    /// `target`. Immunity (unless the move ignores it: a status move does), one-hit KOs
    /// (65535), fixed damage, then the formula: the critical hit by the user's species' base
    /// Speed (half, then halved again with Focus Energy (the bug) or doubled to at most 255;
    /// halved for a normal move, times 4 for a high one; at least 1 to roll), which doubles the
    /// level and reads the unmodified stats; Attack and Defense quartered once either is 256 or
    /// more; Self-Destruct and Explosion halve Defense; the result capped at 997 before the +2;
    /// STAB 1.5; each of the target's types 2 or 0.5 in turn; then 217-255/255 above 1.
    /// Not here: the damage callbacks, Reflect and Light Screen, partial trapping's Ghost 0 and
    /// repeated damage.
    pub(super) fn gen1_get_damage(
        &mut self,
        (side, user): (usize, u8),
        data: &MoveData,
        move_type: Option<Type>,
        target: (usize, u8),
    ) -> Gen1Damage {
        let effects = &data.effects;
        // (The data has `ignoreImmunity` on every status move but those that say false:
        // Thunder Wave.)
        let ignores_immunity = effects.ignore_immunity;
        if let Some(t) = move_type
            && !ignores_immunity
            && self
                .dex()
                .type_chart
                .immune(t, &self.types(target.0, target.1))
        {
            return Gen1Damage::Fail;
        }
        if effects.ohko.is_some() {
            return Gen1Damage::Amount(65535);
        }
        // damageCallback.
        match data.id.as_str() {
            // Half the target's HP, at least 1.
            "superfang" => {
                return Gen1Damage::Amount(u32::from(self.mon(target.0, target.1).hp / 2).max(1));
            }
            // random(1, trunc(1.5 * level)), failing at the levels where the game's sum wraps
            // below 2.
            "psywave" => {
                let level = u32::from(self.sheet(side, user).level);
                if (level + (level >> 1)) & 0xff < 2 {
                    return Gen1Damage::Fail;
                }
                return Gen1Damage::Amount(self.rng.random_range(1, level * 3 / 2));
            }
            // Twice the last damage, if the target's side did not select Counter and the move it
            // last used was a damaging Normal or Fighting move.
            "counter" => {
                let foe = self.sides[target.0].gen1;
                let counterable = Gen1Selection::move_id(foe.used).is_some_and(|id| {
                    let m = self.dex().move_data(id);
                    m.base_power > 0 && matches!(m.move_type, Type::Normal | Type::Fighting)
                });
                let counter = self
                    .dex()
                    .move_id("counter")
                    .map(|id| Gen1Selection::code(Some(id)));
                if Some(foe.enemy_selected) == counter || !counterable || self.last_damage == 0 {
                    return Gen1Damage::Fail;
                }
                return Gen1Damage::Amount(2 * u32::from(self.last_damage));
            }
            _ => {}
        }
        match effects.fixed_damage {
            Some(FixedDamage::Level) => {
                return Gen1Damage::Amount(u32::from(self.sheet(side, user).level));
            }
            Some(FixedDamage::Amount(hp)) => return Gen1Damage::Amount(u32::from(hp)),
            None => {}
        }
        // A Normal binding move hits a Ghost for 0; a locked target takes the lock's damage
        // again (any move).
        if effects.self_volatile.as_deref() == Some("partialtrappinglock")
            && data.move_type == Type::Normal
            && self.types(target.0, target.1).contains(&Type::Ghost)
        {
            return Gen1Damage::Amount(0);
        }
        let lock = Gen1Lock(self.st(side, user).volatiles.gen1_lock);
        if lock.0 != 0 && lock.locked() == pokemon_code(target.0, target.1) {
            return Gen1Damage::Amount(u32::from(lock.damage()));
        }
        if data.base_power == 0 {
            return Gen1Damage::Nothing;
        }
        let base_power = u32::from(data.base_power);
        let mut crit = effects.will_crit;
        if !crit {
            let base_speed = self
                .dex()
                .species(self.sheet(side, user).species)
                .base_stats[stat::SPE];
            let mut chance = u32::from(base_speed) / 2;
            if self.st(side, user).volatiles.assorted.focus_energy() {
                chance /= 2;
            } else {
                chance = (chance * 2).clamp(1, 255);
            }
            if data.crit_ratio == 1 {
                chance /= 2;
            } else if data.crit_ratio == 2 {
                chance = (chance * 4).clamp(1, 255);
            }
            if chance > 0 {
                crit = self.rng.chance(chance, 256);
            }
        }
        let physical = data.category == Category::Physical;
        let (atk, def) = if physical {
            (stat::ATK, stat::DEF)
        } else {
            (stat::SPA, stat::SPD)
        };
        let mut level = u32::from(self.sheet(side, user).level);
        // getStat: the modified stat, or with `unmodified` (a critical hit) `baseStoredStats`,
        // the Pokémon's own (a transformed one's from before it transformed).
        // Reflect and Light Screen (gen 1's volatiles) double the defense, unless the hit is
        // critical (it reads the unmodified stat).
        let screen = if physical {
            Volatiles::GEN1_REFLECT
        } else {
            Volatiles::GEN1_LIGHT_SCREEN
        };
        let screened = self.st(target.0, target.1).volatiles.gen1_screens & screen != 0;
        let (mut attack, mut defense) = if crit {
            level *= 2;
            (
                u32::from(self.sheet(side, user).stats[atk]),
                u32::from(self.sheet(target.0, target.1).stats[def]),
            )
        } else {
            (
                u32::from(self.st(side, user).modified[atk - stat::ATK]),
                u32::from(self.st(target.0, target.1).modified[def - stat::ATK])
                    * if screened { 2 } else { 1 },
            )
        };
        // trunc(x, 8), which a Custom Game's Math.trunc leaves whole (no roll-over).
        let wrap = if self.rules.math_trunc() {
            u32::MAX
        } else {
            0xff
        };
        level &= wrap;
        if attack >= 256 || defense >= 256 {
            attack = ((attack / 4) & wrap).max(1);
            defense = (defense / 4) & wrap;
            // (The game would crash; Showdown uses 1.)
            if defense == 0 {
                defense = 1;
            }
        }
        if effects.selfdestruct.is_some() && def == stat::DEF {
            defense = (defense / 2).max(1);
        }
        let mut damage = level * 2 / 5 + 2;
        damage = damage * base_power * attack / defense;
        damage = (damage / 50).min(997) + 2;
        if let Some(t) = move_type {
            if self.types(side, user).contains(&t) {
                damage += damage / 2;
            }
            for &target_type in self.types(target.0, target.1).iter() {
                match self.dex().type_chart.matchup(t, target_type) {
                    Matchup::Weak => damage = damage * 20 / 10,
                    Matchup::Resists => damage = damage * 5 / 10,
                    Matchup::Neutral | Matchup::Immune => {}
                }
            }
        }
        if damage > 1 {
            damage = damage * self.rng.random_range(217, 256) / 255;
        }
        Gen1Damage::Amount(damage)
    }

    /// Gen 1's `runMove`: BeforeMove (see [`Battle::gen1_before_move`]); a Pokémon that cannot
    /// move still runs AfterMoveSelf (`abortMove`: its poison or burn, waking). Otherwise the
    /// move's PP (by the slot chosen: `lastSelectedMoveSlot`; 0 PP underflows to 63, or below 0
    /// in a Custom Game), then
    /// useMove.
    pub(super) fn gen1_run_move(&mut self, action: Action) {
        let side = usize::from(action.side);
        let user = action.pokemon;
        if self.mon(side, user).fainted() || self.slot_of(side, user).is_none() {
            return;
        }
        let mut data = self.move_data(side, user, action.move_slot);
        // A Fight with no move selected yet (a frozen or sleeping Pokémon whose side has only
        // switched) runs `nomove`; only a thaw before it acts gets it past BeforeMove.
        if self.sides[side].gen1.selected == Gen1Selection::NO_MOVE
            && action.move_slot < STRUGGLE
            && let Some(nomove) = self.dex().gen1_nomove.as_ref()
        {
            data = nomove;
        }
        self.active_pokemon = pokemon_code(side, user);
        let target = self.gen1_target(side);
        // `cannotmove` (a partially trapped Pokémon's Fight): abortMove, AfterMoveSelf only.
        if action.move_slot == RECHARGE && self.st(side, user).volatiles.must_recharge == 0 {
            self.gen1_after_move_self(side, user);
            return;
        }
        if !self.gen1_before_move(side, user, data) {
            self.gen1_after_move_self(side, user);
            return;
        }
        // runMove's target (the user for a self-targeting move: Metronome, Mirror Move) has its
        // `subFainted` cleared.
        let move_target = if data.target == MoveTarget::SelfTarget {
            Some((side, user))
        } else {
            target
        };
        if let Some((s, p)) = move_target {
            self.mon_mut(s, p).set_gen1_sub_fainted(false);
        }
        // Locked moves (getLockedMove, getSemiLockedMove: lockedmove, rage, Bide) spend no PP;
        // a two-turn move spends it on its second turn.
        let v = self.st(side, user).volatiles;
        let charged = v.charging.two_turn() > 0;
        let locked = charged
            || v.rampage.locked() > 0
            || v.rage
            || v.bide.duration() > 0
            || v.gen1_lock != 0;
        let two_turn = TWO_TURN_MOVES.contains(&data.id.as_str());
        // (Struggle, even a held one, spends none.)
        // deductPP: from the slot last selected (`lastSelectedMoveSlot`), a Mimic slot's base
        // slot kept in step.
        let slot = self.sides[side].gen1.slot;
        if action.move_slot != STRUGGLE
            && (!locked && !two_turn || charged)
            && data.id != "struggle"
            && self.moves_of(side, user)[usize::from(slot)].is_some()
        {
            // trunc(pp - 1, 6): 0 underflows to 63, unless a Custom Game's Math.trunc keeps it
            // below 0 (128 and up here: see `pp_of`).
            let math_trunc = self.rules.math_trunc();
            let pp = self.pp_mut(side, user, slot);
            *pp = if math_trunc {
                pp.wrapping_sub(1)
            } else {
                (*pp + 63) % 64
            };
            let left = *pp;
            if self.mimicked(side, user, slot) {
                self.mon_mut(side, user).pp[usize::from(slot)] = left;
            }
        }
        self.gen1_use_move(side, user, data, target, action.move_slot);
    }

    /// The foe a gen 1 move aims at: the only foe (singles), if it is on the field.
    fn gen1_target(&self, side: usize) -> Option<(usize, u8)> {
        self.sides[1 - side].active[0].map(|p| (1 - side, p))
    }

    /// Gen 1's BeforeMove handlers, by priority: freeze (12: cannot move), sleep (10: the
    /// counter goes down, and the Pokémon cannot move even on the turn it wakes), flinch (8),
    /// mustrecharge (7), confusion (3: the counter goes down, ending it at 0; otherwise half the
    /// time a 40-power typeless hit on itself from its modified Attack and Defense), paralysis
    /// (2: 63 in 256). Returns whether the Pokémon may move.
    fn gen1_before_move(&mut self, side: usize, user: u8, data: &MoveData) -> bool {
        let status = self.mon(side, user).status;
        if status == Status::Freeze {
            self.st_mut(side, user).volatiles.locks.clear_last_move();
            return false;
        }
        if status == Status::Sleep {
            let mon = self.mon_mut(side, user);
            mon.status_time = mon.status_time.saturating_sub(1);
            self.st_mut(side, user).volatiles.locks.clear_last_move();
            return false;
        }
        // partiallytrapped (9): the Pokémon cannot move.
        if self.st(side, user).volatiles.traps.bind() > 0 {
            return false;
        }
        if self.st(side, user).volatiles.one_turn.has(OneTurn::FLINCH) {
            return false;
        }
        if self.st(side, user).volatiles.must_recharge > 0 {
            self.st_mut(side, user).volatiles.must_recharge = 0;
            self.reconcile_volatile_order();
            return false;
        }
        // Disable (6): its time goes down, ending it at 0; otherwise the disabled move (Bide
        // while biding) cannot be used, and a charge is lost.
        let locks = self.st(side, user).volatiles.locks;
        if locks.disable() > 0 {
            let time = locks.disable() - 1;
            let slot = locks.disable_slot();
            self.st_mut(side, user)
                .volatiles
                .locks
                .set_disable_duration(time);
            if time == 0 {
                self.st_mut(side, user).volatiles.locks.set_disable(0, 0);
                self.reconcile_volatile_order();
            } else {
                // `effectState.move`: the move as Disable started, by id (not the slot now).
                let disabled = self
                    .st(side, user)
                    .disabled_move_id
                    .or_else(|| self.moves_of(side, user)[usize::from(slot)]);
                let used = if self.st(side, user).volatiles.bide.duration() > 0 {
                    self.dex().move_id("bide")
                } else {
                    data.move_id
                };
                // (By id: Struggle for want of PP is a disabled held Struggle too.)
                let dex = self.dex();
                let used_id = used.map_or(data.id.as_str(), |id| dex.move_data(id).id.as_str());
                if disabled.is_some_and(|id| dex.move_data(id).id == used_id) {
                    let charging = &mut self.st_mut(side, user).volatiles.charging;
                    charging.set_two_turn(0);
                    charging.set_gen1_lock_slot(None);
                    self.reconcile_volatile_order();
                    return false;
                }
            }
        }
        if self.st(side, user).volatiles.confusion > 0 {
            let state = self.st_mut(side, user);
            state.volatiles.confusion -= 1;
            if state.volatiles.confusion == 0 {
                self.reconcile_volatile_order();
            } else if !self.rng.chance(128, 256) {
                let state = self.st(side, user);
                let level = u32::from(self.sheet(side, user).level);
                let attack = u32::from(state.modified[0]);
                let defense = u32::from(state.modified[1]).max(1);
                let damage = (level * 2 / 5 + 2) * attack * 40 / defense / 50 + 2;
                self.gen1_direct_damage(side, user, damage);
                // The self-hit ends Bide, twoturnmove, invulnerability and lockedmove (and
                // partial trapping).
                let v = &mut self.st_mut(side, user).volatiles;
                v.charging = Default::default();
                v.rampage.end_locked();
                v.bide = Default::default();
                v.gen1_lock = 0;
                self.reconcile_volatile_order();
                return false;
            }
        }
        if status == Status::Paralysis && self.rng.chance(63, 256) {
            // Full paralysis ends twoturnmove but not invulnerability (the Dig/Fly bug), Bide and
            // lockedmove (and partial trapping).
            let charging = &mut self.st_mut(side, user).volatiles.charging;
            if charging.two_turn() > 0 {
                charging.set_two_turn(0);
                charging.set_gen1_lock_slot(None);
            }
            let v = &mut self.st_mut(side, user).volatiles;
            v.rampage.end_locked();
            v.bide = Default::default();
            v.gen1_lock = 0;
            self.reconcile_volatile_order();
            return false;
        }
        // partialtrappinglock (0): it ends if its Pokémon is no longer the one in front.
        let lock = Gen1Lock(self.st(side, user).volatiles.gen1_lock);
        if lock.0 != 0
            && self
                .gen1_target(side)
                .is_none_or(|(s, p)| pokemon_code(s, p) != lock.locked())
        {
            self.st_mut(side, user).volatiles.gen1_lock = 0;
            self.reconcile_volatile_order();
        }
        // Bide (0): `lastDamage` is added and the time goes down; at 0 it hits the foe for
        // twice the damage stored (none stored: it just ends), and the Pokémon does not move.
        let bide = self.st(side, user).volatiles.bide;
        if bide.duration() > 0 {
            let time = bide.duration() - 1;
            let last = u32::from(self.last_damage);
            let v = &mut self.st_mut(side, user).volatiles;
            v.bide.add_total(last);
            v.bide.set_duration(time);
            if time == 0 {
                let damage = 2 * u32::from(v.bide.total());
                v.bide = Default::default();
                self.reconcile_volatile_order();
                if damage > 0
                    && let Some(target) = self.gen1_target(side)
                {
                    self.gen1_fixed_hit(target, (side, user), damage);
                }
            }
            return false;
        }
        true
    }

    /// Gen 1's `useMove` and `useMoveInner`: the move becomes the Pokémon's `lastMove`; it fails
    /// with no target; `lastDamage` goes to 0; tryMoveHit; then AfterMove (mustrecharge's: none
    /// after a knockout) and AfterMoveSelf (unless the target fainted).
    fn gen1_use_move(
        &mut self,
        side: usize,
        user: u8,
        data: &'static MoveData,
        target: Option<(usize, u8)>,
        move_slot: u8,
    ) {
        let target = if data.target == MoveTarget::SelfTarget {
            Some((side, user))
        } else {
            target
        };
        let two_turn = TWO_TURN_MOVES.contains(&data.id.as_str());
        let charged = self.st(side, user).volatiles.charging.two_turn() > 0;
        // The charging turn of a two-turn move does not update `lastMove`.
        if !two_turn || charged {
            self.gen1_set_last_move(side, user, data);
        }
        // useMove: the side's `lastMove` and `lastEnemyMove` (Counter reads them).
        // (Struggle for want of PP as the dex's Struggle: Counter counts it.)
        let id = data.move_id.or_else(|| {
            (data.id == "struggle")
                .then(|| self.dex().move_id("struggle"))
                .flatten()
        });
        let code = Gen1Selection::code(id);
        let selection = &mut self.sides[side].gen1;
        selection.announced = code;
        selection.used = code;
        // The two-turn moves' onTryMove: the second turn ends twoturnmove and invulnerability
        // and goes on; the first starts them (invulnerability for Dig and Fly) and stops.
        let mut charging_now = false;
        if two_turn {
            let charging = &mut self.st_mut(side, user).volatiles.charging;
            if charging.two_turn() > 0 {
                *charging = Default::default();
            } else {
                charging.set_two_turn(1);
                charging.set_gen1_lock_slot(Some(move_slot));
                if matches!(data.id.as_str(), "dig" | "fly") {
                    charging.set_move(Some(0), 0, 0);
                }
                charging_now = true;
            }
            self.reconcile_volatile_order();
        }
        if !charging_now
            && let Some(t) = target
            && !self.mon(t.0, t.1).fainted()
            && self.mon(t.0, t.1).hp > 0
        {
            // The binding moves' onTryMove: the target's recharge ends.
            if TRAPPING_MOVES.contains(&data.id.as_str()) {
                self.st_mut(t.0, t.1).volatiles.must_recharge = 0;
            }
            if !SKIP_LASTDAMAGE.contains(&data.id.as_str()) {
                self.last_damage = 0;
            }
            let hit = self.gen1_try_move_hit(t, (side, user), data);
            // A miss (or failure) ends partialtrappinglock.
            if !hit && self.slot_of(side, user).is_some() {
                self.st_mut(side, user).volatiles.gen1_lock = 0;
            }
            // Disable, Self-Destruct and Explosion build the target's Rage even if they miss
            // or fail.
            if (data.effects.selfdestruct.is_some() || data.id == "disable")
                && self.slot_of(t.0, t.1).is_some()
                && self.mon(t.0, t.1).hp > 0
                && self.st(t.0, t.1).volatiles.rage
                && self.st(t.0, t.1).boosts[0] < 6
            {
                self.gen1_boost(t, &[1, 0, 0, 0, 0, 0, 0]);
            }
            // High Jump Kick's and Jump Kick's onMoveFail: 1 HP of crash damage.
            if !hit && matches!(data.id.as_str(), "highjumpkick" | "jumpkick") {
                self.gen1_direct_damage(side, user, 1);
            }
        }
        // useMove never runs AfterMove and AfterMoveSelf for Metronome (the called move's
        // useMove does).
        if data.id == "metronome" {
            return;
        }
        // useMove runs AfterMove and AfterMoveSelf for a Mirror Move only when it failed (the
        // foe has no last move, or it was Mirror Move): the copied move's useMove ran them.
        if data.id == "mirrormove" {
            let foe_last = self
                .gen1_target(side)
                .and_then(|(s, p)| self.gen1_last_move_id(s, p));
            if foe_last.is_some_and(|id| self.dex().move_data(id).id != "mirrormove") {
                return;
            }
        }
        // (AfterMove and AfterMoveSelf run even for a user that fainted: its Leech Seed still
        // heals the seeder.)
        if self.slot_of(side, user).is_none() {
            return;
        }
        // partialtrappinglock's onAfterMove: gone after a knockout; on its last turn both
        // Pokémon are fakepartiallytrapped (unless it lasted 5 turns), otherwise the target is
        // partially trapped again (maybeLocked after the first turn).
        let lock = Gen1Lock(self.st(side, user).volatiles.gen1_lock);
        if lock.0 != 0
            && let Some(t) = target
        {
            if self.mon(t.0, t.1).hp == 0 {
                self.st_mut(side, user).volatiles.gen1_lock = 0;
            } else if lock.duration() == 1 {
                if lock.total() != 5 {
                    self.st_mut(side, user).volatiles.gen1_fake = 2 | pokemon_code(t.0, t.1) << 2;
                    self.st_mut(t.0, t.1).volatiles.gen1_fake = 2 | pokemon_code(side, user) << 2;
                }
            } else {
                self.gen1_trap(t, (side, user));
                if lock.total() > lock.duration() {
                    self.st_mut(t.0, t.1).volatiles.traps.set_bind_banded(true);
                }
            }
            self.reconcile_volatile_order();
        }
        // mustrecharge's onAfterMove: gone after a knockout.
        if let Some(t) = target
            && self.mon(t.0, t.1).hp == 0
            && self.slot_of(side, user).is_some()
        {
            self.st_mut(side, user).volatiles.must_recharge = 0;
        }
        if target.is_none_or(|t| self.mon(t.0, t.1).hp > 0) {
            self.gen1_after_move_self(side, user);
        }
    }

    /// Gen 1's AfterMoveSelf, by priority: the Toxic counter (residualdmg, 100) rises for a
    /// burned or poisoned Pokémon; sleep (3) ends once its counter is out; Toxic (3), burn and
    /// poison (2) take 1/16 of max HP (at least 1) times the counter (1 without one).
    fn gen1_after_move_self(&mut self, side: usize, user: u8) {
        if self.slot_of(side, user).is_none() {
            return;
        }
        let status = self.mon(side, user).status;
        let poisoned = matches!(status, Status::Burn | Status::Poison | Status::Toxic);
        // residualdmg (100): its counter rises for a burned or poisoned Pokémon.
        if poisoned && self.st(side, user).volatiles.gen1_residual > 0 {
            let v = &mut self.st_mut(side, user).volatiles;
            v.gen1_residual = v.gen1_residual.saturating_add(1);
        }
        if status == Status::Sleep && self.mon(side, user).status_time == 0 {
            self.clear_status(side, user);
        }
        // tox (3), brn and psn (2): 1/16 of max HP (at least 1) times residualdmg's counter (1
        // without one).
        if poisoned && self.mon(side, user).hp > 0 {
            let max_hp = u32::from(self.mon(side, user).max_hp());
            let residual = self.st(side, user).volatiles.gen1_residual;
            let counter = if residual > 0 {
                u32::from(residual - 1)
            } else {
                1
            };
            self.deal_damage(side, user, (max_hp / 16).max(1) * counter);
        }
        // Leech Seed (1): 1/16 of base max HP (at least 1) times the Toxic counter, which it
        // raises, to the Pokémon in the seeder's slot.
        let seed = self.st(side, user).volatiles.lingering.leech_seed();
        // (Even at 0 HP: the seeder heals the whole amount.)
        if seed != 0
            && self.slot_of(side, user).is_some()
            && let (seeder_side, position) = crate::battle::slot_from_code(seed)
            && let Some(leecher) = self.sides[seeder_side].active[position]
            && !self.mon(seeder_side, leecher).fainted()
            && self.mon(seeder_side, leecher).hp > 0
        {
            // residualdmg's counter rises and multiplies the drain.
            let counter = if self.st(side, user).volatiles.gen1_residual > 0 {
                let v = &mut self.st_mut(side, user).volatiles;
                v.gen1_residual = v.gen1_residual.saturating_add(1);
                u32::from(v.gen1_residual - 1)
            } else {
                1
            };
            let base_max = u32::from(self.base_max_hp(side, user));
            let amount = (base_max / 16).max(1) * counter;
            if self.mon(side, user).hp > 0 {
                self.deal_damage(side, user, amount);
            }
            self.heal(seeder_side, leecher, amount);
        }
    }

    /// Gen 1's `tryMoveHit`: immunity (Self-Destruct's user still faints), then accuracy out of
    /// 255 (the stages from the same table as the stats, at least 1, at most 255; a move on the
    /// user one better, so only it never misses; one-hit KOs only if the user is not slower),
    /// then the hit or hits (a multi-hit move's every hit deals the first one's damage).
    fn gen1_try_move_hit(
        &mut self,
        target: (usize, u8),
        user: (usize, u8),
        data: &'static MoveData,
    ) -> bool {
        const TABLE: [u32; 13] = [25, 28, 33, 40, 50, 66, 100, 150, 200, 250, 300, 350, 400];
        // (`nomove`'s ??? type: typeless.)
        let nomove = self
            .dex()
            .gen1_nomove
            .as_ref()
            .is_some_and(|n| std::ptr::eq(n, data));
        let move_type = (!nomove).then_some(data.move_type);
        let effects = &data.effects;
        let mut rampage_ended = false;
        // Thrash and Petal Dance: lockedmove first (2-3 turns, its accuracy from 255); on its
        // last turn the user is confused afresh (even if already confused), and lockedmove ends
        // (its onAfterMove, after this move: nothing reads it in between).
        if effects.self_volatile.as_deref() == Some("lockedmove") {
            let rampage = self.st(user.0, user.1).volatiles.rampage;
            if rampage.locked() > 0 {
                let time = rampage.locked() - 1;
                self.st_mut(user.0, user.1)
                    .volatiles
                    .rampage
                    .set_locked(time);
                if time == 0 {
                    self.st_mut(user.0, user.1).volatiles.rampage.end_locked();
                    self.st_mut(user.0, user.1).volatiles.confusion = 0;
                    self.add_volatile(user, "confusion", user);
                    rampage_ended = true;
                }
            } else {
                let time = self.rng.random_range(2, 4) as u8;
                // lockedmove names its move: one the user does not know (Mirror Move's) is
                // its called move.
                let slot = self
                    .moves_of(user.0, user.1)
                    .iter()
                    .position(|&m| m == data.move_id)
                    .map_or(CALLED, |i| i as u8);
                if slot == CALLED {
                    self.st_mut(user.0, user.1).called_move = data.move_id;
                }
                let volatiles = &mut self.st_mut(user.0, user.1).volatiles;
                volatiles.rampage.start_locked(slot, 0);
                volatiles.rampage.set_locked(time);
                volatiles.gen1_accuracy = 255;
            }
            self.reconcile_volatile_order();
        }
        // invulnerability's onInvulnerability: a Pokémon underground or in the air is missed,
        // but by its own moves, Swift and Transform.
        if target != user
            && self
                .st(target.0, target.1)
                .volatiles
                .charging
                .slot()
                .is_some()
            && !matches!(data.id.as_str(), "swift" | "transform")
        {
            self.last_damage = 0;
            if effects.selfdestruct.is_some() {
                self.faint(user.0, user.1);
            }
            return false;
        }
        // (The data has `ignoreImmunity` on every status move but those that say false:
        // Thunder Wave.)
        let ignores_immunity = effects.ignore_immunity;
        if !ignores_immunity
            && self
                .dex()
                .type_chart
                .immune(data.move_type, &self.types(target.0, target.1))
        {
            if effects.selfdestruct.is_some() {
                self.faint(user.0, user.1);
            }
            return false;
        }
        // Leech Seed's onTryImmunity: not on a Grass type.
        if data.id == "leechseed" && self.types(target.0, target.1).contains(&Type::Grass) {
            return false;
        }
        // Dream Eater's onTryImmunity (gen 4's): only a sleeping target without a substitute.
        if data.id == "dreameater"
            && (self.mon(target.0, target.1).status != Status::Sleep
                || self.st(target.0, target.1).volatiles.substitute > 0)
        {
            return false;
        }
        let mut accuracy = data.accuracy.map(u32::from);
        // partiallytrapped's onAccuracy: its trapper's moves always hit.
        let traps = self.st(target.0, target.1).volatiles.traps;
        if traps.bind() > 0 && traps.bind_source() == pokemon_code(user.0, user.1) {
            accuracy = None;
        }
        if effects.status.as_deref() == Some("slp")
            && self.st(target.0, target.1).volatiles.must_recharge > 0
        {
            accuracy = None;
        }
        if effects.ohko.is_some()
            && self.st(target.0, target.1).modified[4] > self.st(user.0, user.1).modified[4]
        {
            return false;
        }
        if let Some(a) = accuracy {
            // (`nomove`'s 100 * 81 / 256 makes 80.)
            let mut a = if nomove { 80 } else { a * 255 / 100 };
            // The Rage and Thrash/Petal Dance accuracy bug: the last turn's accuracy again.
            let v = self.st(user.0, user.1).volatiles;
            let carried = v.rampage.locked() > 0 || rampage_ended || v.rage;
            if carried {
                a = u32::from(v.gen1_accuracy);
            }
            a = a * TABLE[(self.st(user.0, user.1).boosts[5] + 6) as usize] / 100;
            if !effects.ignore_evasion {
                a = a * TABLE[(6 - self.st(target.0, target.1).boosts[6]) as usize] / 100;
            }
            a = a.clamp(1, 255);
            if carried {
                self.st_mut(user.0, user.1).volatiles.gen1_accuracy = a as u8;
            }
            if data.target == MoveTarget::SelfTarget {
                a += 1;
            }
            if !self.rng.chance(a, 256) {
                self.last_damage = 0;
                // Self-Destruct and Explosion: the user faints even after a miss.
                if effects.selfdestruct.is_some() {
                    self.faint(user.0, user.1);
                }
                return false;
            }
        }
        let mut hit = true;
        let mut sub_fainted = false;
        if let Some((low, high)) = effects.multihit {
            // (A fixed count, Double Kick's 2, is a number: no draw.)
            let hits = if low == high {
                low
            } else if (low, high) == (2, 5) {
                [2, 2, 2, 3, 3, 3, 4, 5][self.rng.sample(8)]
            } else {
                self.rng.random_range(u32::from(low), u32::from(high) + 1) as u8
            };
            let mut first = None;
            for i in 0..hits {
                if self.mon(target.0, target.1).hp == 0 || self.mon(user.0, user.1).hp == 0 {
                    break;
                }
                let had_sub = self.st(target.0, target.1).volatiles.substitute > 0;
                let last = i + 1 == hits;
                match self.gen1_move_hit(target, user, data, move_type, first, last) {
                    None => break,
                    Some(d) => {
                        if i == 0 {
                            first = Some(d);
                        }
                    }
                }
                // `subFainted`: the hits stop once the substitute breaks (or at once, while an
                // older break is still flagged: a called move's target).
                if had_sub && self.st(target.0, target.1).volatiles.substitute == 0
                    || self.mon(target.0, target.1).gen1_sub_fainted()
                {
                    sub_fainted = true;
                    break;
                }
            }
        } else {
            let had_sub = self.st(target.0, target.1).volatiles.substitute > 0 && target != user;
            if self
                .gen1_move_hit(target, user, data, move_type, None, true)
                .is_none()
            {
                hit = false;
            }
            sub_fainted = had_sub && self.st(target.0, target.1).volatiles.substitute == 0;
        }
        // Self-Destruct and Explosion: the user faints, unless the target's `subFainted` is set
        // (this move broke its substitute, or one broke earlier and no runMove at it since).
        let sub_fainted = sub_fainted || self.mon(target.0, target.1).gen1_sub_fainted();
        if effects.selfdestruct.is_some() && !sub_fainted {
            self.faint(user.0, user.1);
        }
        // frz's onAfterMoveSecondary: a move that can burn thaws its target.
        if self.mon(target.0, target.1).status == Status::Freeze
            && effects
                .secondaries
                .iter()
                .any(|s| s.status.as_deref() == Some("brn"))
        {
            self.clear_status(target.0, target.1);
        }
        hit
    }

    /// Gen 1's `moveHit` of `data` on `target`: the damage (capped at the target's HP; `fixed`
    /// for a multi-hit move's later hits), recoil, the stat changes (then the user's foe's
    /// paralysis or burn drop applies again), the status (paralysis and burn drop the stat at
    /// once; sleep lands on a recharging target whatever its status, ending the recharge), the
    /// volatile, the self effects, and the secondaries (on the last hit only; a paralysis, burn or
    /// freeze not on a target of the move's type; chances out of 256, confusion's one less).
    /// `None` if the move failed.
    fn gen1_move_hit(
        &mut self,
        target: (usize, u8),
        user: (usize, u8),
        data: &'static MoveData,
        move_type: Option<Type>,
        fixed: Option<u32>,
        last_hit: bool,
    ) -> Option<u32> {
        let effects = &data.effects;
        // Rest's onHit: fails at full HP, or when max HP - HP + 1 is a multiple of 256 (but HP
        // is not); otherwise sleep for 2 turns whatever the status (setStatus), then full HP.
        if data.id == "rest" {
            let mon = self.mon(target.0, target.1);
            let (hp, max) = (u32::from(mon.hp), u32::from(mon.max_hp()));
            if hp == max || (hp + 255 == max || hp + 511 == max) && hp % 256 != 0 {
                return None;
            }
            self.mon_mut(target.0, target.1).status = Status::None;
            if !self.try_set_status(target, Status::Sleep, user) {
                return None;
            }
            let mon = self.mon_mut(target.0, target.1);
            mon.status_time = 2;
            mon.status_start = 2;
            self.heal(target.0, target.1, max);
            return Some(0);
        }
        // Recover's and Soft-Boiled's onHit: as Rest's checks, then half of max HP.
        if matches!(data.id.as_str(), "recover" | "softboiled") {
            let mon = self.mon(target.0, target.1);
            let (hp, max) = (u32::from(mon.hp), u32::from(mon.max_hp()));
            if hp == max || (hp + 255 == max || hp + 511 == max) && hp % 256 != 0 {
                return None;
            }
            self.heal(target.0, target.1, max / 2);
            return Some(0);
        }
        // Reflect, Light Screen and Mist: volatiles on the user; Reflect and Light Screen fail
        // if already up (Mist's addVolatile does nothing then).
        if let Some(bit) = match data.id.as_str() {
            "reflect" => Some(Volatiles::GEN1_REFLECT),
            "lightscreen" => Some(Volatiles::GEN1_LIGHT_SCREEN),
            "mist" => Some(Volatiles::GEN1_MIST),
            _ => None,
        } {
            let v = &mut self.st_mut(target.0, target.1).volatiles;
            if v.gen1_screens & bit != 0 {
                return (bit == Volatiles::GEN1_MIST).then_some(0);
            }
            v.gen1_screens |= bit;
            self.reconcile_volatile_order();
            return Some(0);
        }
        // Conversion's onHit: the user takes the target's types.
        if data.id == "conversion" {
            let types = self.types(target.0, target.1).to_vec();
            let _ = self.set_types(user.0, user.1, &types);
            return Some(0);
        }
        // Haze's onHit: for every active Pokémon, the stages (and the paralysis and burn drops)
        // go; the user's foe is cured (a frozen or sleeping one's queued move becomes
        // `cannotmove`: it does nothing); Toxic is plain poison; Disable, confusion, Focus Energy,
        // Leech Seed (and Mist, Reflect and Light Screen) end.
        // Metronome's onHit: a random move of the pool (by number) is selected and used
        // (useMove), with Mirror Move's PP quirks.
        if data.id == "metronome" {
            let pool = &self.dex().metronome;
            if pool.is_empty() {
                return None;
            }
            let id = pool[self.rng.sample(pool.len())];
            self.gen1_call_move(user, id);
            return Some(0);
        }
        // Mirror Move's onHit: the foe's last move (not Mirror Move) is selected and used
        // (useMove); a two-turn move gives back the PP its second turn will spend.
        if data.id == "mirrormove" {
            let foe = self.gen1_target(user.0)?;
            let id = self.gen1_last_move_id(foe.0, foe.1)?;
            let copied = self.dex().move_data(id);
            if copied.id == "mirrormove" {
                return None;
            }
            self.gen1_call_move(user, id);
            return Some(0);
        }
        // Mimic's onHit: the slot last selected becomes a random move of the target's, with that
        // slot's PP.
        if data.id == "mimic" {
            let moves: Vec<_> = self
                .moves_of(target.0, target.1)
                .into_iter()
                .flatten()
                .collect();
            if moves.is_empty() {
                return None;
            }
            let id = moves[self.rng.sample(moves.len())];
            let slot = self.sides[user.0].gen1.slot;
            // A transformed user's slot is its copy of the target's (Transform's 5 PP kept).
            if self.st(user.0, user.1).transform.species.is_some() {
                self.st_mut(user.0, user.1).transform.moves[usize::from(slot)] = Some(id);
                return Some(0);
            }
            let pp = self.pp_of(user.0, user.1, slot);
            let state = self.st_mut(user.0, user.1);
            // A mimicked move in another slot stays (gen1_mimic2; a third would push the oldest
            // back to its own move); one in this slot is replaced.
            if state.mimic.is_some() && state.mimic_slot != slot {
                state.gen1_mimic2 = state.mimic;
                state.gen1_mimic2_slot = state.mimic_slot;
            } else if state.gen1_mimic2.is_some() && state.gen1_mimic2_slot == slot {
                state.gen1_mimic2 = None;
            }
            state.mimic = Some(id);
            state.mimic_slot = slot;
            state.mimic_pp = pp;
            state.mimic_target = 0;
            return Some(0);
        }
        // Bide's volatile: 2 or 3 turns (`time`), no damage yet.
        if data.id == "bide" {
            if self.st(user.0, user.1).volatiles.bide.duration() > 0 {
                return None;
            }
            let slot = self
                .moves_of(user.0, user.1)
                .iter()
                .position(|&m| m == data.move_id)
                .unwrap_or(0) as u8;
            let time = self.rng.random_range(2, 4) as u8;
            let bide = &mut self.st_mut(user.0, user.1).volatiles.bide;
            bide.start(slot);
            bide.set_duration(time);
            self.reconcile_volatile_order();
            return Some(0);
        }
        // Transform's onHit: transformInto (fails on a fainted target).
        if data.id == "transform" {
            return self.transform_into(user, target).then_some(0);
        }
        // Disable's onTryHit (a target with no PP left fails) and its condition's onStart: a
        // random slot with PP, for 1 to 8 turns (`time`).
        if data.id == "disable" {
            let slots: Vec<u8> = (0..4u8)
                .filter(|&i| {
                    self.moves_of(target.0, target.1)[usize::from(i)].is_some()
                        && self.pp_of(target.0, target.1, i) > 0
                })
                .collect();
            if slots.is_empty() {
                return None;
            }
            if self.st(target.0, target.1).volatiles.locks.disable() > 0 {
                return Some(0);
            }
            let slot = slots[self.rng.sample(slots.len())];
            let time = self.rng.random_range(1, 9) as u8;
            let disabled = self.moves_of(target.0, target.1)[usize::from(slot)];
            let state = self.st_mut(target.0, target.1);
            state.volatiles.locks.set_disable(time, slot);
            state.disabled_move_id = disabled;
            self.reconcile_volatile_order();
            return Some(0);
        }
        if data.id == "haze" {
            for s in 0..2 {
                let Some(p) = self.sides[s].active[0] else {
                    continue;
                };
                self.gen1_clear_boosts(s, p);
                if (s, p) != user {
                    if matches!(self.mon(s, p).status, Status::Freeze | Status::Sleep) {
                        let selection = &mut self.sides[s].gen1;
                        selection.selected = Gen1Selection::CANNOT_MOVE;
                        selection.enemy_selected = Gen1Selection::CANNOT_MOVE;
                        // changeAction to `cannotmove`: cancelled, then inserted again (it
                        // still runs: AfterMoveSelf, and its Update).
                        let queued = self.queue.iter().position(|a| {
                            a.kind == ActionKind::Move && usize::from(a.side) == s && a.pokemon == p
                        });
                        if let Some(i) = queued {
                            let action = self.queue.get(i);
                            self.queue.remove(i);
                            self.insert_action(Action {
                                move_slot: RECHARGE,
                                target: 0,
                                ..action
                            });
                        }
                    }
                    self.clear_status(s, p);
                }
                if self.mon(s, p).status == Status::Toxic {
                    // setStatus('psn'): its SetStatus event (the clauses' handlers tie) changes
                    // nothing.
                    self.set_status_event((s, p), Status::Poison, (s, p), StatusEffect::Other);
                    let mon = self.mon_mut(s, p);
                    mon.status = Status::Poison;
                    mon.set_toxic_stage(0);
                }
                let v = &mut self.st_mut(s, p).volatiles;
                v.locks.set_disable(0, 0);
                v.confusion = 0;
                v.assorted.set_focus_energy(false);
                v.lingering.set_leech_seed(0);
                v.gen1_residual = 0;
                v.gen1_screens = 0;
                // updateSpeed: the cached speed is the action speed again.
                let speed = self.action_speed(s, p) as i16;
                self.st_mut(s, p).speed = speed;
            }
            self.reconcile_volatile_order();
            return Some(0);
        }
        // Substitute's own onTryHit: nothing (null) if the user has one or less than a
        // quarter of its max HP.
        if data.id == "substitute" {
            let mon = self.mon(target.0, target.1);
            if self.st(target.0, target.1).volatiles.substitute > 0
                || u32::from(mon.hp) * 4 < u32::from(mon.max_hp())
            {
                return None;
            }
        }
        // The substitute's onTryHit (priority -1) for another Pokémon's move: a status move that
        // poisons, lowers stats, confuses, or is Lock-On, Mean Look, Mind Reader or Nightmare
        // fails (others go through); a damaging move hits the substitute instead (uncapped
        // damage: getDamage, or the last damage for a multi-hit move's later hits), with its
        // recoil, drain and confusion chance while the substitute stands, and no self effects
        // once it breaks.
        if target != user && self.st(target.0, target.1).volatiles.substitute > 0 {
            if data.category == Category::Status {
                let poisons = matches!(effects.status.as_deref(), Some("psn" | "tox"));
                let blocked = poisons
                    || effects.boosts.is_some()
                    || effects.volatile_status.as_deref() == Some("confusion")
                    || matches!(
                        data.id.as_str(),
                        "lockon" | "meanlook" | "mindreader" | "nightmare"
                    );
                if blocked {
                    return None;
                }
            } else {
                let uncapped = match fixed {
                    Some(_) => u32::from(self.last_damage),
                    None => match self.gen1_get_damage(user, data, move_type, target) {
                        Gen1Damage::Amount(d) => d,
                        Gen1Damage::Fail | Gen1Damage::Nothing => return None,
                    },
                };
                self.last_damage = uncapped.min(u32::from(u16::MAX)) as u16;
                let volatiles = &mut self.st_mut(target.0, target.1).volatiles;
                volatiles.substitute = volatiles
                    .substitute
                    .saturating_sub((100 * uncapped).min(u32::from(u16::MAX)) as u16);
                if volatiles.substitute == 0 {
                    self.mon_mut(target.0, target.1).set_gen1_sub_fainted(true);
                    self.reconcile_volatile_order();
                    // (partialtrappinglock starts even then.)
                    if effects.self_volatile.as_deref() == Some("partialtrappinglock") {
                        self.gen1_self_effects(user, effects, data);
                    }
                    return Some(0);
                }
                if uncapped > 0 {
                    self.recoil(user.0, user.1, data, uncapped);
                }
                if let Some((num, den)) = effects.drain {
                    let amount = (uncapped * num / den).max(1);
                    self.last_damage = amount as u16;
                    self.heal(user.0, user.1, amount);
                }
                if let Some(secondary) = effects
                    .secondaries
                    .iter()
                    .find(|s| s.volatile_status.as_deref() == Some("confusion"))
                {
                    let hits = match secondary.chance {
                        None => true,
                        Some(c) => self.rng.chance((u32::from(c) * 256).div_ceil(100) - 1, 256),
                    };
                    if hits {
                        self.add_volatile(target, "confusion", user);
                    }
                }
                self.gen1_self_effects(user, effects, data);
                return Some(0);
            }
        }
        let damage = match fixed {
            Some(d) => Gen1Damage::Amount(d),
            None => self.gen1_get_damage(user, data, move_type, target),
        };
        let mut dealt = 0;
        match damage {
            Gen1Damage::Fail => return None,
            Gen1Damage::Nothing => {}
            Gen1Damage::Amount(d) => {
                let d = d.min(u32::from(self.mon(target.0, target.1).hp));
                dealt =
                    self.move_damage(target.0, target.1, d, Some(user), false, DamageEffect::Move);
                self.last_damage = dealt as u16;
                if dealt > 0 {
                    self.recoil(user.0, user.1, data, dealt);
                    if let Some((num, den)) = effects.drain {
                        let amount = (dealt * num / den).max(1);
                        self.last_damage = amount as u16;
                        self.heal(user.0, user.1, amount);
                    }
                }
            }
        }
        // rage's onHit: a damaging move (not Self-Destruct or Explosion) from another Pokémon
        // raises the raging target's Attack.
        if target != user
            && data.category != Category::Status
            && effects.selfdestruct.is_none()
            && self.mon(target.0, target.1).hp > 0
            && self.st(target.0, target.1).volatiles.rage
            && self.st(target.0, target.1).boosts[0] < 6
        {
            self.gen1_boost(target, &[1, 0, 0, 0, 0, 0, 0]);
        }
        if let Some(mut boosts) = effects.boosts
            && self.mon(target.0, target.1).hp > 0
        {
            // Mist's onTryBoost: a status move's drops from another Pokémon are taken out.
            if target != user
                && data.category == Category::Status
                && self.st(target.0, target.1).volatiles.gen1_screens & Volatiles::GEN1_MIST != 0
            {
                for b in boosts.iter_mut() {
                    *b = (*b).max(0);
                }
            }
            if self.gen1_boost(target, &boosts) != Some(true) {
                return None;
            }
            self.gen1_status_drops_again(1 - user.0);
        }
        if let Some((num, den)) = effects.heal
            && self.mon(target.0, target.1).hp > 0
        {
            let max_hp = u32::from(self.mon(target.0, target.1).max_hp());
            if !self.heal(target.0, target.1, max_hp * num / den) {
                return None;
            }
        }
        if let Some(status) = effects.status.as_deref().and_then(Status::from_showdown_id) {
            self.gen1_set_status(target, status, user);
        }
        // (The binding moves' partiallytrapped: gen 1's lasts 2 turns, no draw.)
        if effects.volatile_status.as_deref() == Some("partiallytrapped") {
            if self.mon(target.0, target.1).hp > 0 {
                self.gen1_trap(target, user);
                self.reconcile_volatile_order();
            }
        } else if let Some(id) = &effects.volatile_status
            && self.add_volatile(target, id, user)
            && id == "substitute"
        {
            // Gen 1's substitute: a quarter of max HP, rounded down, plus 1.
            let hp = self.mon(target.0, target.1).max_hp() / 4 + 1;
            self.st_mut(target.0, target.1).volatiles.substitute = 100 * hp;
        }
        // Substitute's onHit: the user loses a quarter of its max HP (rounded down), if over 3.
        if data.id == "substitute" {
            let max_hp = u32::from(self.mon(target.0, target.1).max_hp());
            if max_hp > 3 {
                self.deal_damage_after_event(target.0, target.1, max_hp / 4);
            }
        }
        self.gen1_self_effects(user, effects, data);
        if self.mon(target.0, target.1).hp > 0 && last_hit {
            for secondary in &effects.secondaries {
                if let Some(status) = secondary.status.as_deref()
                    && matches!(status, "par" | "brn" | "frz")
                    && move_type.is_some_and(|t| self.types(target.0, target.1).contains(&t))
                {
                    continue;
                }
                let hits = match secondary.chance {
                    None => true,
                    Some(c) => {
                        let mut chance = (u32::from(c) * 256).div_ceil(100);
                        if secondary.volatile_status.as_deref() == Some("confusion") {
                            chance -= 1;
                        }
                        self.rng.chance(chance, 256)
                    }
                };
                if !hits {
                    continue;
                }
                if let Some(status) = secondary
                    .status
                    .as_deref()
                    .and_then(Status::from_showdown_id)
                    && self.mon(target.0, target.1).status == Status::None
                {
                    self.gen1_set_status(target, status, user);
                }
                if let Some(id) = &secondary.volatile_status
                    && self.add_volatile(target, id, user)
                    && id == "flinch"
                {
                    // Gen 1's flinch onStart: the recharge ends.
                    self.st_mut(target.0, target.1).volatiles.must_recharge = 0;
                    self.reconcile_volatile_order();
                }
                if let Some(boosts) = secondary.boosts
                    && self.gen1_boost(target, &boosts) == Some(true)
                {
                    self.gen1_status_drops_again(1 - user.0);
                }
            }
        }
        Some(dealt)
    }

    /// Gen 1's moveHit after a stat change: the foe's (the active Pokémon of `side`) paralysis
    /// quarters its modified Speed again, or its burn halves its modified Attack again.
    fn gen1_status_drops_again(&mut self, side: usize) {
        let Some(p) = self.sides[side].active[0] else {
            return;
        };
        let status = self.mon(side, p).status;
        let state = self.st_mut(side, p);
        match status {
            Status::Paralysis => state.gen1_modify_stat(stat::SPE, 0.25),
            Status::Burn => state.gen1_modify_stat(stat::ATK, 0.5),
            _ => {}
        }
    }

    /// Gen 1's status from a move: sleep on a recharging target lands whatever its status and
    /// ends the recharge; otherwise only on a target with none, and paralysis or burn drops its
    /// modified Speed or Attack at once.
    fn gen1_set_status(&mut self, target: (usize, u8), status: Status, user: (usize, u8)) {
        if status == Status::Sleep && self.st(target.0, target.1).volatiles.must_recharge > 0 {
            // (setStatus over any other status; a status the SetStatus event refuses, Sleep
            // Clause's, leaves the old one.)
            let mon = self.mon(target.0, target.1);
            let (old, time, start) = (mon.status, mon.status_time, mon.status_start);
            self.mon_mut(target.0, target.1).status = Status::None;
            if self.try_set_status(target, status, user) {
                self.st_mut(target.0, target.1).volatiles.must_recharge = 0;
                self.reconcile_volatile_order();
            } else {
                let mon = self.mon_mut(target.0, target.1);
                mon.status = old;
                mon.status_time = time;
                mon.status_start = start;
            }
            return;
        }
        if self.mon(target.0, target.1).status != Status::None {
            return;
        }
        if self.try_set_status(target, status, user) {
            let state = self.st_mut(target.0, target.1);
            match status {
                Status::Paralysis => state.gen1_modify_stat(stat::SPE, 0.25),
                Status::Burn => state.gen1_modify_stat(stat::ATK, 0.5),
                // tox's onStart (gen 2's): residualdmg, its counter at 0.
                Status::Toxic => {
                    state.volatiles.gen1_residual = 1;
                    self.reconcile_volatile_order();
                }
                _ => {}
            }
        }
    }

    /// Gen 1's AfterSwitchInSelf: a burned or poisoned Pokémon (a badly poisoned one is plain
    /// poisoned by now) loses 1/16 of its max HP (at least 1) as it comes in.
    pub(super) fn gen1_after_switch_in_self(&mut self, side: usize, pokemon: u8) {
        if self.mon(side, pokemon).hp == 0 {
            return;
        }
        if matches!(
            self.mon(side, pokemon).status,
            Status::Burn | Status::Poison | Status::Toxic
        ) {
            let max_hp = u32::from(self.mon(side, pokemon).max_hp());
            self.deal_damage(side, pokemon, (max_hp / 16).max(1));
        }
    }

    /// Gen 1's Fight button: a frozen or sleeping Pokémon not locked into a move (recharge, a
    /// two-turn move, a rampage) can only Fight, which replays its side's last selected move.
    pub(super) fn gen1_fights(&self, side: usize, pokemon: u8) -> bool {
        if self.rules.generation != 1 {
            return false;
        }
        let v = self.st(side, pokemon).volatiles;
        // (Hard locks: recharge, a two-turn move, lockedmove, Bide's semi-lock, rage.)
        let locked =
            v.must_recharge > 0 || v.charging.two_turn() > 0 || v.locked_slot().is_some() || v.rage;
        // (Partially trapped, unless `maybeLocked`: the Fight is `cannotmove`.)
        let trapped = v.traps.bind() > 0 && !v.traps.bind_banded();
        !locked
            && (matches!(
                self.mon(side, pokemon).status,
                Status::Freeze | Status::Sleep
            ) || trapped)
    }

    /// Gen 1's chooseMove: a frozen, sleeping or partially trapped Pokémon not hard-locked
    /// Fights whatever it chose (a `maybeLocked` request shows its moves, but the choice is
    /// still Fight).
    pub(super) fn gen1_fight_choice(&self, side: usize, pokemon: u8) -> bool {
        if self.rules.generation != 1 {
            return false;
        }
        let v = self.st(side, pokemon).volatiles;
        // (Hard locks: recharge, a two-turn move, lockedmove, Bide's semi-lock, rage.)
        let locked =
            v.must_recharge > 0 || v.charging.two_turn() > 0 || v.locked_slot().is_some() || v.rage;
        !locked
            && (matches!(
                self.mon(side, pokemon).status,
                Status::Freeze | Status::Sleep
            ) || v.traps.bind() > 0)
    }

    /// Gen 1's commitChoices for a move action: a Fight keeps the last selected move (the side's
    /// enemy sees the move in the last selected slot); Struggle is selected as itself; a free
    /// choice selects and announces the move in its slot; a locked move changes only what the
    /// enemy sees.
    pub(super) fn gen1_commit_choice(&mut self, side: usize, pokemon: u8, move_slot: u8) {
        let moves = self.moves_of(side, pokemon);
        let in_slot =
            |slot: u8| Gen1Selection::code(moves.get(usize::from(slot)).copied().flatten());
        let v = self.st(side, pokemon).volatiles;
        let locked = v.must_recharge > 0
            || v.charging.two_turn() > 0
            || v.locked_slot().is_some()
            || self.gen1_rage_slot(side, pokemon).is_some()
            || v.gen1_lock != 0;
        let fights = self.gen1_fight_choice(side, pokemon);
        // A partially trapped Pokémon's Fight selects `cannotmove`.
        if fights
            && !matches!(
                self.mon(side, pokemon).status,
                Status::Freeze | Status::Sleep
            )
        {
            let selection = &mut self.sides[side].gen1;
            selection.selected = Gen1Selection::CANNOT_MOVE;
            selection.enemy_selected = Gen1Selection::CANNOT_MOVE;
            return;
        }
        let held_struggle = move_slot < 4
            && !fights
            && !locked
            && Gen1Selection::move_id(in_slot(move_slot))
                .is_some_and(|id| self.dex().move_data(id).id == "struggle");
        let selection = &mut self.sides[side].gen1;
        if move_slot == STRUGGLE || held_struggle {
            selection.selected = Gen1Selection::STRUGGLE;
            selection.enemy_selected = Gen1Selection::STRUGGLE;
            return;
        }
        if !fights && !locked && move_slot < 4 {
            selection.selected = in_slot(move_slot);
            selection.slot = move_slot;
            selection.announced = selection.selected;
        }
        selection.enemy_selected = in_slot(selection.slot);
    }

    /// The move's `self` effects on its user: its stat changes and its volatile (Hyper Beam's
    /// mustrecharge; not lockedmove).
    fn gen1_self_effects(&mut self, user: (usize, u8), effects: &MoveEffects, data: &MoveData) {
        if let Some(boosts) = effects.self_boost {
            self.gen1_boost(user, &boosts);
        }
        if effects.self_volatile.as_deref() == Some("partialtrappinglock") {
            self.gen1_start_lock(user, data);
            return;
        }
        if let Some(id) = &effects.self_volatile
            && id != "lockedmove"
            && self.mon(user.0, user.1).hp > 0
            && self.add_volatile(user, id, user)
            && id == "rage"
        {
            // Gen 1's rage: its accuracy starts at 255. Its onLockMove names Rage: a user that
            // does not know it (Mirror Move's) is locked into it as a called move.
            let rage = self.dex().move_id("rage");
            let known = self.moves_of(user.0, user.1).contains(&rage);
            let state = self.st_mut(user.0, user.1);
            state.volatiles.gen1_accuracy = 255;
            if !known {
                state.called_move = rage;
            }
        }
    }

    /// Gen 1's rage locks the Pokémon into Rage (`onLockMove`): its slot, while raging.
    pub(super) fn gen1_rage_slot(&self, side: usize, pokemon: u8) -> Option<u8> {
        if self.rules.generation != 1 || !self.st(side, pokemon).volatiles.rage {
            return None;
        }
        let dex = self.dex();
        // (Raging through Mirror Move: Rage as a called move.)
        Some(
            self.moves_of(side, pokemon)
                .iter()
                .position(|&m| m.is_some_and(|id| dex.move_data(id).id == "rage"))
                .map_or(CALLED, |i| i as u8),
        )
    }

    /// A hit of fixed damage with no accuracy check or immunity (Bide's moveHit with
    /// `{damage}`): a substitute takes it uncapped; otherwise up to the target's HP.
    fn gen1_fixed_hit(&mut self, target: (usize, u8), user: (usize, u8), damage: u32) {
        if self.mon(target.0, target.1).hp == 0 {
            return;
        }
        if self.st(target.0, target.1).volatiles.substitute > 0 {
            self.last_damage = damage.min(u32::from(u16::MAX)) as u16;
            let v = &mut self.st_mut(target.0, target.1).volatiles;
            v.substitute = v
                .substitute
                .saturating_sub((100 * damage).min(u32::from(u16::MAX)) as u16);
            if v.substitute == 0 {
                self.mon_mut(target.0, target.1).set_gen1_sub_fainted(true);
                self.reconcile_volatile_order();
            }
            return;
        }
        let d = damage.min(u32::from(self.mon(target.0, target.1).hp));
        let dealt = self.move_damage(target.0, target.1, d, Some(user), false, DamageEffect::Move);
        self.last_damage = dealt as u16;
        // The raging target's onHit (Bide is a damaging move).
        if self.mon(target.0, target.1).hp > 0
            && self.st(target.0, target.1).volatiles.rage
            && self.st(target.0, target.1).boosts[0] < 6
        {
            self.gen1_boost(target, &[1, 0, 0, 0, 0, 0, 0]);
        }
    }

    /// A Pokémon's `lastMove` by id: the move in its last move slot, or the called move.
    pub(super) fn gen1_last_move_id(&self, side: usize, pokemon: u8) -> Option<crate::dex::MoveId> {
        match self.st(side, pokemon).volatiles.locks.last_move()? {
            CALLED => {
                let state = self.st(side, pokemon);
                state.gen1_last_move.or(state.called_move)
            }
            slot if slot < 4 => self.moves_of(side, pokemon)[usize::from(slot)],
            _ => None,
        }
    }

    /// moveUsed: the move becomes the Pokémon's `lastMove`, kept by id (as a called move): its
    /// slot may hold another move later (Mimic's).
    fn gen1_set_last_move(&mut self, side: usize, user: u8, data: &MoveData) {
        // (Struggle for want of PP is the dex's Struggle, which Mirror Move copies.)
        let id = data.move_id.or_else(|| {
            (data.id == "struggle")
                .then(|| self.dex().move_id("struggle"))
                .flatten()
        });
        if id.is_some() {
            let state = self.st_mut(side, user);
            state.called_move = id;
            state.gen1_last_move = id;
            state.volatiles.locks.set_last_move(CALLED);
        }
    }

    /// Gen 1's directDamage for confusion's self-hit and the jump kicks' crash: it is the last
    /// damage (Counter and Bide see it), and a Pokémon behind a substitute does not take it:
    /// the foe's substitute does, if it has one.
    fn gen1_direct_damage(&mut self, side: usize, pokemon: u8, damage: u32) {
        let damage = damage.max(1);
        self.last_damage = damage.min(u32::from(u16::MAX)) as u16;
        if self.st(side, pokemon).volatiles.substitute > 0 {
            if let Some(foe) = self.gen1_target(side)
                && self.st(foe.0, foe.1).volatiles.substitute > 0
            {
                let v = &mut self.st_mut(foe.0, foe.1).volatiles;
                v.substitute = v
                    .substitute
                    .saturating_sub((100 * damage).min(u32::from(u16::MAX)) as u16);
                if v.substitute == 0 {
                    self.mon_mut(foe.0, foe.1).set_gen1_sub_fainted(true);
                    self.reconcile_volatile_order();
                }
            }
            return;
        }
        self.deal_damage_after_event(side, pokemon, damage);
    }

    /// The move a Fight replays: the side's `lastSelectedMove`, by its slot if the Pokémon knows
    /// it, as a called move if not (the side's last selection may be another Pokémon's), Struggle
    /// as itself; before any selection (`nomove`) the first slot.
    pub(super) fn gen1_fight_slot(&mut self, side: usize, pokemon: u8) -> u8 {
        // A partially trapped (not frozen or sleeping) Pokémon's Fight is `cannotmove`.
        if !matches!(
            self.mon(side, pokemon).status,
            Status::Freeze | Status::Sleep
        ) {
            return RECHARGE;
        }
        let selected = self.sides[side].gen1.selected;
        if selected == Gen1Selection::STRUGGLE {
            return STRUGGLE;
        }
        // A last selection of `cannotmove` (after partial trapping, or Haze) is replayed as such:
        // the sleep counter does not go down.
        if selected == Gen1Selection::CANNOT_MOVE {
            return RECHARGE;
        }
        let Some(id) = Gen1Selection::move_id(selected) else {
            return 0;
        };
        self.gen1_slot_of_move(side, pokemon, id)
    }

    /// Gen 1's move priority: commitChoices queues the side's last selected move
    /// (`choice.moveid = lastSelectedMove`), so a Fight, a lock or a recharge goes at that move's
    /// priority; none yet (`nomove`) or `cannotmove` is no move in the dex, priority 0.
    pub(super) fn gen1_action_priority(&self, side: usize) -> Option<i8> {
        if self.rules.generation != 1 {
            return None;
        }
        let selected = self.sides[side].gen1.selected;
        Some(match Gen1Selection::move_id(selected) {
            Some(id) => self.dex().move_data(id).priority,
            None if selected == Gen1Selection::STRUGGLE => self.dex().struggle.priority,
            None => 0,
        })
    }

    /// Gen 1's recharge turn: commitChoices replays the last selected move (Hyper Beam), whose
    /// BeforeMove meets mustrecharge (or a sleep that ended it first).
    pub(super) fn gen1_recharge_slot(&mut self, side: usize, pokemon: u8) -> u8 {
        match Gen1Selection::move_id(self.sides[side].gen1.selected) {
            Some(id) => self.gen1_slot_of_move(side, pokemon, id),
            None => RECHARGE,
        }
    }

    /// A move's slot, or the called-move slot for one the Pokémon does not know.
    fn gen1_slot_of_move(&mut self, side: usize, pokemon: u8, id: crate::dex::MoveId) -> u8 {
        match self
            .moves_of(side, pokemon)
            .iter()
            .position(|&m| m == Some(id))
        {
            Some(slot) => slot as u8,
            None => {
                self.st_mut(side, pokemon).called_move = Some(id);
                CALLED
            }
        }
    }

    /// partialtrappinglock's start on the binding move's user (none if it has one): 2-5 turns
    /// (sampled from 2, 2, 2, 3, 3, 3, 4, 5), the last damage to repeat, the foe in front
    /// locked and partially trapped.
    fn gen1_start_lock(&mut self, user: (usize, u8), data: &MoveData) {
        if self.st(user.0, user.1).volatiles.gen1_lock != 0 || self.mon(user.0, user.1).hp == 0 {
            return;
        }
        let duration = [2u8, 2, 2, 3, 3, 3, 4, 5][self.rng.sample(8)];
        let Some(foe) = self.gen1_target(user.0) else {
            return;
        };
        let slot = self
            .moves_of(user.0, user.1)
            .iter()
            .position(|&m| m.is_some() && m == data.move_id)
            .map_or(CALLED, |i| i as u8);
        if slot == CALLED {
            self.st_mut(user.0, user.1).called_move = data.move_id;
        }
        let lock = Gen1Lock::new(
            duration,
            duration,
            slot,
            pokemon_code(foe.0, foe.1),
            self.last_damage,
        );
        self.st_mut(user.0, user.1).volatiles.gen1_lock = lock.0;
        self.gen1_trap(foe, user);
        self.reconcile_volatile_order();
    }

    /// partiallytrapped on `target` from `source`: 2 turns (again, if already trapped).
    fn gen1_trap(&mut self, target: (usize, u8), source: (usize, u8)) {
        let traps = &mut self.st_mut(target.0, target.1).volatiles.traps;
        if traps.bind() > 0 {
            traps.set_bind_duration(2);
        } else {
            traps.set_bind(2, pokemon_code(source.0, source.1));
            traps.set_bind_banded(false);
        }
    }

    /// The slot gen 1's binding-move user is semi-locked into (onSemiLockMove), if any.
    pub(super) fn gen1_lock_slot(&self, side: usize, pokemon: u8) -> Option<u8> {
        let lock = Gen1Lock(self.st(side, pokemon).volatiles.gen1_lock);
        (self.rules.generation == 1 && lock.0 != 0).then(|| lock.slot())
    }

    /// Gen 1's nextTurn: partial trapping ends when its partner has fainted or no longer holds
    /// its half (a switch).
    pub(super) fn gen1_end_turn_traps(&mut self) {
        let mut changed = false;
        for side in 0..2 {
            let Some(p) = self.sides[side].active[0] else {
                continue;
            };
            let v = self.st(side, p).volatiles;
            let lock = Gen1Lock(v.gen1_lock);
            if lock.0 != 0 {
                let (s, q) = pokemon_from_code(lock.locked());
                let held = self.slot_of(s, q).is_some()
                    && self.st(s, q).volatiles.traps.bind() > 0
                    && self.st(s, q).volatiles.traps.bind_source() == pokemon_code(side, p);
                if self.mon(s, q).hp == 0 || !held {
                    self.st_mut(side, p).volatiles.gen1_lock = 0;
                    changed = true;
                }
            }
            if v.traps.bind() > 0 {
                let (s, q) = pokemon_from_code(v.traps.bind_source());
                let holds = self.slot_of(s, q).is_some() && self.st(s, q).volatiles.gen1_lock != 0;
                if self.mon(s, q).hp == 0 || !holds {
                    self.st_mut(side, p).volatiles.traps.set_bind(0, 0);
                    changed = true;
                }
            }
            if v.gen1_fake != 0 {
                let (s, q) = pokemon_from_code(v.gen1_fake >> 2);
                let holds = self.slot_of(s, q).is_some() && self.st(s, q).volatiles.gen1_fake != 0;
                if self.mon(s, q).hp == 0 || !holds {
                    self.st_mut(side, p).volatiles.gen1_fake = 0;
                    changed = true;
                }
            }
        }
        if changed {
            self.reconcile_volatile_order();
        }
    }

    /// Metronome's and Mirror Move's call: the move is the side's selection; a two-turn move
    /// gives back the PP its second turn will spend (deductPP -1), and a transformed user's own
    /// move in the slot last selected gains a PP (the Transform PP glitch); then useMove at a
    /// random target.
    fn gen1_call_move(&mut self, user: (usize, u8), id: crate::dex::MoveId) {
        let called = self.dex().move_data(id);
        let code = Gen1Selection::code(Some(id));
        let selection = &mut self.sides[user.0].gen1;
        selection.selected = code;
        selection.enemy_selected = code;
        let slot = self.sides[user.0].gen1.slot;
        // deductPP(-1): trunc(pp + 1, 6) (a Custom Game's Math.trunc keeps 64, or a PP below 0
        // going up), a Mimic slot's base slot kept in step.
        if TWO_TURN_MOVES.contains(&called.id.as_str())
            && self.moves_of(user.0, user.1)[usize::from(slot)].is_some()
        {
            let math_trunc = self.rules.math_trunc();
            let pp = self.pp_mut(user.0, user.1, slot);
            *pp = if math_trunc {
                pp.wrapping_add(1)
            } else {
                (*pp + 1) % 64
            };
            let left = *pp;
            if self.mimicked(user.0, user.1, slot) {
                self.mon_mut(user.0, user.1).pp[usize::from(slot)] = left;
            }
        }
        if self.st(user.0, user.1).transform.species.is_some()
            && self
                .sheet(user.0, user.1)
                .moves
                .get(usize::from(slot))
                .copied()
                .flatten()
                .is_some()
        {
            // `pp += 1; pp %= 64`: 63 becomes 0, and a Custom Game's PP below 0 goes up by one.
            let pp = &mut self.mon_mut(user.0, user.1).pp[usize::from(slot)];
            *pp = if *pp >= 128 {
                pp.wrapping_add(1)
            } else {
                (*pp + 1) % 64
            };
        }
        self.st_mut(user.0, user.1).called_move = Some(id);
        let target = self.gen1_target(user.0);
        self.gen1_use_move(user.0, user.1, called, target, CALLED);
    }

    /// Gen 1's runSwitch: a foe holding partialtrappinglock whose slot last selected is
    /// Metronome selects Metronome again, and its queued move becomes Metronome (not Mirror
    /// Move: Showdown leaves that).
    pub(super) fn gen1_metronome_trapper(&mut self, side: usize) {
        let foe_side = 1 - side;
        let Some(foe) = self.sides[foe_side].active[0] else {
            return;
        };
        if self.st(foe_side, foe).volatiles.gen1_lock == 0 {
            return;
        }
        let slot = self.sides[foe_side].gen1.slot;
        let Some(id) = self.moves_of(foe_side, foe)[usize::from(slot)] else {
            return;
        };
        if self.dex().move_data(id).id != "metronome" {
            return;
        }
        let code = Gen1Selection::code(Some(id));
        let selection = &mut self.sides[foe_side].gen1;
        selection.selected = code;
        selection.enemy_selected = code;
        let queued = self.queue.iter().position(|a| {
            a.kind == ActionKind::Move && usize::from(a.side) == foe_side && a.pokemon == foe
        });
        if let Some(i) = queued {
            let mut action = self.queue.get(i);
            action.move_slot = slot;
            self.queue.set(i, action);
        }
    }

    /// Gen 1's "this battle cannot progress": on every side each Pokémon has fainted, is frozen,
    /// knows only Transform with a foe team that knows only Transform, or has no PP left with a
    /// foe team of Ghost types (Struggle cannot hurt it then).
    pub(super) fn gen1_no_progress(&self) -> bool {
        let dex = self.dex();
        let only_transform = |side: usize, p: u8| {
            self.moves_of(side, p)
                .iter()
                .flatten()
                .all(|&id| dex.move_data(id).id == "transform")
        };
        let team = |side: usize| self.sides[side].in_battle();
        (0..2).all(|side| {
            let foe = 1 - side;
            let foe_all_ghosts = team(foe)
                .all(|p| self.mon(foe, p).fainted() || self.types(foe, p).contains(&Type::Ghost));
            let foe_all_transform =
                team(foe).all(|p| self.mon(foe, p).fainted() || only_transform(foe, p));
            team(side).all(|p| {
                let mon = self.mon(side, p);
                mon.fainted()
                    || mon.status == Status::Freeze
                    || only_transform(side, p) && foe_all_transform
                    || (0..4u8)
                        .filter(|&i| self.moves_of(side, p)[usize::from(i)].is_some())
                        .all(|i| self.pp_of(side, p, i) == 0)
                        && foe_all_ghosts
            })
        })
    }

    /// Gen 1's commitChoices replays `lastSelectedMove` for a hard-locked Pokémon (recharge, a
    /// two-turn move, lockedmove, rage): once Haze has made that `cannotmove` (it thawed or
    /// woke the Pokémon mid-move), the Pokémon does nothing from then on (soft-locked).
    pub(super) fn gen1_soft_locked(&self, side: usize, pokemon: u8) -> bool {
        if self.rules.generation != 1
            || self.sides[side].gen1.selected != Gen1Selection::CANNOT_MOVE
        {
            return false;
        }
        let v = self.st(side, pokemon).volatiles;
        v.must_recharge > 0 || v.charging.two_turn() > 0 || v.rampage.locked() > 0 || v.rage
    }
}

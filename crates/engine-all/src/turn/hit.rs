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
            Script::RapidSpin => self.rapid_spin_frees(side, user),
            Script::HazardHit => {
                let hazard = if data.id == "ceaselessedge" {
                    Hazard::Spikes
                } else {
                    Hazard::StealthRock
                };
                self.add_hazard(1 - side, hazard);
            }
            _ => {}
        }
    }

    /// Rapid Spin's (and Mortal Spin's) freeing: Leech Seed, the hazards on the user's side and
    /// binding go.
    pub(super) fn rapid_spin_frees(&mut self, side: usize, user: u8) {
        let volatiles = &mut self.st_mut(side, user).volatiles;
        volatiles.lingering.set_leech_seed(0);
        self.sides[side].hazards.clear();
        self.st_mut(side, user).volatiles.traps.set_bind(0, 0);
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
            // Gen 4's onAfterHit: TakeItem (from the user), then the item is gone and the
            // target's `itemKnockedOff` set (data/mods/gen4/moves.ts).
            Script::KnockOff if self.rules.generation <= 4 => {
                if self.take_item((s, p), (side, user), true).is_some() {
                    self.mon_mut(s, p).set_item_knocked_off();
                }
            }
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

    /// The abilities' TryPrimaryHit handlers (priority 0), sorted: every live Aura Break
    /// holder's onAnyTryPrimaryHit and the user's Gulp Missile's onSourceTryPrimaryHit, gathered
    /// whether or not they act (equally fast ones tie, which draws a shuffle). Returns them.
    pub(super) fn try_primary_hit_ties(&mut self, side: usize, user: u8) -> PerTarget<(usize, u8)> {
        let mut holders: PerTarget<(usize, u8)> = (0..2)
            .flat_map(|s| self.live_actives(s))
            .filter(|&(s, p)| self.st(s, p).ability == Ability::AuraBreak)
            .collect();
        if self.st(side, user).ability == Ability::GulpMissile {
            holders.push((side, user));
        }
        self.ability_handler_ties(&holders);
        holders
    }

    /// Gulp Missile's catch (Surf's TryPrimaryHit, Dive's TryMove): a Cramorant with Gulp
    /// Missile (and for Dive not transformed) becomes Gulping above half HP, Gorging at half or
    /// less.
    pub(super) fn gulp_missile_catch(&mut self, side: usize, user: u8, dive: bool) {
        let dex = self.dex();
        if !self.has_ability(side, user, Ability::GulpMissile)
            || dex.species(self.species_of(side, user)).id != "cramorant"
            || dive && self.transformed(side, user)
        {
            return;
        }
        let mon = self.mon(side, user);
        let forme = if 2 * u32::from(mon.hp) <= u32::from(mon.max_hp()) {
            "cramorantgorging"
        } else {
            "cramorantgulping"
        };
        self.forme_change(side, user, dex.species_id(forme).expect("in the dex"));
    }

    /// A target's ability's onDamagingHit (see the DamagingHit handlers in `spread_move_hit`).
    /// Illusion's ends the disguise; Toxic Debris lays Toxic Spikes on the attacker's side
    /// (its foes' if an ally hit it) for a physical hit, up to two layers; Thermal Exchange
    /// (breakable) raises Attack for a Fire move; Justified raises Attack for a Dark move,
    /// Rattled Speed for a Dark, Bug or Ghost move, Stamina Defense for any; Water Compaction
    /// Defense by 2 for a Water move, Steam Engine Speed by 6 for a Water or Fire move; Weak
    /// Armor lowers Defense and raises Speed by 2 for a physical move (the holder's own
    /// change).
    /// RS/FRLG's `attemptStatuses` (data/mods/gen3rs/abilities.ts), after a contact status
    /// ability's try on the attacker: on a multi-hit move's last planned hit (but Triple
    /// Kick's), or any hit that put the attacker to sleep, 1 in 100 gives the holder the status
    /// too.
    fn rs_attempt_statuses(
        &mut self,
        holder: (usize, u8),
        used: MoveUse,
        statused: bool,
        status: Status,
    ) {
        if self.gen3_rs_frlg()
            && self.move_multihit
            && used.data.id != "triplekick"
            && (self.move_last_hit || statused && status == Status::Sleep)
            && self.rng.chance(1, 100)
        {
            self.try_set_status(holder, status, holder);
        }
    }

    fn damaging_hit_ability(
        &mut self,
        (s, p): (usize, u8),
        attacker: (usize, u8),
        used: MoveUse,
        contact: bool,
        lost: u32,
    ) {
        let (move_type, physical) = (used.move_type, used.physical);
        // Gen 4's (data/mods/gen4/abilities.ts) need damage: no draw for a hit that took no HP
        // (False Swipe at 1 HP).
        if self.rules.generation <= 4
            && lost == 0
            && matches!(
                self.ability(s, p),
                Ability::Static
                    | Ability::FlameBody
                    | Ability::PoisonPoint
                    | Ability::EffectSpore
                    | Ability::ColorChange
                    | Ability::CuteCharm
            )
        {
            return;
        }
        // Typeless means Struggle.
        let struggle = move_type.is_none();
        let futuremove = used.data.flags.has("futuremove");
        let is_max = used.data.is_max;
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
                self.add_hazard(hazard_side, Hazard::ToxicSpikes);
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
            // Water Compaction: +2 Defense for a Water move. Steam Engine: +6 Speed for a Water
            // or Fire move.
            Ability::WaterCompaction if move_type == Some(Type::Water) => {
                self.boost((s, p), &raise(1, 2), attacker);
            }
            Ability::SteamEngine if matches!(move_type, Some(Type::Water | Type::Fire)) => {
                self.boost((s, p), &raise(4, 6), attacker);
            }
            // Cotton Down: every other active Pokémon not fainted (getAllActive, side by side)
            // loses 1 Speed, the holder as the source.
            Ability::CottonDown => {
                let mut others: Vec<(usize, u8)> = Vec::new();
                for side in 0..2 {
                    for slot in 0..self.active_per_side() {
                        if let Some(q) = self.sides[side].active[slot]
                            && (side, q) != (s, p)
                            && !self.mon(side, q).fainted()
                        {
                            others.push((side, q));
                        }
                    }
                }
                for other in others {
                    self.boost(other, &raise(4, -1), (s, p));
                }
            }
            // Perish Body: a contact move from an attacker without `perishsong` gives it to the
            // attacker, then to the holder (each needs HP).
            Ability::PerishBody
                if contact
                    && self
                        .st(attacker.0, attacker.1)
                        .volatiles
                        .lingering
                        .perish_song()
                        == 0 =>
            {
                self.add_volatile(attacker, "perishsong", attacker);
                self.add_volatile((s, p), "perishsong", attacker);
            }
            Ability::WeakArmor if physical => {
                let mut boosts = [0; 7];
                boosts[1] = -1;
                // Gen 6's +1 Speed (data/mods/gen6/abilities.ts).
                boosts[4] = if self.rules.generation <= 6 { 1 } else { 2 };
                self.boost((s, p), &boosts, (s, p));
            }
            // Static, Flame Body, Poison Point: a contact move gives the attacker a status 3
            // times in 10 (drawn whatever its status); gen 3's 1 in 3
            // (data/mods/gen3/abilities.ts).
            Ability::Static | Ability::FlameBody | Ability::PoisonPoint
                if contact
                    && if self.rules.generation <= 3 {
                        self.rng.chance(1, 3)
                    } else {
                        self.rng.chance(3, 10)
                    } =>
            {
                let status = match self.ability(s, p) {
                    Ability::Static => Status::Paralysis,
                    Ability::FlameBody => Status::Burn,
                    _ => Status::Poison,
                };
                let statused = self.try_set_status(attacker, status, (s, p));
                self.rs_attempt_statuses((s, p), used, statused, status);
            }
            // Gen 4's Effect Spore: 3 times in 10, one of the three (data/mods/gen4/abilities.ts);
            // gen 3's 1 in 10 (data/mods/gen3/abilities.ts).
            // RS/FRLG's: one draw out of 300 against an attacker with no status.
            Ability::EffectSpore if self.gen3_rs_frlg() => {
                if contact && self.mon(attacker.0, attacker.1).status == Status::None {
                    let r = self.rng.random(300);
                    let status = match r {
                        0..10 => Some(Status::Sleep),
                        10..20 => Some(Status::Paralysis),
                        20..30 => Some(Status::Poison),
                        _ => None,
                    };
                    if let Some(status) = status {
                        let statused = self.try_set_status(attacker, status, (s, p));
                        self.rs_attempt_statuses((s, p), used, statused, status);
                    }
                }
            }
            Ability::EffectSpore if self.rules.generation <= 4 => {
                let (n, d) = if self.rules.generation <= 3 {
                    (1, 10)
                } else {
                    (3, 10)
                };
                if contact && self.rng.chance(n, d) {
                    let status =
                        [Status::Sleep, Status::Paralysis, Status::Poison][self.rng.sample(3)];
                    self.try_set_status(attacker, status, (s, p));
                }
            }
            // Gen 4's Color Change (onDamagingHit, in place of onAfterMoveSecondary): a damaging
            // move of a type the holder (with HP) does not have makes that its type.
            Ability::ColorChange if self.rules.generation <= 4 => {
                if let Some(t) = move_type
                    && self.mon(s, p).hp > 0
                    && !self.types(s, p).contains(&t)
                {
                    self.set_types(s, p, &[t]);
                }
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
            // Gooey and Tangling Hair: a contact move lowers the attacker's Speed.
            Ability::Gooey | Ability::TanglingHair if contact => {
                let mut boosts = [0; 7];
                boosts[4] = -1;
                self.boost(attacker, &boosts, (s, p));
            }
            // Cute Charm: a contact move infatuates the attacker 3 times in 10 (gen 3's 1 in 3).
            Ability::CuteCharm
                if contact
                    && if self.rules.generation <= 3 {
                        self.rng.chance(1, 3)
                    } else {
                        self.rng.chance(3, 10)
                    } =>
            {
                self.add_volatile_from(attacker, "attract", (s, p), "cutecharm");
            }
            // Cursed Body: unless the attacker is already disabled, any move but a future move or
            // Struggle disables it 3 times in 10.
            Ability::CursedBody
                if self.st(attacker.0, attacker.1).volatiles.locks.disable() == 0
                    && !struggle
                    && !futuremove
                    && !is_max
                    && self.rng.chance(3, 10) =>
            {
                self.add_volatile_from(attacker, "disable", (s, p), "cursedbody");
            }
            // Seed Sower and Sand Spit: Grassy Terrain or sandstorm, set by the holder.
            Ability::SeedSower => self.set_terrain(Terrain::Grassy, (s, p)),
            Ability::SandSpit => {
                self.set_weather(Weather::Sand, (s, p), true);
            }
            // Mummy and Lingering Aroma: a contact move gives the attacker (with HP) the
            // holder's ability, unless its own cannot be suppressed or is that one already.
            ability @ (Ability::Mummy | Ability::LingeringAroma)
                if contact
                    && self.mon(attacker.0, attacker.1).hp > 0
                    && self.st(attacker.0, attacker.1).ability != ability
                    && !ability_flag(
                        self.dex(),
                        self.st(attacker.0, attacker.1).ability,
                        "cantsuppress",
                    ) =>
            {
                self.set_ability_event(attacker, ability);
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
            // Gulp Missile: a Gulping or Gorging Cramorant (not hidden by Dive) spits its catch
            // at an attacker in with HP: a quarter of the attacker's max HP, then -1 Defense
            // (Gulping) or paralysis (Gorging), and it is plain Cramorant again.
            Ability::GulpMissile
                if self.mon(attacker.0, attacker.1).hp > 0
                    && self.slot_of(attacker.0, attacker.1).is_some()
                    && self.semi_invulnerable(s, p).is_none() =>
            {
                let dex = self.dex();
                let forme = dex.species(self.species_of(s, p)).id.as_str();
                if !matches!(forme, "cramorantgulping" | "cramorantgorging") {
                    return;
                }
                let gulping = forme == "cramorantgulping";
                let quarter = (u32::from(self.base_max_hp(attacker.0, attacker.1)) / 4).max(1);
                self.deal_damage(attacker.0, attacker.1, quarter);
                if gulping {
                    self.boost(attacker, &raise(1, -1), (s, p));
                } else {
                    self.try_set_status(attacker, Status::Paralysis, (s, p));
                }
                let cramorant = dex.species_id("cramorant").expect("in the dex");
                self.forme_change(s, p, cramorant);
            }
            _ => {}
        }
    }

    /// `Battle.skillSwap` (Skill Swap, Wandering Spirit): fails if either has fainted or has a
    /// `failskillswap` ability. Both abilities End, they swap, new ability states (the
    /// source's first), then the target's new one Starts before the source's.
    /// Sketch's (`sketch`) and Mimic's onHit: fails for a transformed user, or if the target
    /// has no last move, or one that cannot be copied (`nosketch`, `failmimic`: Struggle among
    /// them) or that the user knows, or if the user no longer has the move. Otherwise the move
    /// takes the place of Sketch (for good: `baseMoveSlots`) or Mimic (until the user switches
    /// out) with its own PP, no PP Ups, not yet used. The user's `lastMove` (the move just used)
    /// and a choice lock on that slot are left with no slot.
    fn copy_last_move(
        &mut self,
        (side, user): (usize, u8),
        target: (usize, u8),
        sketch: bool,
    ) -> bool {
        // Not a Z-Move (`isZ`).
        if self.transformed(side, user) || self.last_move_is_z(target.0, target.1) {
            return false;
        }
        let state = self.st(target.0, target.1);
        // Not a Max Move (`isMax`).
        if state.volatiles.locks.last_move_max() {
            return false;
        }
        let last = match state.volatiles.locks.last_move() {
            Some(slot) if slot < STRUGGLE => self.moves_of(target.0, target.1)[usize::from(slot)],
            Some(CALLED) => state.called_move,
            _ => None,
        };
        let Some(id) = last else {
            return false;
        };
        // Gen 4's Mimic and Sketch fail at a target behind a Substitute (data/mods/gen4/moves.ts).
        if self.rules.generation <= 4 && state.volatiles.substitute > 0 {
            return false;
        }
        let dex = self.dex();
        let copied = dex.move_data(id);
        let own = self.moves_of(side, user);
        if copied
            .flags
            .has(if sketch { "nosketch" } else { "failmimic" })
            || own.contains(&last)
        {
            return false;
        }
        // `target: move.target`, as the copied Pokémon's ModifyMove left it (judged by its state
        // now): Curse from one that is not a Ghost type targets itself; Expanding Force from a
        // grounded one in Psychic Terrain and Terapagos-Stellar's Tera Starstorm hit all adjacent
        // foes (see `COPIED_TARGETS`).
        let copied_target = match copied.script {
            Script::Curse if !self.types(target.0, target.1).contains(&Type::Ghost) => 1,
            Script::ExpandingForce
                if self.field.terrain == Terrain::Psychic && self.grounded(target.0, target.1) =>
            {
                3
            }
            Script::TeraStarstorm if self.terapagos_stellar(target.0, target.1) => 3,
            _ => 0,
        };
        let name = if sketch { "sketch" } else { "mimic" };
        let Some(slot) = own
            .iter()
            .position(|m| m.is_some_and(|m| dex.move_data(m).id == name))
        else {
            return false;
        };
        let slot = slot as u8;
        let replaced = own[usize::from(slot)];
        if sketch {
            let mon = self.mon_mut(side, user);
            mon.sketched = Some(id);
            mon.sketch_slot = slot;
            mon.sketch_target = copied_target;
            mon.pp[usize::from(slot)] = copied.pp;
        } else {
            // (Gen 4's: at most 5.)
            let mimic_pp = if self.rules.generation <= 4 {
                copied.pp.min(5)
            } else {
                copied.pp
            };
            let state = self.st_mut(side, user);
            state.mimic = Some(id);
            state.mimic_slot = slot;
            state.mimic_target = copied_target;
            state.mimic_pp = mimic_pp;
        }
        let state = self.st_mut(side, user);
        // The new move slot has `used: false` (Last Resort counts it as unused).
        state.moves_used &= !(1 << slot);
        if state.volatiles.locks.last_move() == Some(slot) {
            state.volatiles.locks.set_last_move(CALLED);
            state.called_move = replaced;
        }
        if state.volatiles.assorted.choice_lock() == Some(slot) {
            state
                .volatiles
                .assorted
                .set_choice_lock(Some(Assorted::CHOICE_GONE));
        }
        // Gorilla Tactics' `choiceLock` names the move (Mimic, Sketch), which is gone too.
        if state.ability == Ability::GorillaTactics && state.ability_state == slot + 1 {
            state.ability_state = GORILLA_GONE;
        }
        true
    }

    pub(super) fn skill_swap(&mut self, source: (usize, u8), target: (usize, u8)) -> bool {
        let (own, theirs) = (
            self.st(source.0, source.1).ability,
            self.st(target.0, target.1).ability,
        );
        if self.mon(source.0, source.1).fainted()
            || self.mon(target.0, target.1).fainted()
            || self.dynamaxed(source.0, source.1)
            || self.dynamaxed(target.0, target.1)
            || ability_flag(self.dex(), own, "failskillswap")
            || ability_flag(self.dex(), theirs, "failskillswap")
            // Before gen 6, it fails between equal abilities.
            || self.rules.generation <= 5 && own == theirs
        {
            return false;
        }
        // The SetAbility events, the target's then the source's: Ability Shield (gen 4's
        // Griseous Orb too) blocks them.
        if self.item_blocks_set_ability(target) || self.item_blocks_set_ability(source) {
            return false;
        }
        self.ability_end(source.0, source.1);
        self.ability_end(target.0, target.1);
        self.st_mut(source.0, source.1).ability = theirs;
        self.st_mut(target.0, target.1).ability = own;
        // The source is no longer stale, and a foe target is until it leaves
        // (`volatileStaleness`).
        self.mon_mut(source.0, source.1)
            .set_volatile_staleness(false);
        if source.0 != target.0 {
            self.mon_mut(target.0, target.1)
                .set_volatile_staleness(true);
        }
        self.renew_ability_state(source.0, source.1);
        self.renew_ability_state(target.0, target.1);
        // (Not in gen 3: battle.ts skillSwap's `gen > 3`.)
        if self.rules.generation > 3 {
            self.ability_start_any_hp(target.0, target.1);
            self.ability_start_any_hp(source.0, source.1);
        }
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

    /// Core Enforcer's onHit and onAfterSubDamage on `target`: unless its ability (as held) is
    /// `cantsuppress` or it will still move this turn or has just switched in, `gastroacid`
    /// (whose onStart fails on an Ability Shield holder).
    fn core_enforcer(&mut self, (s, p): (usize, u8)) {
        if ability_flag(self.dex(), self.st(s, p).ability, "cantsuppress")
            || self.newly_switched(s, p)
            || self.will_move(s, p)
            || self.item(s, p) == ItemEffect::AbilityShield
        {
            return;
        }
        self.add_volatile((s, p), "gastroacid", (s, p));
    }

    /// Flame Burst's onHit and onAfterSubDamage on `target`: `damage(baseMaxhp / 16)`, at least
    /// 1, to each of its adjacent allies with HP (`adjacentAllies`), from the Flame Burst
    /// condition (not a move: Magic Guard stops it).
    fn flame_burst(&mut self, (s, p): (usize, u8)) {
        for (ally_side, ally) in self.live_actives(s) {
            if ally != p {
                let max_hp = u32::from(self.base_max_hp(ally_side, ally));
                self.deal_damage(ally_side, ally, (max_hp / 16).max(1));
            }
        }
    }

    /// `applyRecoilDamage` after `dealt` HP of damage: Struggle's recoil (Math.round(baseMaxhp
    /// / 4), at least 1, as direct damage), Steel Beam's cost and Chloroblast's recoil
    /// (Math.round(maxhp / 2)), or a recoil move's share of the damage.
    pub(super) fn recoil(&mut self, side: usize, user: u8, data: &MoveData, dealt: u32) {
        self.recoil_scaled(side, user, data, dealt, 1);
    }

    /// [`Battle::recoil`] for damage dealt in `1 / scale` points (a Substitute's hundredths).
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
        // Gen 4's applyRecoilDamage floors (data/mods/gen4/scripts.ts).
        let gen4 = self.rules.generation <= 4;
        let share = |amount: u32, n: u32, d: u32| {
            if gen4 {
                amount * n / d
            } else {
                round_fraction(amount, n, d)
            }
        };
        // (Gen 1's Struggle has no `struggleRecoil`: half the damage, as its `recoil`; gen 3's,
        // which gen 2 inherits, a quarter: data/mods/gen3/moves.ts.)
        if data.id == "struggle" && self.rules.generation > 3 {
            // A quarter of `baseMaxhp`, before any Dynamax.
            let base = u32::from(self.base_max_hp(side, user));
            self.direct_damage(side, user, share(base, 1, 4).max(1));
        } else if data.script == Script::SteelBeam {
            self.deal_damage(side, user, round_fraction(max_hp, 1, 2).max(1));
        } else if data.effects.chloroblast_recoil {
            // Chloroblast's is half its max HP too, but as `recoil` (Rock Head stops it).
            self.deal_recoil(side, user, round_fraction(max_hp, 1, 2).max(1));
        } else if let Some((n, d)) = data.effects.recoil
            && data.id == "struggle"
        {
            // Gen 3's Struggle: a `recoil` Rock Head lets through (`activeMove.id !==
            // 'struggle'`); no other gen 3 handler singles out recoil.
            self.deal_damage(side, user, share(dealt, n, d * scale).max(1));
        } else if let Some((n, d)) = data.effects.recoil {
            // Through the Damage event as `recoil` (Rock Head stops it).
            self.deal_recoil(side, user, share(dealt, n, d * scale).max(1));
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
        // Present's onModifyMove gave it `heal: [1, 4]` instead of power.
        let present_heal = used.present == Some(0);
        let heal = if present_heal {
            Some((1, 4))
        } else {
            effects.heal
        };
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
        // has Simple; Entrainment and Simple Beam on Truant; Entrainment, Simple Beam, Worry Seed and Gastro Acid on a `cantsuppress`
        // ability (Disguise).
        if matches!(data.script, Script::AbilityChange | Script::GastroAcid) {
            let (s, p) = targets[0];
            let (own, theirs) = (self.st(side, user).ability, self.st(s, p).ability);
            let fails = match data.id.as_str() {
                "roleplay" => {
                    own == theirs
                        || ability_flag(self.dex(), theirs, "failroleplay")
                        || ability_flag(self.dex(), own, "cantsuppress")
                }
                "entrainment" => {
                    (s, p) == (side, user)
                        || self.dynamaxed(s, p)
                        || own == theirs
                        || ability_flag(self.dex(), theirs, "cantsuppress")
                        || theirs == Ability::Truant
                        || ability_flag(self.dex(), own, "noentrain")
                }
                "simplebeam" => {
                    matches!(theirs, Ability::Simple | Ability::Truant)
                        || ability_flag(self.dex(), theirs, "cantsuppress")
                }
                "worryseed" => ability_flag(self.dex(), theirs, "cantsuppress"),
                // Gastro Acid's onTryHit: an Ability Shield blocks it.
                "gastroacid" => {
                    ability_flag(self.dex(), theirs, "cantsuppress")
                        || self.item(s, p) == ItemEffect::AbilityShield
                }
                _ => false,
            };
            if fails {
                return HitResult::default();
            }
        }
        // Low Kick's, Grass Knot's, Heavy Slam's and Heat Crash's onTryHit: null on a Dynamaxed
        // target.
        if matches!(data.script, Script::LowKick | Script::HeavySlam)
            && self.dynamaxed(targets[0].0, targets[0].1)
        {
            return HitResult::default();
        }
        // The move's own TryHit: Helping Hand fails unless its target will still move this turn
        // or has just switched in.
        if data.script == Script::HelpingHand {
            let (s, p) = targets[0];
            if !self.newly_switched(s, p) && !self.will_move(s, p) {
                return HitResult::default();
            }
        }
        // Foresight's and Odor Sleuth's onTryHit: not on a target with Miracle Eye's volatile;
        // Miracle Eye's: not on one with Foresight's (after the accuracy step: a Micle Berry's
        // volatile is gone by then).
        if data.script == Script::Identify {
            let (s, p) = targets[0];
            let volatiles = &self.st(s, p).volatiles;
            let blocked = if data.id == "miracleeye" {
                volatiles.foresight
            } else {
                volatiles.miracle_eye
            };
            if blocked {
                return HitResult::default();
            }
        }
        // Disable's onTryHit: fails on a target with no last move, or Struggle, or a Max Move
        // or a move used as a Z-Move (`isZOrMaxPowered`) (before TryAddVolatile).
        if data.id == "disable" {
            let (s, p) = targets[0];
            let locks = self.st(s, p).volatiles.locks;
            // (A Struggle in a move slot, as a custom game allows, is Struggle too.)
            let struggle = self.dex().move_id("struggle");
            if locks.last_move().is_none_or(|slot| {
                slot == STRUGGLE
                    || slot < 4
                        && struggle.is_some()
                        && self.moves_of(s, p)[usize::from(slot)] == struggle
            }) || locks.last_move_max()
                || locks.last_move_z()
            {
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
                        || self.st(side, user).volatiles.commanded != 0
                        || hp <= max_hp.div_ceil(2)
                };
            if failed {
                return HitResult::default();
            }
        }
        // Lock-On's onTryHit: fails while the user is already locked on. Electrify's: fails on
        // a target that will not move this turn, unless it has just come in.
        // Gen 2's Lock-On and Mind Reader (data/mods/gen2/moves.ts): fail on a target that has
        // Foresight's or its own Lock-On's volatile; gen 2's Foresight on one with Foresight's.
        // Gen 2's Swagger misses a target at +6 Attack or 999 (getStat unmodified); Roar and
        // Whirlwind fail unless they are the turn's last action (no move or switch left).
        let gen2_fails = self.rules.generation == 2 && {
            let t = targets[0];
            let v = &self.st(t.0, t.1).volatiles;
            match data.script {
                Script::LockOn => v.foresight || v.assorted.lock_on().0 > 0,
                Script::Identify => v.foresight,
                Script::Gen2Only if data.id == "swagger" => {
                    self.st(t.0, t.1).boosts[0] >= 6
                        || self.gen2_get_stat(t, stat::ATK, false, true) == 999
                }
                Script::Gen2Only if effects.force_switch => self
                    .queue
                    .iter()
                    .any(|a| matches!(a.kind, ActionKind::Move | ActionKind::Switch)),
                _ => false,
            }
        };
        if gen2_fails
            || data.script == Script::LockOn
                && self.rules.generation != 2
                && self.st(side, user).volatiles.assorted.lock_on().0 > 0
            || data.script == Script::Electrify
                && !self.will_move(targets[0].0, targets[0].1)
                && !self.newly_switched(targets[0].0, targets[0].1)
        {
            return HitResult::default();
        }
        // Psycho Shift's onTryHit: fails unless the user has a status (`move.status` becomes
        // it). Autotomize's: fails at +6 Speed (-6 with Contrary, which would lower it).
        if data.script == Script::PsychoShift && self.mon(side, user).status == Status::None
            || data.script == Script::Autotomize && {
                let speed = self.st(side, user).boosts[stat::SPE - 1];
                if self.has_ability(side, user, Ability::Contrary) {
                    speed == -6
                } else {
                    speed == 6
                }
            }
        {
            return HitResult::default();
        }
        // Yawn's onTryHit: fails on a target that already has a status (or cannot sleep).
        if data.script == Script::Yawn {
            let (s, p) = targets[0];
            let types = self.types(s, p);
            if self.mon(s, p).status != Status::None
                || self.dex().type_chart.immune_to_effect("slp", &types)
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
        // Clangorous Soul's and Fillet Away's onTryHit: the boosts come first, and the move fails
        // if none rose.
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
        // Gen 3's Brick Break breaks the user's foes' screens, whatever its target
        // (`source.side.foe`, data/mods/gen3/moves.ts).
        if matches!(data.script, Script::BreakScreens | Script::RagingBull) {
            let screen_side = if self.rules.generation <= 3 {
                1 - side
            } else {
                targets[0].0
            };
            let s = &mut self.sides[screen_side];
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
        // Substitute's): a damaging move of its type (not a pledge) at a target other than the
        // user uses it up and gives the user `gem`.
        if let ItemEffect::Gem(gem) = self.item(side, user)
            && damaging
            && move_type == Some(gem)
            && !data.flags.has("pledgecombo")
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
        // (Gen 5's Substitute ignores `infiltrates`: data/mods/gen5/moves.ts.)
        // (Gen 2's onTryPrimaryHit looks at no `bypasssub`: data/mods/gen2/moves.ts.)
        let gen2 = self.rules.generation == 2;
        let subs_apply = gen2
            || !data.flags.has("bypasssub")
                && self.infiltrator != pokemon_code(side, user) | Battle::BYPASS_SUB
                && (self.infiltrator != pokemon_code(side, user) || self.rules.generation <= 5);
        for (i, &t) in targets.iter().enumerate() {
            // Aura Break's onAnyTryPrimaryHit (priority 0, before Substitute's -1), from
            // every live holder, suppressed or not (equally fast ones tie): a damaging move
            // at a target other than its user gets `hasAuraBreak` for the rest of the move.
            // The user's Gulp Missile's onSourceTryPrimaryHit (priority 0 too) joins them.
            let holders = self.try_primary_hit_ties(side, user);
            // Gulp Missile's: Surf from a Cramorant catches something (once: then it is not
            // plain Cramorant).
            if data.id == "surf" {
                self.gulp_missile_catch(side, user, false);
            }
            if damaging
                && t != (side, user)
                && holders
                    .iter()
                    .any(|&(s, p)| self.breakable_ability(s, p) == Ability::AuraBreak)
            {
                self.move_aura_break = true;
            }
            if !subs_apply {
                continue;
            }
            let sub = self.st(t.0, t.1).volatiles.substitute;
            // Gen 2's onTryPrimaryHit fails a stalling move (Protect, Detect, Endure) of the
            // Substitute's holder first (data/mods/gen2/moves.ts).
            if gen2 && sub > 0 && t == (side, user) && data.script == Script::Protect {
                sub_blocked[i] = true;
                continue;
            }
            if t == (side, user) || sub == 0 {
                continue;
            }
            // Pollen Puff's onTryHit makes it infiltrate when aimed at an ally.
            if data.script == Script::PollenPuff && t.0 == side {
                continue;
            }
            // Gen 2's: a status move is stopped only if it sets a status, changes stats (not
            // Swagger) or confuses, or is on a short list; the others reach the holder. A
            // draining move misses; a hit of no damage fails.
            if gen2 && !damaging {
                const SUB_BLOCKED: [&str; 6] = [
                    "leechseed",
                    "lockon",
                    "mindreader",
                    "nightmare",
                    "painsplit",
                    "sketch",
                ];
                sub_blocked[i] = effects.status.is_some()
                    || effects.boosts.is_some() && data.id != "swagger"
                    || effects.volatile_status.as_deref() == Some("confusion")
                        && data.id != "swagger"
                    || SUB_BLOCKED.contains(&data.id.as_str());
                continue;
            }
            if gen2 && effects.drain.is_some() {
                sub_blocked[i] = true;
                continue;
            }
            if !damaging {
                sub_blocked[i] = true;
                continue;
            }
            // Bide's unleashed hit: getDamage's runImmunity fails it on the Substitute (null).
            // So does gen 5's Present that heals (its Substitute ignores `infiltrates`): no
            // base power, so getDamage returns undefined before its rolls.
            if data.script == Script::BideHit && !self.bide_hit_reaches(t) || present_heal {
                sub_blocked[i] = true;
                continue;
            }
            // In hundredths of a point: Metal Burst's and Psywave's damageCallbacks return
            // unrounded damage.
            let hundredths = self.get_sub_damage(used, t, hit_number).min(u32::from(sub));
            if gen2 && (hundredths == 0 || std::mem::take(&mut self.gen2_damage_failed)) {
                sub_blocked[i] = true;
                continue;
            }
            self.st_mut(t.0, t.1).volatiles.substitute = sub - hundredths as u16;
            // Gen 2's recoil off a Substitute: 1 HP.
            if gen2 {
                if effects.recoil.is_some() {
                    self.deal_recoil(side, user, 1);
                }
                behind_sub[i] = true;
                continue;
            }
            // Gen 4's: a Substitute that breaks leaves `substitutebroken`, with the move.
            // (Gen 3's too; gen 2's none.)
            if self.rules.generation <= 4 && hundredths == u32::from(sub) {
                self.st_mut(t.0, t.1).volatiles.substitute_broken =
                    if data.id == "uturn" { 2 } else { 1 };
            }
            // Gen 4's Anger Point's onAfterSubDamage: a critical hit on the Substitute sets
            // Attack to +6 (data/mods/gen4/abilities.ts).
            if self.rules.generation <= 4
                && self.ability(t.0, t.1) == Ability::AngerPoint
                && self.mon(t.0, t.1).hp > 0
                && self.crit_hits & 1 << (t.0 * MAX_TEAM + usize::from(t.1)) != 0
            {
                self.st_mut(t.0, t.1).boosts[0] = 6;
            }
            // AfterSubDamage: Air Balloon pops for a move's hit on the Substitute.
            self.pop_air_balloon(t.0, t.1);
            if hundredths > 0 {
                self.recoil_scaled(side, user, data, hundredths, 100);
            }
            if let Some((n, d)) = effects.drain {
                self.heal_from((side, user), (hundredths * n).div_ceil(100 * d), t);
            }
            // The move's AfterSubDamage: Steel Roller's and Splintered Stormshards' end the
            // terrain; the others act if the user still stands.
            if matches!(
                data.script,
                Script::SteelRoller | Script::SplinteredStormshards
            ) {
                self.clear_terrain();
            }
            // Core Enforcer's onAfterSubDamage: as its onHit, on the Substitute's holder; G-Max
            // Snooze's likewise.
            if data.script == Script::CoreEnforcer {
                self.core_enforcer(t);
            }
            // Flame Burst's onAfterSubDamage: as its onHit.
            if data.script == Script::FlameBurst {
                self.flame_burst(t);
            }
            if data.id == "gmaxsnooze" {
                self.gmax_snooze(t);
            }
            if self.mon(side, user).hp > 0 {
                self.after_hit(side, user, data);
            }
            behind_sub[i] = true;
        }
        // Pollen Puff's onTryHit sets its base power to 0 against an ally, so getDamage returns
        // before its rolls. getSpreadDamage makes each target not behind a Substitute the
        // `activeTarget` in turn (a Substitute's damage above kept the one before).
        // Likewise Fling of an item whose Fling power is 0 (the Sweets): getDamage returns
        // undefined, no damage and no rolls, and the move goes on.
        // So does Bide as it starts (0 power, at its user; its unleashed hit has fixed damage).
        let no_power = data.script == Script::Fling
            && self
                .mon(side, user)
                .item()
                .and_then(|id| self.dex().item(id).fling.as_ref())
                .is_some_and(|f| f.base_power == 0)
            || data.script == Script::Bide && data.target == MoveTarget::SelfTarget;
        let mut damages = PerTarget::<Option<u32>>::default();
        for (i, &t) in targets.iter().enumerate() {
            if !behind_sub[i] && !sub_blocked[i] {
                self.active_target = pokemon_code(t.0, t.1);
                // Bide's unleashed hit: getDamage's runImmunity returns false, and the target
                // is dropped.
                if data.script == Script::BideHit && !self.bide_hit_reaches(t) {
                    sub_blocked[i] = true;
                    damages.push(None);
                    continue;
                }
            }
            // Present's heal has no base power either.
            let heals =
                data.script == Script::PollenPuff && t.0 == side || no_power || present_heal;
            let damage = (damaging && !heals && !behind_sub[i] && !sub_blocked[i])
                .then(|| self.get_damage(used, t, hit_number));
            // Gen 2's getDamage of false or null: moveHit fails on this target.
            if std::mem::take(&mut self.gen2_damage_failed) {
                sub_blocked[i] = true;
                damages.push(None);
                continue;
            }
            damages.push(damage);
        }
        let mut total = 0;
        let mut lost = [None; 2 * MAX_ACTIVE];
        for ((&(s, p), &damage), lost) in targets.iter().zip(&damages).zip(&mut lost) {
            let Some(damage) = damage else { continue };
            *lost = Some(0);
            if self.mon(s, p).hp == 0 {
                continue;
            }
            let future = data.flags.has("futuremove");
            let effect = if data.script == Script::FalseSwipe {
                super::hp::DamageEffect::FalseSwipe
            } else if future {
                super::hp::DamageEffect::FutureMove
            } else {
                super::hp::DamageEffect::Move
            };
            let dealt = self.move_damage(s, p, damage, Some((side, user)), future, effect);
            *lost = Some(dealt);
            total += dealt;
            if dealt > 0
                && let Some((n, d)) = effects.drain
            {
                // (Gen 4 and before: floored, at least 1; spreadDamage.)
                let amount = if self.rules.generation <= 4 {
                    (dealt * n / d).max(1)
                } else {
                    round_fraction(dealt, n, d)
                };
                self.heal_from((side, user), amount, (s, p));
            }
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
            // Gen 7's failed heals and Purify return null or false: runEvent('Hit') still runs,
            // but the hit fails on this target (it is not kept).
            let mut failed = false;
            // Gen 2's moveHit (data/mods/gen2/scripts.ts): boosts at a semi-invulnerable
            // target the user is locked on to fail, and the hit with them.
            if effects.boosts.is_some()
                && !self.mon(s, p).fainted()
                && self.gen2_locked_on_hidden(side, user, (s, p))
            {
                continue;
            }
            if let Some(boosts) = &effects.boosts
                && !self.mon(s, p).fainted()
                && data.script != Script::ClangorousSoul
            {
                // Growth's onModifyMove: +2 to both stats in sun.
                let sunny_growth;
                // (Gen 4's has no onModifyMove: +1 Special Attack only.)
                let boosts = if data.script == Script::Growth
                    && self.rules.generation >= 5
                    && self.weather_of((side, user), true).base() == Weather::Sun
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
                let max_hp = u32::from(self.base_max_hp(s, p));
                if data.script == Script::HealPulse {
                    let amount = if self.has_ability(side, user, Ability::MegaLauncher) {
                        calc::modify(max_hp, 3072)
                    } else {
                        max_hp.div_ceil(2)
                    };
                    not_fail = !self.heal_by_move(s, p, amount, data);
                    // A foe healed is stale for good (`staleness`).
                    if !not_fail && s != side {
                        self.mon_mut(s, p).set_staleness(Pokemon::STALE_EXTERNAL);
                    }
                    did = Some(true);
                } else if s == side {
                    not_fail = !self.heal_by_move(s, p, max_hp / 2, data);
                }
                // Gen 7's (data/mods/gen7/moves.ts) return null, not NOT_FAIL: the hit fails.
                if not_fail && self.rules.generation <= 7 {
                    failed = true;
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
                } else if self.rules.generation <= 7 {
                    // Gen 7's (data/mods/gen7/moves.ts): moved just before the residual, as
                    // the queue is not sorted again.
                    let action = self.queue.remove(index);
                    let residual = (0..self.queue.len())
                        .find(|&i| self.queue.get(i).kind == ActionKind::Residual)
                        .unwrap_or(self.queue.len());
                    self.queue.insert(residual, action);
                } else {
                    let mut action = self.queue.get(index);
                    action.order = 201;
                    self.queue.set(index, action);
                }
                did = Some(true);
            }
            // Instruct's onHit: the target uses its last move again next, at the same target
            // location, unless that move cannot be instructed or is out of PP, or the target is
            // focusing (Focus Punch), heating up (Beak Blast) or setting a Shell Trap.
            if data.script == Script::Instruct {
                let one_turn = self.st(s, p).volatiles.one_turn;
                if one_turn.has(OneTurn::FOCUS_PUNCH)
                    || one_turn.has(OneTurn::BEAK_BLAST)
                    || one_turn.has(OneTurn::SHELL_TRAP)
                {
                    continue;
                }
                // Not on a Dynamaxed target, nor after a Max Move.
                let locks = self.st(s, p).volatiles.locks;
                // A last move the target does not know (one a calling move used) is instructed
                // all the same: it goes as far as deductPP, after BeforeMove.
                let Some(slot) = locks.last_move().filter(|&slot| {
                    slot < STRUGGLE || (slot == CALLED && self.st(s, p).called_move.is_some())
                }) else {
                    continue;
                };
                // Nor after a Z-Move (`isZ`).
                if self.dynamaxed(s, p) || locks.last_move_max() || self.last_move_is_z(s, p) {
                    continue;
                }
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
                    Script::Counter | Script::Pursuit => Some(Action {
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
            if data.script == Script::BellyDrum && self.rules.generation == 2 {
                self.gen2_belly_drum((s, p));
                continue;
            }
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
                let share = if data.id == "filletaway" { 50 } else { 33 };
                self.direct_damage(s, p, (max_hp * share / 100).max(1));
            }
            // Rest's onHit: setStatus replaces any other status, unless Electric or Misty Terrain
            // keeps the grounded user awake. slp's onStart draws a sleep length (Champions) that
            // Rest then fixes at 3 (2 turns asleep). The full heal comes after.
            // Gen 2's (data/mods/gen2/moves.ts): an asleep user (Sleep Talk) just sleeps on;
            // otherwise setStatus (sleep's own random(2, 8)); 3 turns either way, then a full
            // heal.
            if data.script == Script::Rest && self.rules.generation == 2 {
                if self.mon(s, p).status != Status::Sleep {
                    let mon = self.mon_mut(s, p);
                    let old = mon.status;
                    mon.status = Status::None;
                    if !self.try_set_status((s, p), Status::Sleep, (side, user)) {
                        self.mon_mut(s, p).status = old;
                        continue;
                    }
                }
                // (`statusState.source` is the user now: Sleep Clause no longer counts it.)
                let mon = self.mon_mut(s, p);
                mon.status_time = 3;
                mon.status_start = 3;
                mon.set_slept_by_foe(false);
                let max_hp = u32::from(mon.max_hp());
                self.heal_by_move(s, p, max_hp, data);
                did = Some(true);
            }
            if data.script == Script::Rest && self.rules.generation != 2 {
                // The SetStatus event (see set_status_event).
                if !self.set_status_event((s, p), Status::Sleep, (side, user), StatusEffect::Rest) {
                    continue;
                }
                // (The base game's random(2, 5) is the same one draw of random(3).)
                self.rng.sample(3);
                let mon = self.mon_mut(s, p);
                mon.status = Status::Sleep;
                mon.set_slept_by_foe(false);
                mon.status_time = 3;
                mon.status_start = 3;
                mon.set_toxic_stage(0);
                let max_hp = u32::from(mon.max_hp());
                // slp's onStart ends Nightmare.
                self.st_mut(s, p).volatiles.nightmare = false;
                // AfterSetStatus comes before the heal: a Lum Berry wakes the user at once.
                self.after_set_status((s, p), Status::Sleep, (side, user), StatusEffect::Other);
                self.heal_by_move(s, p, max_hp, data);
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
                // Gens 5-7's Healing Wish and Lunar Dance last 2 turns, gen 4's 1.
                let turns = match self.rules.generation {
                    ..=4 => 1,
                    5..=7 => 2,
                    _ => 0,
                };
                let gen4_wish = self.rules.generation <= 4;
                let c = &mut self.sides[s].slot_conditions[slot];
                let added = match data.script {
                    Script::Wish => {
                        let free = c.wish_max_hp == 0;
                        if free {
                            c.wish_max_hp = max_hp;
                            c.wish_turn = turn;
                            c.wish_duration = if gen4_wish { 2 } else { 0 };
                        }
                        free
                    }
                    Script::HealingWish if data.id == "lunardance" => {
                        c.lunar_dance_dormant &= c.lunar_dance;
                        let added = !std::mem::replace(&mut c.lunar_dance, true);
                        // A restarted condition keeps its place (`effectOrder`).
                        if added {
                            c.lunar_dance_first = !c.healing_wish;
                            c.lunar_dance_turns = turns;
                        }
                        added
                    }
                    Script::HealingWish => {
                        c.healing_wish_dormant &= c.healing_wish;
                        let added = !std::mem::replace(&mut c.healing_wish, true);
                        if added {
                            c.lunar_dance_first = c.lunar_dance;
                            c.healing_wish_turns = turns;
                        }
                        added
                    }
                    _ => !std::mem::replace(&mut c.revival_blessing, true),
                };
                did = Some(added);
            }
            // Refresh's onHit: cures the user's poison, paralysis or burn; false otherwise.
            if data.script == Script::Refresh {
                if matches!(
                    self.mon(s, p).status,
                    Status::None | Status::Sleep | Status::Freeze
                ) {
                    continue;
                }
                self.clear_status(s, p);
                did = Some(true);
            }
            // Gen 3's Fury Cutter's onHit: the user's `furycutter` again (a restart doubles it).
            if data.script == Script::FuryCutter && self.rules.generation <= 3 {
                self.add_volatile((side, user), "furycutter", (side, user));
            }
            // Smelling Salts' and Wake-Up Slap's onHit: the target's paralysis (sleep) is cured.
            if data.script == Script::WakeUp {
                let status = if data.id == "smellingsalts" {
                    Status::Paralysis
                } else {
                    Status::Sleep
                };
                if self.mon(s, p).status == status {
                    self.clear_status(s, p);
                }
            }
            // Autotomize's onHit (after its boosts): unless it weighs 0.1 kg, the user loses
            // 100 kg, down to 0.1 kg, for as long as it stays the same species.
            if data.script == Script::Autotomize && self.rules.generation <= 5 {
                // Gen 5's volatile: onStart (a multiplier of 1 unless the species weighs 0.1
                // kg), onRestart (one more while the species' weight stays above it).
                let weight = self.dex().species(self.species_of(s, p)).weight_hg;
                let v = &mut self.st_mut(s, p).volatiles.autotomize;
                if *v == 0 {
                    *v = if weight > 1 { 2 } else { 1 };
                } else if *v > 1 && weight > 1000 * u32::from(*v - 1) + 1 {
                    *v += 1;
                }
            } else if data.script == Script::Autotomize {
                let weight = self.weight_hg(s, p);
                if weight > 1 {
                    let species = self.species_of(s, p);
                    self.st_mut(s, p).weight =
                        Some((species, weight.saturating_sub(1000).max(1) as u16));
                }
            }
            // Purify's onHit: cures the target's status and heals the user half its max HP
            // (rounded up); with no status to cure, NOT_FAIL (gen 7's: false, a failure).
            if data.script == Script::Purify {
                if self.clear_status(s, p) {
                    let max_hp = u32::from(self.mon(side, user).max_hp());
                    self.heal_by_move(side, user, max_hp.div_ceil(2), data);
                } else if self.rules.generation <= 7 {
                    failed = true;
                } else {
                    not_fail = true;
                }
                did = Some(true);
            }
            // Venom Drench's onHit: -1 Attack, Special Attack and Speed to a poisoned target;
            // false for any other, or if no stat fell.
            if data.script == Script::VenomDrench {
                if !matches!(self.mon(s, p).status, Status::Poison | Status::Toxic) {
                    continue;
                }
                let drops = [-1, 0, -1, 0, -1, 0, 0];
                if !self.boost((s, p), &drops, (side, user)).unwrap_or(false) {
                    continue;
                }
                did = Some(true);
            }
            // Plasma Fists' `pseudoWeather`, for each target it hits.
            if data.script == Script::IonDeluge && damaging {
                self.start_ion_deluge();
            }
            // Core Enforcer's onHit: suppresses the ability of a target that has already moved
            // this turn (not one that has just switched in), unless it cannot be suppressed.
            if data.script == Script::CoreEnforcer {
                self.core_enforcer((s, p));
            }
            // Flame Burst's onHit: 1/16 of max HP to each of the target's adjacent allies.
            if data.script == Script::FlameBurst {
                self.flame_burst((s, p));
            }
            if data.id == "gmaxsnooze" {
                self.gmax_snooze((s, p));
            }
            // Thousand Waves' onHit: traps the target if the user is still in.
            if data.script == Script::ThousandWaves
                && self.slot_of(side, user).is_some()
                && !self.mon(side, user).fainted()
            {
                self.add_volatile((s, p), "trapped", (side, user));
            }
            // Pain Split's onHit: both take the average of their HP, rounded down (sethp, so
            // not damage), the target first. Neither goes above its max HP or below 1.
            // A Dynamaxed target's HP counts as before Dynamax (`getUndynamaxedHP`), and it
            // loses (or gains) as much as that would.
            if data.script == Script::PainSplit {
                let hp = self.mon(s, p).hp;
                let target_hp = u32::from(self.undynamaxed_hp(s, p, hp));
                let total = target_hp + u32::from(self.mon(side, user).hp);
                let average = (total / 2).max(1);
                let target_new = i64::from(hp) - (i64::from(target_hp) - i64::from(average));
                self.set_hp(s, p, target_new.max(1) as u32);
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
                let healed = self.heal_from_by(
                    (side, user),
                    attack,
                    (s, p),
                    data.is_z || self.move_z_status,
                );
                if !(lowered || healed) {
                    continue;
                }
                did = Some(true);
            }
            // Curse in the base game: a Ghost type (now) curses the target (its volatileStatus),
            // then pays half its max HP (direct damage); any other user's onTryHit drops both for
            // a `self` boost (see below).
            if data.script == Script::Curse
                && !self.champions()
                && self.types(side, user).contains(&Type::Ghost)
            {
                did = Some(self.add_volatile((s, p), "curse", (side, user)));
                let max_hp = u32::from(self.mon(side, user).max_hp());
                self.direct_damage(side, user, (max_hp / 2).max(1));
            }
            // Curse's onHit (Champions): a Ghost type (now) pays half its max HP (direct damage)
            // to curse the target; any other user changes its own stats, failing if none changed.
            if data.script == Script::Curse && self.champions() {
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
                let can_switch =
                    !self.bench(side).is_empty() && self.st(side, user).volatiles.commanded == 0;
                if can_switch && self.mon(side, user).hp > 0 {
                    // Its `self.onHit`: no BeforeSwitchOut (Pursuit) as it leaves.
                    let mon = self.mon_mut(side, user);
                    mon.set_self_switch_flag();
                    mon.set_baton_pass_flag(true);
                    mon.set_skip_switch_out_event(true);
                }
                did = Some(can_switch);
            }
            // Parting Shot's onHit: -1 Attack and Special Attack; the user switches out only if
            // either fell, or the target has Mirror Armor (hasAbility) to send them back.
            if data.script == Script::PartingShot {
                let mut drops = [0; 7];
                drops[0] = -1;
                drops[2] = -1;
                // Gen 6's switches out whatever the drops did (data/mods/gen6/moves.ts).
                parting_shot_dropped = self.boost((s, p), &drops, (side, user)) == Some(true)
                    || self.has_ability(s, p, Ability::MirrorArmor)
                    || self.rules.generation <= 6;
            }
            // Psych Up's onHit: the user copies the target's stages and critical-hit volatiles.
            if data.script == Script::PsychUp {
                // Gen 5's copies the stages only (data/mods/gen5/moves.ts).
                if self.rules.generation <= 5 {
                    let boosts = self.st(s, p).boosts;
                    self.st_mut(side, user).boosts = boosts;
                } else {
                    self.copy_boosts_and_crit_volatiles((side, user), (s, p));
                }
                did = Some(true);
            }
            // Lock-On's onHit: the user locks on to the target for this turn and the next.
            // (Gen 2's: a user locked on already keeps that one, about to end: addVolatile
            // does nothing, and no onTryHit stopped the move.)
            if data.script == Script::LockOn {
                let code = pokemon_code(s, p);
                let gen2 = self.rules.generation == 2;
                // addVolatile('lockon') on the user (its onTryHit stopped a user locked on
                // already): Immunity, then TryAddVolatile, whose sorts can draw (gens 3+).
                if self.rules.generation >= 3 {
                    self.immunity_event((side, user));
                    self.try_add_volatile_abilities((side, user), "lockon");
                }
                let assorted = &mut self.st_mut(side, user).volatiles.assorted;
                if !(gen2 && assorted.lock_on().0 > 0) {
                    assorted.set_lock_on(2, code);
                }
                did = Some(true);
            }
            // Swallow's onHit: heals by the layers (1/4, 1/2, all), which then go; a failed heal
            // is NOT_FAIL.
            if data.script == Script::Swallow {
                let layers = self.st(s, p).volatiles.assorted.stockpile().0.max(1);
                let max_hp = u32::from(self.mon(s, p).max_hp());
                let share = [1024, 2048, 4096][usize::from(layers) - 1];
                not_fail = !self.heal_by_move(s, p, calc::modify(max_hp, share), data);
                self.end_stockpile(s, p);
                did = Some(true);
                // Gens 4-7 return null, not NOT_FAIL (their Swallow's onHit): the hit fails.
                if not_fail && self.rules.generation <= 7 {
                    failed = true;
                }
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
                && let ItemEffect::Berry(berry) = self.dex().item(item).effect
                && self.take_item((s, p), (side, user), false).is_some()
            {
                self.berry_eaten(side, user, berry);
                // `if (this.singleEvent('Eat', ...)) runEvent('EatItem')`: an inert berry's
                // `onEat: false` makes the Eat event false, so no EatItem (Cheek Pouch); and
                // `if (item.onEat) source.ateBerry = true`.
                if berry != Berry::Inert {
                    self.eat_item_event(side, user, item, EatEffect::Stolen);
                    // A Leppa Berry taken makes its holder stale for good.
                    if berry == Berry::Leppa {
                        self.mon_mut(s, p).set_staleness(Pokemon::STALE_EXTERNAL);
                    }
                    self.mon_mut(side, user).set_ate_berry();
                }
            }
            // Fling's onHit for a berry: the target eats it (the user's `fling` throws it away
            // at the next Update).
            if data.script == Script::Fling
                && let Some(item) = self.mon(side, user).item()
                && let ItemEffect::Berry(berry) = self.dex().item(item).effect
            {
                self.berry_eaten(s, p, berry);
                // (As Bug Bite's: no EatItem nor ateBerry for an inert berry.)
                if berry != Berry::Inert {
                    self.eat_item_event(s, p, item, EatEffect::Own);
                    // A Leppa Berry flung makes its target stale for good.
                    if berry == Berry::Leppa {
                        self.mon_mut(s, p).set_staleness(Pokemon::STALE_EXTERNAL);
                    }
                    self.mon_mut(s, p).set_ate_berry();
                }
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
                    // (An Ability Shield's SetAbility makes them fail, returning null.)
                    "roleplay" if self.mon(side, user).hp > 0 => {
                        if !self.set_ability_event((side, user), theirs) {
                            did = Some(false);
                        }
                    }
                    // (A foe that takes it is stale until it leaves: `volatileStaleness`.)
                    "entrainment" if self.mon(s, p).hp > 0 => {
                        if !self.set_ability_event((s, p), own) {
                            did = Some(false);
                        } else if s != side {
                            self.mon_mut(s, p).set_volatile_staleness(true);
                        }
                    }
                    "simplebeam" if self.mon(s, p).hp > 0 => {
                        if !self.set_ability_event((s, p), Ability::Simple) {
                            did = Some(false);
                        }
                    }
                    "worryseed" if self.mon(s, p).hp > 0 => {
                        if !self.set_ability_event((s, p), Ability::Insomnia) {
                            did = Some(false);
                        } else if self.mon(s, p).status == Status::Sleep {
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
                // (Gen 5's fails only if setType does: data/mods/gen5/moves.ts.)
                let already = *self.types(s, p) == [new] && self.rules.generation >= 6;
                if already || !self.set_types(s, p, &[new]) {
                    did = Some(false);
                }
            }
            // Camouflage's onHit: setType to the terrain's type (Normal without one), failing on
            // a Pokémon already of only that type.
            if data.script == Script::Camouflage {
                // Gen 5's: Ground, failing only if setType does (data/mods/gen5/moves.ts). Gen
                // 4's: Normal, failing on a Pokémon that has the type (data/mods/gen4/moves.ts).
                let gen4 = self.rules.generation <= 4;
                let gen5 = self.rules.generation <= 5;
                let new = match self.field.terrain {
                    _ if gen4 => Type::Normal,
                    _ if gen5 => Type::Ground,
                    Terrain::Electric => Type::Electric,
                    Terrain::Grassy => Type::Grass,
                    Terrain::Misty => Type::Fairy,
                    Terrain::Psychic => Type::Psychic,
                    Terrain::None => Type::Normal,
                };
                if gen4 && self.types(s, p).contains(&new)
                    || *self.types(s, p) == [new] && !gen5
                    || !self.set_types(s, p, &[new])
                {
                    did = Some(false);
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
                // addType fails on a Terastallized Pokémon.
                if self.types(s, p).contains(&new) || self.mon(s, p).terastallized() {
                    did = Some(false);
                } else {
                    self.st_mut(s, p).added_type = new as u8 + 1;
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
                let added = self.st(s, p).added_type;
                if base.is_empty() && added == 0 {
                    did = Some(false);
                } else {
                    let types: Vec<Type> = if base.is_empty() {
                        vec![Type::Normal]
                    } else {
                        base.to_vec()
                    };
                    if self.set_types(side, user, &types) {
                        self.st_mut(side, user).added_type = added;
                    } else {
                        did = Some(false);
                    }
                }
            }
            // Trick's and Switcheroo's onHit: both items are taken (the target's first); if
            // either stays (a Mega Stone with its species), neither has one, or either item's
            // TakeItem refuses its new holder, both go back where they were (no setItem) and it
            // fails. Otherwise they swap (the target gets its new item first).
            if data.script == Script::ItemSwap {
                let (had_yours, had_mine) = (self.mon(s, p).item(), self.mon(side, user).item());
                let yours = self.take_item((s, p), (side, user), false);
                let mine = self.take_item((side, user), (side, user), false);
                // Gen 4's takeItem returns false (whether or not there is an item) when either
                // Pokémon's item was knocked off: Trick fails on that false; Switcheroo (gen 7's
                // onHit, inherited) only on an item left in place.
                let knocked = self.rules.generation == 4
                    && data.id == "trick"
                    && (self.mon(s, p).item_knocked_off()
                        || self.mon(side, user).item_knocked_off());
                let kept = had_yours.is_some() && yours.is_none()
                    || had_mine.is_some() && mine.is_none()
                    || yours.is_none() && mine.is_none()
                    || knocked;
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
            // Bestow's onHit: fails on a target with an item; otherwise the user's item (takeItem,
            // which may keep it) goes to the target, unless the item's TakeItem keeps it from
            // the target or the target cannot take it (then it is back with the user).
            if data.script == Script::Bestow {
                let given = if self.mon(s, p).item().is_some() {
                    false
                } else if let Some(item) = self.take_item((side, user), (side, user), false) {
                    let given = !self.item_stays_with(item, (s, p)) && self.give_item(s, p, item);
                    if !given {
                        self.mon_mut(side, user).set_item(Some(item));
                    }
                    given
                } else {
                    false
                };
                did = Some(given);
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
            // has Infiltrator); the screens, Safeguard, Mist and hazards on its side, and the
            // hazards on the user's side, go, then the terrain. Only the evasion drop and the hazards count
            // as success.
            if data.script == Script::Defog {
                let mut success = false;
                // (Gen 5's ignores Infiltrator, clears only the target's side and always
                // succeeds: data/mods/gen5/moves.ts.)
                let gen5 = self.rules.generation <= 5;
                if self.st(s, p).volatiles.substitute == 0
                    || !gen5 && self.infiltrator == pokemon_code(side, user)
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
                target_side.mist = 0;
                success |= target_side.hazards.clear();
                if !gen5 {
                    success |= self.sides[side].hazards.clear();
                }
                // Gen 7's Defog leaves the terrain (data/mods/gen7/moves.ts).
                if self.rules.generation >= 8 {
                    self.clear_terrain();
                }
                did = Some(success || gen5);
            }
            // Clear Smog's onHit: the target's stat stages return to 0.
            if data.script == Script::ClearSmog {
                self.st_mut(s, p).boosts = [0; 7];
            }
            // Incinerate's onHit: the target's berry or Gem (suppressed or not) burns up, if
            // takeItem lets it go (no `lastItem`, so nothing to Recycle or Harvest).
            if data.script == Script::Incinerate
                && let Some(item) = self.mon(s, p).item()
                // (Gen 5's: berries only.)
                && ["isBerry", "isGem"][..if self.rules.generation <= 5 { 1 } else { 2 }]
                    .iter()
                    .any(|k| {
                    self.dex().item(item).extra.get(*k) == Some(&serde_json::Value::Bool(true))
                })
            {
                self.take_item((s, p), (side, user), false);
            }
            // Power Swap's, Guard Swap's and Heart Swap's onHit: the user and target swap those
            // stages.
            if data.script == Script::StageSwap {
                let stages: &[usize] = match data.id.as_str() {
                    "powerswap" => &[0, 2],
                    "guardswap" => &[1, 3],
                    _ => &[0, 1, 2, 3, 4, 5, 6],
                };
                for &i in stages {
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
            // none is. Gen 4's (data/mods/gen4/moves.ts) fails on a target behind a Substitute.
            if data.script == Script::Acupressure {
                let below: Vec<usize> = (0..7).filter(|&i| self.st(s, p).boosts[i] < 6).collect();
                if below.is_empty()
                    || self.rules.generation == 4 && self.st(s, p).volatiles.substitute > 0
                {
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
            // Jaw Lock's onHit: the user and the target trap each other, unless either is immune
            // (runTrappingImmunity, Showdown fa76963dc) or already trapped.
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
            // Gen 3's: random(2, 6) PP, drawn first (data/mods/gen3/moves.ts).
            if data.script == Script::Spite {
                let amount = if self.rules.generation <= 3 {
                    self.rng.random_range(2, 6) as u8
                } else {
                    4
                };
                did = Some(self.deduct_last_move_pp(s, p, amount) > 0);
            }
            // Moonlight, Synthesis and Morning Sun's onHit: heal by a weather-dependent fraction.
            // A failed heal returns NOT_FAIL.
            if data.script == Script::WeatherHeal && !self.mon(s, p).fainted() {
                let factor = match self.weather_of((s, p), true).base() {
                    Weather::Sun => 2732, // modify(maxhp, 0.667)
                    Weather::Rain | Weather::Sand | Weather::Snow | Weather::Hail => 1024,
                    _ => calc::MOD_0_5,
                };
                let max_hp = u32::from(self.mon(s, p).max_hp());
                // Gen 4's: floored fractions (2/3, 1/4, 1/2), and nothing returned, so a heal at
                // full HP is no failure (data/mods/gen4/moves.ts).
                let gen4 = self.rules.generation <= 4;
                // (Gen 2's: all of it in sun, data/mods/gen2/moves.ts.)
                let amount = if gen4 {
                    match factor {
                        2732 if self.rules.generation == 2 => max_hp,
                        2732 => max_hp * 2 / 3,
                        1024 => max_hp / 4,
                        _ => max_hp / 2,
                    }
                } else {
                    calc::modify(max_hp, factor)
                };
                not_fail = !self.heal_by_move(s, p, amount, data) && !gen4;
                did = Some(true);
                // Gen 7's return null, not NOT_FAIL (data/mods/gen7/moves.ts): the hit fails.
                if not_fail && self.rules.generation <= 7 {
                    failed = true;
                }
            }
            // Shore Up's onHit: heals half the max HP, 2/3 in a sandstorm (`field.isWeather`). A
            // failed heal returns NOT_FAIL.
            if data.script == Script::ShoreUp && !self.mon(s, p).fainted() {
                let factor = if self.weather() == Weather::Sand {
                    2732
                } else {
                    calc::MOD_0_5
                };
                let amount = calc::modify(u32::from(self.mon(s, p).max_hp()), factor);
                not_fail = !self.heal_by_move(s, p, amount, data);
                did = Some(true);
                // Gen 7's return null, not NOT_FAIL (data/mods/gen7/moves.ts): the hit fails.
                if not_fail && self.rules.generation <= 7 {
                    failed = true;
                }
            }
            // Floral Healing's onHit: heals half the target's max HP (rounded up), 2/3 in Grassy
            // Terrain. A failed heal returns NOT_FAIL.
            if data.script == Script::FloralHealing && !self.mon(s, p).fainted() {
                let max_hp = u32::from(self.base_max_hp(s, p));
                let amount = if self.field.terrain == Terrain::Grassy {
                    calc::modify(max_hp, 2732)
                } else {
                    max_hp.div_ceil(2)
                };
                not_fail = !self.heal_by_move(s, p, amount, data);
                // A foe healed is stale for good (`staleness`).
                if !not_fail && s != side {
                    self.mon_mut(s, p).set_staleness(Pokemon::STALE_EXTERNAL);
                }
                did = Some(true);
                // Gen 7's returns null, not NOT_FAIL: the hit fails.
                if not_fail && self.rules.generation <= 7 {
                    failed = true;
                }
            }
            // Lunar Blessing's and Jungle Healing's onHit: a quarter of the max HP, then the
            // status is cured; fails if neither happened.
            if data.script == Script::AllyHeal {
                let amount = calc::modify(u32::from(self.mon(s, p).max_hp()), 1024);
                let healed = self.heal_by_move(s, p, amount, data);
                did = Some(self.clear_status(s, p) || healed);
            }
            // Take Heart's onHit: +1 Special Attack and Special Defense, then the status is cured;
            // fails if neither happened.
            if data.script == Script::TakeHeart {
                let mut boosts = [0; 7];
                boosts[stat::SPA - 1] = 1;
                boosts[stat::SPD - 1] = 1;
                let raised = self.boost((s, p), &boosts, (side, user)).unwrap_or(false);
                did = Some(self.clear_status(s, p) || raised);
            }
            // Conversion's onHit: the type of the user's first move, failing if it has that type
            // already or setType fails.
            // Gen 5's (data/mods/gen5/moves.ts): a type drawn from its moves' (but Conversion's)
            // that it does not have, repeats kept; fails without one. Gen 4's leaves out Curse's
            // too (data/mods/gen4/moves.ts; found while porting gen 3), gen 3's only Curse's
            // (data/mods/gen3/moves.ts).
            if data.script == Script::Conversion && self.rules.generation <= 5 {
                let dex = self.dex();
                let generation = self.rules.generation;
                let possible: Vec<Type> = self
                    .moves_of(s, p)
                    .into_iter()
                    .flatten()
                    .map(|m| dex.move_data(m))
                    .filter(|m| {
                        (m.id != "conversion" || generation <= 3)
                            && (m.id != "curse" || generation >= 5)
                            && !self.types(s, p).contains(&m.move_type)
                    })
                    .map(|m| m.move_type)
                    .collect();
                did = Some(
                    !possible.is_empty() && {
                        let t = possible[self.rng.sample(possible.len())];
                        self.set_types(s, p, &[t])
                    },
                );
            } else if data.script == Script::Conversion {
                let first = self.moves_of(s, p)[0].map(|m| self.dex().move_data(m).move_type);
                did =
                    Some(first.is_some_and(|t| {
                        !self.types(s, p).contains(&t) && self.set_types(s, p, &[t])
                    }));
            }
            // Conversion 2's onHit: a type the user does not have that resists (or is immune
            // to) the type of the target's last move used, drawn; fails without one.
            if data.script == Script::Conversion2 {
                let used = self.st(s, p).last_used_type;
                // Gen 2's reads the target's `lastMove`, the move as used (Hidden Power's type,
                // Beat Up's `???`; Struggle is Normal), none since a switch or after a calling
                // move (data/mods/gen2/moves.ts).
                let gen2_last = (self.rules.generation == 2).then(|| {
                    let last = self.gen1_last_move_id(s, p);
                    let struggle = last.is_some_and(|m| self.dex().move_data(m).id == "struggle");
                    match self.st(s, p).volatiles.locks.last_move() {
                        Some(STRUGGLE) => Some(Type::Normal),
                        _ if struggle => Some(Type::Normal),
                        _ if last.is_some() => (used != 0 && used < ActiveState::UNKNOWN_TYPE)
                            .then(|| Type::ALL[usize::from(used - 1)]),
                        _ => None,
                    }
                });
                // Gens 3 and 4 read Struggle as Normal (data/mods/gen4 and gen3 moves.ts).
                let attack = if let Some(last) = gen2_last {
                    last
                } else if used == ActiveState::TYPELESS && self.rules.generation <= 4 {
                    Some(Type::Normal)
                } else {
                    (used != 0 && used < ActiveState::UNKNOWN_TYPE)
                        .then(|| Type::ALL[usize::from(used - 1)])
                };
                let chart = &self.dex().type_chart;
                // (Gen 3's keeps the user's own types: data/mods/gen3/moves.ts.)
                let keep_own = self.rules.generation <= 3;
                let own = self.types(side, user);
                // (In the mod's `types.names()` order: the draw picks by index.)
                let resisting: Vec<Type> = attack.map_or(Vec::new(), |a| {
                    chart
                        .names()
                        .iter()
                        .copied()
                        .filter(|&t| {
                            !matches!(t, Type::Unknown | Type::Stellar)
                                && (keep_own || !own.contains(&t))
                                && (chart.effectiveness(a, &[t]) < 0 || chart.immune(a, &[t]))
                        })
                        .collect()
                });
                did = Some(
                    !resisting.is_empty() && {
                        let t = resisting[self.rng.sample(resisting.len())];
                        self.set_types(side, user, &[t])
                    },
                );
            }
            // Sketch's and Mimic's onHit (see copy_last_move).
            // (Gen 2's Sketch does nothing: data/mods/gen2/moves.ts.)
            if data.script == Script::CopyMove {
                let sketch = data.id == "sketch";
                did = Some(
                    !(sketch && self.rules.generation == 2)
                        && self.copy_last_move((side, user), (s, p), sketch),
                );
            }
            // Doodle's onHit: unless the target's ability cannot be copied (`failroleplay`), the
            // user and its ally (in position order) take it, each that does not have it and
            // whose own can be replaced (setAbility, with its SetAbility event). With none it
            // returns NOT_FAIL.
            if data.script == Script::Doodle {
                let theirs = self.st(s, p).ability;
                let dex = self.dex();
                let mut success = false;
                if !ability_flag(dex, theirs, "failroleplay") {
                    for ally in self.live_actives(side) {
                        let own = self.st(ally.0, ally.1).ability;
                        if own == theirs
                            || ability_flag(dex, own, "cantsuppress")
                            || ability_flag(dex, theirs, "cantsuppress")
                        {
                            continue;
                        }
                        success |= self.set_ability_event(ally, theirs);
                    }
                }
                not_fail = !success;
                did = Some(true);
            }
            if let Some((n, d)) = heal
                && !self.mon(s, p).fainted()
            {
                let mon = self.mon(s, p);
                if mon.hp >= mon.max_hp() {
                    continue; // The heal fails and the target is dropped.
                }
                // Of `baseMaxhp`, before any Dynamax; rounded (gen 4 and before: floored,
                // battle-actions.ts heal).
                let base = u32::from(self.base_max_hp(s, p));
                // (Gen 2's moveHit rounds: data/mods/gen2/scripts.ts.)
                let amount = if (3..=4).contains(&self.rules.generation) {
                    base * n / d
                } else {
                    round_fraction(base, n, d)
                };
                // A heal stopped by Heal Block (TryHeal) fails, and the target is dropped.
                if !self.heal_by_move(s, p, amount, data) {
                    continue;
                }
                did = Some(true);
            }
            // Psycho Shift's `move.status` is the user's (its onTryHit).
            let status = if data.script == Script::PsychoShift {
                Some(self.mon(side, user).status).filter(|&s| s != Status::None)
            } else {
                effects.status.as_deref().and_then(Status::from_showdown_id)
            };
            if let Some(status) = status {
                if !self.try_set_status((s, p), status, (side, user)) {
                    continue; // A failed primary status drops the target.
                }
                did = Some(true);
                // Psycho Shift's `self.onHit` (selfDrops, for a target the status reached): the
                // user's cureStatus.
                if data.script == Script::PsychoShift {
                    self.clear_status(side, user);
                }
            }
            // (Gen 2's Substitute deletes Swagger's confusion, letting its boost through.)
            let swagger_sub = self.rules.generation == 2
                && data.id == "swagger"
                && self.st(s, p).volatiles.substitute > 0;
            if let Some(id) = effects.volatile_status.as_deref()
                && !swagger_sub
                && data.script != Script::Curse
            {
                let added = self.add_volatile((s, p), id, (side, user));
                did = Some(did.unwrap_or(false) || added);
            }
            // Gen 3's Follow Me's addSlotCondition (data/mods/gen3/moves.ts): fails if the
            // position has it already.
            if data.script == Script::Redirect
                && self.rules.generation <= 3
                && let Some(slot) = self.slot_of(s, p)
            {
                let c = &mut self.sides[s].slot_conditions[slot];
                let added = !c.follow_me;
                c.follow_me = true;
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
                    mon.set_self_switch_flag();
                    mon.set_shed_tail_flag(true);
                    mon.set_skip_switch_out_event(true);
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
            // Steel Roller's and Splintered Stormshards' onHit: the terrain ends.
            if matches!(
                data.script,
                Script::SteelRoller | Script::SplinteredStormshards
            ) {
                self.clear_terrain();
            }
            // A combined pledge's `sideCondition` on the target's side: the sea of fire or the
            // swamp, for 4 turns (addSideCondition: not again while it lasts).
            match self.move_pledge_combo(side, user, data) {
                Some(PledgeCombo::SeaOfFire) if self.sides[s].fire_pledge == 0 => {
                    self.sides[s].fire_pledge = 4;
                    self.side_condition_start(s, false);
                }
                Some(PledgeCombo::Swamp) if self.sides[s].grass_pledge == 0 => {
                    self.sides[s].grass_pledge = 4;
                    self.side_condition_start(s, false);
                }
                _ => {}
            }
            // Memento: the user faints for a target it reached, whatever the effects did.
            if effects.selfdestruct == Some(SelfDestruct::IfHit) {
                self.faint(side, user);
            }
            // runEvent('Hit') on the target: Focus Punch's onHit loses focus to a damaging move;
            // Beak Blast's burns a user that made contact; then the ability's: Anger Point
            // maxes Attack after a critical hit, if the holder has HP.
            // The target's volatiles' handlers tie (priority 0, sub-order 2, its speed): Focus
            // Punch's, Shell Trap's and Beak Blast's, and Rage's.
            let held = self.st(s, p).volatiles.one_turn;
            let rage = self.st(s, p).volatiles.rage;
            // (A shield's onHit, below, joins them: only a Z-Move or Max Move gets through.)
            let shield = [
                OneTurn::SPIKY_SHIELD,
                OneTurn::KINGS_SHIELD,
                OneTurn::BANEFUL_BUNKER,
                OneTurn::BURNING_BULWARK,
                OneTurn::SILK_TRAP,
                OneTurn::OBSTRUCT,
            ]
            .iter()
            .any(|&v| held.has(v));
            self.tie_draw(
                [
                    OneTurn::FOCUS_PUNCH,
                    OneTurn::SHELL_TRAP,
                    OneTurn::BEAK_BLAST,
                ]
                .iter()
                .filter(|&&v| held.has(v))
                .count()
                    + usize::from(rage)
                    + usize::from(shield),
            );
            // rage's onHit: another Pokémon's damaging move raises the holder's Attack.
            if rage && (s, p) != (side, user) && damaging {
                let mut raise = [0; 7];
                raise[0] = 1;
                self.boost((s, p), &raise, (side, user));
            }
            // The Protect family's onHit: a Z-Move (`isZOrMaxPowered`) that broke through with
            // contact is punished as a blocked one would be.
            if data.z_or_max_powered()
                && held.has(OneTurn::PROTECTING)
                && self.contact_checked(side, user, data, used.physical, (side, user))
            {
                self.shield_contact(held, (side, user), (s, p));
            }
            if held.has(OneTurn::FOCUS_PUNCH) && damaging {
                self.st_mut(s, p).volatiles.lost_focus = true;
            }
            // Shell Trap's onHit: a foe's physical move springs the trap and moves the holder's
            // move up (prioritizeAction: order 3, first).
            if held.has(OneTurn::SHELL_TRAP) && s != side && used.physical {
                self.st_mut(s, p).volatiles.shell_trap_hit = true;
                if let Some(index) = self.queued_move_index(s, p) {
                    let mut action = self.queue.remove(index);
                    action.order = 3;
                    action.set(Action::AFTER_ROUND, false);
                    self.queue.insert(0, action);
                }
            }
            if held.has(OneTurn::BEAK_BLAST)
                && self.contact_checked(side, user, data, used.physical, (side, user))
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
            // Then the item's: Enigma Berry, after a super-effective hit, is eaten and heals a
            // quarter of max HP (Ripen doubles it).
            // (Gen 3's Enigma Berry has no handlers: data/mods/gen3/items.ts.)
            if self.rules.generation > 3
                && self.item(s, p) == ItemEffect::Berry(Berry::Enigma)
                && self.super_effective_hits & 1 << (s * MAX_TEAM + usize::from(p)) != 0
                && self.eat_item(s, p, false)
            {
                let ripen = if self.has_ability(s, p, Ability::Ripen) {
                    2
                } else {
                    1
                };
                let max_hp = u32::from(self.base_max_hp(s, p));
                self.heal(s, p, (max_hp / 4).max(1) * ripen);
            }
            // Then the item's: Sticky Barb moves (takeItem, then setItem, which loses it if the
            // user cannot take it) to an attacker with no item whose move made contact.
            if self.item(s, p) == ItemEffect::StickyBarb
                && (s, p) != (side, user)
                && self.mon(side, user).item().is_none()
                && self.contact_checked(side, user, data, used.physical, (side, user))
                && let Some(barb) = self.take_item((s, p), (s, p), false)
            {
                self.give_item(side, user, barb);
            }
            // Bide's start deals no damage (undefined): runMoveEffects' didAnything is then its
            // `bide` volatile alone, so Parental Bond's second hit, which finds it there, fails
            // and ends the hit loop before its Update.
            let bide_start = data.script == Script::Bide && data.target == MoveTarget::SelfTarget;
            if !failed && (damaging && !bide_start || did.unwrap_or(true) || not_fail) {
                kept.push((s, p));
                kept_lost.push(lost);
                kept_sub.push(not_fail);
                kept_not_fail.push(not_fail);
            }
        }

        // The Water and Fire pledges' `self: {sideCondition: 'waterpledge'}` (selfDrops, with no
        // roll): a rainbow on the user's side for 4 turns.
        if self.move_pledge_combo(side, user, data) == Some(PledgeCombo::Rainbow)
            && !kept.is_empty()
            && self.sides[side].water_pledge == 0
        {
            self.sides[side].water_pledge = 4;
            self.side_condition_start(side, false);
        }
        // U-turn: the user is flagged to switch out once the move did anything (not a
        // commanded Dondozo), if its side has someone to switch in (Revival Blessing whatever
        // the bench; Showdown 437926906, gens 1-2's moveHit too).
        if effects.self_switch
            && !kept.is_empty()
            && self.mon(side, user).hp > 0
            && self.st(side, user).volatiles.commanded == 0
            && (!self.bench(side).is_empty() || data.script == Script::RevivalBlessing)
            && (data.script != Script::PartingShot || parting_shot_dropped)
        {
            self.mon_mut(side, user).set_self_switch_flag();
        }

        // selfDrops: one roll per hit (so once for a single-hit spread move), if any target is
        // left. Sheer Force's onModifyMove deleted `self` along with the secondaries (Diamond
        // Storm's empty secondary makes it eligible).
        // The rainbow's onModifyMove (on the user's side) doubles the move's own secondary
        // chances and its `self` chance (not Secret Power's; King's Rock's and Stench's flinch,
        // added later at ModifyMove, keeps its 10%), but not a flinch's for a Serene Grace user.
        let rainbow = self.sides[side].water_pledge > 0 && data.id != "secretpower";
        let doubled = |c: u8| u32::from(c) * if rainbow { 2 } else { 1 };
        if let Some((chance, boosts)) = &effects.self_boosts
            && !kept.is_empty()
            && !self.sheer_force(side, user, data)
        {
            let lands = match chance {
                Some(c) => self.rng.roll_below(100, self.secondary_chance(doubled(*c))),
                None => {
                    self.rng.skip(100);
                    true
                }
            };
            if lands {
                self.boost((side, user), boosts, (side, user));
            }
        }
        // Gens 3 and 4's Rapid Spin frees its user in its `self.onHit` too (data/mods/gen4/
        // moves.ts), with the self drops: before the secondaries and DamagingHit (its onAfterHit
        // then finds nothing left).
        if data.script == Script::RapidSpin
            && self.rules.generation <= 4
            && !kept.is_empty()
            && self.slot_of(side, user).is_some()
        {
            self.rapid_spin_frees(side, user);
        }
        // Double Shock's and Burn Up's self onHit: setType turns the move's type into `???`, and
        // drops an added type (Trick-or-Treat's, Forest's Curse's); it changes nothing for
        // Arceus and Silvally.
        if data.script == Script::LoseType
            && !kept.is_empty()
            && self.slot_of(side, user).is_some()
            && !self.type_locked(side, user)
        {
            let bit = data.move_type as u8;
            debug_assert!(bit < 8, "only Fire and Electric are removed");
            let state = self.st_mut(side, user);
            state.removed_types |= 1 << bit;
            state.added_type = 0;
            state.attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
        }
        // The base game's Curse from a user that is not a Ghost type: onTryHit gives it `self:
        // {boosts: {spe: -1, atk: 1, def: 1}}`, selfDrops (one roll), whatever the boosts do.
        if data.script == Script::Curse
            && !self.champions()
            && !self.types(side, user).contains(&Type::Ghost)
            && !kept.is_empty()
        {
            self.rng.skip(100);
            self.boost((side, user), &[1, 1, 0, 0, -1, 0, 0], (side, user));
        }
        // Tera Blast's onModifyMove gives a Stellar user `self: {boosts: {atk: -1, spa: -1}}`:
        // selfDrops, one roll.
        if data.script == Script::TeraBlast
            && self.terastallized_type(side, user) == Some(Type::Stellar)
            && !kept.is_empty()
        {
            self.rng.skip(100);
            let mut drop = [0; 7];
            drop[0] = -1;
            drop[2] = -1;
            self.boost((side, user), &drop, (side, user));
        }
        // A self effect without boosts applies once per target, with no roll (Hyper Beam's
        // mustrecharge).
        if let Some(id) = effects.self_volatile.as_deref() {
            for _ in &kept {
                self.add_volatile_from((side, user), id, (side, user), &data.id);
            }
        }
        // A Max Move's or G-Max move's `self` effect, likewise. Its onHit runs with the `self`
        // object as the effect, not a Move: an Infiltrator's drops and statuses meet Mist and
        // Safeguard as anyone's would (their `effect.effectType === 'Move' && infiltrates`).
        if matches!(data.script, Script::MaxMove | Script::GMax) {
            let infiltrator = std::mem::replace(&mut self.infiltrator, 0);
            for _ in &kept {
                self.max_move_effect(side, user, data);
            }
            self.infiltrator = infiltrator;
        }

        // secondaries: one roll per secondary per target. Behind a Substitute only the user's
        // own boosts happen. King's Rock's onModifyMove (priority -1) adds a 10% flinch, rolled
        // last, to a damaging move without one (not to Future Sight's hit, which skips
        // ModifyMove).
        // Sheer Force's onModifyMove (priority 0) drops the move's own secondaries first.
        let sheer_force = self.sheer_force(side, user, data);
        // Secret Power's onModifyMove: in a terrain, its one secondary is the terrain's.
        let secret_power = (data.script == Script::SecretPower)
            .then(|| secret_power_secondary(self.field.terrain))
            .flatten();
        let own_secondaries: &[crate::dex::Secondary] = if sheer_force {
            &[]
        } else if let Some(secondary) = &secret_power {
            std::slice::from_ref(secondary)
        } else {
            &effects.secondaries
        };
        // Stench's onModifyMove (priority -1, an ability's, so before King's Rock's) adds the
        // same flinch; whichever comes second finds it there. Both were added at ModifyMove
        // (`move_stench_flinch`), so every hit of the move rolls it even if Mummy or Wandering
        // Spirit took Stench away after the first.
        // Gen 4's King's Rock and Razor Fang: only for the moves on their list, flinch or not.
        // Gen 2's King's Rock: its own list, 12% (data/mods/gen2/items.ts).
        let gen2_kings_rock = self.rules.generation == 2
            && self.move_stench_flinch
            && super::gen2::GEN2_KINGS_ROCK.contains(&data.id.as_str());
        let kings_rock = self.move_stench_flinch
            && self.rules.generation != 2
            && if self.rules.generation <= 4 {
                GEN4_KINGS_ROCK.contains(&data.id.as_str())
            } else {
                data.category != Category::Status
                    && !data.flags.has("futuremove")
                    && !own_secondaries
                        .iter()
                        .any(|s| s.volatile_status.as_deref() == Some("flinch"))
            };
        // Fling's onPrepareHit adds the thrown item's status or volatile, with no chance roll
        // needed, after King's Rock's (added at ModifyMove).
        let fling = (data.script == Script::Fling)
            .then(|| self.mon(side, user).item())
            .flatten()
            .and_then(|id| self.dex().item(id).fling.as_ref())
            .filter(|f| f.status.is_some() || f.volatile_status.is_some())
            .map(fling_secondary);
        let secondaries = own_secondaries
            .iter()
            .map(|s| (s, true))
            .chain(kings_rock.then(|| (kings_rock_flinch(), false)))
            .chain(gen2_kings_rock.then(|| (super::gen2::gen2_kings_rock_flinch(), false)))
            .chain(fling.as_ref().map(|s| (s, false)));
        for ((&(s, p), &shielded), _) in kept
            .iter()
            .zip(&kept_sub)
            .zip(&kept_not_fail)
            .filter(|(_, not_fail)| !**not_fail)
        {
            // ModifySecondaries: Shield Dust (breakable) keeps only the user's own effects (`self`)
            // of the secondaries aimed at its holder; the others are not even rolled. A target
            // whose Substitute took the hit is no target (null) here: no target handlers, all
            // rolled but what the user's own onSource handler drops (Parental Bond's, below).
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
            // Covert Cloak's onModifySecondaries does the same (an item's handler: it ties with
            // no ability's, and Mold Breaker does not touch it).
            let dusted = !shielded
                && (self.breakable_ability(s, p) == Ability::ShieldDust
                    || self.item(s, p) == ItemEffect::CovertCloak);
            // Parental Bond's onSourceModifySecondaries: Secret Power's first hit keeps only a
            // flinch (King's Rock's), so its own secondary waits for the second. A source's
            // handler runs with no target too (findEventHandlers' `onSource`), so a Substitute
            // that took the first hit leaves nothing to roll but a flinch either.
            let bond_first = used.parental_bond
                && hit_number < 2
                && data.script == Script::SecretPower
                && self.ability(side, user) == Ability::ParentalBond;
            // Genesis Supernova's secondary has a `self` (its onHit), which Shield Dust keeps and
            // a Substitute does not stop: Psychic Terrain from the user.
            let genesis = |secondary: &crate::dex::Secondary, own: bool| {
                own && data.script == Script::GenesisSupernova && secondary.self_boosts.is_none()
            };
            // Gen 5's Chatter's onModifyMove: no chance to confuse unless Chatot (or a Pokémon
            // transformed into one) uses it; the roll is still made.
            let chatter_off = data.script == Script::Chatter
                && self.rules.generation <= 5
                && self.dex().species(self.species_of(side, user)).name != "Chatot";
            // Gen 2's moveHit (data/mods/gen2/scripts.ts): a target whose Substitute took the
            // hit is no target (no onHit, no secondaries); Tri Attack's onHit draws its
            // `statusRoll` (even at 0 HP); no secondaries on a fainted target.
            let gen2 = self.rules.generation == 2;
            if gen2 && shielded {
                continue;
            }
            let status_roll = (gen2 && data.script == Script::RandomStatus)
                .then(|| [Status::Paralysis, Status::Freeze, Status::Burn][self.rng.sample(3)]);
            if gen2 && self.mon(s, p).hp == 0 {
                continue;
            }
            for (secondary, own) in secondaries.clone() {
                if dusted && secondary.self_boosts.is_none() && !genesis(secondary, own) {
                    continue;
                }
                // Gen 2's: a burn or freeze skips a target of the move's type, a flinch a
                // sleeping or frozen target (not King's Rock's), with no roll; a multi-hit move
                // rolls on its last hit only; the chance is out of 256 (`chance * 255 / 100`).
                if gen2 {
                    let status = secondary.status.as_deref();
                    let target_status = self.mon(s, p).status;
                    if matches!(status, Some("brn" | "frz"))
                        && used
                            .move_type
                            .is_some_and(|t| self.types(s, p).contains(&t))
                        || own
                            && secondary.volatile_status.as_deref() == Some("flinch")
                            && matches!(target_status, Status::Sleep | Status::Freeze)
                        || (data.effects.multihit.is_some() || data.script == Script::BeatUp)
                            && !self.move_last_hit
                    {
                        continue;
                    }
                    let lands = secondary
                        .chance
                        .is_none_or(|c| self.rng.chance(u32::from(c) * 255 / 100, 256));
                    if !lands {
                        continue;
                    }
                    // Its boosts at a semi-invulnerable target the user is locked on to fail, and
                    // the rest of the secondary with them (gen2customgame 58350 battle 123:
                    // Icy Wind after Mind Reader at a Pokémon underground).
                    if secondary.boosts.is_some()
                        && !self.mon(s, p).fainted()
                        && self.gen2_locked_on_hidden(side, user, (s, p))
                    {
                        continue;
                    }
                    if let Some(boosts) = &secondary.boosts
                        && !self.mon(s, p).fainted()
                    {
                        self.boost((s, p), boosts, (side, user));
                    }
                    if let Some(status) = status.and_then(Status::from_showdown_id) {
                        self.try_set_status((s, p), status, (side, user));
                    }
                    if let Some(id) = secondary.volatile_status.as_deref() {
                        self.add_volatile_from((s, p), id, (side, user), &data.id);
                    }
                    if let Some(boosts) = &secondary.self_boosts {
                        self.boost((side, user), boosts, (side, user));
                    }
                    // Thief's secondary onHit: it takes the target's item.
                    if own && data.script == Script::Steal {
                        self.item_after_hit(side, user, data, (s, p));
                    }
                    // Tri Attack's secondary onHit: trySetStatus of the roll (no effect).
                    if let Some(status) = status_roll.filter(|_| own) {
                        self.try_set_status_by(
                            (s, p),
                            status,
                            (side, user),
                            StatusEffect::Secondary,
                        );
                    }
                    continue;
                }
                if bond_first && secondary.volatile_status.as_deref() != Some("flinch") {
                    continue;
                }
                // The rainbow doubled the move's own secondaries' chances first (not a flinch's
                // for a Serene Grace user), then Serene Grace's onModifyMove (priority -2) those
                // the move had then: its own and King's Rock's (Fling's has none).
                let flinch = secondary.volatile_status.as_deref() == Some("flinch");
                // Gen 8 and before: the chance of a secondary with `boosts` or `self` is taken
                // modulo 256 (secondaryOverflow).
                let wraps = self.rules.generation <= 8
                    && (secondary.boosts.is_some() || secondary.self_boosts.is_some());
                let wrapped = |chance: u32| if wraps { chance % 256 } else { chance };
                let chance = match secondary.chance {
                    Some(_) if own && chatter_off => Some(0),
                    chance => chance,
                };
                let lands = match chance {
                    Some(c) if own && !(self.move_serene_grace && flinch) => self
                        .rng
                        .roll_below(100, wrapped(self.secondary_chance(doubled(c)))),
                    Some(c) => self
                        .rng
                        .roll_below(100, wrapped(self.secondary_chance(u32::from(c)))),
                    None => {
                        self.rng.skip(100);
                        true
                    }
                };
                if !lands {
                    continue;
                }
                if genesis(secondary, own) {
                    self.set_terrain(Terrain::Psychic, (side, user));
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
                    let effect = StatusEffect::Secondary;
                    self.try_set_status_by((s, p), status, (side, user), effect);
                    self.infiltrator = infiltrator;
                }
                // Eerie Spell's onHit: cut 3 PP from the target's last move, if it still stands.
                if data.script == Script::EerieSpell && self.mon(s, p).hp > 0 {
                    self.deduct_last_move_pp(s, p, 3);
                }
                // Spirit Shackle's and Anchor Shot's onHit: traps the target if the user is still
                // in and the target is not immune (runTrappingImmunity, Showdown fa76963dc).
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
                if self.st(s, p).stats_raised {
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
            // Gen 2's frz onAfterMoveSecondary: a `statusRoll` of burn thaws the target.
            if status_roll == Some(Status::Burn) && self.mon(s, p).status == Status::Freeze {
                self.clear_status(s, p);
            }
        }

        // forceSwitch: each target still standing is dragged out at the end of the action, if its
        // side has a replacement, the user still stands and DragOut lets it go. A false DragOut
        // (`commanding`'s and `commanded`'s, a `skydrop` holder's onAnyDragOut; not the nulls of
        // Dynamax, Ingrain, Guard Dog and Suction Cups) fails a status move at that target.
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
                    if self.drag_out_stopped(s, p) {
                        let volatiles = &self.st(s, p).volatiles;
                        let refused = volatiles.commanding
                            || volatiles.commanded != 0
                            || self
                                .sky_drops()
                                .any(|(holder, lifted)| holder == (s, p) || lifted == (s, p));
                        failed[i] = refused && data.category == Category::Status;
                        continue;
                    }
                    // Gen 2's moveHit drags it in at once (data/mods/gen2/scripts.ts).
                    if self.rules.generation == 2
                        && let Some(slot) = self.slot_of(s, p)
                    {
                        self.drag_in(s, slot);
                        continue;
                    }
                    self.mon_mut(s, p).set_force_switch_flag(true);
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

        // Gen 4 and before run the move's onAfterHit (Thief, Covet, Knock Off) before DamagingHit
        // (spreadMoveHit's `gen < 5`): a stolen Jaboca Berry is not eaten by its old holder.
        if damaging && self.rules.generation <= 4 {
            for (&target, _) in kept.iter().zip(&kept_sub).filter(|(_, sub)| !**sub) {
                if self.mon(side, user).hp == 0 {
                    continue;
                }
                self.after_hit(side, user, data);
                // (Gen 2's Thief steals as its secondary instead.)
                if !(self.rules.generation == 2 && data.script == Script::Steal) {
                    self.item_after_hit(side, user, data, target);
                }
            }
        }

        // DamagingHit, once for every target the move damaged (not one whose Substitute took
        // it), handlers left to right: the order-1 abilities for each (Electromorphosis, Wind
        // Power, Rough Skin, Iron Barbs, Aftermath, Innards Out), then Rocky Helmet (order 2),
        // then target by target in the order they are gathered: its status (frz), its volatiles
        // (Counter, Mirror Coat), its ability, its item, then the user's Poison Touch or Toxic
        // Chain (onSourceDamagingHit). A target the hit knocked out still counts (it faints
        // later), though a boost or volatile needs HP.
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
        let contact = self.contact_checked(side, user, data, used.physical, (side, user));
        // The user's HP before DamagingHit, for Emergency Exit after the move's onAfterHit.
        let user_hp_before = u32::from(self.mon(side, user).hp);
        // The user's Poison Touch or Toxic Chain handler is gathered as the event starts: a
        // Mummy that changes the user's ability on the way does not stop it (only suppression
        // would).
        let poison_touch = self.st(side, user).ability == Ability::PoisonTouch;
        let toxic_chain = self.st(side, user).ability == Ability::ToxicChain;
        for &((s, p), lost) in &damaged {
            let user_hp = self.mon(side, user).hp > 0;
            let max_hp = u32::from(self.base_max_hp(side, user));
            let holder_down = self.mon(s, p).hp == 0;
            match self.ability(s, p) {
                // Electromorphosis: the holder gets `charge`.
                Ability::Electromorphosis => {
                    self.add_volatile_from((s, p), "charge", (side, user), "electromorphosis");
                }
                // Wind Power: a wind move gives the holder `charge`.
                Ability::WindPower if data.flags.has("wind") => {
                    self.add_volatile_from((s, p), "charge", (side, user), "windpower");
                }
                // Rough Skin and Iron Barbs: a contact move costs the attacker 1/8 of its max HP.
                // Gens 3 and 4's Rough Skin (data/mods/gen4, gen3 abilities.ts) needs damage and
                // has no `instafaint` (gen 4's too: found while porting gen 3); gen 3's takes 1/16.
                Ability::RoughSkin if contact && user_hp && self.rules.generation <= 4 => {
                    if lost > 0 {
                        let part = if self.rules.generation <= 3 { 16 } else { 8 };
                        self.deal_damage(side, user, (max_hp / part).max(1));
                    }
                }
                Ability::RoughSkin | Ability::IronBarbs if contact && user_hp => {
                    self.deal_damage(side, user, (max_hp / 8).max(1));
                    // (Gen 4's has no instafaint: data/mods/gen4/abilities.ts.)
                    if self.rules.generation >= 5 {
                        self.instafaint(side, user);
                    }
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
                    self.instafaint(side, user);
                }
                // Innards Out: a move that knocked out the holder costs the attacker the HP the
                // holder lost to it (to this hit and, but for Dragon Darts, the hits before).
                // Bide's unleashed hit has no `totalDamage` (tryMoveHit runs no hit loop): the
                // sum is NaN, and `getUndynamaxedHP(NaN)` the fainted holder's 0 HP.
                Ability::InnardsOut if holder_down && user_hp && data.script != Script::BideHit => {
                    let before = if self.move_smart_target {
                        0
                    } else {
                        self.move_total_damage
                    };
                    // Of a Dynamaxed holder's HP, the part before Dynamax.
                    let damage = lost + before;
                    let damage = u32::from(self.undynamaxed_hp(s, p, damage as u16));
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
                let sixth = (u32::from(self.base_max_hp(side, user)) / 6).max(1);
                self.deal_damage(side, user, sixth);
                self.instafaint(side, user);
            }
        }
        for &((s, p), lost) in &damaged {
            // frz: a damaging Fire move thaws the target; gen 3's goes by the move's dex type
            // (not Hidden Power or Weather Ball: data/mods/gen3/conditions.ts).
            // (Gen 2's frz has no onDamagingHit: its onAfterMoveSecondary thaws instead.)
            let fire = if self.rules.generation == 2 {
                false
            } else if self.rules.generation <= 3 {
                used.data.move_type == Type::Fire
            } else {
                move_type == Some(Type::Fire)
            };
            if damaging && fire && self.mon(s, p).status == Status::Freeze {
                self.clear_status(s, p);
            }
            // Counter's and Mirror Coat's: a foe's hit of the matching category (the last one
            // counts) is remembered.
            if s != side
                && let Some(user_slot) = self.slot_of(side, user)
                && self.slot_of(s, p).is_some()
            {
                // Gen 3's (onDamage, data/mods/gen3/moves.ts): Hidden Power counts for Counter,
                // whatever its category, and never for Mirror Coat.
                let wanted = if used.physical
                    || self.rules.generation <= 3 && used.data.script == Script::HiddenPower
                {
                    OneTurn::COUNTER
                } else {
                    OneTurn::MIRROR_COAT
                };
                // (Gen 3's onDamage (priority -101) is not reached when an earlier handler made
                // the damage 0, False Swipe's at 1 HP: runEvent stops at a falsy value.)
                let reached = lost > 0 || self.rules.generation >= 4;
                let volatiles = &mut self.st_mut(s, p).volatiles;
                if volatiles.one_turn.has(wanted) && reached {
                    volatiles.counter_slot = slot_code(side, user_slot);
                    volatiles.counter_damage = (2 * lost).min(u32::from(u16::MAX)) as u16;
                }
            }
            // The ability's.
            if self.slot_of(s, p).is_some() {
                self.damaging_hit_ability((s, p), (side, user), used, contact, lost);
            }
            // The item's: Air Balloon pops; Jaboca and Rowap Berry (below); Weakness Policy is
            // used up by a super-effective hit (`typeMod`, which fixed damage, damageCallback
            // and one-hit KOs never set: see get_damage); Absorb Bulb, Cell Battery, Luminous
            // Moss and Snowball by a move of their type.
            self.pop_air_balloon(s, p);
            // Jaboca Berry's and Rowap Berry's: after a physical (special) move, eaten if the
            // attacker is in with HP and no Magic Guard, then the attacker loses 1/8 of its max
            // HP (1/4 with the holder's Ripen).
            let berry = match self.item(s, p) {
                ItemEffect::Berry(Berry::Jaboca) => used.physical,
                ItemEffect::Berry(Berry::Rowap) => !used.physical,
                _ => false,
            };
            // (Gen 6's asks only for no Magic Guard, data/mods/gen6/items.ts: a fainted
            // attacker's hit still has it eaten, for no damage.)
            if berry
                && (self.rules.generation <= 6
                    || self.mon(side, user).hp > 0 && self.slot_of(side, user).is_some())
                && !self.has_ability(side, user, Ability::MagicGuard)
                && self.eat_item(s, p, false)
                && self.mon(side, user).hp > 0
            {
                let ripen = if self.has_ability(s, p, Ability::Ripen) {
                    4
                } else {
                    8
                };
                let max_hp = u32::from(self.base_max_hp(side, user));
                self.deal_damage(side, user, (max_hp / ripen).max(1));
                self.instafaint(side, user);
            }
            match self.item(s, p) {
                ItemEffect::WeaknessPolicy
                    if self.super_effective_hits & 1 << (s * MAX_TEAM + usize::from(p)) != 0 =>
                {
                    self.use_item_by((s, p), (s, p));
                }
                ItemEffect::TypeHitBoost(t) if move_type == Some(t) => {
                    self.use_item_by((s, p), (s, p));
                }
                _ => {}
            }
            // The user's Poison Touch: a contact move poisons the target 3 times in 10, unless
            // it has Shield Dust.
            // (Its contact check passes the target as the holder of the pads, and Covert Cloak
            // on the target stops it as Shield Dust does.)
            let suppressed = self.ability(side, user) == Ability::NoAbility;
            if poison_touch
                && !suppressed
                && !self.has_ability(s, p, Ability::ShieldDust)
                && self.item(s, p) != ItemEffect::CovertCloak
                && self.contact_checked(side, user, data, used.physical, (s, p))
                && self.rng.chance(3, 10)
            {
                self.try_set_status((s, p), Status::Poison, (side, user));
            }
            // The user's Toxic Chain: any damaging move badly poisons the target 3 times in 10,
            // unless it has Shield Dust or Covert Cloak (checked before the roll).
            if toxic_chain
                && !suppressed
                && !self.has_ability(s, p, Ability::ShieldDust)
                && self.item(s, p) != ItemEffect::CovertCloak
                && self.rng.chance(3, 10)
            {
                self.try_set_status((s, p), Status::Toxic, (side, user));
            }
        }

        // The move's onAfterHit, for each target it damaged (not a Substitute). Champions drops
        // the base game's check that the user still stands: a user Rocky Helmet knocked out still
        // knocks off or steals (which its own 0 HP then undoes) and spins. (Gen 4: above.)
        if damaging && self.rules.generation >= 5 {
            for (&target, _) in kept.iter().zip(&kept_sub).filter(|(_, sub)| !**sub) {
                if !self.champions() && self.mon(side, user).hp == 0 {
                    continue;
                }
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

    /// A secondary's (or `self`'s) chance in percent, doubled if Serene Grace's onModifyMove
    /// acted on the move in use (decided once, as Stench's flinch is).
    fn secondary_chance(&self, chance: u32) -> u32 {
        if self.move_serene_grace {
            2 * chance
        } else {
            chance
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
            self.read_stage((side, user), i32::from(self.st(side, user).boosts[5]))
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
            self.read_stage(target, self.evasion_stage(target))
        };
        if boost > 0 {
            accuracy /= table[boost as usize];
        } else if boost < 0 {
            accuracy *= table[boost.unsigned_abs() as usize];
        }
        // ModifyAccuracy, after the stages here. runEvent applies the modifier only to a whole
        // number, so a fractional accuracy is left alone.
        if self.rules.generation <= 4 {
            accuracy = self
                .modify_accuracy_gen4(side, user, data, target, physical, Some(accuracy))
                .expect("a number stays one");
        } else {
            let (_, modifier) = self.accuracy_modifier(side, user, target, physical, false);
            if modifier != calc::MOD_1 && accuracy == accuracy.trunc() {
                accuracy = ((accuracy * f64::from(modifier)).trunc() + 2047.0) / 4096.0;
                accuracy = accuracy.trunc();
            }
        }
        // The Accuracy event: glaiverush and Lock-On never miss, nor do moves that stomp on a
        // Minimized target, nor any at a target lifted by Telekinesis.
        self.accuracy_event_ties(side, user, target);
        if self.st(target.0, target.1).volatiles.glaive_rush
            || self.locked_on(side, user, target)
            || self.minimized_for(data, target)
            || self.no_guard(side, user, target)
            || self.st(target.0, target.1).volatiles.telekinesis > 0
        {
            return true;
        }
        // r < accuracy for an integer roll r: the integers below its ceiling.
        self.rng
            .roll_below(100, accuracy.ceil().clamp(0.0, 100.0) as u32)
    }

    /// The semi-invulnerable charging move of a Pokémon (Fly, Bounce, Dig, Dive, Phantom Force,
    /// Shadow Force, Sky Drop), by Showdown id: `isSemiInvulnerable`, which counts a Pokémon a
    /// foe's Sky Drop holds (`isSkyDropped`) as `skydrop` too.
    pub(super) fn semi_invulnerable(&self, side: usize, pokemon: u8) -> Option<&'static str> {
        let charging = self.st(side, pokemon).volatiles.charging;
        match charging.slot().filter(|_| charging.duration() > 0) {
            Some(slot) => Some(self.move_data(side, pokemon, slot).id.as_str()),
            None => self.sky_dropped_by(side, pokemon).map(|_| "skydrop"),
        }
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
        if self.st(t.0, t.1).volatiles.commanding {
            return data.id != "helpinghand";
        }
        // The target's own semi-invulnerable volatile (Sky Drop's has no onInvulnerability), and
        // every live `skydrop` holder's onAnyInvulnerability: the holder and the Pokémon it
        // lifted are missed, but by the holder's own move at that Pokémon.
        let hiding = self.semi_invulnerable(t.0, t.1).filter(|&h| h != "skydrop");
        let sky = self.sky_drops().any(|(holder, lifted)| {
            (t == holder || t == lifted) && !((side, user) == holder && t == lifted)
        });
        if hiding.is_none() && !sky {
            return false;
        }
        // No Guard's onAnyInvulnerability: its holder hits and is hit.
        if self.no_guard(side, user, t) {
            return false;
        }
        // Gen 2's Dig and Fly (data/mods/gen2/moves.ts): Earthquake, Magnitude and Fissure reach
        // a digger, Gust, Twister, Thunder and Whirlwind a flyer; a few status moves miss even
        // with Lock-On (Fly also the ground moves); otherwise only Lock-On's user reaches it.
        if self.rules.generation == 2
            && let Some(hidden @ ("dig" | "fly")) = hiding
        {
            let id = data.id.as_str();
            let ground = matches!(id, "earthquake" | "magnitude" | "fissure");
            if hidden == "dig" && ground
                || hidden == "fly" && matches!(id, "gust" | "twister" | "thunder" | "whirlwind")
            {
                return false;
            }
            const OVERSIGHT: [&str; 8] = [
                "attract",
                "curse",
                "foresight",
                "meanlook",
                "mimic",
                "nightmare",
                "spiderweb",
                "transform",
            ];
            if hidden == "fly" && ground || OVERSIGHT.contains(&id) {
                return true;
            }
            return !self.locked_on(side, user, t);
        }
        // A Poison type's Toxic (gens 8 on); gen 7's `toxic` holder's onSourceInvulnerability
        // (priority 1, before the target's own handler). Helping Hand always reaches its target,
        // but in gen 4 (its hitStepInvulnerabilityEvent has no exception).
        if data.id == "helpinghand" && self.rules.generation >= 5
            || self.toxic_sure_hit(side, user, data)
            || self.st(side, user).volatiles.one_turn.has(OneTurn::TOXIC)
            || self.locked_on(side, user, t)
        {
            return false;
        }
        const IN_THE_AIR: [&str; 7] = [
            "gust",
            "twister",
            "skyuppercut",
            "thunder",
            "hurricane",
            "smackdown",
            "thousandarrows",
        ];
        let reaches: &[&str] = match hiding {
            Some("fly" | "bounce") => &IN_THE_AIR,
            Some("dig") => &["earthquake", "magnitude"],
            Some("dive") => &["surf", "whirlpool"],
            _ => &[],
        };
        let id = data.id.as_str();
        hiding.is_some() && !reaches.contains(&id) || sky && !IN_THE_AIR.contains(&id)
    }

    /// The target's evasion stage after its own ModifyBoost handlers: Foresight's and Miracle
    /// Eye's ignore a raised one.
    fn evasion_stage(&self, target: (usize, u8)) -> i32 {
        let state = self.st(target.0, target.1);
        let evasion = i32::from(state.boosts[6]);
        if state.volatiles.foresight || state.volatiles.miracle_eye {
            evasion.min(0)
        } else {
            evasion
        }
    }

    /// `ignoreEvasion`: Sacred Sword's and Darkest Lariat's, and Keen Eye's, Illuminate's (not
    /// gen 8's: data/mods/gen8/abilities.ts) and Mind's Eye's onModifyMove for their holder's
    /// moves (not a future move's delayed hit, which uses a copy of the move that ModifyMove
    /// never saw).
    pub(super) fn ignores_evasion(&self, side: usize, user: u8, data: &MoveData) -> bool {
        data.effects.ignore_evasion
            || !data.flags.has("futuremove")
                // (All three are breakable: before gen 8 a move that ignores abilities, Moongeist
                // Beam or Sunsteel Strike, suppresses its own user's too.)
                && match self.breakable_ability(side, user) {
                    // (Gen 5's Keen Eye has no onModifyMove: data/mods/gen5/abilities.ts.)
                    Ability::KeenEye => self.rules.generation >= 6,
                    Ability::MindsEye => true,
                    // (gen9predlc's Illuminate has no handlers.)
                    Ability::Illuminate => self.rules.generation >= 9 && !self.gen9_predlc(),
                    _ => false,
                }
    }

    /// `ModifyAccuracy` against one target, as the accuracy it sets (Wonder Skin's 50, for a
    /// Status move whose accuracy is a number) and a chained modifier: Wonder Skin (the target's,
    /// priority 10, breakable), Gravity's 6840/4096 (priority 0), the user's and the target's
    /// abilities and every live Victory Star (-1: 4506/4096 for its own side's moves), then the
    /// target's Bright Powder and the user's Wide Lens or Zoom Lens (priority -2). Their handlers
    /// are gathered whatever the accuracy, so a speed tie is shuffled even for a move that cannot
    /// miss.
    pub(super) fn accuracy_modifier(
        &mut self,
        side: usize,
        user: u8,
        target: (usize, u8),
        physical: bool,
        status_numeric: bool,
    ) -> (Option<u32>, calc::Modifier) {
        let mut handlers: Handlers<Option<calc::Modifier>> = Handlers::new();
        if self.st(target.0, target.1).ability == Ability::WonderSkin {
            handlers.push(self.handler(target, 10, sub_order::ABILITY, None));
        }
        let wonder_skin =
            status_numeric && self.breakable_ability(target.0, target.1) == Ability::WonderSkin;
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
                Ability::SnowCloak if weather.icy() => Some(3277),
                Ability::TangledFeet if self.st(target.0, target.1).volatiles.confusion > 0 => {
                    Some(2048)
                }
                _ => None,
            };
            handlers.push(self.handler(target, -1, sub_order::ABILITY, next));
        }
        for holder in (0..2).flat_map(|s| self.live_actives(s)) {
            if self.st(holder.0, holder.1).ability == Ability::VictoryStar {
                let next = (holder.0 == side
                    && self.ability(holder.0, holder.1) == Ability::VictoryStar)
                    .then_some(4506);
                handlers.push(self.handler(holder, -1, sub_order::ABILITY, next));
            }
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
        let modifier = handlers
            .into_iter()
            .filter_map(|h| h.effect)
            .fold(calc::MOD_1, calc::chain_modify);
        (wonder_skin.then_some(50), modifier)
    }

    /// runEvent('Accuracy') sorts its handlers before any returns: the target's Glaive Rush and
    /// Minimize volatiles and the user's Lock-On (all priority 0, sub-order 2), and No Guard's
    /// onAnyAccuracy from every active Pokémon with it, suppressed or not (sub-order 7); faster
    /// holder first, ties shuffled, whether or not a handler applies.
    pub(super) fn accuracy_event_ties(&mut self, side: usize, user: u8, target: (usize, u8)) {
        let (holder, user_state) = (self.st(target.0, target.1), self.st(side, user));
        let mut handlers: Handlers<()> = Handlers::new();
        for (present, owner) in [
            (holder.volatiles.glaive_rush, target),
            (
                holder.volatiles.assorted.minimize() && self.rules.generation >= 6,
                target,
            ),
            (user_state.volatiles.assorted.lock_on().0 > 0, (side, user)),
            (user_state.volatiles.lingering.micle() > 0, (side, user)),
            (
                user_state.volatiles.one_turn.has(OneTurn::TOXIC),
                (side, user),
            ),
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

    /// A Poison type's Toxic never misses (gens 8 on, built into the hit steps; gen 7's comes
    /// from its `toxic` volatile).
    fn toxic_sure_hit(&self, side: usize, user: u8, data: &MoveData) -> bool {
        self.rules.generation >= 8
            && data.id == "toxic"
            && self.types(side, user).contains(&Type::Poison)
    }

    /// No Guard's onAnyAccuracy (and onAnyInvulnerability): a move from or at its holder never
    /// misses. onAny handlers come only from Pokémon with HP, so a Self-Destruct user's (already
    /// at 0 HP) does not count.
    pub(super) fn no_guard(&self, side: usize, user: u8, target: (usize, u8)) -> bool {
        [(side, user), target]
            .iter()
            .any(|&(s, p)| self.mon(s, p).hp > 0 && self.has_ability(s, p, Ability::NoGuard))
    }

    /// Gen 2's moveHit refuses boosts at `target` when the user is locked on to it
    /// (`pokemon.volatiles['lockon'].source`) and it is semi-invulnerable.
    fn gen2_locked_on_hidden(&self, side: usize, user: u8, target: (usize, u8)) -> bool {
        self.rules.generation == 2
            && self.locked_on(side, user, target)
            && self.semi_invulnerable(target.0, target.1).is_some()
    }

    /// Lock-On's onSourceAccuracy: the user locked on to this target.
    pub(super) fn locked_on(&self, side: usize, user: u8, target: (usize, u8)) -> bool {
        let (turns, code) = self.st(side, user).volatiles.assorted.lock_on();
        turns > 0 && code == pokemon_code(target.0, target.1)
    }

    /// Minimize's onAccuracy: a move with the `minimize` flag always hits its holder.
    pub(super) fn minimized_for(&self, data: &MoveData, target: (usize, u8)) -> bool {
        // (Gen 5's minimize has no onAccuracy: data/mods/gen5/moves.ts.)
        self.rules.generation >= 6
            && data.flags.has("minimize")
            && self.st(target.0, target.1).volatiles.assorted.minimize()
    }

    /// The weather for a move's accuracy: Thunder's, Hurricane's and the storms' onModifyMove
    /// read the move's target's effectiveWeather once (Mega Sol makes it sun; see
    /// `move_accuracy_weather`), Blizzard's `field.isWeather`.
    pub(super) fn accuracy_weather(&self, data: &MoveData) -> Weather {
        if matches!(data.script, Script::RainAccuracy | Script::StormAccuracy) {
            self.move_accuracy_weather.base()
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
        if self.rules.generation == 2 {
            return self.gen2_accuracy_check(side, user, data, target, sure_hit);
        }
        if self.rules.generation <= 4 {
            return self.accuracy_check_gen4(side, user, data, physical, target, sure_hit);
        }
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
            // Nor a Dynamaxed target.
            if !hidden
                && (attacker.level < defender.level || immune || self.dynamaxed(target.0, target.1))
            {
                return false;
            }
            self.accuracy_event_ties(side, user, target);
            // glaiverush's onAccuracy: never misses its holder, with no roll; nor does Lock-On's,
            // nor No Guard's for its holder.
            if self.st(target.0, target.1).volatiles.glaive_rush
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
        let weather_hits = matches!(
            (data.script, self.accuracy_weather(data)),
            (Script::RainAccuracy | Script::StormAccuracy, Weather::Rain)
                | (Script::SnowAccuracy, Weather::Snow | Weather::Hail)
        );
        // `sure_hit`: Flash Fire made the move's accuracy `true` for the targets left.
        let move_accuracy = data.accuracy.filter(|_| !sure_hit);
        // ModifyAccuracy runs before the moves that skip the roll are let through.
        let status_numeric = data.category == Category::Status && move_accuracy.is_some();
        let (set_accuracy, modifier) =
            self.accuracy_modifier(side, user, target, physical, status_numeric);
        // Then, for a move whose accuracy is a number, ModifyBoost for the user's accuracy and
        // the target's evasion.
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
        if self.toxic_sure_hit(side, user, data) {
            return true;
        }
        // The Accuracy event (even for a move that cannot miss): glaiverush and Lock-On never
        // miss, nor do moves that stomp on a Minimized target. The user's `micleberry`
        // (onSourceAccuracy) ends whatever the accuracy, and makes a number 4915/4096 times
        // as high (applied with the event's other modifiers, after the stages).
        self.accuracy_event_ties(side, user, target);
        // Gen 7's `toxic` holder's onSourceAccuracy: true (the Micle Berry's still ends).
        let toxic = self.st(side, user).volatiles.one_turn.has(OneTurn::TOXIC);
        let micle = self.st(side, user).volatiles.lingering.micle() > 0;
        if micle {
            self.st_mut(side, user).volatiles.lingering.set_micle(0);
            self.reconcile_volatile_order();
        }
        // Telekinesis's onAccuracy (priority -1): any move but a one-hit KO hits its holder.
        if toxic
            || self.st(target.0, target.1).volatiles.glaive_rush
            || self.locked_on(side, user, target)
            || self.minimized_for(data, target)
            || self.no_guard(side, user, target)
            || self.st(target.0, target.1).volatiles.telekinesis > 0
        {
            return true;
        }
        let Some(accuracy) = move_accuracy else {
            return true;
        };
        // onModifyMove: Thunder and Hurricane never miss in rain and have 50% accuracy in sun;
        // Bleakwind Storm, Wildbolt Storm and Sandsear Storm never miss in rain; Blizzard never
        // misses in snow.
        let accuracy = match (data.script, self.accuracy_weather(data)) {
            (Script::RainAccuracy | Script::StormAccuracy, Weather::Rain)
            | (Script::SnowAccuracy, Weather::Snow | Weather::Hail) => {
                return true;
            }
            (Script::RainAccuracy, Weather::Sun) => 50,
            _ => set_accuracy.map_or(accuracy, |a| a as u8),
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
            self.evasion_stage(target)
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
        if micle {
            accuracy = calc::modify(accuracy, 4915);
        }
        let hit = self.rng.chance(accuracy, 100);
        // Blunder Policy (battle-actions' hitStepAccuracy, not for a one-hit KO): a miss uses
        // it up for +2 Speed (Battle.boost with no source).
        if !hit
            && self.item(side, user) == ItemEffect::BlunderPolicy
            && self.use_item_by((side, user), (side, user))
        {
            let mut boosts = [0; 7];
            boosts[4] = 2;
            self.boost_by((side, user), &boosts, None, BoostCause::Other);
        }
        hit
    }

    /// Gen 4's `hitStepAccuracy` (data/mods/gen4/scripts.ts) for one target: a one-hit KO by
    /// level (no type or Dynamax check); otherwise the stages first, in floating point (the
    /// table [1, 4/3, 5/3, 2, ...]), then ModifyAccuracy ([`Battle::modify_accuracy_gen4`]),
    /// then the Accuracy event, which a self-targeting status move does not skip.
    /// Gen 4's hitStepAccuracy (gens 2 and 3 run it for a future move's hit, through
    /// trySpreadMoveHit).
    pub(super) fn accuracy_check_gen4(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        physical: bool,
        target: (usize, u8),
        sure_hit: bool,
    ) -> bool {
        if data.effects.ohko.is_some() {
            let attacker = self.sheet(side, user).level;
            let defender = self.sheet(target.0, target.1).level;
            let mut accuracy = u32::from(data.accuracy.unwrap_or(30));
            if self.semi_invulnerable(target.0, target.1).is_none() {
                if attacker < defender {
                    return false;
                }
                accuracy = 30 + u32::from(attacker - defender);
            }
            self.accuracy_event_ties(side, user, target);
            if self.locked_on(side, user, target) || self.no_guard(side, user, target) {
                return true;
            }
            return self.rng.chance(accuracy, 100);
        }
        // onModifyMove: Thunder never misses in rain and has 50% accuracy in sun; Blizzard never
        // misses in hail (not gen 3's: data/mods/gen3/moves.ts deletes its onModifyMove).
        let mut accuracy = match (data.script, self.accuracy_weather(data)) {
            _ if sure_hit => None,
            (Script::RainAccuracy | Script::StormAccuracy, Weather::Rain) => None,
            (Script::SnowAccuracy, Weather::Snow | Weather::Hail) if self.rules.generation >= 4 => {
                None
            }
            (Script::RainAccuracy, Weather::Sun) => data.accuracy.map(|_| 50.0),
            _ => data.accuracy.map(f64::from),
        };
        if let Some(a) = &mut accuracy {
            let table = [1.0, 4.0 / 3.0, 5.0 / 3.0, 2.0, 7.0 / 3.0, 8.0 / 3.0, 3.0];
            self.unaware_ties((side, user));
            let boost = if self.unaware_ignores((side, user), target, true) {
                0
            } else {
                self.read_stage((side, user), i32::from(self.st(side, user).boosts[5]))
            };
            if boost > 0 {
                *a *= table[boost as usize];
            } else {
                *a /= table[boost.unsigned_abs() as usize];
            }
            if !self.ignores_evasion(side, user, data) {
                self.unaware_ties(target);
                let boost = if self.unaware_ignores((side, user), target, false) {
                    0
                } else {
                    self.read_stage(target, self.evasion_stage(target))
                };
                if boost > 0 {
                    *a /= table[boost as usize];
                } else if boost < 0 {
                    *a *= table[boost.unsigned_abs() as usize];
                }
            }
        }
        let accuracy = self.modify_accuracy_gen4(side, user, data, target, physical, accuracy);
        self.accuracy_event_ties(side, user, target);
        if self.locked_on(side, user, target) || self.no_guard(side, user, target) {
            return true;
        }
        let Some(accuracy) = accuracy else {
            return true;
        };
        // randomChance(accuracy, 100): r < accuracy for an integer roll r.
        self.rng
            .roll_below(100, accuracy.ceil().clamp(0.0, 100.0) as u32)
    }

    /// A stat stage as gen 4's ModifyBoost reads it: Simple's onModifyBoost doubles it (it
    /// changes stages as other abilities do), and the reader clamps it to ±6.
    pub(super) fn read_stage(&self, (side, pokemon): (usize, u8), stage: i32) -> i32 {
        let doubled =
            self.rules.generation <= 4 && self.breakable_ability(side, pokemon) == Ability::Simple;
        (if doubled { 2 * stage } else { stage }).clamp(-6, 6)
    }

    /// Gen 4's ModifyAccuracy (data/mods/gen4/abilities.ts, items.ts) on a floating-point
    /// accuracy (`None` for `true`), its handlers by priority: Compound Eyes 1.3 (9, chained:
    /// 5324/4096), Sand Veil in sandstorm and Snow Cloak in hail 0.8 (8, the target's,
    /// breakable: 3276/4096), Hustle 0.8 for a physical move (7), Tangled Feet 0.5 while its
    /// holder is confused (6), the target's Bright Powder and Lax Incense 0.9 times (5, returned
    /// at once), the user's Wide Lens 1.1 times and Zoom Lens 1.2 times after the target has
    /// moved (4), the user's Micle Berry volatile 1.2 times (3: it ends whatever the accuracy),
    /// Gravity's 6840/4096 (0). No two share a priority, so no ties. runEvent applies the
    /// chained modifier only to a whole number.
    pub(super) fn modify_accuracy_gen4(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
        physical: bool,
        accuracy: Option<f64>,
    ) -> Option<f64> {
        let micle = self.st(side, user).volatiles.lingering.micle() > 0;
        if micle {
            self.st_mut(side, user).volatiles.lingering.set_micle(0);
            self.reconcile_volatile_order();
        }
        let mut accuracy = accuracy?;
        let mut modifier = calc::MOD_1;
        let mut chain = |next| modifier = calc::chain_modify(modifier, next);
        // Gens 3 and 4 ignore no inactive Pokémon's ability (pokemon.ts ignoringAbility's
        // `gen >= 5`): a future move's user that has left still brings its Compound Eyes or
        // Hustle (its base ability; gen 4's too: found while porting gen 3), and one that fainted
        // in its position (doubles, no replacement) its own (gen3doublescustomgame 45150 battle
        // 73).
        let own = match self.slot_of(side, user) {
            None => self.sheet(side, user).ability,
            Some(_) if matches!(self.rules.generation, 3 | 4) && self.mon(side, user).fainted() => {
                self.st(side, user).ability
            }
            Some(_) => self.ability(side, user),
        };
        if own == Ability::CompoundEyes {
            chain(5324);
        }
        let weather = self.weather();
        let theirs = self.breakable_ability(target.0, target.1);
        if theirs == Ability::SandVeil && weather == Weather::Sand
            || theirs == Ability::SnowCloak && weather == Weather::Hail
        {
            chain(3276);
        }
        // Gen 3's Hustle goes by the move's type, status moves too (data/mods/gen3/abilities.ts:
        // its physical types; `move.type`, so typeless Struggle not, nor a future move's typeless
        // hit: the only accuracy check a future move makes).
        let hustled = if self.rules.generation <= 3 {
            data.script != Script::FutureSight
                && self
                    .move_type(side, user, data, data.id == "struggle")
                    .is_some_and(|t| !super::moves::gen3_special_type(t))
        } else {
            physical
        };
        if own == Ability::Hustle && hustled {
            chain(3276);
        }
        if theirs == Ability::TangledFeet && self.st(target.0, target.1).volatiles.confusion > 0 {
            chain(2048);
        }
        // (Gen 3's Lax Incense is 0.95: data/mods/gen3/items.ts.)
        if self.item(target.0, target.1) == ItemEffect::BrightPowder {
            let lax = self.rules.generation <= 3
                && self
                    .mon(target.0, target.1)
                    .item()
                    .is_some_and(|i| self.dex().item(i).id == "laxincense");
            // (Gen 2's takes 20, for a future move's hit: data/mods/gen2/items.ts.)
            if self.rules.generation == 2 {
                accuracy -= 20.0;
            } else {
                accuracy *= if lax { 0.95 } else { 0.9 };
            }
        }
        match self.item(side, user) {
            ItemEffect::WideLens => accuracy *= 1.1,
            ItemEffect::ZoomLens if !self.will_move(target.0, target.1) => accuracy *= 1.2,
            _ => {}
        }
        if micle {
            accuracy *= 1.2;
        }
        if self.field.gravity > 0 {
            chain(6840);
        }
        if modifier != calc::MOD_1 && accuracy >= 0.0 && accuracy == accuracy.trunc() {
            accuracy = f64::from(calc::modify(accuracy as u32, modifier));
        }
        Some(accuracy)
    }
}

/// Secret Power's secondary in a terrain (onModifyMove): 30% paralysis in Electric Terrain,
/// sleep in Grassy, -1 Special Attack in Misty, -1 Speed in Psychic; none (its own 30%
/// paralysis) without one.
fn secret_power_secondary(terrain: Terrain) -> Option<crate::dex::Secondary> {
    let mut secondary = crate::dex::Secondary {
        chance: Some(30),
        boosts: None,
        self_boosts: None,
        status: None,
        volatile_status: None,
    };
    let mut boosts = [0; 7];
    match terrain {
        Terrain::None => return None,
        Terrain::Electric => secondary.status = Some("par".into()),
        Terrain::Grassy => secondary.status = Some("slp".into()),
        Terrain::Misty => boosts[stat::SPA - 1] = -1,
        Terrain::Psychic => boosts[stat::SPE - 1] = -1,
    }
    if boosts != [0; 7] {
        secondary.boosts = Some(boosts);
    }
    Some(secondary)
}

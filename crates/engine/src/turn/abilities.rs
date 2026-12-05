//! Abilities: starting and ending them, suppression (`ignoringAbility`), Mold Breaker, and
//! the tie draws of ability handlers.

use super::*;

impl Battle {
    /// Psych Up's onHit and Costar's onStart: `user` copies `from`'s stat stages and its
    /// critical-hit volatiles, in place of its own. It removes its own, then adds `from`'s
    /// (Dragon Cheer first), so a kept one moves to the end of the order. Each volatile added runs
    /// addVolatile's Immunity and TryAddVolatile events (their sorts can draw: an Inner Focus user
    /// beside an equally fast Sweet Veil ally); nothing stops them.
    pub(super) fn copy_boosts_and_crit_volatiles(&mut self, user: (usize, u8), from: (usize, u8)) {
        let theirs = *self.st(from.0, from.1);
        let v = &theirs.volatiles.assorted;
        for (id, present) in [
            ("dragoncheer", v.dragon_cheer() > 0),
            ("focusenergy", v.focus_energy()),
        ] {
            if present {
                self.immunity_event(user);
                self.try_add_volatile_abilities(user, id);
            }
        }
        let mine = self.st_mut(user.0, user.1);
        mine.boosts = theirs.boosts;
        mine.volatiles.assorted.set_focus_energy(false);
        mine.volatiles.assorted.set_dragon_cheer(0);
        self.reconcile_volatile_order();
        self.st_mut(user.0, user.1)
            .volatiles
            .assorted
            .set_dragon_cheer(theirs.volatiles.assorted.dragon_cheer());
        self.reconcile_volatile_order();
        self.st_mut(user.0, user.1)
            .volatiles
            .assorted
            .set_focus_energy(theirs.volatiles.assorted.focus_energy());
        self.reconcile_volatile_order();
    }

    /// `suppressingAbility`: while a Mold Breaker Pokémon's move goes on (to the end of the
    /// action), the other Pokémon's breakable abilities (Simple, Insomnia) do nothing, as long as
    /// the Mold Breaker Pokémon is active (not fainted).
    pub(super) fn ability_broken(&self, side: usize, pokemon: u8) -> bool {
        let breaker = self.ability_breaker;
        breaker != 0 && breaker != pokemon_code(side, pokemon) && {
            let (s, p) = pokemon_from_code(breaker);
            self.slot_of(s, p).is_some() && !self.mon(s, p).fainted()
        }
    }

    /// Trace's onUpdate, while it is still looking: it copies the ability of a random adjacent
    /// foe whose ability can be traced (none with No Ability), which then Starts.
    pub(super) fn trace_update(&mut self, side: usize, pokemon: u8) {
        let state = self.st(side, pokemon);
        if !state.volatiles.assorted.trace_seek()
            || state.ability != Ability::Trace
            || state.volatiles.gastro_acid()
        {
            return;
        }
        let targets: Vec<(usize, u8)> = self
            .live_actives(1 - side)
            .into_iter()
            .filter(|&(s, p)| {
                let ability = self.st(s, p).ability;
                ability != Ability::NoAbility && !ability_flag(ability, "notrace")
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let (s, p) = targets[self.rng.sample(targets.len())];
        let ability = self.st(s, p).ability;
        self.set_ability((side, pokemon), ability);
    }

    /// Commander's onUpdate (also its onStart and onAnySwitchIn), in doubles, not between a
    /// switch-in and its runSwitch, and not while it or its ally is flagged to switch: a
    /// Tatsugiri beside a Dondozo (by base species) that is not commanded yet has its actions
    /// cancelled and goes inside it (`commanding`; the Dondozo `commanded`, from it); without
    /// such an ally (none with HP), `commanding` ends.
    pub(super) fn commander_update(&mut self, side: usize, pokemon: u8) {
        if self.active_per_side() != 2
            || self
                .queue
                .peek()
                .is_some_and(|a| a.kind == ActionKind::RunSwitch)
        {
            return;
        }
        let ally = self
            .live_actives(side)
            .into_iter()
            .find(|&(_, p)| p != pokemon);
        if self.mon(side, pokemon).switch_flag()
            || ally.is_some_and(|(s, p)| self.mon(s, p).switch_flag())
        {
            return;
        }
        let base = |b: &Battle, (s, p): (usize, u8)| {
            let dex = Dex::get();
            dex.species(b.mon(s, p).base_species(b.sheet(s, p)))
                .base_species
                .as_str()
        };
        let pair = ally
            .filter(|&a| base(self, (side, pokemon)) == "Tatsugiri" && base(self, a) == "Dondozo");
        let Some(ally) = pair else {
            if self.st(side, pokemon).volatiles.lingering.commanding() {
                self.st_mut(side, pokemon)
                    .volatiles
                    .lingering
                    .set_commanding(false);
                self.reconcile_volatile_order();
            }
            return;
        };
        // (With the ally alive, the onUpdate's other branch, ending `commanding` once the
        // Dondozo has fainted, cannot be reached.)
        if !self.st(side, pokemon).volatiles.lingering.commanding()
            && self.st(ally.0, ally.1).volatiles.lingering.commanded() == 0
        {
            self.queue.cancel(side as u8, pokemon);
            self.add_volatile((side, pokemon), "commanding", (side, pokemon));
            self.add_volatile(ally, "commanded", (side, pokemon));
        }
    }

    /// An ability's SwitchIn handler: Imposter transforms into the foe opposite; the others run
    /// their Start.
    pub(super) fn ability_switch_in(&mut self, side: usize, pokemon: u8) {
        if self.st(side, pokemon).ability != Ability::Imposter {
            self.ability_start(side, pokemon);
            return;
        }
        if self.st(side, pokemon).volatiles.gastro_acid() {
            return;
        }
        let slot = self.slot_of(side, pokemon).expect("switching in");
        let opposite = self.active_per_side() - 1 - slot;
        if let Some(target) = self.sides[1 - side].active[opposite] {
            self.transform_into((side, pokemon), (1 - side, target));
        }
    }

    /// `Pokemon.setAbility`: the old ability Ends, the new one Starts.
    pub(super) fn set_ability(&mut self, (side, pokemon): (usize, u8), ability: Ability) {
        self.ability_end(side, pokemon);
        self.st_mut(side, pokemon).ability = ability;
        self.renew_ability_state(side, pokemon);
        self.ability_start(side, pokemon);
    }

    /// An ability's End: Illusion's disguise drops; Cloud Nine's sorts for `WeatherChange`;
    /// Unburden's and Flash Fire's remove their volatiles.
    pub(super) fn ability_end(&mut self, side: usize, pokemon: u8) {
        match self.st(side, pokemon).ability {
            Ability::Illusion => {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_illusion(false);
            }
            // Cloud Nine's End marks it `ending` (no longer holding the weather off) before
            // eachEvent('WeatherChange').
            Ability::CloudNine => {
                self.st_mut(side, pokemon).ability_state = 1;
                self.weather_change();
            }
            Ability::Trace => {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_trace_seek(false);
            }
            Ability::Unburden => self.st_mut(side, pokemon).volatiles.set_unburden(false),
            // The champions mod's Flash Fire has no onEnd (7aa073fb2): `flashfire` stays until
            // its holder leaves the field.
            Ability::Opportunist => self.st_mut(side, pokemon).ability_data = 0,
            _ => {}
        }
        // A new ability gets a new effectState (Unnerve's onEnd clears `unnerved` too).
        let state = self.st_mut(side, pokemon);
        state.ability_state = 0;
        state.ability_data = 0;
    }

    /// An ability's Start (`onStart`, also run as its SwitchIn handler), unless it is
    /// suppressed.
    pub(super) fn ability_start(&mut self, side: usize, pokemon: u8) {
        if self.mon(side, pokemon).hp == 0 {
            return;
        }
        self.ability_start_any_hp(side, pokemon);
    }

    /// [`Battle::ability_start`] as skillSwap runs it: a singleEvent('Start') with no HP check,
    /// so a Pokémon the hit is knocking out still starts its new ability.
    pub(super) fn ability_start_any_hp(&mut self, side: usize, pokemon: u8) {
        let state = *self.st(side, pokemon);
        if state.volatiles.gastro_acid() {
            return;
        }
        let foe = 1 - side;
        match state.ability {
            // Intimidate: -1 Attack for each adjacent foe, except one behind a Substitute.
            // Supersweet Syrup (once a battle): -1 evasion the same way.
            Ability::Intimidate | Ability::SupersweetSyrup => {
                if state.ability == Ability::SupersweetSyrup {
                    if self.mon(side, pokemon).syrup_triggered() {
                        return;
                    }
                    self.mon_mut(side, pokemon).set_syrup_triggered();
                }
                let mut boosts = [0; 7];
                boosts[if state.ability == Ability::Intimidate {
                    0
                } else {
                    6
                }] = -1;
                let cause = if state.ability == Ability::Intimidate {
                    BoostCause::Intimidate
                } else {
                    BoostCause::Other
                };
                for target in self.live_actives(foe) {
                    if self.st(target.0, target.1).volatiles.substitute == 0 {
                        self.boost_by(target, &boosts, Some((side, pokemon)), cause);
                    }
                }
            }
            Ability::Drizzle => self.set_weather(Weather::Rain, (side, pokemon)),
            Ability::Drought => self.set_weather(Weather::Sun, (side, pokemon)),
            Ability::SandStream => self.set_weather(Weather::Sand, (side, pokemon)),
            Ability::SnowWarning => self.set_weather(Weather::Snow, (side, pokemon)),
            // Cloud Nine's Start runs eachEvent('WeatherChange').
            Ability::CloudNine => {
                self.weather_change();
            }
            // Forecast's and Mimicry's Start run their WeatherChange and TerrainChange handlers.
            Ability::Forecast => self.forecast(side, pokemon),
            Ability::Mimicry => self.mimicry(side, pokemon),
            // Unnerve's Start: from now on foes cannot eat berries.
            Ability::Unnerve => self.st_mut(side, pokemon).ability_state = 1,
            // Slow Start's onStart: its counter starts at 5.
            Ability::SlowStart => self.st_mut(side, pokemon).ability_state = 5,
            // Download's Start: +1 Special Attack if the foes' Defense (unmodified, with stages)
            // adds up to at least their Special Defense, else +1 Attack (if they have any Special
            // Defense: no foes, no boost).
            Ability::Download => {
                let (mut def, mut spd) = (0, 0);
                for (s, p) in self.live_actives(foe) {
                    def += self.unmodified_stat(s, p, stat::DEF);
                    spd += self.unmodified_stat(s, p, stat::SPD);
                }
                let mut raise = [0; 7];
                if def > 0 && def >= spd {
                    raise[2] = 1;
                } else if spd > 0 {
                    raise[0] = 1;
                } else {
                    return;
                }
                self.boost((side, pokemon), &raise, (side, pokemon));
            }
            // Costar's onStart: the holder copies its first ally's stages and critical-hit
            // volatiles (as Psych Up does), if it has an ally.
            Ability::Costar => {
                if let Some(&ally) = self.live_actives(side).iter().find(|&&(_, p)| p != pokemon) {
                    self.copy_boosts_and_crit_volatiles((side, pokemon), ally);
                }
            }
            // Supreme Overlord's Start counts the fainted teammates (up to 5), once.
            Ability::SupremeOverlord => {
                let fallen = self.sides[side].total_fainted.min(5);
                self.st_mut(side, pokemon).ability_state = fallen;
            }
            // Trace starts looking, unless an adjacent foe has No Ability, and looks at once.
            Ability::Trace => {
                let seek = !self
                    .live_actives(foe)
                    .iter()
                    .any(|&(s, p)| self.st(s, p).ability == Ability::NoAbility);
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_trace_seek(seek);
                self.trace_update(side, pokemon);
            }
            // Commander's onStart runs its onUpdate. (At a switch-in its onAnySwitchIn does
            // instead: an ability with one has no onStart run as its SwitchIn handler.)
            Ability::Commander => self.commander_update(side, pokemon),
            // Special Order (the Mega Tatsugiris'): +1 Special Attack.
            Ability::SpecialOrder => {
                let mut boosts = [0; 7];
                boosts[2] = 1;
                self.boost((side, pokemon), &boosts, (side, pokemon));
            }
            Ability::ElectricSurge => self.set_terrain(Terrain::Electric, (side, pokemon)),
            Ability::GrassySurge => self.set_terrain(Terrain::Grassy, (side, pokemon)),
            Ability::PsychicSurge => self.set_terrain(Terrain::Psychic, (side, pokemon)),
            // Screen Cleaner: the screens on both sides end.
            Ability::ScreenCleaner => {
                for s in &mut self.sides {
                    s.reflect = 0;
                    s.light_screen = 0;
                    s.aurora_veil = 0;
                }
            }
            // Hospitality: each adjacent ally heals a quarter of its max HP.
            Ability::Hospitality => {
                for ally in self.live_actives(side) {
                    if ally != (side, pokemon) {
                        let quarter = u32::from(self.mon(ally.0, ally.1).max_hp()) / 4;
                        self.heal(ally.0, ally.1, quarter);
                    }
                }
            }
            // Curious Medicine: each adjacent ally's stat stages are cleared.
            Ability::CuriousMedicine => {
                for ally in self.live_actives(side) {
                    if ally != (side, pokemon) {
                        self.st_mut(ally.0, ally.1).boosts = [0; 7];
                    }
                }
            }
            // Forewarn names the foes' strongest move (OHKO moves count as 150, Counter, Mirror
            // Coat and Metal Burst as 120, other attacks without a set power as 80), drawing one
            // of the ties.
            Ability::Forewarn => {
                let mut best = (1, 0);
                for target in self.live_actives(foe) {
                    for id in self.moves_of(target.0, target.1).into_iter().flatten() {
                        let data = Dex::get().move_data(id);
                        let mut power = u32::from(data.base_power);
                        if data.effects.ohko.is_some() {
                            power = 150;
                        }
                        if matches!(data.id.as_str(), "counter" | "metalburst" | "mirrorcoat") {
                            power = 120;
                        }
                        if power == 1 || power == 0 && data.category != Category::Status {
                            power = 80;
                        }
                        if power > best.0 {
                            best = (power, 1);
                        } else if power == best.0 {
                            best.1 += 1;
                        }
                    }
                }
                if best.1 > 0 {
                    self.rng.sample(best.1);
                }
            }
            _ => {}
        }
    }

    /// `hasAbility`: the Pokémon has the ability and it is not ignored (see [`Battle::ability`]).
    pub(super) fn has_ability(&self, side: usize, pokemon: u8, ability: Ability) -> bool {
        // [`Battle::ability`] is the slot's ability or none, so a slot with another ability
        // (nearly always) needs none of its checks.
        ability != Ability::NoAbility
            && self.slot_of(side, pokemon).is_some_and(|slot| {
                self.sides[side].slots[slot].ability == ability
                    && self.ability_in(side, slot, pokemon) == ability
            })
    }

    /// The ability whose handlers run (`ignoringAbility`: none while the Pokémon is not active,
    /// fainted included, or under Gastro Acid, which never lands on a `cantsuppress` ability;
    /// the `notransform` ones, Disguise, Zero to Hero and Hunger Switch, are ignored on a
    /// transformed Pokémon).
    pub(super) fn ability(&self, side: usize, pokemon: u8) -> Ability {
        // Not active: no ability (looked up once; `st` would look again).
        let Some(slot) = self.slot_of(side, pokemon) else {
            return Ability::NoAbility;
        };
        self.ability_in(side, slot, pokemon)
    }

    /// [`Battle::ability`] of the Pokémon in `slot` (the slot already looked up).
    pub(super) fn ability_in(&self, side: usize, slot: usize, pokemon: u8) -> Ability {
        let mon = self.mon(side, pokemon);
        let state = &self.sides[side].slots[slot];
        if matches!(
            state.ability,
            Ability::Disguise | Ability::ZeroToHero | Ability::HungerSwitch
        ) && state.transform.species.is_some()
            || state.volatiles.gastro_acid()
            || mon.fainted()
            || mon.revived_in_place()
        {
            Ability::NoAbility
        } else {
            state.ability
        }
    }

    /// Disguise still up: the ability is not broken and its holder is Mimikyu (not yet busted;
    /// Disguise does nothing for other species).
    pub(super) fn disguised(&self, side: usize, pokemon: u8) -> bool {
        self.breakable_ability(side, pokemon) == Ability::Disguise
            && Dex::get().species(self.species_of(side, pokemon)).id == "mimikyu"
    }

    /// The ability as a move's target meets it: while a Mold Breaker Pokémon's move goes on, the
    /// other Pokémon's breakable abilities do nothing (see [`Battle::ability_broken`]).
    pub(super) fn breakable_ability(&self, side: usize, pokemon: u8) -> Ability {
        if self.ability_broken(side, pokemon) {
            Ability::NoAbility
        } else {
            self.ability(side, pokemon)
        }
    }

    /// `runEvent('ModifyBoost')` for `pokemon`'s stats gathers Unaware's onAnyModifyBoost from
    /// every live active holder (suppressed or not), if `pokemon` is active (not fainted: a
    /// Future Sight user that left gathers none); equally fast holders tie, which draws a
    /// shuffle.
    pub(super) fn unaware_ties(&mut self, (side, pokemon): (usize, u8)) {
        if self.slot_of(side, pokemon).is_none() || self.mon(side, pokemon).fainted() {
            return;
        }
        let (holders, n) = self.unaware_holder_list();
        self.ability_handler_ties(&holders[..n]);
    }

    /// The live active Unaware holders [`Battle::unaware_ties`] gathers, with their count.
    fn unaware_holder_list(&self) -> ([(usize, u8); 2 * MAX_ACTIVE], usize) {
        let mut holders = [(0, 0); 2 * MAX_ACTIVE];
        let mut n = 0;
        if !self.sheet.unaware {
            return (holders, n);
        }
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                // The slot's state is its Pokémon's (`st` would find the slot again).
                let Some(p) = self.sides[s].active[slot] else {
                    continue;
                };
                // The ability first: it rules out nearly every Pokémon.
                let mon = self.mon(s, p);
                if self.sides[s].slots[slot].ability == Ability::Unaware
                    && mon.hp > 0
                    && !mon.fainted()
                {
                    holders[n] = (s, p);
                    n += 1;
                }
            }
        }
        (holders, n)
    }

    /// How many live active Unaware holders there are (see [`Battle::unaware_ties`]).
    pub(super) fn unaware_holders(&self) -> usize {
        self.unaware_holder_list().1
    }

    /// Unaware's onAnyModifyBoost while `user`'s move hits `target`: an Unaware `activeTarget`
    /// has the user's offensive stages (and accuracy) ignored (`offensive`), whichever target
    /// the stat is for (a Substitute's damage keeps the `activeTarget` the accuracy step left,
    /// which may be another target); the user's Unaware has the target's defensive stages (and
    /// evasion) ignored if the target is the `activeTarget` (which the accuracy and damage steps
    /// set to each target in turn). The holder needs HP (an onAny handler).
    pub(super) fn unaware_ignores(
        &self,
        user: (usize, u8),
        target: (usize, u8),
        offensive: bool,
    ) -> bool {
        if self.active_target == 0 {
            return false;
        }
        let active = pokemon_from_code(self.active_target);
        let holder = if offensive { active } else { user };
        // A Future Sight from a user no longer active runs no ModifyBoost handlers.
        user != active
            && (offensive || active == target)
            && self.slot_of(user.0, user.1).is_some()
            && self.mon(holder.0, holder.1).hp > 0
            && self.breakable_ability(holder.0, holder.1) == Ability::Unaware
    }

    /// Ties among equally fast holders of the same ability handler (gathered whether or not
    /// the ability is suppressed): the event's speed sort shuffles each group, fastest first.
    pub(super) fn ability_handler_ties(&mut self, holders: &[(usize, u8)]) {
        // Fewer than two handlers cannot tie.
        if holders.len() < 2 {
            return;
        }
        let mut handlers: Handlers<()> = holders
            .iter()
            .map(|&holder| self.handler(holder, 0, sub_order::ABILITY, ()))
            .collect();
        self.sort_handlers(&mut handlers);
    }
}

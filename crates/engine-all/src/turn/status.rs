//! Major status conditions: setting, curing, and what blocks them.

use super::*;

impl Battle {
    /// `Pokemon.trySetStatus` / `setStatus`: fails at 0 HP, off the field, with any existing status,
    /// or against a type immunity (Toxic checks poison immunity). Starts the status's counters.
    /// `runEvent('Immunity')`, which runStatusImmunity runs once the type check passes (for a
    /// status, a volatile, Yawn's sleep check, sandstorm damage): the Pokémon's onImmunity
    /// handlers (its ability's, Dig's or Dive's volatile, Magnet Rise's, Telekinesis's, the
    /// sun's). Only the volatiles can tie (conditions of the same Pokémon), which draws a
    /// shuffle; what each handler decides is checked where the event runs.
    pub(super) fn immunity_event(&mut self, (side, pokemon): (usize, u8)) {
        if self.mon(side, pokemon).fainted() {
            return;
        }
        let volatiles = self.st(side, pokemon).volatiles;
        let handlers = [
            matches!(self.semi_invulnerable(side, pokemon), Some("dig" | "dive")),
            volatiles.assorted.magnet_rise() > 0,
            volatiles.telekinesis > 0,
        ];
        self.tie_draw(handlers.iter().filter(|&&h| h).count());
    }

    /// `runStatusImmunity('powder')`: not for a fainted Pokémon or a Grass type; then the
    /// Immunity event, where Overcoat and Safety Goggles say no.
    pub(super) fn powder_affects(&mut self, target: (usize, u8)) -> bool {
        let (side, pokemon) = target;
        if self.mon(side, pokemon).fainted()
            || self
                .dex()
                .type_chart
                .immune_to_effect("powder", &self.types(side, pokemon))
        {
            return false;
        }
        self.immunity_event(target);
        // (Gen 5's Overcoat keeps out only the weather: data/mods/gen5/abilities.ts.)
        (self.breakable_ability(side, pokemon) != Ability::Overcoat || self.rules.generation <= 5)
            && self.item(side, pokemon) != ItemEffect::SafetyGoggles
    }

    pub(super) fn try_set_status(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
    ) -> bool {
        self.try_set_status_by(target, status, source, StatusEffect::Other)
    }

    /// `trySetStatus` from `source` by `effect` (see [`StatusEffect`]). A source with Corrosion
    /// poisons through the type immunity (and its Immunity event).
    pub(super) fn try_set_status_by(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
        effect: StatusEffect,
    ) -> bool {
        let (side, pokemon) = target;
        let mon = self.mon(side, pokemon);
        if mon.hp == 0
            || self.slot_of(side, pokemon).is_none()
            || mon.revived_in_place()
            || mon.status != Status::None
            || mon.fainted()
        {
            return false;
        }
        let immunity = if status == Status::Toxic {
            "psn"
        } else {
            status.showdown_id().expect("a real status")
        };
        let corrosion = matches!(status, Status::Poison | Status::Toxic)
            && self.has_ability(source.0, source.1, Ability::Corrosion);
        if !corrosion {
            let types = self.types(side, pokemon);
            if self.dex().type_chart.immune_to_effect(immunity, &types) {
                return false;
            }
            self.immunity_event(target);
        }
        // Sun's (and Desolate Land's) and Magma Armor's onImmunity: nothing freezes. (Cloud Nine
        // skips the weather's handlers altogether, so Mega Sol, whose sun only shows through
        // them, changes nothing.)
        if status == Status::Freeze
            && (self.weather_is_sun(target)
                || self.breakable_ability(side, pokemon) == Ability::MagmaArmor)
        {
            return false;
        }
        if !self.set_status_event(target, status, source, effect) {
            return false;
        }
        let champions = self.champions();
        let (time, stage) = match status {
            // Champions: a 1 in 3 chance to sleep for 2 turns, otherwise 3. The base game:
            // random(2, 5), 2 to 4.
            Status::Sleep if champions => ([2u8, 3, 3][self.rng.sample(3)], 0),
            // Gen 1's: random(1, 8), its `startTime` too (data/mods/gen1/conditions.ts).
            Status::Sleep if self.rules.generation == 1 => (self.rng.random_range(1, 8) as u8, 0),
            // Gen 2's: random(2, 8), 1 to 6 turns (data/mods/gen2/conditions.ts).
            Status::Sleep if self.rules.generation == 2 => (self.rng.random_range(2, 8) as u8, 0),
            // Gen 4's: random(2, 6), 1 to 4 turns (data/mods/gen4/conditions.ts).
            Status::Sleep if self.rules.generation <= 4 => (self.rng.random_range(2, 6) as u8, 0),
            Status::Sleep => (self.rng.random_range(2, 5) as u8, 0),
            // Champions: frozen for at most 3 turns (the base game counts nothing).
            Status::Freeze if champions => (3, 0),
            _ => (0, 0),
        };
        let gen4 = self.rules.generation <= 4;
        let gen1 = self.rules.generation == 1;
        let mon = self.mon_mut(side, pokemon);
        mon.status = status;
        mon.set_slept_by_foe(source.0 != side);
        mon.status_time = time;
        // (Gen 4's sleep has no `startTime`: only Rest's.)
        mon.status_start = if gen4 && !gen1 { 0 } else { time };
        mon.set_toxic_stage(stage);
        // Gen 2's tox onStart: residualdmg (added if missing), its counter at 0.
        if status == Status::Toxic && self.rules.generation == 2 {
            let v = &mut self.st_mut(side, pokemon).volatiles;
            let added = v.gen1_residual == 0;
            v.gen1_residual = 1;
            if added {
                self.reconcile_volatile_order();
            }
        }
        // Gen 4's bide onAfterSetStatus: sleep or freeze ends Bide (not gen 1's Bide, and gen
        // 3's has none: data/mods/gen3/moves.ts).
        if self.rules.generation == 4
            && matches!(status, Status::Sleep | Status::Freeze)
            && self.slot_of(side, pokemon).is_some()
        {
            self.st_mut(side, pokemon).volatiles.bide = Default::default();
        }
        // slp's onStart ends Nightmare.
        if status == Status::Sleep && self.slot_of(side, pokemon).is_some() {
            self.st_mut(side, pokemon).volatiles.nightmare = false;
        }
        // frz's onStart: a frozen Shaymin-Sky becomes Shaymin for good (formeChange, permanent:
        // its stats, types and ability, Natural Cure).
        if status == Status::Freeze
            && self.dex().species(self.species_of(side, pokemon)).id == "shayminsky"
            && self.dex().species(self.sheet(side, pokemon).species).id == "shayminsky"
        {
            self.mon_mut(side, pokemon).set_forme_changed();
            let base = self
                .mon(side, pokemon)
                .base_species(self.dex(), self.sheet(side, pokemon));
            let stats = self.species_stats(side, pokemon, base);
            let state = self.st_mut(side, pokemon);
            state.stats.copy_from_slice(&stats[stat::ATK..=stat::SPE]);
            state.speed = stats[stat::SPE] as i16;
            state.set_types = [0, 0];
            state.added_type = 0;
            state.removed_types = 0;
            self.set_ability((side, pokemon), Ability::NaturalCure);
        }
        self.after_set_status((side, pokemon), status, source, effect);
        true
    }

    /// The AfterSetStatus event, sorted (equally fast holders tie): the target's Synchronize
    /// gives the source of another Pokémon's status (not sleep or freezing, not Toxic Spikes')
    /// the same status; each live active Poison Puppeteer's onAnyAfterSetStatus (gathered
    /// suppressed or not) confuses another Pokémon its holder, a Pecharunt, poisoned with a
    /// move (Baneful Bunker's poison names the move; Toxic Spikes' is not a move, and nothing
    /// else a Pecharunt with the ability causes could poison); then (priority -1) the target's
    /// Lum Berry is eaten at once.
    pub(super) fn after_set_status(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
        effect: StatusEffect,
    ) {
        #[derive(Clone, Copy)]
        enum AfterSetStatus {
            Synchronize,
            PoisonPuppeteer((usize, u8)),
        }
        let (side, pokemon) = target;
        let mut handlers: Handlers<AfterSetStatus> = Handlers::new();
        if self.st(side, pokemon).ability == Ability::Synchronize {
            let sync = AfterSetStatus::Synchronize;
            handlers.push(self.handler(target, 0, sub_order::ABILITY, sync));
        }
        for s in [side, 1 - side] {
            for holder in self.live_actives(s) {
                if self.st(holder.0, holder.1).ability == Ability::PoisonPuppeteer {
                    let puppeteer = AfterSetStatus::PoisonPuppeteer(holder);
                    handlers.push(self.handler(holder, 0, sub_order::ABILITY, puppeteer));
                }
            }
        }
        self.sort_handlers(&mut handlers);
        for h in handlers {
            match h.effect {
                AfterSetStatus::Synchronize => {
                    if self.ability(side, pokemon) == Ability::Synchronize
                        && source != target
                        && effect != StatusEffect::ToxicSpikes
                        && !matches!(status, Status::Sleep | Status::Freeze)
                    {
                        // Gen 4's passes on bad poison as poison.
                        let status = if self.rules.generation <= 4 && status == Status::Toxic {
                            Status::Poison
                        } else {
                            status
                        };
                        self.try_set_status(source, status, target);
                    }
                }
                AfterSetStatus::PoisonPuppeteer(holder) => {
                    if self.ability(holder.0, holder.1) == Ability::PoisonPuppeteer
                        && source == holder
                        && target != holder
                        && effect == StatusEffect::Other
                        && matches!(status, Status::Poison | Status::Toxic)
                        && self
                            .dex()
                            .species(self.sheet(holder.0, holder.1).species)
                            .base_species
                            == "Pecharunt"
                    {
                        self.add_volatile_from(target, "confusion", holder, "poisonpuppeteer");
                    }
                }
            }
        }
        if self.item(side, pokemon) == ItemEffect::Berry(Berry::Lum) {
            self.eat_item(side, pokemon, false);
        }
    }

    /// `runEvent('SetStatus')`: whether `status` may be set on `target`. The handlers are sorted
    /// first (equally fast holders tie): the target's ability's onSetStatus (Insomnia and Vital
    /// Spirit stop sleep, Limber paralysis, Immunity poison, Leaf Guard any status in sun,
    /// Purifying Salt and Comatose any, Water Bubble, Thermal Exchange and Water Veil burns,
    /// Pastel Veil poison); Safeguard's (a status from another Pokémon, unless a foe's move
    /// infiltrates, or Yawn's: `yawn`); the terrain's (Misty Terrain any status, Electric
    /// Terrain sleep, on a grounded Pokémon); each uproar's onAnySetStatus (sleep; from
    /// a holder with HP: onAny handlers come from `allies()` and `foes()`); and
    /// onAllySetStatus from the target and its ally: Sweet Veil (sleep), Flower Veil (any
    /// status from another Pokémon on a Grass type, not Yawn's sleep)
    /// and Pastel Veil (poison; a holder's own two handlers tie); and Sleep Clause Mod's (a foe
    /// cannot put a second Pokémon of the side to sleep while one it, or no ally, put to sleep
    /// still sleeps with HP), gathered last for every status, a rule's handler with no speed
    /// that ties with the terrain's.
    pub(super) fn set_status_event(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
        effect: StatusEffect,
    ) -> bool {
        let yawn = effect == StatusEffect::Yawn;
        #[derive(Clone, Copy)]
        enum SetStatus {
            Ability,
            Safeguard,
            Terrain,
            Uproar,
            Veil(usize, u8),
            SleepClause,
            FreezeClause,
        }
        let (side, pokemon) = target;
        let mut handlers: Handlers<SetStatus> = Handlers::new();
        if matches!(
            self.st(side, pokemon).ability,
            Ability::Insomnia
                | Ability::VitalSpirit
                | Ability::Limber
                | Ability::Immunity
                | Ability::LeafGuard
                | Ability::PurifyingSalt
                | Ability::WaterBubble
                | Ability::ThermalExchange
                | Ability::ShieldsDown
                | Ability::WaterVeil
                | Ability::PastelVeil
                | Ability::Comatose
        ) || self.rules.generation <= 4 && self.st(side, pokemon).ability == Ability::MagicGuard
        {
            handlers.push(self.handler(target, 0, sub_order::ABILITY, SetStatus::Ability));
        }
        if self.sides[side].safeguard > 0 {
            handlers.push(Handler::unheld(
                0,
                sub_order::SIDE_CONDITION,
                SetStatus::Safeguard,
            ));
        }
        if matches!(self.field.terrain, Terrain::Misty | Terrain::Electric) {
            handlers.push(Handler::unheld(0, sub_order::TERRAIN, SetStatus::Terrain));
        }
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[s].active[slot]
                    && self.mon(s, p).hp > 0
                    && self.sides[s].slots[slot].volatiles.rampage.uproar() > 0
                {
                    handlers.push(self.handler((s, p), 0, sub_order::CONDITION, SetStatus::Uproar));
                }
            }
        }
        for (s, p) in self.live_actives(side) {
            if matches!(
                self.st(s, p).ability,
                Ability::SweetVeil | Ability::FlowerVeil | Ability::PastelVeil
            ) {
                handlers.push(self.handler((s, p), 0, sub_order::ABILITY, SetStatus::Veil(s, p)));
            }
        }
        if self.rules.battle_rules.has("sleepclausemod") {
            handlers.push(Handler::unheld(
                0,
                sub_order::FIELD_CONDITION,
                SetStatus::SleepClause,
            ));
        }
        // Freeze Clause Mod's onSetStatus (a rule's, as Sleep Clause's: with both, they tie):
        // no freeze from a foe while one of the side's Pokémon is frozen.
        if self.rules.battle_rules.has("freezeclausemod") {
            handlers.push(Handler::unheld(
                0,
                sub_order::FIELD_CONDITION,
                SetStatus::FreezeClause,
            ));
        }
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            let stops = match h.effect {
                // Comatose's onSetStatus stops every status (not breakable).
                SetStatus::Ability if self.ability(side, pokemon) == Ability::Comatose => true,
                SetStatus::Ability => match (status, self.breakable_ability(side, pokemon)) {
                    (Status::Sleep, Ability::Insomnia | Ability::VitalSpirit)
                    | (Status::Paralysis, Ability::Limber)
                    | (Status::Poison | Status::Toxic, Ability::Immunity)
                    | (_, Ability::PurifyingSalt)
                    | (Status::Poison | Status::Toxic, Ability::PastelVeil)
                    | (
                        Status::Burn,
                        Ability::WaterBubble | Ability::ThermalExchange | Ability::WaterVeil,
                    ) => true,
                    // Gen 4's lets Rest through (data/mods/gen4/abilities.ts).
                    (_, Ability::LeafGuard) => {
                        self.weather_is_sun(target)
                            && !(self.rules.generation <= 4 && effect == StatusEffect::Rest)
                    }
                    // Gen 4's Magic Guard stops Toxic Spikes' poison.
                    (_, Ability::MagicGuard) => {
                        self.rules.generation <= 4 && effect == StatusEffect::ToxicSpikes
                    }
                    // Shields Down's onSetStatus (not breakable): no status on Minior-Meteor.
                    _ => {
                        self.ability(side, pokemon) == Ability::ShieldsDown
                            && self.minior_meteor(side, pokemon)
                    }
                },
                SetStatus::Safeguard => {
                    !yawn && source != target && !self.infiltrates(source, side)
                }
                SetStatus::Terrain => {
                    let terrain = self.field.terrain;
                    (terrain == Terrain::Misty
                        || terrain == Terrain::Electric && status == Status::Sleep)
                        && self.terrain_grounded(side, pokemon)
                }
                SetStatus::Uproar => status == Status::Sleep,
                SetStatus::Veil(s, p) => match self.breakable_ability(s, p) {
                    Ability::SweetVeil => status == Status::Sleep,
                    Ability::PastelVeil => matches!(status, Status::Poison | Status::Toxic),
                    Ability::FlowerVeil => {
                        !yawn
                            && source != target
                            && self.types(side, pokemon).contains(&Type::Grass)
                    }
                    _ => false,
                },
                SetStatus::FreezeClause => {
                    status == Status::Freeze
                        && source.0 != side
                        && self.sides[side].team[..usize::from(self.sides[side].team_size)]
                            .iter()
                            .any(|m| m.status == Status::Freeze)
                }
                SetStatus::SleepClause => {
                    status == Status::Sleep
                        && source.0 != side
                        && self.sides[side].team[..usize::from(self.sides[side].team_size)]
                            .iter()
                            .any(|m| m.hp > 0 && m.status == Status::Sleep && m.slept_by_foe())
                }
            };
            if stops {
                return false;
            }
        }
        true
    }

    /// `Pokemon.cureStatus` / `clearStatus`.
    pub(super) fn clear_status(&mut self, side: usize, pokemon: u8) -> bool {
        let mon = self.mon_mut(side, pokemon);
        if mon.hp == 0 || mon.status == Status::None {
            return false;
        }
        // Waking ends Nightmare.
        let asleep = mon.status == Status::Sleep;
        mon.status = Status::None;
        mon.status_time = 0;
        mon.status_start = 0;
        mon.set_toxic_stage(0);
        if asleep && self.slot_of(side, pokemon).is_some() {
            self.st_mut(side, pokemon).volatiles.nightmare = false;
            self.reconcile_volatile_order();
        }
        true
    }
}

/// The effect setting a status, where a handler singles it out (`trySetStatus`'s
/// `sourceEffect`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum StatusEffect {
    /// A move, an item or an ability no handler singles out.
    Other,
    /// Toxic Spikes' poison, which Synchronize does not pass on.
    ToxicSpikes,
    /// Yawn's sleep, which Safeguard and Flower Veil let through.
    Yawn,
    /// A secondary's own onHit (Tri Attack's, Dire Claw's): not a Move, so an Infiltrator's
    /// status does not get past Safeguard and Poison Puppeteer does not confuse.
    Secondary,
    /// Rest's sleep, which gen 4's Leaf Guard lets through.
    Rest,
}

//! Major status conditions: setting, curing, and what blocks them.

use super::*;

impl Battle {
    /// `Pokemon.trySetStatus` / `setStatus`: fails at 0 HP, off the field, with any existing status,
    /// or against a type immunity (Toxic checks poison immunity). Starts the status's counters.
    /// `runEvent('Immunity')`, which runStatusImmunity runs once the type check passes (for a
    /// status, a volatile, Yawn's sleep check, sandstorm damage): the Pokémon's onImmunity
    /// handlers (its ability's, Dig's or Dive's volatile, Magnet Rise's, the sun's). Only the two
    /// volatiles can tie (both conditions of the same Pokémon), which draws a shuffle; what each
    /// handler decides is checked where the event runs.
    pub(super) fn immunity_event(&mut self, (side, pokemon): (usize, u8)) {
        if self.mon(side, pokemon).fainted() {
            return;
        }
        if matches!(self.semi_invulnerable(side, pokemon), Some("dig" | "dive"))
            && self.st(side, pokemon).volatiles.assorted.magnet_rise() > 0
        {
            self.tie_draw(2);
        }
    }

    /// `runStatusImmunity('powder')`: not for a fainted Pokémon or a Grass type; then the
    /// Immunity event, where Overcoat says no.
    pub(super) fn powder_affects(&mut self, target: (usize, u8)) -> bool {
        let (side, pokemon) = target;
        if self.mon(side, pokemon).fainted()
            || Dex::get()
                .type_chart
                .immune_to_effect("powder", &self.types(side, pokemon))
        {
            return false;
        }
        self.immunity_event(target);
        self.breakable_ability(side, pokemon) != Ability::Overcoat
    }

    pub(super) fn try_set_status(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
    ) -> bool {
        self.try_set_status_by(target, status, source, false)
    }

    /// `trySetStatus` from `source`; `hazard` for Toxic Spikes (whose status Synchronize does
    /// not pass on). A source with Corrosion poisons through the type immunity (and its
    /// Immunity event).
    pub(super) fn try_set_status_by(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
        hazard: bool,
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
            if Dex::get().type_chart.immune_to_effect(immunity, &types) {
                return false;
            }
            self.immunity_event(target);
        }
        // Sun's and Magma Armor's onImmunity: nothing freezes. (Cloud Nine skips the weather's
        // handlers altogether, so Mega Sol, whose sun only shows through them, changes nothing.)
        if status == Status::Freeze
            && (self.weather() == Weather::Sun
                || self.breakable_ability(side, pokemon) == Ability::MagmaArmor)
        {
            return false;
        }
        if !self.set_status_event(target, status, source) {
            return false;
        }
        let (time, stage) = match status {
            // Champions: a 1 in 3 chance to sleep for 2 turns, otherwise 3.
            Status::Sleep => ([2u8, 3, 3][self.rng.sample(3)], 0),
            // Champions: frozen for at most 3 turns.
            Status::Freeze => (3, 0),
            _ => (0, 0),
        };
        let mon = self.mon_mut(side, pokemon);
        mon.status = status;
        mon.status_time = time;
        mon.status_start = time;
        mon.set_toxic_stage(stage);
        self.after_set_status((side, pokemon), status, source, hazard);
        true
    }

    /// The AfterSetStatus event, the target's handlers: its Synchronize gives the source of
    /// another Pokémon's status (not sleep or freezing, not Toxic Spikes') the same status;
    /// then its Lum Berry is eaten at once.
    pub(super) fn after_set_status(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
        hazard: bool,
    ) {
        let (side, pokemon) = target;
        if self.ability(side, pokemon) == Ability::Synchronize
            && source != target
            && !hazard
            && !matches!(status, Status::Sleep | Status::Freeze)
        {
            self.try_set_status(source, status, target);
        }
        if self.item(side, pokemon) == ItemEffect::Berry(Berry::Lum) {
            self.eat_item(side, pokemon, false);
        }
    }

    /// `runEvent('SetStatus')`: whether `status` may be set on `target`. The handlers are sorted
    /// first (equally fast holders tie): the target's ability's onSetStatus (Insomnia and Vital
    /// Spirit stop sleep, Limber paralysis, Immunity poison, Leaf Guard any status in sun,
    /// Purifying Salt any, Water Bubble and Thermal Exchange burns); Safeguard's (a status from
    /// another Pokémon, unless a foe's move infiltrates); the terrain's (Misty Terrain any status,
    /// Electric Terrain sleep, on a grounded Pokémon); each uproar's onAnySetStatus (sleep; from
    /// a holder with HP: onAny handlers come from `allies()` and `foes()`); and
    /// onAllySetStatus from the target and its ally: Sweet Veil (sleep) and Flower Veil (any
    /// status from another Pokémon on a Grass type; Yawn's sleep counts as self-inflicted here).
    pub(super) fn set_status_event(
        &mut self,
        target: (usize, u8),
        status: Status,
        source: (usize, u8),
    ) -> bool {
        #[derive(Clone, Copy)]
        enum SetStatus {
            Ability,
            Safeguard,
            Terrain,
            Uproar,
            Veil(usize, u8),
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
                | Ability::WaterVeil
        ) {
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
            handlers.push(Handler::unheld(
                0,
                sub_order::FIELD_CONDITION,
                SetStatus::Terrain,
            ));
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
                Ability::SweetVeil | Ability::FlowerVeil
            ) {
                handlers.push(self.handler((s, p), 0, sub_order::ABILITY, SetStatus::Veil(s, p)));
            }
        }
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            let stops = match h.effect {
                SetStatus::Ability => match (status, self.breakable_ability(side, pokemon)) {
                    (Status::Sleep, Ability::Insomnia | Ability::VitalSpirit)
                    | (Status::Paralysis, Ability::Limber)
                    | (Status::Poison | Status::Toxic, Ability::Immunity)
                    | (_, Ability::PurifyingSalt)
                    | (
                        Status::Burn,
                        Ability::WaterBubble | Ability::ThermalExchange | Ability::WaterVeil,
                    ) => true,
                    (_, Ability::LeafGuard) => self.weather() == Weather::Sun,
                    _ => false,
                },
                SetStatus::Safeguard => source != target && !self.infiltrates(source, side),
                SetStatus::Terrain => {
                    let terrain = self.field.terrain;
                    (terrain == Terrain::Misty
                        || terrain == Terrain::Electric && status == Status::Sleep)
                        && self.terrain_grounded(side, pokemon)
                }
                SetStatus::Uproar => status == Status::Sleep,
                SetStatus::Veil(s, p) => match self.breakable_ability(s, p) {
                    Ability::SweetVeil => status == Status::Sleep,
                    Ability::FlowerVeil => {
                        source != target && self.types(side, pokemon).contains(&Type::Grass)
                    }
                    _ => false,
                },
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
        mon.status = Status::None;
        mon.status_time = 0;
        mon.status_start = 0;
        mon.set_toxic_stage(0);
        true
    }
}

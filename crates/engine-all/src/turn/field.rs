//! Field state and Pokémon types: weather, terrain, grounding, Wonder Room.

use super::*;

impl Battle {
    /// `Field.setTerrain` from a move: fails if that terrain is already up; otherwise it lasts 5
    /// turns, and `eachEvent('TerrainChange')` sorts the active Pokémon.
    pub(super) fn set_terrain(&mut self, terrain: Terrain, setter: (usize, u8)) {
        if self.field.terrain == terrain {
            return;
        }
        self.field.terrain = terrain;
        // durationCallback: 8 turns from a setter holding Terrain Extender.
        self.field.terrain_turns = if self.item(setter.0, setter.1) == ItemEffect::TerrainExtender {
            8
        } else {
            5
        };
        self.terrain_change();
    }

    /// `runEvent('SideConditionStart')` once a side condition has started on `side` (not
    /// restarted: a further layer of Spikes runs none): the side's active Pokémon's handlers,
    /// Wind Power's and Wind Rider's (gathered suppressed or not), by speed (equally fast ones
    /// tie and draw a shuffle, whatever the condition). For Tailwind, Wind Power gives its
    /// holder `charge` and Wind Rider +1 Attack. A fainted Pokémon still in its slot is
    /// gathered too (side.active), with its base ability and stored Speed (clearVolatile's
    /// setSpecies): its handler does nothing (not active), but it can tie with the other's.
    pub(super) fn side_condition_start(&mut self, side: usize, tailwind: bool) {
        let mut handlers: Handlers<(usize, u8)> = Handlers::new();
        for slot in 0..self.active_per_side() {
            if let Some(p) = self.sides[side].active[slot]
                && matches!(
                    self.st(side, p).ability,
                    Ability::WindPower | Ability::WindRider
                )
            {
                handlers.push(self.handler((side, p), 0, sub_order::ABILITY, (side, p)));
            }
        }
        if handlers.is_empty() {
            return;
        }
        self.sort_handlers(&mut handlers);
        if !tailwind {
            return;
        }
        for h in handlers {
            let holder = h.effect;
            // (addVolatile and boost do nothing at 0 HP, fainted or waiting to faint.)
            if self.mon(holder.0, holder.1).hp == 0 {
                continue;
            }
            match self.ability(holder.0, holder.1) {
                Ability::WindPower => {
                    self.add_volatile_from(holder, "charge", holder, "windpower");
                }
                // Wind Rider is breakable: a Mold Breaker's Tailwind leaves it alone.
                Ability::WindRider
                    if self.breakable_ability(holder.0, holder.1) == Ability::WindRider =>
                {
                    let mut boosts = [0; 7];
                    boosts[0] = 1;
                    self.boost(holder, &boosts, holder);
                }
                _ => {}
            }
        }
    }

    /// `addSideCondition` for an entry hazard on `side`, then SideConditionStart if it started
    /// (see [`Battle::side_condition_start`]). Returns whether it started or gained a layer.
    pub(super) fn add_hazard(&mut self, side: usize, hazard: Hazard) -> bool {
        let new = !self.sides[side].hazards.has(hazard);
        // Gen 2's Spikes have no onSideRestart: one layer, and a second fails.
        if !new && self.rules.generation == 2 {
            return false;
        }
        let added = self.sides[side].hazards.add(hazard);
        if new {
            self.side_condition_start(side, false);
        }
        added
    }

    /// `eachEvent('TerrainChange')`: each active Pokémon in speed order, its ability's handler
    /// (Mimicry, Quark Drive), then its item's (a seed of the new terrain is used up).
    pub(super) fn terrain_change(&mut self) {
        let (order, n) = self.each_event();
        for &(s, p) in &order[..n] {
            self.mimicry(s, p);
            if self.st(s, p).ability == Ability::QuarkDrive {
                self.paradox_change(s, p);
            }
            self.seed(s, p);
        }
    }

    /// Protosynthesis's onWeatherChange and Quark Drive's onTerrainChange: in sun (Electric
    /// Terrain), by `isWeather` and `isTerrain`, the holder gets the ability's volatile;
    /// otherwise it loses one that Booster Energy did not start (gen9dlc1's Protosynthesis: unless
    /// the field's weather is sun, suppressed or not).
    pub(super) fn paradox_change(&mut self, side: usize, pokemon: u8) {
        let (on, off, id) = match self.ability(side, pokemon) {
            Ability::Protosynthesis => {
                let on = self.weather() == Weather::Sun;
                let off = !on && !(self.gen9_predlc() && self.field.weather == Weather::Sun);
                (on, off, "protosynthesis")
            }
            Ability::QuarkDrive => {
                let on = self.field.terrain == Terrain::Electric;
                (on, !on, "quarkdrive")
            }
            _ => return,
        };
        let paradox = self.st(side, pokemon).volatiles.paradox;
        if on {
            self.add_volatile((side, pokemon), id, (side, pokemon));
        } else if off && paradox != 0 && paradox & crate::battle::Volatiles::PARADOX_BOOSTER == 0 {
            self.st_mut(side, pokemon).volatiles.paradox = 0;
            self.reconcile_volatile_order();
        }
    }

    /// Flower Gift's onWeatherChange: an active Cherrim (by base species, not transformed) with
    /// HP takes its Sunshine forme in sun (`effectiveWeather`), its base forme otherwise. Flower
    /// Gift is breakable: a Mold Breaker's Sunny Day leaves it as it is.
    pub(super) fn flower_gift(&mut self, side: usize, pokemon: u8) {
        if self.breakable_ability(side, pokemon) != Ability::FlowerGift
            || self.st(side, pokemon).transform.species.is_some()
            || self.mon(side, pokemon).hp == 0
        {
            return;
        }
        let dex = self.dex();
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        if dex.species(base).base_species != "Cherrim" {
            return;
        }
        let sunshine = dex.species(self.species_of(side, pokemon)).id == "cherrimsunshine";
        let forme = match (self.weather_is_sun((side, pokemon)), sunshine) {
            (true, false) => "cherrimsunshine",
            (false, true) => "cherrim",
            _ => return,
        };
        let forme = dex
            .species_id(forme)
            .expect("Cherrim's formes are in the dex");
        self.forme_change(side, pokemon, forme);
    }

    /// Mimicry's onTerrainChange: the holder's types become the terrain's (Electric, Grass,
    /// Fairy, Psychic), or its base species' without one (`setType`, unless they already are).
    pub(super) fn mimicry(&mut self, side: usize, pokemon: u8) {
        if self.ability(side, pokemon) != Ability::Mimicry {
            return;
        }
        let types: Vec<Type> = match self.field.terrain {
            Terrain::Electric => vec![Type::Electric],
            Terrain::Grassy => vec![Type::Grass],
            Terrain::Misty => vec![Type::Fairy],
            Terrain::Psychic => vec![Type::Psychic],
            Terrain::None => {
                let base = self
                    .mon(side, pokemon)
                    .base_species(self.dex(), self.sheet(side, pokemon));
                self.dex().species(base).types.clone()
            }
        };
        if self.types(side, pokemon).to_vec() != types {
            let _ = self.set_types(side, pokemon, &types);
        }
    }

    /// `eachEvent('WeatherChange')`: each active Pokémon in speed order; Forecast's,
    /// Protosynthesis's and Flower Gift's handlers.
    pub(super) fn weather_change(&mut self) {
        self.weather_change_from(false);
    }

    /// [`Battle::weather_change`], from a weather suppressor's Start or End (Cloud Nine, Air
    /// Lock: `suppressWeather`), which Ice Face's handler ignores.
    pub(super) fn weather_change_from(&mut self, suppressor: bool) {
        let (order, n) = self.each_event();
        for &(s, p) in &order[..n] {
            if !suppressor {
                self.ice_face_restore(s, p);
            }
            self.forecast(s, p);
            if self.st(s, p).ability == Ability::Protosynthesis {
                self.paradox_change(s, p);
            }
            self.flower_gift(s, p);
        }
    }

    /// Forecast's onWeatherChange: a Castform (not transformed) takes the forme of the weather
    /// in effect (`effectiveWeather`), or its base forme without one.
    pub(super) fn forecast(&mut self, side: usize, pokemon: u8) {
        if self.ability(side, pokemon) != Ability::Forecast
            || self.st(side, pokemon).transform.species.is_some()
        {
            return;
        }
        let dex = self.dex();
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        if dex.species(base).base_species != "Castform" {
            return;
        }
        let forme = match self.weather_of((side, pokemon), false).base() {
            Weather::Sun => "castformsunny",
            Weather::Rain => "castformrainy",
            Weather::Snow | Weather::Hail => "castformsnowy",
            _ => "castform",
        };
        let forme = dex
            .species_id(forme)
            .expect("Castform's formes are in the dex");
        if self.species_of(side, pokemon) != forme {
            self.forme_change(side, pokemon, forme);
        }
    }

    /// A seed's onStart (as a SwitchIn handler) and onTerrainChange: in its terrain, it is used
    /// up for +1 Defense (Electric, Grassy) or Special Defense (Misty, Psychic).
    pub(super) fn seed(&mut self, side: usize, pokemon: u8) {
        let ItemEffect::Seed(terrain) = self.item(side, pokemon) else {
            return;
        };
        if terrain != self.field.terrain || self.mon(side, pokemon).hp == 0 {
            return;
        }
        let mut boosts = [0; 7];
        let stat = if matches!(terrain, Terrain::Electric | Terrain::Grassy) {
            stat::DEF
        } else {
            stat::SPD
        };
        boosts[stat - 1] = 1;
        self.boost((side, pokemon), &boosts, (side, pokemon));
        self.use_item(side, pokemon);
    }

    /// `Field.clearTerrain`: if there is a terrain, end it and run `TerrainChange`.
    pub(super) fn clear_terrain(&mut self) {
        if self.field.terrain != Terrain::None {
            self.field.terrain = Terrain::None;
            self.field.terrain_turns = 0;
            self.terrain_change();
        }
    }

    /// `runTrappingImmunity`: from gen 6 a Ghost type cannot be trapped. Since Showdown fa76963dc
    /// a rule of its own, no longer the type chart's `trapped` immunity (which every mod
    /// inherited, gens 2-5 too), so `addVolatile('trapped')` itself checks nothing (No Retreat
    /// traps a Ghost user) and tryTrap runs no Immunity event.
    pub(super) fn trapping_immune(&self, side: usize, pokemon: u8) -> bool {
        self.rules.generation >= 6 && self.types(side, pokemon).contains(&Type::Ghost)
    }

    /// `getTypes`: a Terastallized Pokémon's Tera type alone (but Stellar's); else the species'
    /// types (or those `setType` gave), less any a move removed, then any added type.
    pub(super) fn types(&self, side: usize, pokemon: u8) -> Types {
        self.tera_types(side, pokemon)
            .unwrap_or_else(|| self.pre_tera_types(side, pokemon))
    }

    /// `getTypes(false, true)`: the types as if it had not Terastallized (STAB counts them).
    pub(super) fn pre_tera_types(&self, side: usize, pokemon: u8) -> Types {
        let state = self.st(side, pokemon);
        let mut out = self.base_types_of(state, side, pokemon);
        let added = state.added_type;
        if added != 0 {
            out.types[out.len] = Type::ALL[usize::from(added - 1)];
            out.len += 1;
        }
        out
    }

    /// `getTypes(true)`: without the added type.
    pub(super) fn base_types(&self, side: usize, pokemon: u8) -> Types {
        self.tera_types(side, pokemon)
            .unwrap_or_else(|| self.base_types_of(self.st(side, pokemon), side, pokemon))
    }

    /// A Terastallized Pokémon's types: its Tera type, unless that is Stellar (which keeps the
    /// others).
    fn tera_types(&self, side: usize, pokemon: u8) -> Option<Types> {
        let tera = self.sheet(side, pokemon).tera_type;
        (self.mon(side, pokemon).terastallized() && tera != Type::Stellar).then_some(Types {
            types: [tera, Type::Normal, Type::Normal],
            len: 1,
        })
    }

    /// The Tera type a Pokémon has Terastallized into, if it has.
    pub(crate) fn terastallized_type(&self, side: usize, pokemon: u8) -> Option<Type> {
        self.mon(side, pokemon)
            .terastallized()
            .then(|| self.sheet(side, pokemon).tera_type)
    }

    /// [`Battle::base_types`], with the Pokémon's slot state.
    fn base_types_of(&self, state: &ActiveState, side: usize, pokemon: u8) -> Types {
        let removed = state.removed_types;
        let roost = state.volatiles.one_turn.has(OneTurn::ROOST);
        let mut out = Types {
            types: [Type::Normal; 3],
            len: 0,
        };
        let dex = self.dex();
        let species = dex.species(self.species_in(state, side, pokemon));
        let locked;
        let species_types = match self.multitype_type(state, side, pokemon, species) {
            Some(t) => {
                locked = [t];
                &locked[..]
            }
            None => &species.types[..],
        };
        // Usually nothing has changed them: the species' types as they are.
        // (One or two, copied one by one: a slice copy would call memcpy.)
        if state.set_types == [0; 2]
            && removed == 0
            && !roost
            && let [first, rest @ ..] = species_types
            && rest.len() <= 1
        {
            out.types[0] = *first;
            if let [second] = rest {
                out.types[1] = *second;
            }
            out.len = 1 + rest.len();
            return out;
        }
        let mut set: Small<Type, 2> = Small::filled(Type::Normal);
        for &t in state.set_types.iter().filter(|&&t| t != 0) {
            set.push(Type::ALL[usize::from(t - 1)]);
        }
        let base: &[Type] = if set.is_empty() { species_types } else { &set };
        for &t in base {
            if u32::from(removed) & (1 << t as u32) == 0 && !(roost && t == Type::Flying) {
                out.types[out.len] = t;
                out.len += 1;
            }
        }
        // getTypes: with no type left (and no `???`), the Pokémon is Normal-type.
        if out.len == 0 && removed == 0 {
            out.len = 1;
        }
        out
    }

    /// The Arceus and Silvally species conditions' onType (priority 1, first): unless
    /// transformed, an Arceus with Multitype (raw `ability`) is its Plate's type (`onPlate` of
    /// the raw item), else Normal, a Silvally with RKS System its Memory's; without the ability
    /// they keep their types from gen 8 on (before, Normal). Gen 4's arceus condition replaces
    /// the whole condition (data/mods/gen4/conditions.ts: no onType; its forme gives the type).
    pub(super) fn multitype_type(
        &self,
        state: &ActiveState,
        side: usize,
        pokemon: u8,
        species: &crate::dex::Species,
    ) -> Option<Type> {
        let (ability, key) = match species.base_species.as_str() {
            "Arceus" => (Ability::Multitype, "onPlate"),
            "Silvally" => (Ability::RksSystem, "onMemory"),
            _ => return None,
        };
        if self.rules.generation <= 4 {
            return None;
        }
        // None for a transformed Pokémon, nor for one not active or fainted: runEvent('Type')
        // gathers no handlers for a Pokémon off the field, whose species types stand (a fainted
        // Silvally's Doom Desire keeps its STAB).
        if state.transform.species.is_some() && !state.transform.flag_cleared
            || self.slot_of(side, pokemon).is_none()
            || self.mon(side, pokemon).fainted()
        {
            return None;
        }
        if state.ability != ability {
            return (self.rules.generation < 8).then_some(Type::Normal);
        }
        let item = self.mon(side, pokemon).item().map(|id| self.dex().item(id));
        Some(
            item.and_then(|i| i.extra.get(key))
                .and_then(serde_json::Value::as_str)
                .and_then(Type::from_name)
                .unwrap_or(Type::Normal),
        )
    }

    /// `addPseudoWeather('iondeluge')` (Ion Deluge, Plasma Fists): 1 turn, then
    /// PseudoWeatherChange; false while it is up (it has no onFieldRestart).
    pub(super) fn start_ion_deluge(&mut self) -> bool {
        if self.field.ion_deluge > 0 {
            return false;
        }
        self.field.ion_deluge = 1;
        self.field.ion_deluge_ran = false;
        self.pseudo_weather_change();
        true
    }

    /// `weighthg`: the species' weight (a transformed Pokémon's target's), or what Autotomize
    /// left of it while the Pokémon is still the species it was set for. Gen 5's Autotomize
    /// volatile takes its 100 kg per use from the current species' weight in ModifyWeight
    /// (priority 2, before Heavy Metal's, Light Metal's and Float Stone's), down to 0.1 kg.
    pub(super) fn weight_hg(&self, side: usize, pokemon: u8) -> u32 {
        let species = self.species_of(side, pokemon);
        let multiplier = self
            .st(side, pokemon)
            .volatiles
            .autotomize
            .saturating_sub(1);
        if multiplier > 0 {
            let weight = self.dex().species(species).weight_hg;
            return weight.saturating_sub(1000 * u32::from(multiplier)).max(1);
        }
        match self.st(side, pokemon).weight {
            Some((set_for, weight)) if set_for == species => u32::from(weight),
            _ => self.dex().species(species).weight_hg,
        }
    }

    /// The move in one of the Pokémon's move slots as they are now, for tests and tools.
    pub fn current_move(&self, side: usize, pokemon: u8, slot: u8) -> Option<&'static MoveData> {
        let id = (*self.moves_of(side, pokemon).get(usize::from(slot))?)?;
        Some(self.dex().move_data(id))
    }

    /// The Max Move a choice of the move in `slot` names (for a Dynamax choice, or from a
    /// Dynamaxed Pokémon), for tests and tools.
    pub fn current_max_move(
        &self,
        side: usize,
        pokemon: u8,
        slot: u8,
    ) -> Option<&'static MoveData> {
        self.current_move(side, pokemon, slot)?;
        Some(self.chosen_max_move(side, pokemon, slot))
    }

    /// Whether the Pokémon is Dynamaxed, for tests and tools.
    pub fn is_dynamaxed(&self, side: usize, pokemon: u8) -> bool {
        self.dynamaxed(side, pokemon)
    }

    /// The Pokémon's current species' name (`species.name`), for tests and tools.
    pub fn current_species(&self, side: usize, pokemon: u8) -> &'static str {
        &self.dex().species(self.species_of(side, pokemon)).name
    }

    /// The Pokémon's current types (`getTypes`), for tests and tools.
    pub fn current_types(&self, side: usize, pokemon: u8) -> Vec<Type> {
        self.types(side, pokemon).to_vec()
    }

    /// `setType`: the Pokémon's types become `types`, replacing any `???` and added type.
    /// Returns false, changing nothing, for Arceus and Silvally from gen 5 on (their type comes
    /// from their forme).
    pub(super) fn set_types(&mut self, side: usize, pokemon: u8, types: &[Type]) -> bool {
        if self.type_locked(side, pokemon) {
            return false;
        }
        let state = self.st_mut(side, pokemon);
        state.set_types = [0; 2];
        for (slot, &t) in state.set_types.iter_mut().zip(types) {
            *slot = t as u8 + 1;
        }
        state.removed_types = 0;
        state.added_type = 0;
        state.attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
        true
    }

    /// `setType`'s refusal: Arceus and Silvally keep the types of their forme from gen 5 on (in
    /// gen 4, any Pokémon with Multitype), and a Terastallized Pokémon keeps its own.
    pub(super) fn type_locked(&self, side: usize, pokemon: u8) -> bool {
        let base = &self
            .dex()
            .species(self.species_of(side, pokemon))
            .base_species;
        self.rules.generation >= 5 && (base == "Arceus" || base == "Silvally")
            || self.rules.generation == 4 && self.has_ability(side, pokemon, Ability::Multitype)
            || self.mon(side, pokemon).terastallized()
    }

    /// `isGrounded`, with no abilities or items yet: anything but Flying types and Pokémon under
    /// Magnet Rise, unless Ingrain roots it.
    /// [`Battle::grounded`] as the move in use's ModifyType and ModifyMove saw it, while
    /// `pokemon` is using a move past them (`move_user_grounded`); otherwise as it is now.
    pub(super) fn move_user_grounded(&self, side: usize, pokemon: u8) -> bool {
        if self.move_user_grounded != 0 && self.active_pokemon == pokemon_code(side, pokemon) {
            self.move_user_grounded == 2
        } else {
            self.grounded(side, pokemon)
        }
    }

    pub(super) fn grounded(&self, side: usize, pokemon: u8) -> bool {
        self.grounded_negated(side, pokemon, false)
    }

    /// `isGrounded(negateImmunity)`: with the type immunities negated (Ring Target), a Flying
    /// type is not lifted by its type.
    pub(super) fn grounded_negated(&self, side: usize, pokemon: u8, negate: bool) -> bool {
        let volatiles = &self.st(side, pokemon).volatiles;
        // (Gen 3's Ingrain grounds nothing: pokemon.ts isGrounded, `gen >= 4`.)
        self.field.gravity > 0
            || volatiles.lingering.ingrain() && self.rules.generation >= 4
            || volatiles.smack_down
            || self.item(side, pokemon) == ItemEffect::IronBall
            || (negate || !self.types(side, pokemon).contains(&Type::Flying))
                // Levitate and Eelevate (breakable) lift their holder.
                && !matches!(
                    self.breakable_ability(side, pokemon),
                    Ability::Levitate | Ability::Eelevate
                )
                && volatiles.assorted.magnet_rise() == 0
                && volatiles.telekinesis == 0
                // Air Balloon lifts its holder (Gravity, Ingrain, Smack Down and Iron Ball first).
                && self.item(side, pokemon) != ItemEffect::AirBalloon
    }

    /// `getStat(stat, false, true)`: the stored stat at its stage, with no modifiers (and no
    /// ModifyBoost); under Wonder Room a defense keeps its value but takes the other's stage.
    /// Speed is capped at 10000, but not in a Custom Game (`battle.trunc`).
    pub(super) fn unmodified_stat(&self, side: usize, pokemon: u8, stat: usize) -> u32 {
        let value = calc::boosted_stat(
            self.stored_stat(side, pokemon, stat),
            self.st(side, pokemon).boosts[self.wonder_room_stat(stat) - 1],
        );
        if stat == stat::SPE && !self.rules.math_trunc() {
            value.min(10_000)
        } else {
            value
        }
    }

    /// `calculateStat` under Wonder Room: Defense and Special Defense swap values.
    pub(super) fn wonder_room_stat(&self, stat: usize) -> usize {
        match stat {
            stat::DEF if self.field.wonder_room > 0 => stat::SPD,
            stat::SPD if self.field.wonder_room > 0 => stat::DEF,
            _ => stat,
        }
    }

    /// Grounded and not semi-invulnerable: what the terrains' protections, Grassy Terrain's
    /// healing and its and Misty Terrain's weakening of moves ask of a Pokémon.
    pub(super) fn terrain_grounded(&self, side: usize, pokemon: u8) -> bool {
        self.grounded(side, pokemon) && self.semi_invulnerable(side, pokemon).is_none()
    }

    /// `getOverflowedTurnCount`: turns from 0, modulo 256 from gen 8 on (`trunc(turn - 1, 8)`),
    /// but not in a Custom Game, whose Math.trunc ignores the bits.
    pub(super) fn overflowed_turn(&self) -> u16 {
        let turn = u32::from(self.turn.max(1) - 1);
        if self.rules.generation >= 8 && !self.rules.math_trunc() {
            (turn % 256) as u16
        } else {
            turn as u16
        }
    }

    /// `Field.setWeather`: fails if that weather is already up, or if the SetWeather event
    /// stops it (a strong weather's ability, see below); otherwise it lasts 5 turns (the strong
    /// weathers have no duration), the setter is its `source`, and `eachEvent('WeatherChange')`
    /// sorts the active Pokémon. Returns whether the weather started.
    pub(super) fn set_weather(
        &mut self,
        weather: Weather,
        setter: (usize, u8),
        by_ability: bool,
    ) -> bool {
        // An ability may set again a weather a move set before gen 6 (making it endless).
        // Gen 2's Rain Dance and Sunny Day start their weather over (field.setWeather).
        if self.field.weather == weather
            && !(by_ability && self.rules.generation <= 5 && self.field.weather_turns != 0)
            && !(self.rules.generation == 2 && weather != Weather::Sand)
        {
            return false;
        }
        // runEvent('SetWeather'): Primordial Sea's, Desolate Land's and Delta Stream's
        // onAnySetWeather from every live holder (equally fast ones tie): while the weather is
        // the holder's own, only another strong weather may replace it.
        let holders: PerTarget<(usize, u8)> = (0..2)
            .flat_map(|s| self.live_actives(s))
            .filter(|&(s, p)| strong_weather_of(self.st(s, p).ability).is_some())
            .collect();
        self.ability_handler_ties(&holders);
        let blocked = !weather.strong()
            && holders
                .iter()
                .any(|&(s, p)| strong_weather_of(self.ability(s, p)) == Some(self.field.weather));
        if blocked {
            return false;
        }
        self.field.weather = weather;
        self.field.weather_source = pokemon_code(setter.0, setter.1);
        // durationCallback: 8 turns from a setter holding the weather's rock (Icy Rock's for
        // hail too).
        let rock = if weather == Weather::Hail {
            Weather::Snow
        } else {
            weather
        };
        // onFieldStart: before gen 6, an ability's weather never ends (duration 0).
        self.field.weather_turns = if weather.strong() || by_ability && self.rules.generation <= 5 {
            0
        } else if self.item(setter.0, setter.1) == ItemEffect::WeatherRock(rock) {
            8
        } else {
            5
        };
        self.weather_change();
        true
    }

    /// `Field.clearWeather`: if there is a weather, it ends and `WeatherChange` runs.
    pub(super) fn clear_weather(&mut self) {
        if self.field.weather != Weather::None {
            self.field.weather = Weather::None;
            self.field.weather_turns = 0;
            self.field.weather_source = 0;
            self.weather_change();
        }
    }

    /// `Field.effectiveWeather`: none while an active Pokémon's Cloud Nine works.
    /// `pokemon.effectiveWeather()` where the effect is the move in use or a weather condition:
    /// sun while the Pokémon using the move (`activePokemon`) has Mega Sol, otherwise the
    /// weather. Ability handlers (Solar Power, Chlorophyll, Sand Veil, Leaf Guard) and
    /// `field.isWeather` (Blizzard, Aurora Veil) read [`Battle::weather`].
    pub(super) fn move_weather(&self) -> Weather {
        if self.mega_sol() {
            Weather::Sun
        } else {
            self.weather()
        }
    }

    /// `pokemon.effectiveWeather()` for one Pokémon: Utility Umbrella hides sun and rain from its
    /// holder. With `by_move` (the effect is the move in use or a weather condition), Mega Sol
    /// makes it sun, umbrella or not, as [`Battle::move_weather`] does.
    pub(super) fn weather_of(&self, (side, pokemon): (usize, u8), by_move: bool) -> Weather {
        if by_move && self.mega_sol() {
            return Weather::Sun;
        }
        match self.weather() {
            Weather::Sun | Weather::Rain | Weather::HarshSun | Weather::HeavyRain
                if self.item(side, pokemon) == ItemEffect::UtilityUmbrella =>
            {
                Weather::None
            }
            weather => weather,
        }
    }

    /// Mega Sol acts: the Pokémon whose move is in use has it (not suppressed).
    pub(super) fn mega_sol(&self) -> bool {
        self.active_pokemon != 0 && {
            let (s, p) = pokemon_from_code(self.active_pokemon);
            self.has_ability(s, p, Ability::MegaSol)
        }
    }

    /// `['sunnyday', 'desolateland'].includes(pokemon.effectiveWeather())` (Orichalcum Pulse,
    /// Flower Gift, Chlorophyll, Solar Power...).
    pub(super) fn weather_is_sun(&self, pokemon: (usize, u8)) -> bool {
        self.weather_of(pokemon, false).base() == Weather::Sun
    }

    /// `['raindance', 'primordialsea'].includes(pokemon.effectiveWeather())` (Swift Swim,
    /// Hydration...).
    pub(super) fn weather_is_rain(&self, pokemon: (usize, u8)) -> bool {
        self.weather_of(pokemon, false).base() == Weather::Rain
    }

    pub(super) fn weather(&self) -> Weather {
        // No weather is none whatever Cloud Nine does (most of the time: skip the scan).
        if self.field.weather == Weather::None {
            return Weather::None;
        }
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                    && matches!(self.ability(side, p), Ability::CloudNine | Ability::AirLock)
                    && self.st(side, p).ability_state == 0
                {
                    return Weather::None;
                }
            }
        }
        self.field.weather
    }
}

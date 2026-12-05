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

    /// `eachEvent('TerrainChange')`: each active Pokémon in speed order, its ability's handler
    /// (Mimicry), then its item's (a seed of the new terrain is used up).
    pub(super) fn terrain_change(&mut self) {
        let (order, n) = self.each_event();
        for &(s, p) in &order[..n] {
            self.mimicry(s, p);
            self.seed(s, p);
        }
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
                    .base_species(self.sheet(side, pokemon));
                Dex::get().species(base).types.clone()
            }
        };
        if self.types(side, pokemon).to_vec() != types {
            self.set_types(side, pokemon, &types);
        }
    }

    /// `eachEvent('WeatherChange')`: each active Pokémon in speed order; Forecast's handler.
    pub(super) fn weather_change(&mut self) {
        let (order, n) = self.each_event();
        for &(s, p) in &order[..n] {
            self.forecast(s, p);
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
        let dex = Dex::get();
        let base = self
            .mon(side, pokemon)
            .base_species(self.sheet(side, pokemon));
        if dex.species(base).base_species != "Castform" {
            return;
        }
        let forme = match self.weather() {
            Weather::Sun => "castformsunny",
            Weather::Rain => "castformrainy",
            Weather::Snow => "castformsnowy",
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

    /// `getTypes`: the species' types (or those `setType` gave), less any a move removed, then
    /// any added type.
    pub(super) fn types(&self, side: usize, pokemon: u8) -> Types {
        let state = self.st(side, pokemon);
        let mut out = self.base_types_of(state, side, pokemon);
        let added = state.added_type();
        if added != 0 {
            out.types[out.len] = Type::ALL[usize::from(added - 1)];
            out.len += 1;
        }
        out
    }

    /// `runTrappingImmunity`: a Ghost type cannot be trapped (since Showdown fa76963dc a rule of
    /// its own, no longer the type chart's `trapped` immunity, so `addVolatile('trapped')` itself
    /// does not check it: No Retreat traps a Ghost user).
    pub(super) fn trapping_immune(&self, side: usize, pokemon: u8) -> bool {
        self.types(side, pokemon).contains(&Type::Ghost)
    }

    /// `getTypes(true)`: without the added type.
    pub(super) fn base_types(&self, side: usize, pokemon: u8) -> Types {
        self.base_types_of(self.st(side, pokemon), side, pokemon)
    }

    /// [`Battle::base_types`], with the Pokémon's slot state.
    fn base_types_of(&self, state: &ActiveState, side: usize, pokemon: u8) -> Types {
        let removed = state.removed_types;
        let roost = state.volatiles.one_turn.has(OneTurn::ROOST);
        let mut out = Types {
            types: [Type::Normal; 3],
            len: 0,
        };
        let species_types = &Dex::get()
            .species(self.species_in(state, side, pokemon))
            .types;
        // Usually nothing has changed them: the species' types as they are.
        // (One or two, copied one by one: a slice copy would call memcpy.)
        if state.set_types == [0; 2]
            && removed == 0
            && !roost
            && let [first, rest @ ..] = &species_types[..]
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

    /// The move in one of the Pokémon's move slots as they are now, for tests and tools.
    pub fn current_move(&self, side: usize, pokemon: u8, slot: u8) -> Option<&'static MoveData> {
        let id = (*self.moves_of(side, pokemon).get(usize::from(slot))?)?;
        Some(Dex::get().move_data(id))
    }

    /// The Pokémon's current types (`getTypes`), for tests and tools.
    pub fn current_types(&self, side: usize, pokemon: u8) -> Vec<Type> {
        self.types(side, pokemon).to_vec()
    }

    /// `setType`: the Pokémon's types become `types`, replacing any `???` and added type.
    pub(super) fn set_types(&mut self, side: usize, pokemon: u8, types: &[Type]) {
        let state = self.st_mut(side, pokemon);
        state.set_types = [0; 2];
        for (slot, &t) in state.set_types.iter_mut().zip(types) {
            *slot = t as u8 + 1;
        }
        state.removed_types = 0;
        state.set_added_type(0);
        state.attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
    }

    /// `isGrounded`, with no abilities or items yet: anything but Flying types and Pokémon under
    /// Magnet Rise, unless Ingrain roots it.
    /// [`Battle::grounded`] as the move in use's ModifyType and ModifyMove saw it, while
    /// `pokemon` is using a move past them (`MoveFacts::user_grounded`); otherwise as it is now.
    pub(super) fn move_user_grounded(&self, side: usize, pokemon: u8) -> bool {
        match self.move_facts.user_grounded() {
            Some(grounded) if self.active_pokemon == pokemon_code(side, pokemon) => grounded,
            _ => self.grounded(side, pokemon),
        }
    }

    pub(super) fn grounded(&self, side: usize, pokemon: u8) -> bool {
        let volatiles = &self.st(side, pokemon).volatiles;
        self.field.gravity > 0
            || volatiles.lingering.ingrain()
            || volatiles.smack_down()
            || self.item(side, pokemon) == ItemEffect::IronBall
            || !self.types(side, pokemon).contains(&Type::Flying)
                // Levitate and Eelevate (breakable) lift their holder.
                && !matches!(
                    self.breakable_ability(side, pokemon),
                    Ability::Levitate | Ability::Eelevate
                )
                && volatiles.assorted.magnet_rise() == 0
                // Air Balloon lifts its holder (Gravity, Ingrain, Smack Down and Iron Ball first).
                && self.item(side, pokemon) != ItemEffect::AirBalloon
    }

    /// `calculateStat` under Wonder Room: Defense and Special Defense swap values.
    pub(super) fn wonder_room_stat(&self, stat: usize) -> usize {
        match stat {
            stat::DEF if self.field.wonder_room > 0 => stat::SPD,
            stat::SPD if self.field.wonder_room > 0 => stat::DEF,
            _ => stat,
        }
    }

    /// `getStat(stat, false, true)`: the stored stat with its stage (Wonder Room's swap
    /// included), no other modifier. Download reads a foe's Defense and Special Defense so.
    pub(super) fn unmodified_stat(&self, side: usize, pokemon: u8, stat: usize) -> u32 {
        calc::boosted_stat(
            self.stored_stat(side, pokemon, stat),
            self.st(side, pokemon).boosts[self.wonder_room_stat(stat) - 1],
        )
    }

    /// Grounded and not semi-invulnerable: what the terrains' protections, Grassy Terrain's
    /// healing and its and Misty Terrain's weakening of moves ask of a Pokémon.
    pub(super) fn terrain_grounded(&self, side: usize, pokemon: u8) -> bool {
        self.grounded(side, pokemon) && self.semi_invulnerable(side, pokemon).is_none()
    }

    /// `getOverflowedTurnCount`: Gen 8+ counts turns from 0, modulo 256.
    pub(super) fn overflowed_turn(&self) -> u8 {
        ((self.turn.max(1) - 1) % 256) as u8
    }

    /// `Field.setWeather` from a move: fails if that weather is already up; otherwise it lasts
    /// 5 turns, and `eachEvent('WeatherChange')` sorts the active Pokémon.
    pub(super) fn set_weather(&mut self, weather: Weather, setter: (usize, u8)) {
        if self.field.weather == weather {
            return;
        }
        self.field.weather = weather;
        // durationCallback: 8 turns from a setter holding the weather's rock.
        self.field.weather_turns =
            if self.item(setter.0, setter.1) == ItemEffect::WeatherRock(weather) {
                8
            } else {
                5
            };
        self.weather_change();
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

    /// Mega Sol acts: the Pokémon whose move is in use has it (not suppressed).
    pub(super) fn mega_sol(&self) -> bool {
        self.active_pokemon != 0 && {
            let (s, p) = pokemon_from_code(self.active_pokemon);
            self.has_ability(s, p, Ability::MegaSol)
        }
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
                    && self.has_ability(side, p, Ability::CloudNine)
                    && self.st(side, p).ability_state == 0
                {
                    return Weather::None;
                }
            }
        }
        self.field.weather
    }
}

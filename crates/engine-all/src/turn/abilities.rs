//! Abilities: starting and ending them, suppression (`ignoringAbility`), Mold Breaker, and
//! the tie draws of ability handlers.

use super::*;

impl Battle {
    /// `suppressingAbility`: while a Mold Breaker Pokémon's move goes on (to the end of the
    /// action), the other Pokémon's breakable abilities (Simple, Insomnia) do nothing, as long as
    /// the Mold Breaker Pokémon is active (not fainted).
    pub(super) fn ability_broken(&self, side: usize, pokemon: u8) -> bool {
        let breaker = self.ability_breaker;
        // Before gen 8 the move's user is not spared (suppressingAbility: `gen < 8`).
        breaker != 0
            && (breaker != pokemon_code(side, pokemon) || self.rules.generation <= 7)
            && {
                let (s, p) = pokemon_from_code(breaker);
                self.slot_of(s, p).is_some() && !self.mon(s, p).fainted()
            }
            && self.item(side, pokemon) != ItemEffect::AbilityShield
    }

    /// Trace's onUpdate, while it is still looking: it copies the ability of a random adjacent
    /// foe whose ability can be traced (none with No Ability), which then Starts.
    pub(super) fn trace_update(&mut self, side: usize, pokemon: u8) {
        let state = self.st(side, pokemon);
        if !state.volatiles.assorted.trace_seek() || self.ability(side, pokemon) != Ability::Trace {
            return;
        }
        // Gen 4's (data/mods/gen4/abilities.ts): a random foe (`randomFoe`), whose ability it
        // copies unless that one is `notrace`.
        if self.rules.generation <= 4 {
            let foes = self.live_actives(1 - side);
            if foes.is_empty() {
                return;
            }
            let (s, p) = foes[self.rng.sample(foes.len())];
            let ability = self.st(s, p).ability;
            if !ability_flag(self.dex(), ability, "notrace") {
                self.set_ability_event((side, pokemon), ability);
            }
            return;
        }
        let targets: Vec<(usize, u8)> = self
            .live_actives(1 - side)
            .into_iter()
            .filter(|&(s, p)| {
                let ability = self.st(s, p).ability;
                ability != Ability::NoAbility && !ability_flag(self.dex(), ability, "notrace")
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let (s, p) = targets[self.rng.sample(targets.len())];
        let ability = self.st(s, p).ability;
        self.set_ability_event((side, pokemon), ability);
    }

    /// An ability's SwitchIn handler: Imposter transforms into the foe opposite; the others run
    /// their Start.
    pub(super) fn ability_switch_in(&mut self, side: usize, pokemon: u8) {
        match self.st(side, pokemon).ability {
            Ability::Imposter => {}
            Ability::NeutralizingGas => {
                if self.ability(side, pokemon) == Ability::NeutralizingGas {
                    self.neutralizing_gas_switch_in(side, pokemon);
                }
                return;
            }
            _ => {
                self.ability_start(side, pokemon);
                return;
            }
        }
        if self.ability(side, pokemon) != Ability::Imposter {
            return;
        }
        let slot = self.slot_of(side, pokemon).expect("switching in");
        let opposite = self.active_per_side() - 1 - slot;
        if let Some(target) = self.sides[1 - side].active[opposite] {
            self.transform_into((side, pokemon), (1 - side, target));
        }
    }

    /// `Pokemon.setAbility` by an effect (not a forme change nor Transform): the SetAbility event
    /// first, where Ability Shield blocks it. Whether the ability was set.
    pub(super) fn set_ability_event(&mut self, target: (usize, u8), ability: Ability) -> bool {
        // setAbility refuses a `cantsuppress` ability, given or replaced (Gulp Missile passes
        // Entrainment's TryHit, having no `noentrain`, and fails here).
        let old = self.st(target.0, target.1).ability;
        if ability_flag(self.dex(), ability, "cantsuppress")
            || ability_flag(self.dex(), old, "cantsuppress")
        {
            return false;
        }
        if self.item_blocks_set_ability(target) {
            return false;
        }
        self.set_ability(target, ability);
        true
    }

    /// The holder's item's SetAbility handler refuses: Ability Shield, and gen 4's Griseous Orb
    /// (onSetAbility: false), unless the item is suppressed.
    pub(super) fn item_blocks_set_ability(&self, target: (usize, u8)) -> bool {
        self.item(target.0, target.1) == ItemEffect::AbilityShield
            || self.rules.generation <= 4
                && self.item(target.0, target.1) != ItemEffect::Other
                && self
                    .mon(target.0, target.1)
                    .item()
                    .is_some_and(|id| self.dex().item(id).id == "griseousorb")
    }

    /// `Pokemon.setAbility`: the old ability Ends, the new one Starts (not in gen 3:
    /// pokemon.ts setAbility's `gen > 3`).
    pub(super) fn set_ability(&mut self, (side, pokemon): (usize, u8), ability: Ability) {
        self.ability_end(side, pokemon);
        self.st_mut(side, pokemon).ability = ability;
        self.renew_ability_state(side, pokemon);
        if self.rules.generation > 3 {
            self.ability_start(side, pokemon);
        }
    }

    /// An ability's End: Illusion's disguise drops; Cloud Nine's sorts for `WeatherChange`;
    /// Unburden's and Flash Fire's remove their volatiles.
    pub(super) fn ability_end(&mut self, side: usize, pokemon: u8) {
        match self.st(side, pokemon).ability {
            // Zen Mode's End: a Darmanitan in its Zen forme (`zenmode`) with HP goes back to its
            // own forme; one that has just transformed (Transform's setAbility) is another
            // species by then and keeps the stats it copied, but no longer counts as
            // transformed (`pokemon.transformed = false`).
            Ability::ZenMode if self.st(side, pokemon).volatiles.zen_mode => {
                self.st_mut(side, pokemon).volatiles.zen_mode = false;
                if self.mon(side, pokemon).hp > 0 {
                    let transform = &mut self.st_mut(side, pokemon).transform;
                    transform.flag_cleared = transform.species.is_some();
                }
                if self.mon(side, pokemon).hp > 0
                    && self.zen_forme(side, pokemon)
                    && self.st(side, pokemon).transform.species.is_none()
                {
                    let base = self
                        .mon(side, pokemon)
                        .base_species(self.dex(), self.sheet(side, pokemon));
                    self.forme_change(side, pokemon, base);
                }
            }
            Ability::Illusion => {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_illusion(false);
            }
            // Cloud Nine's and Air Lock's End mark it `ending` (no longer holding the weather
            // off) before eachEvent('WeatherChange').
            Ability::CloudNine | Ability::AirLock => {
                self.st_mut(side, pokemon).ability_state = 1;
                self.weather_change_from(true);
            }
            // A strong weather's ability's End (see `strong_weather_end`).
            ability @ (Ability::PrimordialSea | Ability::DesolateLand | Ability::DeltaStream) => {
                self.strong_weather_end(side, pokemon, ability);
            }
            Ability::NeutralizingGas => self.neutralizing_gas_end(side, pokemon),
            Ability::Trace => {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_trace_seek(false);
            }
            Ability::Unburden => self.st_mut(side, pokemon).volatiles.unburden = false,
            // (The champions mod's Flash Fire has no onEnd, Showdown 7aa073fb2: `flashfire` stays
            // until its holder leaves.)
            Ability::FlashFire if !self.champions() => {
                self.st_mut(side, pokemon).volatiles.flash_fire = false
            }
            // Protosynthesis's and Quark Drive's End delete their volatile.
            Ability::Protosynthesis | Ability::QuarkDrive => {
                self.st_mut(side, pokemon).volatiles.paradox = 0;
                self.reconcile_volatile_order();
            }
            Ability::Opportunist => self.st_mut(side, pokemon).ability_data = 0,
            _ => {}
        }
        // A new ability gets a new effectState (Unnerve's onEnd clears `unnerved` too).
        let state = self.st_mut(side, pokemon);
        state.ability_state = 0;
        state.ability_data = 0;
    }

    /// Ice Face up (breakable): an Eiscue with its ice.
    pub(super) fn ice_faced(&self, side: usize, pokemon: u8) -> bool {
        self.breakable_ability(side, pokemon) == Ability::IceFace
            && self.dex().species(self.species_of(side, pokemon)).id == "eiscue"
    }

    /// Ice Face's permanent formeChange (keeping the ability): to Eiscue-Noice when `broken`,
    /// back to Eiscue (`busted` false) otherwise.
    pub(super) fn ice_face_change(&mut self, side: usize, pokemon: u8, broken: bool) {
        let mon = self.mon_mut(side, pokemon);
        if broken {
            mon.set_forme_changed();
        } else {
            mon.clear_forme_changed();
            self.st_mut(side, pokemon).ability_state = 0;
        }
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        self.forme_change(side, pokemon, base);
    }

    /// Ice Face's onStart and onWeatherChange: in snow or hail an Eiscue-Noice (with HP) gets
    /// its ice back.
    pub(super) fn ice_face_restore(&mut self, side: usize, pokemon: u8) {
        if self.ability(side, pokemon) == Ability::IceFace
            && self.mon(side, pokemon).hp > 0
            && self.weather().icy()
            && self.dex().species(self.species_of(side, pokemon)).id == "eiscuenoice"
        {
            self.ice_face_change(side, pokemon, false);
        }
    }

    /// Shields Down's guard: a Minior-Meteor, not transformed.
    pub(super) fn minior_meteor(&self, side: usize, pokemon: u8) -> bool {
        !self.transformed(side, pokemon)
            && self.dex().species(self.species_of(side, pokemon)).id == "miniormeteor"
    }

    /// Whether the Pokémon is in a Zen forme, which Zen Mode's `zenmode` volatile keeps it in.
    pub(super) fn zen_forme(&self, side: usize, pokemon: u8) -> bool {
        self.st(side, pokemon).forme.is_some_and(|f| {
            matches!(
                self.dex().species(f).id.as_str(),
                "darmanitanzen" | "darmanitangalarzen"
            )
        })
    }

    /// The HP-driven forme abilities, from their onResidual (`residual`) or their onStart:
    /// - Zen Mode (residual): a Darmanitan at half HP or less takes its Zen forme (`zenmode`),
    ///   above half goes back.
    /// - Schooling: a Wishiwashi of level 20 or more above a quarter of its HP is School, at a
    ///   quarter or less Solo.
    /// - Shields Down: a Minior above half HP is Meteor, at half or less its own core.
    /// - Power Construct (residual): a Zygarde at half HP or less becomes Complete for good,
    ///   its max HP rising by as much as its HP.
    ///
    /// None for a transformed Pokémon, nor at 0 HP from the residual.
    pub(super) fn forme_ability_check(&mut self, side: usize, pokemon: u8, residual: bool) {
        let ability = self.ability(side, pokemon);
        let mon = self.mon(side, pokemon);
        let (hp, max_hp) = (u32::from(mon.hp), u32::from(mon.max_hp()));
        if self.st(side, pokemon).transform.species.is_some() || residual && hp == 0 {
            return;
        }
        let dex = self.dex();
        let base = dex.species(mon.base_species(dex, self.sheet(side, pokemon)));
        let current = dex.species(self.species_of(side, pokemon)).id.as_str();
        let id = |name: &str| dex.species_id(name).expect("the forme is in the dex");
        match ability {
            Ability::ZenMode if base.base_species == "Darmanitan" => {
                let zen = self.zen_forme(side, pokemon);
                // Both branches call addVolatile('zenmode'): with no `zenmode` yet, its Immunity
                // and TryAddVolatile events run (their sorts can draw).
                if (2 * hp <= max_hp) != zen && !self.st(side, pokemon).volatiles.zen_mode {
                    self.immunity_event((side, pokemon));
                    self.try_add_volatile_abilities((side, pokemon), "zenmode");
                }
                if 2 * hp <= max_hp && !zen {
                    let forme = if base.name.contains("Galar") {
                        "darmanitangalarzen"
                    } else {
                        "darmanitanzen"
                    };
                    self.forme_change(side, pokemon, id(forme));
                    self.st_mut(side, pokemon).volatiles.zen_mode = true;
                    self.reconcile_volatile_order();
                } else if 2 * hp > max_hp && zen {
                    self.forme_change(side, pokemon, dex.species_id(&base.name).expect("dex"));
                    self.st_mut(side, pokemon).volatiles.zen_mode = false;
                    self.reconcile_volatile_order();
                }
            }
            Ability::Schooling if base.base_species == "Wishiwashi" => {
                if self.sheet(side, pokemon).level < 20 {
                    return;
                }
                if 4 * hp > max_hp && current == "wishiwashi" {
                    self.forme_change(side, pokemon, id("wishiwashischool"));
                } else if 4 * hp <= max_hp && current == "wishiwashischool" {
                    self.forme_change(side, pokemon, id("wishiwashi"));
                }
            }
            Ability::ShieldsDown if base.base_species == "Minior" => {
                let meteor = current == "miniormeteor";
                if 2 * hp > max_hp && !meteor {
                    self.forme_change(side, pokemon, id("miniormeteor"));
                } else if 2 * hp <= max_hp && meteor {
                    // formeChange(pokemon.set.species): the set's own core.
                    self.forme_change(side, pokemon, self.sheet(side, pokemon).species);
                }
            }
            Ability::PowerConstruct
                if base.base_species == "Zygarde"
                    && residual
                    && current != "zygardecomplete"
                    && 2 * hp <= max_hp =>
            {
                self.power_construct(side, pokemon);
            }
            _ => {}
        }
    }

    /// Power Construct's permanent formeChange to Zygarde-Complete: `baseSpecies` (and the stats)
    /// become Complete's, updateMaxHp raises the max HP and the HP by the same amount, and the
    /// forme's ability (Power Construct again) is set as a forme change.
    fn power_construct(&mut self, side: usize, pokemon: u8) {
        self.mon_mut(side, pokemon).set_forme_changed();
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        self.forme_change(side, pokemon, base);
        self.update_max_hp(side, pokemon, base);
        let ability = self.forme_ability(base);
        if ability != Ability::NoAbility {
            self.set_ability((side, pokemon), ability);
        }
    }

    /// `updateMaxHp` after a permanent forme change: the forme's max HP, the HP moving by as
    /// much (at least 1, unless at 0).
    pub(super) fn update_max_hp(&mut self, side: usize, pokemon: u8, forme: crate::dex::SpeciesId) {
        let new_base = self.species_stats(side, pokemon, forme)[stat::HP];
        if new_base == self.base_max_hp(side, pokemon) {
            return;
        }
        // A Dynamaxed Pokémon's max HP becomes twice the new `baseMaxhp`, whatever its Dynamax
        // Level.
        let dynamaxed = self.dynamaxed(side, pokemon);
        if dynamaxed {
            self.st_mut(side, pokemon).volatiles.dynamax_base_hp = new_base;
        }
        let new_max = if dynamaxed { 2 * new_base } else { new_base };
        let mon = self.mon_mut(side, pokemon);
        let old_max = mon.max_hp();
        mon.hp = if mon.hp == 0 {
            0
        } else {
            (i32::from(new_max) - (i32::from(old_max) - i32::from(mon.hp))).max(1) as u16
        };
        mon.set_max_hp(new_max);
    }

    /// A permanent formeChange (Terastallization's for Ogerpon and Terapagos, Tera Shift's):
    /// the forme becomes `baseSpecies` (its stats and types), updateMaxHp, then its first
    /// ability is set as a forme change (End, then Start: Embody Aspect's boost).
    pub(super) fn perm_forme_change(
        &mut self,
        side: usize,
        pokemon: u8,
        forme: crate::dex::SpeciesId,
    ) {
        self.mon_mut(side, pokemon).set_perm_forme(Some(forme));
        self.forme_change(side, pokemon, forme);
        self.update_max_hp(side, pokemon, forme);
        let ability = self.forme_ability(forme);
        self.set_ability((side, pokemon), ability);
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
        if self.ability(side, pokemon) == Ability::NoAbility {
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
                    let volatiles = &self.st(target.0, target.1).volatiles;
                    // (Gen 4's: nor one whose Substitute U-turn just broke.)
                    if volatiles.substitute == 0 && volatiles.substitute_broken != 2 {
                        self.boost_by(target, &boosts, Some((side, pokemon)), cause);
                    }
                }
            }
            Ability::Drizzle
            | Ability::Drought
            | Ability::OrichalcumPulse
            | Ability::SandStream
            | Ability::SnowWarning
            | Ability::PrimordialSea
            | Ability::DesolateLand
            | Ability::DeltaStream => {
                let weather = match state.ability {
                    Ability::Drizzle => Weather::Rain,
                    Ability::Drought | Ability::OrichalcumPulse => Weather::Sun,
                    Ability::SandStream => Weather::Sand,
                    // Gen 8's sets hail (data/mods/gen8/abilities.ts), gen 9's snow.
                    Ability::SnowWarning if self.rules.generation <= 8 => Weather::Hail,
                    Ability::SnowWarning => Weather::Snow,
                    ability => strong_weather_of(ability).expect("a strong weather's ability"),
                };
                // Drizzle's and Drought's onStart: not from a Kyogre (Groudon) holding its
                // Blue Orb (Red Orb), about to Primal Revert.
                let species = self
                    .dex()
                    .species(self.species_of(side, pokemon))
                    .id
                    .as_str();
                let item = self
                    .mon(side, pokemon)
                    .item()
                    .map(|id| self.dex().item(id).id.as_str());
                let reverting = match state.ability {
                    Ability::Drizzle => species == "kyogre" && item == Some("blueorb"),
                    Ability::Drought => species == "groudon" && item == Some("redorb"),
                    _ => false,
                };
                if !reverting {
                    self.set_weather(weather, (side, pokemon), true);
                }
            }
            // Cloud Nine's and Air Lock's Start run eachEvent('WeatherChange') (not gen 4's:
            // data/mods/gen4/abilities.ts).
            Ability::CloudNine | Ability::AirLock if self.rules.generation >= 5 => {
                self.weather_change_from(true);
            }
            // Forecast's, Mimicry's, Protosynthesis's, Quark Drive's and Flower Gift's Start run
            // their WeatherChange or TerrainChange handlers.
            Ability::Forecast => self.forecast(side, pokemon),
            Ability::Mimicry => self.mimicry(side, pokemon),
            Ability::Protosynthesis | Ability::QuarkDrive => self.paradox_change(side, pokemon),
            Ability::FlowerGift => self.flower_gift(side, pokemon),
            // Unnerve's and As One's Start: from now on foes cannot eat berries.
            Ability::Unnerve | Ability::AsOneGlastrier | Ability::AsOneSpectrier => {
                self.st_mut(side, pokemon).ability_state = 1
            }
            // Wind Rider's Start: +1 Attack while its side has Tailwind.
            Ability::WindRider if self.sides[side].tailwind > 0 => {
                let mut raise = [0; 7];
                raise[0] = 1;
                self.boost((side, pokemon), &raise, (side, pokemon));
            }
            Ability::PastelVeil => self.pastel_veil_start(side),
            // Commander's onStart runs its onUpdate.
            Ability::Commander => self.commander_update(side, pokemon),
            // Costar's onStart: the holder copies its first ally's stages and critical-hit
            // volatiles (as Psych Up does).
            Ability::Costar => {
                if let Some(ally) = self
                    .live_actives(side)
                    .into_iter()
                    .find(|&(_, p)| p != pokemon)
                {
                    self.copy_boosts_and_crit_volatiles((side, pokemon), ally);
                }
            }
            // Slow Start's onStart: its `counter` starts at 5.
            Ability::SlowStart => self.st_mut(side, pokemon).ability_state = 5,
            // Gen 3's Truant has no onStart but an onSwitchIn (data/mods/gen3/abilities.ts;
            // setAbility starts nothing in gen 3, so only a switch-in gets here): `truantTurn`
            // (the `truant` volatile) is set unless the battle is starting (turn 0).
            Ability::Truant if self.rules.generation <= 3 => {
                let truant_turn = self.turn != 0;
                self.mon_mut(side, pokemon).set_truant_turn(truant_turn);
                if truant_turn {
                    self.add_volatile((side, pokemon), "truant", (side, pokemon));
                } else {
                    self.st_mut(side, pokemon).volatiles.truant = false;
                }
            }
            // Truant's onStart: `truant` goes, and comes back if the Pokémon has been in since
            // the turn began (activeTurns) and has moved this turn or will not.
            Ability::Truant => {
                self.st_mut(side, pokemon).volatiles.truant = false;
                if !self.newly_switched(side, pokemon)
                    && (self.st(side, pokemon).move_result != MoveResult::None
                        || !self.will_move(side, pokemon))
                {
                    self.add_volatile((side, pokemon), "truant", (side, pokemon));
                }
            }
            Ability::IceFace => self.ice_face_restore(side, pokemon),
            // Tera Shift's onSwitchIn (priority 2): a Terapagos becomes Terapagos-Terastal for
            // good (Tera Shell its ability; no formeRegression).
            Ability::TeraShift => {
                let dex = self.dex();
                let species = dex.species(self.species_of(side, pokemon));
                let base = self
                    .mon(side, pokemon)
                    .base_species(dex, self.sheet(side, pokemon));
                if dex.species(base).base_species == "Terapagos"
                    && species.id != "terapagosterastal"
                {
                    let forme = dex.species_id("terapagosterastal").expect("in the dex");
                    self.perm_forme_change(side, pokemon, forme);
                }
            }
            // Embody Aspect's onStart: Ogerpon in its Tera forme, Terastallized, raises a stat
            // once per effectState (`embodied`, kept in `ability_state`: a Start after
            // Neutralizing Gas ends raises nothing more).
            Ability::EmbodyAspectTeal
            | Ability::EmbodyAspectWellspring
            | Ability::EmbodyAspectHearthflame
            | Ability::EmbodyAspectCornerstone => {
                let (forme, stat) = match self.st(side, pokemon).ability {
                    Ability::EmbodyAspectTeal => ("Ogerpon-Teal-Tera", 4),
                    Ability::EmbodyAspectWellspring => ("Ogerpon-Wellspring-Tera", 3),
                    Ability::EmbodyAspectHearthflame => ("Ogerpon-Hearthflame-Tera", 0),
                    _ => ("Ogerpon-Cornerstone-Tera", 1),
                };
                let base = self
                    .mon(side, pokemon)
                    .base_species(self.dex(), self.sheet(side, pokemon));
                if self.dex().species(base).name == forme
                    && self.mon(side, pokemon).terastallized()
                    && self.st(side, pokemon).ability_state == 0
                {
                    self.st_mut(side, pokemon).ability_state = 1;
                    let mut raise = [0; 7];
                    raise[stat] = 1;
                    self.boost((side, pokemon), &raise, (side, pokemon));
                }
            }
            // Gorilla Tactics' onStart: no move is locked (`choiceLock` cleared), as when
            // Neutralizing Gas ends.
            Ability::GorillaTactics => self.st_mut(side, pokemon).ability_state = 0,
            // Schooling's and Shields Down's onStart (SwitchIn priority -1).
            Ability::Schooling | Ability::ShieldsDown => {
                self.forme_ability_check(side, pokemon, false);
            }
            // Gluttony's onStart: `abilityState.gluttony`, which lets pinch berries be eaten at
            // half HP.
            Ability::Gluttony => self.st_mut(side, pokemon).ability_state = 1,
            // Intrepid Sword and Dauntless Shield: +1 Attack (Defense), once a battle (gen 8's,
            // data/mods/gen8/abilities.ts: at every Start).
            Ability::IntrepidSword
                if self.rules.generation <= 8 || !self.mon(side, pokemon).sword_boost() =>
            {
                self.mon_mut(side, pokemon).set_sword_boost();
                let mut raise = [0; 7];
                raise[0] = 1;
                self.boost((side, pokemon), &raise, (side, pokemon));
            }
            Ability::DauntlessShield
                if self.rules.generation <= 8 || !self.mon(side, pokemon).shield_boost() =>
            {
                self.mon_mut(side, pokemon).set_shield_boost();
                let mut raise = [0; 7];
                raise[1] = 1;
                self.boost((side, pokemon), &raise, (side, pokemon));
            }
            // Special Order's onStart (the Mega Tatsugiris', Champions): +1 Special Attack.
            Ability::SpecialOrder => {
                let mut raise = [0; 7];
                raise[2] = 1;
                self.boost((side, pokemon), &raise, (side, pokemon));
            }
            // Download's onStart: +1 Special Attack if the foes' Defense (getStat(def, false,
            // true): stages but no modifiers) adds up to at least their Special Defense, else +1
            // Attack (if they have any Special Defense: no foes, no boost). Gen 4's leaves out
            // a foe behind a Substitute.
            Ability::Download => {
                let (mut def, mut spd) = (0, 0);
                for (s, p) in self.live_actives(foe) {
                    if self.rules.generation <= 4 && self.st(s, p).volatiles.substitute > 0 {
                        continue;
                    }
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
            // Supreme Overlord's Start counts the fainted teammates (up to 5), once.
            Ability::SupremeOverlord => {
                let fallen = self.sides[side].total_fainted.min(5);
                self.st_mut(side, pokemon).ability_state = fallen;
            }
            // Gen 3's Trace (data/mods/gen3/abilities.ts): onStart only, a random foe's ability
            // (`randomFoe`, a draw), whatever it is (no `notrace`); the copied one does not Start.
            Ability::Trace if self.rules.generation <= 3 => {
                let foes = self.live_actives(foe);
                if !foes.is_empty() {
                    let (s, p) = foes[self.rng.sample(foes.len())];
                    let ability = self.st(s, p).ability;
                    self.set_ability_event((side, pokemon), ability);
                }
            }
            // Trace starts looking, unless an adjacent foe has No Ability or the holder an
            // Ability Shield, and looks at once.
            Ability::Trace => {
                let seek = !self
                    .live_actives(foe)
                    .iter()
                    .any(|&(s, p)| self.st(s, p).ability == Ability::NoAbility)
                    && self.item(side, pokemon) != ItemEffect::AbilityShield;
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_trace_seek(seek);
                self.trace_update(side, pokemon);
            }
            Ability::ElectricSurge | Ability::HadronEngine => {
                self.set_terrain(Terrain::Electric, (side, pokemon))
            }
            Ability::GrassySurge => self.set_terrain(Terrain::Grassy, (side, pokemon)),
            Ability::MistySurge => self.set_terrain(Terrain::Misty, (side, pokemon)),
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
                        let quarter = (u32::from(self.base_max_hp(ally.0, ally.1)) / 4).max(1);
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
            // Gen 5's Frisk reveals a random foe's item (`randomFoe`: a draw, one foe or more;
            // data/mods/gen5/abilities.ts).
            Ability::Frisk if self.rules.generation <= 5 => {
                let foes = self.live_actives(foe).len();
                if foes > 0 {
                    self.rng.sample(foes);
                }
            }
            // Forewarn names the foes' strongest move (OHKO moves count as 150, Counter, Mirror
            // Coat and Metal Burst as 120, other attacks without a set power as 80), drawing one
            // of the ties.
            Ability::Forewarn => {
                let mut best = (1, 0);
                for target in self.live_actives(foe) {
                    for id in self.moves_of(target.0, target.1).into_iter().flatten() {
                        let data = self.dex().move_data(id);
                        let mut power = u32::from(data.base_power);
                        // Gen 4's: one-hit KOs 160, and a power of 1 stays.
                        let gen4 = self.rules.generation <= 4;
                        if data.effects.ohko.is_some() {
                            power = if gen4 { 160 } else { 150 };
                        }
                        if matches!(data.id.as_str(), "counter" | "metalburst" | "mirrorcoat") {
                            power = 120;
                        }
                        if power == 1 && !gen4 || power == 0 && data.category != Category::Status {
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

    /// Psych Up's onHit and Costar's onStart: `to` copies `from`'s stat stages, and its
    /// critical-hit volatiles in place of its own: it removes its own, then adds `from`'s
    /// (Dragon Cheer first, with its `hasDragonType`), so a kept one moves to the end of the
    /// order.
    pub(super) fn copy_boosts_and_crit_volatiles(&mut self, to: (usize, u8), from: (usize, u8)) {
        let theirs = *self.st(from.0, from.1);
        // (The events of the adds below; nothing stops them.)
        self.crit_volatile_copy_events(to, &theirs);
        let mine = self.st_mut(to.0, to.1);
        mine.boosts = theirs.boosts;
        mine.volatiles.assorted.set_focus_energy(false);
        mine.volatiles.assorted.set_dragon_cheer(0);
        mine.volatiles.chi_strike = 0;
        mine.volatiles.laser_focus = 0;
        self.reconcile_volatile_order();
        self.st_mut(to.0, to.1)
            .volatiles
            .assorted
            .set_dragon_cheer(theirs.volatiles.assorted.dragon_cheer());
        self.reconcile_volatile_order();
        self.st_mut(to.0, to.1)
            .volatiles
            .assorted
            .set_focus_energy(theirs.volatiles.assorted.focus_energy());
        self.reconcile_volatile_order();
        self.st_mut(to.0, to.1).volatiles.chi_strike = theirs.volatiles.chi_strike;
        self.reconcile_volatile_order();
        // Laser Focus is added afresh: duration 2, whatever the copied one had left.
        if theirs.volatiles.laser_focus > 0 {
            self.st_mut(to.0, to.1).volatiles.laser_focus = 2;
            self.reconcile_volatile_order();
        }
    }

    /// Commander's onUpdate (also its onStart and onAnySwitchIn), in doubles, not between a
    /// switch-in and its runSwitch, and not while it or its ally is flagged to switch: a
    /// Tatsugiri beside a Dondozo (by base species) that is not commanded yet has its action
    /// cancelled and goes inside it (`commanding`; the Dondozo `commanded`, from it); without
    /// such an ally, `commanding` ends.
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
        let dex = self.dex();
        let base = |b: &Battle, (s, p): (usize, u8)| {
            dex.species(b.mon(s, p).base_species(dex, b.sheet(s, p)))
                .base_species
                .as_str()
        };
        let pair = ally
            .filter(|&a| base(self, (side, pokemon)) == "Tatsugiri" && base(self, a) == "Dondozo");
        let Some(ally) = pair else {
            if self.st(side, pokemon).volatiles.commanding {
                self.st_mut(side, pokemon).volatiles.commanding = false;
                self.reconcile_volatile_order();
            }
            return;
        };
        // (With the ally alive, the onUpdate's other branch, ending `commanding` once the
        // Dondozo has fainted, cannot be reached.)
        if !self.st(side, pokemon).volatiles.commanding
            && self.st(ally.0, ally.1).volatiles.commanded == 0
        {
            self.queue.cancel(side as u8, pokemon);
            self.add_volatile((side, pokemon), "commanding", (side, pokemon));
            self.add_volatile(ally, "commanded", (side, pokemon));
        }
    }

    /// Pastel Veil's onStart (also its onAnySwitchIn): the holder and its allies are cured of
    /// poison.
    pub(super) fn pastel_veil_start(&mut self, side: usize) {
        for (s, p) in self.live_actives(side) {
            if matches!(self.mon(s, p).status, Status::Poison | Status::Toxic) {
                self.clear_status(s, p);
            }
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
    /// the `notransform` ones (the mod's flags, [`Dex::notransform`]: Disguise, Zero to Hero,
    /// Hunger Switch, Protosynthesis, Quark Drive, Neutralizing Gas, Ice Face, Gulp Missile, Tera
    /// Shift and the Embody Aspects; gen9predlc's Commander, Hadron Engine and Orichalcum Pulse
    /// too) are ignored on a transformed Pokémon; and none while
    /// Neutralizing Gas is in effect, see [`Battle::neutralized`]).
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
        if state.transform.species.is_some()
            && !state.transform.flag_cleared
            && state.ability != Ability::NoAbility
            && self
                .dex()
                .notransform
                .iter()
                .any(|id| id == state.ability.showdown_id())
            || state.volatiles.gastro_acid
            || mon.fainted()
            || mon.revived_in_place()
            // Without a Neutralizing Gas Pokémon in the battle, nothing more to look at.
            || self.sheet.neutralizing_gas && self.neutralized(side, pokemon, slot)
        {
            Ability::NoAbility
        } else {
            state.ability
        }
    }

    /// `ignoringAbility`'s Neutralizing Gas part: some active Pokémon (not fainted) holds it,
    /// not under Gastro Acid, not transformed and not `ending` (its End has run), and the
    /// Pokémon's own ability can be suppressed: not `cantsuppress`, not Neutralizing Gas itself,
    /// not behind an Ability Shield, and not a Tatsugiri commanding from inside its Dondozo.
    fn neutralized(&self, side: usize, pokemon: u8, slot: usize) -> bool {
        let state = &self.sides[side].slots[slot];
        state.ability != Ability::NeutralizingGas
            && state.ability != Ability::NoAbility
            && !state.volatiles.commanding
            && self.gas_active()
            && !self.ability_shielded(side, pokemon)
            && !ability_flag(self.dex(), state.ability, "cantsuppress")
    }

    /// `hasItem('Ability Shield')` (its item never reads the ability: no recursion through
    /// Klutz).
    fn ability_shielded(&self, side: usize, pokemon: u8) -> bool {
        self.held_item(side, pokemon) == ItemEffect::AbilityShield
            && self.item(side, pokemon) == ItemEffect::AbilityShield
    }

    /// An active Pokémon's Neutralizing Gas is in effect (see [`Battle::neutralized`]).
    pub(super) fn gas_active(&self) -> bool {
        (0..2).any(|s| {
            (0..self.active_per_side()).any(|slot| {
                let state = &self.sides[s].slots[slot];
                state.ability == Ability::NeutralizingGas
                    && self.sides[s].active[slot].is_some_and(|p| !self.mon(s, p).fainted())
                    && !state.volatiles.gastro_acid
                    && (state.transform.species.is_none() || state.transform.flag_cleared)
                    && state.ability_state == 0
            })
        })
    }

    /// Neutralizing Gas's onSwitchIn (priority 2): no longer `ending`; for every active Pokémon
    /// (but one behind an Ability Shield or commanding from inside its Dondozo), Illusion's End
    /// drops a disguise and a strong weather's ability Ends.
    pub(super) fn neutralizing_gas_switch_in(&mut self, side: usize, pokemon: u8) {
        self.st_mut(side, pokemon).ability_state = 0;
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let Some(p) = self.sides[s].active[slot] else {
                    continue;
                };
                if self.mon(s, p).fainted()
                    || self.ability_shielded(s, p)
                    || self.st(s, p).volatiles.commanding
                {
                    continue;
                }
                if self.st(s, p).volatiles.assorted.illusion() {
                    self.st_mut(s, p).volatiles.assorted.set_illusion(false);
                }
                let ability = self.st(s, p).ability;
                if strong_weather_of(ability).is_some() {
                    self.strong_weather_end(s, p, ability);
                }
            }
        }
    }

    /// Neutralizing Gas's onEnd: unless the holder is transformed, another active Pokémon's
    /// Neutralizing Gas is still in effect, or it is already `ending`, it is now `ending`, and
    /// every other active Pokémon, in speed order (ties shuffled), Starts its ability again
    /// (singleEvent: not if still suppressed), but a `cantsuppress` one or one behind an Ability
    /// Shield; a Gluttony holder's `gluttony` is then cleared.
    fn neutralizing_gas_end(&mut self, side: usize, pokemon: u8) {
        if self.transformed(side, pokemon)
            || (0..2).any(|s| {
                self.sides[s].active[..self.active_per_side()]
                    .iter()
                    .flatten()
                    .any(|&p| {
                        (s, p) != (side, pokemon)
                            && !self.mon(s, p).fainted()
                            && self.has_ability(s, p, Ability::NeutralizingGas)
                    })
            })
            || self.st(side, pokemon).ability_state != 0
        {
            return;
        }
        self.st_mut(side, pokemon).ability_state = 1;
        let (order, n) = self.each_event();
        for &(s, p) in &order[..n] {
            let ability = self.st(s, p).ability;
            if (s, p) == (side, pokemon)
                || ability_flag(self.dex(), ability, "cantsuppress")
                || self.ability_shielded(s, p)
            {
                continue;
            }
            self.ability_start_any_hp(s, p);
            if self.st(s, p).ability == Ability::Gluttony {
                self.st_mut(s, p).ability_state = 0;
            }
        }
    }

    /// A strong weather's ability's End (Primordial Sea, Desolate Land, Delta Stream): if it is
    /// the weather's source, the first other active holder of the ability becomes the source,
    /// or the weather ends.
    pub(super) fn strong_weather_end(&mut self, side: usize, pokemon: u8, ability: Ability) {
        if self.field.weather_source == pokemon_code(side, pokemon) {
            let heir = (0..2)
                .flat_map(|s| {
                    self.sides[s].active[..self.active_per_side()]
                        .iter()
                        .flatten()
                        .map(move |&p| (s, p))
                })
                .find(|&(s, p)| {
                    (s, p) != (side, pokemon)
                        && !self.mon(s, p).fainted()
                        && self.has_ability(s, p, ability)
                });
            match heir {
                Some((s, p)) => self.field.weather_source = pokemon_code(s, p),
                None => self.clear_weather(),
            }
        }
    }

    /// Disguise still up: the ability is not broken and its holder is Mimikyu or Mimikyu-Totem
    /// (not yet busted; Disguise does nothing for other species).
    /// `pokemon.transformed`: Transform's copy is on and Zen Mode's End has not cleared it.
    pub(super) fn transformed(&self, side: usize, pokemon: u8) -> bool {
        let transform = &self.st(side, pokemon).transform;
        transform.species.is_some() && !transform.flag_cleared
    }

    pub(super) fn disguised(&self, side: usize, pokemon: u8) -> bool {
        self.breakable_ability(side, pokemon) == Ability::Disguise
            && matches!(
                self.dex()
                    .species(self.species_of(side, pokemon))
                    .id
                    .as_str(),
                "mimikyu" | "mimikyutotem"
            )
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
        let (mut holders, mut n) = self.unaware_holder_list();
        // Gen 4's Simple has an onModifyBoost of its own (data/mods/gen4/abilities.ts).
        if n > 0
            && self.rules.generation <= 4
            && self.st(side, pokemon).ability == Ability::Simple
            && n < holders.len()
        {
            holders[n] = (side, pokemon);
            n += 1;
        }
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

//! Dynamax (gen 8): the choice, the `dynamax` volatile (data/conditions.ts), Max Moves
//! (sim/battle-actions.ts `getMaxMove` and `getActiveMaxMove`) and their effects.

use super::*;

impl Battle {
    /// The Pokémon has the `dynamax` volatile.
    pub(crate) fn dynamaxed(&self, side: usize, pokemon: u8) -> bool {
        self.st(side, pokemon).volatiles.dynamax > 0
    }

    /// `maxMoveDisabled` for the move in a slot: no PP left, or a Status move (Max Guard) under
    /// Taunt or from an Assault Vest holder (`hasItem`: not while the item is ignored).
    pub(super) fn max_move_disabled(&self, side: usize, pokemon: u8, slot: u8) -> bool {
        if self.pp_of(side, pokemon, slot) == 0 {
            return true;
        }
        self.move_data(side, pokemon, slot).category == Category::Status
            && (self.item(side, pokemon) == ItemEffect::AssaultVest
                || self.st(side, pokemon).volatiles.locks.taunt() > 0)
    }

    /// A move slot disabled by one of the effects that can make a Dynamaxed Pokémon Struggle
    /// (getMoves' `canCauseStruggle`): Encore, Disable, Taunt, Assault Vest, Belch and Stuff
    /// Cheeks.
    fn struggle_disabled(&self, side: usize, pokemon: u8, slot: u8) -> bool {
        let locks = self.st(side, pokemon).volatiles.locks;
        let data = self.move_data(side, pokemon, slot);
        let status = data.category == Category::Status;
        locks.encore() > 0 && !locks.encore_gone() && slot != locks.encore_slot()
            || locks.disable() > 0
                && !locks.disable_gone()
                && !locks.disable_called()
                && slot == locks.disable_slot()
            || locks.taunt() > 0 && status
            || self.item(side, pokemon) == ItemEffect::AssaultVest && status && data.id != "mefirst"
            || data.script == Script::NeedsItem
                && match data.id.as_str() {
                    "belch" => !self.mon(side, pokemon).ate_berry(),
                    "stuffcheeks" => !matches!(self.held_item(side, pokemon), ItemEffect::Berry(_)),
                    _ => false,
                }
    }

    /// The move slots a Dynamaxed Pokémon may choose (each as its Max Move), or `None` when it
    /// must Struggle: getMoves leaves it nothing when every slot is out of PP, disabled for
    /// Max Moves or disabled by an effect that can cause Struggle.
    pub(super) fn dynamaxed_slots(&self, side: usize, pokemon: u8) -> Option<Small<u8, 4>> {
        let count = self.moves_of(side, pokemon).iter().flatten().count() as u8;
        let mut usable = Small::filled(0);
        let mut struggle = true;
        for slot in 0..count {
            let disabled = self.max_move_disabled(side, pokemon, slot);
            if !disabled {
                usable.push(slot);
            }
            struggle &= disabled || self.struggle_disabled(side, pokemon, slot);
        }
        (!struggle && !usable.is_empty()).then_some(usable)
    }

    /// `canDynamax` (getDynamaxRequest): the side has not Dynamaxed (in gen 8, without Dynamax
    /// Clause), the Pokémon is not a Mega, Primal or Ultra forme and cannot Mega Evolve, its
    /// species can Dynamax, and one of its moves is not disabled as a Max Move. (Showdown only
    /// asks when the Pokémon is not locked into a move and has a move it may choose.)
    pub(crate) fn can_dynamax(&self, side: usize, pokemon: u8) -> bool {
        if self.sides[side].dynamax_used || self.dynamaxed(side, pokemon) {
            return false;
        }
        let species = self.dex().species(self.species_of(side, pokemon));
        let count = self.moves_of(side, pokemon).iter().flatten().count() as u8;
        // Nor while Illusion disguises it as a Pokémon that cannot.
        let state = self.st(side, pokemon);
        let disguise = state.volatiles.assorted.illusion().then(|| {
            let sheet = self.sheet(side, state.illusion_of);
            self.mon(side, state.illusion_of)
                .base_species(self.dex(), sheet)
        });
        // Nor while it holds a Z-Crystal (`getItem().zMove`).
        !species.is_mega
            && !species.primal_or_ultra
            && !self.can_mega_evo(side, pokemon)
            && self.z_crystal(side, pokemon).is_none()
            && !species.cannot_dynamax
            && !disguise.is_some_and(|d| self.dex().species(d).cannot_dynamax)
            && (0..count).any(|slot| !self.max_move_disabled(side, pokemon, slot))
    }

    /// The Max Move the Pokémon uses for `base`, a move of `move_type` (getMaxMove, then
    /// getActiveMaxMove): `base` itself for Struggle, or for a type with no Max Move.
    pub(super) fn max_move_data(
        &self,
        side: usize,
        pokemon: u8,
        base: &'static MoveData,
        move_type: Type,
    ) -> &'static MoveData {
        let dex = self.dex();
        match dex.max_move_id(base, move_type, self.sheet(side, pokemon).gigantamax) {
            Some(max) => dex.max_move(max, base),
            None => base,
        }
    }

    /// The Max Move a choice of the move in `slot` names (getMaxMove of the move as written),
    /// which the choice's target is checked against.
    pub(super) fn chosen_max_move(&self, side: usize, pokemon: u8, slot: u8) -> &'static MoveData {
        let base = self.move_data(side, pokemon, slot);
        self.max_move_data(side, pokemon, base, base.move_type)
    }

    /// The type of the move a Dynamaxed Pokémon is about to use as a Max Move, which picks the
    /// Max Move (useMoveInner's ModifyType on the base move): its own onModifyType, then the
    /// user's ability's (the -ates and Normalize change even the moves they otherwise leave
    /// alone, as the active move is a Max Move, but not a damaging Z-Move; Liquid Voice does
    /// nothing for a Dynamaxed Pokémon), then Electrify's and Ion Deluge's.
    pub(super) fn max_base_type(&self, side: usize, user: u8, base: &MoveData) -> Type {
        let own = self
            .own_move_type(side, user, base, false)
            .unwrap_or(base.move_type);
        // The -ates and Normalize leave a damaging Z-Move (known as a move) alone.
        let z_move = base.is_z && base.category != Category::Status;
        let mut move_type = match self.ability(side, user) {
            _ if z_move => own,
            Ability::Normalize => Type::Normal,
            Ability::LiquidVoice => own,
            ability if own == Type::Normal => type_changer(ability).unwrap_or(own),
            _ => own,
        };
        if self.st(side, user).volatiles.assorted.electrify()
            || self.field.ion_deluge > 0 && move_type == Type::Normal
        {
            move_type = Type::Electric;
        }
        move_type
    }

    /// The `dynamax` volatile's addVolatile (runDynamax): the TryAddVolatile event (nothing
    /// stops it), then its onStart: `turns` 0; Minimize's and Substitute's volatiles go, and
    /// Torment's silently; a gulping or gorging Cramorant becomes Cramorant; unless the
    /// Pokémon's base species is Shedinja, its max HP and HP are multiplied by 1.5 + 0.05 per
    /// Dynamax Level, rounded down. The side has Dynamaxed.
    pub(super) fn run_dynamax(&mut self, side: usize, pokemon: u8) {
        let target = (side, pokemon);
        self.reconcile_volatile_order();
        if self.mon(side, pokemon).hp > 0
            && !self.mon(side, pokemon).fainted()
            && !self.dynamaxed(side, pokemon)
        {
            self.immunity_event(target);
            self.try_add_volatile_abilities(target, "dynamax");
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.dynamax = 1;
            volatiles.assorted.set_minimize(false);
            volatiles.substitute = 0;
            volatiles.locks.set_torment(false);
            volatiles.torment_turns = 0;
            let species = self
                .dex()
                .species(self.species_of(side, pokemon))
                .id
                .as_str();
            if matches!(species, "cramorantgulping" | "cramorantgorging")
                && !self.transformed(side, pokemon)
            {
                let cramorant = self.dex().species_id("cramorant").expect("in the dex");
                self.forme_change(side, pokemon, cramorant);
            }
            let base = self.mon(side, pokemon).max_hp();
            self.st_mut(side, pokemon).volatiles.dynamax_base_hp = base;
            if !self.shedinja(side, pokemon) {
                // `1.5 + dynamaxLevel * 0.05`, in floating point as Showdown has it.
                let level = self.sheet(side, pokemon).dynamax_level;
                let ratio = 1.5 + f64::from(level) * 0.05;
                let mon = self.mon_mut(side, pokemon);
                let scaled = |x: u16| (f64::from(x) * ratio).floor() as u16;
                mon.hp = scaled(mon.hp);
                mon.set_max_hp(scaled(base));
            }
        }
        self.reconcile_volatile_order();
        self.sides[side].dynamax_used = true;
    }

    /// The Pokémon's base species is Shedinja (Dynamax leaves its 1 HP alone).
    fn shedinja(&self, side: usize, pokemon: u8) -> bool {
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        self.dex().species(base).name == "Shedinja"
    }

    /// removeVolatile('dynamax'), with its onEnd: unless the base species is Shedinja, the HP
    /// goes back to `getUndynamaxedHP` and the max HP to `baseMaxhp`.
    pub(super) fn end_dynamax(&mut self, side: usize, pokemon: u8) {
        if !self.dynamaxed(side, pokemon) {
            return;
        }
        let base = self.st(side, pokemon).volatiles.dynamax_base_hp;
        let volatiles = &mut self.st_mut(side, pokemon).volatiles;
        volatiles.dynamax = 0;
        volatiles.dynamax_base_hp = 0;
        if !self.shedinja(side, pokemon) {
            let hp = self.undynamaxed_hp_with(side, pokemon, self.mon(side, pokemon).hp, base);
            let mon = self.mon_mut(side, pokemon);
            mon.hp = hp;
            mon.set_max_hp(base);
        }
        self.reconcile_volatile_order();
    }

    /// `baseMaxhp`: the max HP before any Dynamax, which most fractions of max HP are of (the
    /// statuses, weather, Leftovers, Life Orb, the berries, the moves' `heal`...).
    pub(super) fn base_max_hp(&self, side: usize, pokemon: u8) -> u16 {
        if self.dynamaxed(side, pokemon) {
            self.st(side, pokemon).volatiles.dynamax_base_hp
        } else {
            self.mon(side, pokemon).max_hp()
        }
    }

    /// `getUndynamaxedHP(amount)`: an amount of a Dynamaxed Pokémon's HP scaled back to its max
    /// HP before Dynamax, rounded up; unchanged for any other.
    pub(super) fn undynamaxed_hp(&self, side: usize, pokemon: u8, amount: u16) -> u16 {
        if !self.dynamaxed(side, pokemon) {
            return amount;
        }
        let base = self.st(side, pokemon).volatiles.dynamax_base_hp;
        self.undynamaxed_hp_with(side, pokemon, amount, base)
    }

    fn undynamaxed_hp_with(&self, side: usize, pokemon: u8, amount: u16, base: u16) -> u16 {
        let max_hp = u32::from(self.mon(side, pokemon).max_hp()).max(1);
        (u32::from(amount) * u32::from(base)).div_ceil(max_hp) as u16
    }

    /// endTurn: Dynamax ends for each active Pokémon whose `turns` reached 3, fastest first
    /// (updateSpeed and a speed sort, ties shuffled, when more than one).
    pub(super) fn end_dynamax_turns(&mut self) {
        let mut ending: Handlers<(usize, u8)> = Handlers::new();
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                    && self.sides[side].slots[slot].volatiles.dynamax == 4
                {
                    ending.push(Handler::new(0, 0, 0, (side, p)));
                }
            }
        }
        if ending.len() > 1 {
            self.update_speed();
            for h in ending.iter_mut() {
                h.speed = self.st(h.effect.0, h.effect.1).speed;
            }
            self.sort_handlers(&mut ending);
        }
        for h in ending {
            self.end_dynamax(h.effect.0, h.effect.1);
        }
    }

    /// A G-Max move's `self` effect (selfDrops: once for each target it hit), whoever uses it
    /// (unlike the Max Moves', none asks for Dynamax), on the user's foes (`foes()`, in position
    /// order), the user and its allies (`alliesAndSelf()`), or a side.
    fn gmax_effect(&mut self, side: usize, user: u8, data: &MoveData) {
        let source = (side, user);
        let foes = self.live_actives(1 - side);
        let drop = |stat: usize, by: i8| {
            let mut boosts = [0; 7];
            boosts[stat - 1] = by;
            boosts
        };
        match data.id.as_str() {
            // A status drawn for each foe (`sample`): sleep, paralysis or poison.
            "gmaxbefuddle" => {
                for t in foes {
                    let status =
                        [Status::Sleep, Status::Paralysis, Status::Poison][self.rng.sample(3)];
                    self.try_set_status(t, status, source);
                }
            }
            "gmaxcentiferno" | "gmaxsandblast" => {
                for t in foes {
                    self.add_volatile_from(t, "partiallytrapped", source, &data.id);
                }
            }
            "gmaxcuddle" => {
                for t in foes {
                    self.add_volatile(t, "attract", source);
                }
            }
            // Two PP off each foe's last move (a Max Move's base move).
            "gmaxdepletion" => {
                for (s, p) in foes {
                    self.deduct_last_move_pp(s, p, 2);
                }
            }
            // A sixth of each one's max HP (the Dynamaxed one's).
            "gmaxfinale" => {
                for (s, p) in self.live_actives(side) {
                    let sixth = (u32::from(self.mon(s, p).max_hp()) / 6).max(1);
                    self.heal(s, p, sixth);
                }
            }
            "gmaxfoamburst" => {
                for t in foes {
                    self.boost(t, &drop(stat::SPE, -2), source);
                }
            }
            "gmaxgoldrush" | "gmaxsmite" => {
                for t in foes {
                    self.add_volatile(t, "confusion", source);
                }
            }
            // `self.pseudoWeather`: Gravity (nothing while it is up).
            "gmaxgravitas" => {
                self.start_gravity();
            }
            "gmaxmalodor" => {
                for t in foes {
                    self.try_set_status(t, Status::Poison, source);
                }
            }
            // `self.sideCondition`: Aurora Veil on the user's side, with no need for hail (5
            // turns, 8 from a Light Clay holder); nothing while it is up.
            "gmaxresonance" => {
                if self.sides[side].aurora_veil == 0 {
                    self.sides[side].aurora_veil = if self.item(side, user) == ItemEffect::LightClay
                    {
                        8
                    } else {
                        5
                    };
                    self.side_condition_start(side, false);
                }
            }
            // Half the time, the user and its allies with no item get back a berry they used.
            "gmaxreplenish" => {
                if self.rng.chance(1, 2) {
                    return;
                }
                for (s, p) in self.live_actives(side) {
                    let mon = self.mon(s, p);
                    if mon.item().is_none()
                        && let Some(last) = mon.last_item()
                        && matches!(self.dex().item(last).effect, ItemEffect::Berry(_))
                    {
                        self.mon_mut(s, p).set_last_item(None);
                        self.give_item(s, p, last);
                    }
                }
            }
            "gmaxstonesurge" => {
                self.add_hazard(1 - side, Hazard::StealthRock);
            }
            "gmaxsteelsurge" => {
                self.add_hazard(1 - side, Hazard::GmaxSteelsurge);
            }
            // A 4-turn condition on the foes' side (nothing while it is up).
            "gmaxcannonade" | "gmaxvinelash" | "gmaxwildfire" | "gmaxvolcalith" => {
                let kind = crate::battle::GMAX_SIDE
                    .iter()
                    .position(|(id, _)| *id == data.id)
                    .expect("a G-Max side condition");
                if self.sides[1 - side].gmax_side[kind] == 0 {
                    self.sides[1 - side].gmax_side[kind] = 4;
                    self.side_condition_start(1 - side, false);
                }
            }
            // `gmaxchistrike` for the user and its allies: a layer more each time, up to 3 (its
            // onRestart; a new one goes through TryAddVolatile).
            "gmaxchistrike" => {
                for t in self.live_actives(side) {
                    self.reconcile_volatile_order();
                    let layers = self.st(t.0, t.1).volatiles.chi_strike;
                    if layers == 0 {
                        self.immunity_event(t);
                        self.try_add_volatile_abilities(t, "gmaxchistrike");
                        self.st_mut(t.0, t.1).volatiles.chi_strike = 1;
                    } else if layers < 3 {
                        self.st_mut(t.0, t.1).volatiles.chi_strike = layers + 1;
                    }
                    self.reconcile_volatile_order();
                }
            }
            // Torment for 3 turns on each foe not Dynamaxed.
            "gmaxmeltdown" => {
                for t in foes {
                    if !self.dynamaxed(t.0, t.1)
                        && self.add_volatile_from(t, "torment", source, &data.id)
                    {
                        self.st_mut(t.0, t.1).volatiles.torment_turns = 3;
                    }
                }
            }
            // Paralysis or poison, drawn for each foe (`random(2)`).
            "gmaxstunshock" => {
                for t in foes {
                    let status = if self.rng.random(2) == 0 {
                        Status::Paralysis
                    } else {
                        Status::Poison
                    };
                    self.try_set_status(t, status, source);
                }
            }
            // Every Pokémon of the user's side is cured (`side.pokemon`, benched too).
            "gmaxsweetness" => {
                let team: Vec<u8> = self.sides[side].in_battle().collect();
                for p in team {
                    self.clear_status(side, p);
                }
            }
            "gmaxtartness" => {
                for t in foes {
                    self.boost(t, &drop(7, -1), source);
                }
            }
            "gmaxterror" => {
                for t in foes {
                    self.add_volatile(t, "trapped", source);
                }
            }
            "gmaxvoltcrash" => {
                for t in foes {
                    self.try_set_status(t, Status::Paralysis, source);
                }
            }
            // The foes' side loses its screens, Safeguard, Mist and hazards, both sides their
            // hazards, and the terrain ends.
            "gmaxwindrage" => {
                let foe_side = &mut self.sides[1 - side];
                foe_side.reflect = 0;
                foe_side.light_screen = 0;
                foe_side.aurora_veil = 0;
                foe_side.safeguard = 0;
                foe_side.mist = 0;
                foe_side.hazards.clear();
                self.sides[side].hazards.clear();
                self.clear_terrain();
            }
            // G-Max Drum Solo, Fireball, Hydrosnipe, One Blow and Rapid Flow have none.
            _ => {}
        }
    }

    /// G-Max Snooze's onHit (and onAfterSubDamage): a target with no status that can fall asleep
    /// (`runStatusImmunity('slp')`) gets `yawn` half the time.
    pub(super) fn gmax_snooze(&mut self, (s, p): (usize, u8)) {
        let mon = self.mon(s, p);
        if mon.status != Status::None || mon.fainted() {
            return;
        }
        if self
            .dex()
            .type_chart
            .immune_to_effect("slp", &self.types(s, p))
        {
            return;
        }
        self.immunity_event((s, p));
        if self.rng.chance(1, 2) {
            return;
        }
        let source = pokemon_from_code(self.active_pokemon);
        self.add_volatile((s, p), "yawn", source);
    }

    /// A Max Move's `self.onHit` (selfDrops: once for each target it hit), from a Dynamaxed
    /// user: the weather or terrain of its type, or a stat change for the user and its allies
    /// (`alliesAndSelf`), or for the user's foes (`foes`), each in position order.
    pub(super) fn max_move_effect(&mut self, side: usize, user: u8, data: &MoveData) {
        if data.script == Script::GMax {
            self.gmax_effect(side, user, data);
            return;
        }
        if !self.dynamaxed(side, user) {
            return;
        }
        let weather = match data.id.as_str() {
            "maxflare" => Some(Weather::Sun),
            "maxgeyser" => Some(Weather::Rain),
            "maxhailstorm" => Some(Weather::Hail),
            "maxrockfall" => Some(Weather::Sand),
            _ => None,
        };
        if let Some(weather) = weather {
            self.set_weather(weather, (side, user), false);
            return;
        }
        let terrain = match data.id.as_str() {
            "maxlightning" => Some(Terrain::Electric),
            "maxmindstorm" => Some(Terrain::Psychic),
            "maxovergrowth" => Some(Terrain::Grassy),
            "maxstarfall" => Some(Terrain::Misty),
            _ => None,
        };
        if let Some(terrain) = terrain {
            self.set_terrain(terrain, (side, user));
            return;
        }
        let (own_side, stat, stages) = match data.id.as_str() {
            "maxairstream" => (true, stat::SPE, 1),
            "maxknuckle" => (true, stat::ATK, 1),
            "maxooze" => (true, stat::SPA, 1),
            "maxquake" => (true, stat::SPD, 1),
            "maxsteelspike" => (true, stat::DEF, 1),
            "maxdarkness" => (false, stat::SPD, -1),
            "maxflutterby" => (false, stat::SPA, -1),
            "maxphantasm" => (false, stat::DEF, -1),
            "maxstrike" => (false, stat::SPE, -1),
            "maxwyrmwind" => (false, stat::ATK, -1),
            _ => return,
        };
        let mut boosts = [0; 7];
        boosts[stat - 1] = stages;
        let targets = self.live_actives(if own_side { side } else { 1 - side });
        for t in targets {
            self.boost(t, &boosts, (side, user));
        }
    }
}

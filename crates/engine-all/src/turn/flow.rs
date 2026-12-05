//! The turn flow: starting the battle, committing choices, the turn loop, running actions and
//! ending the turn; speed updates and the Update event.

use super::*;

impl Battle {
    /// The battle start after team preview. `commitChoices` sorts the team actions (order 1,
    /// priority `-index`, then speed, ties shuffled); they only reorder the team. Without team
    /// preview there are none, so no sort and no draws. The `start` action
    /// then switches in each side's leads left to right, and their `runSwitch` actions run before
    /// the first turn.
    pub(crate) fn start_battle(&mut self) {
        if self.rules.team_preview {
            let mut team = Vec::new();
            for side in 0..2 {
                let count = usize::from(self.sides[side].brought_count);
                for index in 0..count {
                    let p = self.sides[side].brought[index];
                    team.push((-(index as i64), self.action_speed(side, p)));
                }
            }
            speed_sort(&mut self.rng, &mut team, |a, b| {
                let priority = b.0 - a.0;
                if priority != 0 {
                    priority
                } else {
                    i64::from(b.1) - i64::from(a.1)
                }
            });
        }
        // The `start` action's BattleStart: the species conditions' changes (Zacian and
        // Zamazenta Crowned), whose new moves come with full PP.
        if let Some(started) = self.sheet.started {
            for side in 0..2 {
                for p in 0..self.sides[side].team_size {
                    let (old, new) = (self.sheet(side, p), &started.sides[side][usize::from(p)]);
                    for slot in 0..4 {
                        if old.moves[slot] != new.moves[slot] {
                            self.mon_mut(side, p).pp[slot] = new.max_pp[slot];
                        }
                    }
                }
            }
            self.sheet = started;
        }
        self.mid_turn = true;
        for side in 0..2 {
            let leads = self
                .active_per_side()
                .min(usize::from(self.sides[side].brought_count));
            for slot in 0..leads {
                let p = self.sides[side].brought[slot];
                self.sides[side].set_active(slot, p);
                self.sides[side].slots[slot] = self.fresh_state(side, p);
                self.note_switch_in(side, slot);
                self.before_switch_in(side, slot);
                self.insert_action(Action {
                    kind: ActionKind::RunSwitch,
                    side: side as u8,
                    pokemon: p,
                    ..Action::default()
                });
            }
        }
        // (The `start` action's runAction no longer ends with gens 1-4's eachEvent('Update'):
        // Showdown 437926906. Its leads' switchIn meets no hazards and, at full health, nothing
        // in gens 1-2's AfterSwitchInSelf.)
        self.turn_loop();
    }

    /// Records the order of a switch-in into `slot` (see [`crate::battle::Side::switch_order`]).
    pub(super) fn note_switch_in(&mut self, side: usize, slot: usize) {
        if let Some(p) = self.sides[side].active[slot] {
            self.sides[side].seen |= 1 << p;
        }
        self.sides[side].switch_order[slot] = self.switch_count;
        self.sides[side].ability_order[slot] = self.switch_count;
        self.switch_count = self.switch_count.wrapping_add(1);
    }

    /// A new ability state (`initEffectState`) for an active Pokémon whose ability is set: it
    /// comes after every earlier one (see [`crate::battle::Side::ability_order`]).
    pub(super) fn renew_ability_state(&mut self, side: usize, pokemon: u8) {
        if let Some(slot) = self.slot_of(side, pokemon) {
            self.sides[side].ability_order[slot] = self.switch_count;
            self.switch_count = self.switch_count.wrapping_add(1);
        }
    }

    /// `updateSpeed`: refresh the cached speed of every active Pokémon that has not fainted.
    /// Returns whether a speed event can draw (two or more Unaware holders tie, see
    /// [`Battle::unaware_ties`], or Tailwind and the swamp on one side, see
    /// [`Battle::speed_stat_ties`]). If not, until the battle changes, an active Pokémon's speed
    /// event gives its cached speed with no draws (see [`Battle::get_action_speed`]).
    pub(super) fn update_speed(&mut self) -> bool {
        // The holders are the same for every Pokémon: fewer than two draw nothing. Tailwind and
        // the swamp tie on their side's Pokémon (see [`Battle::speed_stat_ties`]).
        let ties = self.unaware_holders() >= 2 || (0..2).any(|side| self.side_speed_ties(side));
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    if ties {
                        self.speed_stat_ties((side, p));
                    }
                    let speed = self.action_speed(side, p) as i16;
                    self.sides[side].slots[slot].speed = speed;
                }
            }
        }
        ties
    }

    /// `eachEvent`: no event handlers run yet, but Showdown first sorts the active Pokémon that
    /// have not fainted by cached speed, which shuffles ties.
    /// Returns the Pokémon in the order the event visits them, with their count.
    pub(super) fn each_event(&mut self) -> ([(usize, u8); 2 * MAX_ACTIVE], usize) {
        // Each Pokémon's handler differs from the others only by its speed (the slot's cached
        // one), so they sort by speed alone, as (speed, side, Pokémon).
        let mut actives = [(0i16, 0u8, 0u8); 2 * MAX_ACTIVE];
        let mut n = 0;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    actives[n] = (self.sides[side].slots[slot].speed, side as u8, p);
                    n += 1;
                }
            }
        }
        speed_sort(&mut self.rng, &mut actives[..n], |a, b| {
            i64::from(b.0) - i64::from(a.0)
        });
        (actives.map(|(_, side, p)| (usize::from(side), p)), n)
    }

    /// `eachEvent('Update')`: the active Pokémon in speed order (see [`Battle::each_event`]), and
    /// Attract's and Syrup Bomb's onUpdate, which end them once the Pokémon that caused them is
    /// no longer active.
    pub(super) fn update(&mut self) {
        if self.update_is_quiet() {
            return;
        }
        let (order, n) = self.each_event();
        for &(side, pokemon) in &order[..n] {
            // Most Pokémon have none of what the handlers below act on (they run several times
            // an action): skip them.
            if self.update_does_nothing(side, pokemon) {
                continue;
            }
            // runEvent('Update') gathers and sorts the Pokémon's handlers before any runs:
            // Attract's, Syrup Bomb's and Fling's tie (each only affects itself, so they run in a
            // fixed order), which draws only the shuffle; an Attract that the ability's handler
            // ends below (Oblivious given by Entrainment) still takes part.
            let gathered = self.st(side, pokemon).volatiles;
            let tied = [
                gathered.assorted.attract() != 0,
                gathered.lingering.syrup_bomb() > 0,
                gathered.assorted.fling(),
                gathered.telekinesis > 0,
            ]
            .into_iter()
            .filter(|&h| h)
            .count();
            // The ability's onUpdate (sub-order 7, after the volatiles', which do nothing to these)
            // cures what it guards against, gained before the ability: Insomnia and Vital Spirit
            // wake, Limber cures paralysis, Immunity and Pastel Veil poison, Magma Armor
            // freezing, Water Bubble, Thermal Exchange and Water Veil burns; Oblivious ends Attract and Taunt, Own Tempo confusion.
            match (
                self.breakable_ability(side, pokemon),
                self.mon(side, pokemon).status,
            ) {
                (Ability::Insomnia | Ability::VitalSpirit, Status::Sleep)
                | (Ability::Limber, Status::Paralysis)
                | (Ability::Immunity | Ability::PastelVeil, Status::Poison | Status::Toxic)
                | (Ability::MagmaArmor, Status::Freeze)
                | (
                    Ability::WaterBubble | Ability::ThermalExchange | Ability::WaterVeil,
                    Status::Burn,
                ) => {
                    self.clear_status(side, pokemon);
                }
                // (Gen 5's ends only Attract: data/mods/gen5/abilities.ts.)
                (Ability::Oblivious, _) => {
                    let gen5 = self.rules.generation <= 5;
                    let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                    volatiles.assorted.set_attract(0);
                    if !gen5 {
                        volatiles.locks.set_taunt(0);
                    }
                }
                (Ability::OwnTempo, _) => self.st_mut(side, pokemon).volatiles.confusion = 0,
                _ => {}
            }
            // Disguise's: once a move has busted it, Mimikyu becomes Mimikyu-Busted and loses
            // 1/8 of its max HP.
            if self.disguised(side, pokemon) && self.st(side, pokemon).ability_state != 0 {
                self.bust_disguise(side, pokemon);
            }
            // Ice Face's: once a physical move has broken it (`busted`), Eiscue becomes
            // Eiscue-Noice for good.
            if self.ability(side, pokemon) == Ability::IceFace
                && self.st(side, pokemon).ability_state != 0
                && self.dex().species(self.species_of(side, pokemon)).id == "eiscue"
            {
                self.ice_face_change(side, pokemon, true);
            }
            // The tie among the volatiles' handlers gathered above.
            let volatiles = self.st(side, pokemon).volatiles;
            self.tie_draw(tied);
            // fling's onUpdate: the thrown item is gone (it becomes `lastItem`). A user knocked
            // out before this Update (a Jaboca Berry) keeps it: setItem('') refuses at 0 HP, while
            // `lastItem`, `usedItemThisTurn` and AfterUseItem go ahead.
            if volatiles.assorted.fling() {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_fling(false);
                if self.mon(side, pokemon).hp == 0 {
                    let mon = self.mon_mut(side, pokemon);
                    let item = mon.item();
                    mon.set_last_item(item);
                    if let Some(slot) = self.slot_of(side, pokemon) {
                        self.sides[side].slots[slot].used_item = true;
                    }
                    self.after_use_item(side, pokemon);
                } else {
                    self.use_item(side, pokemon);
                }
            }
            // telekinesis's onUpdate: it ends on a Mega Gengar (`baseSpecies.name`).
            if volatiles.telekinesis > 0 {
                let dex = self.dex();
                let base = self
                    .mon(side, pokemon)
                    .base_species(dex, self.sheet(side, pokemon));
                if dex.species(base).name == "Gengar-Mega" {
                    self.st_mut(side, pokemon).volatiles.telekinesis = 0;
                }
            }
            // attract's onUpdate: it ends once its source is no longer active.
            let attract = self.st(side, pokemon).volatiles.assorted.attract();
            if attract != 0 {
                let (s, p) = pokemon_from_code(attract);
                if self.slot_of(s, p).is_none() || self.mon(s, p).fainted() {
                    self.st_mut(side, pokemon).volatiles.assorted.set_attract(0);
                }
            }
            let lingering = self.st(side, pokemon).volatiles.lingering;
            if lingering.syrup_bomb() > 0 {
                let (s, p) = lingering.syrup_source();
                if self.slot_of(s, p).is_none() || self.mon(s, p).fainted() {
                    self.st_mut(side, pokemon)
                        .volatiles
                        .lingering
                        .set_syrup_bomb_duration(0);
                }
            }
            // Trace's and Commander's onUpdate (an ability's, after the volatiles').
            self.trace_update(side, pokemon);
            if self.ability(side, pokemon) == Ability::Commander {
                self.commander_update(side, pokemon);
            }
            // The item's onUpdate (sub-order 8, last): a berry whose condition holds is eaten.
            if let ItemEffect::Berry(berry) = self.item(side, pokemon)
                && self.berry_condition(side, pokemon, berry)
            {
                // Mystery Berry's adds `leppaberry` (TryAddVolatile runs) to carry the slot to
                // its onEat, which removes it; it stays if the berry is not eaten (Unnerve).
                if berry == Berry::Mystery {
                    if self.try_add_volatile_abilities((side, pokemon), "leppaberry")
                        && !self.st(side, pokemon).volatiles.leppa_berry
                    {
                        self.st_mut(side, pokemon).volatiles.leppa_berry = true;
                        self.reconcile_volatile_order();
                    }
                    self.mystery_slot = self.mystery_berry_slot(side, pokemon);
                }
                self.eat_item(side, pokemon, false);
                self.mystery_slot = None;
            }
            // Berry Juice's onUpdate: at half HP or less, TryHeal (Heal Block says no; gen 4's
            // lets it through), then useItem and heal(20).
            if self.item(side, pokemon) == ItemEffect::BerryJuice
                && self.berry_juice_condition(side, pokemon)
                && (self.rules.generation <= 4
                    || self.st(side, pokemon).volatiles.locks.heal_block() == 0)
                && self.use_item_by((side, pokemon), (side, pokemon))
            {
                self.heal(side, pokemon, 20);
            }
            // Berserk Gene's onUpdate: used up (+2 Attack, its `boosts`), then confusion.
            if self.item(side, pokemon) == ItemEffect::BerserkGene
                && self.use_item_by((side, pokemon), (side, pokemon))
            {
                self.add_volatile_from(
                    (side, pokemon),
                    "confusion",
                    (side, pokemon),
                    "berserkgene",
                );
            }
            // Mental Herb's onUpdate: Attract, Taunt, Encore, Torment, Disable or Heal Block uses
            // it up, ending all of them.
            if self.item(side, pokemon) == ItemEffect::MentalHerb
                && self.mental_herb_conditions(side, pokemon)
            {
                self.use_item(side, pokemon);
                self.cure_mental_herb_conditions(side, pokemon);
            }
            // Booster Energy's onUpdate (not while suppressed).
            if self.item(side, pokemon) == ItemEffect::BoosterEnergy {
                self.booster_energy_update(side, pokemon);
            }
        }
    }

    /// [`Battle::update`] would do nothing and draw nothing: no active Pokémon has
    /// anything its handlers act on ([`Battle::update_does_nothing`]; with no handler running,
    /// none can give another something), and no two have the same speed, so `each_event`'s
    /// sort, which only orders them, has no tie to shuffle.
    fn update_is_quiet(&self) -> bool {
        let mut speeds = [0i16; 2 * MAX_ACTIVE];
        let mut n = 0;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    if !self.update_does_nothing_in(side, slot, p) {
                        return false;
                    }
                    speeds[n] = self.sides[side].slots[slot].speed;
                    n += 1;
                }
            }
        }
        (0..n).all(|i| (i + 1..n).all(|j| speeds[i] != speeds[j]))
    }

    /// Two of the Pokémon [`Battle::each_event`] sorts have the same speed: without that its
    /// sort draws nothing (`speed_sort` shuffles only groups of equal items).
    fn active_speeds_tie(&self) -> bool {
        let mut speeds = [0i16; 2 * MAX_ACTIVE];
        let mut n = 0;
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[side].active[slot]
                    && !self.mon(side, p).fainted()
                {
                    speeds[n] = self.sides[side].slots[slot].speed;
                    n += 1;
                }
            }
        }
        !(0..n).all(|i| (i + 1..n).all(|j| speeds[i] != speeds[j]))
    }

    /// [`Battle::update`]'s handlers would do nothing to the Pokémon (and draw nothing): its
    /// ability (as held, so whether or not it is suppressed) is none they act on, it has no
    /// Attract, Syrup Bomb or Fling volatile, and it holds neither a Mental Herb nor a berry
    /// whose condition holds.
    fn update_does_nothing(&self, side: usize, pokemon: u8) -> bool {
        match self.slot_of(side, pokemon) {
            Some(slot) => self.update_does_nothing_in(side, slot, pokemon),
            None => self.update_does_nothing_state(&NOT_ACTIVE, side, pokemon),
        }
    }

    /// [`Battle::update_does_nothing`] for the Pokémon active in `slot`.
    fn update_does_nothing_in(&self, side: usize, slot: usize, pokemon: u8) -> bool {
        self.update_does_nothing_state(&self.sides[side].slots[slot], side, pokemon)
    }

    fn update_does_nothing_state(&self, state: &ActiveState, side: usize, pokemon: u8) -> bool {
        let volatiles = &state.volatiles;
        !matches!(
            state.ability,
            Ability::Insomnia
                | Ability::VitalSpirit
                | Ability::Limber
                | Ability::Immunity
                | Ability::MagmaArmor
                | Ability::WaterBubble
                | Ability::ThermalExchange
                | Ability::WaterVeil
                | Ability::PastelVeil
                | Ability::Oblivious
                | Ability::OwnTempo
                | Ability::Disguise
                | Ability::IceFace
                | Ability::Trace
                | Ability::Commander
        ) && volatiles.assorted.attract() == 0
            && volatiles.telekinesis == 0
            && volatiles.lingering.syrup_bomb() == 0
            && !volatiles.assorted.fling()
            && match self.held_item(side, pokemon) {
                ItemEffect::MentalHerb | ItemEffect::BoosterEnergy | ItemEffect::BerserkGene => {
                    false
                }
                // A berry is eaten here only when its condition holds (a Sitrus Berry
                // above half HP does nothing, and most berries wait).
                ItemEffect::Berry(berry) => !self.berry_condition(side, pokemon, berry),
                ItemEffect::BerryJuice => !self.berry_juice_condition(side, pokemon),
                _ => true,
            }
    }

    /// Disguise's forme change to Mimikyu-Busted (permanent: `setSpecies`, which resets the
    /// types, the stored stats and the cached speed, to the raw Speed stat), then
    /// `damage(baseMaxhp / 8)` from the species, truncated and at least 1.
    pub(super) fn bust_disguise(&mut self, side: usize, pokemon: u8) {
        let sheet = self.sheet(side, pokemon);
        self.mon_mut(side, pokemon).set_forme_changed();
        let stored = *sheet.forme_stats(self.mon(side, pokemon).mega_evolved());
        let state = self.st_mut(side, pokemon);
        state.stats.copy_from_slice(&stored[1..]);
        state.speed = stored[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.added_type = 0;
        state.removed_types = 0;
        // Gen 7's Disguise (data/mods/gen7/abilities.ts) costs no HP.
        if self.rules.generation >= 8 {
            let damage = (u32::from(self.base_max_hp(side, pokemon)) / 8).max(1);
            self.deal_damage(side, pokemon, damage);
        }
    }

    /// `formeChange` to `forme` for as long as the Pokémon stays in (`setSpecies`): the types,
    /// the stored stats and the cached speed become the forme's.
    pub(super) fn forme_change(&mut self, side: usize, pokemon: u8, forme: crate::dex::SpeciesId) {
        let stats = self.species_stats(side, pokemon, forme);
        let base = self
            .mon(side, pokemon)
            .base_species(self.dex(), self.sheet(side, pokemon));
        let state = self.st_mut(side, pokemon);
        state.forme = (forme != base).then_some(forme);
        state.stats.copy_from_slice(&stats[stat::ATK..=stat::SPE]);
        state.speed = stats[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.added_type = 0;
        state.removed_types = 0;
    }

    /// `runMegaEvo`: `formeChange` to the Mega forme (permanent, from the Mega Stone), the side's
    /// one Mega Evolution used (for Ultra Burst, from Ultranecrozium Z: its one Ultra Burst),
    /// then AfterMega.
    ///
    /// formeChange: `setSpecies` resets the types, the stored stats and the cached speed (the
    /// Mega forme's raw Speed); a transformed Pokémon becomes the Mega forme but keeps its copied
    /// moves. The Mega forme keeps the base forme's HP stat, so `updateMaxHp` changes nothing.
    /// Mega Evolution counts as acting this turn (`moveThisTurnResult`). Champions clears the
    /// ability of a Pokémon disguised by Illusion first, so no End runs and the disguise stays;
    /// then `setAbility` (from a forme change: no SetAbility event) Ends the old ability and
    /// Starts the Mega forme's, which becomes the base ability too.
    pub(super) fn run_mega_evo(&mut self, side: usize, pokemon: u8) {
        let mega = self
            .sheet(side, pokemon)
            .mega
            .expect("only a Pokémon with a Mega forme chooses Mega Evolution");
        debug_assert_eq!(
            mega.stats[stat::HP],
            self.sheet(side, pokemon).stats[stat::HP]
        );
        self.mon_mut(side, pokemon).set_mega_evolved();
        let state = self.st_mut(side, pokemon);
        if state.transform.species.is_some() {
            state.transform.species = Some(mega.species);
        }
        state
            .stats
            .copy_from_slice(&mega.stats[stat::ATK..=stat::SPE]);
        state.speed = mega.stats[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.added_type = 0;
        state.removed_types = 0;
        state.move_result = MoveResult::Success;
        if state.volatiles.assorted.illusion() {
            state.ability = Ability::NoAbility;
            self.mon_mut(side, pokemon).set_kept_illusion(true);
        }
        if self.mon(side, pokemon).hp > 0 {
            self.set_ability((side, pokemon), mega.ability);
        }
        if mega.ultra {
            self.sides[side].ultra_used = true;
        } else {
            self.sides[side].mega_used = true;
        }
        // runEvent('AfterMega'): White Herb's, Mirror Herb's, Eject Pack's and Opportunist's
        // onAnyAfterMega, from every live holder.
        let kinds = [
            ItemEffect::WhiteHerb,
            ItemEffect::MirrorHerb,
            ItemEffect::EjectPack,
        ];
        let mut handlers = self.waiting_item_handlers(&kinds, |t, kind| (t, Some(kind)));
        handlers.extend(self.opportunist_handlers(|t| (t, None)));
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            match h.effect {
                (t, Some(kind)) => self.waiting_item(t, kind, (side, pokemon)),
                (t, None) => self.opportunist_copy(t),
            }
        }
    }

    /// The Blue Orb's and Red Orb's onSwitchIn: an active, untransformed Kyogre (Groudon) holding
    /// its orb takes its Primal forme for good (formeChange, permanent: stats, types and
    /// ability, which starts; no Terastallization after). Not a Mega Evolution: the side's
    /// stays unused.
    pub(super) fn primal_reversion(&mut self, side: usize, pokemon: u8) {
        let Some(primal) = self.sheet(side, pokemon).mega.filter(|m| m.primal) else {
            return;
        };
        let orb = self
            .mon(side, pokemon)
            .item()
            .map(|id| self.dex().item(id).id.as_str());
        let holds_orb = match self
            .dex()
            .species(self.sheet(side, pokemon).species)
            .name
            .as_str()
        {
            "Kyogre" => orb == Some("blueorb"),
            "Groudon" => orb == Some("redorb"),
            _ => false,
        };
        if !holds_orb
            || self.mon(side, pokemon).mega_evolved()
            || self.st(side, pokemon).transform.species.is_some()
            || self.mon(side, pokemon).hp == 0
        {
            return;
        }
        let mon = self.mon_mut(side, pokemon);
        mon.set_mega_evolved();
        mon.set_tera_lost();
        let state = self.st_mut(side, pokemon);
        state
            .stats
            .copy_from_slice(&primal.stats[stat::ATK..=stat::SPE]);
        state.speed = primal.stats[stat::SPE] as i16;
        state.set_types = [0, 0];
        state.added_type = 0;
        state.removed_types = 0;
        if state.volatiles.assorted.illusion() {
            state.ability = Ability::NoAbility;
            self.mon_mut(side, pokemon).set_kept_illusion(true);
        }
        self.set_ability((side, pokemon), primal.ability);
    }

    /// `terastallize`: the Pokémon becomes its Tera type (until it faints), its side can
    /// Terastallize no more, it loses any added type, and runEvent('AfterTerastallization')
    /// runs Opportunist's and Mirror Herb's onAnyAfterTerastallization from every live holder.
    pub(super) fn terastallize(&mut self, side: usize, pokemon: u8) {
        if self.mon(side, pokemon).terastallized() {
            return;
        }
        // An Ogerpon whose Tera type is not one of its masks' crashes the game: Showdown does
        // nothing.
        let dex = self.dex();
        let species = dex.species(self.species_of(side, pokemon));
        if species.base_species == "Ogerpon"
            && !matches!(
                self.sheet(side, pokemon).tera_type,
                Type::Fire | Type::Grass | Type::Rock | Type::Water
            )
        {
            return;
        }
        self.mon_mut(side, pokemon).set_terastallized(true);
        self.sides[side].tera_used = true;
        self.st_mut(side, pokemon).added_type = 0;
        self.st_mut(side, pokemon).attacked_by &= !ActiveState::TYPE_NOT_KNOWN;
        // Ogerpon becomes its Tera forme, Terapagos-Terastal Terapagos-Stellar, for good (a
        // formeChange with no source: formeRegression, and the forme's ability).
        let tera_forme = if species.base_species == "Ogerpon" {
            let own = species
                .battle_only
                .first()
                .map_or(species.id.as_str(), |b| b.as_str());
            let own = crate::dex::to_id(own);
            Some(if own == "ogerpon" {
                "ogerpontealtera".to_string()
            } else {
                format!("{own}tera")
            })
        } else if species.id == "terapagosterastal" {
            Some("terapagosstellar".to_string())
        } else {
            None
        };
        if let Some(forme) = tera_forme.and_then(|f| dex.species_id(&f)) {
            self.perm_forme_change(side, pokemon, forme);
        }
        // A Morpeko (not transformed) Terastallized in its Hangry forme keeps it as its base
        // forme, until it faints (formeRegression).
        let transformed = self.st(side, pokemon).transform.species.is_some();
        if !transformed && self.dex().species(self.species_of(side, pokemon)).id == "morpekohangry"
        {
            self.mon_mut(side, pokemon).set_forme_changed();
        }
        // AfterTerastallization: Mirror Herb's and Opportunist's (onAny), and the Pokémon's
        // Teraform Zero (a Terapagos-Stellar clears the weather and the terrain).
        #[derive(Clone, Copy)]
        enum AfterTera {
            Item((usize, u8), ItemEffect),
            Opportunist((usize, u8)),
            TeraformZero,
        }
        let mut handlers = self.waiting_item_handlers(&[ItemEffect::MirrorHerb], |t, kind| {
            AfterTera::Item(t, kind)
        });
        handlers.extend(self.opportunist_handlers(AfterTera::Opportunist));
        if self.st(side, pokemon).ability == Ability::TeraformZero {
            let effect = AfterTera::TeraformZero;
            handlers.push(self.handler((side, pokemon), 0, sub_order::ABILITY, effect));
        }
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            match h.effect {
                AfterTera::Item(t, kind) => self.waiting_item(t, kind, (side, pokemon)),
                AfterTera::Opportunist(t) => self.opportunist_copy(t),
                AfterTera::TeraformZero => {
                    let base = self
                        .mon(side, pokemon)
                        .base_species(self.dex(), self.sheet(side, pokemon));
                    if self.ability(side, pokemon) == Ability::TeraformZero
                        && self.dex().species(base).name == "Terapagos-Stellar"
                    {
                        self.clear_weather();
                        self.clear_terrain();
                    }
                }
            }
        }
    }

    /// `commitChoices`: queue and sort the new actions ahead of any left over, then run the turn.
    /// A [`ActionKind::MegaEvo`] action goes just before the move it was chosen with.
    pub(super) fn commit_choices(&mut self, actions: &[Action]) {
        // Resolving changes nothing a speed depends on (see `get_action_speed`).
        let cached = !self.update_speed();
        let old = self.queue;
        self.queue.clear();
        let (mut mega, mut tera, mut dynamax) = (None, None, None);
        for &action in actions {
            if action.kind == ActionKind::MegaEvo {
                mega = Some(action);
                continue;
            }
            if action.kind == ActionKind::Terastallize {
                tera = Some(action);
                continue;
            }
            if action.kind == ActionKind::RunDynamax {
                dynamax = Some(action);
                continue;
            }
            // Gen 4's Focus Punch has a beforeTurnCallback instead (data/mods/gen4/moves.ts).
            let gen4_focus = action.kind == ActionKind::Move
                && self.rules.generation <= 4
                && self
                    .move_data(usize::from(action.side), action.pokemon, action.move_slot)
                    .script
                    == Script::FocusPunch;
            // resolveAction: a move with a priorityChargeCallback first queues that (not a Max
            // Move, nor one chosen as a Z-Move).
            if action.kind == ActionKind::Move
                && !action.max
                && !action.z
                && !gen4_focus
                && matches!(
                    self.move_data(usize::from(action.side), action.pokemon, action.move_slot)
                        .script,
                    Script::ChillyReception
                        | Script::FocusPunch
                        | Script::BeakBlast
                        | Script::ShellTrap
                )
            {
                // It has no target location, so resolving it draws a random target.
                let charge = self.resolve_with(
                    Action {
                        kind: ActionKind::PriorityChargeMove,
                        target: 0,
                        ..action
                    },
                    cached,
                );
                self.queue.push(charge);
            }
            // resolveAction: a move chosen with Dynamax queues `runDynamax`, one chosen with
            // Terastallization `terastallize`, and one chosen with Mega Evolution `megaEvo`
            // (after the priority-charge action, in that order, before the before-turn one).
            if let Some(dynamax) = dynamax.take() {
                let dynamax = self.resolve_with(dynamax, cached);
                self.queue.push(dynamax);
            }
            if let Some(tera) = tera.take() {
                let tera = self.resolve_with(tera, cached);
                self.queue.push(tera);
            }
            // (None for a Pokémon in a Sky Drop, `isSkyDropped`: its move is still `action.mega`,
            // deferred in gen 7 with nothing to requeue it.)
            let with_mega = mega.is_some();
            if let Some(mega) = mega.take()
                && !self.sky_dropped(usize::from(mega.side), mega.pokemon)
            {
                let mega = self.resolve_with(mega, cached);
                self.queue.push(mega);
            }
            // resolveAction: a move with a beforeTurnCallback first queues that, resolved first
            // (not a Max Move, nor one chosen as a Z-Move).
            if action.kind == ActionKind::Move
                && !action.max
                && !action.z
                && (match self
                    .move_data(usize::from(action.side), action.pokemon, action.move_slot)
                    .script
                {
                    // (Gens 1-2's Counter and Mirror Coat have no beforeTurnCallback.)
                    Script::Counter => self.rules.generation >= 3,
                    Script::Pursuit => true,
                    _ => false,
                } || gen4_focus)
            {
                let before = self.resolve_with(
                    Action {
                        kind: ActionKind::BeforeTurnMove,
                        ..action
                    },
                    cached,
                );
                self.queue.push(before);
            }
            // Gen 7 defers a Mega Evolving Pokémon's move (`deferPriority`): no priority or
            // speed until the Mega Evolution has run (see `requeue_after_mega`).
            let deferred = with_mega && self.rules.generation == 7;
            let mut resolved = self.resolve_action(action, cached, !deferred);
            if deferred {
                resolved.priority = 0;
                resolved.speed = 0;
            }
            self.queue.push(resolved);
        }
        self.sort_queue();
        for action in old.iter() {
            self.queue.push(action);
        }
        self.turn_loop();
    }

    /// `runEvent('DisableMove')`, then `runEvent('TrapPokemon')`, for every active Pokémon at the
    /// end of a turn. The engine derives the disabled moves when choices are listed, but the
    /// event still sorts its handlers (the Pokémon's own Taunt, Encore, Disable, Torment, Throat
    /// Chop, Heal Block and choicelock, its foes' Imprison, and Gravity's), and each tie draws a
    /// shuffle.
    pub(super) fn disable_move_event(&mut self) {
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let Some(pokemon) = self.sides[side].active[slot] else {
                    continue;
                };
                let mon = self.mon(side, pokemon);
                if mon.fainted() {
                    continue;
                }
                // Gen 1's onDisableMove handlers: sleep's and freeze's (a status: sub-order 0),
                // Disable's, Bide's and partialtrappinglock's (0), partiallytrapped's and
                // fakepartiallytrapped's (priority 1). Equal ones tie (data/mods/gen1).
                if self.rules.generation == 1 {
                    let v = self.st(side, pokemon).volatiles;
                    let status = matches!(mon.status, Status::Sleep | Status::Freeze);
                    let mut handlers: Handlers<()> = Handlers::new();
                    let target = (side, pokemon);
                    for (present, priority, sub) in [
                        (status, 0, sub_order::STATUS),
                        (v.locks.disable() > 0, 0, sub_order::CONDITION),
                        (v.bide.duration() > 0, 0, sub_order::CONDITION),
                        (v.gen1_lock != 0, 0, sub_order::CONDITION),
                        (v.traps.bind() > 0, 1, sub_order::CONDITION),
                        (v.gen1_fake != 0, 1, sub_order::CONDITION),
                    ] {
                        if present {
                            handlers.push(self.handler(target, priority, sub, ()));
                        }
                    }
                    if handlers.len() >= 2 {
                        self.sort_handlers(&mut handlers);
                    }
                    continue;
                }
                let state = self.st(side, pokemon);
                let locks = state.volatiles.locks;
                let choice_lock = state.volatiles.assorted.choice_lock();
                let own = [
                    locks.taunt() > 0,
                    locks.encore() > 0,
                    locks.disable() > 0,
                    locks.torment(),
                    locks.throat_chop() > 0,
                    locks.heal_block() > 0,
                    choice_lock.is_some(),
                ];
                let imprisoners = (0..self.active_per_side()).filter(|&foe_slot| {
                    self.sides[1 - side].active[foe_slot].is_some_and(|p| {
                        !self.mon(1 - side, p).fainted()
                            && self.st(1 - side, p).volatiles.locks.imprison()
                    })
                });
                // Fewer than two handlers sort with no draw (most Pokémon have none, so the
                // list is not built).
                // Assault Vest's onDisableMove (an item's: gathered even if suppressed).
                let vest = self.held_item(side, pokemon) == ItemEffect::AssaultVest;
                let count = own.iter().filter(|&&h| h).count()
                    + imprisoners.clone().count()
                    + usize::from(self.field.gravity > 0)
                    + usize::from(vest);
                if count >= 2 {
                    let mut handlers: Handlers<()> = own
                        .into_iter()
                        .filter(|&h| h)
                        .map(|_| self.handler((side, pokemon), 0, sub_order::CONDITION, ()))
                        .collect();
                    if vest {
                        handlers.push(self.handler((side, pokemon), 0, sub_order::ITEM, ()));
                    }
                    for foe_slot in imprisoners {
                        let p = self.sides[1 - side].active[foe_slot].expect("an imprisoner");
                        handlers.push(self.handler((1 - side, p), 0, sub_order::CONDITION, ()));
                    }
                    if self.field.gravity > 0 {
                        handlers.push(self.gravity_handler(0, ()));
                    }
                    self.sort_handlers(&mut handlers);
                }
                // Gravity's onDisableMove runs for each (see `Field::gravity_ran`).
                self.field.gravity_ran |= self.field.gravity > 0;
                // choicelock's onDisableMove ends it without a Choice item, or locked into a move
                // the Pokémon does not have (Struggle, or one Transform replaced).
                if choice_lock.is_some_and(|lock| {
                    lock >= STRUGGLE || !self.held_item(side, pokemon).is_choice()
                }) {
                    self.st_mut(side, pokemon)
                        .volatiles
                        .assorted
                        .set_choice_lock(None);
                }
                // From gen 7 an `attackedBy` entry makes knownType true (getLastAttackedBy);
                // then the entries of attackers no longer active go.
                let attacked = self.st(side, pokemon).attacked_by;
                if attacked != 0 {
                    let mut kept = if self.rules.generation >= 7
                        && attacked & !ActiveState::TYPE_NOT_KNOWN != 0
                    {
                        0
                    } else {
                        attacked & ActiveState::TYPE_NOT_KNOWN
                    };
                    for s in 0..2 {
                        for (s, p) in self.live_actives(s) {
                            kept |= attacked & ActiveState::attacker_bit(s, p);
                        }
                    }
                    self.st_mut(side, pokemon).attacked_by = kept;
                }
                // runEvent('TrapPokemon'): the Pokémon's trapping volatiles tie (Fairy Lock's
                // field handler does not), and so do equally fast foes' Shadow Tag, Arena Trap
                // and Magnet Pull handlers (onFoeTrapPokemon, gathered whether or not
                // suppressed).
                let state = self.st(side, pokemon);
                let traps = state.volatiles.traps;
                // (No Retreat traps through the `trapped` it adds, since Showdown d12b9c1e9.)
                let holders = [
                    traps.trapped_by() != 0,
                    traps.bind() > 0,
                    traps.octolock() != 0,
                    state.volatiles.lingering.ingrain(),
                ];
                self.tie_draw(holders.iter().filter(|&&h| h).count());
                // Every foe holding `skydrop` (onFoeTrapPokemon, priority -15: last in the sort),
                // whomever it lifted: two equally fast ones tie (Mankey and a Pokémon that
                // transformed into it, each mid-Sky Drop).
                let sky_drops: Handlers<()> = self
                    .sky_drops()
                    .filter(|&(holder, _)| holder.0 != side)
                    .map(|(holder, _)| self.handler(holder, -15, sub_order::CONDITION, ()))
                    .collect();
                if sky_drops.len() >= 2 {
                    let mut sky_drops = sky_drops;
                    self.sort_handlers(&mut sky_drops);
                }
                // Each handler that traps calls tryTrap, whose runTrappingImmunity (Showdown
                // fa76963dc; runStatusImmunity('trapped') before, with its Immunity event) runs no
                // event: neither `trapped`, Ingrain, Fairy Lock, a binding move or Octolock, nor
                // the trapping abilities' onFoeTrapPokemon draw anything here.
                let ghost = self.trapping_immune(side, pokemon);
                // (Gen 3's Magnet Pull's are onAny handlers: every live holder's, in side order
                // as getAllActive gathers them.)
                let gen3 = self.rules.generation <= 3;
                let trappers: Vec<(usize, u8)> = (0..2)
                    .flat_map(|s| self.live_actives(s))
                    .filter(|&(s, p)| match self.st(s, p).ability {
                        Ability::ShadowTag | Ability::ArenaTrap => s != side,
                        Ability::MagnetPull => s != side || gen3,
                        _ => false,
                    })
                    .collect();
                // Fewer than two holders cannot tie (ability_handler_ties draws nothing), so
                // the Pokémon's types are looked at only for two. The handlers are
                // sorted before any of them runs.
                if trappers.len() >= 2 {
                    self.ability_handler_ties(&trappers);
                }
                // runEvent('MaybeTrapPokemon') for a Pokémon that can be trapped (not a Ghost
                // type from gen 6, runTrappingImmunity), or whose type is not known (transformed into a foe): the same holders
                // (onFoeMaybeTrapPokemon) tie again.
                if trappers.len() >= 2 && (!ghost || self.st(side, pokemon).unknown_type()) {
                    self.ability_handler_ties(&trappers);
                }
            }
        }
    }

    pub(super) fn turn_loop(&mut self) {
        if !self.mid_turn {
            self.insert_action(Action {
                kind: ActionKind::BeforeTurn,
                ..Action::default()
            });
            let residual = self.resolve(Action {
                kind: ActionKind::Residual,
                ..Action::default()
            });
            self.queue.push(residual);
            self.mid_turn = true;
        }
        while let Some(action) = self.queue.shift() {
            // What the last action (or the choices before the first) added goes ahead of what
            // this one adds.
            self.reconcile_volatile_order();
            if self.run_action(action) {
                return;
            }
        }
        self.end_turn();
        self.mid_turn = false;
        self.queue.clear();
    }

    /// Runs one action and its aftermath. Returns true when the battle needs a decision or ended.
    /// `clearActiveMove`: no move is ignoring abilities or has a target any more.
    pub(super) fn clear_active_move(&mut self) {
        self.ability_breaker = 0;
        self.active_target = 0;
        self.active_pokemon = 0;
        self.crit_hits = 0;
        self.sparkling_aria_hits = 0;
        self.super_effective_hits = 0;
        self.move_parting_shot = false;
        self.move_rollout = false;
        self.move_sky_drop_lift = false;
        self.move_multihit = false;
        self.move_smart_target = false;
        self.move_total_damage = 0;
        self.move_sheer_force = false;
        self.move_physical = false;
        self.move_stellar_boosted = false;
        self.move_stench_flinch = false;
        self.move_user_grounded = 0;
        self.move_aura_break = false;
        self.move_struggle_ate = false;
        self.move_serene_grace = false;
        self.move_life_orb = false;
        self.move_z_status = false;
        self.move_ruined = [0; 4];
        self.move_accuracy_weather = Weather::None;
    }

    pub(super) fn run_action(&mut self, action: Action) -> bool {
        let side = usize::from(action.side);
        // For Emergency Exit after the action: every active Pokémon's HP before the residual,
        // and a switching-in Pokémon's before its SwitchIn handlers (hazards).
        let hp_before: PerTarget<((usize, u8), u32)> = match action.kind {
            ActionKind::Residual => (0..2)
                .flat_map(|s| self.live_actives(s))
                .filter(|&(s, p)| !self.mon(s, p).fainted())
                .map(|(s, p)| ((s, p), u32::from(self.mon(s, p).hp)))
                .collect(),
            ActionKind::RunSwitch => [(
                (side, action.pokemon),
                u32::from(self.mon(side, action.pokemon).hp),
            )]
            .into_iter()
            .collect(),
            _ => PerTarget::default(),
        };
        match action.kind {
            ActionKind::BeforeTurn => {
                // Gen 4's Quick Claw and Custap Berry act here (onBeforeTurn), in speed order.
                // Gen 3's Quick Claw has neither (its getActionSpeed), nor is there a Custap Berry.
                let gen4_items = self.rules.generation == 4
                    && (0..2).flat_map(|s| self.live_actives(s)).any(|(s, p)| {
                        matches!(
                            self.held_item(s, p),
                            ItemEffect::QuickClaw | ItemEffect::Berry(Berry::Custap)
                        )
                    });
                if gen4_items {
                    let (order, n) = self.each_event();
                    for &(s, p) in &order[..n] {
                        self.before_turn_gen4(s, p);
                    }
                // Otherwise only for its draws: none unless two active Pokémon tie on speed.
                } else if self.active_speeds_tie() {
                    self.each_event();
                }
            }
            // Gen 4's Custap event: runEvent('Custap') for the Pokémon, whose Quick Claw or Custap
            // Berry (eaten first) runs its move action now, out of the queue.
            ActionKind::Custap => {
                let pokemon = action.pokemon;
                let Some(index) = self.queued_move_index(side, pokemon) else {
                    return false;
                };
                let goes = match self.item(side, pokemon) {
                    ItemEffect::QuickClaw => true,
                    ItemEffect::Berry(Berry::Custap) => {
                        self.slot_of(side, pokemon).is_some() && self.eat_item(side, pokemon, false)
                    }
                    _ => false,
                };
                if goes {
                    let moving = self.queue.get(index);
                    self.queue.cancel(action.side, pokemon);
                    self.quick_claw_move = self.item(side, pokemon) == ItemEffect::QuickClaw;
                    let decision = self.run_action(moving);
                    self.quick_claw_move = false;
                    if decision {
                        return true;
                    }
                }
            }
            ActionKind::Residual => {
                let decision = self.residual();
                // Gen 4's `focussash` volatiles run out (duration 1, unordered: last), unless
                // the battle ended before the residual got to them (they show in the dump).
                if !self.is_ended() {
                    self.sash_volatile = 0;
                    self.sash_activated = 0;
                    self.life_orb_volatile = 0;
                }
                if decision {
                    return true;
                }
            }
            ActionKind::Move => {
                if self.slot_of(side, action.pokemon).is_none()
                    || self.mon(side, action.pokemon).fainted()
                {
                    return false;
                }
                if let Some(slot) = self.slot_of(side, action.pokemon) {
                    self.turn_order
                        .push(side, slot, poke_lockstep_api::Acted::Move);
                }
                self.run_move(action);
            }
            // Counter's and Mirror Coat's beforeTurnCallback, if the user is still in and has a
            // target: addVolatile, with no hit to answer yet.
            ActionKind::BeforeTurnMove => {
                let pokemon = action.pokemon;
                if self.slot_of(side, pokemon).is_none() || self.mon(side, pokemon).fainted() {
                    return false;
                }
                let data = self.move_data(side, pokemon, action.move_slot);
                let Some(target) = self.get_target(side, pokemon, data, action.target) else {
                    return false;
                };
                // Pursuit's beforeTurnCallback: addVolatile('pursuit'); gen 3's also keeps the
                // target's location (`targetLoc`).
                if data.script == Script::Pursuit {
                    self.add_volatile((side, pokemon), "pursuit", (side, pokemon));
                    if self.rules.generation <= 3 {
                        let loc = self.loc_of(side, target);
                        self.st_mut(side, pokemon).volatiles.pursuit_loc = loc;
                    }
                }
                // Gen 4's Focus Punch's: addVolatile('focuspunch').
                if data.script == Script::FocusPunch {
                    let target = (side, pokemon);
                    self.immunity_event(target);
                    if self.try_add_volatile_abilities(target, "focuspunch") {
                        self.st_mut(side, pokemon)
                            .volatiles
                            .one_turn
                            .insert(OneTurn::FOCUS_PUNCH);
                    }
                }
                // addVolatile: onStart clears the remembered hit, but only for a new volatile (an
                // instructed Counter finds its own already there). A new one runs the Immunity
                // event and TryAddVolatile first (their sorts can draw; gens 3+).
                if data.script == Script::Counter
                    && !self
                        .st(side, pokemon)
                        .volatiles
                        .one_turn
                        .has(counter_volatile(data))
                    && self.rules.generation >= 3
                    && self.mon(side, pokemon).hp > 0
                {
                    let id = if counter_volatile(data) == OneTurn::COUNTER {
                        "counter"
                    } else {
                        "mirrorcoat"
                    };
                    self.immunity_event((side, pokemon));
                    self.try_add_volatile_abilities((side, pokemon), id);
                }
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                if data.script == Script::Counter && !volatiles.one_turn.has(counter_volatile(data))
                {
                    volatiles.one_turn.insert(counter_volatile(data));
                    volatiles.counter_slot = 0;
                    volatiles.counter_damage = 0;
                }
            }
            ActionKind::Switch | ActionKind::InstaSwitch => {
                let slot = self
                    .slot_of(side, action.pokemon)
                    .expect("a switching Pokémon is active");
                if action.kind == ActionKind::Switch {
                    self.turn_order
                        .push(side, slot, poke_lockstep_api::Acted::Switch);
                }
                let copy = if action.has(Action::BATON_PASS) {
                    Copy::BatonPass
                } else if action.has(Action::SHED_TAIL) {
                    Copy::ShedTail
                } else {
                    Copy::Nothing
                };
                // switchIn: a Pokémon already in (brought in meanwhile by a mid-turn switch, for
                // Emergency Exit or Eject Pack) cannot switch in again; the switch fails. (One
                // revived in place is not `isActive`.)
                if self.slot_of(side, action.switch_to).is_none()
                    || self.mon(side, action.switch_to).revived_in_place()
                {
                    self.switch_in(side, slot, action.switch_to, false, copy);
                }
            }
            // The priorityChargeCallback of Chilly Reception, Focus Punch, Beak Blast or Shell
            // Trap, if its user is still in: its one-turn volatile.
            ActionKind::PriorityChargeMove => {
                if self.slot_of(side, action.pokemon).is_some()
                    && !self.mon(side, action.pokemon).fainted()
                {
                    let (volatile, id) = match self
                        .move_data(side, action.pokemon, action.move_slot)
                        .script
                    {
                        Script::FocusPunch => (OneTurn::FOCUS_PUNCH, "focuspunch"),
                        Script::BeakBlast => (OneTurn::BEAK_BLAST, "beakblast"),
                        Script::ShellTrap => (OneTurn::SHELL_TRAP, "shelltrap"),
                        _ => (OneTurn::CHILLY_RECEPTION, "chillyreception"),
                    };
                    // priorityChargeCallback's addVolatile: with HP, an Immunity event, then
                    // TryAddVolatile (whose sorts can draw; nothing stops these volatiles).
                    let target = (side, action.pokemon);
                    if self.mon(side, action.pokemon).hp > 0 {
                        self.immunity_event(target);
                        if self.try_add_volatile_abilities(target, id) {
                            self.st_mut(side, action.pokemon)
                                .volatiles
                                .one_turn
                                .insert(volatile);
                            // A new trap is not sprung yet (`gotHit`).
                            self.st_mut(side, action.pokemon).volatiles.shell_trap_hit = false;
                        }
                    }
                }
            }
            ActionKind::RevivalBlessing => self.revive(side, action.pokemon, action.switch_to),
            ActionKind::MegaEvo => {
                if let Some(slot) = self.slot_of(side, action.pokemon) {
                    self.turn_order
                        .push(side, slot, poke_lockstep_api::Acted::Mega);
                }
                self.run_mega_evo(side, action.pokemon);
            }
            ActionKind::Terastallize => self.terastallize(side, action.pokemon),
            // runDynamax: whether or not the Pokémon is still active.
            ActionKind::RunDynamax => self.run_dynamax(side, action.pokemon),
            ActionKind::RunSwitch => self.run_switch((side, action.pokemon)),
        }

        let generation = self.rules.generation;
        // Gen 4 and before clear the active move before phazing (Mold Breaker does not let
        // hazards past Clear Body or Levitate), later gens after.
        if generation <= 4 {
            self.clear_active_move();
        }
        // Phazing: Roar and Dragon Tail drag their targets out now.
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let p = self.active(s, slot);
                if self.mon(s, p).force_switch_flag() {
                    if self.mon(s, p).hp > 0 {
                        self.drag_in(s, slot);
                    }
                    self.mon_mut(s, p).set_force_switch_flag(false);
                }
            }
        }
        if generation > 4 {
            self.clear_active_move();
        }

        // Fainting (Showdown 437926906): resolveFaints, checking for a winner even with no
        // faint queued, except gen 2 between switches (no faint checks), and gen 4 between
        // simultaneous replacements and during a pivot's switch until its runSwitch (no win
        // checks).
        let next = self.queue.peek();
        let switching = |a: &Action| matches!(a.kind, ActionKind::Switch | ActionKind::InstaSwitch);
        let is_switch = switching(&action);
        let defer_faints = generation == 2 && is_switch && next.as_ref().is_some_and(switching);
        if !defer_faints {
            let insta = action.kind == ActionKind::InstaSwitch && generation == 4;
            let defer_batch = insta && next.is_some_and(|n| n.kind == ActionKind::InstaSwitch);
            let defer_pivot = insta
                && action.has(Action::FROM_MOVE)
                && next.is_some_and(|n| n.kind == ActionKind::RunSwitch);
            let check_win = !(defer_batch || defer_pivot);
            self.resolve_faints(check_win, check_win);
        }
        if self.is_ended() {
            return true;
        }

        // Switching (fainted Pokémon, U-turn, Baton Pass, ...).
        let next = self.queue.peek();
        // Gen 3 brings in replacements after every switch, and gens 1-3 after every move (when
        // a move or the residual comes next), not only at the end of the turn; gen 4 once a batch
        // of replacements is in, before their queued switch-in effects.
        let after_switch = generation == 3 && is_switch;
        let after_moves = generation <= 3
            && next.is_some_and(|n| matches!(n.kind, ActionKind::Move | ActionKind::Residual));
        let batch_done = generation == 4
            && action.kind == ActionKind::InstaSwitch
            && next.is_some_and(|n| n.kind != ActionKind::InstaSwitch)
            && self
                .queue
                .last()
                .is_some_and(|a| a.kind == ActionKind::RunSwitch);
        if next.is_none() || after_switch || after_moves || batch_done {
            self.check_fainted();
        } else if action.kind == ActionKind::MegaEvo && generation == 7 {
            // Gen 7: after Mega Evolution, eachEvent('Update'), and the Pokémon's move goes back
            // into the queue at its new speed; nothing else of the action's end runs.
            self.update();
            self.requeue_after_mega(side, action.pokemon);
            return false;
        }
        // (Gen 4 and before: after the switch requests, below.) Not before a replacement's
        // switch.
        let before_insta = next.is_some_and(|n| n.kind == ActionKind::InstaSwitch);
        if generation >= 5 && !before_insta {
            self.update(); // eachEvent('Update')
            if action.kind == ActionKind::Residual {
                for &(t, before) in &hp_before {
                    self.emergency_exit_if_crossed(t, before);
                }
            }
        }
        if action.kind == ActionKind::RunSwitch {
            for &(t, before) in &hp_before {
                self.emergency_exit_if_crossed(t, before);
            }
        }

        let mut switches = [false; 2];
        for (s, needs) in switches.iter_mut().enumerate() {
            let flagged = (0..self.active_per_side())
                .any(|slot| self.mon(s, self.active(s, slot)).switch_flag());
            let reviving =
                |b: &Battle, slot: usize| b.sides[s].slot_conditions[slot].revival_blessing;
            if flagged && self.bench(s).is_empty() {
                // With no one to switch in, only Revival Blessing's request stays.
                let mut revive = false;
                for slot in 0..self.active_per_side() {
                    if reviving(self, slot) {
                        revive = true;
                        continue;
                    }
                    let p = self.active(s, slot);
                    self.mon_mut(s, p).set_switch_flag(false);
                }
                *needs = revive;
            } else {
                *needs = flagged;
                // runPursuitActivation for a Pokémon asked to switch while it still has HP (not
                // Revival Blessing's user, which stays in). One that fainted may leave no switch.
                for slot in 0..self.active_per_side() {
                    let skip = !reviving(self, slot);
                    let p = self.active(s, slot);
                    let mon = self.mon(s, p);
                    if mon.hp > 0 && mon.switch_flag() && skip {
                        self.run_pursuit_activation(s, p);
                        if self.is_ended() {
                            return true;
                        }
                        if self.mon(s, p).fainted() {
                            *needs = (0..self.active_per_side())
                                .any(|slot| self.mon(s, self.active(s, slot)).switch_flag());
                        }
                    }
                }
            }
        }
        if switches[0] || switches[1] {
            // A side with no Pokémon left gets no request (Showdown's getRequests).
            self.phase = Phase::Switch {
                p1: switches[0] && self.pokemon_left(0) > 0,
                p2: switches[1] && self.pokemon_left(1) > 0,
            };
            return true;
        }
        // `if (this.gen < 5 && action.choice !== 'start' && !isSwitch) this.eachEvent('Update')`.
        if generation <= 4 && !is_switch {
            self.update();
        }

        // Gen 8+: speeds are dynamic, so the rest of the queue is re-sorted before each move
        // (and before each Dynamax; before gen 8 the order stays as it was sorted at the start
        // of the turn).
        if self.rules.generation >= 8
            && self
                .queue
                .peek()
                .is_some_and(|a| matches!(a.kind, ActionKind::Move | ActionKind::RunDynamax))
        {
            let cached = !self.update_speed();
            for i in 0..self.queue.len() {
                let mut a = self.queue.get(i);
                if a.kind.has_pokemon() {
                    // getActionSpeed also works the priority out again (Grassy Glide's depends
                    // on the terrain now, Prankster's on an ability Skill Swap just gave), for the
                    // move as well, and can mark it pranksterBoosted.
                    self.get_action_speed(&mut a, cached);
                    self.queue.set(i, a);
                }
            }
            self.sort_queue();
        }
        false
    }

    pub(super) fn end_turn(&mut self) {
        self.turn += 1;
        self.field.last_successful_move = None;
        self.end_dynamax_turns();
        if self.rules.generation == 1 {
            self.gen1_end_turn_traps();
        }
        // nextTurn: this turn's move result becomes last turn's, and attacks stop counting as this
        // turn's; from turn 2, stat changes and damage taken start over too.
        for side in &mut self.sides {
            for state in &mut side.slots {
                state.move_result_last_turn = state.move_result;
                state.move_result = MoveResult::None;
                state.damaged_by = 0;
                for hit in &mut state.foe_hits {
                    hit.end_turn();
                }
                if self.turn != 1 {
                    state.stats_raised = false;
                    state.stats_lowered = false;
                    state.used_item = false;
                    state.hurt = 0;
                }
            }
        }
        // nextTurn drops the `attackedBy` entries of Pokémon no longer active (Mirror Move's
        // record, gen 4).
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let list = self.sides[side].slots[slot].last_attacked_by;
                let mut kept = [(0, None); 3];
                let mut n = 0;
                for entry in list {
                    // `isActive`: false for a fainted Pokémon left in its position too.
                    let (s, p) = pokemon_from_code(entry.0.max(1));
                    if entry.0 != 0 && self.slot_of(s, p).is_some() && !self.mon(s, p).fainted() {
                        kept[n] = entry;
                        n += 1;
                    }
                }
                self.sides[side].slots[slot].last_attacked_by = kept;
                self.sides[side].slots[slot].gen2_attacked = (0, None, 0);
            }
        }
        // ...and each side's faints this turn become last turn's.
        for side in &mut self.sides {
            side.fainted_last_turn = side.fainted_this_turn;
            side.fainted_this_turn = false;
        }
        // A pledge's `sourceEffect` lives on its action: none outlasts the turn.
        self.pledge_source = None;
        // ...and drops the attacks of Pokémon no longer on the field (fainted or switched out).
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let foe = 1 - side;
                let mut hits = self.sides[side].slots[slot];
                hits.retain_foe_hits(|h| {
                    self.slot_of(foe, h.source()).is_some() && !self.mon(foe, h.source()).fainted()
                });
                self.sides[side].slots[slot].foe_hits = hits.foe_hits;
            }
        }
        self.disable_move_event();
        self.turn_switch_count = self.switch_count;
        // maybeTriggerEndlessBattleClause's gen 1 checks, before any turn count (and with or
        // without the rule): a battle that cannot progress is a tie.
        if self.rules.generation == 1 && self.gen1_no_progress() {
            self.phase = Phase::Ended { winner: None };
            return;
        }
        // maybeTriggerEndlessBattleClause: Showdown ties any battle that passes turn 1000.
        if self.turn > 1000 {
            self.phase = Phase::Ended { winner: None };
            return;
        }
        if self.turn > 100
            && self.rules.battle_rules.has("endlessbattleclause")
            && let Some(winner) = self.endless_battle()
        {
            self.phase = Phase::Ended { winner };
            return;
        }
        // battle.ts: gen 2's roll is 60/256, gen 3's 1/5.
        match self.rules.generation {
            2 => self.quick_claw_roll = self.rng.chance(60, 256),
            3 => self.quick_claw_roll = self.rng.chance(1, 5),
            _ => {}
        }
        self.phase = Phase::Turn;
    }

    /// The Endless Battle Clause (from turn 101): when every side's active Pokémon (not
    /// fainted) include a stale one (`volatileStaleness || staleness`), at least one of them
    /// externally stale, and some side cannot switch to a Pokémon that is not stale (a side
    /// whose active Pokémon are all trapped cannot, and then the later sides are not looked
    /// at), the battle ends: a side whose team started with a restorative berry and the means
    /// to cycle it (Harvest, Pickup or Recycle) on the same Pokémon or a later one loses, if it
    /// is the only one; otherwise it is a tie. The outcome, if it ends.
    fn endless_battle(&self) -> Option<Option<Player>> {
        let mut trapped = [true; 2];
        let mut stale = [0u8; 2];
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let Some(p) = self.sides[side].active[slot] else {
                    continue;
                };
                if self.mon(side, p).fainted() {
                    continue;
                }
                trapped[side] &= self.trapped(side, p);
                let staleness = self.mon(side, p).staleness();
                if staleness != 0 && stale[side] != Pokemon::STALE_EXTERNAL {
                    stale[side] = staleness;
                }
            }
        }
        if stale.contains(&0) || !stale.contains(&Pokemon::STALE_EXTERNAL) {
            return None;
        }
        let mut can_switch = [false; 2];
        for side in 0..2 {
            if trapped[side] {
                break;
            }
            can_switch[side] = self.sides[side]
                .in_battle()
                .any(|p| !self.mon(side, p).fainted() && self.mon(side, p).staleness() == 0);
        }
        if can_switch == [true; 2] {
            return None;
        }
        let dex = self.dex();
        let losers: Small<usize, 2> = (0..2)
            .filter(|&side| {
                let (mut berry, mut cycle) = (false, false);
                for p in self.sides[side].in_battle() {
                    let sheet = self.sheet(side, p);
                    berry = sheet.item.is_some_and(|i| {
                        items::RESTORATIVE_BERRIES.contains(&dex.item(i).id.as_str())
                    });
                    if matches!(sheet.ability, Ability::Harvest | Ability::Pickup)
                        || sheet.knows_move(dex, "recycle")
                    {
                        cycle = true;
                    }
                    if berry && cycle {
                        break;
                    }
                }
                berry && cycle
            })
            .collect();
        Some(if losers.len() == 1 {
            Some(player(1 - losers[0]))
        } else {
            None
        })
    }

    pub(super) fn is_ended(&self) -> bool {
        matches!(self.phase, Phase::Ended { .. })
    }
}

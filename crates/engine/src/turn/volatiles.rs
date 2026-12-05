//! Volatile conditions and stat boosts.

use super::*;

impl Battle {
    /// The volatiles of the Pokémon in a position, a bit per [`VOLATILE_IDS`] code, with
    /// `trapper` while a Pokémon it trapped is on the field.
    pub(crate) fn volatile_mask(&self, side: usize, slot: usize) -> u128 {
        let Some(pokemon) = self.sides[side].active[slot] else {
            return 0;
        };
        let mut mask = self.sides[side].slots[slot].volatiles.present();
        let code = pokemon_code(side, pokemon);
        let traps = (0..2).any(|s| {
            (0..self.active_per_side()).any(|i| {
                self.sides[s].active[i].is_some()
                    && self.sides[s].slots[i].volatiles.traps.trapped_by() == code
            })
        });
        if traps {
            mask |= 1 << TRAPPER;
        }
        mask
    }

    /// Brings every active Pokémon's [`VolatileOrder`] up to date: volatiles gone are dropped,
    /// new ones appended. Called often enough (before each action, around each addVolatile,
    /// after a volatile set outside it that others may follow) that volatiles appear one at a
    /// time, in the order Showdown adds them. Between calls, [`VolatileOrder::rank`] puts the
    /// new ones after the listed ones in code order, as the next call will.
    pub(super) fn reconcile_volatile_order(&mut self) {
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let present = self.volatile_mask(side, slot);
                self.sides[side].slots[slot]
                    .volatiles
                    .order
                    .reconcile(present);
            }
        }
    }

    /// `Pokemon.addVolatile` for the volatile conditions implemented so far. Fails at 0 HP, if the
    /// condition is already present, or against an immunity.
    pub(super) fn add_volatile(
        &mut self,
        target: (usize, u8),
        id: &str,
        source: (usize, u8),
    ) -> bool {
        self.add_volatile_from(target, id, source, "")
    }

    /// The abilities' handlers in `runEvent('TryAddVolatile')`, sorted first (equally fast
    /// holders tie, which draws a shuffle even if another handler stops the volatile): the
    /// target's own onTryAddVolatile (Own Tempo: no confusion; Inner Focus: no flinch; Insomnia,
    /// Vital Spirit and Purifying Salt: no Yawn; Leaf Guard: no Yawn in sun) and onAllyTryAddVolatile
    /// from the target and its ally (Sweet Veil: no Yawn; Flower Veil: no Yawn on a Grass type;
    /// Aroma Veil: no Attract, Disable, Encore, Heal Block, Taunt or Torment). Returns whether
    /// they let the volatile on.
    pub(super) fn try_add_volatile_abilities(&mut self, target: (usize, u8), id: &str) -> bool {
        let (side, pokemon) = target;
        let mut holders: Handlers<(usize, u8)> = Handlers::new();
        if matches!(
            self.st(side, pokemon).ability,
            Ability::OwnTempo
                | Ability::InnerFocus
                | Ability::Insomnia
                | Ability::VitalSpirit
                | Ability::PurifyingSalt
                | Ability::LeafGuard
        ) {
            holders.push(self.handler(target, 0, sub_order::ABILITY, target));
        }
        for (s, p) in self.live_actives(side) {
            if matches!(
                self.st(s, p).ability,
                Ability::SweetVeil | Ability::FlowerVeil | Ability::AromaVeil
            ) {
                holders.push(self.handler((s, p), 0, sub_order::ABILITY, (s, p)));
            }
        }
        self.sort_handlers(&mut holders);
        let grass = self.types(side, pokemon).contains(&Type::Grass);
        !holders.into_iter().any(|h| {
            let (s, p) = h.effect;
            match self.breakable_ability(s, p) {
                Ability::OwnTempo => id == "confusion",
                Ability::InnerFocus => id == "flinch",
                Ability::Insomnia | Ability::VitalSpirit | Ability::PurifyingSalt => id == "yawn",
                Ability::LeafGuard => id == "yawn" && self.weather() == Weather::Sun,
                Ability::SweetVeil => id == "yawn",
                Ability::FlowerVeil => id == "yawn" && grass,
                Ability::AromaVeil => matches!(
                    id,
                    "attract" | "disable" | "encore" | "healblock" | "taunt" | "torment"
                ),
                _ => false,
            }
        })
    }

    /// [`Battle::add_volatile`] with the effect that adds it (`sourceEffect`), here a move id.
    pub(super) fn add_volatile_from(
        &mut self,
        target: (usize, u8),
        id: &str,
        source: (usize, u8),
        effect: &str,
    ) -> bool {
        // Whatever came before goes ahead of this volatile, whatever its handlers add after it.
        self.reconcile_volatile_order();
        let added = self.add_volatile_now(target, id, source, effect);
        self.reconcile_volatile_order();
        added
    }

    fn add_volatile_now(
        &mut self,
        target: (usize, u8),
        id: &str,
        source: (usize, u8),
        effect: &str,
    ) -> bool {
        let (side, pokemon) = target;
        // smackdown's onStart: it applies to a Flying type or a Levitate or Eelevate holder (not
        // one already grounded by Ingrain or Gravity), and ends Fly, Bounce (cancelling the move)
        // and Magnet Rise, which make it apply too; otherwise it fails. Its onRestart only ends
        // Fly and Bounce.
        if id == "smackdown" {
            if self.mon(side, pokemon).hp == 0 {
                return false;
            }
            let present = self.st(side, pokemon).volatiles.smack_down();
            let mut applies = (self.types(side, pokemon).contains(&Type::Flying)
                || self.has_ability(side, pokemon, Ability::Levitate)
                || self.has_ability(side, pokemon, Ability::Eelevate))
                && self.item(side, pokemon) != ItemEffect::IronBall
                && !self.st(side, pokemon).volatiles.lingering.ingrain()
                && self.field.gravity == 0;
            if matches!(
                self.semi_invulnerable(side, pokemon),
                Some("fly" | "bounce")
            ) {
                applies = true;
                self.st_mut(side, pokemon).volatiles.charging = Default::default();
                self.queue.cancel(side as u8, pokemon);
            }
            if present {
                return false;
            }
            // TryAddVolatile (no ability stops it, but its sort can draw).
            self.try_add_volatile_abilities(target, id);
            if self.st(side, pokemon).volatiles.assorted.magnet_rise() > 0 {
                applies = true;
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_magnet_rise(0);
            }
            self.st_mut(side, pokemon).volatiles.set_smack_down(applies);
            return applies;
        }
        // lockedmove (from the move `effect`): onStart locks the Pokémon in for 2 or 3 turns
        // (`trueDuration`, a draw); onRestart, while turns are left, keeps the duration at 2.
        // uproar: 3 turns, with no onRestart (so it fails while present).
        if id == "lockedmove" || id == "uproar" {
            if self.mon(side, pokemon).hp == 0 {
                return false;
            }
            // The slot among the Pokémon's current moves (a transformed one's are its target's).
            let slot = self
                .moves_of(side, pokemon)
                .iter()
                .position(|m| m.is_some_and(|m| Dex::get().move_data(m).id == effect));
            // A move the Pokémon does not know came from Copycat.
            let slot = slot.map_or(CALLED, |slot| slot as u8);
            let rampage = self.st(side, pokemon).volatiles.rampage;
            if id == "uproar" {
                if rampage.uproar() > 0 {
                    return false;
                }
                self.try_add_volatile_abilities(target, id);
                self.st_mut(side, pokemon)
                    .volatiles
                    .rampage
                    .set_uproar(3, slot);
            } else if rampage.locked() > 0 {
                if rampage.true_duration() >= 2 {
                    self.st_mut(side, pokemon).volatiles.rampage.set_locked(2);
                }
            } else {
                self.try_add_volatile_abilities(target, id);
                let turns = self.rng.random_range(2, 4) as u8;
                self.st_mut(side, pokemon)
                    .volatiles
                    .rampage
                    .start_locked(slot, turns);
            }
            return true;
        }
        // Power Trick swaps Attack and Defense on start, and its onRestart removes it, swapping
        // them back.
        if id == "powertrick" {
            if self.mon(side, pokemon).hp == 0 {
                return false;
            }
            if !self.st(side, pokemon).volatiles.power_trick() {
                self.try_add_volatile_abilities(target, id);
            }
            let state = self.st_mut(side, pokemon);
            state
                .volatiles
                .set_power_trick(!state.volatiles.power_trick());
            state.stats.swap(0, stat::DEF - stat::ATK);
            return true;
        }
        let mon = self.mon(side, pokemon);
        let state = self.st(side, pokemon);
        let one_turn = OneTurn::from_id(id);
        let present = match id {
            _ if one_turn.is_some() => state.volatiles.one_turn.has(one_turn.unwrap()),
            "confusion" => state.volatiles.confusion > 0,
            "mustrecharge" => state.volatiles.must_recharge > 0,
            // stall restarts instead of failing (see below).
            "stall" => false,
            "taunt" => state.volatiles.locks.taunt() > 0,
            "encore" => state.volatiles.locks.encore() > 0,
            "disable" => state.volatiles.locks.disable() > 0,
            "torment" => state.volatiles.locks.torment(),
            "imprison" => state.volatiles.locks.imprison(),
            "throatchop" => state.volatiles.locks.throat_chop() > 0,
            "healblock" => state.volatiles.locks.heal_block() > 0,
            "glaiverush" => state.volatiles.glaive_rush(),
            "noretreat" => state.volatiles.no_retreat(),
            "leechseed" => state.volatiles.lingering.leech_seed() != 0,
            "saltcure" => state.volatiles.lingering.salt_cure(),
            "syrupbomb" => state.volatiles.lingering.syrup_bomb() > 0,
            "aquaring" => state.volatiles.lingering.aqua_ring(),
            "ingrain" => state.volatiles.lingering.ingrain(),
            "curse" => state.volatiles.lingering.curse(),
            "yawn" => state.volatiles.lingering.yawn() > 0,
            "perishsong" => state.volatiles.lingering.perish_song() > 0,
            "destinybond" => state.volatiles.lingering.destiny_bond(),
            "focusenergy" => state.volatiles.assorted.focus_energy(),
            "dragoncheer" => state.volatiles.assorted.dragon_cheer() > 0,
            // Charge restarts with no effect; Stockpile adds a layer (onRestart).
            "charge" | "stockpile" => false,
            "minimize" => state.volatiles.assorted.minimize(),
            "magnetrise" => state.volatiles.assorted.magnet_rise() > 0,
            "electrify" => state.volatiles.assorted.electrify(),
            "gastroacid" => state.volatiles.gastro_acid(),
            "attract" => state.volatiles.assorted.attract() != 0,
            "substitute" => state.volatiles.substitute > 0,
            "trapped" => state.volatiles.traps.trapped_by() != 0,
            "partiallytrapped" => state.volatiles.traps.bind() > 0,
            "octolock" => state.volatiles.traps.octolock() != 0,
            "commanding" => state.volatiles.lingering.commanding(),
            "commanded" => state.volatiles.lingering.commanded() != 0,
            _ => unreachable!("unsupported volatile {id}"),
        };
        // `trapped` is linked to a `trapper` on its source, which must have HP.
        if id == "trapped" && self.mon(source.0, source.1).hp == 0 {
            return false;
        }
        // Helping Hand's onRestart: its multiplier grows by 1.5 again.
        if id == "helpinghand" && present && mon.hp > 0 && !mon.fainted() {
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.helping_hand_restarts = volatiles.helping_hand_restarts.saturating_add(1);
            return true;
        }
        // stall's onRestart (an existing stall has no TryAddVolatile event): the counter grows
        // (tripling the odds against, up to 729) and the duration starts over.
        if id == "stall" && self.st(side, pokemon).volatiles.stall_power() > 0 && mon.hp > 0 {
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.set_stall_power((volatiles.stall_power() + 1).min(6));
            volatiles.set_stall_duration(2);
            return true;
        }
        let types = self.types(side, pokemon);
        // runStatusImmunity: types, then the Immunity event (Oblivious's onImmunity: Attract).
        if mon.hp == 0
            || present
            || mon.fainted()
            || Dex::get().type_chart.immune_to_effect(id, &types)
        {
            return false;
        }
        self.immunity_event(target);
        if id == "attract" && self.breakable_ability(side, pokemon) == Ability::Oblivious {
            return false;
        }
        if !self.try_add_volatile_abilities(target, id) {
            return false;
        }
        // Safeguard's onTryAddVolatile: no confusion from another Pokémon; Misty Terrain: none for
        // grounded Pokémon.
        if id == "confusion"
            && (self.sides[side].safeguard > 0
                && source != target
                && !self.infiltrates(source, side)
                || self.field.terrain == Terrain::Misty && self.terrain_grounded(side, pokemon))
        {
            return false;
        }
        // Focus Punch's onTryAddVolatile: no flinching while focusing.
        if id == "flinch"
            && self
                .st(side, pokemon)
                .volatiles
                .one_turn
                .has(OneTurn::FOCUS_PUNCH)
        {
            return false;
        }
        // Safeguard's onTryAddVolatile also stops a Yawn from another Pokémon; Electric Terrain
        // stops any for grounded Pokémon (Misty Terrain only stops the sleep).
        if id == "yawn"
            && (self.sides[side].safeguard > 0
                && source != target
                && !self.infiltrates(source, side)
                || self.field.terrain == Terrain::Electric && self.terrain_grounded(side, pokemon))
        {
            return false;
        }
        if let Some(volatile) = one_turn {
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.one_turn.insert(volatile);
            if volatile == OneTurn::HELPING_HAND {
                volatiles.helping_hand_restarts = 0;
            }
        } else if matches!(
            id,
            "taunt" | "encore" | "disable" | "torment" | "imprison" | "throatchop" | "healblock"
        ) {
            return self.start_lock(target, id);
        } else if id == "mustrecharge" {
            self.st_mut(side, pokemon).volatiles.must_recharge = 2;
        } else if id == "gastroacid" {
            // onStart: the suppressed ability Ends.
            self.ability_end(side, pokemon);
            self.st_mut(side, pokemon).volatiles.set_gastro_acid(true);
        } else if id == "glaiverush" {
            self.st_mut(side, pokemon).volatiles.set_glaive_rush(true);
        } else if id == "noretreat" {
            // The champions mod's noretreat onStart (Showdown d12b9c1e9): it traps its user
            // through a `trapped` of its own, linked to no trapper; a user already trapped keeps
            // its `trapped`, and No Retreat stays on all the same (a second one fails).
            self.st_mut(side, pokemon).volatiles.set_no_retreat(true);
            self.add_volatile(target, "trapped", target);
        } else if matches!(
            id,
            "leechseed"
                | "saltcure"
                | "syrupbomb"
                | "aquaring"
                | "ingrain"
                | "curse"
                | "yawn"
                | "perishsong"
                | "destinybond"
        ) {
            // Leech Seed remembers the seeder's position (`sourceSlot`), Syrup Bomb its user.
            let source_slot = self
                .slot_of(source.0, source.1)
                .map_or(0, |slot| slot_code(source.0, slot));
            let lingering = &mut self.st_mut(side, pokemon).volatiles.lingering;
            match id {
                "leechseed" => lingering.set_leech_seed(source_slot),
                "saltcure" => lingering.set_salt_cure(true),
                "syrupbomb" => lingering.set_syrup_bomb(4, source),
                "aquaring" => lingering.set_aqua_ring(true),
                "ingrain" => lingering.set_ingrain(true),
                "curse" => lingering.set_curse(true),
                "yawn" => lingering.set_yawn(2),
                "perishsong" => lingering.set_perish_song(4),
                _ => lingering.set_destiny_bond(true),
            }
        } else if matches!(
            id,
            "focusenergy"
                | "dragoncheer"
                | "charge"
                | "stockpile"
                | "minimize"
                | "magnetrise"
                | "electrify"
                | "attract"
        ) {
            return self.start_assorted(target, id, source);
        } else if id == "substitute" {
            // Substitute's onStart: a quarter of max HP, rounded down (kept in half points); it
            // ends any binding.
            let hp = self.mon(side, pokemon).max_hp() / 4;
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.substitute = 2 * hp;
            volatiles.traps.set_bind(0, 0);
        } else if matches!(id, "trapped" | "partiallytrapped" | "octolock") {
            let code = pokemon_code(source.0, source.1);
            // trapped is linked to the source's `trapper`: if the source traps no one yet, it
            // gets one through addVolatile (an Immunity event, then TryAddVolatile, whose sorts
            // can draw; nothing stops it).
            let source_traps = (0..2).any(|s| {
                (0..self.active_per_side()).any(|slot| {
                    self.sides[s].active[slot]
                        .is_some_and(|p| self.st(s, p).volatiles.traps.trapped_by() == code)
                })
            });
            // No Retreat's own `trapped` (its source is its holder) has no trapper.
            let alone = id == "trapped" && source == target;
            if id == "trapped" && !alone && !source_traps && self.mon(source.0, source.1).hp > 0 {
                self.immunity_event(source);
                self.try_add_volatile_abilities(source, "trapper");
            }
            // partiallytrapped's durationCallback: 5 or 6 turns.
            let duration = if id == "partiallytrapped" {
                self.rng.random_range(5, 7) as u8
            } else {
                0
            };
            // partiallytrapped's onStart: a Binding Band on the user makes it 1/6 of max HP.
            let banded = self.item(source.0, source.1) == ItemEffect::BindingBand;
            let traps = &mut self.st_mut(side, pokemon).volatiles.traps;
            match id {
                "trapped" if alone => traps.set_trapped_by(crate::battle::Traps::ALONE),
                "trapped" => traps.set_trapped_by(code),
                "partiallytrapped" => {
                    traps.set_bind(duration, code);
                    traps.set_bind_banded(banded);
                }
                _ => traps.set_octolock(code),
            }
        } else if id == "commanding" {
            self.st_mut(side, pokemon)
                .volatiles
                .lingering
                .set_commanding(true);
        } else if id == "commanded" {
            // Order Up reads the forme of the Tatsugiri inside (its `source`): Droopy raises
            // Defense, Stretchy Speed, any other Attack.
            let dex = Dex::get();
            let tatsugiri = dex.species(
                self.mon(source.0, source.1)
                    .base_species(self.sheet(source.0, source.1)),
            );
            let order_up = match tatsugiri.id.as_str() {
                "tatsugiridroopy" => Lingering::ORDER_UP_DEF,
                "tatsugiristretchy" => Lingering::ORDER_UP_SPE,
                _ => Lingering::ORDER_UP_ATK,
            };
            self.st_mut(side, pokemon)
                .volatiles
                .lingering
                .set_commanded(order_up);
            // onStart: +2 Attack, Defense, Special Attack, Special Defense and Speed.
            self.boost_by(
                target,
                &[2, 2, 2, 2, 2, 0, 0],
                Some(source),
                BoostCause::Other,
            );
        } else if id == "stall" {
            // stall's onStart sets the counter to 3 (its onRestart is above).
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.set_stall_power(1);
            volatiles.set_stall_duration(2);
        } else {
            // confusion's onStart: confused for 2 to 5 of the Pokémon's moves (3 to 5 from Axe
            // Kick).
            let min = if effect == "axekick" { 3 } else { 2 };
            let time = self.rng.random_range(min, 6) as u8;
            self.st_mut(side, pokemon).volatiles.confusion = time;
        }
        true
    }

    /// The `onStart` (or `onRestart`) of the [`crate::battle::Assorted`] volatiles, which the
    /// Pokémon does not already have (Charge and Stockpile may). Returns false if it fails.
    pub(super) fn start_assorted(
        &mut self,
        target: (usize, u8),
        id: &str,
        source: (usize, u8),
    ) -> bool {
        let (side, pokemon) = target;
        let mut assorted = self.st(side, pokemon).volatiles.assorted;
        match id {
            // Focus Energy and Dragon Cheer fail on a Pokémon that has the other.
            "focusenergy" if assorted.dragon_cheer() > 0 => return false,
            "focusenergy" => assorted.set_focus_energy(true),
            "dragoncheer" if assorted.focus_energy() => return false,
            "dragoncheer" => {
                let dragon = self.types(side, pokemon).contains(&Type::Dragon);
                assorted.set_dragon_cheer(if dragon { 2 } else { 1 });
            }
            "charge" => assorted.set_charge(true),
            // Each layer raises Defense and Special Defense, remembering which rose (onEnd
            // takes them back); a fourth fails.
            "stockpile" => {
                let (layers, def, spd) = assorted.stockpile();
                if layers >= 3 {
                    return false;
                }
                let before = self.st(side, pokemon).boosts;
                let mut boosts = [0; 7];
                boosts[1] = 1;
                boosts[3] = 1;
                self.boost(target, &boosts, target);
                let after = self.st(side, pokemon).boosts;
                assorted = self.st(side, pokemon).volatiles.assorted;
                assorted.set_stockpile((
                    layers + 1,
                    def + u8::from(after[1] != before[1]),
                    spd + u8::from(after[3] != before[3]),
                ));
            }
            "minimize" => assorted.set_minimize(true),
            "magnetrise" => assorted.set_magnet_rise(5),
            "electrify" => assorted.set_electrify(true),
            // Attract's onStart: only between a male and a female.
            "attract" => {
                use crate::dex::Gender::{Female, Male};
                let genders = (
                    self.mon(side, pokemon).gender(),
                    self.mon(source.0, source.1).gender(),
                );
                if !matches!(genders, (Male, Female) | (Female, Male)) {
                    return false;
                }
                assorted.set_attract(pokemon_code(source.0, source.1));
            }
            _ => unreachable!("not an assorted volatile: {id}"),
        }
        self.st_mut(side, pokemon).volatiles.assorted = assorted;
        true
    }

    /// Stockpile's end (Spit Up, Swallow): the layers go, and so do the Defense and Special
    /// Defense they raised.
    pub(super) fn end_stockpile(&mut self, side: usize, pokemon: u8) {
        let (layers, def, spd) = self.st(side, pokemon).volatiles.assorted.stockpile();
        if layers == 0 {
            return;
        }
        self.st_mut(side, pokemon)
            .volatiles
            .assorted
            .set_stockpile((0, 0, 0));
        if def > 0 || spd > 0 {
            let mut boosts = [0; 7];
            boosts[1] = -(def as i8);
            boosts[3] = -(spd as i8);
            self.boost((side, pokemon), &boosts, (side, pokemon));
        }
    }

    /// The `onStart` of the choice-restricting volatiles (the Pokémon is known to be able to take
    /// them). Returns false if the volatile fails to start.
    pub(super) fn start_lock(&mut self, target: (usize, u8), id: &str) -> bool {
        let (side, pokemon) = target;
        let will_move = self.will_move(side, pokemon);
        let mut locks = self.st(side, pokemon).volatiles.locks;
        match id {
            "taunt" => {
                // The extra turn compensates for a target that has already moved this turn.
                let active_turns = !self.newly_switched(side, pokemon);
                locks.set_taunt(3 + u8::from(active_turns && !will_move));
            }
            "encore" => {
                // Champions: the queued move changes to the encored one (below).
                let Some(slot) = locks.last_move().filter(|&slot| slot < STRUGGLE) else {
                    return false;
                };
                let known = self.moves_of(side, pokemon)[usize::from(slot)]
                    .expect("last move is a move slot");
                if self.pp_of(side, pokemon, slot) == 0
                    || Dex::get().move_data(known).flags.has("failencore")
                {
                    return false;
                }
                locks.set_encore(3 + u8::from(!will_move), slot);
                self.st_mut(side, pokemon).volatiles.locks = locks;
                // Champions: not for a Mental Herb holder (its herb is about to end Encore).
                if will_move
                    && self.queued_slot(side, pokemon) != Some(slot)
                    && self.item(side, pokemon) != ItemEffect::MentalHerb
                {
                    self.queue.cancel(side as u8, pokemon);
                    self.insert_action(Action {
                        kind: ActionKind::Move,
                        side: side as u8,
                        pokemon,
                        move_slot: slot,
                        ..Action::default()
                    });
                }
                return true;
            }
            "disable" => {
                // Disable's onStart: a target that has yet to move, or the Pokémon whose move is
                // in use (Cursed Body), loses a turn of it. A last
                // move the Pokémon does not know (one a calling move used) is disabled all the
                // same: it can only be stopped as it goes on.
                let Some(slot) = locks
                    .last_move()
                    .filter(|&slot| slot < STRUGGLE || slot == CALLED)
                else {
                    return false;
                };
                if slot < STRUGGLE && self.pp_of(side, pokemon, slot) == 0 {
                    return false;
                }
                let using = self.active_pokemon == pokemon_code(side, pokemon);
                locks.set_disable(5 - u8::from(will_move || using), 0);
                if slot == CALLED {
                    locks.set_disable_called();
                } else {
                    locks.move_disable(Some(slot));
                }
            }
            "torment" => locks.set_torment(true),
            "imprison" => locks.set_imprison(true),
            "throatchop" => locks.set_throat_chop(2),
            // Only Psychic Noise adds Heal Block so far: `durationCallback` gives it 2 turns.
            "healblock" => locks.set_heal_block(2),
            _ => unreachable!("not a choice-restricting volatile: {id}"),
        }
        self.st_mut(side, pokemon).volatiles.locks = locks;
        true
    }

    /// The move slot the Pokémon's queued move uses, if it still has one to use this turn.
    pub(super) fn queued_slot(&self, side: usize, pokemon: u8) -> Option<u8> {
        if self.mon(side, pokemon).fainted() {
            return None;
        }
        self.queue
            .iter()
            .find(|a| {
                a.kind == ActionKind::Move && usize::from(a.side) == side && a.pokemon == pokemon
            })
            .map(|a| a.move_slot)
    }

    /// `Battle.boost` from `source` (see [`Battle::boost_by`]), for a cause no handler singles out.
    pub(super) fn boost(
        &mut self,
        target: (usize, u8),
        boosts: &Boosts,
        source: (usize, u8),
    ) -> Option<bool> {
        self.boost_by(target, boosts, Some(source), BoostCause::Other)
    }

    /// `Battle.boost`. `None` when the target is at 0 HP (Showdown returns 0), otherwise whether
    /// any stage changed. ChangeBoost (the target's Simple doubles every change, Contrary
    /// reverses it; both breakable) comes before the changes are capped at ±6, TryBoost (see
    /// [`Battle::try_boost_event`]) after. Then stat by stat (in stat order) the stage moves as
    /// far as it can, and a stat that moved runs AfterEachBoost (Defiant, Competitive); then
    /// AfterBoost runs with all the changes (see [`Battle::after_boost_event`]).
    pub(super) fn boost_by(
        &mut self,
        target: (usize, u8),
        boosts: &Boosts,
        source: Option<(usize, u8)>,
        cause: BoostCause,
    ) -> Option<bool> {
        let (side, pokemon) = target;
        if self.mon(side, pokemon).hp == 0 {
            return None;
        }
        if self.slot_of(side, pokemon).is_none()
            || self.mon(side, pokemon).revived_in_place()
            || self.pokemon_left(1 - side) == 0
        {
            return Some(false);
        }
        let factor = match self.breakable_ability(side, pokemon) {
            Ability::Simple => 2,
            Ability::Contrary => -1,
            _ => 1,
        };
        // getCappedBoost: each change as far as the stage can go.
        let stages = self.st(side, pokemon).boosts;
        let mut boosts = *boosts;
        // The stats asked to change that cannot (`boost[stat] === 0` after getCappedBoost, which
        // TryBoost's handlers leave be: they delete falls), a bit each.
        let mut capped = 0u8;
        for (i, (delta, &stage)) in boosts.iter_mut().zip(&stages).enumerate() {
            let asked = *delta != 0;
            *delta = (stage + factor * *delta).clamp(-6, 6) - stage;
            if asked && *delta == 0 {
                capped |= 1 << i;
            }
        }
        self.try_boost_event(target, &mut boosts, source, cause);
        let mut success = false;
        for (i, &delta) in boosts.iter().enumerate() {
            if delta == 0 || self.slot_of(side, pokemon).is_none() {
                continue;
            }
            // boostBy: the stage as it is now (an earlier stat's AfterEachBoost may have moved
            // it).
            let state = self.st_mut(side, pokemon);
            let before = state.boosts[i];
            state.boosts[i] = (before + delta).clamp(-6, 6);
            if state.boosts[i] != before {
                success = true;
                self.after_each_boost(target, delta, source);
            }
        }
        self.after_boost_event(target, &boosts, source, cause, capped);
        if success && let Some(slot) = self.slot_of(side, pokemon) {
            let state = &mut self.sides[side].slots[slot];
            state.set_stats_raised(state.stats_raised() | boosts.iter().any(|&d| d > 0));
            state.set_stats_lowered(state.stats_lowered() | boosts.iter().any(|&d| d < 0));
        }
        Some(success)
    }

    /// `runEvent('AfterEachBoost')` for one stat that moved by `delta` (the change asked for):
    /// the target's Defiant (+2 Attack) or Competitive (+2 Special Attack) answers a fall caused
    /// by a foe (from the holder itself, as an ability's boost).
    fn after_each_boost(&mut self, target: (usize, u8), delta: i8, source: Option<(usize, u8)>) {
        let (side, pokemon) = target;
        if !source.is_some_and(|s| s.0 != side) {
            return;
        }
        let stat = match self.ability(side, pokemon) {
            Ability::Defiant => 0,
            Ability::Competitive => 2,
            _ => return,
        };
        if delta < 0 {
            let mut raise = [0; 7];
            raise[stat] = 2;
            self.boost(target, &raise, target);
        }
    }

    /// `runEvent('AfterBoost')` with all the changes made (after TryBoost). Handlers: the
    /// target's Rattled (+1 Speed when Intimidate lowered its Attack: an ability's boost, from
    /// the Intimidate user), and each live foe's Opportunist (onFoeAfterBoost: it notes the
    /// raises, unless they were an Opportunist's own). Sorted together, gathered whether or not
    /// suppressed: equally fast ones tie.
    fn after_boost_event(
        &mut self,
        target: (usize, u8),
        boosts: &Boosts,
        source: Option<(usize, u8)>,
        cause: BoostCause,
        capped: u8,
    ) {
        let (side, pokemon) = target;
        if self.slot_of(side, pokemon).is_none() {
            return;
        }
        // Each handler's holder, and whether it is the holder's item's.
        let mut handlers: Handlers<((usize, u8), bool)> = Handlers::new();
        if self.st(side, pokemon).ability == Ability::Rattled {
            handlers.push(self.handler(target, 0, sub_order::ABILITY, (target, false)));
        }
        if self.held_item(side, pokemon) == ItemEffect::AdrenalineOrb {
            handlers.push(self.handler(target, 0, sub_order::ITEM, (target, true)));
        }
        for foe in self.live_actives(1 - side) {
            if self.st(foe.0, foe.1).ability == Ability::Opportunist {
                handlers.push(self.handler(foe, 0, sub_order::ABILITY, (foe, false)));
            }
            if self.held_item(foe.0, foe.1) == ItemEffect::MirrorHerb {
                handlers.push(self.handler(foe, 0, sub_order::ITEM, (foe, true)));
            }
        }
        if handlers.is_empty() {
            return;
        }
        self.sort_handlers(&mut handlers);
        let copied = matches!(cause, BoostCause::Opportunist | BoostCause::MirrorHerb);
        // Opportunist's and Mirror Herb's `boosts`: each raise added to the stat's 4 bits.
        let note = |data: &mut u32| {
            for (i, &delta) in boosts.iter().enumerate() {
                if delta > 0 {
                    let shift = 4 * i;
                    let noted = (*data >> shift & 15) + delta as u32;
                    *data = *data & !(15 << shift) | noted.min(15) << shift;
                }
            }
        };
        for &h in &handlers {
            let (holder, item) = h.effect;
            if item {
                match self.item(holder.0, holder.1) {
                    // Adrenaline Orb: unless Speed is at +6 or the Attack fall was capped to 0
                    // (a fall TryBoost deleted does not count), Intimidate uses it up.
                    ItemEffect::AdrenalineOrb if holder == target => {
                        if self.st(side, pokemon).boosts[4] != 6
                            && capped & 1 == 0
                            && cause == BoostCause::Intimidate
                        {
                            self.use_item_by(target, target);
                        }
                    }
                    ItemEffect::MirrorHerb
                        if holder != target && !copied && boosts.iter().any(|&b| b > 0) =>
                    {
                        let state = self.st_mut(holder.0, holder.1);
                        note(&mut state.item_data);
                        state.item_data |= MIRROR_HERB_READY;
                    }
                    _ => {}
                }
                continue;
            }
            match self.ability(holder.0, holder.1) {
                Ability::Rattled if holder == target => {
                    if cause == BoostCause::Intimidate && boosts[0] != 0 {
                        let mut raise = [0; 7];
                        raise[4] = 1;
                        self.boost_by(target, &raise, source, BoostCause::Other);
                    }
                }
                Ability::Opportunist if holder != target && !copied => {
                    note(&mut self.st_mut(holder.0, holder.1).ability_data);
                }
                _ => {}
            }
        }
    }

    /// Opportunist's onAnySwitchIn, onAnyAfterMega, onAnyAfterMove and onResidual: the raises it
    /// noted, all at once, then none are left.
    pub(super) fn opportunist_copy(&mut self, holder: (usize, u8)) {
        if self.slot_of(holder.0, holder.1).is_none()
            || self.ability(holder.0, holder.1) != Ability::Opportunist
        {
            return;
        }
        let noted = std::mem::take(&mut self.st_mut(holder.0, holder.1).ability_data);
        if noted == 0 {
            return;
        }
        let mut boosts = [0; 7];
        for (i, b) in boosts.iter_mut().enumerate() {
            *b = (noted >> (4 * i) & 15) as i8;
        }
        self.boost_by(holder, &boosts, None, BoostCause::Opportunist);
    }

    /// `runEvent('TryBoost')`, which drops changes before they are made. The handlers, sorted
    /// first (equally fast holders tie, which draws a shuffle): the target's own onTryBoost and
    /// each ally's (the target's included) Flower Veil onAllyTryBoost. Against a change from
    /// another Pokémon (or from none), Clear Body and White Smoke drop every fall, Hyper Cutter
    /// an Attack fall, Big Pecks a Defense fall, Keen Eye and Illuminate an accuracy fall, and
    /// Flower Veil every fall of a Grass type; Mirror Armor (not against a change it sent back)
    /// drops each fall and sends it back, stat by stat, to the source. Scrappy, Oblivious,
    /// Own Tempo and Inner Focus drop Intimidate's Attack fall; Guard Dog (priority 2) raises
    /// Attack instead.
    pub(super) fn try_boost_event(
        &mut self,
        target: (usize, u8),
        boosts: &mut Boosts,
        source: Option<(usize, u8)>,
        cause: BoostCause,
    ) {
        let (side, pokemon) = target;
        let mut handlers: Handlers<(usize, u8)> = Handlers::new();
        match self.st(side, pokemon).ability {
            Ability::ClearBody
            | Ability::WhiteSmoke
            | Ability::HyperCutter
            | Ability::BigPecks
            | Ability::KeenEye
            | Ability::Illuminate
            | Ability::MirrorArmor
            | Ability::InnerFocus
            | Ability::Oblivious
            | Ability::OwnTempo
            | Ability::Scrappy => {
                handlers.push(self.handler(target, 0, sub_order::ABILITY, target))
            }
            Ability::GuardDog => handlers.push(self.handler(target, 2, sub_order::ABILITY, target)),
            _ => {}
        }
        for ally in self.live_actives(side) {
            if self.st(ally.0, ally.1).ability == Ability::FlowerVeil {
                handlers.push(self.handler(ally, 0, sub_order::ABILITY, ally));
            }
        }
        self.sort_handlers(&mut handlers);
        let from_other = source != Some(target);
        for (s, p) in handlers.iter().map(|h| h.effect) {
            let ability = if (s, p) == target {
                // Scrappy is not breakable.
                match self.ability(s, p) {
                    Ability::Scrappy => Ability::Scrappy,
                    _ => self.breakable_ability(s, p),
                }
            } else {
                match self.breakable_ability(s, p) {
                    Ability::FlowerVeil => Ability::FlowerVeil,
                    _ => continue,
                }
            };
            let falls = |boosts: &mut Boosts, stats: &[usize]| {
                for &i in stats {
                    boosts[i] = boosts[i].max(0);
                }
            };
            match ability {
                Ability::ClearBody | Ability::WhiteSmoke if from_other => {
                    falls(boosts, &[0, 1, 2, 3, 4, 5, 6]);
                }
                Ability::FlowerVeil
                    if from_other && self.types(side, pokemon).contains(&Type::Grass) =>
                {
                    falls(boosts, &[0, 1, 2, 3, 4, 5, 6]);
                }
                Ability::HyperCutter if from_other => falls(boosts, &[0]),
                Ability::BigPecks if from_other => falls(boosts, &[1]),
                Ability::KeenEye | Ability::Illuminate if from_other => falls(boosts, &[5]),
                Ability::InnerFocus | Ability::Oblivious | Ability::OwnTempo | Ability::Scrappy
                    if cause == BoostCause::Intimidate =>
                {
                    boosts[0] = 0;
                }
                Ability::GuardDog if cause == BoostCause::Intimidate && boosts[0] != 0 => {
                    boosts[0] = 0;
                    let mut raise = [0; 7];
                    raise[0] = 1;
                    self.boost(target, &raise, target);
                }
                Ability::MirrorArmor => {
                    let Some(source) = source.filter(|_| from_other) else {
                        continue;
                    };
                    if cause == BoostCause::MirrorArmor {
                        continue;
                    }
                    for i in 0..7 {
                        if boosts[i] < 0 {
                            let mut fall = [0; 7];
                            fall[i] = std::mem::take(&mut boosts[i]);
                            // (A source at 0 HP gets nothing: see the start of boost_by.)
                            self.boost_by(source, &fall, Some(target), BoostCause::MirrorArmor);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// What changes a Pokémon's stats, as the TryBoost handlers see it (`Battle.boost`'s `effect`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum BoostCause {
    /// A move, an item or an ability no handler singles out.
    Other,
    /// Intimidate's Attack fall.
    Intimidate,
    /// A fall Mirror Armor sends back.
    MirrorArmor,
    /// Opportunist's copy of a foe's raises (which no Opportunist copies again).
    Opportunist,
    /// Mirror Herb's copy (which neither Opportunist nor Mirror Herb copies again).
    MirrorHerb,
}

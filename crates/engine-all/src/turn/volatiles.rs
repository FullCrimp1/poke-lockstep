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
            mask |= 1u128 << TRAPPER;
        }
        // Gen 4's `focussash` and `lifeorb` (kept apart from the slot's volatiles).
        let bit = 1 << (side * MAX_TEAM + usize::from(pokemon));
        if !self.mon(side, pokemon).fainted() {
            if self.sash_volatile & bit != 0 {
                mask |= 1u128 << SASH_VOLATILE;
            }
            if self.life_orb_volatile & bit != 0 {
                mask |= 1u128 << LIFE_ORB_VOLATILE;
            }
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
                | Ability::ShieldsDown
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
            // Shields Down's onTryAddVolatile (not breakable): no Yawn on Minior-Meteor.
            if self.ability(s, p) == Ability::ShieldsDown {
                return id == "yawn" && self.minior_meteor(s, p);
            }
            match self.breakable_ability(s, p) {
                Ability::OwnTempo => id == "confusion",
                Ability::InnerFocus => id == "flinch",
                Ability::Insomnia | Ability::VitalSpirit | Ability::PurifyingSalt => id == "yawn",
                Ability::LeafGuard => id == "yawn" && self.weather_is_sun((s, p)),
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

    /// The critical-hit volatiles Psych Up, Costar and (gen 6 on) Transform copy, each added
    /// afresh with addVolatile, in this order: Dragon Cheer, Focus Energy, G-Max Chi Strike,
    /// Laser Focus. For each `from` has, `to`'s Immunity and TryAddVolatile events run (their
    /// sorts can draw: an Inner Focus copier beside an equally fast Sweet Veil ally).
    pub(super) fn crit_volatile_copy_events(&mut self, to: (usize, u8), from: &ActiveState) {
        let v = &from.volatiles;
        let copied = [
            ("dragoncheer", v.assorted.dragon_cheer() > 0),
            ("focusenergy", v.assorted.focus_energy()),
            ("gmaxchistrike", v.chi_strike > 0),
            ("laserfocus", v.laser_focus > 0),
        ];
        for (id, present) in copied {
            if present && self.mon(to.0, to.1).hp > 0 {
                self.immunity_event(to);
                self.try_add_volatile_abilities(to, id);
            }
        }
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
        // Gen 2's Mist is a volatile on its user (data/mods/gen2/moves.ts): it keeps out stat
        // drops from others; there is no restart.
        if id == "mist" && self.rules.generation == 2 {
            let v = &mut self.st_mut(side, pokemon).volatiles;
            if v.gen1_screens & crate::battle::Volatiles::GEN1_MIST != 0
                || self.mon(side, pokemon).hp == 0
            {
                return false;
            }
            self.st_mut(side, pokemon).volatiles.gen1_screens |=
                crate::battle::Volatiles::GEN1_MIST;
            return true;
        }
        // smackdown's onStart: it applies to a Flying type or a Levitate or Eelevate holder (not
        // one already grounded by Ingrain or Gravity), and ends Fly, Bounce (cancelling the move)
        // and Magnet Rise, which make it apply too; otherwise it fails. Its onRestart only ends
        // Fly and Bounce.
        if id == "smackdown" {
            if self.mon(side, pokemon).hp == 0 {
                return false;
            }
            let present = self.st(side, pokemon).volatiles.smack_down;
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
            // addVolatile's Immunity event first (its sort can draw; gens 3+).
            if self.rules.generation >= 3 {
                self.immunity_event(target);
            }
            self.try_add_volatile_abilities(target, id);
            if self.st(side, pokemon).volatiles.assorted.magnet_rise() > 0 {
                applies = true;
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_magnet_rise(0);
            }
            if self.st(side, pokemon).volatiles.telekinesis > 0 {
                applies = true;
                self.st_mut(side, pokemon).volatiles.telekinesis = 0;
            }
            self.st_mut(side, pokemon).volatiles.smack_down = applies;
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
                .position(|m| m.is_some_and(|m| self.dex().move_data(m).id == effect));
            // A move the Pokémon does not know came from Copycat.
            let slot = slot.map_or(CALLED, |slot| slot as u8);
            let rampage = self.st(side, pokemon).volatiles.rampage;
            if id == "uproar" {
                if rampage.uproar() > 0 {
                    return false;
                }
                // addVolatile's Immunity event first (its sort can draw; gens 3+).
                if self.rules.generation >= 3 {
                    self.immunity_event(target);
                }
                self.try_add_volatile_abilities(target, id);
                // (Gen 4's durationCallback: 3 to 6 turns; gen 3's 2 to 5.)
                let turns = if self.rules.generation <= 3 {
                    self.rng.random_range(2, 6) as u8
                } else if self.rules.generation <= 4 {
                    self.rng.random_range(3, 7) as u8
                } else {
                    3
                };
                self.st_mut(side, pokemon)
                    .volatiles
                    .rampage
                    .set_uproar(turns, slot);
            } else if self.rules.generation == 2 {
                // Gen 2's lockedmove (data/mods/gen2/conditions.ts): no onRestart; a
                // durationCallback of random(2, 4) turns, no `trueDuration`.
                if rampage.locked() > 0 {
                    return false;
                }
                let turns = self.rng.random_range(2, 4) as u8;
                let rampage = &mut self.st_mut(side, pokemon).volatiles.rampage;
                rampage.start_locked(slot, 0);
                rampage.set_locked(turns);
            } else if rampage.locked() > 0 {
                if rampage.true_duration() >= 2 {
                    self.st_mut(side, pokemon).volatiles.rampage.set_locked(2);
                }
            } else {
                // addVolatile's Immunity event first (its sort can draw; gens 3+).
                if self.rules.generation >= 3 {
                    self.immunity_event(target);
                }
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
        // them back. Power Shift's volatile has the same handlers (a volatile of its own).
        if id == "powertrick" || id == "powershift" {
            if self.mon(side, pokemon).hp == 0 {
                return false;
            }
            let shift = id == "powershift";
            let volatiles = &self.st(side, pokemon).volatiles;
            if !(if shift {
                volatiles.power_shift
            } else {
                volatiles.power_trick
            }) {
                // addVolatile's Immunity event first (its sort can draw; gens 3+).
                if self.rules.generation >= 3 {
                    self.immunity_event(target);
                }
                self.try_add_volatile_abilities(target, id);
            }
            let state = self.st_mut(side, pokemon);
            let flag = if shift {
                &mut state.volatiles.power_shift
            } else {
                &mut state.volatiles.power_trick
            };
            *flag = !*flag;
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
            "glaiverush" => state.volatiles.glaive_rush,
            "noretreat" => state.volatiles.no_retreat,
            "leechseed" => state.volatiles.lingering.leech_seed() != 0,
            "saltcure" => state.volatiles.lingering.salt_cure(),
            "syrupbomb" => state.volatiles.lingering.syrup_bomb() > 0,
            "aquaring" => state.volatiles.lingering.aqua_ring(),
            "ingrain" => state.volatiles.lingering.ingrain(),
            "curse" => state.volatiles.lingering.curse(),
            "yawn" => state.volatiles.lingering.yawn() > 0,
            "perishsong" => state.volatiles.lingering.perish_song() > 0,
            "destinybond" => state.volatiles.lingering.destiny_bond(),
            "micleberry" => state.volatiles.lingering.micle() > 0,
            "focusenergy" => state.volatiles.assorted.focus_energy(),
            "dragoncheer" => state.volatiles.assorted.dragon_cheer() > 0,
            // Charge restarts with no effect; Stockpile adds a layer (onRestart).
            "charge" | "stockpile" => false,
            "minimize" => state.volatiles.assorted.minimize(),
            "magnetrise" => state.volatiles.assorted.magnet_rise() > 0,
            "electrify" => state.volatiles.assorted.electrify(),
            "gastroacid" => state.volatiles.gastro_acid,
            "attract" => state.volatiles.assorted.attract() != 0,
            "substitute" => state.volatiles.substitute > 0,
            "trapped" => state.volatiles.traps.trapped_by() != 0,
            "partiallytrapped" => state.volatiles.traps.bind() > 0,
            "octolock" => state.volatiles.traps.octolock() != 0,
            // A Pokémon has at most one of the two (see `Volatiles::paradox`).
            "protosynthesis" | "quarkdrive" => state.volatiles.paradox != 0,
            "furycutter" => state.volatiles.repeats.fury_cutter() > 0,
            // Rollout's has no onRestart; Defense Curl's returns null.
            "rollout" | "iceball" => state.volatiles.repeats.rollout() > 0,
            "defensecurl" => state.volatiles.repeats.defense_curl(),
            "rolloutstorage" => state.volatiles.repeats.rollout_storage().0 > 0,
            "tarshot" => state.volatiles.tar_shot,
            "zenmode" => state.volatiles.zen_mode,
            "truant" => state.volatiles.truant,
            "commanding" => state.volatiles.commanding,
            "commanded" => state.volatiles.commanded != 0,
            "laserfocus" => state.volatiles.laser_focus > 0,
            "grudge" => state.volatiles.grudge,
            "foresight" => state.volatiles.foresight,
            "miracleeye" => state.volatiles.miracle_eye,
            "embargo" => state.volatiles.embargo > 0,
            "nightmare" => state.volatiles.nightmare,
            "telekinesis" => state.volatiles.telekinesis > 0,
            "rage" => state.volatiles.rage,
            "residualdmg" => state.volatiles.gen1_residual > 0,
            "reflect" => state.volatiles.gen1_screens & crate::battle::Volatiles::GEN1_REFLECT != 0,
            "lightscreen" => {
                state.volatiles.gen1_screens & crate::battle::Volatiles::GEN1_LIGHT_SCREEN != 0
            }
            "mist" => state.volatiles.gen1_screens & crate::battle::Volatiles::GEN1_MIST != 0,
            "partialtrappinglock" => state.volatiles.gen1_lock != 0,
            "fakepartiallytrapped" => state.volatiles.gen1_fake != 0,
            "leppaberry" => state.volatiles.leppa_berry,
            "bide" => state.volatiles.bide.duration() > 0,
            "autotomize" => state.volatiles.autotomize > 0,
            "mudsport" => state.volatiles.mud_sport,
            "watersport" => state.volatiles.water_sport,
            "substitutebroken" => state.volatiles.substitute_broken > 0,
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
        // Heal Block's onRestart: nothing happens, but the volatile counts as added (its
        // undefined); the move's own makes its user's move a failure unless it already worked
        // on another target (`moveThisTurnResult`).
        if id == "healblock" && present && mon.hp > 0 {
            if effect != "psychicnoise" && self.move_result_set != MoveResult::Success {
                self.move_result_set = MoveResult::Failure;
            }
            return true;
        }
        // Laser Focus's onRestart: the duration starts over at 2.
        if id == "laserfocus" && present && mon.hp > 0 {
            self.st_mut(side, pokemon).volatiles.laser_focus = 2;
            return true;
        }
        // Fury Cutter's onRestart: the multiplier doubles, up to 4 (gen 5's 8), and the duration
        // starts over.
        if id == "furycutter" && present && mon.hp > 0 {
            // (Gen 4's: 16, data/mods/gen4/moves.ts.)
            let cap = match self.rules.generation {
                ..=4 => 16,
                5 => 8,
                _ => 4,
            };
            let repeats = &mut self.st_mut(side, pokemon).volatiles.repeats;
            let multiplier = repeats.fury_multiplier();
            let multiplier = if multiplier < cap {
                multiplier << 1
            } else {
                multiplier
            };
            repeats.set_fury_cutter(2, multiplier);
            return true;
        }
        // stall's onRestart (an existing stall has no TryAddVolatile event): the counter grows
        // (tripling the odds against, up to 729) and the duration starts over.
        if id == "stall" && self.st(side, pokemon).volatiles.stall_power > 0 && mon.hp > 0 {
            // (Gen 5's doubles, up to 256: data/mods/gen5/conditions.ts.)
            // (Gen 4's stops at 8: data/mods/gen4/conditions.ts.)
            // (Gen 2's halves 127 until its floor is 0, which counts as 127 again.)
            let max = match self.rules.generation {
                2 => 8,
                ..=4 => 3,
                5 => 8,
                _ => 6,
            };
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.stall_power = (volatiles.stall_power + 1).min(max);
            volatiles.stall_duration = 2;
            return true;
        }
        let types = self.types(side, pokemon);
        // runStatusImmunity: types, then the Immunity event (Oblivious's onImmunity: Attract).
        if mon.hp == 0
            || present
            || mon.fainted()
            || self.dex().type_chart.immune_to_effect(id, &types)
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
        // Telekinesis's onStart: Diglett, Dugtrio, Sandygast and Palossand (any forme) and
        // Mega Gengar are immune (null); it fails on a Pokémon grounded by Smack Down or
        // Ingrain.
        if id == "telekinesis" {
            let dex = self.dex();
            let base = dex.species(
                self.mon(side, pokemon)
                    .base_species(dex, self.sheet(side, pokemon)),
            );
            let volatiles = &self.st(side, pokemon).volatiles;
            if ["Diglett", "Dugtrio", "Palossand", "Sandygast"]
                .contains(&base.base_species.as_str())
                || base.name == "Gengar-Mega"
                || volatiles.smack_down
                || volatiles.lingering.ingrain()
            {
                return false;
            }
        }
        // Nightmare's onStart: only on a sleeping Pokémon (or one with Comatose).
        if id == "nightmare"
            && self.mon(side, pokemon).status != Status::Sleep
            && !self.has_ability(side, pokemon, Ability::Comatose)
        {
            return false;
        }
        // Safeguard's onTryAddVolatile: no confusion from another Pokémon; Misty Terrain: none for
        // grounded Pokémon.
        if id == "confusion"
            && (self.sides[side].safeguard > 0
                && source != target
                && !self.infiltrates(source, side)
                || self.field.terrain == Terrain::Misty
                    && self.rules.generation >= 7
                    && self.terrain_grounded(side, pokemon))
        {
            return false;
        }
        // Focus Punch's onTryAddVolatile: no flinching while focusing; Dynamax's: none while
        // Dynamaxed.
        if id == "flinch"
            && (self
                .st(side, pokemon)
                .volatiles
                .one_turn
                .has(OneTurn::FOCUS_PUNCH)
                || self.dynamaxed(side, pokemon))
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
        // roost's onStart: a Terastallized Pokémon stays Flying-type (the volatile fails), and
        // tarshot's does not stick to one.
        if (one_turn == Some(OneTurn::ROOST) || id == "tarshot")
            && self.mon(side, pokemon).terastallized()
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
            // Heal Block's onStart: its user's move worked.
            if id == "healblock" {
                self.move_result_set = MoveResult::Success;
            }
            return self.start_lock(target, id, effect);
        } else if id == "mustrecharge" {
            self.st_mut(side, pokemon).volatiles.must_recharge = 2;
        } else if id == "furycutter" {
            // Duration 2; onStart: a multiplier of 1.
            self.st_mut(side, pokemon)
                .volatiles
                .repeats
                .set_fury_cutter(2, 1);
        } else if id == "rollout" || id == "iceball" {
            // Duration 1; onStart: no hits yet. (The move sets the slot it locks into.)
            let repeats = &mut self.st_mut(side, pokemon).volatiles.repeats;
            repeats.set_rollout(1, 0, 0);
            repeats.set_ice_ball(id == "iceball");
        } else if id == "defensecurl" {
            self.st_mut(side, pokemon)
                .volatiles
                .repeats
                .set_defense_curl(true);
        } else if id == "rolloutstorage" {
            // Duration 2. (Rollout's onAfterMove sets its `contactHitCount`.)
            self.st_mut(side, pokemon)
                .volatiles
                .repeats
                .set_rollout_storage(2, 0);
        } else if id == "laserfocus" {
            self.st_mut(side, pokemon).volatiles.laser_focus = 2;
        } else if id == "grudge" {
            self.st_mut(side, pokemon).volatiles.grudge = true;
        } else if id == "foresight" {
            self.st_mut(side, pokemon).volatiles.foresight = true;
        } else if id == "miracleeye" {
            self.st_mut(side, pokemon).volatiles.miracle_eye = true;
        } else if id == "mudsport" {
            self.st_mut(side, pokemon).volatiles.mud_sport = true;
        } else if id == "watersport" {
            self.st_mut(side, pokemon).volatiles.water_sport = true;
        } else if id == "nightmare" {
            self.st_mut(side, pokemon).volatiles.nightmare = true;
        } else if id == "rage" {
            self.st_mut(side, pokemon).volatiles.rage = true;
        } else if id == "telekinesis" {
            self.st_mut(side, pokemon).volatiles.telekinesis = 3;
        } else if id == "embargo" {
            // Gen 4's onTryHit: not on Multitype (raw `ability`) or a Griseous Orb holder.
            if self.rules.generation <= 4
                && (self.st(side, pokemon).ability == Ability::Multitype
                    || self
                        .mon(side, pokemon)
                        .item()
                        .is_some_and(|i| self.dex().item(i).id == "griseousorb"))
            {
                return false;
            }
            // onStart: the item's End (Eject Pack's and Mirror Herb's drop their state).
            let state = self.st_mut(side, pokemon);
            state.volatiles.embargo = 5;
            state.item_data = 0;
        } else if id == "gastroacid" {
            // onStart: the suppressed ability Ends. Its effectState stays (singleEvent('End')
            // keeps it): Neutralizing Gas stays `ending`, so its End on fainting or switching
            // out does nothing again.
            let ability = self.st(side, pokemon).ability;
            self.ability_end(side, pokemon);
            let state = self.st_mut(side, pokemon);
            state.volatiles.gastro_acid = true;
            if ability == Ability::NeutralizingGas {
                state.ability_state = 1;
            }
        } else if id == "glaiverush" {
            self.st_mut(side, pokemon).volatiles.glaive_rush = true;
        } else if id == "protosynthesis" || id == "quarkdrive" {
            // onStart: `fromBooster` when Booster Energy adds it; `bestStat` is the highest of
            // getStat(stat, false, true), the first on a tie.
            let best = (stat::ATK..=stat::SPE)
                .rev()
                .max_by_key(|&i| self.unmodified_stat(side, pokemon, i))
                .expect("five stats");
            let mut paradox = best as u8;
            if effect == "boosterenergy" {
                paradox |= crate::battle::Volatiles::PARADOX_BOOSTER;
            }
            if id == "quarkdrive" {
                paradox |= crate::battle::Volatiles::PARADOX_QUARK;
            }
            self.st_mut(side, pokemon).volatiles.paradox = paradox;
        } else if id == "tarshot" {
            self.st_mut(side, pokemon).volatiles.tar_shot = true;
        } else if id == "truant" {
            self.st_mut(side, pokemon).volatiles.truant = true;
        } else if id == "commanding" {
            self.st_mut(side, pokemon).volatiles.commanding = true;
        } else if id == "commanded" {
            // onStart: +2 Attack, Defense, Special Attack, Special Defense and Speed.
            self.st_mut(side, pokemon).volatiles.commanded = source.1 + 1;
            self.boost_by(
                target,
                &[2, 2, 2, 2, 2, 0, 0],
                Some(source),
                BoostCause::Other,
            );
        } else if id == "noretreat" {
            // noretreat's onStart (Showdown d12b9c1e9): it traps its user through a `trapped` of
            // its own, linked to no trapper. When that fails (already trapped; a Ghost type),
            // the base mods' onStart fails too (no `noretreat`), the champions mod's keeps it
            // on all the same (a second No Retreat then fails).
            self.st_mut(side, pokemon).volatiles.no_retreat = true;
            if !self.add_volatile(target, "trapped", target) && !self.champions() {
                self.st_mut(side, pokemon).volatiles.no_retreat = false;
                return false;
            }
        } else if id == "bide" {
            // Duration 3; onStart: no damage taken yet. It locks the Pokémon into the move's
            // slot (`onLockMove`): a move it does not know came from a calling move.
            let slot = self
                .moves_of(side, pokemon)
                .iter()
                .position(|m| m.is_some_and(|m| self.dex().move_data(m).id == "bide"))
                .map_or(CALLED, |slot| slot as u8);
            // (Gen 2's durationCallback: random(3, 5), data/mods/gen2/moves.ts.)
            let duration = (self.rules.generation == 2).then(|| self.rng.random_range(3, 5));
            let bide = &mut self.st_mut(side, pokemon).volatiles.bide;
            bide.start(slot);
            if let Some(duration) = duration {
                bide.set_duration(duration as u8);
            }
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
                | "micleberry"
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
                "yawn" => {
                    lingering.set_yawn(2);
                    lingering.set_yawn_source(source);
                }
                "perishsong" => lingering.set_perish_song(4),
                "micleberry" => lingering.set_micle(2),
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
            // Substitute's onStart: a quarter of max HP, rounded down (kept in hundredths); it
            // ends any binding.
            let hp = self.mon(side, pokemon).max_hp() / 4;
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.substitute = 100 * hp;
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
            // partiallytrapped's durationCallback: 8 turns from a Grip Claw's holder, else 5 or 6
            // (gen 4's: 6, else 3 to 6).
            let duration = if id == "partiallytrapped" {
                let gen4 = self.rules.generation <= 4;
                if self.rules.generation == 2 {
                    // Gen 2's: random(3, 6) (data/mods/gen2/conditions.ts).
                    self.rng.random_range(3, 6) as u8
                } else if self.item(source.0, source.1) == ItemEffect::GripClaw {
                    if gen4 { 6 } else { 8 }
                } else if gen4 {
                    self.rng.random_range(3, 7) as u8
                } else {
                    self.rng.random_range(5, 7) as u8
                }
            } else {
                0
            };
            // partiallytrapped's onStart: a Binding Band on the user makes it 1/6 of max HP (gen
            // 5's: 1/16, 1/8 banded; see the residual).
            let banded = self.item(source.0, source.1) == ItemEffect::BindingBand;
            let traps = &mut self.st_mut(side, pokemon).volatiles.traps;
            match id {
                "trapped" if alone => traps.set_trapped_by(crate::battle::Traps::ALONE),
                "trapped" => traps.set_trapped_by(code),
                "partiallytrapped" => {
                    traps.set_bind(duration, code);
                    traps.set_bind_banded(banded);
                    traps.set_bind_gmax(matches!(effect, "gmaxcentiferno" | "gmaxsandblast"));
                }
                _ => traps.set_octolock(code),
            }
        } else if id == "stall" {
            // stall's onStart sets the counter to 3 (its onRestart is above).
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.stall_power = 1;
            volatiles.stall_duration = 2;
        } else {
            // confusion's onStart: confused for 2 to 5 of the Pokémon's moves (3 to 5 from Axe
            // Kick).
            let min = if effect == "axekick" { 3 } else { 2 };
            // (Gen 2's from Berserk Gene: 256, data/mods/gen2/conditions.ts.)
            let time = if self.rules.generation == 2 && effect == "berserkgene" {
                256
            } else {
                self.rng.random_range(min, 6) as u16
            };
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
                // (Gen 3's layers raise nothing: data/mods/gen3/moves.ts.)
                if self.rules.generation > 3 {
                    let mut boosts = [0; 7];
                    boosts[1] = 1;
                    boosts[3] = 1;
                    self.boost(target, &boosts, target);
                }
                let after = self.st(side, pokemon).boosts;
                assorted = self.st(side, pokemon).volatiles.assorted;
                assorted.set_stockpile((
                    layers + 1,
                    def + u8::from(after[1] != before[1]),
                    spd + u8::from(after[3] != before[3]),
                ));
            }
            "minimize" => assorted.set_minimize(true),
            // Gen 4's onStart fails under Ingrain or with Levitate (raw `ability`).
            "magnetrise"
                if self.rules.generation <= 4
                    && (self.st(side, pokemon).volatiles.lingering.ingrain()
                        || self.st(side, pokemon).ability == Ability::Levitate) =>
            {
                return false;
            }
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
                // runEvent('Attract'), with the volatile already in place: Destiny Knot's
                // onAttract infatuates the source in turn, unless it already is.
                if self.item(side, pokemon) == ItemEffect::DestinyKnot {
                    self.st_mut(side, pokemon).volatiles.assorted = assorted;
                    if self.st(source.0, source.1).volatiles.assorted.attract() == 0 {
                        self.add_volatile_from(source, "attract", target, "destinyknot");
                    }
                    assorted = self.st(side, pokemon).volatiles.assorted;
                }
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
        // Gen 6's onEnd takes a stage of each per layer, whatever the layers raised
        // (data/mods/gen6/moves.ts); gen 3's takes none.
        let (def, spd) = if self.rules.generation <= 3 {
            (0, 0)
        } else if self.rules.generation <= 6 {
            (layers, layers)
        } else {
            (def, spd)
        };
        if def > 0 || spd > 0 {
            let mut boosts = [0; 7];
            boosts[1] = -(def as i8);
            boosts[3] = -(spd as i8);
            self.boost((side, pokemon), &boosts, (side, pokemon));
        }
    }

    /// The `onStart` of the choice-restricting volatiles (the Pokémon is known to be able to take
    /// them). Returns false if the volatile fails to start.
    pub(super) fn start_lock(&mut self, target: (usize, u8), id: &str, effect: &str) -> bool {
        let (side, pokemon) = target;
        let will_move = self.will_move(side, pokemon);
        let mut locks = self.st(side, pokemon).volatiles.locks;
        // Gen 4's durationCallbacks, drawn before onStart (data/mods/gen4/moves.ts): Taunt 3 to 5
        // turns, Encore 4 to 8, Disable 4 to 7 (and one more for a target yet to move).
        // Gen 3's (data/mods/gen3/moves.ts): Taunt 2 turns (no draw), Encore 3 to 6, Disable 2
        // to 5.
        let gen4 = if self.rules.generation <= 3 {
            match id {
                "taunt" => Some(2),
                "encore" => Some(self.rng.random_range(3, 7) as u8),
                "disable" => Some(self.rng.random_range(2, 6) as u8),
                _ => None,
            }
        } else if self.rules.generation <= 4 {
            match id {
                "taunt" => Some(self.rng.random_range(3, 6) as u8),
                "encore" => Some(self.rng.random_range(4, 9) as u8),
                "disable" => Some(self.rng.random_range(4, 8) as u8),
                _ => None,
            }
        } else {
            None
        };
        match id {
            "taunt" if gen4.is_some() => locks.set_taunt(gen4.unwrap_or(0)),
            "taunt" => {
                // The extra turn compensates for a target that has already moved this turn.
                let active_turns = !self.newly_switched(side, pokemon);
                locks.set_taunt(3 + u8::from(active_turns && !will_move));
            }
            "encore" => {
                // Champions: the queued move changes to the encored one (below); the base game
                // swaps it when the Pokémon acts (OverrideAction, in run_move).
                // Not on a Dynamaxed Pokémon. A Max Move counts as its base move, unless that is
                // a Max Move itself.
                // Gen 4's (getMoveData(lastMove.id)): a last move the Pokémon was handed by a
                // switch (U-turn's, Healing Wish's: held as CALLED) counts if it knows it.
                // (Gen 2's reads `lastMoveEncore`, which outlasts the foe's switches.)
                let passed = (self.rules.generation == 4 && locks.last_move() == Some(CALLED))
                    .then(|| {
                        let called = self.st(side, pokemon).called_move;
                        self.moves_of(side, pokemon)
                            .iter()
                            .position(|&m| m.is_some() && m == called)
                            .map(|i| i as u8)
                    })
                    .flatten();
                let last = if self.rules.generation == 2 {
                    locks.last_move_encore()
                } else {
                    passed.or(locks.last_move())
                };
                let Some(slot) = last.filter(|&slot| slot < STRUGGLE) else {
                    return false;
                };
                // Not after a Z-Move (`isZ`).
                if self.dynamaxed(side, pokemon) || self.last_move_is_z(side, pokemon) {
                    return false;
                }
                let known = self.moves_of(side, pokemon)[usize::from(slot)]
                    .expect("last move is a move slot");
                if self.pp_of(side, pokemon, slot) == 0
                    || self.dex().move_data(known).flags.has("failencore")
                    || self.dex().move_data(known).is_max
                {
                    return false;
                }
                let turns = gen4.unwrap_or(3 + u8::from(!will_move));
                locks.set_encore(turns, slot);
                self.st_mut(side, pokemon).volatiles.locks = locks;
                // Gens 2-4's onStart (data/mods/gen3/moves.ts, gen4's copy): an encored Pursuit
                // adds `pursuit`, with no `targetLoc` (gen3doublescustomgame 30150 battle 1).
                if (2..=4).contains(&self.rules.generation)
                    && self.dex().move_data(known).id == "pursuit"
                    && !self
                        .st(side, pokemon)
                        .volatiles
                        .one_turn
                        .has(OneTurn::PURSUIT)
                {
                    self.st_mut(side, pokemon).volatiles.pursuit_loc = 0;
                    self.add_volatile((side, pokemon), "pursuit", (side, pokemon));
                }
                // Champions: not for a Mental Herb holder (its herb is about to end Encore). The
                // base game leaves the queue alone (OverrideAction, in run_move, swaps the move).
                if self.champions()
                    && will_move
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
                let Some(mut slot) = locks
                    .last_move()
                    .filter(|&slot| slot < STRUGGLE || slot == CALLED)
                else {
                    return false;
                };
                // Gens 2-4's onStart finds the last move by id among the move slots: one a
                // calling move used or a switch handed over (U-turn's) counts if it is known.
                if gen4.is_some() && slot == CALLED {
                    let called = self.st(side, pokemon).called_move;
                    if let Some(known) = self
                        .moves_of(side, pokemon)
                        .iter()
                        .position(|&m| m.is_some() && m == called)
                    {
                        slot = known as u8;
                    }
                }
                // A damaging move's Z-Move (Cursed Body after one) is in no slot: it is disabled,
                // which restricts nothing.
                let off_slots = self.last_move_off_slots(side, pokemon);
                if slot < STRUGGLE && self.pp_of(side, pokemon, slot) == 0 && !off_slots {
                    return false;
                }
                // Gen 4's onStart (data/mods/gen4/moves.ts) fails unless a move slot holds the
                // last move (not after Sketch replaced itself, nor for a called move it does not
                // know).
                if gen4.is_some() && (slot == CALLED || off_slots) {
                    return false;
                }
                // (`activeMove && !activeMove.isExternal`: not during a Dancer's copy.)
                let using =
                    self.active_pokemon == pokemon_code(side, pokemon) && !self.move_external;
                let turns = match gen4 {
                    Some(turns) => turns + u8::from(!will_move),
                    None => 5 - u8::from(will_move || using),
                };
                locks.set_disable(turns, 0);
                // A Max Move `lastMove` (a Dynamaxed Pokémon's own move) is in no slot: its id
                // is `effectState.move`, which onBeforeMove stops whichever move becomes it.
                let max_id = (off_slots && locks.last_move_max() && slot < STRUGGLE)
                    .then(|| {
                        let base = self.move_data(side, pokemon, slot);
                        self.max_move_data(side, pokemon, base, base.move_type)
                            .move_id
                    })
                    .flatten();
                self.st_mut(side, pokemon).disabled_move_id = max_id;
                if off_slots {
                    locks.move_disable(None);
                } else if slot == CALLED {
                    locks.set_disable_called();
                } else {
                    locks.move_disable(Some(slot));
                }
            }
            // Torment's onStart fails on a Dynamaxed Pokémon.
            "torment" if self.dynamaxed(side, pokemon) => return false,
            "torment" => locks.set_torment(true),
            // Gen 4's onTryHit: it fails unless a foe knows one of the user's moves.
            "imprison"
                if self.rules.generation <= 4 && {
                    let mine = self.moves_of(side, pokemon);
                    !self.live_actives(1 - side).iter().any(|&(s, p)| {
                        self.moves_of(s, p)
                            .iter()
                            .flatten()
                            .any(|m| mine.contains(&Some(*m)))
                    })
                } =>
            {
                return false;
            }
            "imprison" => locks.set_imprison(true),
            "throatchop" => locks.set_throat_chop(2),
            // `durationCallback`: 2 turns from Psychic Noise, 5 from the move.
            "healblock" => locks.set_heal_block(if effect == "psychicnoise" { 2 } else { 5 }),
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
        if self.rules.generation == 1 {
            return self.gen1_boost(target, boosts);
        }
        let (side, pokemon) = target;
        if self.mon(side, pokemon).hp == 0 {
            return None;
        }
        // (`gen > 5 && !foePokemonLeft()`: before gen 6 a boost still lands with no foe left.)
        if self.slot_of(side, pokemon).is_none()
            || self.mon(side, pokemon).revived_in_place()
            || self.rules.generation >= 6 && self.pokemon_left(1 - side) == 0
        {
            return Some(false);
        }
        let factor = match self.breakable_ability(side, pokemon) {
            _ if cause == BoostCause::ZPower => 1,
            // (Gen 4's Simple doubles the stages when they are read instead: `read_stage`.)
            Ability::Simple if self.rules.generation >= 5 => 2,
            Ability::Contrary => -1,
            // Ripen's onChangeBoost doubles a berry's.
            _ if cause == BoostCause::Berry && self.ability(side, pokemon) == Ability::Ripen => 2,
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
            // Gen 2's boostBy: a raise of a stat already at 999 (getStat unmodified) does
            // nothing (data/mods/gen2/scripts.ts).
            if self.rules.generation == 2
                && delta > 0
                && i < 5
                && self.gen2_get_stat(target, i + 1, false, true) == 999
            {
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
            state.stats_raised |= boosts.iter().any(|&d| d > 0);
            state.stats_lowered |= boosts.iter().any(|&d| d < 0);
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

    /// `runEvent('AfterBoost')` with all the changes made (after TryBoost; `capped`: the stats
    /// whose change getCappedBoost made 0). Handlers: the target's Rattled (+1 Speed when
    /// Intimidate lowered its Attack: an ability's boost, from the Intimidate user), the target's
    /// item's onAfterBoost (Eject Pack notes a fall, unless the move in use is Parting Shot;
    /// Adrenaline Orb is used up by Intimidate, unless the holder's Speed is at +6 or the Attack
    /// fall was capped to 0), and each live foe's onFoeAfterBoost (Opportunist and Mirror Herb
    /// note the raises, unless they were an Opportunist's or a Mirror Herb's own). Sorted
    /// together, gathered whether or not suppressed: equally fast ones tie.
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
        // Gen 7's Rattled has no onAfterBoost (Intimidate does not raise its Speed).
        if self.st(side, pokemon).ability == Ability::Rattled && self.rules.generation >= 8 {
            handlers.push(self.handler(target, 0, sub_order::ABILITY, (target, false)));
        }
        if matches!(
            self.held_item(side, pokemon),
            ItemEffect::EjectPack | ItemEffect::AdrenalineOrb
        ) {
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
                    ItemEffect::EjectPack if holder == target => {
                        if self.st(side, pokemon).item_data & EJECT_PACK_EJECT == 0
                            && !self.move_parting_shot
                            && boosts.iter().any(|&b| b < 0)
                        {
                            self.st_mut(side, pokemon).item_data |= EJECT_PACK_EJECT;
                        }
                    }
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
    /// another Pokémon (or from none), Clear Body, White Smoke and Full Metal Body (not
    /// breakable) drop every fall, Hyper Cutter an Attack fall, Big Pecks a Defense fall, Keen
    /// Eye, Illuminate and Mind's Eye an accuracy fall, and
    /// Flower Veil every fall of a Grass type; Mirror Armor (not against a change it sent back)
    /// drops each fall and sends it back, stat by stat, to the source. Scrappy, Oblivious,
    /// Own Tempo and Inner Focus drop Intimidate's Attack fall; Guard Dog (priority 2) raises
    /// Attack instead. The target's Clear Amulet (priority 1) drops every fall a change from
    /// another Pokémon (or from none) brings. Mist on the target's side (a side condition's: no
    /// speed, so after the Pokémon's handlers) drops every fall another Pokémon causes, unless
    /// that is a foe whose move infiltrates.
    pub(super) fn try_boost_event(
        &mut self,
        target: (usize, u8),
        boosts: &mut Boosts,
        source: Option<(usize, u8)>,
        cause: BoostCause,
    ) {
        let (side, pokemon) = target;
        // Each handler: an ability's or an item's (Clear Amulet's), with its holder, or Mist's.
        #[derive(Clone, Copy)]
        enum TryBoost {
            Ability((usize, u8)),
            Item((usize, u8)),
            Mist,
        }
        let mut handlers: Handlers<TryBoost> = Handlers::new();
        if self.item(side, pokemon) == ItemEffect::ClearAmulet {
            handlers.push(self.handler(target, 1, sub_order::ITEM, TryBoost::Item(target)));
        }
        match self.st(side, pokemon).ability {
            // Gen 8's Illuminate has no onTryBoost (data/mods/gen8/abilities.ts), nor gen 7's
            // Inner Focus, Oblivious, Own Tempo and Scrappy (data/mods/gen7/abilities.ts:
            // nothing stops Intimidate).
            // gen9predlc's has none either (data/mods/gen9predlc/abilities.ts).
            Ability::Illuminate if self.rules.generation <= 8 || self.gen9_predlc() => {}
            Ability::InnerFocus | Ability::Oblivious | Ability::OwnTempo | Ability::Scrappy
                if self.rules.generation <= 7 => {}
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
            | Ability::Scrappy
            | Ability::FullMetalBody
            | Ability::MindsEye => handlers.push(self.handler(
                target,
                0,
                sub_order::ABILITY,
                TryBoost::Ability(target),
            )),
            Ability::GuardDog => handlers.push(self.handler(
                target,
                2,
                sub_order::ABILITY,
                TryBoost::Ability(target),
            )),
            _ => {}
        }
        for ally in self.live_actives(side) {
            if self.st(ally.0, ally.1).ability == Ability::FlowerVeil {
                handlers.push(self.handler(ally, 0, sub_order::ABILITY, TryBoost::Ability(ally)));
            }
        }
        if self.sides[side].mist > 0 {
            handlers.push(Handler::unheld(
                0,
                sub_order::SIDE_CONDITION,
                TryBoost::Mist,
            ));
        }
        // Gen 2's Mist volatile (its holder's own condition).
        if self.rules.generation == 2
            && self.st(side, target.1).volatiles.gen1_screens & crate::battle::Volatiles::GEN1_MIST
                != 0
        {
            handlers.push(self.handler(target, 0, sub_order::CONDITION, TryBoost::Mist));
        }
        self.sort_handlers(&mut handlers);
        let from_other = source != Some(target);
        for holder in handlers.iter().map(|h| h.effect) {
            let (s, p) = match holder {
                TryBoost::Ability(holder) => holder,
                TryBoost::Item((s, p)) => {
                    if from_other && self.item(s, p) == ItemEffect::ClearAmulet {
                        for b in boosts.iter_mut() {
                            *b = (*b).max(0);
                        }
                    }
                    continue;
                }
                // Mist's onTryBoost.
                TryBoost::Mist => {
                    if let Some(source) = source
                        && from_other
                        && !self.infiltrates(source, side)
                    {
                        for b in boosts.iter_mut() {
                            *b = (*b).max(0);
                        }
                    }
                    continue;
                }
            };
            let ability = if (s, p) == target {
                // Scrappy and Full Metal Body are not breakable.
                match self.ability(s, p) {
                    ability @ (Ability::Scrappy | Ability::FullMetalBody) => ability,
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
                Ability::ClearBody | Ability::WhiteSmoke | Ability::FullMetalBody if from_other => {
                    falls(boosts, &[0, 1, 2, 3, 4, 5, 6]);
                }
                Ability::FlowerVeil
                    if from_other && self.types(side, pokemon).contains(&Type::Grass) =>
                {
                    falls(boosts, &[0, 1, 2, 3, 4, 5, 6]);
                }
                Ability::HyperCutter if from_other => falls(boosts, &[0]),
                Ability::BigPecks if from_other => falls(boosts, &[1]),
                Ability::KeenEye | Ability::Illuminate | Ability::MindsEye if from_other => {
                    falls(boosts, &[5])
                }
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
    /// A berry's boost (Ripen doubles it).
    Berry,
    /// Mirror Herb's copy of a foe's raises (which no Opportunist or Mirror Herb copies again).
    MirrorHerb,
    /// A status Z-Move's boosts (`zpower`), which Contrary and Simple leave as they are.
    ZPower,
}

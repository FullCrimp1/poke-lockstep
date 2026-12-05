//! A cheap damage estimate for search evaluations: not Showdown's arithmetic, but
//! the damage formula in floating point with the effects that most change a matchup.
//!
//! Counted: the formula with the mean roll (0.925) and no critical hit; stats of the forme
//! asked for; STAB (Adaptability); type effectiveness and immunity (Scrappy, Freeze-Dry, Flying
//! Press); spread moves at 0.75 in doubles; multi-hit moves by their expected hits (Skill Link,
//! Parental Bond); fixed damage, Low Kick and Heavy Slam by weight, Super Fang at full HP;
//! moves that take two turns or a recharge halved; accuracy (Compound Eyes, Hustle, No Guard,
//! Wide Lens); the -ate abilities and Liquid Voice; the attacker's power and stat abilities
//! (Technician, Iron Fist, Tough Claws, Strong Jaw, Mega Launcher, Sharpness, Reckless, Sheer
//! Force, Punk Rock, Steely Spirit, Huge Power, Pure Power, Hustle, Fire Mane, Water Bubble,
//! Transistor, Dragon's Maw) and items (Choice Band, Choice Specs);
//! the defender's (Thick Fat, Heatproof, Water Bubble, Purifying Salt, Dry Skin, Fluffy,
//! Filter, Solid Rock, Punk Rock, Aura Guard, Fur Coat; Assault Vest) and the immunities abilities and Air
//! Balloon give, unless Mold Breaker ignores them; Life Orb, Expert Belt, the power items and
//! the damage-reducing berries; Knock Off against a held item.
//! Left out: anything that depends on the battle's state (stat stages, screens, HP-dependent
//! abilities such as Blaze, statuses, an ally's Friend Guard), and Armor Tail's and Queenly
//! Majesty's block on priority moves. A caller adjusts for stages itself, and for
//! Multiscale, weather (rain and sun on Water and Fire moves, sand and snow on Rock and Ice
//! defenders) and terrain (the 1.3 boosts, Grassy's and Misty's halving, Psychic's block on
//! priority moves), which the estimate gives as multipliers.

use poke_lockstep_api::{
    ActiveDetails, ActiveMember, DamageEstimate, FieldSummary, HitEstimate, MoveTraits, TeamMember,
};

use super::*;

/// The mean damage roll: rolls run from 85% to 100%.
const MEAN_ROLL: f64 = 0.925;

impl Battle {
    /// This battle with `player`'s team member `member` Mega Evolved now, outside any turn, by
    /// the turn's own `runMegaEvo` (its forme's stats and types, its ability started, so
    /// Drought's sun comes, the side's one Mega Evolution used): for a search that values a
    /// position as it will be once the Mega has come (at team preview, to weigh the
    /// preview and the one Mega). `None` if the member is not active with HP left or cannot Mega
    /// Evolve. No battle calls it.
    pub fn mega_evolved_now(&self, player: Player, member: u8) -> Option<Battle> {
        let side = player.index();
        let active = self.sides[side].active.contains(&Some(member))
            && self.sides[side].team[usize::from(member)].hp > 0;
        if !active || !self.can_mega_evo(side, member) {
            return None;
        }
        let mut battle = *self;
        battle.run_mega_evo(side, member);
        Some(battle)
    }
}

impl Battle {
    /// See [`poke_lockstep_api::Battle::damage_estimate`]; sides as indices.
    pub(crate) fn estimate_damage(
        &self,
        attacker: (usize, u8, bool),
        defender: (usize, u8, bool),
    ) -> Option<DamageEstimate> {
        let (a, d) = self.combatants(attacker, defender)?;
        let doubles = self.active_per_side() > 1;
        let hits = a.sheet.moves.map(|id| {
            let data = Dex::get().move_data(id?);
            (data.category != Category::Status)
                .then(|| estimate_hit(data, &a, &d, doubles, false))?
                .map(|hit| (data.category, hit))
        });
        Some(best_of(&hits))
    }

    /// See [`poke_lockstep_api::Battle::damage_and_move_estimates`]; sides as indices. Each move's
    /// estimate is made once and serves both: the same as [`Battle::estimate_damage`] and
    /// [`Battle::estimate_move`] for each slot.
    pub(crate) fn estimate_damage_and_moves(
        &self,
        attacker: (usize, u8, bool),
        defender: (usize, u8, bool),
    ) -> (Option<DamageEstimate>, [Option<HitEstimate>; 4]) {
        let mut hits = [None; 4];
        let Some((a, d)) = self.combatants(attacker, defender) else {
            return (None, hits);
        };
        let doubles = self.active_per_side() > 1;
        let mut kept = [None; 4];
        for (index, id) in a.sheet.moves.iter().enumerate() {
            let Some(id) = *id else { continue };
            let data = Dex::get().move_data(id);
            if data.category == Category::Status {
                continue;
            }
            let hit = estimate_hit(data, &a, &d, doubles, false);
            hits[index] = hit;
            kept[index] = hit.map(|hit| (data.category, hit));
        }
        (Some(best_of(&kept)), hits)
    }

    /// See [`poke_lockstep_api::Battle::move_estimate`]; sides as indices.
    pub(crate) fn estimate_move(
        &self,
        attacker: (usize, u8, bool),
        index: u8,
        defender: (usize, u8, bool),
    ) -> Option<HitEstimate> {
        let (a, d) = self.combatants(attacker, defender)?;
        let id = (*a.sheet.moves.get(usize::from(index))?)?;
        let data = Dex::get().move_data(id);
        if data.category == Category::Status {
            return None;
        }
        estimate_hit(data, &a, &d, self.active_per_side() > 1, false)
    }

    /// See [`poke_lockstep_api::Battle::move_estimates`]; sides as indices.
    #[allow(clippy::type_complexity)]
    pub(crate) fn estimate_moves(
        &self,
        attacker: (usize, u8, bool),
        defender: (usize, u8, bool),
    ) -> Option<[Option<(u8, HitEstimate)>; 4]> {
        let (a, d) = self.combatants(attacker, defender)?;
        let doubles = self.active_per_side() > 1;
        Some(std::array::from_fn(|index| {
            let data = Dex::get().move_data((*a.sheet.moves.get(index)?)?);
            let category = match data.category {
                Category::Physical => 0,
                Category::Special => 1,
                Category::Status => return None,
            };
            Some((category, estimate_hit(data, &a, &d, doubles, true)?))
        }))
    }

    /// See [`poke_lockstep_api::Battle::active_members`]; the side as an index.
    pub(crate) fn members(&self, side: usize) -> [Option<ActiveMember>; 2] {
        std::array::from_fn(|slot| {
            if slot >= self.active_per_side() {
                return None;
            }
            let index = self.sides[side].active[slot]?;
            let mon = self.mon(side, index);
            if mon.hp == 0 {
                return None;
            }
            let boosts = &self.sides[side].slots[slot].boosts;
            Some(ActiveMember {
                index,
                mega: Dex::get().species(self.species_of(side, index)).is_mega,
                hp_fraction: f64::from(mon.hp) / f64::from(mon.max_hp().max(1)),
                stages: [boosts[0], boosts[1], boosts[2], boosts[3]],
                status: match mon.status {
                    Status::Burn => poke_lockstep_api::status::BURN,
                    Status::Poison | Status::Toxic => poke_lockstep_api::status::POISON,
                    Status::Paralysis => poke_lockstep_api::status::PARALYSIS,
                    Status::Sleep | Status::Freeze => poke_lockstep_api::status::SLEEP,
                    Status::None | Status::Fainted => poke_lockstep_api::status::NONE,
                },
                // Supreme Overlord counted its fallen as it came in; Last Respects counts all.
                fainted: if self.ability(side, index) == Ability::SupremeOverlord {
                    self.st(side, index).ability_state
                } else {
                    self.sides[side].total_fainted
                },
                raised: self.sides[side].slots[slot]
                    .boosts
                    .iter()
                    .map(|&b| b.max(0) as u8)
                    .sum(),
            })
        })
    }

    /// See [`poke_lockstep_api::Battle::field_summary`].
    pub(crate) fn summary_of_field(&self) -> FieldSummary {
        FieldSummary {
            weather: match self.weather() {
                Weather::None => 0,
                Weather::Rain => 1,
                Weather::Sun => 2,
                Weather::Sand => 3,
                Weather::Snow => 4,
            },
            terrain: match self.field.terrain {
                Terrain::None => 0,
                Terrain::Electric => 1,
                Terrain::Grassy => 2,
                Terrain::Misty => 3,
                Terrain::Psychic => 4,
            },
            trick_room: self.field.trick_room,
            tailwind: [0, 1].map(|s| self.sides[s].tailwind),
            mega_available: [0, 1]
                .map(|s| self.sides[s].in_battle().any(|p| self.can_mega_evo(s, p))),
            screens: [0, 1].map(|s| {
                let side = &self.sides[s];
                side.reflect + side.light_screen + side.aurora_veil
            }),
        }
    }

    /// See [`poke_lockstep_api::Battle::active_details`]; the side as an index.
    pub(crate) fn details(&self, side: usize) -> [Option<ActiveDetails>; 2] {
        std::array::from_fn(|slot| {
            if slot >= self.active_per_side() {
                return None;
            }
            let p = self.sides[side].active[slot]?;
            let mon = self.mon(side, p);
            if mon.hp == 0 {
                return None;
            }
            let state = &self.sides[side].slots[slot];
            let v = &state.volatiles;
            let status = match mon.status {
                Status::None | Status::Fainted => 0,
                Status::Burn => 1,
                Status::Paralysis => 2,
                Status::Sleep => 3,
                Status::Freeze => 4,
                Status::Poison => 5,
                Status::Toxic => 6,
            };
            let locked = if v.locks.encore() > 0 && !v.locks.encore_gone() {
                Some(v.locks.encore_slot())
            } else if v.rampage.locked() > 0 {
                Some(v.rampage.locked_slot())
            } else {
                v.assorted.choice_lock()
            };
            Some(ActiveDetails {
                protected: v.stall_power() > 0,
                fake_out: state.active_move_actions == 0 && self.knows_move(side, p, "fakeout"),
                substitute: v.substitute > 0,
                no_item: mon.item().is_none(),
                stages: [state.boosts[4], state.boosts[5], state.boosts[6]],
                status,
                status_turns: if matches!(status, 3 | 4) {
                    mon.status_time
                } else {
                    0
                },
                confused: v.confusion > 0,
                // Only the four move slots (not Struggle, a called move or a lock Transform
                // replaced).
                locked: locked.filter(|&s| s < 4),
                taunt: v.locks.taunt(),
                disabled: v.locks.disable() > 0,
                perish: v.lingering.perish_song(),
                yawn: v.lingering.yawn(),
                charging: v.charging.two_turn() > 0,
                recharge: v.must_recharge > 0,
                trapped: self.trapped(side, p),
                leech_seed: v.lingering.leech_seed() != 0,
                can_mega: self.can_mega_evo(side, p),
            })
        })
    }

    /// See [`poke_lockstep_api::Battle::harms_ally`]; the side as an index.
    pub(crate) fn only_harms_ally(&self, side: usize, slot: usize, index: u8) -> Option<bool> {
        let (_, data) = self.active_move(side, slot, index)?;
        Some(
            data.category != Category::Status
                && !matches!(data.script, Script::PollenPuff | Script::BeatUp),
        )
    }

    /// See [`poke_lockstep_api::Battle::pivots`]; the side as an index.
    pub(crate) fn self_switches(&self, side: usize, slot: usize, index: u8) -> Option<bool> {
        let (_, data) = self.active_move(side, slot, index)?;
        Some(data.effects.self_switch)
    }

    /// See [`poke_lockstep_api::Battle::move_traits`]; the side as an index.
    pub(crate) fn traits_now(&self, side: usize, slot: usize, index: u8) -> Option<MoveTraits> {
        let (_, data) = self.active_move(side, slot, index)?;
        Some(move_traits_of(data))
    }

    /// The Pokémon in an active slot and the move in its move slot `index` as they are now (a
    /// transformed Pokémon's copies), if both exist: `move_data` with the slot state read once.
    fn active_move(&self, side: usize, slot: usize, index: u8) -> Option<(u8, &'static MoveData)> {
        if slot >= self.active_per_side() || index >= 4 {
            return None;
        }
        let p = self.sides[side].active[slot]?;
        let transform = self.sides[side].slots[slot].transform;
        let moves = if transform.species.is_some() {
            transform.moves
        } else {
            self.sheet(side, p).moves
        };
        let id = moves[usize::from(index)]?;
        Some((p, self.move_data_of(side, p, id)))
    }

    /// See [`poke_lockstep_api::Battle::member_move_traits`]; the side as an index. The sheet's moves
    /// (not a transformed Pokémon's copies: the descriptors are fixed per decision).
    pub(crate) fn member_traits(&self, side: usize, member: u8, index: u8) -> Option<MoveTraits> {
        let id = (*self.sheet(side, member).moves.get(usize::from(index))?)?;
        Some(move_traits_of(Dex::get().move_data(id)))
    }

    /// See [`poke_lockstep_api::Battle::eval_state`].
    pub(crate) fn eval_view(&self) -> poke_lockstep_api::EvalState {
        use poke_lockstep_api::{ActiveExtra, MemberState, SideState};
        let mut out = poke_lockstep_api::EvalState::default();
        for side in 0..2 {
            let s = &self.sides[side];
            for p in s.in_battle() {
                let mon = self.mon(side, p);
                if mon.hp == 0 {
                    continue;
                }
                let slot = self.slot_of(side, p);
                let sheet = self.sheet(side, p);
                let mut types = 0u32;
                for t in self.types(side, p).iter() {
                    types |= 1 << (*t as u32);
                }
                out.members[side][usize::from(p)] = Some(MemberState {
                    slot: slot.map(|slot| slot as u8),
                    seen: s.seen & (1 << p) != 0,
                    hp: mon.hp,
                    max_hp: mon.max_hp(),
                    stats: [stat::ATK, stat::DEF, stat::SPA, stat::SPD, stat::SPE]
                        .map(|k| self.stored_stat(side, p, k) as u16),
                    speed: self.action_speed(side, p),
                    status: match mon.status {
                        Status::None | Status::Fainted => 0,
                        Status::Burn => 1,
                        Status::Paralysis => 2,
                        Status::Sleep => 3,
                        Status::Freeze => 4,
                        Status::Poison => 5,
                        Status::Toxic => 6,
                    },
                    status_turns: if matches!(mon.status, Status::Sleep | Status::Freeze) {
                        mon.status_time
                    } else {
                        0
                    },
                    toxic: if mon.status == Status::Toxic {
                        mon.toxic_stage()
                    } else {
                        0
                    },
                    no_item: mon.item().is_none(),
                    types,
                    ability_changed: slot.is_some_and(|slot| {
                        let state = &s.slots[slot];
                        state.volatiles.gastro_acid()
                            || state.ability != sheet.forme_ability(mon.mega_evolved())
                    }),
                });
            }
            for slot in 0..self.active_per_side().min(2) {
                let Some(p) = s.active[slot] else { continue };
                if self.mon(side, p).hp == 0 {
                    continue;
                }
                let state = &s.slots[slot];
                let v = &state.volatiles;
                out.actives[side][slot] = Some(ActiveExtra {
                    substitute: v.substitute,
                    confusion: v.confusion,
                    encore: if v.locks.encore_gone() {
                        0
                    } else {
                        v.locks.encore()
                    },
                    disable: v.locks.disable(),
                    disabled_slot: v.locks.disable_slot(),
                    torment: v.locks.torment(),
                    heal_block: v.locks.heal_block() > 0,
                    throat_chop: v.locks.throat_chop() > 0,
                    focus_energy: v.assorted.focus_energy(),
                    curse: v.lingering.curse(),
                    salt_cure: v.lingering.salt_cure(),
                    last_move: v.locks.last_move().filter(|&m| m < 4),
                    first_turn: state.active_move_actions == 0,
                    protects: v.stall_power(),
                });
            }
            let turn = u16::from(self.overflowed_turn());
            out.sides[side] = SideState {
                tailwind: s.tailwind,
                reflect: s.reflect,
                light_screen: s.light_screen,
                aurora_veil: s.aurora_veil,
                safeguard: s.safeguard,
                stealth_rock: s.hazards.has(Hazard::StealthRock),
                spikes: s.hazards.spikes(),
                toxic_spikes: s.hazards.toxic_spikes(),
                sticky_web: s.hazards.has(Hazard::StickyWeb),
                wish: [0, 1].map(|k| u8::from(s.slot_conditions[k].wish_max_hp > 0)),
                wish_hp: [0, 1].map(|k| s.slot_conditions[k].wish_max_hp / 2),
                future: [0, 1].map(|k| {
                    let due = s.slot_conditions[k].future_turn;
                    if due == 0 {
                        0
                    } else {
                        due.saturating_sub(turn).min(3) as u8 + 1
                    }
                }),
                healing_wish: [0, 1].map(|k| s.slot_conditions[k].healing_wish),
                mega_used: s.mega_used,
                fainted: s.total_fainted,
            };
        }
        out.field = poke_lockstep_api::FieldState {
            weather_turns: if self.weather() == Weather::None {
                0
            } else {
                self.field.weather_turns
            },
            terrain_turns: if self.field.terrain == Terrain::None {
                0
            } else {
                self.field.terrain_turns
            },
            trick_room: self.field.trick_room,
            gravity: self.field.gravity,
            wonder_room: self.field.wonder_room,
            magic_room: self.field.magic_room,
            turn: u16::from(self.overflowed_turn()),
        };
        out
    }

    /// See [`poke_lockstep_api::Battle::member_sheet`]; the side as an index.
    pub(crate) fn sheet_names(&self, side: usize, member: u8) -> poke_lockstep_api::MemberSheet {
        let dex = Dex::get();
        let sheet = self.sheet(side, member);
        let mon = self.mon(side, member);
        poke_lockstep_api::MemberSheet {
            species: dex.species(sheet.species).id.clone(),
            mega: sheet
                .mega
                .map(|forme| dex.species(forme.species).id.clone()),
            item: mon
                .item()
                .or(mon.last_item())
                .map(|item| dex.item(item).id.clone()),
            ability: sheet.ability.showdown_id().to_string(),
            moves: sheet
                .moves
                .map(|m| m.map(|id| dex.move_data(id).id.clone())),
        }
    }

    /// See [`poke_lockstep_api::Battle::spoils_ally`]; the side as an index.
    pub(crate) fn only_spoils_ally(&self, side: usize, slot: usize, index: u8) -> Option<bool> {
        let (_, data) = self.active_move(side, slot, index)?;
        let Some(status) = data.effects.status.as_deref() else {
            return Some(false);
        };
        if data.category != Category::Status {
            return Some(false);
        }
        let Some(ally) = (0..self.active_per_side())
            .filter(|&s| s != slot)
            .find_map(|s| self.sides[side].active[s])
        else {
            return Some(false);
        };
        if self.mon(side, ally).status != Status::None {
            return Some(true);
        }
        let helped = [Ability::Guts, Ability::MarvelScale, Ability::QuickFeet]
            .into_iter()
            .chain((status == "psn" || status == "tox").then_some(Ability::PoisonHeal))
            .filter(|_| status != "slp" && status != "frz")
            .any(|a| self.has_ability(side, ally, a));
        Some(!helped)
    }

    /// See [`poke_lockstep_api::Battle::move_fails`]; the side as an index. Always: Tailwind while the
    /// side's is up (Maybe if a foe knows Court Change, which can swap it away first). Maybe:
    /// a weather or terrain already up (another can be set first), a screen or Safeguard
    /// already up (Brick Break or Defog can clear it first), Aurora Veil without snow, and a
    /// status move into a foe that cannot take it now (the foe can switch out first): already
    /// statused, immune by type (or to the move's type), Prankster into a Dark type, behind
    /// Good as Gold, Purifying Salt or an ability against that status (unless the user has
    /// Mold Breaker), Misty Terrain (or Electric Terrain, for sleep) on a grounded foe, or the
    /// foes' Safeguard (unless the user infiltrates). (Fake Out and First Impression after the
    /// first turn are not legal at all: Champions disables them.)
    pub(crate) fn fails_now(
        &self,
        side: usize,
        slot: usize,
        index: u8,
        target: i8,
    ) -> Option<poke_lockstep_api::Fails> {
        use poke_lockstep_api::Fails;
        if slot >= self.active_per_side() || index >= 4 {
            return None;
        }
        let p = self.sides[side].active[slot]?;
        self.moves_of(side, p)[usize::from(index)]?;
        let data = self.move_data(side, p, index);
        let foe = 1 - side;
        let foes_know = |id: &str| {
            (0..self.active_per_side())
                .filter_map(|s| self.sides[foe].active[s])
                .any(|q| self.knows_move(foe, q, id))
        };
        if data.script == Script::Tailwind && self.sides[side].tailwind > 0 {
            return Some(if foes_know("courtchange") {
                Fails::Maybe
            } else {
                Fails::Always
            });
        }
        let up = data
            .effects
            .weather
            .is_some_and(|w| self.field.weather == w)
            || data
                .effects
                .terrain
                .is_some_and(|t| self.field.terrain == t)
            || (data.script == Script::Screen
                && match data.id.as_str() {
                    "reflect" => self.sides[side].reflect > 0,
                    "lightscreen" => self.sides[side].light_screen > 0,
                    "auroraveil" => {
                        self.sides[side].aurora_veil > 0 || self.weather() != Weather::Snow
                    }
                    "safeguard" => self.sides[side].safeguard > 0,
                    _ => false,
                });
        if up {
            return Some(Fails::Maybe);
        }
        let Some(status) = data
            .effects
            .status
            .as_deref()
            .and_then(Status::from_showdown_id)
        else {
            return Some(Fails::Never);
        };
        if data.category != Category::Status || target <= 0 {
            return Some(Fails::Never);
        }
        let Some(q) = self.sides[foe]
            .active
            .get(usize::from(target.unsigned_abs()) - 1)
            .copied()
            .flatten()
        else {
            return Some(Fails::Never);
        };
        let chart = &Dex::get().type_chart;
        let types = self.types(foe, q);
        let immunity = if status == Status::Toxic {
            "psn"
        } else {
            status.showdown_id().expect("a real status")
        };
        let corrosion = matches!(status, Status::Poison | Status::Toxic)
            && self.has_ability(side, p, Ability::Corrosion);
        let breaks = self.has_ability(side, p, Ability::MoldBreaker);
        let ability = self.ability(foe, q);
        let blocked = self.mon(foe, q).status != Status::None
            || (!corrosion && chart.immune_to_effect(immunity, &types))
            || (!data.effects.ignore_immunity && chart.immune(data.move_type, &types))
            || (data.flags.has("powder") && chart.immune_to_effect("powder", &types))
            || (self.has_ability(side, p, Ability::Prankster)
                && chart.immune_to_effect("prankster", &types))
            || (!breaks
                && match ability {
                    Ability::GoodAsGold | Ability::PurifyingSalt => true,
                    Ability::Insomnia | Ability::VitalSpirit | Ability::SweetVeil => {
                        status == Status::Sleep
                    }
                    Ability::Limber => status == Status::Paralysis,
                    Ability::WaterBubble | Ability::ThermalExchange | Ability::WaterVeil => {
                        status == Status::Burn
                    }
                    Ability::Immunity => matches!(status, Status::Poison | Status::Toxic),
                    Ability::Overcoat => data.flags.has("powder"),
                    _ => false,
                })
            || (self.grounded(foe, q)
                && (self.field.terrain == Terrain::Misty
                    || (self.field.terrain == Terrain::Electric && status == Status::Sleep)))
            || (self.sides[foe].safeguard > 0 && !self.has_ability(side, p, Ability::Infiltrator));
        Some(if blocked { Fails::Maybe } else { Fails::Never })
    }

    /// See [`poke_lockstep_api::Battle::team_members`]; the side as an index.
    pub(crate) fn living_members(&self, side: usize) -> [Option<TeamMember>; 6] {
        let mut out = [None; 6];
        for p in self.sides[side].in_battle() {
            let mon = self.mon(side, p);
            if mon.hp > 0 {
                out[usize::from(p)] = Some(TeamMember {
                    hp_fraction: f64::from(mon.hp) / f64::from(mon.max_hp().max(1)),
                    mega: Dex::get().species(self.species_of(side, p)).is_mega,
                    active: self.slot_of(side, p).is_some(),
                    can_mega: self.can_mega_evo(side, p),
                    statused: mon.status != Status::None,
                    status: match mon.status {
                        Status::Burn => poke_lockstep_api::status::BURN,
                        Status::Poison | Status::Toxic => poke_lockstep_api::status::POISON,
                        Status::Paralysis => poke_lockstep_api::status::PARALYSIS,
                        Status::Sleep | Status::Freeze => poke_lockstep_api::status::SLEEP,
                        Status::None | Status::Fainted => poke_lockstep_api::status::NONE,
                    },
                });
            }
        }
        out
    }

    /// What the damage and move estimates read that can change in a battle: per side and team
    /// member, its held item (0 for none) and, in the top bit, whether it can be knocked off.
    /// The rest is the sheets, which never change, so two states of one battle (the same
    /// teams) with equal keys have equal estimates for every pair, and a table of estimates
    /// built for one serves the other.
    pub fn estimate_key(&self) -> [[u16; MAX_TEAM]; 2] {
        std::array::from_fn(|side| {
            std::array::from_fn(|p| {
                if p >= usize::from(self.sides[side].team_size) {
                    return 0;
                }
                let p = p as u8;
                let item = self.mon(side, p).item().map_or(0, |i| i.index() as u16 + 1);
                item | u16::from(self.knockable((side, p))) << 15
            })
        })
    }

    /// Everything a table of estimates built from this battle reads: the team
    /// sheets, by their interned address (equal teams share one; a `&'static` sheet is never
    /// freed or changed, so equal addresses are equal sheets), the team sizes (a short team's
    /// sheet is padded), the actives a side (doubles' spread moves) and
    /// [`Battle::estimate_key`]. Two battles with equal keys have equal damage and move
    /// estimates for every pair, and equal move traits.
    pub fn estimates_key(&self) -> (usize, [u8; 2], usize, [[u16; MAX_TEAM]; 2]) {
        (
            std::ptr::from_ref(self.sheet) as usize,
            [self.sides[0].team_size, self.sides[1].team_size],
            self.active_per_side(),
            self.estimate_key(),
        )
    }

    fn knockable(&self, (side, p): (usize, u8)) -> bool {
        self.mon(side, p)
            .item()
            .is_some_and(|item| !self.item_stays_with(item, (side, p)))
    }

    /// The attacker and the defender in the formes asked for; `None` for an index outside
    /// the team.
    fn combatants(
        &self,
        (side, attacker, a_mega): (usize, u8, bool),
        (foe, defender, d_mega): (usize, u8, bool),
    ) -> Option<(Combatant, Combatant)> {
        if attacker >= self.sides[side].team_size || defender >= self.sides[foe].team_size {
            return None;
        }
        let dex = Dex::get();
        let (a_sheet, d_sheet) = (self.sheet(side, attacker), self.sheet(foe, defender));
        let forme = |sheet: &PokemonSheet, mega: bool| match sheet.mega {
            Some(forme) if mega => forme.species,
            _ => sheet.species,
        };
        let a_ability = a_sheet.forme_ability(a_mega);
        let d_ability = match d_sheet.forme_ability(d_mega) {
            ability if a_ability == Ability::MoldBreaker && ability_flag(ability, "breakable") => {
                Ability::NoAbility
            }
            ability => ability,
        };
        let a = Combatant {
            sheet: a_sheet,
            species: dex.species(forme(a_sheet, a_mega)),
            stats: a_sheet.forme_stats(a_mega),
            ability: a_ability,
            item: self.held_item(side, attacker),
            knockable: self.knockable((side, attacker)),
            no_item: self.mon(side, attacker).item().is_none(),
        };
        let d = Combatant {
            sheet: d_sheet,
            species: dex.species(forme(d_sheet, d_mega)),
            stats: d_sheet.forme_stats(d_mega),
            ability: d_ability,
            item: self.held_item(foe, defender),
            knockable: self.knockable((foe, defender)),
            no_item: self.mon(foe, defender).item().is_none(),
        };
        Some((a, d))
    }
}

/// What the estimate reads about one side of a matchup.
struct Combatant {
    sheet: &'static PokemonSheet,
    species: &'static crate::dex::Species,
    stats: &'static crate::dex::StatArray,
    ability: Ability,
    item: ItemEffect,
    /// Holds an item Knock Off can remove (any but its own Mega Stone).
    knockable: bool,
    /// Holds no item (Acrobatics).
    no_item: bool,
}

/// On the ground for terrain (no Flying type, Levitate or Air Balloon).
fn grounded(c: &Combatant) -> bool {
    !c.species.types.contains(&Type::Flying)
        && !matches!(c.ability, Ability::Levitate | Ability::Eelevate)
        && c.item != ItemEffect::AirBalloon
}

/// Of one attacker's hits on one defender, each category's best by damage times accuracy (the
/// first of equals), with its state multipliers the best of the category's in each state
/// ([`HitEstimate::take_state_bests`]).
fn best_of(hits: &[Option<(Category, HitEstimate)>; 4]) -> DamageEstimate {
    let value = |h: &HitEstimate| h.fraction * h.accuracy;
    let mut out = DamageEstimate::default();
    for (category, best) in [
        (Category::Physical, &mut out.physical),
        (Category::Special, &mut out.special),
    ] {
        let of = || hits.iter().flatten().filter(move |(c, _)| *c == category);
        for (_, hit) in of() {
            if value(hit) > value(best) {
                *best = *hit;
            }
        }
        best.take_state_bests(of().map(|(_, h)| h), value);
    }
    out
}

/// One move's estimate (see [`poke_lockstep_api::HitEstimate`]); `None` for a move that does nothing
/// to the defender or whose power the estimate cannot tell. With `later`, what the move pays
/// or earns later too: the stages it gives its user, and a two-turn move's charge
/// in the weather's multipliers.
fn estimate_hit(
    data: &MoveData,
    a: &Combatant,
    d: &Combatant,
    doubles: bool,
    later: bool,
) -> Option<HitEstimate> {
    if data.script == Script::TerrainPulse {
        // Terrain Pulse: Normal with no terrain; from a grounded user in each terrain its type,
        // at double power.
        let clear = estimate_typed(data, a, d, doubles, None, later);
        let typed = [Type::Electric, Type::Grass, Type::Fairy, Type::Psychic]
            .map(|t| estimate_typed(data, a, d, doubles, Some(t), later));
        let value = |hit: &Option<HitEstimate>, terrain: usize| {
            hit.as_ref()
                .map_or(0.0, |h| h.fraction * h.terrain[terrain])
        };
        let values: [f32; 5] = std::array::from_fn(|t| match t {
            t if t > 0 && grounded(a) => value(&typed[t - 1], t),
            t => value(&clear, t),
        });
        let reference = values.iter().copied().fold(0.0, f32::max);
        let mut hit = clear.or_else(|| typed.iter().flatten().next().copied())?;
        if reference <= 0.0 {
            return None;
        }
        hit.fraction = reference;
        hit.terrain = values.map(|v| v / reference);
        return Some(hit);
    }
    if data.script != Script::WeatherBall {
        return estimate_typed(data, a, d, doubles, None, later);
    }
    // Weather Ball: Normal with no weather; in each weather its type, at double power.
    let clear = estimate_typed(data, a, d, doubles, None, later);
    let typed = [Type::Water, Type::Fire, Type::Rock, Type::Ice]
        .map(|t| estimate_typed(data, a, d, doubles, Some(t), later));
    let value = |hit: &Option<HitEstimate>, weather: usize| {
        hit.as_ref()
            .map_or(0.0, |h| h.fraction * h.weather[weather])
    };
    let values: [f32; 5] = std::array::from_fn(|w| match w {
        0 => value(&clear, 0),
        w => value(&typed[w - 1], w),
    });
    let reference = values.iter().copied().fold(0.0, f32::max);
    let mut hit = clear.or_else(|| typed.iter().flatten().next().copied())?;
    if reference <= 0.0 {
        return None;
    }
    hit.fraction = reference;
    hit.weather = values.map(|v| v / reference);
    Some(hit)
}

/// [`estimate_hit`] for most moves; with `weather_type`, Weather Ball in the weather that
/// makes it that type (double power), or Terrain Pulse in the terrain that does.
fn estimate_typed(
    data: &MoveData,
    a: &Combatant,
    d: &Combatant,
    doubles: bool,
    weather_type: Option<Type>,
    later: bool,
) -> Option<HitEstimate> {
    let level = a.sheet.level;
    let flag = |f: &str| data.flags.has(f);
    let physical = data.category == Category::Physical;
    let mut move_type = data.move_type;
    let mut power = f64::from(data.base_power);
    if let Some(t) = type_changer(a.ability)
        && move_type == Type::Normal
        && !NO_MODIFY_TYPE.contains(&data.id.as_str())
    {
        move_type = t;
        power *= 4915.0 / 4096.0;
    }
    if a.ability == Ability::LiquidVoice && flag("sound") {
        move_type = Type::Water;
    }
    if let Some(t) = weather_type {
        move_type = t;
        power *= 2.0;
    }

    // Immunities: by type (Scrappy hits Ghosts with Normal and Fighting moves), by ability, and
    // Air Balloon.
    let chart = &Dex::get().type_chart;
    let d_types: &[Type] = &d.species.types;
    let scrappy =
        a.ability == Ability::Scrappy && matches!(move_type, Type::Normal | Type::Fighting);
    let ability_immune = match (d.ability, move_type) {
        (Ability::Levitate | Ability::Eelevate | Ability::EarthEater, Type::Ground)
        | (Ability::VoltAbsorb | Ability::MotorDrive | Ability::LightningRod, Type::Electric)
        | (Ability::WaterAbsorb | Ability::DrySkin | Ability::StormDrain, Type::Water)
        | (Ability::FlashFire, Type::Fire)
        | (Ability::SapSipper, Type::Grass) => true,
        (Ability::Bulletproof, _) => flag("bullet"),
        (Ability::Soundproof, _) => flag("sound"),
        _ => false,
    };
    let type_immune = d_types
        .iter()
        .any(|&t| !(scrappy && t == Type::Ghost) && chart.immune(move_type, &[t]));
    if type_immune
        || ability_immune
        || move_type == Type::Ground && d.item == ItemEffect::AirBalloon
    {
        return None;
    }

    let mut accuracy = if a.ability == Ability::NoGuard || d.ability == Ability::NoGuard {
        1.0
    } else {
        let mut accuracy = data.accuracy.map_or(1.0, |a| f64::from(a) / 100.0);
        if a.ability == Ability::CompoundEyes {
            accuracy *= 1.3;
        }
        if a.ability == Ability::Hustle && physical {
            accuracy *= 0.8;
        }
        if a.item == ItemEffect::WideLens {
            accuracy *= 4505.0 / 4096.0;
        }
        accuracy.min(1.0)
    };
    let d_max = f64::from(d.stats[stat::HP].max(1));
    let survived_from_full = |hits: f64| {
        hits <= 1.0 && (d.ability == Ability::Sturdy || d.item == ItemEffect::FocusSash)
    };
    // Fixed damage skips the formula.
    if let Some(fixed) = data.effects.fixed_damage {
        let amount = match fixed {
            FixedDamage::Level => f64::from(level),
            FixedDamage::Amount(hp) => f64::from(hp),
        };
        return Some(HitEstimate {
            fraction: (amount / d_max) as f32,
            accuracy: accuracy as f32,
            survived_from_full: survived_from_full(1.0),
            halved_at_full: false,
            weather: [1.0; 5],
            terrain: [1.0; 5],
            // Fixed damage: no stat stage changes it.
            stat_share: 0.0,
            ..HitEstimate::default()
        });
    }
    if data.effects.ohko.is_some() {
        return None;
    }
    // ModifyWeight: Heavy Metal doubles, Light Metal halves (rounded down); at least 1.
    let weight = |c: &Combatant| {
        match c.ability {
            Ability::HeavyMetal => 2 * c.species.weight_hg,
            Ability::LightMetal => c.species.weight_hg / 2,
            _ => c.species.weight_hg,
        }
        .max(1)
    };
    match data.script {
        Script::SuperFang => {
            return Some(HitEstimate {
                fraction: 0.5,
                accuracy: accuracy as f32,
                survived_from_full: false,
                halved_at_full: false,
                weather: [1.0; 5],
                terrain: [1.0; 5],
                stat_share: 0.0,
                ..HitEstimate::default()
            });
        }
        Script::LowKick => {
            power = match weight(d) {
                2000.. => 120.0,
                1000.. => 100.0,
                500.. => 80.0,
                250.. => 60.0,
                100.. => 40.0,
                _ => 20.0,
            };
        }
        Script::HeavySlam => {
            let (mine, theirs) = (weight(a), weight(d));
            power = match (1..=5).rev().find(|&k| mine >= theirs * k) {
                Some(5) => 120.0,
                Some(4) => 100.0,
                Some(3) => 80.0,
                Some(2) => 60.0,
                _ => 40.0,
            };
        }
        // 20, 40 and 60: 40 a hit on average.
        Script::TripleAxel => power = 40.0,
        Script::Acrobatics if a.no_item => power *= 2.0,
        Script::KnockOff if d.knockable => power *= 1.5,
        _ => {}
    }
    if power == 0.0 {
        return None;
    }
    let mut hits = match data.effects.multihit {
        Some((2, 5)) if a.ability == Ability::SkillLink => 5.0,
        // Two and three hits 35% of the time each, four and five 15%.
        Some((2, 5)) => 3.1,
        Some((lo, hi)) => f64::from(lo + hi) / 2.0,
        None => 1.0,
    };
    if hits == 1.0 && a.ability == Ability::ParentalBond {
        hits = 1.25;
    }

    // Power: the attacker's ability, then its item.
    let ability_power = match a.ability {
        Ability::Technician if power <= 60.0 => 1.5,
        Ability::IronFist if flag("punch") => 4915.0 / 4096.0,
        Ability::Reckless if data.effects.recoil.is_some() || data.script == Script::Crash => {
            4915.0 / 4096.0
        }
        Ability::ToughClaws if flag("contact") => 5325.0 / 4096.0,
        Ability::SheerForce if !data.effects.secondaries.is_empty() => 5325.0 / 4096.0,
        Ability::StrongJaw if flag("bite") => 1.5,
        Ability::MegaLauncher if flag("pulse") => 1.5,
        Ability::Sharpness if flag("slicing") => 1.5,
        Ability::PunkRock if flag("sound") => 5325.0 / 4096.0,
        Ability::SteelySpirit if move_type == Type::Steel => 1.5,
        // The attacker's own Fairy Aura (a partner's or foe's is not seen here).
        Ability::FairyAura if move_type == Type::Fairy => 5448.0 / 4096.0,
        _ => 1.0,
    };
    power *= ability_power;
    power *= match a.item {
        ItemEffect::CategoryBoost(c) if c == data.category => 4505.0 / 4096.0,
        ItemEffect::TypeBoost(t) if t == move_type => 4915.0 / 4096.0,
        _ => 1.0,
    };

    // Attack and defense: the overrides (Body Press, Psyshock), Foul Play's, and abilities.
    let usual_atk = if physical { stat::ATK } else { stat::SPA };
    let usual_def = if physical { stat::DEF } else { stat::SPD };
    let atk = data.effects.offensive_stat.unwrap_or(usual_atk);
    let def = data.effects.defensive_stat.unwrap_or(usual_def);
    let mut attack = f64::from(if data.effects.offense_from_target {
        d.stats[atk]
    } else {
        a.stats[atk]
    });
    attack *= match a.ability {
        Ability::HugePower | Ability::PurePower if physical => 2.0,
        Ability::Hustle if physical => 1.5,
        Ability::FireMane if move_type == Type::Fire => 1.5,
        Ability::WaterBubble if move_type == Type::Water => 2.0,
        Ability::Transistor if move_type == Type::Electric => 5325.0 / 4096.0,
        Ability::DragonsMaw if move_type == Type::Dragon => 1.5,
        _ => 1.0,
    };
    // Choice Band's onModifyAtk and Choice Specs' onModifySpA, as the engine applies them (by
    // the move's category); Assault Vest's onModifySpD (Reg M-D's new items).
    attack *= match a.item {
        ItemEffect::ChoiceBand if physical => 1.5,
        ItemEffect::ChoiceSpecs if !physical => 1.5,
        _ => 1.0,
    };
    // Light Ball doubles a Pikachu's attacking stat, either category.
    if a.item == ItemEffect::LightBall && a.species.base_species == "Pikachu" {
        attack *= 2.0;
    }
    let mut defense = f64::from(d.stats[def].max(1));
    if d.ability == Ability::FurCoat && def == stat::DEF {
        defense *= 2.0;
    }
    if d.item == ItemEffect::AssaultVest && def == stat::SPD {
        defense *= 1.5;
    }

    let effectiveness: i32 = d_types
        .iter()
        .map(|&t| match data.script {
            Script::FreezeDry if t == Type::Water => 1,
            Script::FlyingPress => {
                i32::from(chart.effectiveness(move_type, &[t]))
                    + i32::from(chart.effectiveness(Type::Flying, &[t]))
            }
            _ => i32::from(chart.effectiveness(move_type, &[t])),
        })
        .sum();
    let level_factor = f64::from(2 * u32::from(level) / 5 + 2);
    let base = level_factor * power * attack / defense / 50.0;
    let mut damage = base + 2.0;
    // A multiplier on power, attack or defense taken through the formula's + 2: exact for
    // the state multipliers below (Facade's doubling does not double the + 2).
    let inner = |m: f64| (m * base + 2.0) / (base + 2.0);
    if doubles
        && matches!(
            data.target,
            MoveTarget::AllAdjacentFoes | MoveTarget::AllAdjacent
        )
    {
        damage *= 0.75;
    }
    damage *= MEAN_ROLL;
    // Critical hits: the estimate's figures follow the engine's mean with the usual 1 in 24
    // (a plain 1.5 for Flower Trick ran 2.9% high), so a move's own
    // chance (a high ratio, Scope Lens, Super Luck; always for Flower Trick, Frost Breath and
    // Storm Throw; never into Battle Armor or Shell Armor) counts against that.
    let crit_chance = if matches!(d.ability, Ability::BattleArmor | Ability::ShellArmor) {
        0.0
    } else if data.effects.will_crit {
        1.0
    } else {
        let ratio = data.crit_ratio
            + u8::from(a.item == ItemEffect::ScopeLens)
            + u8::from(a.ability == Ability::SuperLuck);
        match crate::calc::CRIT_DENOMINATORS[usize::from(ratio.min(4))] {
            0 => 0.0,
            n => 1.0 / f64::from(n),
        }
    };
    damage *= (1.0 + 0.5 * crit_chance) / (1.0 + 0.5 / 24.0);
    // Protean and Libero make the user the move's type before it hits (once a switch-in: the
    // first move, which is the one a matchup estimate reads, and later ones of the same type).
    if a.species.types.contains(&move_type)
        || matches!(a.ability, Ability::Protean | Ability::Libero)
    {
        damage *= if a.ability == Ability::Adaptability {
            2.0
        } else {
            1.5
        };
    }
    damage *= 2f64.powi(effectiveness.clamp(-6, 6));
    damage *= match (d.ability, move_type) {
        (Ability::ThickFat, Type::Fire | Type::Ice)
        | (Ability::Heatproof | Ability::WaterBubble, Type::Fire)
        | (Ability::PurifyingSalt, Type::Ghost) => 0.5,
        (Ability::DrySkin, Type::Fire) => 1.25,
        (Ability::Fluffy, Type::Fire) if flag("contact") => 1.0,
        (Ability::Fluffy, Type::Fire) => 2.0,
        (Ability::Fluffy | Ability::AuraGuard, _) if flag("contact") => 0.5,
        (Ability::Filter | Ability::SolidRock, _) if effectiveness > 0 => 0.75,
        (Ability::PunkRock, _) if flag("sound") => 0.5,
        _ => 1.0,
    };
    // A damage-reducing berry, while held (the table is rebuilt from the items held).
    if let ItemEffect::Berry(Berry::Resist(t)) = d.item
        && t == move_type
        && (t == Type::Normal || effectiveness > 0)
    {
        damage *= 0.5;
    }
    damage *= match a.item {
        ItemEffect::LifeOrb => 5324.0 / 4096.0,
        ItemEffect::ExpertBelt if effectiveness > 0 => 4915.0 / 4096.0,
        _ => 1.0,
    };
    if data.script == Script::TwoTurn || flag("recharge") {
        damage *= 0.5;
    }
    accuracy = accuracy.clamp(0.0, 1.0);
    // Weather: rain and sun on Water and Fire moves; sand's Special Defense for Rock types and
    // snow's Defense for Ice types.
    let mut weather = [
        1.0,
        match move_type {
            Type::Water => 1.5,
            Type::Fire => 0.5,
            _ => 1.0,
        },
        match move_type {
            Type::Fire => 1.5,
            Type::Water => 0.5,
            _ => 1.0,
        },
        (if def == stat::SPD && d_types.contains(&Type::Rock) {
            2.0 / 3.0
        } else {
            1.0
        }) * if a.ability == Ability::SandForce
            && matches!(move_type, Type::Rock | Type::Ground | Type::Steel)
        {
            5325.0 / 4096.0
        } else {
            1.0
        },
        if def == stat::DEF && d_types.contains(&Type::Ice) {
            2.0 / 3.0
        } else {
            1.0
        },
    ];
    // Solar Power: 1.5 Special Attack in sun.
    if a.ability == Ability::SolarPower && !physical {
        weather[2] *= 1.5;
    }
    // Mega Sol: the user's moves act as in sun whatever the weather (sun's Fire and Water
    // factors in every column; sand's and snow's defence boosts still apply).
    if a.ability == Ability::MegaSol {
        let sun = weather[2];
        weather[0] = sun;
        weather[1] = sun;
        weather[3] *= sun;
        weather[4] *= sun;
    }
    // Terrain, for grounded Pokémon.
    let (a_grounded, d_grounded) = (grounded(a), grounded(d));
    let boost = |t: Type| {
        if a_grounded && move_type == t {
            5325.0 / 4096.0
        } else {
            1.0
        }
    };
    // What the move pays or earns later: the stages its user's attacking stat takes
    // from its own sure effects (Sheer Force gives up the secondary ones; Contrary turns them
    // round), and what the weather does to a two-turn move's charge.
    let (mut stage_before, mut stage_after) = (0i8, 0i8);
    if later && !data.effects.offense_from_target {
        let e = &data.effects;
        let stage = |b: &Boosts| b[atk - 1];
        let sure = |chance: Option<u8>| chance.is_none_or(|c| c >= 100);
        stage_after = e
            .self_boosts
            .as_ref()
            .filter(|(chance, _)| sure(*chance))
            .map_or(0, |(_, b)| stage(b))
            + e.self_boost.as_ref().map_or(0, stage);
        if a.ability != Ability::SheerForce {
            stage_after += e
                .secondaries
                .iter()
                .filter(|s| sure(s.chance))
                .filter_map(|s| s.self_boosts.as_ref())
                .map(stage)
                .sum::<i8>();
        }
        // Electro Shot and Meteor Beam raise Special Attack each time they start.
        if matches!(data.id.as_str(), "electroshot" | "meteorbeam") && atk == stat::SPA {
            stage_before = 1;
            stage_after += 1;
        }
        if a.ability == Ability::Contrary {
            (stage_before, stage_after) = (-stage_before, -stage_after);
        }
    }
    if later && data.script == Script::TwoTurn {
        // No charge (the halving undone), or the weather's half power.
        let charge: [f64; 5] = match data.id.as_str() {
            "electroshot" => [1.0, 2.0, 1.0, 1.0, 1.0],
            "solarbeam" | "solarblade" => [1.0, 0.5, 2.0, 0.5, 0.5],
            _ => [1.0; 5],
        };
        for (w, c) in weather.iter_mut().zip(charge) {
            *w *= c;
        }
    }
    let quake = matches!(data.id.as_str(), "earthquake" | "bulldoze" | "magnitude");
    // Grass Pelt: 1.5 Defense in Grassy Terrain (grounded or not).
    let pelt = if d.ability == Ability::GrassPelt && def == stat::DEF {
        2.0 / 3.0
    } else {
        1.0
    };
    let terrain = [
        // Steel Roller fails with no terrain.
        if data.script == Script::SteelRoller {
            0.0
        } else {
            1.0
        },
        // Rising Voltage: double power in Electric Terrain on a grounded target.
        boost(Type::Electric)
            * if data.script == Script::RisingVoltage && d_grounded {
                inner(2.0)
            } else {
                1.0
            },
        boost(Type::Grass) * if d_grounded && quake { 0.5 } else { 1.0 } * pelt,
        if d_grounded && move_type == Type::Dragon {
            0.5
        } else {
            1.0
        },
        if d_grounded && data.priority > 0 {
            0.0
        } else if data.script == Script::ExpandingForce && a_grounded {
            // 1.5 power, and it hits both foes (0.75 each in doubles).
            boost(Type::Psychic) * 1.5 * if doubles { 0.75 } else { 1.0 }
        } else {
            boost(Type::Psychic)
        },
    ];
    // The state multipliers: the user's status (burn halves a physical
    // move, but not Facade or a Guts user's; Guts 1.5 Attack with any status; Facade double
    // with one but sleep; Champions' Toxic Boost double power when poisoned), the defender's
    // (Hex double; Marvel Scale's 1.5 Defense), and the pinch abilities at a third of the HP.
    use poke_lockstep_api::status as st;
    let facade = data.script == Script::Facade;
    let by_status: [f64; st::KINDS] = std::array::from_fn(|s| {
        let s = s as u8;
        if s == st::NONE {
            return 1.0;
        }
        let mut m = 1.0;
        if a.ability == Ability::Guts && physical {
            m *= 1.5;
        }
        if facade && s != st::SLEEP {
            m *= 2.0;
        }
        if a.ability == Ability::ToxicBoost && physical && s == st::POISON {
            m *= 2.0;
        }
        let burn = s == st::BURN && physical && !facade && a.ability != Ability::Guts;
        inner(m) * if burn { 0.5 } else { 1.0 }
    });
    let mut target_statused = 1.0;
    if data.script == Script::Hex {
        target_statused *= 2.0;
    }
    if d.ability == Ability::MarvelScale && def == stat::DEF {
        target_statused /= 1.5;
    }
    let target_statused = inner(target_statused);
    let pinch = match (a.ability, move_type) {
        (Ability::Blaze, Type::Fire)
        | (Ability::Torrent, Type::Water)
        | (Ability::Overgrow, Type::Grass)
        | (Ability::Swarm, Type::Bug) => inner(1.5),
        _ => 1.0,
    };
    Some(HitEstimate {
        fraction: (damage * hits / d_max) as f32,
        accuracy: accuracy as f32,
        survived_from_full: survived_from_full(hits),
        halved_at_full: d.ability == Ability::Multiscale,
        weather: weather.map(|x: f64| x as f32),
        terrain: terrain.map(|x: f64| x as f32),
        stage_before,
        stage_after,
        by_status: by_status.map(|x| x as f32),
        target_statused: target_statused as f32,
        pinch: pinch as f32,
        // Eruption, Water Spout, Dragon Energy: power times the user's HP fraction (read at
        // full HP here), through the formula's + 2.
        hp_power: if data.script == Script::Eruption {
            (base / (base + 2.0)) as f32
        } else {
            0.0
        },
        // Last Respects: +50 power a fainted teammate; Supreme Overlord: +10% power each.
        by_fainted: std::array::from_fn(|k| {
            let mut m = 1.0;
            if data.script == Script::LastRespects && data.base_power > 0 {
                m *= 1.0 + 50.0 * k as f64 / f64::from(data.base_power);
            }
            if a.ability == Ability::SupremeOverlord {
                m *= [4096.0, 4506.0, 4915.0, 5325.0, 5734.0, 6144.0][k] / 4096.0;
            }
            inner(m) as f32
        }),
        // Stored Power and Power Trip: +20 power a raised stage.
        per_raise: if data.script == Script::StoredPower && data.base_power > 0 {
            (20.0 / f64::from(data.base_power) * base / (base + 2.0)) as f32
        } else {
            0.0
        },
        attack_stage: if data.effects.offense_from_target {
            poke_lockstep_api::stage_ref::of(true, (atk - 1) as u8)
        } else if atk != usual_atk {
            poke_lockstep_api::stage_ref::of(false, (atk - 1) as u8)
        } else {
            poke_lockstep_api::stage_ref::USUAL
        },
        defense_stage: if def != usual_def {
            poke_lockstep_api::stage_ref::of(true, (def - 1) as u8)
        } else {
            poke_lockstep_api::stage_ref::USUAL
        },
        stat_share: (base / (base + 2.0)) as f32,
        crit_chance: crit_chance as f32,
        ..HitEstimate::default()
    })
}

/// [`MoveTraits`] of a move from its data: the engine's script for the moves it codes by
/// hand, else the data-driven effects.
pub(crate) fn move_traits_of(data: &MoveData) -> MoveTraits {
    use poke_lockstep_api::MoveTraits as T;
    let e = &data.effects;
    let sure = |chance: Option<u8>| chance.is_none_or(|c| c >= 100);
    let on_self = matches!(
        data.target,
        MoveTarget::SelfTarget
            | MoveTarget::AllySide
            | MoveTarget::Allies
            | MoveTarget::AdjacentAllyOrSelf
    );
    let target_drops = |spe_only: bool| {
        let drops = |b: &Boosts| {
            if spe_only {
                b[4] < 0
            } else {
                b.iter().any(|&x| x < 0)
            }
        };
        (!on_self && e.boosts.as_ref().is_some_and(drops))
            || e.secondaries
                .iter()
                .any(|s| sure(s.chance) && s.boosts.as_ref().is_some_and(drops))
    };
    let raises = |b: &Boosts| b.iter().any(|&x| x > 0);
    let mut kinds = 0;
    let mut set = |bit: u16, on: bool| {
        if on {
            kinds |= bit;
        }
    };
    let script = data.script;
    set(
        T::PROTECT,
        matches!(
            script,
            Script::Protect | Script::WideGuard | Script::QuickGuard
        ),
    );
    set(T::FIRST_TURN, script == Script::FirstTurnOnly);
    set(
        T::SPEED,
        matches!(script, Script::Tailwind | Script::TrickRoom) || target_drops(true),
    );
    set(T::REDIRECT, script == Script::Redirect);
    set(T::HELPING_HAND, script == Script::HelpingHand);
    set(T::SCREEN, script == Script::Screen);
    set(
        T::FIELD,
        e.weather.is_some() || e.terrain.is_some() || script == Script::Terrain,
    );
    set(
        T::PIVOT,
        e.self_switch
            || matches!(
                script,
                Script::PartingShot
                    | Script::ChillyReception
                    | Script::ShedTail
                    | Script::BatonPass
            ),
    );
    set(
        T::HEAL,
        e.heal.is_some()
            || e.drain.is_some()
            || matches!(
                script,
                Script::Roost
                    | Script::Rest
                    | Script::StrengthSap
                    | Script::WeatherHeal
                    | Script::PainSplit
                    | Script::Wish
                    | Script::HealPulse
                    | Script::PollenPuff
                    | Script::HealingWish
                    | Script::Swallow
            ),
    );
    set(
        T::STATUS,
        data.category == Category::Status
            && (e.status.is_some() || matches!(script, Script::RandomStatus | Script::Yawn)),
    );
    set(
        T::BOOST,
        e.self_boost.as_ref().is_some_and(raises)
            || e.self_boosts
                .as_ref()
                .is_some_and(|(c, b)| sure(*c) && raises(b))
            || (on_self && e.boosts.as_ref().is_some_and(raises))
            || e.secondaries
                .iter()
                .any(|s| sure(s.chance) && s.self_boosts.as_ref().is_some_and(raises))
            || matches!(
                script,
                Script::BellyDrum
                    | Script::ClangorousSoul
                    | Script::NoRetreat
                    | Script::Growth
                    | Script::Curse
                    | Script::Acupressure
                    | Script::Stockpile
            ),
    );
    set(
        T::DROP,
        target_drops(false) || script == Script::PartingShot,
    );
    set(
        T::DISRUPT,
        matches!(
            script,
            Script::Taunt
                | Script::Encore
                | Script::Disable
                | Script::Torment
                | Script::Imprison
                | Script::ThroatChop
        ) || (data.category == Category::Status
            && e.volatile_status.as_deref() == Some("confusion")),
    );
    set(
        T::ORDER,
        matches!(
            script,
            Script::AfterYou | Script::Quash | Script::Instruct | Script::AllySwitch
        ),
    );
    set(T::FORCE, e.force_switch);
    MoveTraits {
        category: match data.category {
            Category::Physical => 0,
            Category::Special => 1,
            Category::Status => 2,
        },
        base_power: data.base_power,
        accuracy: data.accuracy,
        priority: data.priority,
        spread: matches!(
            data.target,
            MoveTarget::AllAdjacent | MoveTarget::AllAdjacentFoes
        ),
        untargeted: on_self
            || matches!(
                data.target,
                MoveTarget::FoeSide | MoveTarget::All | MoveTarget::AllyTeam
            ),
        kinds,
        wide_guard: script == Script::WideGuard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::teams::{TeamSplit, sample_teams};
    use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode};

    #[test]
    fn move_traits_name_what_moves_do() {
        use poke_lockstep_api::MoveTraits as T;
        let dex = Dex::get();
        let traits = |name: &str| move_traits_of(dex.move_data(dex.move_id(name).expect(name)));
        for (name, kinds) in [
            ("Protect", T::PROTECT),
            ("Wide Guard", T::PROTECT),
            ("Fake Out", T::FIRST_TURN),
            ("Tailwind", T::SPEED),
            ("Trick Room", T::SPEED),
            ("Icy Wind", T::SPEED | T::DROP),
            ("Follow Me", T::REDIRECT),
            ("Helping Hand", T::HELPING_HAND),
            ("Reflect", T::SCREEN),
            ("Rain Dance", T::FIELD),
            ("U-turn", T::PIVOT),
            ("Parting Shot", T::PIVOT | T::DROP),
            ("Drain Punch", T::HEAL),
            ("Will-O-Wisp", T::STATUS),
            ("Thunder Wave", T::STATUS),
            ("Swords Dance", T::BOOST),
            ("Snarl", T::DROP),
            ("Taunt", T::DISRUPT),
            ("Roar", T::FORCE),
            ("Earthquake", 0),
            ("Flamethrower", 0),
        ] {
            assert_eq!(
                traits(name).kinds,
                kinds,
                "{name}: {:#b}",
                traits(name).kinds
            );
        }
        let eq = traits("Earthquake");
        assert!(eq.spread && !eq.untargeted && eq.category == 0 && eq.base_power == 100);
        assert!(traits("Tailwind").untargeted && traits("Protect").priority == 4);
        assert_eq!(traits("Flamethrower").category, 1);
        assert_eq!(traits("Thunder Wave").category, 2);
    }

    /// Moves whose damage depends on what happened before (Counter and the like) or that the
    /// estimate gives a nominal value (Super Fang at full HP is exact, but not by the formula).
    fn comparable(data: &MoveData) -> bool {
        data.category != Category::Status
            && data.effects.multihit.is_none()
            && data.effects.fixed_damage.is_none()
            && data.effects.ohko.is_none()
            && data.script != Script::TwoTurn
            && !data.flags.has("recharge")
            && !matches!(
                data.script,
                Script::SuperFang
                    | Script::Endeavor
                    | Script::FinalGambit
                    | Script::Counter
                    | Script::MetalBurst
            )
    }

    /// The engine's own mean damage (getDamage, critical hits included) of one hit, over
    /// `draws` reseeds, as a fraction of the target's max HP.
    fn engine_mean(
        battle: &Battle,
        user: (usize, u8),
        data: &MoveData,
        target: (usize, u8),
    ) -> f64 {
        let draws: u32 = 64;
        let mut total = 0.0;
        for seed in 0..u64::from(draws) {
            let mut copy = *battle;
            copy.rng = crate::rng::Rng::new(ChanceMode::Seeded { seed });
            let used = MoveUse {
                side: user.0,
                user: user.1,
                data,
                move_type: copy.move_type(user.0, user.1, data, false),
                spread: matches!(
                    data.target,
                    MoveTarget::AllAdjacentFoes | MoveTarget::AllAdjacent
                ) || data.script == Script::ExpandingForce
                    && copy.field.terrain == Terrain::Psychic
                    && copy.grounded(user.0, user.1),
                after_round: false,
                physical: data.category == Category::Physical,
                beat_up: [0; MAX_TEAM],
                parental_bond: false,
            };
            total += f64::from(copy.get_damage(used, target, 1));
        }
        total / f64::from(draws) / f64::from(battle.mon(target.0, target.1).max_hp())
    }

    /// The engine's own immunities as the hit path checks them: the target's ability's
    /// onTryHit (Levitate is in the type step), then type immunity (Scrappy's exception; Ground
    /// by groundedness).
    fn engine_immune(
        battle: &Battle,
        user: (usize, u8),
        data: &MoveData,
        target: (usize, u8),
    ) -> bool {
        let mut copy = *battle;
        let move_type = copy.move_type(user.0, user.1, data, false);
        let scrappy = copy.has_ability(user.0, user.1, Ability::Scrappy)
            && matches!(move_type, Some(Type::Normal | Type::Fighting));
        copy.ability_try_hit(user.0, data, move_type, target)
            || !scrappy
                && move_type.is_some_and(|t| {
                    if t == Type::Ground {
                        !copy.grounded(target.0, target.1)
                    } else {
                        Dex::get()
                            .type_chart
                            .immune(t, &copy.types(target.0, target.1))
                    }
                })
    }

    /// Reg M-D's Choice Band, Choice Specs and Assault Vest, against the engine: sample
    /// teams with every attacker holding a Choice item (Band and Specs in turn) and every
    /// defender an Assault Vest, the leads' comparable moves on a clear field.
    #[test]
    fn choice_items_and_assault_vest_follow_the_engine() {
        let teams = sample_teams(TeamSplit::All);
        let mut errors: Vec<(f64, String)> = Vec::new();
        for (k, team) in teams.iter().enumerate().take(24) {
            let other = &teams[(k + 1) % teams.len()];
            let mut sets = [team.sets.clone(), other.sets.clone()];
            for (i, set) in sets[0].iter_mut().enumerate() {
                set.item = Some(
                    if i % 2 == 0 {
                        "Choice Band"
                    } else {
                        "Choice Specs"
                    }
                    .into(),
                );
            }
            for set in sets[1].iter_mut() {
                set.item = Some("Assault Vest".into());
            }
            let setup = BattleSetup {
                format: crate::FORMAT.into(),
                chance: ChanceMode::Seeded { seed: k as u64 },
                teams: sets,
            };
            let mut battle = Battle::new(&setup).unwrap();
            let preview = Choice::team(&[0, 1, 2, 3]);
            battle.apply([Some(&preview), Some(&preview)]).unwrap();
            for side in &mut battle.sides {
                for slot in &mut side.slots {
                    slot.boosts = [0; 7];
                }
            }
            battle.field.weather = Weather::None;
            battle.field.terrain = Terrain::None;
            for slot in 0..2 {
                let user = battle.active(0, slot);
                for foe_slot in 0..2 {
                    let target = (1, battle.active(1, foe_slot));
                    let (a, d) = battle
                        .combatants((0, user, false), (target.0, target.1, false))
                        .unwrap();
                    for &id in a.sheet.moves.iter().flatten() {
                        let data = Dex::get().move_data(id);
                        if !comparable(data) || engine_immune(&battle, (0, user), data, target) {
                            continue;
                        }
                        let truth = engine_mean(&battle, (0, user), data, target);
                        let Some(hit) = estimate_hit(data, &a, &d, true, false) else {
                            continue;
                        };
                        let full = if hit.halved_at_full { 0.5 } else { 1.0 };
                        let name =
                            format!("{} {} -> {}", a.species.name, data.name, d.species.name);
                        errors.push((f64::from(hit.fraction) * full / truth.max(1e-9) - 1.0, name));
                    }
                }
            }
        }
        errors.sort_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
        let n = errors.len();
        let quantile = |q: f64| errors[((n - 1) as f64 * q) as usize].0.abs();
        let report = format!(
            "{n} moves; |relative error| median {:.3}, 90th percentile {:.3}; worst: {:?}",
            quantile(0.5),
            quantile(0.9),
            &errors[n.saturating_sub(5)..]
        );
        println!("{report}");
        assert!(n > 100, "{report}");
        // Without the items in the estimate the median is about a third off (1.5 either way).
        assert!(quantile(0.5) < 0.02, "{report}");
        assert!(quantile(0.9) < 0.05, "{report}");
    }

    /// The rules `stage_before`, `stage_after` and the charge stand for, played out by the
    /// engine: the stage a move's user is left at, and whether a two-turn move hits on the turn
    /// it is chosen.
    #[test]
    fn later_fields_say_what_the_engine_does() {
        let mine = crate::teams::read_team(
            "Archaludon\nAbility: Stamina\n- Electro Shot\n- Draco Meteor\n- Solar Beam\n- Superpower\n\n\
             Gardevoir\nAbility: Trace\n- Swords Dance",
        )
        .unwrap();
        let theirs = crate::teams::read_team(
            "Incineroar\nAbility: Blaze\n- Swords Dance\n\n\
             Gardevoir\nAbility: Trace\n- Swords Dance",
        )
        .unwrap();
        let battle = {
            let mut battle = Battle::new(&BattleSetup {
                format: crate::FORMAT.into(),
                chance: ChanceMode::Seeded { seed: 3 },
                teams: [mine, theirs],
            })
            .unwrap();
            let preview = Choice::team(&[0, 1]);
            battle.apply([Some(&preview), Some(&preview)]).unwrap();
            battle
        };
        let (a, d) = battle.combatants((0, 0, false), (1, 0, false)).unwrap();
        let hit = |index: usize| {
            let data = Dex::get().move_data(a.sheet.moves[index].unwrap());
            estimate_hit(data, &a, &d, true, true).unwrap()
        };
        // Archaludon uses the move at the foes' Incineroar `uses` turns running (everyone else
        // uses Swords Dance): its stage in the move's attacking stat, and whether Incineroar
        // had lost HP when the first turn ended.
        let play = |index: u8, weather: Weather, uses: usize| {
            let mut battle = battle;
            let using = |index, target| poke_lockstep_api::SlotAction::Move {
                index,
                target,
                gimmick: poke_lockstep_api::choice::Gimmick::None,
            };
            let mine = Choice::Slots([using(index, 1), using(0, 0)]);
            let theirs = Choice::Slots([using(0, 0), using(0, 0)]);
            let mut hurt = false;
            for turn in 0..uses {
                battle.field.weather = weather;
                battle.field.weather_turns = 5;
                battle.apply([Some(&mine), Some(&theirs)]).unwrap();
                if turn == 0 {
                    let incineroar = battle.mon(1, 0);
                    hurt = incineroar.hp < incineroar.max_hp();
                }
            }
            let physical = Dex::get()
                .move_data(a.sheet.moves[usize::from(index)].unwrap())
                .category
                == Category::Physical;
            let stage = battle.sides[0].slots[0].boosts[if physical { 0 } else { 2 }];
            (stage, hurt)
        };
        // Electro Shot: +1 as it charges, and again the next time; at once in rain only.
        assert_eq!((hit(0).stage_before, hit(0).stage_after), (1, 1));
        assert_eq!(hit(0).weather, [1.0, 2.0, 1.0, 1.0, 1.0]);
        assert_eq!(play(0, Weather::Rain, 1), (1, true));
        assert_eq!(play(0, Weather::Rain, 2), (2, true));
        assert_eq!(play(0, Weather::None, 1), (1, false));
        assert_eq!(play(0, Weather::Sun, 1), (1, false));
        // Draco Meteor: -2 a use.
        assert_eq!((hit(1).stage_before, hit(1).stage_after), (0, -2));
        assert_eq!(play(1, Weather::None, 1), (-2, true));
        assert_eq!(play(1, Weather::None, 2), (-4, true));
        // Solar Beam: at once in sun only; no stages.
        assert_eq!((hit(2).stage_before, hit(2).stage_after), (0, 0));
        assert_eq!(hit(2).weather, [1.0, 0.5, 2.0, 0.5, 0.5]);
        assert_eq!(play(2, Weather::Sun, 1), (0, true));
        assert_eq!(play(2, Weather::None, 1), (0, false));
        assert_eq!(play(2, Weather::Rain, 1), (0, false));
        // Superpower: -1 Attack a use (and Defense, which the hit does not use).
        assert_eq!((hit(3).stage_before, hit(3).stage_after), (0, -1));
        assert_eq!(play(3, Weather::None, 2), (-2, true));
    }

    #[test]
    fn details_follow_locks_perish_song_and_status() {
        // The per-slot state a learned evaluation reads. (The engine checks no learnsets.)
        let team = crate::teams::read_team(
            "Incineroar @ Choice Scarf\nAbility: Intimidate\n- Flare Blitz\n- Perish Song\n\n\
             Garchomp\nAbility: Rough Skin\n- Earthquake\n- Protect\n\n\
             Sylveon\nAbility: Pixilate\n- Hyper Voice\n\n\
             Gyarados\nAbility: Moxie\n- Waterfall",
        )
        .unwrap();
        let mut battle = Battle::new(&BattleSetup {
            format: crate::FORMAT.into(),
            chance: ChanceMode::Seeded { seed: 3 },
            teams: [team.clone(), team],
        })
        .unwrap();
        let preview = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        let [incineroar, garchomp] = battle.details(0).map(Option::unwrap);
        assert_eq!(incineroar.locked, None);
        assert_eq!(
            (incineroar.perish, garchomp.perish, incineroar.status),
            (0, 0, 0)
        );
        assert!(!incineroar.trapped && !incineroar.charging && !incineroar.can_mega);
        let using = |index| poke_lockstep_api::SlotAction::Move {
            index,
            target: 0,
            gimmick: poke_lockstep_api::choice::Gimmick::None,
        };
        // Both Incineroars sing Perish Song (Choice Scarf locks them into it); the Garchomps
        // protect.
        let sing = Choice::Slots([using(1), using(1)]);
        battle.apply([Some(&sing), Some(&sing)]).unwrap();
        for side in 0..2 {
            let [incineroar, garchomp] = battle.details(side).map(Option::unwrap);
            assert_eq!(incineroar.locked, Some(1), "{incineroar:?}");
            assert_eq!(garchomp.locked, None);
            assert!(incineroar.perish > 0 && garchomp.perish > 0, "{garchomp:?}");
            assert!(incineroar.perish <= 4);
        }
    }

    #[test]
    fn details_follow_protect_fake_out_and_substitute() {
        let team = crate::teams::read_team(
            "Incineroar @ Sitrus Berry\nAbility: Intimidate\n- Fake Out\n- Protect\n- Substitute\n\n\
             Garchomp\nAbility: Rough Skin\n- Earthquake\n- Protect\n\n\
             Sylveon\nAbility: Pixilate\n- Hyper Voice\n\n\
             Gyarados\nAbility: Moxie\n- Waterfall",
        )
        .unwrap();
        let mut battle = Battle::new(&BattleSetup {
            format: crate::FORMAT.into(),
            chance: ChanceMode::Seeded { seed: 3 },
            teams: [team.clone(), team],
        })
        .unwrap();
        let preview = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        let [incineroar, garchomp] = battle.details(0).map(Option::unwrap);
        assert!(incineroar.fake_out && !incineroar.protected && !incineroar.substitute);
        assert!(!incineroar.no_item && !garchomp.fake_out && garchomp.no_item);
        // The Incineroars protect while the Garchomps attack (a Protect fails for the last
        // Pokémon to act).
        let using = |index| poke_lockstep_api::SlotAction::Move {
            index,
            target: 0,
            gimmick: poke_lockstep_api::choice::Gimmick::None,
        };
        let protect = Choice::Slots([using(1), using(0)]);
        battle.apply([Some(&protect), Some(&protect)]).unwrap();
        let [incineroar, _] = battle.details(0).map(Option::unwrap);
        assert!(
            incineroar.protected && !incineroar.fake_out,
            "{incineroar:?}"
        );
        // Then Incineroar uses Substitute (Garchomp protects).
        let next = Choice::Slots([using(2), using(1)]);
        battle.apply([Some(&next), Some(&next)]).unwrap();
        let [incineroar, _] = battle.details(0).map(Option::unwrap);
        assert!(
            incineroar.substitute && !incineroar.protected,
            "{incineroar:?}"
        );
    }

    #[test]
    fn move_estimates_agree_with_the_best_hits() {
        // Each pair's best physical and special hit is one of its moves' estimates (its state
        // multipliers aside: those are the category's best in each state).
        let plain = |h: HitEstimate| HitEstimate {
            by_status: [1.0; poke_lockstep_api::status::KINDS],
            target_statused: 1.0,
            pinch: 1.0,
            hp_floor: 0.0,
            ..h
        };
        let team = crate::teams::read_team(
            "Florges\nAbility: Flower Veil\n- Moonblast\n- Pollen Puff\n- Helping Hand\n\n\
             Houndoom\nAbility: Flash Fire\n- Beat Up\n- Flamethrower\n- Crunch\n- Protect\n\n\
             Garchomp\nAbility: Rough Skin\n- Earthquake\n- Dragon Claw\n- Rock Slide",
        )
        .unwrap();
        let battle = Battle::new(&BattleSetup {
            format: crate::FORMAT.into(),
            chance: ChanceMode::Seeded { seed: 3 },
            teams: [team.clone(), team],
        })
        .unwrap();
        for a in 0..3 {
            for d in 0..3 {
                let best = battle
                    .estimate_damage((0, a, false), (1, d, false))
                    .unwrap();
                let hits: Vec<HitEstimate> = (0..4)
                    .filter_map(|i| battle.estimate_move((0, a, false), i, (1, d, false)))
                    .map(plain)
                    .collect();
                for want in [best.physical, best.special].map(plain) {
                    assert!(
                        want.fraction == 0.0 || hits.contains(&want),
                        "{a} into {d}: {want:?} not among {hits:?}"
                    );
                }
            }
        }
        // Status moves have none; nor has an empty move slot.
        assert_eq!(battle.estimate_move((0, 0, false), 2, (1, 0, false)), None);
        assert_eq!(battle.estimate_move((0, 0, false), 3, (1, 0, false)), None);
    }

    #[test]
    fn move_fails_tells_always_from_maybe() {
        // A move that always fails against one that only might.
        use poke_lockstep_api::Fails::{Always, Maybe, Never};
        let battle_with = |foe: &str| {
            let mine = crate::teams::read_team(
                "Gardevoir\nAbility: Trace\n- Tailwind\n- Sunny Day\n- Thunder Wave\n- Will-O-Wisp\n\n\
                 Gardevoir\nAbility: Trace\n- Sleep Powder\n- Reflect\n- Rain Dance\n- Protect",
            )
            .unwrap();
            let theirs = crate::teams::read_team(foe).unwrap();
            let mut battle = Battle::new(&BattleSetup {
                format: crate::FORMAT.into(),
                chance: ChanceMode::Seeded { seed: 3 },
                teams: [mine, theirs],
            })
            .unwrap();
            let preview = Choice::team(&[0, 1]);
            battle.apply([Some(&preview), Some(&preview)]).unwrap();
            battle
        };
        let foes = "Garchomp\nAbility: Rough Skin\n- Earthquake\n\n\
                    Rillaboom\nAbility: Grassy Surge\n- Wood Hammer";
        let mut battle = battle_with(foes);
        let fails = |b: &Battle, slot, index, target| b.fails_now(0, slot, index, target);
        // Nothing up yet; Grassy Surge set grassy terrain.
        assert_eq!(fails(&battle, 0, 0, 0), Some(Never));
        assert_eq!(fails(&battle, 0, 1, 0), Some(Never));
        // Thunder Wave: Garchomp is Ground (immune to the move), Rillaboom is not;
        // other way round (Grass types ignore powder).
        assert_eq!(fails(&battle, 0, 2, 1), Some(Maybe));
        assert_eq!(fails(&battle, 0, 2, 2), Some(Never));
        assert_eq!(fails(&battle, 1, 0, 1), Some(Never));
        assert_eq!(fails(&battle, 1, 0, 2), Some(Maybe));
        // Tailwind up: always; sun up: Sunny Day maybe, Rain Dance still works; Reflect up.
        battle.sides[0].tailwind = 3;
        battle.field.weather = Weather::Sun;
        battle.sides[0].reflect = 4;
        assert_eq!(fails(&battle, 0, 0, 0), Some(Always));
        assert_eq!(fails(&battle, 0, 1, 0), Some(Maybe));
        assert_eq!(fails(&battle, 1, 2, 0), Some(Never));
        assert_eq!(fails(&battle, 1, 1, 0), Some(Maybe));
        // A burned foe cannot be burned again; a move slot past the moves says nothing.
        let q = battle.sides[1].active[0].unwrap();
        battle.mon_mut(1, q).status = Status::Burn;
        assert_eq!(fails(&battle, 0, 3, 1), Some(Maybe));
        assert_eq!(fails(&battle, 1, 3, 1), Some(Never));
        // A foe that knows Court Change can swap the Tailwind away first.
        let mut court = battle_with(
            "Garchomp\nAbility: Rough Skin\n- Court Change\n\n\
             Rillaboom\nAbility: Grassy Surge\n- Wood Hammer",
        );
        court.sides[0].tailwind = 3;
        assert_eq!(fails(&court, 0, 0, 0), Some(Maybe));
    }

    #[test]
    fn spoils_ally_marks_status_an_ally_gains_nothing_from() {
        // Gardevoir's status moves beside a Guts ally and a plain one.
        let battle_with = |ally: &str| {
            let team = crate::teams::read_team(&format!(
                "Gardevoir\nAbility: Trace\n- Will-O-Wisp\n- Thunder Wave\n- Hypnosis\n- Psychic\n\n{ally}"
            ))
            .unwrap();
            let mut battle = Battle::new(&BattleSetup {
                format: crate::FORMAT.into(),
                chance: ChanceMode::Seeded { seed: 3 },
                teams: [team.clone(), team],
            })
            .unwrap();
            let preview = Choice::team(&[0, 1]);
            battle.apply([Some(&preview), Some(&preview)]).unwrap();
            battle
        };
        let guts = battle_with("Heracross\nAbility: Guts\n- Close Combat\n- Protect");
        let spoils = |b: &Battle, index| b.only_spoils_ally(0, 0, index);
        // Burn and paralysis help Guts; sleep never helps; Psychic is not a status move.
        assert_eq!(
            [0, 1, 2, 3].map(|i| spoils(&guts, i)),
            [Some(false), Some(false), Some(true), Some(false)]
        );
        let plain = battle_with("Garchomp\nAbility: Rough Skin\n- Earthquake\n- Protect");
        assert_eq!(
            [0, 1, 2, 3].map(|i| spoils(&plain, i)),
            [Some(true), Some(true), Some(true), Some(false)]
        );
        // The ally's own moves: none inflict status.
        assert_eq!(plain.only_spoils_ally(0, 1, 0), Some(false));
    }

    /// U-turn and Parting Shot switch their user out; Moonblast and Protect do not.
    #[test]
    fn self_switches_marks_pivot_moves() {
        let team = crate::teams::read_team(
            "Rillaboom\nAbility: Grassy Surge\n- U-turn\n- Protect\n\n\
             Incineroar\nAbility: Intimidate\n- Parting Shot\n- Flare Blitz",
        )
        .unwrap();
        let mut battle = Battle::new(&BattleSetup {
            format: crate::FORMAT.into(),
            chance: ChanceMode::Seeded { seed: 3 },
            teams: [team.clone(), team],
        })
        .unwrap();
        let preview = Choice::team(&[0, 1]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        assert_eq!(
            [0, 1, 2].map(|i| battle.self_switches(0, 0, i)),
            [Some(true), Some(false), None]
        );
        assert_eq!(
            [0, 1].map(|i| battle.self_switches(1, 1, i)),
            [Some(true), Some(false)]
        );
    }

    #[test]
    fn harms_ally_marks_damaging_moves_but_pollen_puff_and_beat_up() {
        let team = crate::teams::read_team(
            "Florges\nAbility: Flower Veil\n- Moonblast\n- Pollen Puff\n- Helping Hand\n\n\
             Houndoom\nAbility: Flash Fire\n- Beat Up\n- Flamethrower\n- Protect",
        )
        .unwrap();
        let mut battle = Battle::new(&BattleSetup {
            format: crate::FORMAT.into(),
            chance: ChanceMode::Seeded { seed: 3 },
            teams: [team.clone(), team],
        })
        .unwrap();
        let preview = Choice::team(&[0, 1]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        let harms = |slot, index| battle.only_harms_ally(0, slot, index);
        assert_eq!(
            [0, 1, 2, 3].map(|i| harms(0, i)),
            [Some(true), Some(false), Some(false), None]
        );
        assert_eq!(
            [0, 1, 2].map(|i| harms(1, i)),
            [Some(false), Some(true), Some(false)]
        );
    }
}

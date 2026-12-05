//! The Residual event at the end of each turn.

use super::hp::DamageEffect;
use super::*;
use crate::battle::{Bide, Charging, Lingering, Rampage, Repeats, Traps};

impl Battle {
    /// `fieldEvent('Residual')` for the effects implemented so far (each handler's order is noted
    /// where it is collected), sorted by order, speed and sub-order with ties shuffled. Faints are
    /// processed after each handler that runs. Returns true if the battle ended.
    pub(super) fn residual(&mut self) -> bool {
        self.update_speed();
        let mut handlers = Handlers::new();
        // Field and side conditions have no speed. Weather: order 1, sub-order 5; Trick Room:
        // order 27, sub-order 1; Tailwind: order 26, sub-order 5.
        // Terrain: order 27, sub-order 7; Grassy Terrain's healing: order 5, sub-order 2, at each
        // active Pokémon's speed (fainted ones included; their handlers are skipped).
        if self.field.terrain != Terrain::None {
            handlers.push(Handler {
                order: 27,
                priority: 0,
                speed: 0,
                sub_order: 7,
                effect: Residual {
                    side: 0,
                    pokemon: 0,
                    effect: ResidualEffect::Terrain(self.field.terrain, self.field.terrain_turns),
                },
            });
        }
        if self.field.terrain == Terrain::Grassy {
            for side in 0..2 {
                for slot in 0..self.active_per_side() {
                    let pokemon = self.active(side, slot);
                    handlers.push(Handler {
                        order: 5,
                        priority: 0,
                        speed: self.st(side, pokemon).speed,
                        sub_order: 2,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::GrassyHeal,
                        },
                    });
                }
            }
        }
        if self.field.weather != Weather::None {
            handlers.push(Handler {
                order: 1,
                priority: 0,
                speed: 0,
                sub_order: 5,
                effect: Residual {
                    side: 0,
                    pokemon: 0,
                    effect: ResidualEffect::Weather,
                },
            });
        }
        // Fairy Lock and Echoed Voice: no order. Echoed Voice's state never gets a target (no
        // runEvent has a handler of its), so it sorts with a volatile's sub-order of 2; Fairy
        // Lock's gets one at the end of the turn it starts (its TrapPokemon handler), so it sorts
        // at 2 in that turn's residual (duration 2) and at a field condition's 5 after. Tied, they
        // go in the order they were added to the field.
        let mut pseudo = [
            (
                self.field.fairy_lock > 0,
                if self.field.fairy_lock == 2 { 2 } else { 5 },
                ResidualEffect::FairyLock,
            ),
            (self.field.echoed_voice > 0, 2, ResidualEffect::EchoedVoice),
        ];
        if self.field.echoed_voice_first {
            pseudo.swap(0, 1);
        }
        // Ion Deluge (no order either), added this turn: after the others.
        let ion_deluge = (
            self.field.ion_deluge > 0,
            if self.field.ion_deluge_ran { 5 } else { 2 },
            ResidualEffect::IonDeluge,
        );
        let pseudo = [pseudo[0], pseudo[1], ion_deluge];
        for (present, sub_order, effect) in pseudo {
            if present {
                handlers.push(Handler {
                    order: NO_ORDER,
                    priority: 0,
                    speed: 0,
                    sub_order,
                    effect: Residual {
                        side: 0,
                        pokemon: 0,
                        effect,
                    },
                });
            }
        }
        // The rooms, Gravity and the sports: order 27, sub-orders 1, 2, 5, 6, 4 and 3.
        for (turns, sub_order, effect) in [
            (self.field.trick_room, 1, ResidualEffect::TrickRoom),
            (self.field.gravity, 2, ResidualEffect::Gravity),
            (self.field.mud_sport, 4, ResidualEffect::MudSport),
            (self.field.water_sport, 3, ResidualEffect::WaterSport),
            (self.field.wonder_room, 5, ResidualEffect::WonderRoom),
            (self.field.magic_room, 6, ResidualEffect::MagicRoom),
        ] {
            if turns > 0 {
                handlers.push(Handler {
                    order: 27,
                    priority: 0,
                    speed: 0,
                    sub_order,
                    effect: Residual {
                        side: 0,
                        pokemon: 0,
                        effect,
                    },
                });
            }
        }
        for side in 0..2 {
            // Screens, Safeguard and Mist: order 26, sub-orders 1, 2, 10, 3 and 4.
            for (turns, sub_order, effect) in [
                (self.sides[side].reflect, 1, ResidualEffect::Reflect),
                (
                    self.sides[side].light_screen,
                    2,
                    ResidualEffect::LightScreen,
                ),
                (self.sides[side].aurora_veil, 10, ResidualEffect::AuroraVeil),
                (self.sides[side].safeguard, 3, ResidualEffect::Safeguard),
                (self.sides[side].mist, 4, ResidualEffect::Mist),
                (self.sides[side].lucky_chant, 6, ResidualEffect::LuckyChant),
                // The pledges' side conditions: 7, 8 and 9.
                (
                    self.sides[side].water_pledge,
                    7,
                    ResidualEffect::WaterPledge,
                ),
                (self.sides[side].fire_pledge, 8, ResidualEffect::FirePledge),
                (
                    self.sides[side].grass_pledge,
                    9,
                    ResidualEffect::GrassPledge,
                ),
            ] {
                if turns > 0 {
                    handlers.push(Handler {
                        order: 26,
                        priority: 0,
                        speed: 0,
                        sub_order,
                        effect: Residual {
                            side,
                            pokemon: 0,
                            effect,
                        },
                    });
                }
            }
            if self.sides[side].tailwind > 0 {
                handlers.push(Handler {
                    order: 26,
                    priority: 0,
                    speed: 0,
                    sub_order: 5,
                    effect: Residual {
                        side,
                        pokemon: 0,
                        effect: ResidualEffect::Tailwind,
                    },
                });
            }
            // Wide Guard and Quick Guard have no residual handler or speed, but their duration
            // of 1 runs out here, unordered, with a side condition's sub-order of 4.
            for (present, effect) in [
                (self.sides[side].wide_guard, ResidualEffect::WideGuard),
                (self.sides[side].quick_guard, ResidualEffect::QuickGuard),
                (self.sides[side].crafty_shield, ResidualEffect::CraftyShield),
                (self.sides[side].mat_block, ResidualEffect::MatBlock),
            ] {
                if present {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: 0,
                        speed: 0,
                        sub_order: 4,
                        effect: Residual {
                            side,
                            pokemon: 0,
                            effect,
                        },
                    });
                }
            }
        }
        // The G-Max side conditions' durations (onSideResidualOrder 26, sub-order 11).
        for side in 0..2 {
            for kind in 0..4 {
                if self.sides[side].gmax_side[kind] > 0 {
                    handlers.push(Handler {
                        order: 26,
                        priority: 0,
                        speed: 0,
                        sub_order: 11,
                        effect: Residual {
                            side,
                            pokemon: 0,
                            effect: ResidualEffect::GmaxSide(kind as u8),
                        },
                    });
                }
            }
        }
        // The sea of fire's onResidual: order 5, sub-order 1, for each active Pokémon on its side
        // at its speed (fainted ones gathered, then skipped); the G-Max side conditions' the same.
        for side in 0..2 {
            if self.sides[side].fire_pledge == 0 {
                continue;
            }
            for slot in 0..self.active_per_side() {
                let pokemon = self.active(side, slot);
                handlers.push(Handler {
                    order: 5,
                    priority: 0,
                    speed: self.st(side, pokemon).speed,
                    sub_order: 1,
                    effect: Residual {
                        side,
                        pokemon,
                        effect: ResidualEffect::SeaOfFire,
                    },
                });
            }
        }
        for side in 0..2 {
            for kind in 0..4 {
                if self.sides[side].gmax_side[kind] == 0 {
                    continue;
                }
                for slot in 0..self.active_per_side() {
                    let pokemon = self.active(side, slot);
                    handlers.push(Handler {
                        order: 5,
                        priority: 0,
                        speed: self.st(side, pokemon).speed,
                        sub_order: 1,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::GmaxDamage(kind as u8),
                        },
                    });
                }
            }
        }
        // Slot conditions (sub-order 3), held by whoever is in the position, fainted or not:
        // Wish at order 4, Revival Blessing's duration unordered.
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let pokemon = self.active(side, slot);
                let speed = self.st(side, pokemon).speed;
                let c = self.sides[side].slot_conditions[slot];
                for (present, order, effect) in [
                    (c.wish_max_hp > 0, 4, ResidualEffect::Wish),
                    (c.future_source != 0, 3, ResidualEffect::FutureSight),
                    (
                        c.revival_blessing,
                        NO_ORDER,
                        ResidualEffect::RevivalBlessing,
                    ),
                    (
                        c.healing_wish && c.healing_wish_turns > 0,
                        NO_ORDER,
                        ResidualEffect::HealingWishTurns,
                    ),
                    (
                        c.lunar_dance && c.lunar_dance_turns > 0,
                        NO_ORDER,
                        ResidualEffect::LunarDanceTurns,
                    ),
                ] {
                    if present {
                        handlers.push(Handler {
                            order,
                            priority: 0,
                            speed,
                            sub_order: 3,
                            effect: Residual {
                                side,
                                pokemon,
                                effect,
                            },
                        });
                    }
                }
                // Gen 3's Follow Me's duration, sorted as a volatile's (sub-order 2) once its
                // handler has run (see SlotConditions::follow_me_ran).
                if c.follow_me {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: 0,
                        speed,
                        sub_order: if c.follow_me_ran { 2 } else { 3 },
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::FollowMeSlot,
                        },
                    });
                }
            }
        }
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let pokemon = self.active(side, slot);
                let mon = self.mon(side, pokemon);
                let state = self.st(side, pokemon);
                let speed = state.speed;
                let order = match mon.status {
                    // Gen 2's freeze thaws 25 times in 256 (order 7, remapped below).
                    Status::Freeze if self.rules.generation == 2 => Some(7),
                    // (Gens 1-2's burn and poison hurt after the Pokémon's own move instead:
                    // gen1_after_move_self, gen2_after_move_self.)
                    _ if self.rules.generation <= 2 => None,
                    Status::Burn => Some(10),
                    Status::Poison | Status::Toxic => Some(9),
                    _ => None,
                };
                if let Some(order) = order {
                    handlers.push(Handler {
                        order,
                        priority: 0,
                        speed,
                        sub_order: 0,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Status(mon.status),
                        },
                    });
                }
                // The volatiles' handlers, put in the order the volatiles were added below.
                let first_volatile = handlers.len();
                let locks = state.volatiles.locks;
                // LOCK_IDS's order.
                for (id, (duration, order)) in [
                    (locks.taunt(), 15),
                    (locks.encore(), 16),
                    // (Gen 1's Disable counts its `time` before moves instead.)
                    (
                        if self.rules.generation == 1 {
                            0
                        } else {
                            locks.disable()
                        },
                        17,
                    ),
                    (locks.heal_block(), 20),
                    (locks.throat_chop(), 22),
                ]
                .into_iter()
                .enumerate()
                {
                    if duration > 0 {
                        handlers.push(Handler {
                            order,
                            priority: 0,
                            speed,
                            sub_order: 2,
                            effect: Residual {
                                side,
                                pokemon,
                                effect: ResidualEffect::Lock(id as u8),
                            },
                        });
                    }
                }
                let v = &state.volatiles;
                // Most Pokémon have none of the volatiles below: a group whose bits are all clear
                // has none present.
                let g = v.lingering;
                let lingering = g != Lingering::default()
                    || v.traps != Traps::default()
                    || v.gen1_lock != 0
                    || v.gen1_fake != 0
                    || v.charging != Charging::default()
                    || v.bide != Bide::default()
                    || v.rampage != Rampage::default()
                    || v.assorted.magnet_rise() > 0
                    || v.assorted.lock_on().0 > 0
                    || v.laser_focus > 0
                    || v.assorted.electrify()
                    || v.repeats != Repeats::default()
                    || v.nightmare
                    || v.embargo > 0
                    || v.telekinesis > 0;
                // In this order, each pushed if present (no table built when none can be).
                let mut push = |present: bool, order: u8, effect: ResidualEffect| {
                    if present {
                        handlers.push(Handler {
                            order,
                            priority: 0,
                            speed,
                            sub_order: 2,
                            effect: Residual {
                                side,
                                pokemon,
                                effect,
                            },
                        });
                    }
                };
                if lingering {
                    push(g.aqua_ring(), 6, ResidualEffect::AquaRing);
                    push(g.ingrain(), 7, ResidualEffect::Ingrain);
                    // (Gen 1's Leech Seed drains after the Pokémon's own move instead.)
                    // (Gens 1-2's Leech Seed, and gen 2's Curse and Nightmare, hurt after the
                    // Pokémon's own move instead.)
                    let gen2 = self.rules.generation == 2;
                    push(
                        g.leech_seed() != 0 && self.rules.generation > 2,
                        8,
                        ResidualEffect::LeechSeed,
                    );
                    push(g.curse() && !gen2, 12, ResidualEffect::Curse);
                    push(g.salt_cure(), 13, ResidualEffect::SaltCure);
                    push(g.syrup_bomb() > 0, 14, ResidualEffect::SyrupBomb);
                    push(g.yawn() > 0, 23, ResidualEffect::Yawn);
                    push(g.perish_song() > 0, 24, ResidualEffect::PerishSong);
                    // (Gen 1's partiallytrapped has no order: data/mods/gen1/conditions.ts.)
                    let gen1 = self.rules.generation == 1;
                    push(
                        v.traps.bind() > 0,
                        if gen1 { NO_ORDER } else { 13 },
                        ResidualEffect::Bind,
                    );
                    push(v.gen1_lock != 0, NO_ORDER, ResidualEffect::Gen1Lock);
                    push(v.gen1_fake != 0, NO_ORDER, ResidualEffect::Gen1Fake);
                    push(v.assorted.magnet_rise() > 0, 18, ResidualEffect::MagnetRise);
                    push(v.nightmare && !gen2, 11, ResidualEffect::Nightmare);
                    push(v.telekinesis > 0, 19, ResidualEffect::Telekinesis);
                    push(v.embargo > 0, 21, ResidualEffect::Embargo);
                    push(v.assorted.lock_on().0 > 0, NO_ORDER, ResidualEffect::LockOn);
                    push(v.laser_focus > 0, NO_ORDER, ResidualEffect::LaserFocus);
                    push(g.micle() > 0, NO_ORDER, ResidualEffect::Micle);
                    push(v.assorted.electrify(), NO_ORDER, ResidualEffect::Electrify);
                    // (Gen 1's twoturnmove and invulnerability have no duration.)
                    let gen1 = self.rules.generation == 1;
                    push(
                        v.charging.two_turn() > 0 && !gen1,
                        NO_ORDER,
                        ResidualEffect::TwoTurn,
                    );
                    push(
                        v.charging.duration() > 0 && !gen1,
                        NO_ORDER,
                        ResidualEffect::ChargeMove,
                    );
                    // (Gen 1's Bide counts its `time` before moves instead.)
                    push(
                        v.bide.duration() > 0 && !gen1,
                        NO_ORDER,
                        ResidualEffect::Bide,
                    );
                    push(v.traps.octolock() != 0, 14, ResidualEffect::Octolock);
                    // (Gen 1's lockedmove counts its `time` as it is used instead.)
                    push(
                        v.rampage.locked() > 0 && !gen1,
                        NO_ORDER,
                        ResidualEffect::LockedMove,
                    );
                    // Fury Cutter's and Rollout's durations (no order).
                    push(
                        v.repeats.fury_cutter() > 0,
                        NO_ORDER,
                        ResidualEffect::FuryCutter,
                    );
                    push(
                        v.repeats.rollout() > 0 && !v.repeats.ice_ball(),
                        NO_ORDER,
                        ResidualEffect::Rollout,
                    );
                    push(
                        v.repeats.rollout() > 0 && v.repeats.ice_ball(),
                        NO_ORDER,
                        ResidualEffect::IceBall,
                    );
                    push(
                        v.repeats.rollout_storage().0 > 0,
                        NO_ORDER,
                        ResidualEffect::RolloutStorage,
                    );
                }
                // Torment's duration from G-Max Meltdown (no order).
                if v.torment_turns > 0 && v.locks.torment() {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: 0,
                        speed,
                        sub_order: 2,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Torment,
                        },
                    });
                }
                // Dynamax's onResidual (priority -100: after every unordered handler).
                if v.dynamax > 0 {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: -100,
                        speed,
                        sub_order: 2,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Dynamax,
                        },
                    });
                }
                if lingering && state.volatiles.rampage.uproar() > 0 {
                    handlers.push(Handler {
                        order: 28,
                        priority: 0,
                        speed,
                        sub_order: 1,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Uproar,
                        },
                    });
                }
                // The one-turn volatiles present, in OneTurn::ALL's order (none looked at when
                // there are none).
                let one_turn = OneTurn::ALL
                    .iter()
                    .take(if v.one_turn == OneTurn::default() {
                        0
                    } else {
                        OneTurn::ALL.len()
                    })
                    .filter(|&&(volatile, _)| v.one_turn.has(volatile))
                    .map(|&(volatile, _)| (true, ResidualEffect::OneTurn(volatile)));
                for (present, effect) in one_turn.chain([
                    // (Gen 1's mustrecharge has no duration.)
                    (
                        v.must_recharge > 0 && self.rules.generation != 1,
                        ResidualEffect::MustRecharge,
                    ),
                    (v.stall_power > 0, ResidualEffect::Stall),
                    (v.ally_switch_power > 0, ResidualEffect::AllySwitch),
                ]) {
                    if present {
                        // Roost's volatile has onResidualOrder 25.
                        let order = if effect == ResidualEffect::OneTurn(OneTurn::ROOST) {
                            25
                        } else {
                            NO_ORDER
                        };
                        handlers.push(Handler {
                            order,
                            priority: 0,
                            speed,
                            sub_order: 2,
                            effect: Residual {
                                side,
                                pokemon,
                                effect,
                            },
                        });
                    }
                }
                // Gen 4's `lifeorb` volatile (see Battle::life_orb_volatile), no order.
                if self.life_orb_volatile & 1 << (side * MAX_TEAM + usize::from(pokemon)) != 0 {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: 0,
                        speed,
                        sub_order: 2,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::LifeOrb,
                        },
                    });
                }
                // Gen 4's `focussash` volatile (duration 1, no order): it ties with the Pokémon's
                // other unordered volatiles, in the order they were added (a Perish Song's
                // TryHit adds it before `perishsong`).
                if self.sash_volatile & 1 << (side * MAX_TEAM + usize::from(pokemon)) != 0 {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: 0,
                        speed,
                        sub_order: 2,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::FocusSash,
                        },
                    });
                }
                // fieldEvent gathers the volatiles in the order they were added.
                let order = state.volatiles.order;
                sort_by_key_once(&mut handlers[first_volatile..], |h| {
                    order.rank(residual_volatile_code(h.effect.effect))
                });
                // The ability's, after the volatiles' (gathered even while suppressed): Speed
                // Boost, Moody, Harvest, Cud Chew and Pickup (order 28, sub-order 2), Opportunist
                // and Hunger Switch (29, sub-order 7), Shed Skin, Hydration and Healer (5, sub-order
                // 3). Gen 4's Pickup and Hydration have none (Hydration acts on the weather), and
                // its Truant has one with no order (data/mods/gen4/abilities.ts).
                // Gen 3's Truant has order 27 and its Rain Dish an onResidual (order 10, sub-order
                // 3) in place of onWeather (data/mods/gen3/abilities.ts).
                let gen4 = self.rules.generation <= 4;
                let gen3 = self.rules.generation <= 3;
                let ability = match state.ability {
                    Ability::Truant if gen3 => {
                        Some((27, sub_order::ABILITY, ResidualEffect::Truant))
                    }
                    Ability::RainDish if gen3 => Some((10, 3, ResidualEffect::RainDish)),
                    Ability::Pickup | Ability::Hydration if gen4 => None,
                    Ability::Truant if gen4 => {
                        Some((NO_ORDER, sub_order::ABILITY, ResidualEffect::Truant))
                    }
                    Ability::SpeedBoost => Some((28, 2, ResidualEffect::SpeedBoost)),
                    Ability::Moody => Some((28, 2, ResidualEffect::Moody)),
                    Ability::SlowStart => Some((28, 2, ResidualEffect::SlowStart)),
                    Ability::BadDreams => Some((28, 2, ResidualEffect::BadDreams)),
                    Ability::Opportunist => Some((29, 7, ResidualEffect::Opportunist)),
                    Ability::HungerSwitch => Some((29, 7, ResidualEffect::HungerSwitch)),
                    Ability::ZenMode
                    | Ability::Schooling
                    | Ability::ShieldsDown
                    | Ability::PowerConstruct => Some((29, 7, ResidualEffect::FormeAbility)),
                    Ability::Harvest => Some((28, 2, ResidualEffect::Harvest)),
                    Ability::CudChew => Some((28, 2, ResidualEffect::CudChew)),
                    Ability::Pickup => Some((28, 2, ResidualEffect::Pickup)),
                    Ability::ShedSkin => Some((5, 3, ResidualEffect::ShedSkin)),
                    Ability::Hydration => Some((5, 3, ResidualEffect::Hydration)),
                    Ability::Healer => Some((5, 3, ResidualEffect::Healer)),
                    _ => None,
                };
                if let Some((order, sub_order, effect)) = ability {
                    handlers.push(Handler {
                        order,
                        priority: 0,
                        speed,
                        sub_order,
                        effect: Residual {
                            side,
                            pokemon,
                            effect,
                        },
                    });
                }
                // The held item's, gathered after the volatiles' even while Magic Room or
                // fainting silences it.
                let held = self.held_item(side, pokemon);
                if held == ItemEffect::Leftovers {
                    handlers.push(Handler {
                        order: 5,
                        priority: 0,
                        speed,
                        sub_order: 4,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Leftovers,
                        },
                    });
                }
                // Black Sludge's (as Leftovers'), Flame Orb's, Toxic Orb's and Sticky Barb's
                // (order 28, sub-order 3), and Mirror Herb's and Eject Pack's (29, 8).
                let item_residual = match held {
                    ItemEffect::BlackSludge => Some((5, 4, ResidualEffect::BlackSludge)),
                    ItemEffect::FlameOrb => Some((28, 3, ResidualEffect::StatusOrb(Status::Burn))),
                    ItemEffect::ToxicOrb => Some((28, 3, ResidualEffect::StatusOrb(Status::Toxic))),
                    ItemEffect::StickyBarb => Some((28, 3, ResidualEffect::StickyBarb)),
                    ItemEffect::MirrorHerb | ItemEffect::EjectPack => {
                        Some((29, 8, ResidualEffect::WaitingItem(held)))
                    }
                    _ => None,
                };
                if let Some((order, sub_order, effect)) = item_residual {
                    handlers.push(Handler {
                        order,
                        priority: 0,
                        speed,
                        sub_order,
                        effect: Residual {
                            side,
                            pokemon,
                            effect,
                        },
                    });
                }
                // White Herb's onResidual (order 29, an item's sub-order 8).
                if held == ItemEffect::WhiteHerb {
                    handlers.push(Handler {
                        order: 29,
                        priority: 0,
                        speed,
                        sub_order: 8,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::WhiteHerb,
                        },
                    });
                }
                // Gen 3's healing and pinch berries' and Berry Juice's onResidual (order 10,
                // sub-order 4).
                // (Gen 2's Berry Juice keeps gen 3's order: data/mods/gen2/items.ts.)
                if (self.rules.generation == 3
                    || self.rules.generation == 2 && held == ItemEffect::BerryJuice)
                    && (held == ItemEffect::BerryJuice
                        || matches!(held, ItemEffect::Berry(b) if gen3_residual_berry(b)))
                {
                    handlers.push(Handler {
                        order: 10,
                        priority: 0,
                        speed,
                        sub_order: 4,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Gen3Berry,
                        },
                    });
                }
                // Gen 2's Berry's and Gold Berry's onResidual (order 10, an item's sub-order 8).
                if matches!(held, ItemEffect::Berry(Berry::Gen2Heal(_))) {
                    handlers.push(Handler {
                        order: 10,
                        priority: 0,
                        speed,
                        sub_order: 8,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::Gen2Berry,
                        },
                    });
                }
                // Micle Berry's onResidual (no order, an item's sub-order 8).
                if held == ItemEffect::Berry(Berry::Micle) {
                    handlers.push(Handler {
                        order: NO_ORDER,
                        priority: 0,
                        speed,
                        sub_order: 8,
                        effect: Residual {
                            side,
                            pokemon,
                            effect: ResidualEffect::MicleBerry,
                        },
                    });
                }
            }
        }
        // fieldEvent gathers the handlers in this order, which the selection sort's swaps carry
        // into the order of tied handlers: the field's (pseudo-weathers, the weather, the
        // terrain), then for each side its conditions' and, for each of its active Pokémon, the
        // Pokémon's own (status, volatiles, slot conditions) and the field's held by it (Grassy
        // Terrain's healing).
        sort_by_key_once(&mut handlers, |h| self.residual_rank(&h.effect));
        // (Gen 1's conditions have no residual orders: data/mods/gen1/conditions.ts.)
        if (2..=4).contains(&self.rules.generation) {
            for h in handlers.iter_mut() {
                if let Some((order, sub_order)) = gen4_residual_order(&h.effect.effect, h.sub_order)
                {
                    (h.order, h.sub_order) = (order, sub_order);
                }
                // Gen 3's Disable has no onResidualOrder or sub-order (data/mods/gen3/moves.ts).
                if self.rules.generation <= 3 && h.effect.effect == ResidualEffect::Lock(2) {
                    (h.order, h.sub_order) = (NO_ORDER, sub_order::CONDITION);
                }
                if self.rules.generation == 2
                    && let Some((order, sub_order)) =
                        gen2_residual_order(&h.effect.effect, h.sub_order)
                {
                    (h.order, h.sub_order) = (order, sub_order);
                }
            }
        }
        self.sort_handlers(&mut handlers);
        // As in fieldEvent, faints are processed after each handler that runs, but not after one
        // that was skipped (its holder fainted) or one whose duration ran out instead (`ran` is
        // false): Perish Song's faints wait for the next handler.
        for h in handlers.iter().map(|h| h.effect) {
            let ran = match h.effect {
                ResidualEffect::Tailwind => {
                    let tailwind = &mut self.sides[h.side].tailwind;
                    *tailwind = tailwind.saturating_sub(1);
                    *tailwind > 0
                }
                ResidualEffect::TrickRoom => {
                    self.field.trick_room = self.field.trick_room.saturating_sub(1);
                    self.field.trick_room > 0
                }
                ResidualEffect::Gravity => {
                    self.field.gravity = self.field.gravity.saturating_sub(1);
                    self.field.gravity > 0
                }
                ResidualEffect::MudSport => {
                    self.field.mud_sport = self.field.mud_sport.saturating_sub(1);
                    self.field.mud_sport > 0
                }
                ResidualEffect::WaterSport => {
                    self.field.water_sport = self.field.water_sport.saturating_sub(1);
                    self.field.water_sport > 0
                }
                ResidualEffect::WonderRoom => {
                    self.field.wonder_room = self.field.wonder_room.saturating_sub(1);
                    self.field.wonder_room > 0
                }
                ResidualEffect::MagicRoom => {
                    self.field.magic_room = self.field.magic_room.saturating_sub(1);
                    self.field.magic_room > 0
                }
                ResidualEffect::FairyLock => {
                    self.field.fairy_lock = self.field.fairy_lock.saturating_sub(1);
                    self.field.fairy_lock > 0
                }
                ResidualEffect::EchoedVoice => {
                    self.field.echoed_voice = self.field.echoed_voice.saturating_sub(1);
                    self.field.echoed_voice > 0
                }
                ResidualEffect::IonDeluge => {
                    self.field.ion_deluge = self.field.ion_deluge.saturating_sub(1);
                    self.field.ion_deluge > 0
                }
                // The weather processes its own faints.
                ResidualEffect::Weather => {
                    if self.weather_residual() {
                        return true;
                    }
                    false
                }
                // A terrain that replaced the one gathered (set during this residual: Seed Sower
                // on a Future Sight hit) is not this handler's: the old state counts down, and if
                // it runs out its end clears the current terrain.
                ResidualEffect::Terrain(terrain, turns) if terrain != self.field.terrain => {
                    if turns <= 1 {
                        self.clear_terrain();
                    }
                    false
                }
                ResidualEffect::Terrain(..) => {
                    self.field.terrain_turns -= 1;
                    if self.field.terrain_turns == 0 {
                        self.clear_terrain();
                    }
                    self.field.terrain_turns > 0
                }
                // Speed Boost's onResidual: +1 Speed, once the Pokémon has been in since the turn
                // began (activeTurns). A fainted holder's is skipped, with no faints processed.
                ResidualEffect::SpeedBoost => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::SpeedBoost && !self.newly_switched(s, p) {
                        let mut boosts = [0; 7];
                        boosts[4] = 1;
                        self.boost((s, p), &boosts, (s, p));
                    }
                    true
                }
                // Slow Start's: the counter runs down once the Pokémon has been in since the turn
                // began (activeTurns).
                ResidualEffect::SlowStart => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::SlowStart && !self.newly_switched(s, p) {
                        let state = self.st_mut(s, p);
                        state.ability_state = state.ability_state.saturating_sub(1);
                    }
                    true
                }
                // Bad Dreams': a holder with HP hurts each sleeping foe (or one with Comatose)
                // by 1/8 of its max HP.
                ResidualEffect::BadDreams => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::BadDreams && self.mon(s, p).hp > 0 {
                        for (fs, fp) in self.live_actives(1 - s) {
                            if self.mon(fs, fp).status == Status::Sleep
                                || self.has_ability(fs, fp, Ability::Comatose)
                            {
                                let damage = (u32::from(self.base_max_hp(fs, fp)) / 8).max(1);
                                self.deal_damage(fs, fp, damage);
                            }
                        }
                    }
                    true
                }
                ResidualEffect::Moody => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Moody {
                        self.moody(s, p);
                    }
                    true
                }
                ResidualEffect::Opportunist => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    self.opportunist_copy((s, p));
                    true
                }
                // Harvest's: in sun, or else 1 time in 2 (a draw), a holder with HP and no item
                // gets back the berry it last used.
                ResidualEffect::Harvest => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Harvest
                        && (self.weather().base() == Weather::Sun || self.rng.chance(1, 2))
                    {
                        let mon = self.mon(s, p);
                        if mon.hp > 0
                            && mon.item().is_none()
                            && let Some(berry) = mon.last_item()
                            && matches!(self.dex().item(berry).effect, ItemEffect::Berry(_))
                        {
                            self.give_item(s, p, berry);
                            self.mon_mut(s, p).set_last_item(None);
                        }
                    }
                    true
                }
                // Hunger Switch's: a Morpeko switches between its Full Belly and Hangry formes.
                ResidualEffect::FormeAbility => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    self.forme_ability_check(s, p, true);
                    true
                }
                ResidualEffect::HungerSwitch => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let dex = self.dex();
                    let species = dex.species(self.species_of(s, p));
                    if self.ability(s, p) == Ability::HungerSwitch
                        && species.base_species == "Morpeko"
                        && !self.mon(s, p).terastallized()
                    {
                        let forme = if species.id == "morpeko" {
                            "morpekohangry"
                        } else {
                            "morpeko"
                        };
                        let forme = dex
                            .species_id(forme)
                            .expect("Morpeko's formes are in the dex");
                        self.forme_change(s, p, forme);
                    }
                    true
                }
                ResidualEffect::CudChew => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::CudChew {
                        self.cud_chew(s, p);
                    }
                    true
                }
                // Pickup's: a holder with no item picks up, from a random adjacent Pokémon that
                // used up its item this turn, that item (its `lastItem`).
                ResidualEffect::Pickup => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Pickup && self.mon(s, p).item().is_none() {
                        let targets: Vec<(usize, u8)> = (0..2)
                            .flat_map(|side| {
                                (0..self.active_per_side()).map(move |slot| (side, slot))
                            })
                            .filter_map(|(side, slot)| {
                                let other = self.sides[side].active[slot]?;
                                let mon = self.mon(side, other);
                                ((side, other) != (s, p)
                                    && !mon.fainted()
                                    && mon.last_item().is_some()
                                    && self.sides[side].slots[slot].used_item)
                                    .then_some((side, other))
                            })
                            .collect();
                        if !targets.is_empty() {
                            let (ts, tp) = targets[self.rng.sample(targets.len())];
                            let item = self.mon(ts, tp).last_item().expect("filtered");
                            self.mon_mut(ts, tp).set_last_item(None);
                            self.give_item(s, p, item);
                        }
                    }
                    true
                }
                // Shed Skin's: a statused holder with HP is cured 33 times in 100 (a draw).
                ResidualEffect::ShedSkin => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let mon = self.mon(s, p);
                    if self.ability(s, p) == Ability::ShedSkin
                        && mon.hp > 0
                        && mon.status != Status::None
                        && self.rng.chance(33, 100)
                    {
                        self.clear_status(s, p);
                    }
                    true
                }
                // Gen 4's Truant: `truant` goes, or, if there was none, comes once the Pokémon has
                // been in since a turn began (`activeTurns`). Gen 3's: `truantTurn` (the
                // volatile) flips whatever (data/mods/gen3/abilities.ts).
                ResidualEffect::Truant => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Truant && self.rules.generation <= 3 {
                        let truant_turn = !self.mon(s, p).truant_turn();
                        self.mon_mut(s, p).set_truant_turn(truant_turn);
                        if truant_turn {
                            self.add_volatile((s, p), "truant", (s, p));
                        } else {
                            self.st_mut(s, p).volatiles.truant = false;
                        }
                    } else if self.ability(s, p) == Ability::Truant {
                        if self.st(s, p).volatiles.truant {
                            self.st_mut(s, p).volatiles.truant = false;
                        } else if !self.newly_switched(s, p) {
                            self.add_volatile((s, p), "truant", (s, p));
                        }
                    }
                    true
                }
                // Hydration's: cured in rain.
                ResidualEffect::Hydration => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Hydration
                        && self.mon(s, p).status != Status::None
                        && self.weather_is_rain((s, p))
                    {
                        self.clear_status(s, p);
                    }
                    true
                }
                // Healer's: each adjacent statused ally is cured 1 time in 2 (Champions) or 3 in
                // 10 (the base game), a draw each.
                ResidualEffect::Healer => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Healer {
                        for (_, ally) in self.live_actives(s) {
                            let mon = self.mon(s, ally);
                            if ally != p
                                && !mon.fainted()
                                && mon.status != Status::None
                                && if self.champions() {
                                    self.rng.chance(1, 2)
                                } else {
                                    self.rng.chance(3, 10)
                                }
                            {
                                self.clear_status(s, ally);
                            }
                        }
                    }
                    true
                }
                ResidualEffect::WhiteHerb => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    self.white_herb(s, p);
                    true
                }
                // Gen 3's berries: eaten at half HP or less (a quarter for the pinch ones);
                // Berry Juice: TryHeal (nothing says no in gen 3), useItem, then heal(20).
                ResidualEffect::Gen3Berry => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let mon = self.mon(s, p);
                    let (hp, max_hp) = (u32::from(mon.hp), u32::from(mon.max_hp()));
                    match self.item(s, p) {
                        // (Gen 2's: below half, `hp < maxhp / 2`.)
                        ItemEffect::BerryJuice => {
                            let low = if self.rules.generation == 2 {
                                2 * hp < max_hp
                            } else {
                                2 * hp <= max_hp
                            };
                            if low && self.use_item_by((s, p), (s, p)) {
                                self.heal(s, p, 20);
                            }
                        }
                        ItemEffect::Berry(b) if gen3_residual_berry(b) => {
                            let half =
                                matches!(b, Berry::Sitrus | Berry::Oran | Berry::PinchHeal(_));
                            if if half {
                                2 * hp <= max_hp
                            } else {
                                4 * hp <= max_hp
                            } {
                                self.eat_item(s, p, false);
                            }
                        }
                        _ => {}
                    }
                    true
                }
                // Gen 3's Rain Dish: 1/16 of base max HP in rain (`effectiveWeather`).
                ResidualEffect::RainDish => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::RainDish
                        && self.weather_of((s, p), false).base() == Weather::Rain
                    {
                        let amount = (u32::from(self.base_max_hp(s, p)) / 16).max(1);
                        self.heal(s, p, amount);
                    }
                    true
                }
                // Berry's and Gold Berry's onResidual: eaten below half HP.
                ResidualEffect::Gen2Berry => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let mon = self.mon(s, p);
                    if matches!(self.item(s, p), ItemEffect::Berry(Berry::Gen2Heal(_)))
                        && 2 * mon.hp < mon.max_hp()
                    {
                        self.eat_item(s, p, false);
                    }
                    true
                }
                ResidualEffect::MicleBerry => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.item(s, p) == ItemEffect::Berry(Berry::Micle) && self.in_pinch(s, p) {
                        self.eat_item(s, p, false);
                    }
                    true
                }
                ResidualEffect::WaitingItem(kind) => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    self.waiting_item((s, p), kind, (s, p));
                    true
                }
                // Sticky Barb's onResidual: this.damage(baseMaxhp / 8).
                ResidualEffect::StickyBarb => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.item(s, p) == ItemEffect::StickyBarb {
                        let max_hp = u32::from(self.base_max_hp(s, p));
                        self.deal_damage(s, p, (max_hp / 8).max(1));
                    }
                    true
                }
                ResidualEffect::Leftovers => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.item(s, p) == ItemEffect::Leftovers {
                        let max_hp = u32::from(self.base_max_hp(s, p));
                        self.heal(s, p, (max_hp / 16).max(1));
                    }
                    true
                }
                ResidualEffect::BlackSludge => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.item(s, p) == ItemEffect::BlackSludge {
                        let max_hp = u32::from(self.base_max_hp(s, p));
                        if self.types(s, p).contains(&Type::Poison) {
                            self.heal(s, p, (max_hp / 16).max(1));
                        } else {
                            self.deal_damage(s, p, (max_hp / 8).max(1));
                        }
                    }
                    true
                }
                ResidualEffect::StatusOrb(status) => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let orb = if status == Status::Burn {
                        ItemEffect::FlameOrb
                    } else {
                        ItemEffect::ToxicOrb
                    };
                    if self.item(s, p) == orb {
                        self.try_set_status((s, p), status, (s, p));
                    }
                    true
                }
                // The sea of fire's onResidual (gathered from the side for each active Pokémon,
                // at its speed): 1/8 of max HP to all but Fire types.
                ResidualEffect::SeaOfFire => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if !self.types(s, p).contains(&Type::Fire) {
                        let max_hp = u32::from(self.base_max_hp(s, p));
                        self.deal_damage(s, p, (max_hp / 8).max(1));
                    }
                    true
                }
                // G-Max Cannonade's, Vine Lash's, Wildfire's and Volcalith's onResidual: 1/6 of
                // `baseMaxhp` to a Pokémon not of the move's type.
                ResidualEffect::GmaxDamage(kind) => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let spared = crate::battle::GMAX_SIDE[usize::from(kind)].1;
                    if !self.types(s, p).contains(&spared) {
                        let max_hp = u32::from(self.base_max_hp(s, p));
                        self.deal_damage(s, p, (max_hp / 6).max(1));
                    }
                    true
                }
                ResidualEffect::GmaxSide(kind) => {
                    let turns = &mut self.sides[h.side].gmax_side[usize::from(kind)];
                    *turns = turns.saturating_sub(1);
                    *turns > 0
                }
                ResidualEffect::GrassyHeal => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.terrain_grounded(s, p) {
                        // heal() makes any fraction at least 1 (a max HP under 16).
                        let amount = (u32::from(self.base_max_hp(s, p)) / 16).max(1);
                        self.heal(s, p, amount);
                    }
                    true
                }
                ResidualEffect::WideGuard => {
                    self.sides[h.side].wide_guard = false;
                    false
                }
                ResidualEffect::Reflect
                | ResidualEffect::LightScreen
                | ResidualEffect::AuroraVeil
                | ResidualEffect::Safeguard
                | ResidualEffect::Mist
                | ResidualEffect::LuckyChant
                | ResidualEffect::WaterPledge
                | ResidualEffect::FirePledge
                | ResidualEffect::GrassPledge => {
                    let side = &mut self.sides[h.side];
                    let turns = match h.effect {
                        ResidualEffect::LuckyChant => &mut side.lucky_chant,
                        ResidualEffect::Reflect => &mut side.reflect,
                        ResidualEffect::LightScreen => &mut side.light_screen,
                        ResidualEffect::AuroraVeil => &mut side.aurora_veil,
                        ResidualEffect::Mist => &mut side.mist,
                        ResidualEffect::WaterPledge => &mut side.water_pledge,
                        ResidualEffect::FirePledge => &mut side.fire_pledge,
                        ResidualEffect::GrassPledge => &mut side.grass_pledge,
                        _ => &mut side.safeguard,
                    };
                    *turns = turns.saturating_sub(1);
                    *turns > 0
                }
                ResidualEffect::QuickGuard => {
                    self.sides[h.side].quick_guard = false;
                    false
                }
                ResidualEffect::CraftyShield => {
                    self.sides[h.side].crafty_shield = false;
                    false
                }
                ResidualEffect::MatBlock => {
                    self.sides[h.side].mat_block = false;
                    false
                }
                // Wish's onResidual: from the turn after, the wish ends and heals the Pokémon in
                // the position unless it has fainted (Heal Block stops it).
                ResidualEffect::Wish => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    let turn = self.overflowed_turn();
                    let c = &mut self.sides[h.side].slot_conditions[slot];
                    if c.wish_duration > 0 {
                        c.wish_duration -= 1;
                        if c.wish_duration == 0 {
                            c.wish_max_hp = 0;
                            c.wish_turn = 0;
                            if !self.mon(h.side, h.pokemon).fainted() {
                                let base = u32::from(self.base_max_hp(h.side, h.pokemon));
                                self.heal_wish(h.side, h.pokemon, (base / 2).max(1));
                            }
                        }
                    } else if turn > c.wish_turn {
                        let amount = u32::from(c.wish_max_hp / 2).max(1);
                        c.wish_max_hp = 0;
                        c.wish_turn = 0;
                        if !self.mon(h.side, h.pokemon).fainted() {
                            self.heal_wish(h.side, h.pokemon, amount);
                        }
                    }
                    true
                }
                ResidualEffect::FollowMeSlot => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    let c = &mut self.sides[h.side].slot_conditions[slot];
                    c.follow_me = false;
                    c.follow_me_ran = false;
                    false
                }
                ResidualEffect::RevivalBlessing => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    self.sides[h.side].slot_conditions[slot].revival_blessing = false;
                    false
                }
                ResidualEffect::HealingWishTurns | ResidualEffect::LunarDanceTurns => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    let c = &mut self.sides[h.side].slot_conditions[slot];
                    let (present, turns) = if h.effect == ResidualEffect::HealingWishTurns {
                        (&mut c.healing_wish, &mut c.healing_wish_turns)
                    } else {
                        (&mut c.lunar_dance, &mut c.lunar_dance_turns)
                    };
                    if *present && *turns > 0 {
                        *turns -= 1;
                        if *turns == 0 {
                            *present = false;
                        }
                    }
                    *present
                }
                // futuremove's onResidual: from its ending turn, it ends and hits (its onEnd).
                ResidualEffect::FutureSight => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    let turn = self.overflowed_turn();
                    let c = &mut self.sides[h.side].slot_conditions[slot];
                    c.future_duration = c.future_duration.saturating_sub(1);
                    if turn >= c.future_turn {
                        let source = pokemon_from_code(c.future_source);
                        let doom_desire = c.future_doom;
                        c.future_source = 0;
                        c.future_turn = 0;
                        c.future_duration = 0;
                        c.future_doom = false;
                        self.future_sight_hit((h.side, h.pokemon), source, doom_desire);
                        // Gens 2-4's future moves end through their `duration` (3): fieldEvent's
                        // `continue` skips its resolveFaints, and since Showdown 437926906 their
                        // hit loop resolves no faints either, so the hit's faints wait for a later
                        // handler or the action's end.
                        if self.rules.generation <= 4 {
                            continue;
                        }
                    }
                    true
                }
                _ if self.mon(h.side, h.pokemon).fainted() => continue,
                // Torment's duration (G-Max Meltdown's): it ends when it runs out.
                ResidualEffect::Torment => {
                    let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                    volatiles.torment_turns = volatiles.torment_turns.saturating_sub(1);
                    if volatiles.torment_turns == 0 {
                        volatiles.locks.set_torment(false);
                    }
                    false
                }
                ResidualEffect::Dynamax => {
                    if self.slot_of(h.side, h.pokemon).is_some() {
                        let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                        if volatiles.dynamax > 0 {
                            volatiles.dynamax += 1;
                        }
                    }
                    true
                }
                ResidualEffect::LifeOrb => {
                    self.life_orb_volatile &= !(1 << (h.side * MAX_TEAM + usize::from(h.pokemon)));
                    false
                }
                ResidualEffect::FocusSash => {
                    self.sash_volatile &= !(1 << (h.side * MAX_TEAM + usize::from(h.pokemon)));
                    false
                }
                ResidualEffect::OneTurn(volatile) => {
                    let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                    volatiles.one_turn.remove(volatile);
                    if volatile == OneTurn::FOCUS_PUNCH {
                        volatiles.lost_focus = false;
                    }
                    if matches!(volatile, OneTurn::COUNTER | OneTurn::MIRROR_COAT) {
                        volatiles.counter_slot = 0;
                        volatiles.counter_damage = 0;
                    }
                    false
                }
                ResidualEffect::MustRecharge => {
                    let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                    volatiles.must_recharge = volatiles.must_recharge.saturating_sub(1);
                    volatiles.must_recharge > 0
                }
                ResidualEffect::Stall => {
                    let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                    volatiles.stall_duration = volatiles.stall_duration.saturating_sub(1);
                    if volatiles.stall_duration == 0 {
                        volatiles.stall_power = 0;
                    }
                    volatiles.stall_duration > 0
                }
                ResidualEffect::AllySwitch => {
                    let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                    volatiles.ally_switch_duration =
                        volatiles.ally_switch_duration.saturating_sub(1);
                    if volatiles.ally_switch_duration == 0 {
                        volatiles.ally_switch_power = 0;
                    }
                    volatiles.ally_switch_duration > 0
                }
                ResidualEffect::Lock(id) => {
                    self.lock_residual(h.side, h.pokemon, LOCK_IDS[usize::from(id)])
                }
                ResidualEffect::AquaRing
                | ResidualEffect::Ingrain
                | ResidualEffect::LeechSeed
                | ResidualEffect::Curse
                | ResidualEffect::SaltCure
                | ResidualEffect::SyrupBomb
                | ResidualEffect::Yawn
                | ResidualEffect::PerishSong
                | ResidualEffect::Bind
                | ResidualEffect::Gen1Lock
                | ResidualEffect::Gen1Fake
                | ResidualEffect::Octolock
                | ResidualEffect::LockOn
                | ResidualEffect::LaserFocus
                | ResidualEffect::Micle
                | ResidualEffect::Electrify
                | ResidualEffect::MagnetRise
                | ResidualEffect::Nightmare
                | ResidualEffect::Telekinesis
                | ResidualEffect::Embargo
                | ResidualEffect::TwoTurn
                | ResidualEffect::ChargeMove
                | ResidualEffect::Bide
                | ResidualEffect::LockedMove
                | ResidualEffect::Uproar
                | ResidualEffect::FuryCutter
                | ResidualEffect::Rollout
                | ResidualEffect::IceBall
                | ResidualEffect::RolloutStorage => {
                    self.volatile_residual(h.side, h.pokemon, h.effect)
                }
                // Gen 2's frz onResidual: thawed 25 times in 256.
                ResidualEffect::Status(Status::Freeze)
                    if self.mon(h.side, h.pokemon).status == Status::Freeze =>
                {
                    if self.rng.chance(25, 256) {
                        self.clear_status(h.side, h.pokemon);
                    }
                    true
                }
                ResidualEffect::Status(status) if status == self.mon(h.side, h.pokemon).status => {
                    // Heatproof's onDamage halves a burn's.
                    let heatproof = self.ability(h.side, h.pokemon) == Ability::Heatproof;
                    // `baseMaxhp`: before any Dynamax.
                    let max_hp = u32::from(self.base_max_hp(h.side, h.pokemon));
                    // Gen 6's burn (data/mods/gen6/conditions.ts) takes 1/8.
                    let burn = if self.rules.generation <= 6 { 8 } else { 16 };
                    let mon = self.mon_mut(h.side, h.pokemon);
                    let damage = match status {
                        Status::Burn if heatproof => ((max_hp / burn).max(1) / 2).max(1),
                        Status::Burn => (max_hp / burn).max(1),
                        Status::Poison => (max_hp / 8).max(1),
                        Status::Toxic => {
                            mon.set_toxic_stage((mon.toxic_stage() + 1).min(15));
                            (max_hp / 16).max(1) * u32::from(mon.toxic_stage())
                        }
                        _ => unreachable!("only residual statuses are collected"),
                    };
                    let effect = if status == Status::Burn {
                        DamageEffect::Other
                    } else {
                        DamageEffect::Poison
                    };
                    self.deal_damage_from(h.side, h.pokemon, damage, effect);
                    true
                }
                ResidualEffect::Status(_) => continue,
            };
            if ran && self.faint_messages(true) || self.is_ended() {
                return true;
            }
        }
        false
    }

    /// The residual handler of a [`crate::battle::Lingering`] or [`crate::battle::Traps`]
    /// volatile. Returns false if it ended instead (the duration of Syrup Bomb, Yawn, Perish Song
    /// or a binding move ran out).
    pub(super) fn volatile_residual(
        &mut self,
        side: usize,
        pokemon: u8,
        effect: ResidualEffect,
    ) -> bool {
        let max_hp = u32::from(self.base_max_hp(side, pokemon));
        match effect {
            ResidualEffect::AquaRing | ResidualEffect::Ingrain => {
                let amount = self.big_root(side, pokemon, (max_hp / 16).max(1));
                self.heal(side, pokemon, amount);
            }
            // Leech Seed's onResidual: 1/8 of max HP, healing whoever holds the seeder's
            // position by as much, if it stands.
            ResidualEffect::LeechSeed => {
                let code = self.st(side, pokemon).volatiles.lingering.leech_seed();
                let (s, position) = slot_from_code(code);
                let Some(seeder) = self.sides[s].active[position] else {
                    return true;
                };
                let mon = self.mon(s, seeder);
                if mon.fainted() || mon.hp == 0 {
                    return true;
                }
                let dealt = self.deal_damage(side, pokemon, (max_hp / 8).max(1));
                if dealt > 0 {
                    self.heal_from((s, seeder), dealt, (side, pokemon));
                }
            }
            ResidualEffect::Curse => {
                self.deal_damage(side, pokemon, (max_hp / 4).max(1));
            }
            // Nightmare's onResidual: a quarter of max HP.
            // (Not once it has ended: Shed Skin's cure earlier in the residual (gen 4's order 10,
            // sub-order 3 against Nightmare's 7) wakes the Pokémon and so ends it.)
            ResidualEffect::Nightmare => {
                if self.st(side, pokemon).volatiles.nightmare {
                    self.deal_damage(side, pokemon, (max_hp / 4).max(1));
                }
            }
            // Champions: 1/8 of max HP from Water and Steel types, otherwise 1/16.
            ResidualEffect::SaltCure => {
                // Champions: 1/8 for Water and Steel types, 1/16 for the rest; the base game
                // twice that.
                let types = self.types(side, pokemon);
                let water_or_steel = types.contains(&Type::Water) || types.contains(&Type::Steel);
                let share = match (water_or_steel, self.champions()) {
                    (true, true) => 8,
                    (false, true) => 16,
                    (true, false) => 4,
                    (false, false) => 8,
                };
                self.deal_damage(side, pokemon, (max_hp / share).max(1));
            }
            ResidualEffect::SyrupBomb => {
                let lingering = &mut self.st_mut(side, pokemon).volatiles.lingering;
                // Ended earlier in the residual (its source left): fieldEvent skips it.
                if lingering.syrup_bomb() == 0 {
                    return false;
                }
                let left = lingering.syrup_bomb() - 1;
                lingering.set_syrup_bomb_duration(left);
                if left == 0 {
                    return false;
                }
                let mut drop = [0; 7];
                drop[4] = -1;
                let source = self.st(side, pokemon).volatiles.lingering.syrup_source();
                self.boost((side, pokemon), &drop, source);
            }
            // Yawn's onEnd: the Pokémon falls asleep from Yawn's user, unless something stops it.
            // Safeguard and Flower Veil let Yawn's sleep through; the terrains and a status do not.
            ResidualEffect::Yawn => {
                let lingering = &mut self.st_mut(side, pokemon).volatiles.lingering;
                let left = lingering.yawn() - 1;
                lingering.set_yawn(left);
                if left == 0 {
                    let source = lingering.yawn_source();
                    let target = (side, pokemon);
                    self.try_set_status_by(target, Status::Sleep, source, StatusEffect::Yawn);
                    return false;
                }
            }
            // partiallytrapped: the duration counts down, then the binding ends silently if its user
            // is gone, or takes 1/8 of max HP (1/6 with a Binding Band).
            // Gen 1's partialtrappinglock and fakepartiallytrapped only count down.
            ResidualEffect::Gen1Lock => {
                let v = &mut self.st_mut(side, pokemon).volatiles;
                let mut lock = crate::battle::Gen1Lock(v.gen1_lock);
                lock.set_duration(lock.duration().saturating_sub(1));
                v.gen1_lock = if lock.duration() == 0 { 0 } else { lock.0 };
                return false;
            }
            ResidualEffect::Gen1Fake => {
                let v = &mut self.st_mut(side, pokemon).volatiles;
                let left = (v.gen1_fake & 3).saturating_sub(1);
                v.gen1_fake = if left == 0 {
                    0
                } else {
                    v.gen1_fake & !3 | left
                };
                return false;
            }
            ResidualEffect::Bind => {
                let gen1 = self.rules.generation == 1;
                let traps = &mut self.st_mut(side, pokemon).volatiles.traps;
                let left = traps.bind() - 1;
                traps.set_bind_duration(left);
                // (Gen 1's only counts down.)
                if left == 0 || gen1 {
                    if left == 0 {
                        traps.set_bind(0, 0);
                        traps.set_bind_banded(false);
                    }
                    return false;
                }
                let source = traps.bind_source();
                if !traps.bind_gmax() && !self.still_holds(source) {
                    self.st_mut(side, pokemon).volatiles.traps.set_bind(0, 0);
                    return true;
                }
                // Gen 5's: 1/16, 1/8 with a Binding Band (data/mods/gen5/conditions.ts).
                let banded = self.st(side, pokemon).volatiles.traps.bind_banded();
                let divisor = match (self.rules.generation <= 5, banded) {
                    (true, true) => 8,
                    (true, false) => 16,
                    (false, true) => 6,
                    (false, false) => 8,
                };
                self.deal_damage(side, pokemon, (max_hp / divisor).max(1));
            }
            // Octolock's onResidual: ends silently if its user is gone, else -1 Defense and
            // Special Defense.
            ResidualEffect::Octolock => {
                let source = self.st(side, pokemon).volatiles.traps.octolock();
                if !self.still_holds(source) {
                    self.st_mut(side, pokemon).volatiles.traps.set_octolock(0);
                    return true;
                }
                let mut drop = [0; 7];
                drop[1] = -1;
                drop[3] = -1;
                self.boost((side, pokemon), &drop, pokemon_from_code(source));
            }
            // twoturnmove ends at 0, taking the move's volatile with it (its onEnd).
            ResidualEffect::TwoTurn => {
                let charging = &mut self.st_mut(side, pokemon).volatiles.charging;
                let left = charging.two_turn().saturating_sub(1);
                if left == 0 {
                    *charging = Default::default();
                    return false;
                }
                charging.set_two_turn(left);
            }
            ResidualEffect::Bide => {
                let bide = &mut self.st_mut(side, pokemon).volatiles.bide;
                let left = bide.duration().saturating_sub(1);
                if left == 0 {
                    *bide = Default::default();
                    return false;
                }
                bide.set_duration(left);
            }
            ResidualEffect::ChargeMove => {
                let charging = &mut self.st_mut(side, pokemon).volatiles.charging;
                if charging.duration() == 0 {
                    return false;
                }
                let left = charging.duration() - 1;
                if left == 0 {
                    charging.set_move(None, 0, 0);
                    return false;
                }
                charging.set_duration(left);
            }
            // Durations only: Lock-On (2), Electrify (1) and Magnet Rise (5).
            // `micleberry` may be gone by its turn (a Future Sight its holder used hit earlier in
            // the residual, ending it in the Accuracy event).
            ResidualEffect::Micle => {
                let lingering = &mut self.st_mut(side, pokemon).volatiles.lingering;
                let turns = lingering.micle();
                if turns == 0 {
                    return false;
                }
                lingering.set_micle(turns - 1);
                return turns > 1;
            }
            ResidualEffect::LaserFocus => {
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                volatiles.laser_focus -= 1;
                return volatiles.laser_focus > 0;
            }
            ResidualEffect::LockOn => {
                let assorted = &mut self.st_mut(side, pokemon).volatiles.assorted;
                let (turns, code) = assorted.lock_on();
                assorted.set_lock_on(turns - 1, if turns > 1 { code } else { 0 });
                return turns > 1;
            }
            ResidualEffect::Electrify => {
                self.st_mut(side, pokemon)
                    .volatiles
                    .assorted
                    .set_electrify(false);
                return false;
            }
            ResidualEffect::MagnetRise => {
                let assorted = &mut self.st_mut(side, pokemon).volatiles.assorted;
                let left = assorted.magnet_rise() - 1;
                assorted.set_magnet_rise(left);
                return left > 0;
            }
            // Telekinesis's and Embargo's durations.
            ResidualEffect::Telekinesis => {
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                volatiles.telekinesis -= 1;
                return volatiles.telekinesis > 0;
            }
            ResidualEffect::Embargo => {
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                volatiles.embargo -= 1;
                return volatiles.embargo > 0;
            }
            // furycutter: its duration only.
            ResidualEffect::FuryCutter => {
                let repeats = &mut self.st_mut(side, pokemon).volatiles.repeats;
                let left = repeats.fury_cutter() - 1;
                repeats.set_fury_cutter(left, repeats.fury_multiplier());
                return left > 0;
            }
            // rollout: its duration, then its onResidual, which ends it if the Pokémon's last move
            // was Struggle.
            ResidualEffect::Rollout | ResidualEffect::IceBall => {
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                let repeats = volatiles.repeats;
                let left = repeats.rollout() - 1;
                if left == 0 || volatiles.locks.last_move() == Some(STRUGGLE) {
                    volatiles.repeats.set_rollout(0, 0, 0);
                } else {
                    volatiles.repeats.set_rollout(
                        left,
                        repeats.rollout_hits(),
                        repeats.rollout_slot(),
                    );
                }
                return left > 0;
            }
            // rolloutstorage: its duration only.
            ResidualEffect::RolloutStorage => {
                let repeats = &mut self.st_mut(side, pokemon).volatiles.repeats;
                let (duration, contact_hits) = repeats.rollout_storage();
                repeats.set_rollout_storage(duration - 1, contact_hits);
                return duration > 1;
            }
            // lockedmove: when its duration runs out, it ends (see [`Battle::end_locked_move`]).
            // Otherwise its onResidual counts down `trueDuration`, or ends it silently if the
            // Pokémon has fallen asleep.
            // Gen 2's: its duration ends it with confusion afresh (unless Safeguard); its
            // onResidual ends it silently after Struggle or asleep.
            ResidualEffect::LockedMove if self.rules.generation == 2 => {
                let left = self.st(side, pokemon).volatiles.rampage.locked() - 1;
                if left == 0 {
                    self.gen2_end_locked_move(side, pokemon);
                    return false;
                }
                self.st_mut(side, pokemon)
                    .volatiles
                    .rampage
                    .set_locked(left);
                if self.st(side, pokemon).volatiles.locks.last_move() == Some(STRUGGLE)
                    || self.mon(side, pokemon).status == Status::Sleep
                {
                    self.st_mut(side, pokemon).volatiles.rampage.end_locked();
                }
            }
            ResidualEffect::LockedMove => {
                let rampage = &mut self.st_mut(side, pokemon).volatiles.rampage;
                let left = rampage.locked() - 1;
                if left == 0 {
                    self.end_locked_move(side, pokemon);
                    return false;
                }
                rampage.set_locked(left);
                if self.mon(side, pokemon).status == Status::Sleep {
                    self.st_mut(side, pokemon).volatiles.rampage.end_locked();
                } else {
                    let rampage = &mut self.st_mut(side, pokemon).volatiles.rampage;
                    rampage.set_true_duration(rampage.true_duration().saturating_sub(1));
                }
            }
            // uproar: its duration counts down; its onResidual ends it early under Throat Chop or
            // after Struggle.
            ResidualEffect::Uproar => {
                let volatiles = &mut self.st_mut(side, pokemon).volatiles;
                let left = volatiles.rampage.uproar() - 1;
                let slot = volatiles.rampage.lock_slot().unwrap_or(0);
                if left == 0 {
                    volatiles.rampage.set_uproar(0, 0);
                    return false;
                }
                volatiles.rampage.set_uproar(left, slot);
                if volatiles.locks.throat_chop() > 0
                    || volatiles.locks.last_move() == Some(STRUGGLE)
                {
                    volatiles.rampage.set_uproar(0, 0);
                }
            }
            // Perish Song's onEnd: the Pokémon faints.
            ResidualEffect::PerishSong => {
                let lingering = &mut self.st_mut(side, pokemon).volatiles.lingering;
                let left = lingering.perish_song() - 1;
                lingering.set_perish_song(left);
                if left == 0 {
                    self.faint(side, pokemon);
                    return false;
                }
            }
            _ => unreachable!("not a lingering volatile's handler"),
        }
        true
    }

    /// One of Taunt, Encore, Disable, Heal Block and Throat Chop at the end of the turn: the
    /// duration counts down and the volatile ends at 0; otherwise Encore ends early if the
    /// encored move is out of PP (`onResidual`). Returns whether the handler ran rather than
    /// ended (see [`Battle::residual`]).
    pub(super) fn lock_residual(&mut self, side: usize, pokemon: u8, id: &str) -> bool {
        let out_of_pp = |slot: u8| self.pp_of(side, pokemon, slot) == 0;
        // Encore's onResidual also ends it once its move is gone (Transform).
        let locks = self.st(side, pokemon).volatiles.locks;
        let encore_out_of_pp = locks.encore_gone() || out_of_pp(locks.encore_slot());
        let locks = &mut self.st_mut(side, pokemon).volatiles.locks;
        let left = match id {
            "taunt" => locks.taunt(),
            "encore" => locks.encore(),
            "disable" => locks.disable(),
            "healblock" => locks.heal_block(),
            _ => locks.throat_chop(),
        };
        if left == 0 {
            return false;
        }
        let left = left - 1;
        match id {
            "taunt" => locks.set_taunt(left),
            "encore" => {
                locks.set_encore_duration(if left > 0 && encore_out_of_pp {
                    0
                } else {
                    left
                });
            }
            "disable" => locks.set_disable_duration(left),
            "healblock" => locks.set_heal_block(left),
            _ => locks.set_throat_chop(left),
        }
        left > 0
    }

    /// Where fieldEvent('Residual') gathers a handler (see [`Battle::residual`]).
    pub(super) fn residual_rank(&self, h: &Residual) -> usize {
        use ResidualEffect as E;
        let slot = |b: &Battle| b.slot_of(h.side, h.pokemon).unwrap_or(0);
        match h.effect {
            E::TrickRoom
            | E::Gravity
            | E::WonderRoom
            | E::MagicRoom
            | E::FairyLock
            | E::EchoedVoice
            | E::MudSport
            | E::WaterSport => 0,
            E::Weather => 1,
            E::Terrain(..) => 2,
            E::Reflect
            | E::LightScreen
            | E::AuroraVeil
            | E::Safeguard
            | E::Mist
            | E::LuckyChant
            | E::WaterPledge
            | E::FirePledge
            | E::GrassPledge
            | E::GmaxSide(_)
            | E::Tailwind
            | E::WideGuard
            | E::QuickGuard => 10 + 20 * h.side,
            E::Wish
            | E::FutureSight
            | E::RevivalBlessing
            | E::FollowMeSlot
            | E::HealingWishTurns
            | E::LunarDanceTurns => 12 + 20 * h.side + 4 * slot(self),
            E::SeaOfFire | E::GmaxDamage(_) => 13 + 20 * h.side + 4 * slot(self),
            E::GrassyHeal => 14 + 20 * h.side + 4 * slot(self),
            _ => 11 + 20 * h.side + 4 * slot(self),
        }
    }

    /// Moody's onResidual: a random stat (not accuracy or evasion) below +6 rises by 2, then a
    /// random other one above -6 falls by 1 (each drawn only if there is one to draw).
    fn moody(&mut self, side: usize, pokemon: u8) {
        let stages = self.st(side, pokemon).boosts;
        // Gen 7's (data/mods/gen7/abilities.ts) picks accuracy and evasion too.
        let stats = if self.rules.generation <= 7 { 7 } else { 5 };
        let up: Vec<usize> = (0..stats).filter(|&i| stages[i] < 6).collect();
        let raised = (!up.is_empty()).then(|| up[self.rng.sample(up.len())]);
        let down: Vec<usize> = (0..stats)
            .filter(|&i| stages[i] > -6 && Some(i) != raised)
            .collect();
        let lowered = (!down.is_empty()).then(|| down[self.rng.sample(down.len())]);
        let mut boosts = [0; 7];
        if let Some(i) = raised {
            boosts[i] = 2;
        }
        if let Some(i) = lowered {
            boosts[i] = -1;
        }
        self.boost((side, pokemon), &boosts, (side, pokemon));
    }

    /// The weather's residual handler. On its last turn it ends instead (`clearWeather`, which
    /// sorts for `WeatherChange`; a strong weather has no duration). Otherwise
    /// `eachEvent('Weather')` visits the Pokémon in speed order, sandstorm taking 1/16 of max HP
    /// from all but Rock, Ground and Steel types, hail from all but Ice types, then
    /// `eachEvent('Update')` sorts again.
    /// Returns true if the battle ended.
    pub(super) fn weather_residual(&mut self) -> bool {
        if self.field.weather_turns > 0 {
            self.field.weather_turns -= 1;
            if self.field.weather_turns == 0 {
                self.clear_weather();
                return false;
            }
        }
        // Rain's, sun's and the strong weathers' FieldResidual always run eachEvent('Weather')
        // (which ends with an Update); sandstorm's and snow's only while their weather is in
        // effect (not under Cloud Nine); hail's likewise.
        let effective = self.weather();
        if matches!(
            self.field.weather,
            Weather::Sand | Weather::Snow | Weather::Hail
        ) && effective == Weather::None
        {
            return self.faint_messages(true);
        }
        let (order, n) = self.each_event();
        if matches!(effective, Weather::Sand | Weather::Hail) {
            let id = effective.showdown_id().expect("a weather");
            for &(side, pokemon) in &order[..n] {
                let mon = self.mon(side, pokemon);
                let types = self.types(side, pokemon);
                // spreadDamage's runStatusImmunity('sandstorm') (or 'hail') for a Pokémon with
                // HP: the type check, then the Immunity event (see Battle::immunity_event).
                // Dig's and Dive's onImmunity: underground or underwater, no sandstorm or hail.
                let type_immune = self.dex().type_chart.immune_to_effect(id, &types);
                if mon.hp > 0 && !type_immune {
                    self.immunity_event((side, pokemon));
                }
                let hidden = matches!(self.semi_invulnerable(side, pokemon), Some("dig" | "dive"));
                // Sand Force's, Sand Rush's, Sand Veil's (hail: Ice Body's and Snow Cloak's),
                // Overcoat's and Safety Goggles' onImmunity too.
                let immune = type_immune
                    || self.item(side, pokemon) == ItemEffect::SafetyGoggles
                    || match self.ability(side, pokemon) {
                        Ability::SandForce | Ability::SandRush | Ability::SandVeil => {
                            effective == Weather::Sand
                        }
                        Ability::IceBody | Ability::SnowCloak => effective == Weather::Hail,
                        ability => ability == Ability::Overcoat,
                    };
                // (Gen 2's sandstorm takes 1/8: data/mods/gen2/conditions.ts.)
                let share = if self.rules.generation == 2 { 8 } else { 16 };
                if !immune && !hidden {
                    let damage = (u32::from(self.base_max_hp(side, pokemon)) / share).max(1);
                    self.deal_damage(side, pokemon, damage);
                }
            }
        }
        // Solar Power's and Dry Skin's onWeather: 1/8 of max HP lost in sun (or harsh sun); Dry
        // Skin's heals 1/8 in rain (or heavy rain), Rain Dish's 1/16 in rain, Ice Body's 1/16 in
        // snow or hail. Each reads its holder's weather (Utility Umbrella).
        for &(side, pokemon) in &order[..n] {
            let max_hp = u32::from(self.base_max_hp(side, pokemon));
            match (
                self.weather_of((side, pokemon), false).base(),
                self.ability(side, pokemon),
            ) {
                (Weather::Sun, Ability::SolarPower | Ability::DrySkin) => {
                    self.deal_damage(side, pokemon, (max_hp / 8).max(1));
                }
                (Weather::Rain, Ability::DrySkin) => {
                    self.heal(side, pokemon, (max_hp / 8).max(1));
                }
                // (Gen 3's Rain Dish acts at its own residual instead.)
                (Weather::Rain, Ability::RainDish) if self.rules.generation <= 3 => {}
                (Weather::Rain, Ability::RainDish)
                | (Weather::Snow | Weather::Hail, Ability::IceBody) => {
                    self.heal(side, pokemon, (max_hp / 16).max(1));
                }
                // Gen 4's Hydration (onWeather): cured in rain (no Weather handler runs under
                // Cloud Nine).
                (_, Ability::Hydration)
                    if self.rules.generation <= 4
                        && self.weather() == Weather::Rain
                        && self.mon(side, pokemon).status != Status::None =>
                {
                    self.clear_status(side, pokemon);
                }
                _ => {}
            }
        }
        // `if (eventid === 'Weather' && this.gen >= 7) this.eachEvent('Update')`.
        if self.rules.generation >= 7 {
            self.update();
        }
        self.faint_messages(true)
    }
}

/// `items` sorted stably by `key`, as `sort_by_key` sorts them, but each key worked out once.
fn sort_by_key_once<T: std::marker::Copy, K: Ord + std::marker::Copy>(
    items: &mut [T],
    key: impl Fn(&T) -> K,
) {
    if items.len() < 2 {
        return;
    }
    let mut keyed: Spill<(K, T), 8> = items.iter().map(|item| (key(item), *item)).collect();
    keyed.sort_by_key(|&(k, _)| k);
    for (item, &(_, sorted)) in items.iter_mut().zip(keyed.iter()) {
        *item = sorted;
    }
}

/// The [`crate::battle::VOLATILE_IDS`] code of a volatile's residual handler.
fn residual_volatile_code(effect: ResidualEffect) -> usize {
    let id = match effect {
        ResidualEffect::OneTurn(volatile) => {
            return OneTurn::ALL
                .iter()
                .position(|&(v, _)| v == volatile)
                .expect("a one-turn volatile");
        }
        ResidualEffect::Lock(id) => LOCK_IDS[usize::from(id)],
        ResidualEffect::MustRecharge => "mustrecharge",
        ResidualEffect::Stall => "stall",
        ResidualEffect::AllySwitch => "allyswitch",
        ResidualEffect::AquaRing => "aquaring",
        ResidualEffect::Ingrain => "ingrain",
        ResidualEffect::LeechSeed => "leechseed",
        ResidualEffect::Curse => "curse",
        ResidualEffect::SaltCure => "saltcure",
        ResidualEffect::SyrupBomb => "syrupbomb",
        ResidualEffect::Yawn => "yawn",
        ResidualEffect::PerishSong => "perishsong",
        ResidualEffect::Bind => "partiallytrapped",
        ResidualEffect::Gen1Lock => "partialtrappinglock",
        ResidualEffect::Gen1Fake => "fakepartiallytrapped",
        ResidualEffect::Octolock => "octolock",
        ResidualEffect::LockOn => "lockon",
        ResidualEffect::LaserFocus => "laserfocus",
        ResidualEffect::Micle => "micleberry",
        ResidualEffect::Electrify => "electrify",
        ResidualEffect::MagnetRise => "magnetrise",
        ResidualEffect::Nightmare => "nightmare",
        ResidualEffect::Telekinesis => "telekinesis",
        ResidualEffect::Embargo => "embargo",
        ResidualEffect::TwoTurn => "twoturnmove",
        ResidualEffect::ChargeMove => "chargemove",
        ResidualEffect::Bide => "bide",
        ResidualEffect::LockedMove => "lockedmove",
        ResidualEffect::Uproar => "uproar",
        ResidualEffect::FuryCutter => "furycutter",
        ResidualEffect::Rollout => "rollout",
        ResidualEffect::IceBall => "iceball",
        ResidualEffect::RolloutStorage => "rolloutstorage",
        ResidualEffect::Dynamax => "dynamax",
        ResidualEffect::Torment => "torment",
        ResidualEffect::FocusSash => "focussash",
        ResidualEffect::LifeOrb => "lifeorb",
        other => unreachable!("{other:?} is not a volatile's"),
    };
    volatile_code(id)
}

/// Gen 4's residual orders (data/mods/gen4): most of a Pokémon's at order 10, so each Pokémon's
/// run together (fastest first) by sub-order; the side conditions' and the field's in their
/// own orders, with their default sub-orders (a side's 4, the field's 5) where the mod clears
/// theirs. `None` keeps the later gens' order.
fn gen4_residual_order(effect: &ResidualEffect, sub_order: u8) -> Option<(u8, u8)> {
    use ResidualEffect as E;
    Some(match *effect {
        E::Ingrain => (10, 1),
        E::AquaRing => (10, 2),
        E::ShedSkin | E::SpeedBoost => (10, 3),
        E::Leftovers | E::BlackSludge => (10, 4),
        E::LeechSeed => (10, 5),
        E::Status(_) => (10, 6),
        E::Nightmare => (10, 7),
        E::Curse => (10, 8),
        E::Bind => (10, 9),
        E::BadDreams => (10, 10),
        E::Uproar => (10, 11),
        // Taunt, Encore, Disable, Heal Block (LOCK_IDS).
        E::Lock(0) => (10, 15),
        E::Lock(1) => (10, 14),
        E::Lock(2) => (10, 13),
        E::Lock(3) => (10, 17),
        E::MagnetRise => (10, 16),
        E::Embargo => (10, 18),
        E::Yawn => (10, 19),
        E::StatusOrb(_) | E::StickyBarb => (10, 20),
        E::Wish => (7, sub_order),
        E::Weather => (8, sub_order),
        E::FutureSight => (11, sub_order),
        E::PerishSong => (12, sub_order),
        E::Reflect => (1, 4),
        E::LightScreen => (2, 4),
        E::Mist => (3, 4),
        E::Safeguard => (4, 4),
        E::Tailwind => (5, 4),
        E::LuckyChant => (6, 4),
        E::Gravity => (9, 5),
        E::TrickRoom => (13, 5),
        _ => return None,
    })
}

/// Gen 2's residual orders over gen 4's (data/mods/gen2/conditions.ts, moves.ts, items.ts):
/// Future Sight 1, the weather 2, partiallytrapped 3 (sub-order 1), Perish Song 4, Leftovers 5
/// (sub-order 1), freeze 7, Safeguard 8, Reflect and Light Screen 9 (as side conditions, the
/// sub-order 4), Encore 13 (a condition's sub-order).
fn gen2_residual_order(effect: &ResidualEffect, sub_order: u8) -> Option<(u8, u8)> {
    use ResidualEffect as E;
    Some(match *effect {
        E::FutureSight => (1, sub_order),
        E::Weather => (2, sub_order),
        E::Bind => (3, 1),
        E::PerishSong => (4, sub_order),
        E::Leftovers => (5, 1),
        E::Status(Status::Freeze) => (7, sub_order::STATUS),
        E::Safeguard => (8, 4),
        E::Reflect | E::LightScreen => (9, 4),
        E::Lock(1) => (13, sub_order::CONDITION),
        _ => return None,
    })
}

/// The berries gen 3 eats at the residual, not at Update (data/mods/gen3/items.ts): Sitrus,
/// Oran, the healing pinch berries (Figy, Wiki, Mago, Aguav, Iapapa), the stat ones (Liechi,
/// Ganlon, Salac, Petaya, Apicot), Lansat and Starf.
pub(super) fn gen3_residual_berry(berry: Berry) -> bool {
    matches!(
        berry,
        Berry::Sitrus
            | Berry::Oran
            | Berry::PinchHeal(_)
            | Berry::PinchBoost(_)
            | Berry::Lansat
            | Berry::Starf
    )
}

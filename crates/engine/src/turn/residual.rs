//! The Residual event at the end of each turn.

use super::hp::DamageEffect;
use super::*;
use crate::battle::{Charging, Lingering, Rampage, Traps};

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
        // Fairy Lock: no order, a field condition's sub-order of 5.
        if self.field.fairy_lock > 0 {
            handlers.push(Handler {
                order: NO_ORDER,
                priority: 0,
                speed: 0,
                sub_order: 5,
                effect: Residual {
                    side: 0,
                    pokemon: 0,
                    effect: ResidualEffect::FairyLock,
                },
            });
        }
        // The rooms and Gravity: order 27, sub-orders 1, 2, 5 and 6.
        for (turns, sub_order, effect) in [
            (self.field.trick_room, 1, ResidualEffect::TrickRoom),
            (self.field.gravity, 2, ResidualEffect::Gravity),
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
            // Screens and Safeguard: order 26, sub-orders 1, 2, 10 and 3.
            for (turns, sub_order, effect) in [
                (self.sides[side].reflect, 1, ResidualEffect::Reflect),
                (
                    self.sides[side].light_screen,
                    2,
                    ResidualEffect::LightScreen,
                ),
                (self.sides[side].aurora_veil, 10, ResidualEffect::AuroraVeil),
                (self.sides[side].safeguard, 3, ResidualEffect::Safeguard),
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
            }
        }
        for side in 0..2 {
            for slot in 0..self.active_per_side() {
                let pokemon = self.active(side, slot);
                let mon = self.mon(side, pokemon);
                let state = self.st(side, pokemon);
                let speed = state.speed;
                let order = match mon.status {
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
                    (locks.disable(), 17),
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
                    || v.charging != Charging::default()
                    || v.rampage != Rampage::default()
                    || v.assorted.magnet_rise() > 0
                    || v.assorted.lock_on().0 > 0
                    || v.assorted.electrify();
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
                    push(g.leech_seed() != 0, 8, ResidualEffect::LeechSeed);
                    push(g.curse(), 12, ResidualEffect::Curse);
                    push(g.salt_cure(), 13, ResidualEffect::SaltCure);
                    push(g.syrup_bomb() > 0, 14, ResidualEffect::SyrupBomb);
                    push(g.yawn() > 0, 23, ResidualEffect::Yawn);
                    push(g.perish_song() > 0, 24, ResidualEffect::PerishSong);
                    push(v.traps.bind() > 0, 13, ResidualEffect::Bind);
                    push(v.assorted.magnet_rise() > 0, 18, ResidualEffect::MagnetRise);
                    push(v.assorted.lock_on().0 > 0, NO_ORDER, ResidualEffect::LockOn);
                    push(v.assorted.electrify(), NO_ORDER, ResidualEffect::Electrify);
                    push(v.charging.two_turn() > 0, NO_ORDER, ResidualEffect::TwoTurn);
                    push(
                        v.charging.duration() > 0,
                        NO_ORDER,
                        ResidualEffect::ChargeMove,
                    );
                    push(v.traps.octolock() != 0, 14, ResidualEffect::Octolock);
                    push(v.rampage.locked() > 0, NO_ORDER, ResidualEffect::LockedMove);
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
                    (v.must_recharge > 0, ResidualEffect::MustRecharge),
                    (v.stall_power() > 0, ResidualEffect::Stall),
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
                // fieldEvent gathers the volatiles in the order they were added.
                let order = state.volatiles.order;
                sort_by_key_once(&mut handlers[first_volatile..], |h| {
                    order.rank(residual_volatile_code(h.effect.effect))
                });
                // The ability's, after the volatiles' (gathered even while suppressed): Speed
                // Boost, Moody, Harvest, Cud Chew and Pickup (order 28, sub-order 2), Opportunist
                // and Hunger Switch (29, sub-order 7), Shed Skin, Hydration and Healer (5, sub-order
                // 3).
                let ability = match state.ability {
                    Ability::SpeedBoost => Some((28, 2, ResidualEffect::SpeedBoost)),
                    Ability::Moody => Some((28, 2, ResidualEffect::Moody)),
                    Ability::SlowStart => Some((28, 2, ResidualEffect::SlowStart)),
                    Ability::Opportunist => Some((29, 7, ResidualEffect::Opportunist)),
                    Ability::HungerSwitch => Some((29, 7, ResidualEffect::HungerSwitch)),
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
                // Flame Orb's and Toxic Orb's onResidual (order 28, sub-order 3), and Mirror
                // Herb's (29, 8).
                let item_residual = match held {
                    ItemEffect::FlameOrb => Some((28, 3, ResidualEffect::StatusOrb(Status::Burn))),
                    ItemEffect::ToxicOrb => Some((28, 3, ResidualEffect::StatusOrb(Status::Toxic))),
                    ItemEffect::MirrorHerb => Some((29, 8, ResidualEffect::MirrorHerb)),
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
            }
        }
        // fieldEvent gathers the handlers in this order, which the selection sort's swaps carry
        // into the order of tied handlers: the field's (pseudo-weathers, the weather, the
        // terrain), then for each side its conditions' and, for each of its active Pokémon, the
        // Pokémon's own (status, volatiles, slot conditions) and the field's held by it (Grassy
        // Terrain's healing).
        sort_by_key_once(&mut handlers, |h| self.residual_rank(&h.effect));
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
                        && (self.weather() == Weather::Sun || self.rng.chance(1, 2))
                    {
                        let mon = self.mon(s, p);
                        if mon.hp > 0
                            && mon.item().is_none()
                            && let Some(berry) = mon.last_item()
                            && matches!(Dex::get().item(berry).effect, ItemEffect::Berry(_))
                        {
                            self.give_item(s, p, berry);
                            self.mon_mut(s, p).set_last_item(None);
                        }
                    }
                    true
                }
                // Hunger Switch's: a Morpeko switches between its Full Belly and Hangry formes.
                ResidualEffect::HungerSwitch => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    let dex = Dex::get();
                    let species = dex.species(self.species_of(s, p));
                    if self.ability(s, p) == Ability::HungerSwitch
                        && species.base_species == "Morpeko"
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
                                    && self.sides[side].slots[slot].used_item())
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
                // Hydration's: cured in rain.
                ResidualEffect::Hydration => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.ability(s, p) == Ability::Hydration
                        && self.mon(s, p).status != Status::None
                        && self.weather() == Weather::Rain
                    {
                        self.clear_status(s, p);
                    }
                    true
                }
                // Healer's (Champions): each adjacent statused ally is cured 1 time in 2 (a draw
                // each).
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
                                && self.rng.chance(1, 2)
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
                ResidualEffect::MirrorHerb => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    self.mirror_herb((s, p), (s, p));
                    true
                }
                ResidualEffect::Leftovers => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.item(s, p) == ItemEffect::Leftovers {
                        let max_hp = u32::from(self.mon(s, p).max_hp());
                        self.heal(s, p, (max_hp / 16).max(1));
                    }
                    true
                }
                ResidualEffect::GrassyHeal => {
                    let (s, p) = (h.side, h.pokemon);
                    if self.mon(s, p).fainted() {
                        continue;
                    }
                    if self.terrain_grounded(s, p) {
                        let amount = u32::from(self.mon(s, p).max_hp()) / 16;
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
                | ResidualEffect::Safeguard => {
                    let side = &mut self.sides[h.side];
                    let turns = match h.effect {
                        ResidualEffect::Reflect => &mut side.reflect,
                        ResidualEffect::LightScreen => &mut side.light_screen,
                        ResidualEffect::AuroraVeil => &mut side.aurora_veil,
                        _ => &mut side.safeguard,
                    };
                    *turns = turns.saturating_sub(1);
                    *turns > 0
                }
                ResidualEffect::QuickGuard => {
                    self.sides[h.side].quick_guard = false;
                    false
                }
                // Wish's onResidual: from the turn after, the wish ends and heals the Pokémon in
                // the position unless it has fainted (Heal Block stops it).
                ResidualEffect::Wish => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    let turn = self.overflowed_turn();
                    let c = &mut self.sides[h.side].slot_conditions[slot];
                    if turn > c.wish_turn {
                        let amount = u32::from(c.wish_max_hp / 2).max(1);
                        c.wish_max_hp = 0;
                        c.wish_turn = 0;
                        if !self.mon(h.side, h.pokemon).fainted() {
                            self.heal(h.side, h.pokemon, amount);
                        }
                    }
                    true
                }
                ResidualEffect::RevivalBlessing => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    self.sides[h.side].slot_conditions[slot].revival_blessing = false;
                    false
                }
                // futuremove's onResidual: from its ending turn, it ends and hits (its onEnd).
                ResidualEffect::FutureSight => {
                    let slot = self.slot_of(h.side, h.pokemon).expect("holders are active");
                    let turn = u16::from(self.overflowed_turn());
                    let c = &mut self.sides[h.side].slot_conditions[slot];
                    if turn >= c.future_turn {
                        let source = pokemon_from_code(c.future_source);
                        c.future_source = 0;
                        c.future_turn = 0;
                        self.future_sight_hit((h.side, h.pokemon), source);
                    }
                    true
                }
                _ if self.mon(h.side, h.pokemon).fainted() => continue,
                ResidualEffect::OneTurn(volatile) => {
                    let volatiles = &mut self.st_mut(h.side, h.pokemon).volatiles;
                    volatiles.one_turn.remove(volatile);
                    if volatile == OneTurn::FOCUS_PUNCH {
                        volatiles.set_lost_focus(false);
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
                    volatiles.set_stall_duration(volatiles.stall_duration().saturating_sub(1));
                    if volatiles.stall_duration() == 0 {
                        volatiles.set_stall_power(0);
                    }
                    volatiles.stall_duration() > 0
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
                | ResidualEffect::Octolock
                | ResidualEffect::LockOn
                | ResidualEffect::Electrify
                | ResidualEffect::MagnetRise
                | ResidualEffect::TwoTurn
                | ResidualEffect::ChargeMove
                | ResidualEffect::LockedMove
                | ResidualEffect::Uproar => self.volatile_residual(h.side, h.pokemon, h.effect),
                ResidualEffect::Status(status) if status == self.mon(h.side, h.pokemon).status => {
                    // Heatproof's onDamage halves a burn's.
                    let heatproof = self.ability(h.side, h.pokemon) == Ability::Heatproof;
                    let mon = self.mon_mut(h.side, h.pokemon);
                    let max_hp = u32::from(mon.max_hp());
                    let damage = match status {
                        Status::Burn if heatproof => ((max_hp / 16).max(1) / 2).max(1),
                        Status::Burn => (max_hp / 16).max(1),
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
        let max_hp = u32::from(self.mon(side, pokemon).max_hp());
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
            // Champions: 1/8 of max HP from Water and Steel types, otherwise 1/16.
            ResidualEffect::SaltCure => {
                let types = self.types(side, pokemon);
                let share = if types.contains(&Type::Water) || types.contains(&Type::Steel) {
                    8
                } else {
                    16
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
            // Yawn's onEnd: the Pokémon falls asleep unless something stops it. Safeguard lets
            // Yawn's sleep through, as if self-inflicted; the terrains and a status do not.
            ResidualEffect::Yawn => {
                let lingering = &mut self.st_mut(side, pokemon).volatiles.lingering;
                let left = lingering.yawn() - 1;
                lingering.set_yawn(left);
                if left == 0 {
                    self.try_set_status((side, pokemon), Status::Sleep, (side, pokemon));
                    return false;
                }
            }
            // partiallytrapped: the duration counts down, then the binding ends silently if its user
            // is gone, or takes 1/8 of max HP (1/6 with a Binding Band).
            ResidualEffect::Bind => {
                let traps = &mut self.st_mut(side, pokemon).volatiles.traps;
                let left = traps.bind() - 1;
                traps.set_bind_duration(left);
                if left == 0 {
                    return false;
                }
                let source = traps.bind_source();
                if !self.still_holds(source) {
                    self.st_mut(side, pokemon).volatiles.traps.set_bind(0, 0);
                    return true;
                }
                let divisor = if self.st(side, pokemon).volatiles.traps.bind_banded() {
                    6
                } else {
                    8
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
            // lockedmove: when its duration runs out, it ends (see [`Battle::end_locked_move`]).
            // Otherwise its onResidual counts down `trueDuration`, or ends it silently if the
            // Pokémon has fallen asleep.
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
            E::TrickRoom | E::Gravity | E::WonderRoom | E::MagicRoom | E::FairyLock => 0,
            E::Weather => 1,
            E::Terrain(..) => 2,
            E::Reflect
            | E::LightScreen
            | E::AuroraVeil
            | E::Safeguard
            | E::Tailwind
            | E::WideGuard
            | E::QuickGuard => 10 + 20 * h.side,
            E::Wish | E::FutureSight | E::RevivalBlessing => 12 + 20 * h.side + 3 * slot(self),
            E::GrassyHeal => 13 + 20 * h.side + 3 * slot(self),
            _ => 11 + 20 * h.side + 3 * slot(self),
        }
    }

    /// Moody's onResidual: a random stat (not accuracy or evasion) below +6 rises by 2, then a
    /// random other one above -6 falls by 1 (each drawn only if there is one to draw).
    fn moody(&mut self, side: usize, pokemon: u8) {
        let stages = self.st(side, pokemon).boosts;
        let up: Vec<usize> = (0..5).filter(|&i| stages[i] < 6).collect();
        let raised = (!up.is_empty()).then(|| up[self.rng.sample(up.len())]);
        let down: Vec<usize> = (0..5)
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
    /// sorts for `WeatherChange`). Otherwise `eachEvent('Weather')` visits the Pokémon in speed
    /// order, sandstorm taking 1/16 of max HP from all but Rock, Ground and Steel types, then
    /// `eachEvent('Update')` sorts again. Returns true if the battle ended.
    pub(super) fn weather_residual(&mut self) -> bool {
        self.field.weather_turns -= 1;
        if self.field.weather_turns == 0 {
            self.field.weather = Weather::None;
            self.weather_change();
            return false;
        }
        // Rain's and sun's FieldResidual always run eachEvent('Weather') (which ends with an
        // Update); sandstorm's and snow's only while their weather is in effect (not under Cloud
        // Nine).
        let effective = self.weather();
        if !matches!(self.field.weather, Weather::Rain | Weather::Sun) && effective == Weather::None
        {
            return self.faint_messages(true);
        }
        let (order, n) = self.each_event();
        if effective == Weather::Sand {
            for &(side, pokemon) in &order[..n] {
                let mon = self.mon(side, pokemon);
                let types = self.types(side, pokemon);
                // spreadDamage's runStatusImmunity('sandstorm') for a Pokémon with HP: the type
                // check, then the Immunity event (see Battle::immunity_event). Dig's and Dive's
                // onImmunity: underground or underwater, no sandstorm.
                let type_immune = Dex::get().type_chart.immune_to_effect("sandstorm", &types);
                if mon.hp > 0 && !type_immune {
                    self.immunity_event((side, pokemon));
                }
                let mon = self.mon(side, pokemon);
                let hidden = matches!(self.semi_invulnerable(side, pokemon), Some("dig" | "dive"));
                // Sand Force's, Sand Rush's, Sand Veil's and Overcoat's onImmunity too.
                let immune = type_immune
                    || matches!(
                        self.ability(side, pokemon),
                        Ability::SandForce
                            | Ability::SandRush
                            | Ability::SandVeil
                            | Ability::Overcoat
                    );
                if !immune && !hidden {
                    let damage = (u32::from(mon.max_hp()) / 16).max(1);
                    self.deal_damage(side, pokemon, damage);
                }
            }
        }
        // Solar Power's and Dry Skin's onWeather: 1/8 of max HP lost in sun; Dry Skin's heals
        // 1/8 in rain, Rain Dish's 1/16 in rain, Ice Body's 1/16 in snow.
        for &(side, pokemon) in &order[..n] {
            let max_hp = u32::from(self.mon(side, pokemon).max_hp());
            match (effective, self.ability(side, pokemon)) {
                (Weather::Sun, Ability::SolarPower | Ability::DrySkin) => {
                    self.deal_damage(side, pokemon, (max_hp / 8).max(1));
                }
                (Weather::Rain, Ability::DrySkin) => {
                    self.heal(side, pokemon, max_hp / 8);
                }
                (Weather::Rain, Ability::RainDish) | (Weather::Snow, Ability::IceBody) => {
                    self.heal(side, pokemon, max_hp / 16);
                }
                _ => {}
            }
        }
        self.update();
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
        ResidualEffect::Octolock => "octolock",
        ResidualEffect::LockOn => "lockon",
        ResidualEffect::Electrify => "electrify",
        ResidualEffect::MagnetRise => "magnetrise",
        ResidualEffect::TwoTurn => "twoturnmove",
        ResidualEffect::ChargeMove => "chargemove",
        ResidualEffect::LockedMove => "lockedmove",
        ResidualEffect::Uproar => "uproar",
        other => unreachable!("{other:?} is not a volatile's"),
    };
    volatile_code(id)
}

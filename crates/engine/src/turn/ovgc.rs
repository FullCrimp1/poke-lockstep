//! A player's observation as openVGCengine's network reads it ([`poke_lockstep_api::ovgc::OvgcObs`],
//! their `engine-obs` crate at observation version 6), for a search that evaluates with that
//! network. Written from their encoder's source (MIT); Champions only: open team sheets, no
//! Terastallization, Z-Moves or Dynamax, HP shown to the opponent in percent rounded down.
//!
//! The history of recent events is not in the battle's state: [`Battle::apply_recording`] reports
//! a step's events as their engine records them (engine-core's turn.rs: a Move event when a move
//! is used, aimed after the action at the first Pokémon it damaged; a can't-move event when a
//! move action used none; Switch for every switch-in but the leads'; Faint when a faint is
//! processed), through a recorder that is off (and costs a check) otherwise.

use std::cell::RefCell;

use poke_lockstep_api::ovgc::{
    OvgcEvent, OvgcHistory, OvgcObs, ROSTER, TYPE_IDS, event, field as f, id, mon as m,
};
use poke_lockstep_api::{Battle as _, Choice, ChoiceError, Player};

use super::*;
use crate::dex::{BOOST_NAMES, MoveId};

/// A move action being recorded: its user, where its events start, and the first Pokémon it
/// damaged.
struct Scope {
    user: (u8, u8),
    start: usize,
    first_hit: Option<(u8, u8)>,
}

#[derive(Default)]
struct Recorder {
    events: Vec<OvgcEvent>,
    scopes: Vec<Scope>,
}

thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
}

fn record(f: impl FnOnce(&mut Recorder)) {
    RECORDER.with(|r| {
        if let Some(rec) = r.borrow_mut().as_mut() {
            f(rec);
        }
    });
}

/// A Move event's subject for Struggle (others are the move's dex index plus one).
const STRUGGLE_EVENT: u16 = u16::MAX;

fn who(side: usize, pokemon: u8) -> Option<(u8, u8)> {
    Some((side as u8, pokemon))
}

impl Battle {
    /// [`poke_lockstep_api::Battle::apply`] (or `apply_legal` with `checked` false), adding the step's
    /// events to `history`.
    pub fn apply_recording(
        &mut self,
        choices: [Option<&Choice>; 2],
        history: &mut OvgcHistory,
        checked: bool,
    ) -> Result<(), ChoiceError> {
        RECORDER.with(|r| *r.borrow_mut() = Some(Recorder::default()));
        let result = if checked {
            self.apply(choices)
        } else {
            self.apply_legal(choices);
            Ok(())
        };
        let rec = RECORDER.with(|r| r.borrow_mut().take()).unwrap_or_default();
        if result.is_ok() {
            for e in rec.events {
                history.push(e);
            }
        }
        result
    }

    /// A move action begins (runMove).
    pub(super) fn ovgc_action_start(&self, side: usize, user: u8) {
        record(|r| {
            let start = r.events.len();
            r.scopes.push(Scope {
                user: (side as u8, user),
                start,
                first_hit: None,
            });
        });
    }

    /// The action's move is used (after its PP is spent, before it resolves).
    pub(super) fn ovgc_move_used(&self, side: usize, user: u8, data: &MoveData) {
        record(|r| {
            // Struggle is not in the dex's move list.
            let move_id = match Dex::get().move_id(&data.id) {
                Some(m) => m.index() as u16 + 1,
                None if data.id == "struggle" => STRUGGLE_EVENT,
                None => 0,
            };
            r.events.push(OvgcEvent {
                kind: event::MOVE,
                actor: who(side, user),
                target: None,
                subject: move_id,
                outcome: 1,
            })
        });
    }

    /// The action's move damaged `target` (its HP or its Substitute).
    pub(super) fn ovgc_hit(&self, (side, pokemon): (usize, u8)) {
        record(|r| {
            if let Some(scope) = r.scopes.last_mut()
                && scope.first_hit.is_none()
            {
                scope.first_hit = who(side, pokemon);
            }
        });
    }

    /// The move action ends: its Move event takes the first Pokémon it damaged as target, or a
    /// can't-move event stands for the move it never used.
    pub(super) fn ovgc_action_end(&self) {
        record(|r| {
            let Some(scope) = r.scopes.pop() else { return };
            let actor = Some(scope.user);
            match r.events[scope.start..]
                .iter_mut()
                .find(|e| e.kind == event::MOVE && e.actor == actor)
            {
                Some(e) => e.target = scope.first_hit,
                None => r.events.push(OvgcEvent {
                    kind: event::MOVE,
                    actor,
                    target: scope.first_hit,
                    subject: 0,
                    outcome: -1,
                }),
            }
        });
    }

    /// `incoming` switched in for `outgoing` in `slot` (not a Pokémon Revival Blessing brings back
    /// in place, which their engine does not record).
    pub(super) fn ovgc_switch(&self, side: usize, slot: usize, incoming: u8, outgoing: u8) {
        if incoming == outgoing {
            return;
        }
        record(|r| {
            r.events.push(OvgcEvent {
                kind: event::SWITCH,
                actor: who(side, incoming),
                target: who(side, outgoing),
                subject: slot as u16,
                outcome: 0,
            })
        });
    }

    /// A faint is processed.
    pub(super) fn ovgc_faint(&self, side: usize, pokemon: u8) {
        record(|r| {
            r.events.push(OvgcEvent {
                kind: event::FAINT,
                actor: who(side, pokemon),
                target: None,
                subject: 0,
                outcome: 0,
            })
        });
    }

    /// `me`'s observation (0 for player 1) after `history`.
    pub fn ovgc_observation(&self, me: usize, history: &OvgcHistory) -> OvgcObs {
        let dex = Dex::get();
        let dump = self.dump();
        let mut o = OvgcObs {
            turn: u32::from(self.turn),
            ..OvgcObs::default()
        };

        // The field.
        let weather = self.weather();
        o.field[f::WEATHER
            + match weather {
                Weather::None => 0,
                Weather::Sun => 1,
                Weather::Rain => 2,
                Weather::Sand => 3,
                Weather::Snow => 4,
            }] = 1.0;
        if weather != Weather::None {
            o.field[f::WEATHER_TURNS] = f32::from(self.field.weather_turns) / 8.0;
        }
        o.field[f::TERRAIN
            + match self.field.terrain {
                Terrain::None => 0,
                Terrain::Electric => 1,
                Terrain::Grassy => 2,
                Terrain::Misty => 3,
                Terrain::Psychic => 4,
            }] = 1.0;
        o.field[f::TERRAIN_TURNS] = f32::from(self.field.terrain_turns) / 8.0;
        o.field[f::TRICK_ROOM_TURNS] = f32::from(self.field.trick_room) / 5.0;
        o.field[f::GRAVITY_TURNS] = f32::from(self.field.gravity) / 5.0;
        // Their counter is the turns completed: ours (Showdown's) less one, except at a switch
        // after the turn's end (the residual has run, nothing is left queued), where Showdown has
        // not moved on yet.
        let completed = match self.phase {
            Phase::Switch { .. } if self.queue.is_empty() => self.turn,
            Phase::Ended { .. } => self.turn,
            _ => self.turn.saturating_sub(1),
        };
        o.field[f::TURN] = f32::from(completed.min(30)) / 30.0;
        for (side, base) in [(me, f::MY_SIDE), (1 - me, f::FOE_SIDE)] {
            let s = &self.sides[side];
            o.field[base] = f32::from(s.reflect) / 8.0;
            o.field[base + 1] = f32::from(s.light_screen) / 8.0;
            o.field[base + 2] = f32::from(s.aurora_veil) / 8.0;
            o.field[base + 3] = f32::from(s.tailwind) / 4.0;
            o.field[base + 4] = f32::from(u8::from(s.mega_used));
            o.field[base + 5] = f32::from(u8::from(
                s.slot_conditions[..self.active_per_side()]
                    .iter()
                    .any(|c| c.healing_wish),
            ));
        }
        let player = if me == 0 { Player::P1 } else { Player::P2 };
        o.field[f::DECISION
            + match self.decision() {
                poke_lockstep_api::Decision::Switch { .. } if self.decision().needs(player) => 1,
                poke_lockstep_api::Decision::Switch { .. } => 2,
                _ => 0,
            }] = 1.0;
        o.field[f::FORMAT] = 1.0; // Champions, their format 0.

        // The Pokémon: the observer's six, then the opponent's, in team order.
        for side in [me, 1 - me] {
            let s = &self.sides[side];
            let mine = side == me;
            for r in 0..ROSTER.min(usize::from(s.team_size)) {
                let token = if mine { r } else { ROSTER + r };
                let (ids, feats) = (&mut o.ids[token], &mut o.mon_features[token]);
                let sheet = &self.sheet.sides[side][r];
                let index = r as u8;
                let pokemon = &s.team[r];
                let brought = s.in_battle().any(|i| i == index);
                let live = brought && (mine || s.seen >> r & 1 != 0);
                feats[m::IS_MINE] = f32::from(u8::from(mine));
                let item = pokemon.item();
                feats[m::HOLDS_ITEM] = f32::from(u8::from(item.is_some()));
                ids[id::ITEM] = item.map_or(String::new(), |i| dex.item(i).id.clone());
                if !live {
                    // As the team sheet shows it.
                    let species = dex.species(sheet.species);
                    ids[id::SPECIES] = species.id.clone();
                    ids[id::ABILITY] = sheet.ability.showdown_id().to_string();
                    for (k, mv) in sheet.moves.iter().enumerate() {
                        ids[id::MOVES + k] =
                            mv.map_or(String::new(), |mv| dex.move_data(mv).id.clone());
                    }
                    for (k, t) in species.types.iter().take(2).enumerate() {
                        ids[id::TYPES + k] = type_id(*t).to_string();
                    }
                    feats[m::HP] = 1.0;
                    feats[m::STATUS] = 1.0;
                    feats[m::CAN_MEGA] = f32::from(u8::from(sheet.mega.is_some() && !s.mega_used));
                    continue;
                }
                let Some(d) = dump.sides[side].pokemon.get(&index) else {
                    continue;
                };
                ids[id::SPECIES] = d.species.clone();
                // Their engine empties a Gastro Acid target's ability.
                let gastro =
                    (active_now(self, side, index)) && self.st(side, index).volatiles.gastro_acid();
                ids[id::ABILITY] = if gastro {
                    String::new()
                } else {
                    d.ability.clone()
                };
                for (k, mv) in self.moves_of(side, index).iter().enumerate() {
                    ids[id::MOVES + k] =
                        mv.map_or(String::new(), |mv| dex.move_data(mv).id.clone());
                }
                // Their types keep their places (one a move removed is empty) and leave out an
                // added type.
                for (k, t) in self.ovgc_types(side, index).iter().enumerate() {
                    ids[id::TYPES + k] = t.map_or(String::new(), |t| type_id(t).to_string());
                }
                feats[m::IN_BATTLE] = 1.0;
                let active =
                    [0, 1].map(|k| k < self.active_per_side() && s.active[k] == Some(index));
                feats[m::ACTIVE_A] = f32::from(u8::from(active[0]));
                feats[m::ACTIVE_B] = f32::from(u8::from(active[1]));
                let fainted = pokemon.hp == 0;
                feats[m::FAINTED] = f32::from(u8::from(fainted));
                let max_hp = pokemon.max_hp().max(1);
                feats[m::HP] = if mine {
                    f32::from(pokemon.hp) / f32::from(max_hp)
                } else if pokemon.hp == 0 {
                    0.0
                } else {
                    // Shown in percent, rounded down but never to 0 (`shown_hp`).
                    ((u32::from(pokemon.hp) * 100 / u32::from(max_hp)).max(1)) as f32 / 100.0
                };
                // A fainted Pokémon keeps its status in theirs (ours until it is replaced).
                let status = match pokemon.status {
                    Status::Burn => 1,
                    Status::Freeze => 2,
                    Status::Paralysis => 3,
                    Status::Poison => 4,
                    Status::Toxic => 5,
                    Status::Sleep => 6,
                    _ => 0,
                };
                feats[m::STATUS + status] = 1.0;
                if status == 5 {
                    feats[m::TOXIC_STAGE] = f32::from(pokemon.toxic_stage()) / 15.0;
                }
                for (k, name) in BOOST_NAMES.iter().enumerate() {
                    feats[m::BOOSTS + k] =
                        f32::from(d.boosts.get(*name).copied().unwrap_or(0)) / 6.0;
                }
                feats[m::MEGA_ACTIVE] = f32::from(u8::from(pokemon.mega_evolved()));
                feats[m::CAN_MEGA] = f32::from(u8::from(
                    sheet.mega.is_some() && !s.mega_used && !pokemon.mega_evolved(),
                ));
                if (active[0] || active[1]) && !fainted {
                    let st = self.st(side, index);
                    let has = |v: &str| f32::from(u8::from(d.volatiles.contains_key(v)));
                    feats[m::TURNS_ACTIVE] = f32::from(st.turns_active.min(5)) / 5.0;
                    feats[m::CONFUSED] = has("confusion");
                    feats[m::TAUNTED] = has("taunt");
                    feats[m::ENCORED] = has("encore");
                    feats[m::DISABLED] = has("disable");
                    feats[m::SUBSTITUTE] = has("substitute");
                    feats[m::PROTECT_STREAK] = has("stall");
                    feats[m::PERISH] = d
                        .volatiles
                        .get("perishsong")
                        .and_then(|v| v.get("duration"))
                        .map_or(0.0, |&n| n.min(3) as f32 / 4.0);
                    feats[m::YAWN] = has("yawn");
                    feats[m::PARTIALLY_TRAPPED] = has("partiallytrapped");
                    feats[m::CHARGING] = has("twoturnmove");
                    feats[m::MUST_RECHARGE] = has("mustrecharge");
                    feats[m::CHOICE_LOCKED] = has("choicelock");
                    feats[m::THROAT_CHOPPED] = has("throatchop");
                    feats[m::HEAL_BLOCKED] = has("healblock");
                    feats[m::STOCKPILE] = d
                        .volatiles
                        .get("stockpile")
                        .and_then(|v| v.get("layers"))
                        .map_or(0.0, |&n| n as f32 / 3.0);
                }
                if mine {
                    feats[m::STATS] = f32::from(max_hp) / 300.0;
                    for k in 0..5 {
                        feats[m::STATS + 1 + k] =
                            self.stored_stat(side, index, stat::ATK + k) as f32 / 250.0;
                    }
                    // Over the move's own maximum, also for Transform's copies (which have 5).
                    let moves = self.moves_of(side, index);
                    for (k, pp) in d.pp.iter().enumerate().take(4) {
                        if let Some(mv) = moves[k] {
                            let data = dex.move_data(mv);
                            let max = crate::calc::champions_max_pp(data.pp, data.no_pp_boosts);
                            feats[m::PP + k] = f32::from(*pp) / f32::from(max.max(1));
                        }
                    }
                }
            }
        }
        // The events, oldest first and right-aligned, in the observer's tokens.
        let token = |p: Option<(u8, u8)>| {
            p.map_or(-1, |(s, i)| {
                i32::from(i)
                    + if usize::from(s) == me {
                        0
                    } else {
                        ROSTER as i32
                    }
            })
        };
        let events = history.events();
        let start = poke_lockstep_api::ovgc::HISTORY - events.len();
        for (k, e) in events.iter().enumerate() {
            let row = &mut o.history[start + k];
            row[0] = i32::from(e.kind);
            row[1] = token(e.actor);
            row[2] = token(e.target);
            row[4] = if e.kind == event::SWITCH {
                i32::from(e.subject)
            } else {
                i32::from(e.outcome)
            };
            if e.kind == event::MOVE && e.subject == STRUGGLE_EVENT {
                o.history_moves[start + k] = "struggle".into();
            } else if e.kind == event::MOVE && e.subject != 0 {
                o.history_moves[start + k] = dex.move_data(MoveId::new(e.subject - 1)).id.clone();
            }
        }
        o
    }
}

impl Battle {
    /// The types as their engine keeps them: the species' (or those a move set) in place, one a
    /// move removed (Double Shock's) empty, without an added type (Forest's Curse).
    fn ovgc_types(&self, side: usize, pokemon: u8) -> [Option<Type>; 2] {
        let state = self.st(side, pokemon);
        let species = &Dex::get()
            .species(self.species_in(state, side, pokemon))
            .types;
        let set: Vec<Type> = state
            .set_types
            .iter()
            .filter(|&&t| t != 0)
            .map(|&t| Type::ALL[usize::from(t - 1)])
            .collect();
        let base: &[Type] = if set.is_empty() { species } else { &set };
        std::array::from_fn(|k| {
            base.get(k)
                .copied()
                .filter(|&t| u32::from(state.removed_types) & (1 << t as u32) == 0)
        })
    }
}

fn active_now(b: &Battle, side: usize, pokemon: u8) -> bool {
    b.slot_of(side, pokemon).is_some()
}

/// Our type's Showdown id (theirs has Stellar between Steel and Water, so by name).
fn type_id(t: Type) -> &'static str {
    match t {
        Type::Water => "water",
        t => TYPE_IDS[t as usize],
    }
}

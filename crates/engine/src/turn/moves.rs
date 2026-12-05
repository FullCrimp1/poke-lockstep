//! Running moves: BeforeMove, `runMove`, `useMove` and what follows them.

use super::*;

impl Battle {
    /// Sheer Force's onModifyMove: a move with secondaries (but not one with
    /// `hasSheerForceBoost`) loses them and gets `hasSheerForce`, which also skips its
    /// AfterMoveSecondary and AfterMoveSecondarySelf events (Life Orb, Shell Bell) and the
    /// moves' own `!move.hasSheerForce` effects.
    /// It is decided once, at ModifyMove (see [`Battle::move_sheer_force`]): a Mummy that takes
    /// the ability away mid-move leaves the move as it was, but the events' skips also ask that
    /// the user still have Sheer Force.
    pub(super) fn sheer_force(&self, _side: usize, _user: u8, _data: &MoveData) -> bool {
        self.move_sheer_force
    }

    /// Whether Sheer Force's onModifyMove applies to the move as it is used.
    fn sheer_force_applies(&self, side: usize, user: u8, data: &MoveData) -> bool {
        self.has_ability(side, user, Ability::SheerForce)
            && !data.effects.secondaries.is_empty()
            && !has_sheer_force_boost(data)
    }

    /// Whether the move makes contact: its flag (a physical Shell Side Arm's onModifyMove adds
    /// it; Long Reach's removes it).
    pub(super) fn makes_contact(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        physical: bool,
    ) -> bool {
        (data.flags.has("contact") || data.script == Script::ShellSideArm && physical)
            && !self.has_ability(side, user, Ability::LongReach)
    }

    /// Whether the move now in use gets past a Substitute: its `bypasssub` flag (a Stalwart
    /// user's gets one), or it infiltrates.
    pub(super) fn bypasses_sub(&self, side: usize, user: u8, data: &MoveData) -> bool {
        data.flags.has("bypasssub")
            || self.infiltrator & !Battle::BYPASS_SUB == pokemon_code(side, user)
    }

    /// Whether the move now in use infiltrates a target on `target_side`: from an Infiltrator
    /// user, at a foe (a Safeguard check `!target.isAlly(source)`).
    pub(super) fn infiltrates(&self, source: (usize, u8), target_side: usize) -> bool {
        self.infiltrator == pokemon_code(source.0, source.1) && source.0 != target_side
    }

    /// `runEvent('BeforeMove')`: the user's handlers, its foes' Imprison and Gravity's, sorted
    /// up front (ties draw), then run in order until one stops the move. Returns whether the
    /// Pokémon may move.
    pub(super) fn before_move(&mut self, side: usize, user: u8, data: &MoveData) -> bool {
        use BeforeMove as B;
        let state = self.st(side, user);
        let (volatiles, locks, speed) = (state.volatiles, state.volatiles.locks, state.speed);
        let status = self.mon(side, user).status;
        let mut handlers: Handlers<BeforeMove> = Handlers::new();
        // Each pushed if present, in this order (`handler` with the user's cached speed).
        let mut push = |present: bool, priority: i16, sub_order: u8, effect: BeforeMove| {
            if present {
                handlers.push(Handler::new(priority, speed, sub_order, effect));
            }
        };
        push(
            volatiles.glaive_rush(),
            100,
            sub_order::CONDITION,
            B::GlaiveRush,
        );
        push(
            volatiles.one_turn.has(OneTurn::CHILLY_RECEPTION),
            100,
            sub_order::CONDITION,
            B::ChillyReception,
        );
        push(
            volatiles.must_recharge > 0,
            11,
            sub_order::CONDITION,
            B::MustRecharge,
        );
        push(status == Status::Sleep, 10, sub_order::STATUS, B::Sleep);
        push(status == Status::Freeze, 10, sub_order::STATUS, B::Freeze);
        push(
            volatiles.one_turn.has(OneTurn::FLINCH),
            8,
            sub_order::CONDITION,
            B::Flinch,
        );
        push(locks.disable() > 0, 7, sub_order::CONDITION, B::Disable);
        push(
            locks.throat_chop() > 0,
            6,
            sub_order::CONDITION,
            B::ThroatChop,
        );
        push(
            locks.heal_block() > 0,
            6,
            sub_order::CONDITION,
            B::HealBlock,
        );
        push(locks.taunt() > 0, 5, sub_order::CONDITION, B::Taunt);
        push(
            volatiles.confusion > 0,
            3,
            sub_order::CONDITION,
            B::Confusion,
        );
        push(
            volatiles.assorted.attract() != 0,
            2,
            sub_order::CONDITION,
            B::Attract,
        );
        push(
            status == Status::Paralysis,
            1,
            sub_order::STATUS,
            B::Paralysis,
        );
        push(
            volatiles.assorted.choice_lock().is_some(),
            0,
            sub_order::CONDITION,
            B::ChoiceLock,
        );
        if self.field.gravity > 0 {
            handlers.push(self.gravity_handler(6, B::Gravity));
        }
        for foe_slot in 0..self.active_per_side() {
            if let Some(p) = self.sides[1 - side].active[foe_slot]
                && !self.mon(1 - side, p).fainted()
                && self.st(1 - side, p).volatiles.locks.imprison()
            {
                handlers.push(self.handler(
                    (1 - side, p),
                    4,
                    sub_order::CONDITION,
                    B::Imprison(1 - side, p),
                ));
            }
        }
        self.sort_handlers(&mut handlers);
        // Gravity's onBeforeMove runs (see `Field::gravity_ran`).
        self.field.gravity_ran |= self.field.gravity > 0;
        for &h in &handlers {
            let stops = match h.effect {
                // glaiverush's: the drawback ends. Chilly Reception's does nothing here.
                B::GlaiveRush => {
                    self.st_mut(side, user).volatiles.set_glaive_rush(false);
                    false
                }
                B::ChillyReception => false,
                // mustrecharge's: the recharge turn ends here.
                B::MustRecharge => {
                    self.st_mut(side, user).volatiles.must_recharge = 0;
                    true
                }
                // slp's: the Pokémon wakes when its counter runs out (Early Bird counts twice);
                // until then it can only use a move usable asleep (Sleep Talk, Snore), and the
                // other handlers still run.
                B::Sleep => {
                    let ticks = 1 + u8::from(self.has_ability(side, user, Ability::EarlyBird));
                    let mon = self.mon_mut(side, user);
                    mon.status_time = mon.status_time.saturating_sub(ticks);
                    if mon.status_time == 0 {
                        self.clear_status(side, user);
                        false
                    } else {
                        !matches!(data.script, Script::SleepTalk | Script::Snore)
                    }
                }
                // frz's: a defrosting move skips the thaw roll, except Burn Up from a user that
                // is not Fire.
                B::Freeze => {
                    if !data.flags.has("defrost")
                        || data.id == "burnup" && !self.types(side, user).contains(&Type::Fire)
                    {
                        let mon = self.mon_mut(side, user);
                        mon.status_time = mon.status_time.saturating_sub(1);
                        // Champions: thaws after 3 turns at most, or 1 time in 4 before that.
                        if mon.status_time == 0 || self.rng.chance(1, 4) {
                            self.clear_status(side, user);
                            false
                        } else {
                            true
                        }
                    } else {
                        false
                    }
                }
                // flinch's: it cannot move; runEvent('Flinch'): Steadfast raises Speed.
                B::Flinch => {
                    if self.ability(side, user) == Ability::Steadfast {
                        let mut raise = [0; 7];
                        raise[4] = 1;
                        self.boost_by((side, user), &raise, None, BoostCause::Other);
                    }
                    true
                }
                B::Disable => {
                    // Champions: a move that cannot be used twice in a row is exempt.
                    let locks = self.st(side, user).volatiles.locks;
                    let slot = locks.disable_slot();
                    let disabled = if locks.disable_called() {
                        self.st(side, user).called_move
                    } else if locks.disable_gone() {
                        None
                    } else {
                        self.moves_of(side, user)[usize::from(slot)]
                    };
                    disabled.is_some_and(|m| Dex::get().move_data(m).id == data.id)
                        && !data.flags.has("cantusetwice")
                }
                B::ThroatChop => data.flags.has("sound"),
                B::HealBlock => data.flags.has("heal"),
                B::Taunt => data.category == Category::Status,
                B::Gravity => data.flags.has("gravity"),
                B::Imprison(s, p) => data.id != "struggle" && self.knows_move(s, p, &data.id),
                B::Confusion => self.confusion_before_move(side, user),
                // attract's: immobilized by love half the time.
                B::Attract => self.rng.chance(1, 2),
                // Champions: fully paralysed 1 time in 8.
                B::Paralysis => self.rng.chance(1, 8),
                // choicelock's: it ends without a Choice item; otherwise a move other than the
                // locked one fails, unless the item is suppressed (Struggle aside).
                B::ChoiceLock => {
                    let lock = volatiles.assorted.choice_lock().expect("gathered");
                    if !self.held_item(side, user).is_choice() {
                        self.st_mut(side, user)
                            .volatiles
                            .assorted
                            .set_choice_lock(None);
                        false
                    } else if self.item(side, user).is_choice() && data.id != "struggle" {
                        let locked = match lock {
                            STRUGGLE => Some("struggle"),
                            slot if slot < STRUGGLE => self.moves_of(side, user)[usize::from(slot)]
                                .map(|m| Dex::get().move_data(m).id.as_str()),
                            _ => None,
                        };
                        locked != Some(data.id.as_str())
                    } else {
                        false
                    }
                }
            };
            if stops {
                return false;
            }
        }
        true
    }

    /// confusion's onBeforeMove: the counter runs down; while it lasts, the Pokémon hits itself
    /// a third of the time (a typeless 40-power physical hit), which stops the move.
    fn confusion_before_move(&mut self, side: usize, user: u8) -> bool {
        let volatiles = &mut self.st_mut(side, user).volatiles;
        volatiles.confusion -= 1;
        if volatiles.confusion == 0 || !self.rng.chance(33, 100) {
            return false;
        }
        // calculateStat for Attack, then Defense, each with ModifyBoost. Confusion makes the
        // Pokémon its own `activeTarget` first, so Unaware's handlers ignore nothing.
        self.unaware_ties((side, user));
        self.unaware_ties((side, user));
        let boosts = self.st(side, user).boosts;
        let roll = self.rng.random(16);
        let sheet = self.sheet(side, user);
        // calculateStat: Wonder Room swaps the defenses' values (not their stages).
        let defense = self.stored_stat(side, user, self.wonder_room_stat(stat::DEF));
        let damage = calc::confusion_damage(
            sheet.level,
            calc::boosted_stat(self.stored_stat(side, user, stat::ATK), boosts[0]),
            calc::boosted_stat(defense, boosts[1]),
            40,
            roll,
        );
        self.move_damage(side, user, damage, Some((side, user)), false);
        true
    }

    /// Beat Up's onModifyMove and basePowerCallback: one hit for the user and for each other
    /// party member that has neither fainted nor a status, in team-list order, each with power
    /// 5 + its set species' base Attack / 10. All zeros for other moves.
    pub(super) fn beat_up_powers(&self, side: usize, user: u8, data: &MoveData) -> [u8; MAX_TEAM] {
        let mut powers = [0; MAX_TEAM];
        if data.script != Script::BeatUp {
            return powers;
        }
        let members = self.sides[side].in_battle().filter(|&p| {
            let mon = self.mon(side, p);
            p == user || !mon.fainted() && mon.status == Status::None
        });
        for (power, p) in powers.iter_mut().zip(members) {
            // The set's species: a transformed user counts as itself (and a Mega Evolved one
            // as its base forme).
            let base_attack = Dex::get().species(self.sheet(side, p).species).base_stats[stat::ATK];
            *power = (5 + base_attack / 10) as u8;
        }
        powers
    }

    /// `deductPP` on the Pokémon's `lastMove`: up to `amount`, never below 0. Returns the PP cut
    /// (none without a last move from a move slot, or with that move out of PP).
    pub(super) fn deduct_last_move_pp(&mut self, side: usize, pokemon: u8, amount: u8) -> u8 {
        let Some(slot) = self
            .st(side, pokemon)
            .volatiles
            .locks
            .last_move()
            .filter(|&slot| slot < STRUGGLE)
        else {
            return 0;
        };
        let pp = self.pp_mut(side, pokemon, slot);
        let cut = (*pp).min(amount);
        *pp -= cut;
        cut
    }

    /// Record the user's `moveThisTurnResult`, if it is still on the field.
    pub(super) fn set_move_result(&mut self, side: usize, pokemon: u8, result: MoveResult) {
        if let Some(slot) = self.slot_of(side, pokemon) {
            self.sides[side].slots[slot].set_move_result(result);
        }
    }

    /// `queue.willAct`: another move or switch is still to come this turn.
    pub(super) fn will_act(&self) -> bool {
        self.queue.iter().any(|a| {
            matches!(
                a.kind,
                ActionKind::Move | ActionKind::Switch | ActionKind::InstaSwitch
            )
        })
    }

    /// `queue.willMove`: the Pokémon has not fainted and still has a move to use this turn.
    pub(super) fn will_move(&self, side: usize, pokemon: u8) -> bool {
        self.queued_move(side, pokemon).is_some()
    }

    /// Where in the queue the action `queue.willMove` finds is.
    pub(super) fn queued_move_index(&self, side: usize, pokemon: u8) -> Option<usize> {
        if self.mon(side, pokemon).fainted() {
            return None;
        }
        self.queue.iter().position(|a| {
            a.kind == ActionKind::Move && usize::from(a.side) == side && a.pokemon == pokemon
        })
    }

    /// Protean's and Libero's onPrepareHit, once per switch-in (`ability_state`): the user's
    /// type becomes the move's, unless it already is that type alone; not for a bounced move, a
    /// future move or a move that calls another.
    fn protean(&mut self, action: &Action, data: &MoveData, move_type: Option<Type>) {
        let (side, user) = (usize::from(action.side), action.pokemon);
        if matches!(self.ability(side, user), Ability::Protean | Ability::Libero)
            && self.st(side, user).ability_state == 0
            && !action.has(Action::BOUNCED)
            && !data.flags.has("futuremove")
            && !matches!(data.script, Script::SleepTalk | Script::Copycat)
            && let Some(t) = move_type
            && self.types(side, user).to_vec() != [t]
        {
            self.set_types(side, user, &[t]);
            self.st_mut(side, user).ability_state = 1;
        }
    }

    /// Ally Switch's onPrepareHit, `addVolatile('allyswitch')`: a first use starts the counter at
    /// 3; a use while it lasts succeeds 1 time in the counter (which then triples, up to 729)
    /// and drops the volatile on failure. Either way that leaves 2 turns.
    pub(super) fn ally_switch_prepare(&mut self, side: usize, pokemon: u8) -> bool {
        let power = self.st(side, pokemon).volatiles.ally_switch_power;
        let success = power == 0 || self.rng.chance(1, 3u32.pow(u32::from(power)));
        let volatiles = &mut self.st_mut(side, pokemon).volatiles;
        if success {
            volatiles.ally_switch_power = (power + 1).min(6);
            volatiles.ally_switch_duration = 2;
        } else {
            volatiles.ally_switch_power = 0;
            volatiles.ally_switch_duration = 0;
        }
        success
    }

    /// Ally Switch's onHit: `swapPosition` with the ally, unless there is none or it has
    /// fainted. Everything a Pokémon carries on the field moves with it.
    pub(super) fn ally_switch(&mut self, side: usize, pokemon: u8) {
        if self.active_per_side() == 1 {
            return;
        }
        let slot = self.slot_of(side, pokemon).expect("the user is active");
        let other = 1 - slot;
        let Some(ally) = self.sides[side].active[other] else {
            return;
        };
        if self.mon(side, ally).fainted() {
            return;
        }
        let s = &mut self.sides[side];
        s.swap_active(slot, other);
        s.slots.swap(slot, other);
        s.switch_order.swap(slot, other);
        s.ability_order.swap(slot, other);
        s.brought.swap(slot, other);
        // runEvent('Swap') for the ally, then the user: Healing Wish's onSwap.
        self.healing_wish_swap(side, ally, true);
        self.healing_wish_swap(side, pokemon, true);
    }

    /// The move `queue.willMove` finds: the one the Pokémon will still use this turn, unless it
    /// has fainted.
    pub(super) fn queued_move(&self, side: usize, pokemon: u8) -> Option<(&'static MoveData, i8)> {
        if self.mon(side, pokemon).fainted() {
            return None;
        }
        self.queue
            .iter()
            .find(|a| {
                a.kind == ActionKind::Move && usize::from(a.side) == side && a.pokemon == pokemon
            })
            .map(|a| (self.aimed_move_data(&a), a.priority))
    }

    /// `newlySwitched`: the active Pokémon switched in since the turn began.
    pub(super) fn newly_switched(&self, side: usize, pokemon: u8) -> bool {
        (0..self.active_per_side()).any(|slot| {
            self.sides[side].active[slot] == Some(pokemon)
                && self.sides[side].switch_order[slot] >= self.turn_switch_count
        })
    }

    /// `runEvent('StallMove')`: with a `stall` counter, succeed 1 time in the counter, and drop
    /// the counter on failure.
    pub(super) fn stall_move(&mut self, side: usize, pokemon: u8) -> bool {
        let power = self.st(side, pokemon).volatiles.stall_power();
        if power == 0 {
            return true;
        }
        let success = self.rng.chance(1, 3u32.pow(u32::from(power)));
        if !success {
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.set_stall_power(0);
            volatiles.set_stall_duration(0);
        }
        success
    }

    /// The type of a move as used (`ModifyType`): typeless Struggle (`None`, onModifyMove: no
    /// immunity, effectiveness or STAB), the move's own changes, the user's ability's (priority
    /// -1), then Electrify's (-2).
    pub(super) fn move_type(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        struggle: bool,
    ) -> Option<Type> {
        let own = self.own_move_type(side, user, data, struggle);
        let move_type = match self.ability(side, user) {
            _ if own.is_none() => own,
            Ability::LiquidVoice if data.flags.has("sound") => Some(Type::Water),
            ability => match type_changer(ability) {
                Some(t)
                    if own == Some(Type::Normal) && !NO_MODIFY_TYPE.contains(&data.id.as_str()) =>
                {
                    Some(t)
                }
                _ => own,
            },
        };
        // Electrify's onModifyType: any move but Struggle is Electric.
        if self.st(side, user).volatiles.assorted.electrify() && !struggle {
            Some(Type::Electric)
        } else {
            move_type
        }
    }

    /// Whether an -ate ability changed the move's type (`typeChangerBoosted`), which earns it
    /// 4915/4096 power even if Electrify then changed it again.
    pub(super) fn type_changer_boosted(&self, side: usize, user: u8, data: &MoveData) -> bool {
        let struggle = data.id == "struggle";
        type_changer(self.ability(side, user)).is_some()
            && self.own_move_type(side, user, data, struggle) == Some(Type::Normal)
            && !NO_MODIFY_TYPE.contains(&data.id.as_str())
    }

    /// The move's type after its own onModifyType.
    pub(super) fn own_move_type(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        struggle: bool,
    ) -> Option<Type> {
        if struggle {
            None
        } else if data.script == Script::RagingBull {
            // onModifyType: a Paldean Tauros's own type.
            Some(
                match Dex::get()
                    .species(self.species_of(side, user))
                    .name
                    .as_str()
                {
                    "Tauros-Paldea-Combat" => Type::Fighting,
                    "Tauros-Paldea-Blaze" => Type::Fire,
                    "Tauros-Paldea-Aqua" => Type::Water,
                    _ => data.move_type,
                },
            )
        } else if data.script == Script::AuraWheel {
            // onModifyType: Dark from Morpeko-Hangry.
            Some(
                if Dex::get().species(self.species_of(side, user)).name == "Morpeko-Hangry" {
                    Type::Dark
                } else {
                    data.move_type
                },
            )
        } else if data.script == Script::TerrainPulse && self.move_user_grounded(side, user) {
            // onModifyType: the terrain's type.
            Some(match self.field.terrain {
                Terrain::Electric => Type::Electric,
                Terrain::Grassy => Type::Grass,
                Terrain::Misty => Type::Fairy,
                Terrain::Psychic => Type::Psychic,
                Terrain::None => data.move_type,
            })
        } else if data.script == Script::WeatherBall {
            // onModifyType: the weather's type.
            Some(match self.move_weather() {
                Weather::Sun => Type::Fire,
                Weather::Rain => Type::Water,
                Weather::Sand => Type::Rock,
                Weather::Snow => Type::Ice,
                Weather::None => data.move_type,
            })
        } else {
            Some(data.move_type)
        }
    }

    /// `runMove` + `useMoveInner` + `trySpreadMoveHit`.
    pub(super) fn run_move(&mut self, action: Action) {
        let side = usize::from(action.side);
        let user = action.pokemon;
        let data = self.move_data(side, user, action.move_slot);
        let struggle = action.move_slot == STRUGGLE;
        let state = self.st_mut(side, user);
        state.active_move_actions = state.active_move_actions.saturating_add(1);
        // setActiveMove (before BeforeMove): the user is `activePokemon`.
        self.active_pokemon = pokemon_code(side, user);
        // getTarget: Snipe Shot keeps to its original target while it is still on the field (and
        // not commanding: the champions mod), as does any move of a Stalwart Pokémon.
        let original = action.original_target.checked_sub(1).map(|code| {
            let code = usize::from(code);
            (code / MAX_TEAM, (code % MAX_TEAM) as u8)
        });
        let target = match original {
            Some((s, p))
                if (data.script == Script::SnipeShot
                    || self.has_ability(side, user, Ability::Stalwart))
                    && self.slot_of(s, p).is_some()
                    && !self.mon(s, p).fainted()
                    && !self.commanding(s, p) =>
            {
                Some((s, p))
            }
            // A Curse resolved as targeting its user still does, if a Ghost type now.
            _ if action.has(Action::SELF_CURSE) && data.script == Script::Curse => {
                Some((side, user))
            }
            _ => self.get_target(side, user, self.aimed_move_data(&action), action.target),
        };

        // BeforeMove: a Pokémon that cannot move (full paralysis, sleep, freeze) spends no PP.
        // Its false counts as a failed move; mustrecharge's null does not.
        let recharging = self.st(side, user).volatiles.must_recharge > 0;
        let can_move = self.before_move(side, user, data);
        // MoveAborted, for a Pokémon that cannot move: Charge's, twoturnmove's and Destiny Bond's
        // handlers (all its own conditions) tie, which draws a shuffle.
        if !can_move {
            let volatiles = &self.st(side, user).volatiles;
            let present = [
                volatiles.assorted.charge(),
                volatiles.charging.two_turn() > 0,
                volatiles.lingering.destiny_bond(),
            ];
            self.tie_draw(present.iter().filter(|&&h| h).count());
        }
        // Destiny Bond ends when the Pokémon tries another move (its onBeforeMove, priority -1,
        // after every other handler) or cannot move at all (onMoveAborted).
        if !can_move || data.script != Script::DestinyBond {
            self.st_mut(side, user)
                .volatiles
                .lingering
                .set_destiny_bond(false);
        }
        // Charge's onMoveAborted: an Electric move that cannot be used still ends it.
        if !can_move && data.move_type == Type::Electric && data.script != Script::Charge {
            self.st_mut(side, user).volatiles.assorted.set_charge(false);
        }
        // twoturnmove's onMoveAborted: the charge is lost.
        if !can_move {
            self.st_mut(side, user).volatiles.charging = Default::default();
        }
        if !can_move {
            // mustrecharge's onBeforeMove returns null; the others false.
            let result = if recharging {
                MoveResult::None
            } else {
                MoveResult::Failure
            };
            self.set_move_result(side, user, result);
            return;
        }
        // Focus Punch's beforeMoveCallback: a Pokémon that lost its focus cannot move (a failure,
        // spending no PP).
        if data.script == Script::FocusPunch && self.st(side, user).volatiles.lost_focus() {
            self.set_move_result(side, user, MoveResult::Failure);
            return;
        }
        // A move the Pokémon is locked into (the second turn of a two-turn move, a rampage or an
        // uproar) costs no PP.
        let volatiles = &self.st(side, user).volatiles;
        let locked = volatiles.charging.two_turn() > 0 || volatiles.rampage.lock_slot().is_some();

        // PP is spent before anything else can fail; with none left (an instructed move used its
        // last PP), the Pokémon cannot move. Struggle and the recharge turn have no move slot to
        // spend PP from.
        if action.move_slot < 4 && !locked {
            // deductPP marks the slot used (Last Resort), even with no PP left.
            let state = self.st_mut(side, user);
            state.set_moves_used(state.moves_used() | 1 << action.move_slot);
        }
        // deductPP finds no slot for a move the Pokémon does not know (an instructed move a
        // calling move had used): it cannot move, after BeforeMove has run.
        if action.move_slot == CALLED && !locked {
            self.set_move_result(side, user, MoveResult::Failure);
            return;
        }
        if action.move_slot < 4 && !locked {
            let pp = self.pp_mut(side, user, action.move_slot);
            if *pp == 0 {
                self.set_move_result(side, user, MoveResult::Failure);
                return;
            }
            *pp -= 1;
        }
        // moveUsed: the move becomes the Pokémon's `lastMove`, even if it goes on to fail. Encore,
        // Disable and Instruct name it by id, so a called move going on (Dig from Copycat) is
        // the user's own slot if it knows the move.
        let last_slot = if action.move_slot == CALLED {
            let called = self.st(side, user).called_move;
            self.moves_of(side, user)
                .iter()
                .position(|&m| called.is_some() && m == called)
                .map_or(CALLED, |i| i as u8)
        } else {
            action.move_slot
        };
        let locks = &mut self.st_mut(side, user).volatiles.locks;
        locks.set_last_move(last_slot);
        locks.set_last_move_target(action.target);
        self.ovgc_move_used(side, user, data);
        let (data, result) = self.use_move(&action, data, target, struggle, false, None);
        // No move is infiltrating any more. (It still ignores abilities until clearActiveMove,
        // after phazing.)
        self.infiltrator = 0;
        self.protect_pierced = 0;
        // clearActiveMove at the end of the action: the move used becomes `battle.lastMove`.
        self.last_move = if data.id == "struggle" {
            LastMove::Struggle
        } else {
            data.move_id.map_or(LastMove::None, LastMove::Move)
        };
        // AfterMove: Spit Up's stockpile goes; Charge ends after an Electric move; Beak Blast's
        // volatile goes; lockedmove ends on its last turn; every live White Herb holder checks
        // its stages (onAnyAfterMove). The handlers are sorted first: Charge's and lockedmove's
        // tie, as do equally fast White Herb holders. runEvent gathers them only while
        // the user or the move's target is active (Healing Wish's fainted user: none, no sort).
        let gathers = !self.mon(side, user).fainted()
            || target
                .is_some_and(|(s, p)| self.slot_of(s, p).is_some() && !self.mon(s, p).fainted());
        if gathers && let Some(slot) = self.slot_of(side, user) {
            #[derive(Clone, Copy)]
            enum AfterMove {
                LockedMove,
                Charge,
                WaitingItem((usize, u8), ItemEffect),
                Opportunist((usize, u8)),
            }
            let volatiles = self.sides[side].slots[slot].volatiles;
            let mut handlers: Handlers<AfterMove> = Handlers::new();
            if volatiles.rampage.locked() > 0 {
                handlers.push(self.handler(
                    (side, user),
                    0,
                    sub_order::CONDITION,
                    AfterMove::LockedMove,
                ));
            }
            if volatiles.assorted.charge() {
                handlers.push(self.handler(
                    (side, user),
                    0,
                    sub_order::CONDITION,
                    AfterMove::Charge,
                ));
            }
            // Few Pokémon hold White Herb or have Opportunist: gather each kind only if one
            // does (the same handlers, in the same order).
            let (mut waiting, mut opportunist) = (false, false);
            for (s, p) in (0..2).flat_map(|s| self.live_actives(s)) {
                waiting |= matches!(
                    self.held_item(s, p),
                    ItemEffect::WhiteHerb | ItemEffect::MirrorHerb
                );
                opportunist |= self.st(s, p).ability == Ability::Opportunist;
            }
            if waiting {
                handlers.extend(self.waiting_item_handlers(AfterMove::WaitingItem));
            }
            if opportunist {
                handlers.extend(self.opportunist_handlers(AfterMove::Opportunist));
            }
            self.sort_handlers(&mut handlers);
            for &h in &handlers {
                match h.effect {
                    AfterMove::LockedMove => {
                        if self.st(side, user).volatiles.rampage.locked() == 1 {
                            self.end_locked_move(side, user);
                        }
                    }
                    AfterMove::Charge => {}
                    AfterMove::WaitingItem((s, p), ItemEffect::MirrorHerb) => {
                        self.mirror_herb((s, p), (side, user));
                    }
                    AfterMove::WaitingItem((s, p), _) => self.white_herb(s, p),
                    AfterMove::Opportunist(holder) => self.opportunist_copy(holder),
                }
            }
        }
        if data.script == Script::SpitUp {
            self.end_stockpile(side, user);
        }
        if data.script == Script::BeakBlast && self.slot_of(side, user).is_some() {
            self.st_mut(side, user)
                .volatiles
                .one_turn
                .remove(OneTurn::BEAK_BLAST);
        }
        if self.move_type(side, user, data, struggle) == Some(Type::Electric)
            && data.script != Script::Charge
            && self.slot_of(side, user).is_some()
        {
            self.st_mut(side, user).volatiles.assorted.set_charge(false);
        }
        self.set_move_result(side, user, result);

        // End of runMove.
        if self.faint_messages(true) {
            return;
        }
        self.check_win(None);
    }

    /// `useMove` / `useMoveInner` for `action`'s move (`data`) at `target`: `ModifyMove`, then the
    /// move's attempt and hits, then `MoveFail`. Returns the move that ended up used (a move Sleep
    /// Talk called), which `AfterMove` sees, and whether it failed (`moveThisTurnResult`).
    pub(super) fn use_move(
        &mut self,
        action: &Action,
        data: &'static MoveData,
        mut target: Option<(usize, u8)>,
        struggle: bool,
        called_by_sleep_talk: bool,
        caller_slot: Option<u8>,
    ) -> (&'static MoveData, MoveResult) {
        let side = usize::from(action.side);
        let user = action.pokemon;
        // useMoveInner's setActiveMove: the user is `activePokemon` (a Magic Bounce holder for
        // the move it bounces back; nothing restores the original user afterwards).
        self.active_pokemon = pokemon_code(side, user);
        // `lastMoveUsed`: this move, with the type ModifyType gives it (Conversion 2 reads it).
        if self.slot_of(side, user).is_some() {
            let used_type = self
                .move_type(side, user, data, struggle)
                .map_or(ActiveState::TYPELESS, |t| t as u8 + 1);
            self.st_mut(side, user).last_used_type = used_type;
        }
        let mut used_data = data;
        // useMoveInner's Pressure PP comes from the move's slot, or the calling move's for a
        // called move; a locked move's later turns (lockedmove as the source) pay none.
        let volatiles = &self.st(side, user).volatiles;
        let locked = volatiles.charging.two_turn() > 0
            && volatiles.charging.slot() == Some(action.move_slot)
            || volatiles.rampage.lock_slot().is_some();
        let pressure_slot =
            caller_slot.or((action.move_slot < STRUGGLE && !locked).then_some(action.move_slot));
        // Shell Side Arm's onModifyMove: physical if the damage formula's first steps give more with
        // Attack against Defense (boosts included) than Special Attack against Special Defense; a
        // coin flip on a tie. Physical also makes contact.
        let mut physical = data.category == Category::Physical;
        if data.script == Script::ShellSideArm
            && let Some((s, p)) = target
        {
            // getStat(unmodified): under Wonder Room, the defenses' values with the other's stage.
            let stat = |b: &Battle, (s, p): (usize, u8), i: usize| {
                u64::from(calc::boosted_stat(
                    b.stored_stat(s, p, i),
                    b.st(s, p).boosts[b.wonder_room_stat(i) - 1],
                ))
            };
            let level = u64::from(self.sheet(side, user).level);
            let base = 2 * level / 5 + 2;
            let hit = |attack: u64, defense: u64| base * 90 * attack / defense / 50;
            let physical_damage = hit(
                stat(self, (side, user), stat::ATK),
                stat(self, (s, p), stat::DEF),
            );
            let special_damage = hit(
                stat(self, (side, user), stat::SPA),
                stat(self, (s, p), stat::SPD),
            );
            physical = physical_damage > special_damage
                || physical_damage == special_damage && self.rng.chance(1, 2);
        }
        // Curse's onModifyMove: a Ghost type's Curse with no target (aimed at its own position
        // after Ally Switch) or aimed at its ally goes at a random foe instead (`randomNormal`),
        // drawn now and again after the other ModifyMove handlers.
        let curse_at_ally = data.script == Script::Curse
            && data.target != MoveTarget::SelfTarget
            && target.is_none_or(|t| t.0 == side && t != (side, user));
        if curse_at_ally {
            target = self.random_target(side, user, MoveTarget::RandomNormal);
        }
        // Stance Change's onModifyMove (priority 1, first): an Aegislash (not transformed) takes
        // its Blade forme for an attack and its Shield forme for King's Shield.
        if self.ability(side, user) == Ability::StanceChange
            && self.st(side, user).transform.species.is_none()
            && (data.category != Category::Status || data.id == "kingsshield")
        {
            let dex = Dex::get();
            if dex.species(self.species_of(side, user)).base_species == "Aegislash" {
                let forme = if data.id == "kingsshield" {
                    "aegislash"
                } else {
                    "aegislashblade"
                };
                let forme = dex
                    .species_id(forme)
                    .expect("Aegislash's formes are in the dex");
                if self.species_of(side, user) != forme {
                    self.forme_change(side, user, forme);
                }
            }
        }
        // frz's onModifyMove (a status handler, first): a defrosting move thaws its frozen user.
        if data.flags.has("defrost") && self.mon(side, user).status == Status::Freeze {
            self.clear_status(side, user);
        }
        // ModifyMove: Throat Chop's and Heal Block's handlers tie, which draws a shuffle; so do
        // Gravity's and Wonder Room's (field conditions) while both have run or neither has.
        // Throat Chop stops a sound move, Heal Block a healing move and Gravity a `gravity` move
        // (moves used directly were stopped at BeforeMove already: these are called ones). The
        // first to stop it ends the event, so the handlers after it (Gravity's or Wonder Room's,
        // and every ability's and item's) do not run; with the move gone (false), its target
        // type no longer matches, so useMoveInner draws a random foe before giving up.
        #[derive(Clone, Copy, PartialEq)]
        enum Modify {
            ThroatChop,
            HealBlock,
            Gravity,
            WonderRoom,
        }
        let stopped = {
            let locks = self.st(side, user).volatiles.locks;
            let mut handlers: Handlers<Modify> = [
                (locks.throat_chop() > 0, Modify::ThroatChop),
                (locks.heal_block() > 0, Modify::HealBlock),
            ]
            .into_iter()
            .filter(|&(on, _)| on)
            .map(|(_, m)| self.handler((side, user), 0, sub_order::CONDITION, m))
            .collect();
            if self.field.gravity > 0 {
                handlers.push(self.gravity_handler(0, Modify::Gravity));
            }
            if self.field.wonder_room > 0 {
                handlers.push(self.wonder_room_handler(0, Modify::WonderRoom));
            }
            self.sort_handlers(&mut handlers);
            let mut stopped = false;
            for &h in &handlers {
                stopped = match h.effect {
                    Modify::ThroatChop => data.flags.has("sound"),
                    Modify::HealBlock => data.flags.has("heal"),
                    Modify::Gravity => {
                        self.field.gravity_ran = true;
                        data.flags.has("gravity")
                    }
                    Modify::WonderRoom => {
                        self.field.wonder_room_ran = true;
                        false
                    }
                };
                if stopped {
                    break;
                }
            }
            stopped
        };
        // ModifyType and ModifyMove read the user's grounding now (Terrain Pulse), before
        // Protean or Libero changes its type.
        let grounded = self.grounded(side, user);
        self.move_facts.set_user_grounded(grounded);
        // The abilities' ModifyMove handlers, unless a condition's stopped the move: Sheer Force's.
        self.move_sheer_force = !stopped && self.sheer_force_applies(side, user, data);
        // Stench's onModifyMove (an ability's, priority -1) and King's Rock's (an item's): see
        // `kings_rock` in spread_move_hit.
        self.move_stench_flinch = !stopped
            && (self.item(side, user) == ItemEffect::KingsRock
                || self.ability(side, user) == Ability::Stench);
        if stopped {
            self.random_foe(side, user);
        } else if curse_at_ally {
            target = self.random_target(side, user, MoveTarget::RandomNormal);
        }

        // Whether the move failed (`moveThisTurnResult === false`, which a move stopped by
        // Protect or the guards does not count as).
        // Whether the move reached trySpreadMoveHit, and whether it hit anything there: a move
        // that got that far and hit nothing fails (onMoveFail).
        let mut tried = false;
        let mut hit_any = false;
        // Parental Bond's onPrepareHit made the move hit twice (`multihit`).
        let mut parental_bond = false;
        // A move that does not fail can still leave `moveThisTurnResult` null (a NOT_FAIL or a
        // null from TryMove), or take a called move's result.
        let mut neither = false;
        let mut called_result = None;
        let failed = 'used: {
            // A ModifyMove handler stopped the move (see above).
            if stopped {
                break 'used true;
            }
            // Mold Breaker's onModifyMove: the move ignores the others' breakable abilities.
            if self.has_ability(side, user, Ability::MoldBreaker) {
                self.ability_breaker = pokemon_code(side, user);
            }
            // Infiltrator's onModifyMove: the move infiltrates. The champions mod's Stalwart's
            // (Showdown fa76963dc): the move gets past Substitutes (`flags.bypasssub`).
            if self.has_ability(side, user, Ability::Infiltrator) {
                self.infiltrator = pokemon_code(side, user);
            } else if self.has_ability(side, user, Ability::Stalwart) {
                self.infiltrator = pokemon_code(side, user) | Battle::BYPASS_SUB;
            }
            // The Choice item's onModifyMove adds choicelock, whose onStart records the move
            // (the first move used, as a called move finds the lock already there; a bounced
            // move adds none).
            if self.item(side, user).is_choice()
                && !action.has(Action::BOUNCED)
                && self
                    .st(side, user)
                    .volatiles
                    .assorted
                    .choice_lock()
                    .is_none()
            {
                let slot = if struggle {
                    STRUGGLE
                } else if action.move_slot < STRUGGLE {
                    action.move_slot
                } else {
                    Assorted::CHOICE_GONE
                };
                // addVolatile('choicelock'): its Immunity and TryAddVolatile events, whose
                // sorts can draw (nothing stops it).
                self.immunity_event((side, user));
                self.try_add_volatile_abilities((side, user), "choicelock");
                self.st_mut(side, user)
                    .volatiles
                    .assorted
                    .set_choice_lock(Some(slot));
                self.reconcile_volatile_order();
            }
            let Some(mut target) = target else {
                break 'used true;
            };
            // Metal Burst's onModifyTarget: the position of the last foe that hit the user.
            if data.script == Script::MetalBurst
                && let Some(hit) = self.st(side, user).last_foe_hit()
            {
                let (s, position) = slot_from_code(hit.slot());
                if let Some(p) = self.sides[s].active[position] {
                    target = (s, p);
                }
            }
            // setActiveMove: the move's own target (the user for a move on itself or its allies).
            self.active_target =
                if matches!(data.target, MoveTarget::SelfTarget | MoveTarget::Allies) {
                    pokemon_code(side, user)
                } else {
                    pokemon_code(target.0, target.1)
                };
            // Moves on a side or the whole field go through tryMoveHit: no accuracy check, no
            // hit loop.
            if matches!(
                data.target,
                MoveTarget::AllySide | MoveTarget::AllyTeam | MoveTarget::All | MoveTarget::FoeSide
            ) {
                // Pressure's targets: the foes for a move on the whole field, or with
                // `mustpressure` (the hazards, Imprison) also on their side.
                if data.target == MoveTarget::All || data.flags.has("mustpressure") {
                    let foes = self.live_actives(1 - side);
                    self.pressure(side, user, &foes, pressure_slot);
                }
                if !self.try_move_event(side, user, data, target, action.priority, struggle) {
                    break 'used true;
                }
                // Aurora Veil's onTry, before PrepareHit: it needs snow. Wide Guard's and Quick
                // Guard's: something else must still act this turn (so a guard that fails runs
                // no PrepareHit: no Protean or Libero).
                if data.id == "auroraveil" && self.weather() != Weather::Snow {
                    break 'used true;
                }
                if matches!(data.script, Script::WideGuard | Script::QuickGuard) && !self.will_act()
                {
                    break 'used true;
                }
                // runEvent('PrepareHit'): Protean's and Libero's.
                let move_type = self.move_type(side, user, data, struggle);
                self.protean(action, data, move_type);
                // TryHitSide, for a move on a side (on the whole field: TryHitField, which no
                // handler here has): Magic Bounce's onAllyTryHitSide from each live Pokémon on
                // the side of the move's first target (the foe in the first position for a move
                // on the foes' side), sorted first. The first that bounces stops the move, a
                // failure. Sap Sipper's and Soundproof's onAllyTryHitSide are sorted with them
                // (equally fast holders shuffle) but change nothing here: Sap Sipper's acts on
                // a Grass move (none in the pool targets a side), Soundproof's only announces.
                if data.target != MoveTarget::All {
                    let target_side = if data.target == MoveTarget::FoeSide {
                        1 - side
                    } else {
                        side
                    };
                    let mut handlers: Handlers<(usize, u8)> = Handlers::new();
                    for holder in self.live_actives(target_side) {
                        if matches!(
                            self.st(holder.0, holder.1).ability,
                            Ability::MagicBounce | Ability::SapSipper | Ability::Soundproof
                        ) {
                            handlers.push(self.handler(holder, 0, sub_order::ABILITY, holder));
                        }
                    }
                    self.sort_handlers(&mut handlers);
                    // The event's target: the first of the side's active Pokémon, fainted or not
                    // (`foes(true)[0]`, or the user's side's first live Pokémon).
                    let first = if target_side == side {
                        self.live_actives(side).first().copied()
                    } else {
                        self.sides[target_side].active[0].map(|p| (target_side, p))
                    };
                    let bouncer = handlers.into_iter().map(|h| h.effect).find(|&holder| {
                        holder.0 != side
                            && first.is_some_and(|first| self.bounces(action, data, holder, first))
                    });
                    if let Some(holder) = bouncer {
                        self.magic_bounce(action, data, holder);
                        break 'used true;
                    }
                }
                // setWeather and setTerrain fail if it is already up.
                let mut ok = true;
                if let Some(weather) = data.effects.weather {
                    ok &= self.field.weather != weather;
                    self.set_weather(weather, (side, user));
                }
                if let Some(terrain) = data.effects.terrain {
                    ok &= self.field.terrain != terrain;
                    self.set_terrain(terrain, (side, user));
                }
                match data.script {
                    // addSideCondition fails if Tailwind is already up.
                    Script::Tailwind => {
                        ok &= self.sides[side].tailwind == 0;
                        if ok {
                            self.sides[side].tailwind = 4;
                        }
                    }
                    // addSideCondition fails if the condition is already up; Aurora Veil's onTry
                    // also needs snow.
                    Script::Screen => {
                        let weather = self.weather();
                        let s = &mut self.sides[side];
                        let turns = match data.id.as_str() {
                            "reflect" => &mut s.reflect,
                            "lightscreen" => &mut s.light_screen,
                            "auroraveil" if weather == Weather::Snow => &mut s.aurora_veil,
                            "auroraveil" => break 'used true,
                            _ => &mut s.safeguard,
                        };
                        ok &= *turns == 0;
                        if ok {
                            *turns = 5;
                        }
                        // durationCallback: Reflect, Light Screen and Aurora Veil last 8 turns
                        // from a user holding Light Clay.
                        if ok
                            && data.id != "safeguard"
                            && self.item(side, user) == ItemEffect::LightClay
                        {
                            let s = &mut self.sides[side];
                            match data.id.as_str() {
                                "reflect" => s.reflect = 8,
                                "lightscreen" => s.light_screen = 8,
                                _ => s.aurora_veil = 8,
                            }
                        }
                    }
                    // Gravity's onFieldStart: Fly and Bounce end (their move is cancelled), as
                    // does Magnet Rise. It fails while up (no onFieldRestart).
                    Script::Gravity => {
                        ok &= self.field.gravity == 0;
                        if ok {
                            self.field.gravity = 5;
                            self.field.gravity_ran = false;
                            for s in 0..2 {
                                for slot in 0..self.active_per_side() {
                                    let Some(p) = self.sides[s].active[slot] else {
                                        continue;
                                    };
                                    if self.mon(s, p).fainted() {
                                        continue;
                                    }
                                    if matches!(
                                        self.semi_invulnerable(s, p),
                                        Some("fly" | "bounce")
                                    ) {
                                        self.st_mut(s, p).volatiles.charging = Default::default();
                                        self.queue.cancel(s as u8, p);
                                    }
                                    self.st_mut(s, p).volatiles.assorted.set_magnet_rise(0);
                                }
                            }
                        }
                    }
                    // A second Wonder Room or Magic Room ends the first (onFieldRestart).
                    Script::Room => {
                        if data.id == "wonderroom" {
                            self.field.wonder_room_ran = false;
                        }
                        let turns = if data.id == "wonderroom" {
                            &mut self.field.wonder_room
                        } else {
                            &mut self.field.magic_room
                        };
                        *turns = if *turns > 0 { 0 } else { 5 };
                    }
                    // A second Trick Room ends the first (onFieldRestart).
                    Script::TrickRoom => {
                        self.field.trick_room = if self.field.trick_room > 0 { 0 } else { 5 };
                    }
                    // Wide Guard and Quick Guard's onTry: fail if nothing else will act. There is
                    // no stall roll, but onHitSide raises the user's stall counter, even when the
                    // guard was already up (addSideCondition fails without a restart handler, but
                    // onHitSide's success wins).
                    Script::WideGuard | Script::QuickGuard if self.will_act() => {
                        let guards = &mut self.sides[side];
                        if data.script == Script::WideGuard {
                            guards.wide_guard = true;
                        } else {
                            guards.quick_guard = true;
                        }
                        self.add_volatile((side, user), "stall", (side, user));
                    }
                    Script::WideGuard | Script::QuickGuard => ok = false,
                    // Haze's onHitField: every active Pokémon's stat stages return to 0.
                    Script::Haze => {
                        for s in 0..2 {
                            for slot in 0..self.active_per_side() {
                                let p = self.active(s, slot);
                                if !self.mon(s, p).fainted() {
                                    self.st_mut(s, p).boosts = [0; 7];
                                }
                            }
                        }
                    }
                    // addPseudoWeather: Fairy Lock lasts 2 turns, and fails if already up.
                    Script::FairyLock => {
                        ok &= self.field.fairy_lock == 0;
                        if ok {
                            self.field.fairy_lock = 2;
                        }
                    }
                    // Perish Song's onHitField: every active Pokémon without it gets it (one at 0
                    // HP fails quietly); fails only if all already had it.
                    Script::PerishSong => {
                        let mut any = false;
                        let move_type = self.move_type(side, user, data, struggle);
                        for s in 0..2 {
                            for slot in 0..self.active_per_side() {
                                let p = self.active(s, slot);
                                // A semi-invulnerable Pokémon is missed (but counts).
                                if self.misses_invulnerable(side, user, data, (s, p)) {
                                    any = true;
                                    continue;
                                }
                                // Each Pokémon's TryHit (see field_move_try_hit): Psychic
                                // Terrain or its ability may stop a Perish Song; its null
                                // counts.
                                if !self.mon(s, p).fainted()
                                    && self.field_move_try_hit(action, data, move_type, (s, p))
                                {
                                    any = true;
                                    continue;
                                }
                                if !self.mon(s, p).fainted()
                                    && self.st(s, p).volatiles.lingering.perish_song() == 0
                                {
                                    any = true;
                                    self.add_volatile((s, p), "perishsong", (side, user));
                                }
                            }
                        }
                        ok &= any;
                    }
                    // addSideCondition on the foes' side: fails if the hazard is up and can take
                    // no more layers.
                    Script::Hazard => {
                        let hazard = Hazard::from_showdown(&data.id).expect("a hazard move");
                        ok &= self.sides[1 - side].hazards.add(hazard);
                    }
                    // Magnetic Flux's onHitSide: each Pokémon with HP on the user's side (the user
                    // too) with Plus or Minus gets +1 Defense and Special Defense; it fails if
                    // none rises.
                    Script::MagneticFlux => {
                        let targets: Vec<(usize, u8)> = self
                            .live_actives(side)
                            .into_iter()
                            .filter(|&(s, p)| {
                                self.has_ability(s, p, Ability::Plus)
                                    || self.has_ability(s, p, Ability::Minus)
                            })
                            .collect();
                        let mut raised = false;
                        for t in targets {
                            let mut boosts = [0; 7];
                            boosts[stat::DEF - 1] = 1;
                            boosts[stat::SPD - 1] = 1;
                            raised |= self.boost(t, &boosts, (side, user)).unwrap_or(false);
                        }
                        ok &= raised;
                    }
                    // Teatime's onHitField: every active Pokémon holding a berry (suppressed or
                    // not) that is not out of reach and whose TryHit lets the move through (see
                    // field_move_try_hit) eats it (eatItem(true): no TryEatItem). With none it
                    // returns NOT_FAIL, which leaves moveThisTurnResult null.
                    Script::Teatime => {
                        let actives: Vec<(usize, u8)> = (0..2)
                            .flat_map(|s| {
                                let sides = &self.sides;
                                (0..self.active_per_side())
                                    .filter_map(move |slot| sides[s].active[slot].map(|p| (s, p)))
                            })
                            .collect();
                        let eaters: Vec<(usize, u8)> = actives
                            .into_iter()
                            .filter(|&(s, p)| {
                                !self.mon(s, p).fainted()
                                    && !self.misses_invulnerable(side, user, data, (s, p))
                            })
                            .collect();
                        let move_type = self.move_type(side, user, data, struggle);
                        let mut fed = Vec::new();
                        for (s, p) in eaters {
                            let stopped = self.field_move_try_hit(action, data, move_type, (s, p));
                            if !stopped && matches!(self.held_item(s, p), ItemEffect::Berry(_)) {
                                fed.push((s, p));
                            }
                        }
                        let eaters = fed;
                        if eaters.is_empty() {
                            neither = true;
                        }
                        for (s, p) in eaters {
                            self.eat_item(s, p, true);
                        }
                    }
                    // Court Change's onHitField: the sides swap Tailwind, the screens, Safeguard
                    // and the hazards (with their turns and layers); fails if there were none.
                    Script::CourtChange => {
                        let [a, b] = &mut self.sides;
                        let mut any = false;
                        for (x, y) in [
                            (&mut a.tailwind, &mut b.tailwind),
                            (&mut a.reflect, &mut b.reflect),
                            (&mut a.light_screen, &mut b.light_screen),
                            (&mut a.aurora_veil, &mut b.aurora_veil),
                            (&mut a.safeguard, &mut b.safeguard),
                        ] {
                            any |= *x > 0 || *y > 0;
                            std::mem::swap(x, y);
                        }
                        any |= !a.hazards.is_empty() || !b.hazards.is_empty();
                        std::mem::swap(&mut a.hazards, &mut b.hazards);
                        ok &= any;
                    }
                    // Heal Bell's onHit: cures every Pokémon on the team with HP left, except an
                    // active ally (not the user) whose Soundproof or Good as Gold works (Mold
                    // Breaker overrides them; a benched Pokémon's ability is ignored); fails if
                    // none was cured.
                    Script::HealBell => {
                        let team: Vec<u8> = self.sides[side].in_battle().collect();
                        let mut cured = false;
                        for pokemon in team {
                            if pokemon != user
                                && matches!(
                                    self.breakable_ability(side, pokemon),
                                    Ability::Soundproof | Ability::GoodAsGold
                                )
                            {
                                continue;
                            }
                            cured |= self.clear_status(side, pokemon);
                        }
                        ok &= cured;
                    }
                    _ => {}
                }
                // Chilly Reception's selfSwitch: with someone to switch in the move succeeds
                // whether or not the snow started (combineResults), and the user switches out.
                if data.script == Script::ChillyReception {
                    // (Not from a commanded Dondozo.)
                    let commanded = self.st(side, user).volatiles.lingering.commanded() != 0;
                    ok |= !self.bench(side).is_empty() && !commanded;
                    if ok && self.mon(side, user).hp > 0 && !commanded {
                        self.mon_mut(side, user).set_switch_flag(true);
                    }
                }
                break 'used !ok;
            }
            // ModifyMove: Expanding Force in Psychic Terrain hits all foes. Showdown re-picks the
            // target after the move's own and the global ModifyMove, each a random foe.
            let target_kind = if data.script == Script::ExpandingForce
                && self.field.terrain == Terrain::Psychic
                && self.grounded(side, user)
            {
                self.random_foe(side, user);
                self.random_foe(side, user);
                MoveTarget::AllAdjacentFoes
            } else if action.has(Action::SELF_CURSE) && data.script == Script::Curse {
                MoveTarget::SelfTarget
            } else {
                data.target
            };
            let targets = self.move_targets(side, user, data, target_kind, target);
            // useMoveInner's `target` from here on: the last target, after redirection.
            let last_target = targets.last().copied();
            // Pressure's targets: the move's, or the foes for a `mustpressure` move (Imprison).
            if data.flags.has("mustpressure") {
                let foes = self.live_actives(1 - side);
                self.pressure(side, user, &foes, pressure_slot);
            } else {
                self.pressure(side, user, &targets, pressure_slot);
            }
            // TryMove for a two-turn move: on its second turn the move's volatile goes and it
            // attacks; otherwise it charges (Electro Shot and Meteor Beam raising Special Attack
            // first), unless the weather lets it attack at once. Charging returns null, not a
            // failure.
            if data.script == Script::TwoTurn {
                let charging = self.st(side, user).volatiles.charging;
                if charging.slot() == Some(action.move_slot) {
                    self.st_mut(side, user)
                        .volatiles
                        .charging
                        .set_move(None, 0, 0);
                } else {
                    if matches!(data.id.as_str(), "electroshot" | "meteorbeam") {
                        let mut boosts = [0; 7];
                        boosts[2] = 1;
                        self.boost((side, user), &boosts, (side, user));
                    }
                    let weather = self.move_weather();
                    let at_once = matches!(data.id.as_str(), "solarbeam" | "solarblade")
                        && weather == Weather::Sun
                        || data.id == "electroshot" && weather == Weather::Rain;
                    if !at_once {
                        let duration = if matches!(
                            data.id.as_str(),
                            "fly" | "bounce" | "dig" | "dive" | "phantomforce"
                        ) {
                            2
                        } else {
                            0
                        };
                        // twoturnmove's onStart: `targetLoc` is the location chosen (before any
                        // redirection), `lastMoveTargetLoc`. A called move leaves that as its
                        // caller's if it targets its user; otherwise it is where its target is
                        // now (after Follow Me or Rage Powder), or, with that target fainted
                        // (both foes down), a foe position drawn among all of them
                        // (`foes(true)`; found by engine-all's sweeps).
                        let target_loc = if caller_slot.is_none() {
                            action.target
                        } else if data.target == MoveTarget::SelfTarget {
                            self.loc_of(side, (side, user))
                        } else {
                            let defender = last_target.unwrap_or(target);
                            if self.mon(defender.0, defender.1).fainted() {
                                self.rng.sample(self.active_per_side()) as i8 + 1
                            } else {
                                self.loc_of(side, defender)
                            }
                        };
                        // addVolatile('twoturnmove'), whose onStart adds the move's own volatile:
                        // two TryAddVolatile events (whose sorts can draw; nothing stops these).
                        self.try_add_volatile_abilities((side, user), "twoturnmove");
                        self.try_add_volatile_abilities((side, user), &data.id);
                        let charging = &mut self.st_mut(side, user).volatiles.charging;
                        charging.set_two_turn(2);
                        charging.set_move(Some(action.move_slot), duration, target_loc);
                        // twoturnmove's onStart then runs PrepareHit (Protean, Libero).
                        let move_type = self.move_type(side, user, data, struggle);
                        self.protean(action, data, move_type);
                        neither = true;
                        break 'used false;
                    }
                }
            }
            // TryMove, before the check for targets: Double Shock and Burn Up need a user of
            // their type. Their null does not count as a failed move.
            if data.script == Script::LoseType && !self.types(side, user).contains(&data.move_type)
            {
                neither = true;
                break 'used false;
            }
            // TryMove sees useMoveInner's target by now: the last of the move's targets.
            let try_target = last_target.unwrap_or(target);
            if !self.try_move_event(side, user, data, try_target, action.priority, struggle) {
                break 'used true;
            }
            // Explosion: the user faints on use, even if there is nothing to hit.
            if data.effects.selfdestruct == Some(SelfDestruct::Always) {
                self.faint(side, user);
            }
            if targets.is_empty() {
                break 'used true;
            }
            tried = true;
            // Dragon Darts aims one hit at each of two targets (smartTarget), with no spread
            // penalty, until a target fails a check.
            let mut smart = data.script == Script::DragonDarts && targets.len() > 1;
            let spread = targets.len() > 1 && !smart;
            let move_type = self.move_type(side, user, data, struggle);
            let effects = &data.effects;
            // Parental Bond's onPrepareHit: a damaging, single-hit, single-target move (none
            // with `noparentalbond`, a charge or Future Sight) hits twice.
            parental_bond = self.has_ability(side, user, Ability::ParentalBond)
                && data.category != Category::Status
                && effects.multihit.is_none()
                && data.script != Script::BeatUp
                && !spread
                && !smart
                && !["noparentalbond", "charge", "futuremove"]
                    .iter()
                    .any(|f| data.flags.has(f));
            self.move_multihit =
                effects.multihit.is_some() || data.script == Script::BeatUp || parental_bond;
            let chart = &Dex::get().type_chart;

            // Try: Follow Me and Rage Powder fail in singles.
            if data.script == Script::Redirect && self.active_per_side() == 1 {
                break 'used true;
            }

            // Try: Fake Out only works on the user's first action since switching in.
            if data.script == Script::FirstTurnOnly && self.st(side, user).active_move_actions > 1 {
                break 'used true;
            }

            // Try: Sucker Punch and Upper Hand need the target to be about to use a damaging move
            // (for Upper Hand, one whose own priority is raised). Sucker Punch also fails into a
            // recharge turn (`mustrecharge`), even one whose queued move Champions' Encore has
            // made the damaging move it encored.
            if matches!(data.script, Script::SuckerPunch | Script::UpperHand) {
                let (s, p) = targets[0];
                let recharging = self.st(s, p).volatiles.must_recharge > 0;
                let usable = self.queued_move(s, p).is_some_and(|(m, priority)| {
                    m.category != Category::Status
                        && if data.script == Script::SuckerPunch {
                            !recharging
                        } else {
                            priority > 0
                        }
                });
                if !usable {
                    break 'used true;
                }
            }

            // Try: Stockpile fails at 3 layers, Spit Up and Swallow without any; Magnet Rise
            // fails on a user rooted by Ingrain or grounded by Smack Down.
            let assorted = self.st(side, user).volatiles.assorted;
            let layers = assorted.stockpile().0;
            if data.script == Script::Stockpile && layers >= 3
                || matches!(data.script, Script::SpitUp | Script::Swallow) && layers == 0
                || data.script == Script::MagnetRise
                    && (self.st(side, user).volatiles.lingering.ingrain()
                        || self.st(side, user).volatiles.smack_down())
            {
                break 'used true;
            }
            // Last Resort's onTry: the user needs another move, and to have used each of them since
            // switching in, and Last Resort itself. Aura Wheel's: only Morpeko can use it (null,
            // which fails all the same).
            if data.script == Script::LastResort && !self.last_resort_ready(side, user).1 {
                break 'used true;
            }
            if data.script == Script::AuraWheel
                && Dex::get().species(self.species_of(side, user)).base_species != "Morpeko"
            {
                break 'used true;
            }
            // Belch's onTry: the user must have eaten a berry this battle; Stuff Cheeks': it
            // must hold one (suppressed or not). Poltergeist's: the target must hold an item
            // (suppressed or not).
            if data.script == Script::NeedsItem
                && !if data.id == "belch" {
                    self.mon(side, user).ate_berry()
                } else {
                    matches!(self.held_item(side, user), ItemEffect::Berry(_))
                }
                || data.script == Script::Poltergeist
                    && last_target.is_none_or(|(s, p)| self.mon(s, p).item().is_none())
            {
                break 'used true;
            }
            // Sleep Talk's and Snore's onTry: only while asleep.
            if matches!(data.script, Script::SleepTalk | Script::Snore)
                && self.mon(side, user).status != Status::Sleep
            {
                break 'used true;
            }
            // Sleep Talk's onHit: useMove on one of the user's moves, at random, other than those
            // it cannot call (`nosleeptalk`, two-turn moves), with a random target. The called
            // move's result is the move's (`moveThisTurnResult`), and AfterMove sees it.
            if data.script == Script::SleepTalk {
                let moves = self.moves_of(side, user);
                let callable: Vec<u8> = (0..4u8)
                    .filter(|&slot| {
                        moves[usize::from(slot)].is_some_and(|m| {
                            let flags = &Dex::get().move_data(m).flags;
                            !flags.has("nosleeptalk") && !flags.has("charge")
                        })
                    })
                    .collect();
                if callable.is_empty() {
                    break 'used true;
                }
                let slot = callable[self.rng.sample(callable.len())];
                let called = self.move_data(side, user, slot);
                // getRandomTarget reads the move as written (Curse aims at a foe; its
                // ModifyMove then turns a non-Ghost user's at itself).
                let aim = Dex::get().move_data(moves[usize::from(slot)].expect("a callable move"));
                let called_target = self.called_target(side, user, aim);
                let called_target = if called.target == MoveTarget::SelfTarget {
                    Some((side, user))
                } else {
                    called_target
                };
                let mut called_action = Action {
                    move_slot: slot,
                    target: called_target.map_or(0, |t| self.loc_of(side, t)),
                    ..*action
                };
                called_action.set(Action::AFTER_ROUND, false);
                let (called, result) = self.use_move(
                    &called_action,
                    called,
                    called_target,
                    false,
                    true,
                    Some(action.move_slot),
                );
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Copycat's onHit: useMove on the last move used in the battle (none: nothing
            // happens; a `failcopycat` one fails) at a random target, like Sleep Talk.
            if data.script == Script::Copycat {
                let dex = Dex::get();
                let called = match self.last_move {
                    LastMove::None => {
                        self.calling_move_hit_ends(side, user);
                        break 'used false;
                    }
                    LastMove::Struggle => break 'used true,
                    LastMove::Move(id) => id,
                };
                let called_data = dex.move_data(called);
                if called_data.flags.has("failcopycat") {
                    break 'used true;
                }
                self.st_mut(side, user).called_move = Some(called);
                let called_target = self.called_target(side, user, called_data);
                // A non-Ghost user's Curse turns at itself (ModifyMove, then getRandomTarget for
                // the new target type, which draws nothing).
                let called_data = self.move_data(side, user, CALLED);
                let called_target = if called_data.target == MoveTarget::SelfTarget {
                    Some((side, user))
                } else {
                    called_target
                };
                let mut called_action = Action {
                    move_slot: CALLED,
                    target: called_target.map_or(0, |t| self.loc_of(side, t)),
                    ..*action
                };
                called_action.set(Action::AFTER_ROUND, false);
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    called_target,
                    false,
                    false,
                    Some(action.move_slot),
                );
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Future Sight's onTry: a future move on the target's position (if there is none
            // already) instead of hitting now; its NOT_FAIL is a success.
            if data.script == Script::FutureSight {
                let (s, p) = targets[0];
                let slot = self.slot_of(s, p).expect("targets are active");
                let turn = self.turn + 1;
                let c = &mut self.sides[s].slot_conditions[slot];
                if c.future_source != 0 {
                    break 'used true;
                }
                c.future_source = pokemon_code(side, user);
                c.future_turn = turn;
                break 'used false;
            }
            // Try: Steel Roller fails without a terrain.
            if data.script == Script::SteelRoller && self.field.terrain == Terrain::None {
                break 'used true;
            }
            // Try: Counter and Mirror Coat fail unless a foe's hit of their category landed this
            // turn; Metal Burst and Comeuppance unless the last foe to hit the user did so this
            // turn.
            let state = self.st(side, user);
            if data.script == Script::Counter
                && !(state.volatiles.one_turn.has(counter_volatile(data))
                    && state.volatiles.counter_slot != 0)
                || data.script == Script::MetalBurst
                    && !state.last_foe_hit().is_some_and(|h| h.this_turn())
            {
                break 'used true;
            }
            // Try: Clangorous Soul needs more than a third of the user's HP; No Retreat fails if
            // already used; Rest needs an awake user missing HP.
            let mon = self.mon(side, user);
            if data.script == Script::ClangorousSoul
                && (u32::from(mon.hp) * 100 <= u32::from(mon.max_hp()) * 33 || mon.max_hp() == 1)
                || data.script == Script::NoRetreat && self.st(side, user).volatiles.no_retreat()
                // Rest's onTry: fails if the user is asleep (false), at full HP or has Insomnia
                // (null, which fails all the same).
                || data.script == Script::Rest
                    && (mon.status == Status::Sleep
                        || mon.hp == mon.max_hp()
                        || self.has_ability(side, user, Ability::Insomnia)
                        || self.has_ability(side, user, Ability::VitalSpirit))
            {
                break 'used true;
            }
            // Round's onTry: the first Round still queued, on either side, goes next
            // (prioritizeAction) at double power.
            if data.script == Script::Round {
                // The queued action's own move (Showdown's action.move), which may no longer be in
                // the Pokémon's slots (Transform changes them).
                let next_round = self.queue.iter().position(|a| {
                    a.kind == ActionKind::Move && self.aimed_move_data(&a).script == Script::Round
                });
                if let Some(index) = next_round {
                    let mut next = self.queue.remove(index);
                    next.order = 3;
                    next.set(Action::AFTER_ROUND, true);
                    self.queue.insert(0, next);
                }
            }
            // TryMove: Pollen Puff cannot heal an ally under Heal Block.
            if data.script == Script::PollenPuff
                && targets[0].0 == side
                && self.st(side, user).volatiles.locks.heal_block() > 0
            {
                break 'used true;
            }

            // Fling's onPrepareHit: it fails under Magic Room or Klutz (`ignoringItem(true)`), if the
            // item's TakeItem keeps it (a Mega Stone), or without an item that can be flung;
            // otherwise the user gets `fling`, which throws the item away at the next Update,
            // hit or miss.
            if data.script == Script::Fling {
                let item = self.mon(side, user).item();
                let flung = item.and_then(|id| Dex::get().item(id).fling.as_ref());
                if self.ignoring_item(side, user)
                    || item.is_some_and(|id| self.item_stays_with(id, (side, user)))
                    || flung.is_none()
                {
                    break 'used true;
                }
                // A berry: the user's Cud Chew keeps it (its onEatItem, as a singleEvent).
                if let Some(id) = item
                    && matches!(Dex::get().item(id).effect, ItemEffect::Berry(_))
                    && self.has_ability(side, user, Ability::CudChew)
                {
                    self.cud_chew_keep(side, user, id);
                }
                // addVolatile('fling'): the Immunity event, then TryAddVolatile (nothing stops
                // `fling`, but either sort can draw: an Inner Focus user beside an Aroma Veil
                // ally at the same Speed).
                self.immunity_event((side, user));
                self.try_add_volatile_abilities((side, user), "fling");
                self.st_mut(side, user).volatiles.assorted.set_fling(true);
            }
            // PrepareHit: Protect fails if nothing else will act this turn, or its stall roll fails.
            if data.script == Script::Protect && !(self.will_act() && self.stall_move(side, user)) {
                break 'used true;
            }
            if data.script == Script::AllySwitch && !self.ally_switch_prepare(side, user) {
                break 'used true;
            }
            // Destiny Bond's onPrepareHit: used again while it lasts, it ends instead and fails.
            if data.script == Script::DestinyBond {
                let lingering = &mut self.st_mut(side, user).volatiles.lingering;
                if lingering.destiny_bond() {
                    lingering.set_destiny_bond(false);
                    break 'used true;
                }
            }
            // runEvent('PrepareHit'): Protean's and Libero's.
            self.protean(action, data, move_type);

            // hitStepInvulnerabilityEvent: a semi-invulnerable target is missed (a miss, so a
            // failure if no target is left); it only ends Dragon Darts' smartTarget.
            let mut targets = targets;
            let before = targets.len();
            if data.script == Script::DragonDarts
                && smart
                && targets
                    .iter()
                    .any(|&t| self.misses_invulnerable(side, user, data, t))
            {
                smart = false;
            }
            targets.retain(|&t| !self.misses_invulnerable(side, user, data, t));
            if targets.is_empty() && before > 0 {
                break 'used true;
            }
            // hitStepTryHitEvent, for moves with the `protect` flag. Handlers run by priority, then
            // target order: first Wide Guard (moves aimed at all adjacent Pokémon, however many
            // are left) and Quick Guard (moves with raised priority) on the target's side, then the
            // Protect family, whose variants punish a contact move they block.
            // Psychic Terrain (also TryHit priority 4, for every move) blocks raised-priority
            // moves aimed at grounded foes.
            // Its null counts as a failure; the guards' and Protect's NOT_FAIL does not.
            let mut try_hit_failed = false;
            if self.field.terrain == Terrain::Psychic
                && action.priority > 0
                && data.target != MoveTarget::SelfTarget
            {
                let before = targets.len();
                targets.retain(|&(s, p)| s == side || !self.terrain_grounded(s, p));
                try_hit_failed = targets.len() < before;
                smart &= !try_hit_failed;
            }
            if data.flags.has("protect") {
                let spread_target = matches!(
                    target_kind,
                    MoveTarget::AllAdjacent | MoveTarget::AllAdjacentFoes
                );
                // Piercing Drill's and Unseen Fist's onHitProtect: a contact move gets through
                // the Protect family, Wide Guard and Quick Guard (checkMoveBypassesProtect), for a
                // quarter of the damage.
                let pierces = (self.has_ability(side, user, Ability::PiercingDrill)
                    || self.has_ability(side, user, Ability::UnseenFist))
                    && self.makes_contact(side, user, data, physical);
                let mut pierced = 0u16;
                targets.retain(|&(s, p)| {
                    if self.sides[s].wide_guard && spread_target {
                        if !pierces {
                            return false;
                        }
                        pierced |= 1 << (pokemon_code(s, p) - 1);
                    }
                    if self.sides[s].quick_guard && action.priority > 0 {
                        if !pierces {
                            return false;
                        }
                        pierced |= 1 << (pokemon_code(s, p) - 1);
                    }
                    true
                });
                let mut unprotected = PerTarget::default();
                for (s, p) in targets {
                    let shields = self.st(s, p).volatiles.one_turn;
                    let blocked = shields.has(OneTurn::PROTECT)
                        || shields.has(OneTurn::SPIKY_SHIELD)
                        || shields.has(OneTurn::BANEFUL_BUNKER)
                        // King's Shield lets status moves through.
                        || shields.has(OneTurn::KINGS_SHIELD) && data.category != Category::Status;
                    if blocked && pierces {
                        pierced |= 1 << (pokemon_code(s, p) - 1);
                        unprotected.push((s, p));
                        continue;
                    }
                    // A block also ends Dragon Darts' smartTarget.
                    smart &= !blocked;
                    if !blocked {
                        unprotected.push((s, p));
                    } else if self.makes_contact(side, user, data, physical) {
                        if shields.has(OneTurn::SPIKY_SHIELD) {
                            let damage = (u32::from(self.mon(side, user).max_hp()) / 8).max(1);
                            self.deal_damage(side, user, damage);
                        } else if shields.has(OneTurn::KINGS_SHIELD) {
                            let mut drop = [0; 7];
                            drop[0] = -1;
                            self.boost((side, user), &drop, (s, p));
                        } else if shields.has(OneTurn::BANEFUL_BUNKER) {
                            self.try_set_status((side, user), Status::Poison, (s, p));
                        }
                    }
                }
                targets = unprotected;
                self.protect_pierced |= pierced;
            }
            // The targets' abilities' onTryHit (after the guards and Protect; Magic Bounce's,
            // Sap Sipper's and Overcoat's at priority 1 first, the others at 0: each target has
            // one, so the order between targets changes nothing). Each null is a failure. Magic
            // Bounce sends the move back before the next target's handlers run. Flash Fire's also
            // makes the move sure to hit (`move.accuracy = true`) the targets left.
            let mut kept = PerTarget::default();
            let mut sure_hit = false;
            for (s, p) in targets {
                if (s, p) != (side, user) && self.bounces(action, data, (s, p), (s, p)) {
                    self.magic_bounce(action, data, (s, p));
                    try_hit_failed = true;
                    smart = false;
                    continue;
                }
                let flash_fire = self.breakable_ability(s, p) == Ability::FlashFire
                    && move_type == Some(Type::Fire);
                let absorbed =
                    (s, p) != (side, user) && self.ability_try_hit(side, data, move_type, (s, p));
                if absorbed {
                    try_hit_failed = true;
                    smart = false;
                    sure_hit |= flash_fire;
                } else {
                    kept.push((s, p));
                }
            }
            targets = kept;
            // Sturdy's onTryHit: no one-hit KO (its null is a failure too).
            if effects.ohko.is_some() {
                let before = targets.len();
                targets.retain(|&(s, p)| self.breakable_ability(s, p) != Ability::Sturdy);
                try_hit_failed |= targets.len() < before;
            }
            if targets.is_empty() {
                neither = !try_hit_failed;
                break 'used try_hit_failed;
            }

            // hitStepTypeImmunity (status moves ignore immunity), then hitStepAccuracy. Scrappy's
            // onModifyMove ignores the immunities to Normal and Fighting moves.
            let before = targets.len();
            let mut hit: PerTarget<(usize, u8)> = targets
                .into_iter()
                .filter(|&t| self.run_immunity(side, user, data, move_type, t))
                .collect();
            // Worry Seed's onTryImmunity: not on a Pokémon with Insomnia (suppressed or not).
            if data.id == "worryseed" {
                hit.retain(|&(s, p)| self.st(s, p).ability != Ability::Insomnia);
            }
            // Trick's and Switcheroo's onTryImmunity: not on a Pokémon with Sticky Hold.
            if data.script == Script::ItemSwap {
                hit.retain(|&(s, p)| !self.has_ability(s, p, Ability::StickyHold));
            }
            // hitStepTryImmunity: Endeavor's onTryImmunity needs a target with more HP than the
            // user.
            if data.script == Script::Endeavor {
                let user_hp = self.mon(side, user).hp;
                hit.retain(|&(s, p)| user_hp < self.mon(s, p).hp);
            }
            // hitStepTryImmunity: Leech Seed's onTryImmunity spares Grass types; Octolock's, Mean
            // Look's and Block's (runTrappingImmunity) Ghost types.
            if data.script == Script::LeechSeed {
                hit.retain(|&(s, p)| !self.types(s, p).contains(&Type::Grass));
            }
            if matches!(data.script, Script::Octolock | Script::MeanLook) {
                hit.retain(|&(s, p)| !self.trapping_immune(s, p));
            }
            // Attract's onTryImmunity: only a target of the opposite gender.
            if data.script == Script::Attract {
                use crate::dex::Gender::{Female, Male};
                let user_gender = self.mon(side, user).gender();
                hit.retain(|&(s, p)| {
                    matches!(
                        (self.mon(s, p).gender(), user_gender),
                        (Male, Female) | (Female, Male)
                    )
                });
            }
            // hitStepTryImmunity: Grass types are immune to powder moves used by others.
            if data.flags.has("powder") {
                hit.retain(|&(s, p)| {
                    (s, p) == (side, user) || !chart.immune_to_effect("powder", &self.types(s, p))
                });
            }
            // hitStepTryImmunity: Dark-type foes are immune to a pranksterBoosted move from a
            // user that still has Prankster.
            if action.has(Action::PRANKSTER) && self.has_ability(side, user, Ability::Prankster) {
                hit.retain(|&(s, p)| {
                    s == side || !chart.immune_to_effect("prankster", &self.types(s, p))
                });
            }
            hit.retain(|&(s, p)| self.accuracy_check(side, user, data, physical, (s, p), sure_hit));
            if hit.is_empty() {
                break 'used true;
            }
            // A target that failed a check ends smartTarget: both hits go to the target left.
            smart &= hit.len() == before;

            // hitStepBreakProtect: Feint (which Protect does not block) removes the Protect family
            // and its target side's Wide Guard and Quick Guard, and if it removed anything, the
            // target's stall counter.
            if effects.breaks_protect {
                for &(s, p) in &hit {
                    let volatiles = &mut self.st_mut(s, p).volatiles;
                    let mut broke = volatiles.one_turn.has(OneTurn::PROTECTING);
                    volatiles.one_turn.remove(OneTurn::PROTECTING);
                    let guards = &mut self.sides[s];
                    broke |= guards.wide_guard || guards.quick_guard;
                    guards.wide_guard = false;
                    guards.quick_guard = false;
                    if broke {
                        let volatiles = &mut self.st_mut(s, p).volatiles;
                        volatiles.set_stall_power(0);
                        volatiles.set_stall_duration(0);
                    }
                }
            }

            let used = MoveUse {
                side,
                user,
                data,
                move_type,
                spread,
                after_round: action.has(Action::AFTER_ROUND),
                physical,
                beat_up: self.beat_up_powers(side, user, data),
                parental_bond,
            };
            // hitStepMoveHitLoop: a multi-hit move repeats the whole hit, rolling each time.
            let beat_up_hits = used.beat_up.iter().take_while(|&&power| power > 0).count() as u8;
            // Skill Link's onModifyMove: the most hits, and no accuracy check for each.
            let skill_link = self.has_ability(side, user, Ability::SkillLink);
            let target_hits = match effects.multihit {
                // Beat Up's onModifyMove: one hit per party member it counts.
                None if data.script == Script::BeatUp => beat_up_hits,
                None if used.parental_bond => 2,
                None => 1,
                Some((_, high)) if skill_link => high,
                // Gen 5+: 2, 3, 4 or 5 hits, 35-35-15-15 out of 100.
                Some((2, 5)) => [2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 5, 5, 5]
                    [self.rng.sample(20)],
                Some((low, high)) if low == high => low,
                Some((low, high)) => {
                    self.rng.random_range(u32::from(low), u32::from(high) + 1) as u8
                }
            };
            let mut kept = PerTarget::default();
            let mut dealt = PerTarget::default();
            let mut shielded = PerTarget::default();
            // smartTarget's moveDamage: each hit's damage, in hit order.
            let mut smart_dealt = PerTarget::<Option<u32>>::default();
            let mut total = 0;
            let mut hits = 0u8;
            let mut any_hit = false;
            // A later hit's target turned immune (below), by the move's `ignoreImmunity` as
            // Scrappy's onModifyMove set it.
            let mut immune_break = false;
            let scrappy_at_use = self.has_ability(side, user, Ability::Scrappy);
            for hit_number in 1..=target_hits {
                // A multi-hit move stops once its user is asleep, unless it is usable asleep
                // (`sleepUsable`: Snore, or a move Sleep Talk called).
                if hit_number > 1
                    && self.mon(side, user).status == Status::Sleep
                    && !called_by_sleep_talk
                    && data.script != Script::Snore
                {
                    break;
                }
                if hit.iter().all(|&(s, p)| self.mon(s, p).hp == 0) {
                    break;
                }
                // Population Bomb checks accuracy again for every hit after the first.
                if effects.multiaccuracy
                    && !skill_link
                    && hit_number > 1
                    && !self.multi_accuracy_check(side, user, data, physical, hit[0], sure_hit)
                {
                    break;
                }
                let aimed = if smart && hit.len() > 1 {
                    &hit[usize::from(hit_number - 1)..usize::from(hit_number)]
                } else {
                    &hit[..]
                };
                // getDamage's runImmunity, on every hit (hitStepTypeImmunity checked the first,
                // with no draws either way): a type that changed after an earlier hit (Disguise's
                // bust gives a soaked Mimikyu back its Ghost type) makes getDamage false, and the
                // hit ends the loop with no Update. Its `targetsCopy` then holds no target.
                if hit_number > 1
                    && data.category != Category::Status
                    && aimed
                        .iter()
                        .all(|&t| !self.run_immunity_as(data, move_type, t, scrappy_at_use))
                {
                    immune_break = !smart;
                    break;
                }
                self.move_facts.set_smart_target(smart && hit.len() > 1);
                self.move_total_damage = total;
                let HitResult {
                    kept: hit_kept,
                    dealt: hit_dealt,
                    total: hit_total,
                    shielded: hit_shielded,
                    blocked_by_sub,
                } = self.spread_move_hit(used, aimed, hit_number);
                if smart {
                    for &d in &hit_dealt {
                        smart_dealt.push(d);
                    }
                }
                // A hit that affected no target ends the loop (one stopped by a Substitute
                // still counts).
                if hit_kept.is_empty() && !blocked_by_sub {
                    break;
                }
                any_hit = true;
                hits += 1;
                kept = hit_kept;
                dealt = hit_dealt;
                shielded = hit_shielded;
                total += hit_total;
                self.update(); // eachEvent('Update')
                if self.mon(side, user).hp == 0 && hit.len() == 1 {
                    break;
                }
            }

            // A move whose first hit affected nothing returns from the hit loop at once.
            if !any_hit {
                break 'used true;
            }
            hit_any = true;

            // The hit loop processes faints straight away, checking for a winner only if the user
            // is down; the turn carries on either way.
            let user_down = self.mon(side, user).hp == 0;
            self.faint_messages(user_down);
            // Recoil after any damage; Struggle's also when its last hit did 0 to a target it
            // reached (Disguise; not a Substitute: Showdown 4148c1187).
            let struggle_zero =
                data.id == "struggle" && kept.iter().zip(&dealt).any(|(_, &d)| d == Some(0));
            if total > 0 || struggle_zero {
                self.recoil(side, user, data, total);
            }

            // afterMoveSecondaryEvent sees `targetsCopy`: the last hit's targets (not those whose
            // Substitute took it), or for a smartTarget move (Dragon Darts) all its targets.
            let mut last_hit_targets = PerTarget::filled(((0, 0), false));
            if immune_break {
                // The failed hit's targets: none.
            } else if smart {
                for &t in &hit {
                    last_hit_targets.push((t, false));
                }
            } else {
                for (&t, &sub) in kept.iter().zip(&shielded) {
                    last_hit_targets.push((t, sub));
                }
            }
            // gotAttacked, with the last hit's damage: each target the move damaged counts the
            // hits for Rage Fist, remembers the user for Avalanche if it lost HP, and for Metal
            // Burst if the user is a foe. A smartTarget move pairs its targets with its hits in
            // order, each counting once.
            let hits_made = hits;
            if smart {
                kept = PerTarget::from_slice(&hit, (0, 0));
                dealt = smart_dealt;
                dealt.truncate(kept.len());
                hits = 1;
            }
            for (&(s, p), &dealt) in kept.iter().zip(&dealt) {
                // gotAttacked for every target the move still affects, damaged or not.
                if (s, p) != (side, user)
                    && !immune_break
                    && let Some(slot) = self.slot_of(s, p)
                {
                    self.sides[s].slots[slot].got_attacked(side, user);
                }
                let Some(dealt) = dealt else { continue };
                if (s, p) == (side, user) || immune_break {
                    continue;
                }
                let user_slot = self.slot_of(side, user);
                let mon = self.mon_mut(s, p);
                mon.set_times_attacked(mon.times_attacked().saturating_add(hits));
                if let Some(slot) = self.slot_of(s, p) {
                    let state = &mut self.sides[s].slots[slot];
                    if dealt > 0 {
                        state.damaged_by |= ActiveState::attacker_bit(side, user);
                    }
                    if s != side
                        && let Some(user_slot) = user_slot
                    {
                        state.push_foe_hit(FoeHit::new(
                            slot_code(side, user_slot),
                            user,
                            dealt.min(u32::from(u16::MAX)) as u16,
                        ));
                    }
                }
            }

            self.update(); // eachEvent('Update')

            // afterMoveSecondaryEvent (see Battle::after_move_secondary), with each target's
            // damage as gotAttacked recorded it and the move's totalDamage.
            let mut last_dealt = PerTarget::filled(((0, 0), 0));
            for (&t, &d) in kept.iter().zip(&dealt) {
                if let Some(d) = d {
                    last_dealt.push((t, d));
                }
            }
            let damage = AfterMoveDamage {
                last_dealt: &last_dealt,
                total,
                smart,
                physical,
                move_type,
            };
            self.after_move_secondary(side, user, data, &last_hit_targets, damage);
            // `move.hasSheerForce && pokemon.hasAbility('sheerforce')`: a user that lost Sheer
            // Force mid-move (to Mummy or Wandering Spirit) runs these after all.
            let sheer_force = self.sheer_force(side, user, data)
                && self.has_ability(side, user, Ability::SheerForce);
            // Then each target this move took from above half its HP to half or less (its HP
            // right after its last damage, `hurtThisTurn`, plus the move's: the total for one
            // target, the last hit's for a spread move): EmergencyExit. The champions mod runs it
            // under Sheer Force too (Showdown a7ce30c06; Emergency Exit checks the crossing
            // itself from the HP it is given).
            //
            // With one target the move's total counts even for a status move (0: Belly Drum's
            // own HP cost then counts against the HP of the turn's last hit). A smartTarget move
            // at two targets has only its last hit's damage recorded (at that target's index), so
            // only that target is checked.
            for (i, (&t, &d)) in kept.iter().zip(&dealt).enumerate() {
                if smart && i + 1 < kept.len() {
                    continue;
                }
                let cur = if kept.len() == 1 {
                    total
                } else if let Some(d) = d {
                    d
                } else {
                    continue;
                };
                let hurt = u32::from(self.st(t.0, t.1).hurt.saturating_sub(1));
                self.emergency_exit_if_crossed(t, hurt + cur);
            }

            // useMoveInner: Clanging Scales' selfBoost after a hit.
            if let Some(boosts) = &effects.self_boost {
                self.boost((side, user), boosts, (side, user));
            }
            // The user's item as AfterMoveSecondarySelf gathers its handlers (one Magician steals
            // has none), and its HP for Emergency Exit after the event.
            let held = self.item(side, user);
            let hp_before_self = u32::from(self.mon(side, user).hp);
            // Order Up's own onAfterMoveSecondarySelf (a singleEvent, before the runEvent's
            // handlers): a commanded Dondozo gets +1 Defense from a Droopy Tatsugiri inside it,
            // +1 Speed from a Stretchy one, else +1 Attack; nothing once that Tatsugiri is no
            // longer active (the champions mod, 7aa073fb2: it fainted, say to poison). It is
            // the commanding ally: a fainting Tatsugiri loses `commanding`, and no other can
            // command a Dondozo already commanded.
            if data.script == Script::OrderUp && !sheer_force {
                let tatsugiri_active = self
                    .live_actives(side)
                    .iter()
                    .any(|&(s, p)| p != user && self.commanding(s, p));
                let stat = match self.st(side, user).volatiles.lingering.commanded() {
                    _ if !tatsugiri_active => None,
                    0 => None,
                    Lingering::ORDER_UP_DEF => Some(1),
                    Lingering::ORDER_UP_SPE => Some(4),
                    _ => Some(0),
                };
                if let Some(stat) = stat {
                    let mut boosts = [0; 7];
                    boosts[stat] = 1;
                    self.boost((side, user), &boosts, (side, user));
                }
            }
            // Magician's onAfterMoveSecondarySelf (an ability's, before the item's): a user with
            // no item steals the first item it can from the Pokémon the move hit
            // (`move.hitTargets`), fastest first (sorted: ties draw); not after Fling or a Status
            // move. A smartTarget move's hit loop returns a damage entry for its last hit only, so
            // its `hitTargets` is that hit's target alone.
            if !sheer_force && self.ability(side, user) == Ability::Magician {
                let flagged = self.mon(side, user).switch_flag() && !data.effects.self_switch;
                if !flagged
                    && self.mon(side, user).item().is_none()
                    && !self.st(side, user).volatiles.one_turn.has(OneTurn::GEM)
                    && data.script != Script::Fling
                    && data.category != Category::Status
                {
                    let hit_targets = if smart && hit.len() > 1 {
                        &last_hit_targets[usize::from(hits_made) - 1..usize::from(hits_made)]
                    } else {
                        &last_hit_targets[..]
                    };
                    let mut order: Handlers<(usize, u8)> = hit_targets
                        .iter()
                        .map(|&(t, _)| self.handler(t, 0, 0, t))
                        .collect();
                    self.sort_handlers(&mut order);
                    for t in order.into_iter().map(|h| h.effect) {
                        if t == (side, user) {
                            continue;
                        }
                        let Some(item) = self.take_item(t, (side, user), false) else {
                            continue;
                        };
                        if self.give_item(side, user, item) {
                            break;
                        }
                        self.mon_mut(t.0, t.1).set_item(Some(item));
                    }
                }
            }
            // Fell Stinger's onAfterMoveSecondarySelf: +3 Attack if its target is down. Sheer
            // Force skips the AfterMoveSecondarySelf event (Life Orb's and Shell Bell's too).
            if data.script == Script::FellStinger
                && !sheer_force
                && last_target.is_some_and(|(s, p)| self.mon(s, p).hp == 0)
            {
                let mut boosts = [0; 7];
                boosts[0] = 3;
                self.boost((side, user), &boosts, (side, user));
            }
            // Life Orb's onAfterMoveSecondarySelf: a tenth of the user's max HP, unless the move
            // (last) targeted the user or the user is being dragged out.
            if held == ItemEffect::LifeOrb
                && !sheer_force
                && data.category != Category::Status
                && !data.flags.has("futuremove")
                && last_target != Some((side, user))
                && !self.mon(side, user).force_switch_flag()
            {
                let max_hp = u32::from(self.mon(side, user).max_hp());
                self.deal_damage(side, user, (max_hp / 10).max(1));
            }
            // Shell Bell's onAfterMoveSecondarySelf (priority -1, after Life Orb's): an eighth
            // of the damage the move dealt, unless the user is being dragged out.
            if held == ItemEffect::ShellBell
                && !sheer_force
                && total > 0
                && !data.flags.has("futuremove")
                && !self.mon(side, user).force_switch_flag()
            {
                self.heal(side, user, (total / 8).max(1));
            }
            // After AfterMoveSecondarySelf, a user (not the move's own target) that a damaging
            // move's item took to half HP or less: EmergencyExit.
            if !sheer_force
                && !data.flags.has("futuremove")
                && data.category != Category::Status
                && last_target != Some((side, user))
            {
                self.emergency_exit_if_crossed((side, user), hp_before_self);
            }
            // Sparkling Aria's onAfterMove: unless the user fainted, the Pokémon it hit that are
            // still in are cured of a burn.
            if data.script == Script::SparklingAria
                && !self.mon(side, user).fainted()
                && !self.sheer_force(side, user, data)
            {
                // Each target the `sparklingaria` volatile reached, or every one when the move
                // hit more than one (bypassing Shield Dust).
                let several = kept.len() > 1;
                for (&(s, p), _) in kept.iter().zip(&shielded).filter(|(_, sub)| !**sub) {
                    let reached =
                        self.sparkling_aria_hits & 1 << (s * MAX_TEAM + usize::from(p)) != 0;
                    if (s, p) != (side, user)
                        && self.slot_of(s, p).is_some()
                        && !self.mon(s, p).fainted()
                        && (reached || several)
                        && self.mon(s, p).status == Status::Burn
                    {
                        self.clear_status(s, p);
                    }
                }
            }
            false
        };
        // onMoveFail: the crash moves cost half the user's max HP (rounded down), Steel Beam half
        // rounded (not as a multi-hit move: Parental Bond's).
        if tried && !hit_any {
            let max_hp = u32::from(self.mon(side, user).max_hp());
            let before = u32::from(self.mon(side, user).hp);
            let crash = matches!(data.script, Script::Crash | Script::SteelBeam);
            match data.script {
                Script::Crash => {
                    self.deal_damage(side, user, (max_hp / 2).max(1));
                }
                Script::SteelBeam if !parental_bond => {
                    self.deal_damage(side, user, round_fraction(max_hp, 1, 2).max(1));
                }
                _ => {}
            }
            if crash && data.category != Category::Status {
                self.emergency_exit_if_crossed((side, user), before);
            }
        }
        // useMove: the calling move takes the called move's result.
        let result = called_result.unwrap_or(if failed {
            MoveResult::Failure
        } else if neither {
            MoveResult::None
        } else {
            MoveResult::Success
        });
        (used_data, result)
    }

    /// futuremove's onEnd: Future Sight hits the Pokémon now in its position (unless it has
    /// fainted or is the user) through `trySpreadMoveHit`, as a typed Psychic move that Protect
    /// does not block (and, since Showdown 0ac140354, that leaves Protect and Endure in place:
    /// Endure holds against it); then the win check.
    pub(super) fn future_sight_hit(&mut self, target: (usize, u8), source: (usize, u8)) {
        // The hit infiltrates (`moveData.infiltrates`) if its user, still active, has
        // Infiltrator: past a Substitute and the screens.
        if self.has_ability(source.0, source.1, Ability::Infiltrator) {
            self.infiltrator = pokemon_code(source.0, source.1);
        }
        self.future_sight_hit_now(target, source);
        self.infiltrator = 0;
    }

    /// [`Battle::future_sight_hit`] once its infiltration is known.
    fn future_sight_hit_now(&mut self, target: (usize, u8), source: (usize, u8)) {
        if self.mon(target.0, target.1).fainted() || target == source {
            return;
        }
        let dex = Dex::get();
        let data = dex.move_data(
            dex.move_id("futuresight")
                .expect("Future Sight is in the dex"),
        );
        let (side, user) = source;
        // trySpreadMoveHit (notActive): setActiveMove, with the user as `activePokemon` (a Mega
        // Sol user's Future Sight sees sun; nothing clears it before the next action) and the
        // target as `activeTarget`.
        self.active_pokemon = pokemon_code(side, user);
        self.active_target = pokemon_code(target.0, target.1);
        // hitStepInvulnerabilityEvent, the target's ability's TryHit (Telepathy stops an ally's
        // Future Sight), hitStepTypeImmunity (the hit does not ignore immunity), then
        // hitStepAccuracy.
        if self.misses_invulnerable(side, user, data, target)
            || target != source && self.ability_try_hit(side, data, Some(Type::Psychic), target)
            || dex
                .type_chart
                .immune(Type::Psychic, &self.types(target.0, target.1))
            || !self.accuracy_check(side, user, data, false, target, false)
        {
            self.future_sight_life_orb(source);
            self.check_win(None);
            return;
        }
        let used = MoveUse {
            side,
            user,
            data,
            move_type: Some(Type::Psychic),
            spread: false,
            after_round: false,
            physical: false,
            beat_up: [0; MAX_TEAM],
            parental_bond: false,
        };
        let HitResult {
            kept,
            dealt,
            total,
            shielded,
            ..
        } = self.spread_move_hit(used, &[target], 1);
        if !kept.is_empty() {
            self.update();
            self.faint_messages(self.mon(side, user).hp == 0);
        }
        // gotAttacked; the attack stops counting at the end of the turn, so only Rage Fist's
        // count lasts.
        if !kept.is_empty()
            && target != (side, user)
            && let Some(slot) = self.slot_of(target.0, target.1)
        {
            self.sides[target.0].slots[slot].got_attacked(side, user);
        }
        if let (Some(_), Some(&Some(dealt))) = (kept.first(), dealt.first()) {
            let mon = self.mon_mut(target.0, target.1);
            mon.set_times_attacked(mon.times_attacked().saturating_add(1));
            if let Some(slot) = self.slot_of(target.0, target.1) {
                let user_slot = self.slot_of(side, user);
                let state = &mut self.sides[target.0].slots[slot];
                if dealt > 0 {
                    state.damaged_by |= ActiveState::attacker_bit(side, user);
                }
                if target.0 != side
                    && let Some(user_slot) = user_slot
                {
                    state.push_foe_hit(FoeHit::new(
                        slot_code(side, user_slot),
                        user,
                        dealt.min(u32::from(u16::MAX)) as u16,
                    ));
                }
            }
        }
        if !kept.is_empty() {
            self.update();
            // afterMoveSecondaryEvent skips a target whose Substitute took the hit.
            let targets: Vec<((usize, u8), bool)> =
                kept.iter().copied().zip(shielded.iter().copied()).collect();
            let last_dealt: Vec<((usize, u8), u32)> = kept.iter().map(|&t| (t, total)).collect();
            let damage = AfterMoveDamage {
                last_dealt: &last_dealt,
                total,
                smart: false,
                physical: used.physical,
                move_type: used.move_type,
            };
            self.after_move_secondary(side, user, data, &targets, damage);
            // The hit loop's EmergencyExit check for its one target.
            for &t in &kept {
                let hurt = u32::from(self.st(t.0, t.1).hurt.saturating_sub(1));
                self.emergency_exit_if_crossed(t, hurt + total);
            }
        }
        self.future_sight_life_orb(source);
        self.check_win(None);
    }

    /// useMoveInner's Pressure: each foe among the targets whose Pressure works costs the move
    /// a PP more, taken from `slot` (none without one).
    pub(super) fn pressure(
        &mut self,
        side: usize,
        user: u8,
        targets: &[(usize, u8)],
        slot: Option<u8>,
    ) {
        let Some(slot) = slot.filter(|&s| s < STRUGGLE) else {
            return;
        };
        let extra = targets
            .iter()
            .filter(|&&(s, p)| {
                s != side
                    && self.slot_of(s, p).is_some()
                    && self.has_ability(s, p, Ability::Pressure)
            })
            .count() as u8;
        if extra > 0 {
            let pp = self.pp_mut(side, user, slot);
            *pp = pp.saturating_sub(extra);
        }
    }

    /// `runEvent('TryHit')` for one Pokémon a move on the whole field reaches (Perish Song's and
    /// Teatime's onHitField): Psychic Terrain's (priority 4) stops a move with raised priority at
    /// a grounded foe that is not semi-invulnerable, and otherwise the Pokémon's ability may (see
    /// [`Battle::ability_try_hit`]: Soundproof, Good as Gold; Dry Skin absorbs Liquid Voice's
    /// Water Perish Song). Whether either stops it.
    pub(super) fn field_move_try_hit(
        &mut self,
        action: &Action,
        data: &MoveData,
        move_type: Option<Type>,
        (s, p): (usize, u8),
    ) -> bool {
        let (side, user) = (usize::from(action.side), action.pokemon);
        if self.field.terrain == Terrain::Psychic
            && action.priority > 0
            && s != side
            && self.semi_invulnerable(s, p).is_none()
            && self.terrain_grounded(s, p)
        {
            return true;
        }
        (s, p) != (side, user) && self.ability_try_hit(side, data, move_type, (s, p))
    }

    /// `afterMoveSecondaryEvent`: runEvent('AfterMoveSecondary') over the move's targets (each
    /// with whether its Substitute took the hit, which leaves it out) gathers each one's
    /// handlers, sorted together (equally fast ones tie and draw a shuffle): a frozen one's frz
    /// handler (a status's), which thaws targets of Scald and others; Eject Button's (priority
    /// 2) and Red Card's (an item's); Berserk's (an ability's: see [`Battle::berserk`]).
    /// Champions runs it even with Sheer Force.
    pub(super) fn after_move_secondary(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        targets: &[((usize, u8), bool)],
        damage: AfterMoveDamage,
    ) {
        #[derive(Clone, Copy)]
        enum AfterSecondary {
            Thaw((usize, u8)),
            EjectButton((usize, u8)),
            RedCard((usize, u8)),
            Berserk((usize, u8)),
            Pickpocket((usize, u8)),
            ColorChange((usize, u8)),
        }
        // A target the hit knocked out keeps its status (and handlers) until faint
        // messages; cureStatus then does nothing at 0 HP.
        let mut handlers: Handlers<AfterSecondary> = Handlers::new();
        for &(t, _) in targets.iter().filter(|(_, sub)| !*sub) {
            if self.mon(t.0, t.1).status == Status::Freeze {
                let thaw = AfterSecondary::Thaw(t);
                handlers.push(self.handler(t, 0, sub_order::STATUS, thaw));
            }
            match self.st(t.0, t.1).ability {
                Ability::Berserk => {
                    let berserk = AfterSecondary::Berserk(t);
                    handlers.push(self.handler(t, 0, sub_order::ABILITY, berserk));
                }
                Ability::Pickpocket => {
                    let pickpocket = AfterSecondary::Pickpocket(t);
                    handlers.push(self.handler(t, 0, sub_order::ABILITY, pickpocket));
                }
                Ability::ColorChange => {
                    let color = AfterSecondary::ColorChange(t);
                    handlers.push(self.handler(t, 0, sub_order::ABILITY, color));
                }
                _ => {}
            }
            match self.held_item(t.0, t.1) {
                ItemEffect::EjectButton => {
                    let eject = AfterSecondary::EjectButton(t);
                    handlers.push(self.handler(t, 2, sub_order::ITEM, eject));
                }
                ItemEffect::RedCard => {
                    let card = AfterSecondary::RedCard(t);
                    handlers.push(self.handler(t, 0, sub_order::ITEM, card));
                }
                _ => {}
            }
        }
        self.sort_handlers(&mut handlers);
        // Whether an active Pokémon is flagged with switchFlag `true` (which a U-turn user's
        // flag, the move's id, is not): an Emergency Exit already, or an Eject Button gone off.
        let mut ejected = self.switch_flag_true_on_field(side, user, data);
        for &h in &handlers {
            match h.effect {
                AfterSecondary::Thaw((s, p)) if data.effects.thaws_target => {
                    self.clear_status(s, p);
                }
                AfterSecondary::Thaw(_) => {}
                AfterSecondary::EjectButton(t) if !ejected => {
                    ejected = self.eject_button(side, user, data, t);
                }
                AfterSecondary::EjectButton(_) => {}
                AfterSecondary::RedCard(t) => self.red_card(side, user, data, t),
                AfterSecondary::Berserk(t) => self.berserk(t, (side, user), &damage),
                AfterSecondary::Pickpocket(t) => {
                    self.pickpocket(t, (side, user), data, damage.physical)
                }
                AfterSecondary::ColorChange(t) => self.color_change(t, data, damage.move_type),
            }
        }
    }

    /// Color Change's onAfterMoveSecondary: a damaging move of a type (not typeless Struggle)
    /// the holder (with HP) does not have makes that its only type. The Curse glitch: a holder in
    /// the second position of a doubles side that will still use Curse now aims it at location -1
    /// (its ally, which Curse's onModifyMove then makes a random foe).
    fn color_change(&mut self, t: (usize, u8), data: &MoveData, move_type: Option<Type>) {
        if self.ability(t.0, t.1) != Ability::ColorChange || self.mon(t.0, t.1).hp == 0 {
            return;
        }
        let Some(move_type) = move_type else {
            return;
        };
        if data.category == Category::Status || self.types(t.0, t.1).contains(&move_type) {
            return;
        }
        self.set_types(t.0, t.1, &[move_type]);
        if self.active_per_side() == 2
            && self.slot_of(t.0, t.1) == Some(1)
            && let Some(index) = self.queued_move_index(t.0, t.1)
        {
            let mut action = self.queue.get(index);
            if self.aimed_move_data(&action).script == Script::Curse {
                action.target = -1;
                self.queue.set(index, action);
            }
        }
    }

    /// Pickpocket's onAfterMoveSecondary: after another Pokémon's contact move, a holder with no
    /// item, not about to switch out, takes the attacker's item (TakeItem may keep it; if the
    /// holder cannot take it, it goes back), unless the attacker is flagged to switch out by
    /// something other than its own move.
    fn pickpocket(&mut self, t: (usize, u8), source: (usize, u8), data: &MoveData, physical: bool) {
        if self.ability(t.0, t.1) != Ability::Pickpocket
            || source == t
            || !self.makes_contact(source.0, source.1, data, physical)
        {
            return;
        }
        let (holder, attacker) = (self.mon(t.0, t.1), self.mon(source.0, source.1));
        if holder.item().is_some()
            || holder.switch_flag()
            || holder.force_switch_flag()
            || attacker.switch_flag() && !data.effects.self_switch
        {
            return;
        }
        let Some(item) = self.take_item(source, t, false) else {
            return;
        };
        if !self.give_item(t.0, t.1, item) {
            self.mon_mut(source.0, source.1).set_item(Some(item));
        }
    }

    /// Berserk's onAfterMoveSecondary: Sitrus and Oran may be eaten again; then, after another
    /// Pokémon's move that did damage, +1 Special Attack if the holder (with HP) went from above
    /// half its max HP to at most half (by the move's total damage for a multi-hit move other
    /// than Dragon Darts, else by the damage gotAttacked recorded).
    fn berserk(&mut self, t: (usize, u8), source: (usize, u8), damage: &AfterMoveDamage) {
        if self.ability(t.0, t.1) != Ability::Berserk {
            return;
        }
        self.st_mut(t.0, t.1).ability_state = 0;
        let mon = self.mon(t.0, t.1);
        if source == t || mon.hp == 0 || damage.total == 0 {
            return;
        }
        let dealt = if self.move_multihit && !damage.smart {
            damage.total
        } else {
            damage
                .last_dealt
                .iter()
                .find(|(target, _)| *target == t)
                .map_or(0, |&(_, d)| d)
        };
        let (hp, max) = (u32::from(mon.hp), u32::from(mon.max_hp()));
        if 2 * hp <= max && 2 * (hp + dealt) > max {
            let mut raise = [0; 7];
            raise[2] = 1;
            self.boost(t, &raise, t);
        }
    }

    /// Eject Button's onAfterMoveSecondary (Champions): after another Pokémon's damaging move
    /// (not a future move) hits its holder with HP, the holder is flagged to switch out and the
    /// button is used up, unless its side has no one to switch in or it is already being dragged
    /// out (the caller checks [`Battle::switch_flag_true_on_field`] and for another button gone
    /// off this event). Champions leaves a U-turn user's own switch alone. Returns whether the
    /// button went off.
    pub(super) fn eject_button(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        (s, p): (usize, u8),
    ) -> bool {
        let mon = self.mon(s, p);
        let lingering = self.st(s, p).volatiles.lingering;
        if self.item(s, p) != ItemEffect::EjectButton
            || (s, p) == (side, user)
            || mon.hp == 0
            || lingering.commanding()
            || lingering.commanded() != 0
            || data.category == Category::Status
            || data.flags.has("futuremove")
            || self.bench(s).is_empty()
            || mon.force_switch_flag()
        {
            return false;
        }
        self.mon_mut(s, p).set_switch_flag(true);
        self.use_item(s, p);
        true
    }

    /// Eject Button's `for (const pokemon of this.getAllActive()) if (pokemon.switchFlag ===
    /// true) return;`: an active Pokémon not yet fainted is already flagged, by an Emergency Exit
    /// this move set off (its damage, or the user's recoil). The user of a move that switches it
    /// out has the move's id as its flag, not `true`.
    pub(super) fn switch_flag_true_on_field(&self, side: usize, user: u8, data: &MoveData) -> bool {
        (0..2).any(|s| {
            (0..self.active_per_side()).any(|slot| {
                let p = self.active(s, slot);
                let mon = self.mon(s, p);
                !mon.fainted()
                    && mon.switch_flag()
                    && !((s, p) == (side, user) && data.effects.self_switch)
            })
        })
    }

    /// Red Card's onAfterMoveSecondary: after another Pokémon's damaging move hits its holder,
    /// both with HP, the card is used up and the attacker (if active, with someone to replace
    /// it, and neither is being dragged out) is dragged out at the end of the action, unless its
    /// DragOut stops it (Ingrain, Suction Cups, Guard Dog: the card is used up anyway).
    pub(super) fn red_card(&mut self, side: usize, user: u8, data: &MoveData, (s, p): (usize, u8)) {
        if self.item(s, p) != ItemEffect::RedCard
            || (s, p) == (side, user)
            || self.mon(side, user).hp == 0
            || self.mon(s, p).hp == 0
            || data.category == Category::Status
        {
            return;
        }
        if self.slot_of(side, user).is_none()
            || self.bench(side).is_empty()
            || self.mon(side, user).force_switch_flag()
            || self.mon(s, p).force_switch_flag()
        {
            return;
        }
        self.use_item(s, p);
        if !self.drag_out_stopped(side, user) {
            self.mon_mut(side, user).set_force_switch_flag(true);
        }
    }

    /// Whether Magic Bounce (breakable) on `holder` sends the move back from the event's
    /// `target` (the holder itself for onTryHit; for onAllyTryHitSide the move's first target):
    /// a reflectable move that has not bounced already, at a target that is not
    /// semi-invulnerable.
    pub(super) fn bounces(
        &self,
        action: &Action,
        data: &MoveData,
        holder: (usize, u8),
        target: (usize, u8),
    ) -> bool {
        !action.has(Action::BOUNCED)
            && data.flags.has("reflectable")
            && self.breakable_ability(holder.0, holder.1) == Ability::MagicBounce
            && self.semi_invulnerable(target.0, target.1).is_none()
    }

    /// Magic Bounce's onTryHit and onAllyTryHitSide: the holder uses the move at its user
    /// (`useMove`, with Magic Bounce as the source effect: no PP or Pressure), keeping the
    /// action's priority but not Prankster's boost, before the original move goes on. The
    /// holder's `moveThisTurnResult` becomes the bounced move's result.
    pub(super) fn magic_bounce(
        &mut self,
        action: &Action,
        data: &'static MoveData,
        holder: (usize, u8),
    ) {
        let user = (usize::from(action.side), action.pokemon);
        let mut bounced = Action {
            side: holder.0 as u8,
            pokemon: holder.1,
            move_slot: CALLED,
            target: self.loc_of(holder.0, user),
            move_id: data.move_id,
            ..*action
        };
        bounced.set(Action::BOUNCED, true);
        bounced.set(Action::PRANKSTER, false);
        bounced.set(Action::AFTER_ROUND, false);
        let (_, result) = self.use_move(&bounced, data, Some(user), false, false, None);
        self.set_move_result(holder.0, holder.1, result);
    }

    /// A target's ability's onTryHit against another Pokémon's move (breakable: Mold Breaker
    /// ignores them). Returns whether the ability stops the move on this target:
    /// - Volt Absorb, Water Absorb, Dry Skin and Earth Eater heal a quarter of max HP from
    ///   Electric, Water, Water and Ground moves; Motor Drive (+1 Speed), Lightning Rod and
    ///   Storm Drain (+1 Special Attack) and Sap Sipper (+1 Attack) take Electric, Electric,
    ///   Water and Grass moves;
    ///   Flash Fire takes Fire moves and gains its volatile. Each stops the move even if nothing
    ///   heals or rises.
    /// - Bulletproof stops bullet moves; Soundproof sound moves; Overcoat powder moves (on a
    ///   target its type does not already shield); Good as Gold status moves; Telepathy its
    ///   allies' damaging moves; Oblivious Attract and Taunt.
    pub(super) fn ability_try_hit(
        &mut self,
        side: usize,
        data: &MoveData,
        move_type: Option<Type>,
        (s, p): (usize, u8),
    ) -> bool {
        let quarter = || u32::from(self.mon(s, p).max_hp()) / 4;
        let boost = |b: &mut Battle, stat: usize| {
            let mut boosts = [0; 7];
            boosts[stat] = 1;
            b.boost((s, p), &boosts, (s, p));
        };
        match (self.breakable_ability(s, p), move_type) {
            (Ability::VoltAbsorb, Some(Type::Electric))
            | (Ability::WaterAbsorb | Ability::DrySkin, Some(Type::Water))
            | (Ability::EarthEater, Some(Type::Ground)) => {
                let amount = quarter();
                self.heal(s, p, amount);
                true
            }
            (Ability::MotorDrive, Some(Type::Electric)) => {
                boost(self, 4);
                true
            }
            (Ability::LightningRod, Some(Type::Electric))
            | (Ability::StormDrain, Some(Type::Water)) => {
                boost(self, 2);
                true
            }
            (Ability::SapSipper, Some(Type::Grass)) => {
                boost(self, 0);
                true
            }
            (Ability::FlashFire, Some(Type::Fire)) => {
                self.st_mut(s, p).volatiles.set_flash_fire(true);
                true
            }
            (Ability::Bulletproof, _) => data.flags.has("bullet"),
            (Ability::Soundproof, _) => data.flags.has("sound"),
            (Ability::Overcoat, _) => {
                data.flags.has("powder")
                    && !Dex::get()
                        .type_chart
                        .immune_to_effect("powder", &self.types(s, p))
            }
            (Ability::GoodAsGold, _) => data.category == Category::Status,
            (Ability::Telepathy, _) => s == side && data.category != Category::Status,
            (Ability::Oblivious, _) => {
                matches!(data.id.as_str(), "attract" | "captivate" | "taunt")
            }
            _ => false,
        }
    }

    /// `runEvent('TryMove')` (after the move's own TryMove): Damp's onAnyTryMove from every
    /// active holder (Explosion, Self-Destruct, Mind Blown and Misty Explosion fail), Queenly
    /// Majesty's and Armor Tail's onFoeTryMove from the user's foes (a move with raised priority
    /// aimed at the holder or its ally fails; as do those aimed at the whole field, except Perish
    /// Song, Flower Shield and Rototiller, which they leave alone like moves on the foes' side), and
    /// the `metronome` volatile's (priority -2). Handlers of suppressed abilities are gathered
    /// too, and equally fast holders tie. Returns whether the move goes on.
    pub(super) fn try_move_event(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
        priority: i8,
        struggle: bool,
    ) -> bool {
        #[derive(Clone, Copy)]
        enum TryMove {
            Damp(usize, u8),
            Dazzling(usize, u8),
            Metronome,
        }
        let mut handlers: Handlers<TryMove> = Handlers::new();
        for s in 0..2 {
            for (s, p) in self.live_actives(s) {
                match self.st(s, p).ability {
                    Ability::Damp => {
                        handlers.push(self.handler(
                            (s, p),
                            0,
                            sub_order::ABILITY,
                            TryMove::Damp(s, p),
                        ));
                    }
                    Ability::QueenlyMajesty | Ability::ArmorTail if s != side => {
                        let effect = TryMove::Dazzling(s, p);
                        handlers.push(self.handler((s, p), 0, sub_order::ABILITY, effect));
                    }
                    _ => {}
                }
            }
        }
        if self.st(side, user).volatiles.assorted.metronome() {
            handlers.push(self.handler((side, user), -2, sub_order::CONDITION, TryMove::Metronome));
        }
        self.sort_handlers(&mut handlers);
        for &h in &handlers {
            match h.effect {
                TryMove::Damp(s, p) => {
                    if self.breakable_ability(s, p) == Ability::Damp
                        && matches!(
                            data.id.as_str(),
                            "explosion" | "mindblown" | "mistyexplosion" | "selfdestruct"
                        )
                    {
                        return false;
                    }
                }
                TryMove::Dazzling(s, p) => {
                    let all_except = data.target == MoveTarget::All
                        && !matches!(
                            data.id.as_str(),
                            "perishsong" | "flowershield" | "rototiller"
                        );
                    let exempt = data.target == MoveTarget::FoeSide || all_except;
                    if !exempt
                        && matches!(
                            self.breakable_ability(s, p),
                            Ability::QueenlyMajesty | Ability::ArmorTail
                        )
                        && (target.0 == s || data.target == MoveTarget::All)
                        && priority > 0
                    {
                        return false;
                    }
                }
                TryMove::Metronome => self.metronome_try_move(side, user, data, struggle),
            }
        }
        true
    }

    /// The `metronome` volatile's onTryMove (priority -2, after the move's own TryMove): it ends
    /// once the Pokémon no longer has the item working; otherwise it counts how many times in a
    /// row the move has been used successfully (a calling move is not counted; the second turn
    /// of a two-turn move counts as at least the first use).
    pub(super) fn metronome_try_move(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        struggle: bool,
    ) {
        if !self.st(side, user).volatiles.assorted.metronome() {
            return;
        }
        if self.item(side, user) != ItemEffect::Metronome {
            self.st_mut(side, user)
                .volatiles
                .assorted
                .set_metronome(false);
            // Gone from the order now: Trick or Switcheroo giving the item back in this move
            // adds it again at the end.
            self.reconcile_volatile_order();
            return;
        }
        if matches!(data.script, Script::SleepTalk | Script::Copycat) {
            return;
        }
        let id = if struggle {
            LastMove::Struggle
        } else {
            data.move_id.map_or(LastMove::None, LastMove::Move)
        };
        let state = self.st_mut(side, user);
        let same = state.metronome.last() == id;
        state.metronome.count = if same && state.move_result_last_turn() == MoveResult::Success {
            state.metronome.count.saturating_add(1)
        } else if state.volatiles.charging.two_turn() > 0 {
            if same {
                state.metronome.count.saturating_add(1)
            } else {
                1
            }
        } else {
            0
        };
        state.metronome.set_last(id);
    }

    /// futuremove's onEnd runs Life Orb's onAfterMoveSecondarySelf for a user still in battle
    /// after the attempt, hit or miss.
    pub(super) fn future_sight_life_orb(&mut self, (side, user): (usize, u8)) {
        if self.item(side, user) == ItemEffect::LifeOrb && !self.mon(side, user).force_switch_flag()
        {
            let max_hp = u32::from(self.mon(side, user).max_hp());
            self.deal_damage(side, user, (max_hp / 10).max(1));
        }
    }
}

/// What afterMoveSecondaryEvent's handlers know of the move's damage: each target's from its
/// last hit (gotAttacked), the move's `totalDamage`, and whether it was a smartTarget move.
#[derive(Clone, Copy)]
pub(super) struct AfterMoveDamage<'a> {
    pub last_dealt: &'a [((usize, u8), u32)],
    pub total: u32,
    pub smart: bool,
    /// The move was physical as used (Shell Side Arm can be), so a contact move.
    pub physical: bool,
    /// The move's type as used (None for Struggle's typeless hit).
    pub move_type: Option<Type>,
}

impl Battle {
    /// `runImmunity` for a move at one target (status moves ignore immunity in
    /// hitStepTypeImmunity; Scrappy's onModifyMove ignores the immunities to Normal and Fighting
    /// moves): a grounded Pokémon can be hit by Ground moves, whatever its types.
    pub(super) fn run_immunity(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        move_type: Option<Type>,
        (s, p): (usize, u8),
    ) -> bool {
        let scrappy = self.has_ability(side, user, Ability::Scrappy);
        self.run_immunity_as(data, move_type, (s, p), scrappy)
    }

    /// [`Battle::run_immunity`] with `scrappy` as the move had it when it was used (a later
    /// hit keeps it after Mummy takes the ability).
    pub(super) fn run_immunity_as(
        &self,
        data: &MoveData,
        move_type: Option<Type>,
        (s, p): (usize, u8),
        scrappy: bool,
    ) -> bool {
        data.effects.ignore_immunity
            || scrappy && matches!(move_type, Some(Type::Normal | Type::Fighting))
            || move_type.is_none_or(|t| {
                if t == Type::Ground {
                    self.grounded(s, p)
                } else {
                    !Dex::get().type_chart.immune(t, &self.types(s, p))
                }
            })
    }
}

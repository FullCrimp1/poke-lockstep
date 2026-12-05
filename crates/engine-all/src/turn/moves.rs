//! Running moves: BeforeMove, `runMove`, `useMove` and what follows them.

use super::*;

/// The moves Max Guard lets through (its onTryHit's `bypassesMaxGuard`).
const MAX_GUARD_BYPASS: [&str; 27] = [
    "acupressure",
    "afteryou",
    "allyswitch",
    "aromatherapy",
    "aromaticmist",
    "coaching",
    "confide",
    "copycat",
    "curse",
    "decorate",
    "doomdesire",
    "feint",
    "futuresight",
    "gmaxoneblow",
    "gmaxrapidflow",
    "healbell",
    "holdhands",
    "howl",
    "junglehealing",
    "lifedew",
    "meanlook",
    "perishsong",
    "playnice",
    "powertrick",
    "roar",
    "roleplay",
    "tearfullook",
];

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
    /// it; Sky Drop's removes it as it lifts its target, Long Reach's removes it, and Punching
    /// Glove's from a punching move).
    pub(super) fn makes_contact(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        physical: bool,
    ) -> bool {
        (data.flags.has("contact") || data.script == Script::ShellSideArm && physical)
            && !(data.script == Script::SkyDrop && self.move_sky_drop_lift)
            // (Long Reach's onModifyMove takes the flag away; Bide's unleashed hit runs no
            // ModifyMove, so it keeps it.)
            && !(self.has_ability(side, user, Ability::LongReach) && data.script != Script::BideHit)
            && !(data.flags.has("punch") && self.item(side, user) == ItemEffect::PunchingGlove)
    }

    /// `checkMoveMakesContact(move, holder)`: contact, unless `holder` (the attacker, but the
    /// target for Poison Touch's call) has Protective Pads. What contact sets off goes through it
    /// (the contact abilities, Rocky Helmet, Sticky Barb, Beak Blast, the Protect family's
    /// punishments); Tough Claws, Fluffy, Unseen Fist and Pickpocket read the flag itself.
    pub(super) fn contact_checked(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        physical: bool,
        holder: (usize, u8),
    ) -> bool {
        self.makes_contact(side, user, data, physical)
            && self.item(holder.0, holder.1) != ItemEffect::ProtectivePads
    }

    /// Whether the move now in use gets past a Substitute: its `bypasssub` flag (a champions
    /// Stalwart user's onModifyMove sets it on every move), or it infiltrates.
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
            volatiles.glaive_rush,
            100,
            sub_order::CONDITION,
            B::GlaiveRush,
        );
        // (Grudge came on an earlier turn than this turn's Chilly Reception: first.)
        push(volatiles.grudge, 100, sub_order::CONDITION, B::Grudge);
        push(volatiles.rage, 100, sub_order::CONDITION, B::Rage);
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
        push(
            self.rules.generation <= 6 && state.ability == Ability::StanceChange,
            11,
            sub_order::ABILITY,
            B::StanceChange,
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
        // (Gen 3's Taunt has no onBeforeMovePriority: 0, after paralysis.)
        let taunt_priority = if self.rules.generation <= 3 { 0 } else { 5 };
        push(
            locks.taunt() > 0,
            taunt_priority,
            sub_order::CONDITION,
            B::Taunt,
        );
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
        // (Gen 2's par has priority 2: data/mods/gen2/conditions.ts.)
        push(
            status == Status::Paralysis,
            if self.rules.generation == 2 { 2 } else { 1 },
            sub_order::STATUS,
            B::Paralysis,
        );
        // Gen 6's choicelock has no onBeforeMove (data/mods/gen6/conditions.ts).
        push(
            volatiles.assorted.choice_lock().is_some() && self.rules.generation >= 7,
            0,
            sub_order::CONDITION,
            B::ChoiceLock,
        );
        // bide's (it came after choicelock, which the same Bide's ModifyMove added).
        push(
            volatiles.bide.duration() > 0,
            0,
            sub_order::CONDITION,
            B::Bide,
        );
        // A Max Move or a Z-Move (`isZOrMaxPowered`) passes Gorilla Tactics', Imprison's and
        // Throat Chop's checks.
        let z_or_max_powered = data.z_or_max_powered();
        push(
            state.ability == Ability::GorillaTactics,
            0,
            sub_order::ABILITY,
            B::GorillaTactics,
        );
        push(
            state.ability == Ability::Truant,
            9,
            sub_order::ABILITY,
            B::Truant,
        );
        if self.field.gravity > 0 {
            handlers.push(self.gravity_handler(6, B::Gravity));
        }
        // Each live foe's `skydrop` (onFoeBeforeMove, priority 12): the Pokémon it holds
        // cannot move (null), and the attempt does not count (`activeMoveActions--`).
        for (s, p) in self.live_actives(1 - side) {
            if self.sky_drop_holder(s, p) {
                handlers.push(self.handler((s, p), 12, sub_order::CONDITION, B::SkyDrop(s, p)));
            }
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
                    self.st_mut(side, user).volatiles.glaive_rush = false;
                    false
                }
                B::ChillyReception => false,
                // grudge's: it ends.
                B::Grudge => {
                    self.st_mut(side, user).volatiles.grudge = false;
                    false
                }
                // rage's: it ends (Rage's own hit starts it again).
                B::Rage => {
                    self.st_mut(side, user).volatiles.rage = false;
                    false
                }
                // mustrecharge's: the recharge turn ends here, and so does `truant` (Truant
                // loafs on that turn).
                // (Gen 4's leaves `truant` alone: data/mods/gen4/conditions.ts.)
                B::MustRecharge => {
                    let gen4 = self.rules.generation <= 4;
                    let volatiles = &mut self.st_mut(side, user).volatiles;
                    volatiles.must_recharge = 0;
                    volatiles.truant &= gen4;
                    true
                }
                // slp's: the Pokémon wakes when its counter runs out (Early Bird counts twice);
                // until then it can only use a move usable asleep (Sleep Talk, Snore), and the
                // other handlers still run.
                B::Sleep => {
                    let ticks = 1 + u8::from(self.has_ability(side, user, Ability::EarlyBird));
                    let gen3 = self.rules.generation == 3;
                    let mon = self.mon_mut(side, user);
                    mon.status_time = mon.status_time.saturating_sub(ticks);
                    if mon.status_time == 0 {
                        self.clear_status(side, user);
                        false
                    } else if gen3 {
                        // Gen 3's counts the turns a sleepUsable move goes on (`skippedTime`),
                        // and starts over on any other.
                        let usable = matches!(data.script, Script::SleepTalk | Script::Snore);
                        let skipped = if usable { mon.skipped_time() + 1 } else { 0 };
                        mon.set_skipped_time(skipped);
                        !usable
                    } else {
                        !matches!(data.script, Script::SleepTalk | Script::Snore)
                    }
                }
                // frz's: a defrosting move skips the thaw roll, except Burn Up from a user that
                // is not Fire.
                // Gen 4's rolls the thaw first, then lets a defrosting move go on frozen.
                // Gen 2's: no thaw roll; a defrosting move goes on (and thaws its user after it:
                // see use_move).
                B::Freeze if self.rules.generation == 2 => !data.flags.has("defrost"),
                B::Freeze if self.rules.generation <= 4 => {
                    if self.rng.chance(1, 5) {
                        self.clear_status(side, user);
                        false
                    } else {
                        !data.flags.has("defrost")
                    }
                }
                B::Freeze => {
                    if !data.flags.has("defrost")
                        || data.id == "burnup" && !self.types(side, user).contains(&Type::Fire)
                    {
                        // Champions: thaws after 3 turns at most, or 1 time in 4 before that.
                        // The base game: 1 time in 5, with no limit.
                        let thaws = if self.champions() {
                            let mon = self.mon_mut(side, user);
                            mon.status_time = mon.status_time.saturating_sub(1);
                            mon.status_time == 0 || self.rng.chance(1, 4)
                        } else {
                            self.rng.chance(1, 5)
                        };
                        if thaws {
                            self.clear_status(side, user);
                            false
                        } else {
                            true
                        }
                    } else {
                        false
                    }
                }
                B::StanceChange => {
                    self.stance_change(side, user, data);
                    false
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
                    // Champions: a move that cannot be used twice in a row is exempt (not in
                    // the base game).
                    let locks = self.st(side, user).volatiles.locks;
                    let slot = locks.disable_slot();
                    let disabled = if locks.disable_called() {
                        self.st(side, user).called_move
                    } else if locks.disable_gone() {
                        // (A disabled Max Move, by id: see start_lock.)
                        self.st(side, user).disabled_move_id
                    } else {
                        self.moves_of(side, user)[usize::from(slot)]
                    };
                    // A status move used as a Z-Move goes ahead (`isZ && isZOrMaxPowered`).
                    disabled.is_some_and(|m| self.dex().move_data(m).id == data.id)
                        && !(self.champions() && data.flags.has("cantusetwice"))
                        && !(data.is_z && data.z_powered)
                }
                // Throat Chop and Imprison let a Z-Move through (`isZOrMaxPowered`), Heal Block
                // and Gravity any Z-Move (`isZ`), Taunt a status move used as one (and Me First).
                B::ThroatChop => data.flags.has("sound") && !z_or_max_powered,
                B::HealBlock => data.flags.has("heal") && !data.is_z,
                // (Gen 4's Taunt stops Me First too: data/mods/gen4/moves.ts.)
                B::Taunt => {
                    data.category == Category::Status
                        && !(data.is_z && data.z_powered)
                        && (data.id != "mefirst" || self.rules.generation <= 4)
                }
                B::Gravity => data.flags.has("gravity") && !data.is_z,
                B::Imprison(s, p) => {
                    data.id != "struggle" && !z_or_max_powered && self.knows_move(s, p, &data.id)
                }
                B::Confusion => self.confusion_before_move(side, user, data),
                // attract's: immobilized by love half the time.
                B::Attract => self.rng.chance(1, 2),
                // Champions: fully paralysed 1 time in 8; the base game, 1 in 4.
                // (Gen 4's: no roll for a Magic Guard holder.)
                B::Paralysis
                    if self.rules.generation <= 4
                        && self.has_ability(side, user, Ability::MagicGuard) =>
                {
                    false
                }
                B::Paralysis if self.rules.generation == 2 => self.rng.chance(63, 256),
                B::Paralysis => self.rng.chance(1, if self.champions() { 8 } else { 4 }),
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
                    } else if self.item(side, user).is_choice()
                        && data.id != "struggle"
                        && !self.dynamaxed(side, user)
                    {
                        let locked = match lock {
                            STRUGGLE => Some("struggle"),
                            slot if slot < STRUGGLE => self.moves_of(side, user)[usize::from(slot)]
                                .map(|m| self.dex().move_data(m).id.as_str()),
                            _ => None,
                        };
                        locked != Some(data.id.as_str())
                    } else {
                        false
                    }
                }
                // Gorilla Tactics': a move other than the one it locked into fails (Struggle
                // aside).
                // Truant's (priority 9): a Pokémon with `truant` loses it and loafs around;
                // one without gets it.
                B::Truant => {
                    if self.ability(side, user) != Ability::Truant {
                        false
                    } else if self.rules.generation <= 4 {
                        // Gen 4's: it loafs while it has `truant`, which the residual toggles.
                        self.st(side, user).volatiles.truant
                    } else if self.st(side, user).volatiles.truant {
                        self.st_mut(side, user).volatiles.truant = false;
                        true
                    } else {
                        self.add_volatile((side, user), "truant", (side, user));
                        false
                    }
                }
                B::SkyDrop(s, p) => {
                    let held =
                        self.st(s, p).volatiles.charging.sky_drop() == pokemon_code(side, user);
                    if held {
                        let state = self.st_mut(side, user);
                        state.active_move_actions = state.active_move_actions.saturating_sub(1);
                    }
                    held
                }
                // bide's: on its last turn it unleashes (or fails) instead of the move.
                B::Bide => {
                    self.st(side, user).volatiles.bide.duration() == 1 && {
                        self.bide_unleash(side, user);
                        true
                    }
                }
                B::GorillaTactics => {
                    self.ability(side, user) == Ability::GorillaTactics
                        && data.id != "struggle"
                        && !z_or_max_powered
                        && self
                            .gorilla_tactics_lock(side, user)
                            .is_some_and(|locked| locked != Some(data.id.as_str()))
                }
            };
            if stops {
                return false;
            }
        }
        true
    }

    /// Bide's onBeforeMove on the volatile's last turn: twice the damage stored, at the last
    /// Pokémon that dealt any (a random foe if it has left), through tryMoveHit (PrepareHit, then
    /// spreadMoveHit: no accuracy check, no Protect, no hit loop). With no damage stored or no
    /// target it fails, leaving the volatile to onMoveAborted.
    fn bide_unleash(&mut self, side: usize, user: u8) {
        let bide = self.st(side, user).volatiles.bide;
        if bide.source() == 0 || bide.total() == 0 {
            return;
        }
        let (s, p) = pokemon_from_code(bide.source());
        // `isActive`: false once a fainted Pokémon's faint has been processed.
        let target = if self.slot_of(s, p).is_some() && !self.mon(s, p).fainted() {
            (s, p)
        } else {
            match self.random_target(side, user, MoveTarget::Normal) {
                Some(t) => t,
                None => return,
            }
        };
        let data = self
            .dex()
            .bide_hit
            .as_ref()
            .expect("Bide's dex has its hit");
        // tryMoveHit's setActiveMove, then runEvent('PrepareHit'): Protean and Libero (Snatch's
        // onAnyPrepareHit leaves a move without `snatch`).
        self.active_target = pokemon_code(target.0, target.1);
        self.move_physical = true;
        let action = Action {
            kind: ActionKind::Move,
            side: side as u8,
            pokemon: user,
            ..Action::default()
        };
        self.protean(&action, data, Some(Type::Normal));
        let used = MoveUse {
            side,
            user,
            data,
            move_type: Some(Type::Normal),
            spread: false,
            after_round: false,
            physical: true,
            beat_up: [0; MAX_TEAM],
            parental_bond: false,
            present: None,
        };
        // Gen 3's tryMoveHit (data/mods/gen3/scripts.ts): the Invulnerability event, the type
        // immunity noted (no ignoreImmunity: a Ghost type is immune), the accuracy roll (100),
        // the TryHit event (Protect), then the immunity; after the hit, an Update.
        let gen3 = self.rules.generation == 3;
        // Gen 2's tryMoveHit: the Invulnerability event, the immunity, the TryHit event
        // (Protect), the accuracy roll (100: none); after the hit gotAttacked, no Update.
        if self.rules.generation == 2 {
            if self.misses_invulnerable(side, user, data, target)
                || !self.run_immunity(side, user, data, Some(Type::Normal), target)
                || self
                    .st(target.0, target.1)
                    .volatiles
                    .one_turn
                    .has(OneTurn::PROTECT)
                || !self.accuracy_check(side, user, data, true, target, false)
            {
                self.st_mut(side, user).volatiles.bide = Default::default();
                return;
            }
            let result = self.spread_move_hit(used, &[target], 1);
            self.st_mut(side, user).volatiles.bide = Default::default();
            if target != (side, user)
                && let Some(slot) = self.slot_of(target.0, target.1)
            {
                let damage = result.dealt.first().copied().flatten().unwrap_or(0);
                self.sides[target.0].slots[slot].gen2_attacked = (
                    pokemon_code(side, user),
                    self.dex().move_id("bide"),
                    damage.min(u32::from(u16::MAX)) as u16,
                );
            }
            return;
        }
        if gen3 {
            let immune = !self.run_immunity(side, user, data, Some(Type::Normal), target);
            if self.misses_invulnerable(side, user, data, target)
                || !self.accuracy_check(side, user, data, true, target, false)
                || self
                    .st(target.0, target.1)
                    .volatiles
                    .one_turn
                    .has(OneTurn::PROTECT)
                || self.ability_try_hit((side, user), data, Some(Type::Normal), target)
                || immune
            {
                self.st_mut(side, user).volatiles.bide = Default::default();
                return;
            }
        }
        let result = self.spread_move_hit(used, &[target], 1);
        self.st_mut(side, user).volatiles.bide = Default::default();
        if gen3 {
            // gotAttacked: Revenge's and Counter's record of the hit, and Mirror Move's.
            self.record_attacked_by((side, user), data, target);
            if let Some(Some(dealt)) = result.dealt.first().copied()
                && target != (side, user)
            {
                let (s, p) = target;
                let user_slot = self.slot_of(side, user);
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
            self.update();
        }
    }

    /// Bide's unleashed hit at `(s, p)`: getDamage's runImmunity for a Normal move with no
    /// `ignoreImmunity` (no ModifyMove ran: Scrappy gives none), which NegateImmunity can still
    /// lift (Foresight, Ring Target).
    pub(super) fn bide_hit_reaches(&self, (s, p): (usize, u8)) -> bool {
        let types = self.types(s, p);
        // (Gen 4's hit has `ignoreImmunity`: data/mods/gen4/moves.ts.)
        self.rules.generation <= 4
            || self.item(s, p) == ItemEffect::RingTarget
            || self.st(s, p).volatiles.foresight && types.contains(&Type::Ghost)
            || !self.dex().type_chart.immune(Type::Normal, &types)
    }

    /// Whether the Pokémon holds `skydrop`: Sky Drop's own volatile, which its twoturnmove's
    /// onStart adds as it lifts a target, until the drop's onTryHit removes it.
    pub(super) fn sky_drop_holder(&self, side: usize, pokemon: u8) -> bool {
        let charging = self.st(side, pokemon).volatiles.charging;
        charging
            .slot()
            .is_some_and(|slot| self.move_data(side, pokemon, slot).script == Script::SkyDrop)
    }

    /// The foe (any active one) holding `skydrop` with the Pokémon as its `source`: the
    /// Pokémon is in the air, held there.
    pub(super) fn sky_dropped_by(&self, side: usize, pokemon: u8) -> Option<(usize, u8)> {
        let code = pokemon_code(side, pokemon);
        let foe = 1 - side;
        (0..self.active_per_side())
            .filter_map(|slot| self.sides[foe].active[slot])
            .map(|p| (foe, p))
            .find(|&(s, p)| {
                self.st(s, p).volatiles.charging.sky_drop() == code && self.sky_drop_holder(s, p)
            })
    }

    /// `isSkyDropped`: the Pokémon holds `skydrop` or is held by a foe's.
    pub(super) fn sky_dropped(&self, side: usize, pokemon: u8) -> bool {
        self.sky_drop_holder(side, pokemon) || self.sky_dropped_by(side, pokemon).is_some()
    }

    /// The live holders of `skydrop`, each with the Pokémon it lifted: whose `onAny` handlers
    /// (Invulnerability, BasePower, DragOut) every such event gathers.
    pub(super) fn sky_drops(&self) -> impl Iterator<Item = ((usize, u8), (usize, u8))> + '_ {
        (0..2)
            .flat_map(|s| self.live_actives(s))
            .filter(|&(s, p)| self.sky_drop_holder(s, p))
            .map(|(s, p)| {
                let code = self.st(s, p).volatiles.charging.sky_drop();
                ((s, p), pokemon_from_code(code))
            })
    }

    /// Stance Change: an Aegislash (not transformed) takes its Blade forme for an attack and
    /// its Shield forme for King's Shield.
    fn stance_change(&mut self, side: usize, user: u8, data: &MoveData) {
        if self.ability(side, user) == Ability::StanceChange
            && self.st(side, user).transform.species.is_none()
            && (data.category != Category::Status || data.id == "kingsshield")
        {
            let dex = self.dex();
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
    }

    /// confusion's onBeforeMove: the counter runs down; while it lasts, the Pokémon hits itself
    /// a third of the time (half in gen 6; a typeless 40-power physical hit), which stops the
    /// move.
    fn confusion_before_move(&mut self, side: usize, user: u8, data: &MoveData) -> bool {
        let volatiles = &mut self.st_mut(side, user).volatiles;
        volatiles.confusion -= 1;
        if volatiles.confusion == 0 {
            return false;
        }
        // Gen 2's: half the time, then its own self-hit (data/mods/gen2/conditions.ts).
        if self.rules.generation == 2 {
            if self.rng.chance(1, 2) {
                return false;
            }
            let selfdestruct = data.effects.selfdestruct.is_some();
            self.gen2_confusion_hit(side, user, selfdestruct);
            return true;
        }
        // Gen 6's (data/mods/gen6/conditions.ts): half the time (`randomChance(1, 2)` spares it).
        let hits = if self.rules.generation <= 6 {
            !self.rng.chance(1, 2)
        } else {
            self.rng.chance(33, 100)
        };
        if !hits {
            return false;
        }
        // Gen 4's: getDamage(pokemon, pokemon, 40), the whole damage calculation for a typeless
        // physical move with no critical hit (data/mods/gen4/conditions.ts).
        if self.rules.generation <= 4 {
            let data = self.dex().confusion_hit.as_ref().expect("a dex with moves");
            let used = MoveUse {
                side,
                user,
                data,
                move_type: None,
                spread: false,
                after_round: false,
                physical: true,
                beat_up: [0; MAX_TEAM],
                parental_bond: false,
                present: None,
            };
            self.move_no_crit = true;
            let damage = self.get_damage(used, (side, user), 1);
            self.move_no_crit = false;
            self.move_damage(
                side,
                user,
                damage,
                Some((side, user)),
                false,
                super::hp::DamageEffect::Move,
            );
            return true;
        }
        // calculateStat for Attack, then Defense, each with ModifyBoost. Confusion makes the
        // Pokémon its own `activeTarget` first, so Unaware's handlers ignore nothing; gen 6's
        // does not (data/mods/gen6/conditions.ts): an Unaware move target has the Attack and
        // Defense stages ignored (its onAnyModifyBoost for the activePokemon).
        self.unaware_ties((side, user));
        self.unaware_ties((side, user));
        let mut boosts = self.st(side, user).boosts;
        if self.rules.generation <= 6 && self.unaware_ignores((side, user), (side, user), true) {
            boosts[0] = 0;
            boosts[1] = 0;
        }
        // Gen 4's Simple doubles them as they are read.
        for stage in &mut boosts[..2] {
            *stage = self.read_stage((side, user), i32::from(*stage)) as i8;
        }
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
            !self.rules.math_trunc(),
        );
        self.move_damage(
            side,
            user,
            damage,
            Some((side, user)),
            false,
            super::hp::DamageEffect::Move,
        );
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
        // Gens 2-4's onModifyMove (data/mods/gen4/moves.ts, gen 3's, gen 2's): `move.allies` is
        // every party member that has neither fainted nor a status, the user too only without
        // one; each entry its team index plus 1 (see get_damage: gens 2 and 3's hits are
        // special, gen 4's physical, each with the member's base Attack against the target's
        // base Defense; gen 2's with the member's level).
        if (2..=4).contains(&self.rules.generation) {
            let members = self.sides[side].in_battle().filter(|&p| {
                let mon = self.mon(side, p);
                !mon.fainted() && mon.status == Status::None
            });
            for (entry, p) in powers.iter_mut().zip(members) {
                *entry = p + 1;
            }
            return powers;
        }
        let members = self.sides[side].in_battle().filter(|&p| {
            let mon = self.mon(side, p);
            p == user || !mon.fainted() && mon.status == Status::None
        });
        for (power, p) in powers.iter_mut().zip(members) {
            // The set's species: a transformed user counts as itself (and a Mega Evolved one
            // as its base forme).
            let set_species = self.sheet(side, p).set_species;
            let base_attack = self.dex().species(set_species).base_stats[stat::ATK];
            *power = (5 + base_attack / 10) as u8;
        }
        powers
    }

    /// Gorilla Tactics' `choiceLock`: `None` for no lock, else the locked move's id (`None`
    /// for a move the Pokémon does not have).
    pub(super) fn gorilla_tactics_lock(&self, side: usize, pokemon: u8) -> Option<Option<&str>> {
        match self.st(side, pokemon).ability_state {
            0 => None,
            GORILLA_GONE => Some(None),
            slot => Some(
                self.moves_of(side, pokemon)[usize::from(slot - 1)]
                    .map(|m| self.dex().move_data(m).id.as_str()),
            ),
        }
    }

    /// `deductPP` on the Pokémon's `lastMove`: up to `amount`, never below 0. Returns the PP cut
    /// (none without a last move from a move slot, or with that move out of PP).
    pub(super) fn deduct_last_move_pp(&mut self, side: usize, pokemon: u8, amount: u8) -> u8 {
        // Spite's and Eerie Spell's: none after a Z-Move (`isZ`).
        if self.last_move_is_z(side, pokemon) {
            return 0;
        }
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
            self.sides[side].slots[slot].move_result = result;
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

    /// Greninja-Ash (gen 8's Battle Bond forme) with Battle Bond, not transformed: Water
    /// Shuriken's basePowerCallback and Battle Bond's onModifyMove.
    pub(super) fn ash_greninja(&self, side: usize, pokemon: u8) -> bool {
        self.has_ability(side, pokemon, Ability::BattleBond)
            && !self.transformed(side, pokemon)
            && self.dex().species(self.species_of(side, pokemon)).id == "greninjaash"
    }

    /// Protean's and Libero's onPrepareHit, once per switch-in (`ability_state`; gen 8's, data/
    /// mods/gen8/abilities.ts, for every move): the user's type becomes the move's, unless it
    /// already is that type alone; not for a bounced move, a future move or a move that calls
    /// another.
    fn protean(&mut self, action: &Action, data: &MoveData, move_type: Option<Type>) {
        let (side, user) = (usize::from(action.side), action.pokemon);
        if matches!(self.ability(side, user), Ability::Protean | Ability::Libero)
            && (self.rules.generation <= 8 || self.st(side, user).ability_state == 0)
            && !action.has(Action::BOUNCED)
            && !self.snatching
            && !data.flags.has("futuremove")
            && !data.script.calls_move()
            && let Some(t) = move_type
            && self.types(side, user).to_vec() != [t]
            && self.set_types(side, user, &[t])
        {
            self.st_mut(side, user).ability_state = 1;
        }
    }

    /// `beingCalledBack || switchFlag`: the Pokémon is switching out (Pursuit's power and
    /// accuracy).
    pub(super) fn switching_out(&self, side: usize, pokemon: u8) -> bool {
        self.called_back == pokemon_code(side, pokemon) || self.mon(side, pokemon).switch_flag()
    }

    /// Snatch's onAnyPrepareHit (priority -1): for a snatchable move (not one already snatched),
    /// the first active Pokémon holding `snatch` (faster first, ties shuffled) loses it and uses
    /// the move itself (useMove, its `sourceEffect` Snatch); the move's own user fails. The
    /// holders' handlers are sorted for every move (tied holders shuffle), whatever the move,
    /// gathered as findEventHandlers does for the user's event: its own side's first.
    fn snatch(&mut self, (user_side, user): (usize, u8), data: &'static MoveData) -> bool {
        let mut holders: Handlers<(usize, u8)> = Handlers::new();
        for s in [user_side, 1 - user_side] {
            for slot in 0..self.active_per_side() {
                if let Some(p) = self.sides[s].active[slot]
                    && self.mon(s, p).hp > 0
                    && self.sides[s].slots[slot]
                        .volatiles
                        .one_turn
                        .has(OneTurn::SNATCH)
                {
                    holders.push(self.handler((s, p), -1, sub_order::CONDITION, (s, p)));
                }
            }
        }
        if holders.is_empty() {
            return false;
        }
        self.sort_handlers(&mut holders);
        // (A snatched move, `sourceEffect` Snatch, is not snatched again; gen 4's condition
        // has no such check, so a second holder takes it.)
        if !data.flags.has("snatch")
            || data.is_z
            || data.is_max
            || self.snatching && self.rules.generation >= 5
        {
            return false;
        }
        // A holder in a Sky Drop (`isSkyDropped`) lets it go by.
        let Some((s, p)) = holders
            .iter()
            .map(|h| h.effect)
            .find(|&(s, p)| !self.sky_dropped(s, p))
        else {
            return false;
        };
        self.st_mut(s, p).volatiles.one_turn.remove(OneTurn::SNATCH);
        // Gen 4's (data/mods/gen4/moves.ts) checks Pressure: runEvent('DeductPP') on the move's
        // user, whose Pressure costs the snatcher's Snatch a PP more.
        if self.rules.generation <= 4
            && (user_side, user) != (s, p)
            && self.has_ability(user_side, user, Ability::Pressure)
        {
            let dex = self.dex();
            if let Some(slot) = self
                .moves_of(s, p)
                .iter()
                .position(|m| m.is_some_and(|m| dex.move_data(m).id == "snatch"))
            {
                let pp = self.pp_mut(s, p, slot as u8);
                *pp = pp.saturating_sub(1);
            }
        }
        self.st_mut(s, p).called_move = data.move_id;
        let target = self.called_target(s, p, data);
        let target = if data.target == MoveTarget::SelfTarget {
            Some((s, p))
        } else {
            target
        };
        let snatched = Action {
            kind: ActionKind::Move,
            side: s as u8,
            pokemon: p,
            move_slot: CALLED,
            target: target.map_or(0, |t| self.loc_of(s, t)),
            move_id: data.move_id,
            priority: data.priority,
            ..Action::default()
        };
        // (useMove's setActiveMove leaves the snatcher the active Pokémon.) Snatch's useMove
        // has no sourceEffect: the snatched move takes no `ignoreAbility` from the move it
        // took (a Mold Breaker's does not reach the snatcher's Simple).
        let was_snatching = std::mem::replace(&mut self.snatching, true);
        let breaker = std::mem::replace(&mut self.ability_breaker, 0);
        self.use_move(&snatched, data, target, false, false, Some(CALLED));
        self.ability_breaker = breaker;
        self.snatching = was_snatching;
        true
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
        // runEvent('Swap') for the ally, then the user: Healing Wish's and Lunar Dance's onSwap.
        self.wishes_swap(side, ally);
        self.wishes_swap(side, pokemon);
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

    /// addPseudoWeather('gravity'), which fails while it is up (no onFieldRestart): 5 turns, and
    /// its onFieldStart ends Fly, Bounce and a Sky Drop's `skydrop` (their move is cancelled),
    /// Magnet Rise and Telekinesis. Returns whether it started.
    pub(super) fn start_gravity(&mut self) -> bool {
        if self.field.gravity > 0 {
            return false;
        }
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
                if matches!(self.semi_invulnerable(s, p), Some("fly" | "bounce"))
                    || self.sky_drop_holder(s, p)
                {
                    self.st_mut(s, p).volatiles.charging = Default::default();
                    self.queue.cancel(s as u8, p);
                }
                let volatiles = &mut self.st_mut(s, p).volatiles;
                volatiles.assorted.set_magnet_rise(0);
                volatiles.telekinesis = 0;
            }
        }
        self.pseudo_weather_change();
        true
    }

    /// `runEvent('StallMove')`: with a `stall` counter, succeed 1 time in the counter, and drop
    /// the counter on failure.
    pub(super) fn stall_move(&mut self, side: usize, pokemon: u8) -> bool {
        let power = self.st(side, pokemon).volatiles.stall_power;
        if power == 0 {
            return true;
        }
        // Gen 2's counter starts at 127 and halves (a float) on each restart: randomChance of
        // its floor (127 again once that is 0) in 255, and a failure keeps it
        // (data/mods/gen2/conditions.ts).
        if self.rules.generation == 2 {
            let counter = 127u32 >> (power - 1).min(31);
            return self
                .rng
                .chance(if counter == 0 { 127 } else { counter }, 255);
        }
        // Gen 5's counter doubles up to 256, which leaves 1 in 2^32, and a failure keeps it
        // (data/mods/gen5/conditions.ts).
        if self.rules.generation <= 5 {
            return if power >= 8 {
                self.rng.one_in_2_32()
            } else {
                self.rng.chance(1, 2u32.pow(u32::from(power)))
            };
        }
        let success = self.rng.chance(1, 3u32.pow(u32::from(power)));
        if !success {
            let volatiles = &mut self.st_mut(side, pokemon).volatiles;
            volatiles.stall_power = 0;
            volatiles.stall_duration = 0;
        }
        success
    }

    /// The type of a move as used (`ModifyType`): typeless Struggle (`None`, onModifyMove: no
    /// immunity, effectiveness or STAB), the move's own changes, the user's ability's
    /// (Normalize's priority 1, the others' -1), then Electrify's and Ion Deluge's (-2).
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
            ability => match self.type_changer_type(side, user, data, ability, own) {
                Some(t) => Some(t),
                None => own,
            },
        };
        // Electrify's onModifyType: any move but Struggle is Electric. Ion Deluge's (-2 too, a
        // field condition's: after a user's volatile): a Normal move is Electric.
        let move_type = if self.st(side, user).volatiles.assorted.electrify() && !struggle
            || self.field.ion_deluge > 0 && move_type == Some(Type::Normal)
        {
            Some(Type::Electric)
        } else {
            move_type
        };
        // Gen 6's Normalize also has an onModifyMove (data/mods/gen6/abilities.ts), after every
        // ModifyType: a move Normal in the data keeps the type it now has, any other (but
        // Struggle) is Normal. Gen 4's makes every move but Struggle Normal
        // (data/mods/gen4/abilities.ts): Weather Ball and Hidden Power too.
        if self.rules.generation <= 6
            && self.ability(side, user) == Ability::Normalize
            && (data.move_type != Type::Normal || self.rules.generation <= 4)
            && !struggle
        {
            Some(Type::Normal)
        } else {
            move_type
        }
    }

    /// Whether an -ate ability or Normalize changed the move's type (`typeChangerBoosted`),
    /// which earns it 4915/4096 power even if Electrify then changed it again. Not a future
    /// move's delayed hit, a copy of the move that ModifyType never saw.
    pub(super) fn type_changer_boosted(&self, side: usize, user: u8, data: &MoveData) -> bool {
        let struggle = data.id == "struggle";
        if struggle && self.move_struggle_ate {
            return true;
        }
        let own = self.own_move_type(side, user, data, struggle);
        // Gen 6's Normalize boosts nothing.
        !data.flags.has("futuremove")
            && !(self.rules.generation <= 6 && self.ability(side, user) == Ability::Normalize)
            && own.is_some()
            && self
                .type_changer_type(side, user, data, self.ability(side, user), own)
                .is_some()
    }

    /// The type `ability`'s onModifyType gives a move whose own type is `own`, if it changes
    /// it: the -ates' a Normal move's, Normalize's any move's, except the moves each leaves
    /// alone, a Terastallized user's Tera Blast and a damaging Z-Move.
    fn type_changer_type(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        ability: Ability,
        own: Option<Type>,
    ) -> Option<Type> {
        let tera_blast = data.script == Script::TeraBlast && self.mon(side, user).terastallized();
        match ability {
            _ if tera_blast || data.is_z && data.category != Category::Status => None,
            Ability::Normalize if !NORMALIZE_KEEPS.contains(&data.id.as_str()) => {
                Some(Type::Normal)
            }
            _ if own != Some(Type::Normal) || NO_MODIFY_TYPE.contains(&data.id.as_str()) => None,
            ability => type_changer(ability),
        }
    }

    /// The Pokémon is Terapagos-Stellar (`species.name`).
    pub(super) fn terapagos_stellar(&self, side: usize, pokemon: u8) -> bool {
        self.dex().species(self.species_of(side, pokemon)).id == "terapagosstellar"
    }

    /// The move's type after its own onModifyType.
    pub(super) fn own_move_type(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        struggle: bool,
    ) -> Option<Type> {
        // (Gens 2-4's Beat Up's onModifyMove makes it typeless: `???`.)
        if struggle || data.script == Script::BeatUp && (2..=4).contains(&self.rules.generation) {
            None
        } else if data.script == Script::TeraBlast
            && let Some(tera) = self.terastallized_type(side, user)
        {
            // onModifyType: the Tera type.
            Some(tera)
        } else if data.script == Script::TeraStarstorm && self.terapagos_stellar(side, user) {
            // onModifyType: Stellar from Terapagos-Stellar.
            Some(Type::Stellar)
        } else if data.script == Script::HiddenPower {
            // onModifyType: the user's `hpType` (its own, even transformed; gen 4's Transform
            // copies it).
            Some(self.hp_sheet(side, user).hp_type)
        } else if data.script == Script::NaturalGift {
            // onModifyType: its berry's type, fixed as the move began (the berry's own type
            // while it is still held and not ignored, before then).
            Some(match self.natural_gift {
                Some((code, t, _)) if code == pokemon_code(side, user) => t,
                _ => self
                    .natural_gift_of(side, user)
                    .map_or(data.move_type, |(t, _)| t),
            })
        } else if data.script == Script::RagingBull {
            // onModifyType: a Paldean Tauros's own type.
            Some(
                match self
                    .dex()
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
        } else if data.script == Script::IvyCudgel {
            // onModifyType: the mask's type.
            Some(
                match self
                    .dex()
                    .species(self.species_of(side, user))
                    .name
                    .as_str()
                {
                    "Ogerpon-Wellspring" | "Ogerpon-Wellspring-Tera" => Type::Water,
                    "Ogerpon-Hearthflame" | "Ogerpon-Hearthflame-Tera" => Type::Fire,
                    "Ogerpon-Cornerstone" | "Ogerpon-Cornerstone-Tera" => Type::Rock,
                    _ => data.move_type,
                },
            )
        } else if data.script == Script::AuraWheel {
            // onModifyType: Dark from Morpeko-Hangry.
            Some(
                if self.dex().species(self.species_of(side, user)).name == "Morpeko-Hangry" {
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
        } else if data.script == Script::Judgment {
            // onModifyType: the type of the user's Plate (`onPlate`; not a Z-Crystal's), Memory (Multi-Attack's runEvent('Memory'): the item's `onMemory`) or Drive
            // (Techno Blast's, `onDrive`), unless its item is ignored (Klutz, Magic Room).
            let key = match data.id.as_str() {
                "multiattack" => "onMemory",
                "technoblast" => "onDrive",
                _ => "onPlate",
            };
            // A Z-Crystal's `onPlate` (Arceus's type with Multitype) does not count here.
            let item_type = self
                .mon(side, user)
                .item()
                .filter(|_| !self.ignoring_item(side, user))
                .filter(|&id| self.dex().item(id).z_crystal.is_none())
                .and_then(|id| self.dex().item(id).extra.get(key))
                .and_then(|t| t.as_str())
                .and_then(Type::from_name);
            Some(item_type.unwrap_or(data.move_type))
        } else if data.script == Script::RevelationDance {
            // onModifyType: the user's first type, or its second while the first is `???`
            // (Burn Up and Double Shock's removed type), or `???` if that is all it has.
            // (Terastallized, `getTypes` gives the Tera type.)
            Some(
                self.types(side, user)
                    .first()
                    .copied()
                    .unwrap_or(Type::Unknown),
            )
        } else if data.script == Script::WeatherBall {
            // onModifyType: the weather's type (none for strong winds).
            Some(match self.weather_of((side, user), true).base() {
                Weather::Sun => Type::Fire,
                Weather::Rain => Type::Water,
                Weather::Sand => Type::Rock,
                Weather::Snow | Weather::Hail => Type::Ice,
                _ => data.move_type,
            })
        } else if let Some(combo) = self.move_pledge_combo(side, user, data) {
            // A combined pledge's onModifyMove (after ModifyType's own handlers, before the
            // abilities' and Electrify's).
            Some(combo.move_type())
        } else {
            Some(data.move_type)
        }
    }

    /// `runMove` + `useMoveInner` + `trySpreadMoveHit`.
    pub(super) fn run_move(&mut self, action: Action) {
        // Gen 1 replaces the whole pipeline (data/mods/gen1/scripts.ts).
        if self.rules.generation == 1 {
            self.gen1_run_move(action);
            return;
        }
        self.run_move_as(action, false);
    }

    /// `runMove`, with `externalMove` for a Dancer's copy: no OverrideAction (Encore), no PP
    /// spent and no `lastMove`, and no lock into a rampage it was not already in. Returns
    /// whether the move went ahead (not stopped before use, where clearActiveMove(true) leaves
    /// `battle.lastMove` as it was).
    fn run_move_as(&mut self, mut action: Action, external: bool) -> bool {
        let side = usize::from(action.side);
        let last_move_before = self.last_move;
        let user = action.pokemon;
        let mut data = self.move_data(side, user, action.move_slot);
        // Struggle held in a slot (spending its PP) is Struggle too: Showdown checks the id.
        let struggle = action.move_slot == STRUGGLE || data.id == "struggle";
        // runMove's `maxMove` (not for a Dancer's copy): the move as written becomes its Max
        // Move, which BeforeMove sees and becomes `lastMove`; useMove picks the Max Move again
        // after the move's type changes (see below). Its `zMove` likewise: the move is its Z-Move
        // from here on, aimed as the Z-Move named in the choice.
        let max = action.max && !external && action.move_slot < STRUGGLE;
        let z = action.z && !external && action.move_slot < STRUGGLE;
        let base_data = data;
        if max {
            data = self.max_move_data(side, user, data, data.move_type);
        }
        if z {
            data = self.active_z_move(side, user, data, data.move_type);
        }
        let state = self.st_mut(side, user);
        state.active_move_actions = state.active_move_actions.saturating_add(1);
        // setActiveMove (before BeforeMove): the user is `activePokemon`.
        self.active_pokemon = pokemon_code(side, user);
        self.move_external = external;
        // getTarget: Snipe Shot keeps to its original target while it is still on the field (and,
        // champions, not commanding), as does any move of a Stalwart Pokémon.
        let original = action.original_target.checked_sub(1).map(|code| {
            let code = usize::from(code);
            (code / MAX_TEAM, (code % MAX_TEAM) as u8)
        });
        let mut target = match original {
            Some((s, p))
                if (matches!(data.script, Script::SnipeShot | Script::SkyDrop)
                    || self.tracks_target(side, user))
                    && self.slot_of(s, p).is_some()
                    && !self.mon(s, p).fainted()
                    && !self.commanding_target(s, p) =>
            {
                Some((s, p))
            }
            // A Curse resolved as targeting its user still does, if a Ghost type now. (Not as a
            // Z-Move: runMove's getTarget reads the Z-Move by name, Curse as written, a `normal`
            // move, whose fainted foe target draws a random one; ModifyMove then turns it at
            // the user.)
            _ if action.has(Action::SELF_CURSE) && data.script == Script::Curse && !z => {
                Some((side, user))
            }
            // A Max Move aims as the Max Move named in the choice.
            _ if max => self.get_target(side, user, data, action.target),
            _ if z => {
                let aim = self.chosen_z_move(side, user, self.aimed_move_data(&action));
                self.get_target(side, user, aim, action.target)
            }
            _ => self.get_target(side, user, self.aimed_move_data(&action), action.target),
        };
        // The base game's runEvent('OverrideAction'), Encore's: a Pokémon encored after it chose
        // another move uses the encored one instead, keeping the chosen move's priority, at a
        // random target. (Champions changes the queued action when Encore starts instead.)
        let locks = self.st(side, user).volatiles.locks;
        if !self.champions()
            && !external
            && !struggle
            && !max
            && !z
            && locks.encore() > 0
            && !locks.encore_gone()
            && action.move_slot != locks.encore_slot()
        {
            action.move_slot = locks.encore_slot();
            data = self.move_data(side, user, action.move_slot);
            // getRandomTarget reads the move as written (Curse's random foe draws), then a
            // non-Ghost user's Curse turns at itself (ModifyMove), drawing nothing more.
            let written = self.moves_of(side, user)[usize::from(action.move_slot)]
                .map_or(data.target, |id| self.dex().move_data(id).target);
            target = self.random_target(side, user, written);
            if data.target == MoveTarget::SelfTarget {
                target = Some((side, user));
            }
        }

        self.active_move = data.move_id;
        // runMove's setActiveMove comes before BeforeMove: the move's target is the
        // `activeTarget` gen 6's confusion keeps (see `confusion_before_move`).
        if self.rules.generation <= 6 {
            let (s, p) = target.unwrap_or((side, user));
            self.active_target = pokemon_code(s, p);
        }
        // BeforeMove: a Pokémon that cannot move (full paralysis, sleep, freeze) spends no PP.
        // Its false counts as a failed move; mustrecharge's null does not.
        let recharging = self.st(side, user).volatiles.must_recharge > 0;
        // A foe's `skydrop` holding the Pokémon stops it first (priority 12), with null.
        let held_aloft = self
            .sky_dropped_by(side, user)
            .is_some_and(|(s, p)| self.mon(s, p).hp > 0);
        let can_move = self.before_move(side, user, data);
        // MoveAborted, for a Pokémon that cannot move: Charge's, twoturnmove's and Destiny Bond's
        // handlers (all its own conditions) tie, which draws a shuffle.
        if !can_move {
            let volatiles = &self.st(side, user).volatiles;
            // (Gen 2's lockedmove has one too: it ends, with no confusion.)
            let present = [
                volatiles.assorted.charge(),
                volatiles.charging.two_turn() > 0,
                volatiles.lingering.destiny_bond(),
                volatiles.bide.duration() > 0,
                volatiles.rampage.locked() > 0 && self.rules.generation == 2,
            ];
            self.tie_draw(present.iter().filter(|&&h| h).count());
            // bide's onMoveAborted: it ends.
            self.st_mut(side, user).volatiles.bide = Default::default();
            if self.rules.generation == 2 {
                self.st_mut(side, user).volatiles.rampage.end_locked();
            }
        }
        // Destiny Bond ends when the Pokémon tries another move (its onBeforeMove, priority -1,
        // after every other handler) or cannot move at all (onMoveAborted).
        if !can_move || data.script != Script::DestinyBond {
            self.st_mut(side, user)
                .volatiles
                .lingering
                .set_destiny_bond(false);
        }
        // Charge's onMoveAborted: an Electric move that cannot be used still ends it (gen 8's,
        // data/mods/gen8/moves.ts: any move but Charge).
        if !can_move
            && (data.move_type == Type::Electric || self.rules.generation <= 8)
            && data.script != Script::Charge
        {
            self.st_mut(side, user).volatiles.assorted.set_charge(false);
        }
        // twoturnmove's onMoveAborted: the charge is lost.
        if !can_move {
            self.st_mut(side, user).volatiles.charging = Default::default();
        }
        if !can_move {
            // mustrecharge's onBeforeMove returns null, as does skydrop's; the others false.
            let result = if recharging || held_aloft {
                MoveResult::Null
            } else {
                MoveResult::Failure
            };
            self.set_move_result(side, user, result);
            // Gen 2's runMove: AfterMoveSelf after MoveAborted (data/mods/gen2/scripts.ts).
            if self.rules.generation == 2 {
                self.gen2_after_move_self(side, user);
            }
            return false;
        }
        // A recharge turn whose `mustrecharge` is already gone (a Dancer copy met it first) has
        // no locked move and no PP to spend: `cant nopp`, a failure, and no `lastMove`.
        if action.move_slot == RECHARGE {
            self.set_move_result(side, user, MoveResult::Failure);
            return false;
        }
        // Focus Punch's beforeMoveCallback: a Pokémon that lost its focus cannot move (a failure,
        // spending no PP). Bide's: neither can one still biding (no PP, no `lastMove`).
        // (Gen 4's fails at its onTry instead, after spending PP.)
        if data.script == Script::FocusPunch
            && self.st(side, user).volatiles.lost_focus
            && self.rules.generation >= 5
            || data.script == Script::Bide && self.st(side, user).volatiles.bide.duration() > 0
        {
            self.set_move_result(side, user, MoveResult::Failure);
            return false;
        }
        // A move the Pokémon is locked into (the second turn of a two-turn move, a rampage or an
        // uproar) costs no PP.
        let volatiles = &self.st(side, user).volatiles;
        let locked =
            external || volatiles.charging.two_turn() > 0 || volatiles.locked_slot().is_some();
        // Dancer's Petal Dance hack (`noLock`): a copy by a Pokémon not already in a rampage
        // leaves none.
        let no_lock = external && volatiles.rampage.locked() == 0;

        // PP is spent before anything else can fail; with none left (an instructed move used its
        // last PP), the Pokémon cannot move. Struggle and the recharge turn have no move slot to
        // spend PP from.
        if action.move_slot < 4 && !locked {
            // deductPP marks the slot used (Last Resort), even with no PP left.
            self.st_mut(side, user).moves_used |= 1 << action.move_slot;
        }
        // deductPP finds no slot for a move the Pokémon does not know (an instructed move a
        // calling move had used): it cannot move, after BeforeMove has run.
        if action.move_slot == CALLED && !locked {
            self.set_move_result(side, user, MoveResult::Failure);
            return false;
        }
        if action.move_slot < 4 && !locked {
            let pp = self.pp_mut(side, user, action.move_slot);
            if *pp == 0 {
                self.set_move_result(side, user, MoveResult::Failure);
                return false;
            }
            *pp -= 1;
        }
        // deductPP finds the slot by the move's id: Struggle for want of PP spends a held
        // Struggle's PP (if it has any left) and marks that slot used.
        if action.move_slot == STRUGGLE
            && !locked
            && let Some(slot) = self.held_struggle(side, user)
        {
            self.st_mut(side, user).moves_used |= 1 << slot;
            let pp = self.pp_mut(side, user, slot);
            *pp = pp.saturating_sub(1);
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
        // (Gen 2's moveUsed leaves no `lastMove` for Metronome, Mimic, Mirror Move, Sketch,
        // Sleep Talk and Transform: sim/pokemon.ts.)
        let gen2_no_last = self.rules.generation == 2
            && matches!(
                data.id.as_str(),
                "metronome" | "mimic" | "mirrormove" | "sketch" | "sleeptalk" | "transform"
            );
        let gen2 = self.rules.generation == 2;
        if !external {
            let locks = &mut self.st_mut(side, user).volatiles.locks;
            locks.set_last_move(last_slot);
            locks.set_last_move_target(action.target);
            locks.set_last_move_max(data.is_max);
            locks.set_last_move_z(z);
            if gen2_no_last {
                locks.clear_last_move();
            }
            // Gen 2's `lastMoveEncore`: the chosen move's slot (none after a calling move).
            if gen2 {
                let slot =
                    (action.move_slot < STRUGGLE && !gen2_no_last).then_some(action.move_slot);
                locks.set_last_move_encore(slot);
            }
        }
        // A Z-Move: an Illusion ends, and the side has used its Z-Move.
        if z {
            self.use_z_power(side, user);
        }
        // A pledge another moved forward (its action's `sourceEffect`): this pledge combines
        // with it. Any other action drops it.
        let source = self.pledge_source.take();
        self.move_pledge = match source {
            Some((code, pledge)) if code == pokemon_code(side, user) => pledge,
            _ => 0,
        };
        // A Struggle held as a move is its own Max Move: the ModifyType before getActiveMaxMove
        // runs on Normal-type Struggle, which an -ate makes its type, boosted (Normalize's list
        // leaves Struggle alone), before Struggle's onModifyMove makes it typeless.
        if max && data.id == "struggle" {
            self.move_struggle_ate = matches!(
                self.ability(side, user),
                Ability::Aerilate
                    | Ability::Pixilate
                    | Ability::Refrigerate
                    | Ability::Dragonize
                    | Ability::Galvanize
            );
        }
        // useMoveInner: a Max Move is picked for the move's type after its ModifyType (Weather
        // Ball's in rain is Max Geyser), with Max Guard for a Status move.
        let data = if max {
            let move_type = if base_data.category == Category::Status {
                base_data.move_type
            } else {
                self.max_base_type(side, user, base_data)
            };
            self.max_move_data(side, user, base_data, move_type)
        } else {
            data
        };
        // useMoveInner: a Weather Ball used as a Z-Move is the Z-Move of its type in the weather
        // (its own ModifyType first).
        let base_type = if z && base_data.script == Script::WeatherBall {
            self.own_move_type(side, user, base_data, false)
                .unwrap_or(base_data.move_type)
        } else {
            base_data.move_type
        };
        let data = if z && base_data.script == Script::WeatherBall {
            self.active_z_move(side, user, base_data, base_type)
        } else {
            data
        };
        let chosen = data;
        let (data, result) = self.use_move(&action, data, target, struggle, false, None);
        // `lastMoveUsed` was the move as written, with its type after ModifyType (a Status
        // move's own).
        if max && self.slot_of(side, user).is_some() {
            let used_type = if base_data.category == Category::Status {
                base_data.move_type
            } else {
                self.max_base_type(side, user, base_data)
            };
            self.st_mut(side, user).last_used_type = used_type as u8 + 1;
        }
        // `lastMoveUsed` of a damaging move used as a Z-Move is the move itself, with no
        // ModifyType but Weather Ball's own.
        if z && base_data.category != Category::Status && self.slot_of(side, user).is_some() {
            self.st_mut(side, user).last_used_type = base_type as u8 + 1;
        }
        self.move_pledge = 0;
        // runMove's `moveDidSomething` is the chosen move's own useMove: a calling move that
        // called something (Metronome, Copycat, Sleep Talk) did, whatever the called move did.
        let did_something = !std::mem::take(&mut self.move_did_nothing)
            && (result == MoveResult::Success || !std::ptr::eq(chosen, data));
        // runMove: `lastSuccessfulMoveThisTurn` is the move used, if it did something (a
        // Pokémon that could not move leaves it as it was).
        self.field.last_successful_move = if did_something { data.move_id } else { None };
        // No move is infiltrating any more. (It still ignores abilities until clearActiveMove,
        // after phazing.)
        self.infiltrator = 0;
        self.protect_pierced = 0;
        self.active_move = None;
        self.natural_gift = None;
        // clearActiveMove at the end of the action: the move used becomes `battle.lastMove` (a
        // Max Move by its `baseMove`, which Copycat uses). Gen 4 and before: the outermost move
        // (runMove puts `oldActiveMove` back): a Copycat that called Iron Head leaves Copycat.
        let last = if self.rules.generation <= 4 {
            chosen
        } else {
            data
        };
        self.last_move = if last.id == "struggle" {
            LastMove::Struggle
        } else if last.z_powered {
            LastMove::Z
        } else {
            last.base_move
                .or(last.move_id)
                .map_or(LastMove::None, LastMove::Move)
        };
        // AfterMove: Spit Up's stockpile goes; Charge ends after an Electric move; Beak Blast's
        // volatile goes; lockedmove ends on its last turn; every live White Herb holder checks
        // its stages, and Mirror Herb and Eject Pack holders waiting for it use theirs
        // (onAnyAfterMove, as Opportunist's). The handlers are sorted first: Charge's and
        // lockedmove's tie, as do equally fast holders. runEvent gathers them only while
        // the user or the move's target is active (Healing Wish's fainted user: none, no sort).
        let gathers = !self.mon(side, user).fainted()
            || target
                .is_some_and(|(s, p)| self.slot_of(s, p).is_some() && !self.mon(s, p).fainted());
        if gathers && let Some(slot) = self.slot_of(side, user) {
            #[derive(Clone, Copy)]
            enum AfterMove {
                LockedMove,
                Charge,
                Item((usize, u8), ItemEffect),
                Opportunist((usize, u8)),
                Choice,
            }
            let volatiles = self.sides[side].slots[slot].volatiles;
            let mut handlers: Handlers<AfterMove> = Handlers::new();
            // (Gen 4's lockedmove has no onAfterMove: it ends with its duration, at the
            // residual, data/mods/gen4/conditions.ts.)
            if volatiles.rampage.locked() > 0 && self.rules.generation >= 5 {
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
            // Few Pokémon hold these items or have Opportunist: gather each kind only if one
            // does (the same handlers, in the same order).
            let kinds = [
                ItemEffect::WhiteHerb,
                ItemEffect::MirrorHerb,
                ItemEffect::EjectPack,
            ];
            let opportunist = (0..2)
                .flat_map(|s| self.live_actives(s))
                .any(|(s, p)| self.st(s, p).ability == Ability::Opportunist);
            if self.any_holds(&kinds) {
                handlers.extend(self.waiting_item_handlers(&kinds, AfterMove::Item));
            }
            if opportunist {
                handlers.extend(self.opportunist_handlers(AfterMove::Opportunist));
            }
            // Gen 4's Choice items (data/mods/gen4/items.ts): onAfterMove adds choicelock.
            if self.rules.generation <= 4 && self.held_item(side, user).is_choice() {
                handlers.push(self.handler((side, user), 0, sub_order::ITEM, AfterMove::Choice));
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
                    AfterMove::Item(holder, kind) => {
                        self.waiting_item(holder, kind, (side, user));
                    }
                    AfterMove::Opportunist(holder) => self.opportunist_copy(holder),
                    AfterMove::Choice => self.choice_lock_gen4(side, user),
                }
            }
        }
        if data.script == Script::SpitUp {
            self.end_stockpile(side, user);
        }
        // Gen 4's Healing Wish and Lunar Dance (their own onAfterMove): the user's switchFlag, as
        // U-turn's, fainted or not, so its replacement comes in mid-turn (data/mods/gen4).
        if data.script == Script::HealingWish
            && self.rules.generation <= 4
            && self.slot_of(side, user).is_some()
        {
            self.mon_mut(side, user).set_switch_flag(true);
        }
        // Rollout's onAfterMove: a fifth hit with fewer contact hits (gen 7's Disguise took
        // some off) leaves `rolloutstorage` with them.
        let repeats = self.st(side, user).volatiles.repeats;
        if data.script == Script::Rollout
            && repeats.rollout() > 0
            && repeats.rollout_hits() == 5
            && repeats.rollout_contact_hits() < 5
            && self.add_volatile((side, user), "rolloutstorage", (side, user))
        {
            let repeats = &mut self.st_mut(side, user).volatiles.repeats;
            repeats.set_rollout_storage(2, repeats.rollout_contact_hits());
        }
        if data.script == Script::BeakBlast && self.slot_of(side, user).is_some() {
            self.st_mut(side, user)
                .volatiles
                .one_turn
                .remove(OneTurn::BEAK_BLAST);
        }
        // Charge's onAfterMove: an Electric move ends it (gen 8's: any move but Charge).
        if (self.rules.generation <= 8
            || self.move_type(side, user, data, struggle) == Some(Type::Electric))
            && data.script != Script::Charge
            && self.slot_of(side, user).is_some()
        {
            self.st_mut(side, user).volatiles.assorted.set_charge(false);
        }
        // useMove keeps a result a handler set (Heal Block's).
        let result = match std::mem::take(&mut self.move_result_set) {
            MoveResult::None => result,
            set => set,
        };
        self.set_move_result(side, user, result);
        if !external && did_something && data.flags.has("dance") {
            self.dancers((side, user), data, last_move_before);
        }
        if no_lock && self.slot_of(side, user).is_some() {
            self.st_mut(side, user).volatiles.rampage.end_locked();
        }
        // Gen 2's runMove: AfterMoveSelf, unless the move switches its user out (Baton Pass)
        // or the foe has no HP left (data/mods/gen2/scripts.ts).
        if self.rules.generation == 2
            && !(chosen.effects.self_switch || chosen.script == Script::BatonPass)
            && self.sides[1 - side].active[0].is_some_and(|p| self.mon(1 - side, p).hp > 0)
        {
            self.gen2_after_move_self(side, user);
        }

        // End of runMove: gens 3-4 run the Faint event for every queued faint first (Showdown
        // 437926906); gen 2's own runMove leaves the faints to the action's end.
        if self.rules.generation <= 4 {
            if self.rules.generation == 2 {
                return true;
            }
            self.faint_events_early();
        }
        if self.faint_messages(true) {
            return true;
        }
        self.check_win(None);
        true
    }

    /// Gen 4's Choice item's onAfterMove: choicelock, unless the Pokémon has it already (or no
    /// HP); gen 4's onStart (data/mods/gen4/conditions.ts) locks into the `lastMove`, the move
    /// chosen (Sleep Talk, not the move it called), and fails without one.
    pub(super) fn choice_lock_gen4(&mut self, side: usize, user: u8) {
        let state = self.st(side, user);
        if !self.item(side, user).is_choice()
            || self.mon(side, user).hp == 0
            || state.volatiles.assorted.choice_lock().is_some()
        {
            return;
        }
        let slot = match state.volatiles.locks.last_move() {
            None => return,
            Some(slot) if slot < STRUGGLE => slot,
            Some(STRUGGLE) => self.held_struggle(side, user).unwrap_or(STRUGGLE),
            Some(_) => Assorted::CHOICE_GONE,
        };
        // After the volatiles the move added (Lock-On's).
        self.reconcile_volatile_order();
        self.st_mut(side, user)
            .volatiles
            .assorted
            .set_choice_lock(Some(slot));
        self.reconcile_volatile_order();
    }

    /// What a contact move suffers from the Protect-family move of the target `(s, p)` (whose
    /// one-turn volatiles are `shields`), blocked by it or (a Z-Move) breaking through: Spiky
    /// Shield's 1/8 of max HP, King's Shield's -1 Attack (-2 in gen 7), Baneful Bunker's poison, Burning
    /// Bulwark's burn, Silk Trap's -1 Speed, Obstruct's -2 Defense.
    pub(super) fn shield_contact(
        &mut self,
        shields: OneTurn,
        user: (usize, u8),
        (s, p): (usize, u8),
    ) {
        if shields.has(OneTurn::SPIKY_SHIELD) {
            let damage = (u32::from(self.base_max_hp(user.0, user.1)) / 8).max(1);
            self.deal_damage(user.0, user.1, damage);
        } else if shields.has(OneTurn::KINGS_SHIELD) {
            let mut drop = [0; 7];
            // Gen 7's King's Shield takes 2 (data/mods/gen7/moves.ts).
            drop[0] = if self.rules.generation <= 7 { -2 } else { -1 };
            self.boost(user, &drop, (s, p));
        } else if shields.has(OneTurn::BANEFUL_BUNKER) {
            self.try_set_status(user, Status::Poison, (s, p));
        } else if shields.has(OneTurn::BURNING_BULWARK) {
            self.try_set_status(user, Status::Burn, (s, p));
        } else if shields.has(OneTurn::SILK_TRAP) {
            let mut drop = [0; 7];
            drop[stat::SPE - 1] = -1;
            self.boost(user, &drop, (s, p));
        } else if shields.has(OneTurn::OBSTRUCT) {
            let mut drop = [0; 7];
            drop[stat::DEF - 1] = -2;
            self.boost(user, &drop, (s, p));
        }
    }

    /// The slot of a Struggle the Pokémon holds as a move (Challenge Cup's Smeargle), which
    /// Showdown finds by id when Struggle for want of PP spends PP or Choice-locks.
    fn held_struggle(&self, side: usize, pokemon: u8) -> Option<u8> {
        let dex = self.dex();
        self.moves_of(side, pokemon)
            .iter()
            .position(|m| m.is_some_and(|id| dex.move_data(id).id == "struggle"))
            .map(|slot| slot as u8)
    }

    /// Dancer, after a dance move that did something (runMove, after AfterMove; the move used,
    /// so also one a calling move called): every other active Pokémon (not fainted) with Dancer
    /// that is not semi-invulnerable uses it too (runMove as an external move), slowest stored
    /// Speed first, ties going to the one that has had its ability for the least time. A
    /// Dancer on the user's side copies a move aimed at a foe of its own at that foe (the
    /// move's last `activeTarget`), any other at the user's position. Faints are processed
    /// before each, and an ended battle stops them. A copy stopped before use leaves
    /// `battle.lastMove` as it was before the action (`last_move_before`).
    fn dancers(&mut self, user: (usize, u8), data: &'static MoveData, last_move_before: LastMove) {
        let mut dancers: Small<(u32, u16, usize, u8), { 2 * MAX_ACTIVE }> =
            Small::filled((0, 0, 0, 0));
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let Some(p) = self.sides[s].active[slot] else {
                    continue;
                };
                if (s, p) != user
                    && !self.mon(s, p).fainted()
                    && self.has_ability(s, p, Ability::Dancer)
                    && self.semi_invulnerable(s, p).is_none()
                {
                    let speed = self.stored_stat(s, p, stat::SPE);
                    dancers.push((speed, self.sides[s].ability_order[slot], s, p));
                }
            }
        }
        if dancers.is_empty() {
            return;
        }
        dancers.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let first_target = (self.active_target != 0).then(|| pokemon_from_code(self.active_target));
        for &(_, _, s, p) in &dancers {
            if self.faint_messages(true) {
                break;
            }
            if self.mon(s, p).fainted() || self.slot_of(s, p).is_none() {
                continue;
            }
            let target = match first_target {
                Some(t) if t.0 != s && user.0 == s => t,
                _ => user,
            };
            let loc = self.position_loc(s, target);
            let state = self.st_mut(s, p);
            let called_before = state.called_move;
            state.called_move = data.move_id;
            let action = Action {
                kind: ActionKind::Move,
                side: s as u8,
                pokemon: p,
                move_slot: CALLED,
                target: loc,
                move_id: data.move_id,
                priority: data.priority,
                ..Action::default()
            };
            // A new active move: the dance it copies ignored abilities for its own user only
            // (a Mold Breaker's), not for the dancer.
            self.ability_breaker = 0;
            if !self.run_move_as(action, true) {
                self.last_move = last_move_before;
            }
            if self.slot_of(s, p).is_some() {
                self.st_mut(s, p).called_move = called_before;
            }
        }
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
        // A called Struggle (gen 3's Mirror Move) is typeless too (its onModifyMove).
        let struggle = struggle || data.id == "struggle";
        // useMoveInner's setActiveMove: the user is `activePokemon` (a Magic Bounce holder for
        // the move it bounces back; nothing restores the original user afterwards).
        self.active_pokemon = pokemon_code(side, user);
        self.active_move = data.move_id;
        // Natural Gift's onModifyType: its berry's type (none while the item is ignored).
        if data.script == Script::NaturalGift {
            let t = self
                .natural_gift_of(side, user)
                .map_or(data.move_type, |(t, _)| t);
            self.natural_gift = Some((pokemon_code(side, user), t, 0));
        }
        // ModifyType runs Ion Deluge's handler, which gives its state a target.
        if self.field.ion_deluge > 0 {
            self.field.ion_deluge_ran = true;
        }
        // `lastMoveUsed`: this move, with the type ModifyType gives it (Conversion 2 reads it).
        if self.slot_of(side, user).is_some() {
            let typeless = if struggle || data.id == "struggle" {
                ActiveState::TYPELESS
            } else {
                ActiveState::UNKNOWN_TYPE
            };
            let used_type = self
                .move_type(side, user, data, struggle)
                .map_or(typeless, |t| t as u8 + 1);
            self.st_mut(side, user).last_used_type = used_type;
        }
        let mut used_data = data;
        // useMoveInner: a move on its user or its allies is aimed at its user (getTarget gave a
        // Stalwart or Propeller Tail user's Max Guard the target its base move was aimed at).
        if matches!(data.target, MoveTarget::SelfTarget | MoveTarget::Allies) {
            target = Some((side, user));
        }
        // useMoveInner's Pressure PP comes from the move's slot, or the calling move's for a
        // called move; a locked move's later turns (lockedmove as the source) pay none.
        let volatiles = &self.st(side, user).volatiles;
        let locked = volatiles.charging.two_turn() > 0
            && volatiles.charging.slot() == Some(action.move_slot)
            || volatiles.locked_slot().is_some();
        let mut pressure_slot =
            caller_slot.or((action.move_slot < STRUGGLE && !locked).then_some(action.move_slot));
        // Gen 4's Quick Claw: the item is the move's `sourceEffect`, with no PP to charge.
        if std::mem::take(&mut self.quick_claw_move) && caller_slot.is_none() {
            pressure_slot = None;
        }
        // A combined pledge's `sourceEffect` is the other pledge, which Pressure charges (in the
        // user's slot of that move, if it knows it).
        if caller_slot.is_none() && self.move_pledge != 0 && data.script == Script::Pledge {
            let dex = self.dex();
            pressure_slot = self
                .moves_of(side, user)
                .iter()
                .position(|m| m.is_some_and(|m| pledge_code(dex.move_data(m)) == self.move_pledge))
                .map(|i| i as u8);
        }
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
            // Math.floor keeps a defense of 0's Infinity (Eternatus-Eternamax's wrapped nature):
            // that side wins.
            let hit = |attack: u64, defense: u64| {
                (base * 90 * attack)
                    .checked_div(defense)
                    .map_or(u64::MAX, |d| d / 50)
            };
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
        // Photon Geyser's onModifyMove: physical if the user's Attack is higher than its Special
        // Attack, stages included (getStat unmodified: no ModifyBoost). Tera Blast's, the same
        // for a Terastallized user.
        if data.script == Script::PhotonGeyser
            || data.script == Script::TeraBlast && self.mon(side, user).terastallized()
            || data.script == Script::TeraStarstorm
                && self.terapagos_stellar(side, user)
                && self.mon(side, user).terastallized()
        {
            let stat = |i: usize| {
                calc::boosted_stat(
                    self.stored_stat(side, user, i),
                    self.st(side, user).boosts[i - 1],
                )
            };
            physical = stat(stat::ATK) > stat(stat::SPA);
        }
        // Gen 3's Hidden Power and Weather Ball set their category with their type in
        // onModifyMove (data/mods/gen3/moves.ts): special for the special types (scripts.ts
        // init's list), as every move's category is in gen 3's data (gen 2 inherits it).
        if (2..=3).contains(&self.rules.generation)
            && matches!(data.script, Script::HiddenPower | Script::WeatherBall)
        {
            physical = !self
                .move_type(side, user, data, struggle)
                .is_some_and(gen3_special_type);
        }
        // Gen 4's Beat Up's onModifyMove: addVolatile('beatup') on the user (duration 1).
        if data.script == Script::BeatUp && self.rules.generation == 4 {
            self.st_mut(side, user)
                .volatiles
                .one_turn
                .insert(OneTurn::BEAT_UP);
            self.reconcile_volatile_order();
        }
        // Present's onModifyMove: random(10) gives 2 in 10 a heal of a quarter of the target's
        // max HP (infiltrating, past a Substitute), else 40 power 4 in 10, 80 3 in 10 and 120 1
        // in 10.
        // Magnitude's: random(100) for its power (and magnitude): 10 5 in 100, 30 10 in 100, 50
        // 20, 70 30, 90 20, 110 10, 150 5.
        let present = match data.script {
            Script::Present => Some(match self.rng.random(10) {
                0..2 => 0,
                2..6 => 40,
                6..9 => 80,
                _ => 120,
            }),
            Script::Magnitude => Some(match self.rng.random(100) {
                0..5 => 10,
                5..15 => 30,
                15..35 => 50,
                35..65 => 70,
                65..85 => 90,
                85..95 => 110,
                _ => 150,
            }),
            _ => None,
        };
        // Sky Drop's onModifyMove: from a user without `skydrop`, it lifts its target: sure to
        // hit, and no contact.
        self.move_sky_drop_lift =
            data.script == Script::SkyDrop && !self.sky_drop_holder(side, user);
        // Rollout's onModifyMove: a user without `rollout` that is awake and has a target gets
        // it (duration 1: kept only if the move hits), locking it into the move; a called
        // Rollout goes on at its target's location (`lastMoveTargetLoc`).
        if data.script == Script::Rollout
            && self.st(side, user).volatiles.repeats.rollout() == 0
            && self.mon(side, user).status != Status::Sleep
            && let Some(t) = target
            && self.add_volatile((side, user), &data.id, (side, user))
        {
            let loc = self.loc_of(side, t);
            let volatiles = &mut self.st_mut(side, user).volatiles;
            volatiles.repeats.set_rollout(1, 0, action.move_slot);
            if caller_slot.is_some() {
                volatiles.locks.set_last_move_target(loc);
            }
        }
        // Curse's onModifyMove: a Ghost type's Curse with no target (aimed at its own position
        // after Ally Switch) or aimed at its ally (in the base game, or at itself) goes at a
        // random foe instead (`randomNormal`), drawn now and again after the other ModifyMove
        // handlers. A non-Ghost user's turns at itself (the base game's draws nothing for that).
        // Gens 7 and 8 (data/mods/gen8/moves.ts) only redirect a Curse with no target.
        let curse_at_ally = data.script == Script::Curse
            && data.target != MoveTarget::SelfTarget
            && target.is_none_or(|t| {
                self.rules.generation >= 9
                    && t.0 == side
                    && (t != (side, user) || !self.champions())
            });
        if data.script == Script::Curse && data.target == MoveTarget::SelfTarget {
            target = Some((side, user));
        }
        if curse_at_ally {
            target = self.random_target(side, user, MoveTarget::RandomNormal);
        }
        // Stance Change's onModifyMove (priority 1, first; gen 6's is an onBeforeMove).
        if self.rules.generation >= 7 {
            self.stance_change(side, user, data);
        }
        // frz's onModifyMove (a status handler, first): a defrosting move thaws its frozen user.
        // (Gen 2's has none: its onAfterMoveSecondarySelf thaws the user after the move.)
        if data.flags.has("defrost")
            && self.mon(side, user).status == Status::Freeze
            && self.rules.generation != 2
        {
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
            // A Z-Move goes ahead (Throat Chop's `isZOrMaxPowered`, Heal Block's and Gravity's
            // `isZ`).
            for &h in &handlers {
                stopped = match h.effect {
                    Modify::ThroatChop => data.flags.has("sound") && !data.z_or_max_powered(),
                    Modify::HealBlock => data.flags.has("heal") && !data.is_z,
                    Modify::Gravity => {
                        self.field.gravity_ran = true;
                        data.flags.has("gravity") && !data.is_z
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
        // The abilities' ModifyMove handlers, unless a condition's stopped the move: Sheer Force's.
        self.move_sheer_force = !stopped && self.sheer_force_applies(side, user, data);
        self.move_physical = physical && data.category != Category::Status;
        // Gorilla Tactics' locks the Pokémon into its first move other than Struggle or a Z-Move
        // (its `choiceLock`: the move's slot + 1, or GORILLA_GONE for a move not in its slots).
        if !stopped
            && !struggle
            && !data.z_or_max_powered()
            && self.ability(side, user) == Ability::GorillaTactics
            && self.st(side, user).ability_state == 0
        {
            self.st_mut(side, user).ability_state =
                if caller_slot.is_none() && action.move_slot < STRUGGLE {
                    action.move_slot + 1
                } else {
                    GORILLA_GONE
                };
        }
        // Thunder's, Hurricane's and the storms' onModifyMove read the weather of the move's
        // target as it is used (none without one), once for every target it hits.
        self.move_accuracy_weather = target.map_or(Weather::None, |t| self.weather_of(t, true));
        // ModifyType and ModifyMove read the user's grounding now (Terrain Pulse), before
        // Protean or Libero changes its type.
        self.move_user_grounded = 1 + u8::from(self.grounded(side, user));
        // Stench's onModifyMove (an ability's, priority -1) and King's Rock's (an item's): see
        // `kings_rock` in spread_move_hit.
        // (Gen 4's Stench has none: data/mods/gen4/abilities.ts.)
        self.move_stench_flinch = !stopped
            && (matches!(
                self.item(side, user),
                ItemEffect::KingsRock | ItemEffect::RazorFang
            ) || self.ability(side, user) == Ability::Stench && self.rules.generation >= 5);
        // Serene Grace's (priority -2, after Stench's and King's Rock's): the move's secondaries
        // and `self` get double their chances (gen 5's: not Secret Power's,
        // data/mods/gen5/abilities.ts; gen 4's: not Chatter's, data/mods/gen4/abilities.ts).
        let serene_exception = match self.rules.generation {
            ..=4 => "chatter",
            5 => "secretpower",
            _ => "",
        };
        self.move_serene_grace = !stopped
            && self.ability(side, user) == Ability::SereneGrace
            && data.id != serene_exception;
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
        // useMoveInner's `target` for onMoveFail: the last target, after redirection.
        let mut fail_target = target;
        let mut hit_any = false;
        // Parental Bond's onPrepareHit made the move hit twice (`multihit`).
        let mut parental_bond = false;
        // A move that does not fail can still leave `moveThisTurnResult` null (a NOT_FAIL or a
        // null from TryMove), or take a called move's result.
        let mut neither = false;
        let mut called_result = None;
        // setActiveMove: Eject Pack ignores the falls Parting Shot brings.
        if data.script == Script::PartingShot {
            self.move_parting_shot = true;
        }
        self.move_rollout = data.script == Script::Rollout;
        let failed = 'used: {
            // A ModifyMove handler stopped the move (see above).
            if stopped {
                break 'used true;
            }
            // Mold Breaker's, Teravolt's and Turboblaze's onModifyMove: the move ignores the
            // others' breakable abilities; Mycelium Might's, a Status move does. So does a move
            // with `ignoreAbility` of its own (Sunsteel Strike, Moongeist Beam, Photon Geyser),
            // unless a move called it: useMoveInner gives a called move its caller's
            // `ignoreAbility` instead.
            if matches!(
                self.ability(side, user),
                Ability::MoldBreaker | Ability::Teravolt | Ability::Turboblaze
            ) || self.ability(side, user) == Ability::MyceliumMight
                && data.category == Category::Status
                || data.effects.ignore_ability && caller_slot.is_none()
            {
                self.ability_breaker = pokemon_code(side, user);
            }
            // Infiltrator's onModifyMove: the move infiltrates; so does Present when it heals.
            if self.has_ability(side, user, Ability::Infiltrator) || present == Some(0) {
                self.infiltrator = pokemon_code(side, user);
            } else if self.champions() && self.has_ability(side, user, Ability::Stalwart) {
                // The champions Stalwart's onModifyMove (Showdown fa76963dc): `flags.bypasssub`.
                self.infiltrator = pokemon_code(side, user) | Battle::BYPASS_SUB;
            }
            // The Choice item's onModifyMove adds choicelock, whose onStart records the move
            // (the first move used, as a called move finds the lock already there; a bounced
            // move adds none). A Dancer's copy locks into the move by id: a slot of its own
            // that holds it, or none.
            // (Gen 4's adds it after the move: see `choice_lock_gen4`.)
            if self.item(side, user).is_choice()
                && self.rules.generation >= 5
                && !action.has(Action::BOUNCED)
                && !self.snatching
                && self
                    .st(side, user)
                    .volatiles
                    .assorted
                    .choice_lock()
                    .is_none()
            {
                // A Max Move locks into its own id: a slot that holds it (a Max Move held as a
                // move), else none.
                let slot = if data.base_move.is_some() {
                    self.moves_of(side, user)
                        .iter()
                        .position(|&m| m.is_some() && m == data.move_id)
                        .map_or(Assorted::CHOICE_GONE, |i| i as u8)
                } else if action.move_slot < STRUGGLE {
                    action.move_slot
                } else if struggle {
                    // Locked by id: into a Struggle the Pokémon holds, if it holds one.
                    self.held_struggle(side, user).unwrap_or(STRUGGLE)
                } else if action.move_slot == CALLED {
                    let called = self.st(side, user).called_move;
                    self.moves_of(side, user)
                        .iter()
                        .position(|&m| called.is_some() && m == called)
                        .map_or(Assorted::CHOICE_GONE, |i| i as u8)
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
            // runZPower, once the Z-Move is announced, before it looks for its target.
            if action.z && caller_slot.is_none() && !called_by_sleep_talk {
                self.run_z_power(side, user, data);
                self.move_z_status = data.category == Category::Status;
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
                // A move on the whole field takes `foes(true)`: fainted foes still in their
                // positions too, whose Pressure works in gen 4 (ignoringAbility skips a Pokémon
                // that is not active only from gen 5).
                if data.target == MoveTarget::All
                    && self.rules.generation <= 4
                    && !data.flags.has("mustpressure")
                {
                    let foes: Vec<(usize, u8)> = (0..self.active_per_side())
                        .map(|slot| (1 - side, self.active(1 - side, slot)))
                        .collect();
                    self.pressure(side, user, &foes, pressure_slot);
                } else if data.target == MoveTarget::All || data.flags.has("mustpressure") {
                    let foes = self.live_actives(1 - side);
                    self.pressure(side, user, &foes, pressure_slot);
                }
                // Gen 4's Pressure also works for the user's side (`alliesAndSelf` of a move on
                // the field or the user's side), sparing only the user.
                if self.rules.generation <= 4
                    && data.target != MoveTarget::FoeSide
                    && !data.flags.has("mustpressure")
                {
                    let allies = self.live_actives(side);
                    self.pressure(side, user, &allies, pressure_slot);
                }
                if let Some(failed) =
                    self.try_move_event(side, user, data, target, action.priority, struggle)
                {
                    neither = !failed;
                    break 'used failed;
                }
                // Aurora Veil's onTry, before PrepareHit: it needs snow or hail. Wide Guard's and
                // Quick Guard's: something else must still act this turn (so a guard that fails
                // runs no PrepareHit: no Protean or Libero).
                if data.id == "auroraveil" && !self.weather().icy() {
                    break 'used true;
                }
                // Mat Block's: only on the user's first turn out, and something must still act.
                if data.script == Script::MatBlock && self.st(side, user).active_move_actions > 1 {
                    break 'used true;
                }
                if matches!(
                    data.script,
                    Script::WideGuard
                        | Script::QuickGuard
                        | Script::CraftyShield
                        | Script::MatBlock
                ) && !self.will_act()
                {
                    break 'used true;
                }
                // Gen 5's guards are stalling moves: their onTry makes the stall roll too
                // (data/mods/gen5/moves.ts).
                if matches!(data.script, Script::WideGuard | Script::QuickGuard)
                    && self.rules.generation <= 5
                    && !self.stall_move(side, user)
                {
                    break 'used true;
                }
                // runEvent('PrepareHit'): Protean's and Libero's, then Snatch's.
                let move_type = self.move_type(side, user, data, struggle);
                self.protean(action, data, move_type);
                if self.snatch((usize::from(action.side), action.pokemon), data) {
                    break 'used true;
                }
                // TryHitSide, for a move on a side (on the whole field: TryHitField, which no
                // handler here has): Magic Bounce's and Sap Sipper's onAllyTryHitSide from each
                // live Pokémon on the side of the move's first target (the foe in the first
                // position for a move on the foes' side), sorted first. The first Magic Bounce
                // that bounces (a foe's move) stops the move, a failure; Sap Sipper gives +1
                // Attack for an ally's Grass move (Aromatherapy), the move going on.
                if data.target != MoveTarget::All {
                    let target_side = if data.target == MoveTarget::FoeSide {
                        1 - side
                    } else {
                        side
                    };
                    let mut handlers: Handlers<((usize, u8), bool)> = Handlers::new();
                    for holder in self.live_actives(target_side) {
                        let state = self.st(holder.0, holder.1);
                        // Gen 4's Magic Coat has no onAllyTryHitSide (data/mods/gen4/moves.ts).
                        if state.volatiles.one_turn.has(OneTurn::MAGIC_COAT)
                            && self.rules.generation >= 5
                        {
                            let coat = (holder, true);
                            handlers.push(self.handler(holder, 0, sub_order::CONDITION, coat));
                        }
                        // (Gen 5's Sap Sipper and Soundproof have no onAllyTryHitSide: data/mods/
                        // gen5/abilities.ts. Soundproof's only announces, but is sorted with
                        // the others: equally fast holders shuffle.)
                        if state.ability == Ability::MagicBounce
                            || matches!(state.ability, Ability::SapSipper | Ability::Soundproof)
                                && self.rules.generation >= 6
                        {
                            let ability = (holder, false);
                            handlers.push(self.handler(holder, 0, sub_order::ABILITY, ability));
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
                    // Gen 5's onAllyTryHitSide (Magic Coat's and Magic Bounce's) bounces a move at
                    // a side in the air too (data/mods/gen5).
                    let in_air_too = self.rules.generation <= 5;
                    for (holder, coat) in handlers.into_iter().map(|h| h.effect) {
                        // Magic Coat's onAllyTryHitSide: as Magic Bounce's, with no ability to
                        // break, and never Prankster-boosted.
                        if coat {
                            if holder.0 != side
                                && !action.has(Action::BOUNCED)
                                && data.flags.has("reflectable")
                                && first.is_some_and(|f| {
                                    in_air_too || self.semi_invulnerable(f.0, f.1).is_none()
                                })
                            {
                                self.magic_bounce(action, data, holder, false);
                                break 'used true;
                            }
                            continue;
                        }
                        match self.st(holder.0, holder.1).ability {
                            Ability::MagicBounce
                                if holder.0 != side
                                    && first.is_some_and(|first| {
                                        self.bounces(action, data, holder, first)
                                            || in_air_too
                                                && !action.has(Action::BOUNCED)
                                                && data.flags.has("reflectable")
                                                && self.breakable_ability(holder.0, holder.1)
                                                    == Ability::MagicBounce
                                    }) =>
                            {
                                self.magic_bounce(action, data, holder, false);
                                break 'used true;
                            }
                            Ability::SapSipper
                                if holder != (side, user)
                                    && target_side == side
                                    && move_type == Some(Type::Grass)
                                    && self.breakable_ability(holder.0, holder.1)
                                        == Ability::SapSipper =>
                            {
                                let mut boosts = [0; 7];
                                boosts[0] = 1;
                                self.boost(holder, &boosts, holder);
                            }
                            _ => {}
                        }
                    }
                }
                // setWeather and setTerrain fail if it is already up (setWeather also under a
                // strong weather).
                let mut ok = true;
                if let Some(weather) = data.effects.weather {
                    ok &= self.set_weather(weather, (side, user), false);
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
                            // (Gen 4's: 3 turns.)
                            self.sides[side].tailwind =
                                if self.rules.generation <= 4 { 3 } else { 4 };
                            self.side_condition_start(side, true);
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
                            "auroraveil" if weather.icy() => &mut s.aurora_veil,
                            "auroraveil" => break 'used true,
                            "mist" => &mut s.mist,
                            _ => &mut s.safeguard,
                        };
                        ok &= *turns == 0;
                        if ok {
                            *turns = 5;
                        }
                        // durationCallback: Reflect, Light Screen and Aurora Veil last 8 turns
                        // from a user holding Light Clay.
                        if ok
                            && !matches!(data.id.as_str(), "safeguard" | "mist")
                            && self.item(side, user) == ItemEffect::LightClay
                        {
                            let s = &mut self.sides[side];
                            match data.id.as_str() {
                                "reflect" => s.reflect = 8,
                                "lightscreen" => s.light_screen = 8,
                                _ => s.aurora_veil = 8,
                            }
                        }
                        if ok {
                            self.side_condition_start(side, false);
                        }
                    }
                    // Gravity's onFieldStart: Fly and Bounce end (their move is cancelled), as
                    // does Magnet Rise. It fails while up (no onFieldRestart).
                    Script::Gravity => ok &= self.start_gravity(),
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
                        let started = *turns == 0;
                        *turns = if started { 5 } else { 0 };
                        if started {
                            self.pseudo_weather_change();
                        }
                    }
                    // A second Trick Room ends the first (onFieldRestart); a new one runs
                    // PseudoWeatherChange (Room Service).
                    Script::TrickRoom => {
                        let started = self.field.trick_room == 0;
                        self.field.trick_room = if started { 5 } else { 0 };
                        if started {
                            self.pseudo_weather_change();
                        }
                    }
                    // Wide Guard and Quick Guard's onTry: fail if nothing else will act. There is
                    // no stall roll, but onHitSide raises the user's stall counter, even when the
                    // guard was already up (addSideCondition fails without a restart handler, but
                    // onHitSide's success wins).
                    Script::WideGuard | Script::QuickGuard if self.will_act() => {
                        let guards = &mut self.sides[side];
                        let guard = if data.script == Script::WideGuard {
                            &mut guards.wide_guard
                        } else {
                            &mut guards.quick_guard
                        };
                        let started = !*guard;
                        *guard = true;
                        if started {
                            self.side_condition_start(side, false);
                        }
                        self.add_volatile((side, user), "stall", (side, user));
                    }
                    Script::WideGuard | Script::QuickGuard => ok = false,
                    // Crafty Shield's and Mat Block's addSideCondition: fails while it is up (no
                    // restart), with no stall counter.
                    Script::CraftyShield | Script::MatBlock => {
                        let guards = &mut self.sides[side];
                        let guard = if data.script == Script::CraftyShield {
                            &mut guards.crafty_shield
                        } else {
                            &mut guards.mat_block
                        };
                        ok &= !*guard;
                        if ok {
                            *guard = true;
                            self.side_condition_start(side, false);
                        }
                    }
                    // Haze's onHitField: every active Pokémon's stat stages return to 0. Gen 4's
                    // (data/mods/gen4/moves.ts) removes Focus Energy too.
                    Script::Haze => {
                        let gen4 = self.rules.generation == 4;
                        for s in 0..2 {
                            for slot in 0..self.active_per_side() {
                                let p = self.active(s, slot);
                                if !self.mon(s, p).fainted() {
                                    let state = self.st_mut(s, p);
                                    state.boosts = [0; 7];
                                    if gen4 {
                                        state.volatiles.assorted.set_focus_energy(false);
                                    }
                                }
                            }
                        }
                    }
                    // Ion Deluge's addPseudoWeather: fails while it is up (no onFieldRestart).
                    Script::IonDeluge => ok &= self.start_ion_deluge(),
                    // Mud Sport's and Water Sport's addPseudoWeather: 5 turns; fails while it is
                    // up (no onFieldRestart).
                    // Gen 5's adds its volatile to the move's target, the first live Pokémon on
                    // the user's side (`alliesAndSelf()[0]`): fails if it is already there.
                    // Gen 3's useMoveInner aims a move on the field at its user
                    // (getRandomTarget), so the volatile goes there (data/mods/gen3/scripts.ts).
                    Script::Sport if self.rules.generation <= 5 => {
                        let first = self.live_actives(side).first().copied();
                        let target = if self.rules.generation <= 3 {
                            (side, user)
                        } else {
                            first.unwrap_or((side, user))
                        };
                        ok &= self.add_volatile(target, &data.id, (side, user));
                    }
                    Script::Sport => {
                        let field = &mut self.field;
                        let (turns, ran) = if data.id == "mudsport" {
                            (&mut field.mud_sport, &mut field.mud_sport_ran)
                        } else {
                            (&mut field.water_sport, &mut field.water_sport_ran)
                        };
                        ok &= *turns == 0;
                        if ok {
                            *turns = 5;
                            *ran = false;
                            self.pseudo_weather_change();
                        }
                    }
                    // Lucky Chant's addSideCondition: 5 turns; fails while it is up.
                    Script::LuckyChant => {
                        ok &= self.sides[side].lucky_chant == 0;
                        if ok {
                            self.sides[side].lucky_chant = 5;
                            self.side_condition_start(side, false);
                        }
                    }
                    // Rototiller's onHitField: every active Pokémon (not fainted) not grounded
                    // (`runImmunity('Ground')`: Ring Target negates the Flying type's) is
                    // immune; each grounded Grass type gets +1 Attack and Special Attack. It
                    // fails with neither.
                    Script::Rototiller => {
                        let mut grass = Vec::new();
                        let mut airborne = false;
                        for s in 0..2 {
                            for slot in 0..self.active_per_side() {
                                let p = self.active(s, slot);
                                if self.mon(s, p).fainted() {
                                    continue;
                                }
                                let negate = self.item(s, p) == ItemEffect::RingTarget;
                                if !self.grounded_negated(s, p, negate) {
                                    airborne = true;
                                } else if self.types(s, p).contains(&Type::Grass) {
                                    grass.push((s, p));
                                }
                            }
                        }
                        ok &= airborne || !grass.is_empty();
                        for t in grass {
                            let mut boosts = [0; 7];
                            boosts[stat::ATK - 1] = 1;
                            boosts[stat::SPA - 1] = 1;
                            self.boost(t, &boosts, (side, user));
                        }
                    }
                    // addPseudoWeather: Fairy Lock lasts 2 turns, and fails if already up.
                    Script::FairyLock => {
                        ok &= self.field.fairy_lock == 0;
                        if ok {
                            self.field.fairy_lock = 2;
                            self.field.echoed_voice_first = self.field.echoed_voice > 0;
                            self.pseudo_weather_change();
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
                        let new = !self.sides[1 - side].hazards.has(hazard);
                        ok &= self.add_hazard(1 - side, hazard);
                        if hazard == Hazard::StickyWeb && new && self.rules.generation <= 8 {
                            self.sides[1 - side].hazards.set_web_source((side, user));
                        }
                    }
                    // Magnetic Flux's and Gear Up's onHitSide: each Pokémon with HP on the
                    // user's side (the user too) with Plus or Minus gets +1 Defense and Special
                    // Defense (Gear Up: Attack and Special Attack); it fails if none rises.
                    Script::MagneticFlux => {
                        // Not one behind Max Guard (its TryHit).
                        let targets: Vec<(usize, u8)> = self
                            .live_actives(side)
                            .into_iter()
                            .filter(|&(s, p)| {
                                (self.has_ability(s, p, Ability::Plus)
                                    || self.has_ability(s, p, Ability::Minus))
                                    && !self.st(s, p).volatiles.one_turn.has(OneTurn::MAX_GUARD)
                            })
                            .collect();
                        let mut raised = false;
                        for t in targets {
                            let mut boosts = [0; 7];
                            let stats = if data.id == "gearup" {
                                [stat::ATK, stat::SPA]
                            } else {
                                [stat::DEF, stat::SPD]
                            };
                            for s in stats {
                                boosts[s - 1] = 1;
                            }
                            raised |= self.boost(t, &boosts, (side, user)).unwrap_or(false);
                        }
                        ok &= raised;
                    }
                    // Flower Shield's onHitField: +1 Defense (from the user) to every active
                    // Grass type; fails if none rose.
                    Script::FlowerShield => {
                        // Not one behind Max Guard (its TryHit).
                        let grass: Vec<(usize, u8)> = (0..2)
                            .flat_map(|s| self.live_actives(s))
                            .filter(|&(s, p)| {
                                self.types(s, p).contains(&Type::Grass)
                                    && !self.st(s, p).volatiles.one_turn.has(OneTurn::MAX_GUARD)
                            })
                            .collect();
                        let mut raised = false;
                        for t in grass {
                            let mut boosts = [0; 7];
                            boosts[stat::DEF - 1] = 1;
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
                    // Court Change's onHitField: the sides swap Tailwind, the screens, Safeguard,
                    // Mist, the pledges' conditions and the hazards (with their turns and layers); fails if there were
                    // none.
                    Script::CourtChange => {
                        let [a, b] = &mut self.sides;
                        let mut any = false;
                        for (x, y) in [
                            (&mut a.tailwind, &mut b.tailwind),
                            (&mut a.reflect, &mut b.reflect),
                            (&mut a.light_screen, &mut b.light_screen),
                            (&mut a.aurora_veil, &mut b.aurora_veil),
                            (&mut a.safeguard, &mut b.safeguard),
                            (&mut a.mist, &mut b.mist),
                            (&mut a.lucky_chant, &mut b.lucky_chant),
                            (&mut a.water_pledge, &mut b.water_pledge),
                            (&mut a.fire_pledge, &mut b.fire_pledge),
                            (&mut a.grass_pledge, &mut b.grass_pledge),
                        ] {
                            any |= *x > 0 || *y > 0;
                            std::mem::swap(x, y);
                        }
                        any |= a.gmax_side != [0; 4] || b.gmax_side != [0; 4];
                        std::mem::swap(&mut a.gmax_side, &mut b.gmax_side);
                        any |= !a.hazards.is_empty() || !b.hazards.is_empty();
                        std::mem::swap(&mut a.hazards, &mut b.hazards);
                        ok &= any;
                    }
                    // Heal Bell's onHit: cures every Pokémon on the team with HP left, except an
                    // active ally (not the user; in gen 7, the user too) whose Soundproof or Good
                    // as Gold works (Mold Breaker overrides them; a benched Pokémon's ability is
                    // ignored); fails if none was cured.
                    // Aromatherapy's: Sap Sipper instead of Soundproof, and an active ally
                    // behind a Substitute is skipped too (unless the move infiltrates), all only
                    // while its ability is not suppressed by Mold Breaker.
                    // Gen 5's cure everyone, no ability excepted, and never fail (their onHit
                    // returns nothing: data/mods/gen5/moves.ts).
                    // Gens 3 and 4's Heal Bell (data/mods/gen4/moves.ts) skips every Soundproof
                    // holder, the user and the bench too (gens 3-4 ignore no inactive Pokémon's
                    // ability; gen 4's too: found while porting gen 3).
                    Script::HealBell if self.rules.generation <= 5 => {
                        let team: Vec<u8> = self.sides[side].in_battle().collect();
                        let soundproof_counts = self.rules.generation <= 4 && data.id == "healbell";
                        for pokemon in team {
                            let ability = if self.slot_of(side, pokemon).is_some() {
                                self.ability(side, pokemon)
                            } else {
                                self.sheet(side, pokemon).ability
                            };
                            if soundproof_counts
                                && ability == Ability::Soundproof
                                && !self.ability_broken(side, pokemon)
                            {
                                continue;
                            }
                            self.clear_status(side, pokemon);
                        }
                    }
                    Script::HealBell => {
                        let team: Vec<u8> = self.sides[side].in_battle().collect();
                        let aromatherapy = data.id == "aromatherapy";
                        let immune = if aromatherapy {
                            Ability::SapSipper
                        } else {
                            Ability::Soundproof
                        };
                        let mut cured = false;
                        for pokemon in team {
                            let gen7_user = self.rules.generation <= 7 && !aromatherapy;
                            if (pokemon != user || gen7_user) && !self.ability_broken(side, pokemon)
                            {
                                if matches!(
                                    self.ability(side, pokemon),
                                    a if a == immune || a == Ability::GoodAsGold
                                ) {
                                    continue;
                                }
                                if aromatherapy
                                    && self.slot_of(side, pokemon).is_some()
                                    && self.st(side, pokemon).volatiles.substitute > 0
                                    && self.infiltrator != pokemon_code(side, user)
                                {
                                    continue;
                                }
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
                    let commanded = self.st(side, user).volatiles.commanded != 0;
                    ok |= !self.bench(side).is_empty() && !commanded;
                    if ok && self.mon(side, user).hp > 0 && !commanded {
                        self.mon_mut(side, user).set_self_switch_flag();
                    }
                }
                // A move that did something runs AfterMoveSecondarySelf: Throat Spray's (Perish
                // Song, Heal Bell).
                if ok && !neither {
                    self.throat_spray(side, user, data);
                }
                break 'used !ok;
            }
            // ModifyMove: Expanding Force in Psychic Terrain hits all foes. Showdown re-picks the
            // target after the move's own and the global ModifyMove, each a random foe.
            // Expanding Force in Psychic Terrain and Terapagos-Stellar's Tera Starstorm become
            // spread moves at ModifyMove (their targets drawn again).
            let target_kind = if data.script == Script::ExpandingForce
                && self.field.terrain == Terrain::Psychic
                && self.grounded(side, user)
                || data.script == Script::TeraStarstorm && self.terapagos_stellar(side, user)
            {
                self.random_foe(side, user);
                self.random_foe(side, user);
                MoveTarget::AllAdjacentFoes
            } else if action.has(Action::SELF_CURSE) && data.script == Script::Curse {
                MoveTarget::SelfTarget
            } else {
                data.target
            };
            // Gen 3's Beat Up's onModifyMove adds its `beatup` volatile to the user.
            if data.script == Script::BeatUp && self.rules.generation == 3 {
                self.add_volatile((side, user), "beatup", (side, user));
            }
            let targets = self.move_targets(side, user, data, target_kind, target);
            // useMoveInner's `target` from here on: the last target, after redirection.
            let last_target = targets.last().copied();
            fail_target = last_target.or(fail_target);
            // Gen 3's useMoveInner keeps the target it had before getMoveTargets for TryMove (no
            // redirection; a spread move's random foe): data/mods/gen3/scripts.ts.
            let try_move_target = if self.rules.generation <= 3 {
                Some(target)
            } else {
                last_target
            };
            // Pressure's targets: the move's, or the foes for a `mustpressure` move (Imprison,
            // Tera Blast), unless the move has no target (getMoveTargets returns none for a
            // fainted target before it looks at `mustpressure`).
            if data.flags.has("mustpressure") && !targets.is_empty() {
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
                    // Dive's onTryMove: a Gulp Missile Cramorant (not transformed) catches
                    // something as it dives.
                    if data.id == "dive" {
                        self.gulp_missile_catch(side, user, true);
                    }
                    // Skull Bash's onTryMove raises Defense instead.
                    if matches!(data.id.as_str(), "electroshot" | "meteorbeam" | "skullbash") {
                        let mut boosts = [0; 7];
                        boosts[if data.id == "skullbash" { 1 } else { 2 }] = 1;
                        self.boost((side, user), &boosts, (side, user));
                    }
                    let weather = self.weather_of((side, user), true).base();
                    let at_once = matches!(data.id.as_str(), "solarbeam" | "solarblade")
                        && weather == Weather::Sun
                        || data.id == "electroshot" && weather == Weather::Rain;
                    // runEvent('ChargeMove'): Power Herb's onChargeMove is used up to skip the
                    // charging turn.
                    let at_once = at_once
                        || self.item(side, user) == ItemEffect::PowerHerb
                            && self.use_item_by((side, user), (side, user));
                    if !at_once {
                        let duration = if matches!(
                            data.id.as_str(),
                            "fly" | "bounce" | "dig" | "dive" | "phantomforce" | "shadowforce"
                        ) {
                            2
                        } else {
                            0
                        };
                        // twoturnmove's onStart: `targetLoc` is the location chosen (before any
                        // redirection), `lastMoveTargetLoc`. A called move leaves that as its
                        // caller's if it targets its user (the calling moves target themselves:
                        // the user's own location); otherwise it is where its target is now
                        // (after Follow Me or Rage Powder), or, with that target fainted (both
                        // foes down), a foe position drawn among all of them (`foes(true)`).
                        let target_loc = if caller_slot.is_none() {
                            action.target
                        } else if data.target == MoveTarget::SelfTarget {
                            self.loc_of(side, (side, user))
                        } else {
                            let defender = try_move_target.unwrap_or(target);
                            if self.mon(defender.0, defender.1).fainted() {
                                self.rng.sample(self.active_per_side()) as i8 + 1
                            } else {
                                self.loc_of(side, defender)
                            }
                        };
                        // addVolatile('twoturnmove'), whose onStart adds the move's own volatile:
                        // two TryAddVolatile events (whose sorts can draw; nothing stops these),
                        // each after its Immunity event (gens 3+).
                        let gen3 = self.rules.generation >= 3;
                        if gen3 {
                            self.immunity_event((side, user));
                        }
                        self.try_add_volatile_abilities((side, user), "twoturnmove");
                        if gen3 {
                            self.immunity_event((side, user));
                        }
                        self.try_add_volatile_abilities((side, user), &data.id);
                        let charging = &mut self.st_mut(side, user).volatiles.charging;
                        charging.set_two_turn(2);
                        charging.set_move(Some(action.move_slot), duration, target_loc);
                        // twoturnmove's onStart then runs PrepareHit: Protean and Libero, then
                        // Snatch's onAnyPrepareHit, whose holders are sorted (no charge move is
                        // snatchable).
                        let move_type = self.move_type(side, user, data, struggle);
                        self.protean(action, data, move_type);
                        if gen3 {
                            self.snatch((side, user), data);
                        }
                        neither = true;
                        break 'used false;
                    }
                }
            }
            // Shell Trap's onTryMove: unless the trap was sprung, its user only says it cannot
            // move (null, not a failure).
            let trap = self.st(side, user).volatiles;
            if data.script == Script::ShellTrap
                && !(trap.one_turn.has(OneTurn::SHELL_TRAP) && trap.shell_trap_hit)
            {
                neither = true;
                break 'used false;
            }
            // TryMove, before the check for targets: Double Shock and Burn Up need a user of
            // their type. Their null does not count as a failed move.
            if data.script == Script::LoseType && !self.types(side, user).contains(&data.move_type)
            {
                neither = true;
                break 'used false;
            }
            // Echoed Voice's onTryMove: addPseudoWeather('echoedvoice'), for 2 turns at a
            // multiplier of 1; its onFieldRestart, on a later turn (the duration is no longer 2),
            // makes it 2 turns again with the multiplier one higher, up to 5.
            if data.script == Script::EchoedVoice {
                let field = &mut self.field;
                if field.echoed_voice == 0 {
                    field.echoed_voice = 2;
                    field.echoed_voice_multiplier = 1;
                    field.echoed_voice_first = field.fairy_lock == 0;
                    self.pseudo_weather_change();
                } else if field.echoed_voice != 2 {
                    field.echoed_voice = 2;
                    field.echoed_voice_multiplier = (field.echoed_voice_multiplier + 1).min(5);
                }
            }
            // TryMove sees useMoveInner's target by now: the last of the move's targets.
            let try_target = try_move_target.unwrap_or(target);
            if let Some(failed) =
                self.try_move_event(side, user, data, try_target, action.priority, struggle)
            {
                neither = !failed;
                break 'used failed;
            }
            // Explosion: the user faints on use, even if there is nothing to hit (gen 4: only
            // with a target, after useMoveInner's `[notarget]` check).
            if data.effects.selfdestruct == Some(SelfDestruct::Always)
                && (self.rules.generation != 4 || !targets.is_empty())
            {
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
            // with `noparentalbond`, a charge or Future Sight, nor a Max Move or a Z-Move) hits
            // twice.
            parental_bond = self.has_ability(side, user, Ability::ParentalBond)
                && data.category != Category::Status
                && !data.is_max
                && !data.is_z
                && effects.multihit.is_none()
                && data.script != Script::BeatUp
                && !spread
                && !smart
                && !["noparentalbond", "charge", "futuremove"]
                    .iter()
                    .any(|f| data.flags.has(f));
            self.move_multihit =
                effects.multihit.is_some() || data.script == Script::BeatUp || parental_bond;

            // Gen 3's tryMoveHit runs PrepareHit before the move's Try (data/mods/gen3/
            // scripts.ts): Protect's stall roll and Destiny Bond's onPrepareHit, then Snatch's
            // onAnyPrepareHit (a Stockpile at 3 layers is still snatched).
            let gen3_prepared = self.rules.generation == 3;
            if gen3_prepared {
                if data.script == Script::Protect
                    && !(self.will_act() && self.stall_move(side, user))
                {
                    break 'used true;
                }
                if data.script == Script::DestinyBond {
                    // (Gen 3's ends it and starts it again, as gen 6's.)
                    let lingering = &mut self.st_mut(side, user).volatiles.lingering;
                    lingering.set_destiny_bond(false);
                }
                if self.snatch((usize::from(action.side), action.pokemon), data) {
                    break 'used true;
                }
            }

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
            // recharge turn (`mustrecharge`, every gen), even one whose queued move Champions'
            // Encore has made the damaging move it encored.
            if matches!(data.script, Script::SuckerPunch | Script::UpperHand) {
                let (s, p) = targets[0];
                // (Sucker Punch counts Me First as an attack, but in gen 4; Upper Hand does not.)
                let gen4 = self.rules.generation <= 4;
                let recharging = self.st(s, p).volatiles.must_recharge > 0;
                let usable = self.queued_move(s, p).is_some_and(|(m, priority)| {
                    if data.script == Script::SuckerPunch {
                        !recharging
                            && (m.category != Category::Status || m.id == "mefirst" && !gen4)
                    } else {
                        m.category != Category::Status && priority > 0
                    }
                });
                if !usable {
                    break 'used true;
                }
            }

            // Try: gen 4's Feint only at a Pokémon with `protect` (data/mods/gen4/moves.ts).
            if data.script == Script::Feint && self.rules.generation == 4 {
                let (s, p) = targets[0];
                if !self.st(s, p).volatiles.one_turn.has(OneTurn::PROTECT) {
                    break 'used true;
                }
            }

            // Try: Stockpile fails at 3 layers, Spit Up and Swallow without any (gen 5 on, a
            // snatched Swallow, `sourceEffect` Snatch, skips the check and heals a quarter);
            // Magnet Rise fails on a user rooted by Ingrain or grounded by Smack Down.
            let assorted = self.st(side, user).volatiles.assorted;
            let layers = assorted.stockpile().0;
            let snatched_swallow =
                data.script == Script::Swallow && self.snatching && self.rules.generation >= 5;
            if data.script == Script::Stockpile && layers >= 3
                || matches!(data.script, Script::SpitUp | Script::Swallow)
                    && layers == 0
                    && !snatched_swallow
                || data.script == Script::MagnetRise
                    && (self.st(side, user).volatiles.lingering.ingrain()
                        || self.st(side, user).volatiles.smack_down)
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
                && self.dex().species(self.species_of(side, user)).base_species != "Morpeko"
            {
                break 'used true;
            }
            // Hyperspace Fury's onTry: only Hoopa-Unbound can use it; Dark Void's: only Darkrai
            // (any forme), or anyone it was bounced back by (Magic Bounce). Both nulls fail.
            // Gen 6's Dark Void has no onTry (data/mods/gen6/moves.ts).
            if data.script == Script::SpeciesOnly
                && !(data.id == "darkvoid" && self.rules.generation <= 6)
            {
                let species = self.dex().species(self.species_of(side, user));
                let allowed = if data.id == "hyperspacefury" {
                    species.name == "Hoopa-Unbound"
                } else {
                    species.base_species == "Darkrai" || action.has(Action::BOUNCED)
                };
                if !allowed {
                    break 'used true;
                }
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
            // Sleep Talk's and Snore's onTry: only while asleep (or with Comatose).
            if matches!(data.script, Script::SleepTalk | Script::Snore)
                && self.mon(side, user).status != Status::Sleep
                && !self.has_ability(side, user, Ability::Comatose)
            {
                break 'used true;
            }
            // Gen 4's hit steps for a calling move aimed at its user: hitStepAccuracy's events
            // still run for a self-targeting status move there (No Guard's Accuracy handlers tie;
            // a Micle Berry's volatile ends), before the onHit below.
            if self.rules.generation == 4
                && matches!(
                    data.script,
                    Script::SleepTalk
                        | Script::MirrorMove
                        | Script::Copycat
                        | Script::Assist
                        | Script::Metronome
                )
            {
                self.accuracy_check(side, user, data, physical, (side, user), false);
                // Gen 4's Sleep Talk's onTryHit: it fails under choicelock or Encore.
                let state = self.st(side, user);
                if data.script == Script::SleepTalk
                    && (state.volatiles.assorted.choice_lock().is_some()
                        || state.volatiles.locks.encore() > 0)
                {
                    break 'used true;
                }
            }
            // Sleep Talk's onHit: useMove on one of the user's moves, at random, other than those
            // it cannot call (`nosleeptalk`, two-turn moves), with a random target. The called
            // move's result is the move's (`moveThisTurnResult`), and AfterMove sees it.
            if data.script == Script::SleepTalk {
                // Gen 3's (gen 4's onTryHit, inherited: data/mods/gen4/moves.ts) fails under
                // choicelock or Encore. (Gen 4 inherits the same handler.)
                if self.rules.generation == 3 {
                    let volatiles = &self.st(side, user).volatiles;
                    if volatiles.assorted.choice_lock().is_some() || volatiles.locks.encore() > 0 {
                        break 'used true;
                    }
                }
                // spreadMoveHit's TryPrimaryHit at the user comes before the onHit.
                self.try_primary_hit_ties(side, user);
                let moves = self.moves_of(side, user);
                let callable: Vec<u8> = (0..4u8)
                    .filter(|&slot| {
                        moves[usize::from(slot)].is_some_and(|m| {
                            let data = self.dex().move_data(m);
                            let flags = &data.flags;
                            // Nor a Z-Move of its own (but the type ones, of 1 power), nor a
                            // Max Move.
                            !flags.has("nosleeptalk")
                                && !flags.has("charge")
                                && !(data.is_z && data.base_power != 1)
                                && !data.is_max
                        })
                    })
                    .collect();
                if callable.is_empty() {
                    break 'used true;
                }
                let slot = callable[self.rng.sample(callable.len())];
                // Gen 3's picks a move with no PP left too, and then does nothing (`cant nopp`,
                // returning nothing: no failure).
                if self.rules.generation == 3 && self.pp_of(side, user, slot) == 0 {
                    break 'used false;
                }
                let called = self.move_data(side, user, slot);
                let called = self.called_as_z(side, user, data, called);
                // getRandomTarget reads the move as written (Curse aims at a foe; its
                // ModifyMove then turns a non-Ghost user's at itself).
                let aim = self
                    .dex()
                    .move_data(moves[usize::from(slot)].expect("a callable move"));
                // (A move a Z-Move calls becomes its Z-Move first: useMoveInner draws the target
                // for that, Breakneck Blitz aiming at a foe where Bide aimed at its user.)
                let aim = if called.is_z { called } else { aim };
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
                // The called move's `sourceEffect` is this one (Trump Card reads its PP).
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                called_action.z = false;
                let (called, result) = self.use_move(
                    &called_action,
                    called,
                    called_target,
                    false,
                    true,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Gen 4's Mirror Move's onHit (data/mods/gen4/moves.ts; aimed at its user): useMove
            // on the move that last got the user (`getLastAttackedBy`) at a random target, like
            // Copycat; it fails without one, on one of its list, or if the Pokémon that used it
            // no longer knows it.
            // Gen 2's (data/mods/gen2/moves.ts): the foe's `lastMove`, unless it is on its
            // list or the user knows it.
            let gen2_mirror = if data.script == Script::MirrorMove && self.rules.generation == 2 {
                let dex = self.dex();
                let foe = self.sides[1 - side].active[0];
                let called =
                    foe.and_then(|p| match self.st(1 - side, p).volatiles.locks.last_move() {
                        Some(STRUGGLE) => dex.move_id("struggle"),
                        _ => self.gen1_last_move_id(1 - side, p),
                    });
                const NO_MIRROR_GEN2: [&str; 6] = [
                    "metronome",
                    "mimic",
                    "mirrormove",
                    "sketch",
                    "sleeptalk",
                    "transform",
                ];
                match called {
                    Some(id)
                        if !NO_MIRROR_GEN2.contains(&dex.move_data(id).id.as_str())
                            && !self.moves_of(side, user).contains(&Some(id)) =>
                    {
                        Some(id)
                    }
                    _ => break 'used true,
                }
            } else {
                None
            };
            if data.script == Script::MirrorMove && self.rules.generation <= 4 {
                self.try_primary_hit_ties(side, user);
                let dex = self.dex();
                // (Struggle, recorded with no id, is on the list below: it fails too.)
                let (code, called) = self.st(side, user).last_attacked_by[0];
                let (code, called) = match gen2_mirror {
                    Some(id) => (1, Some(id)),
                    None => (code, called),
                };
                let Some(called) = called.filter(|_| code != 0) else {
                    break 'used true;
                };
                let (s, p) = pokemon_from_code(code);
                // Gen 3's list (data/mods/gen3/moves.ts): Struggle may be mirrored.
                const NO_MIRROR_GEN3: [&str; 19] = [
                    "assist",
                    "curse",
                    "doomdesire",
                    "focuspunch",
                    "futuresight",
                    "magiccoat",
                    "metronome",
                    "mimic",
                    "mirrormove",
                    "naturepower",
                    "psychup",
                    "roleplay",
                    "sketch",
                    "sleeptalk",
                    "spikes",
                    "spitup",
                    "taunt",
                    "teeterdance",
                    "transform",
                ];
                const NO_MIRROR: [&str; 46] = [
                    "acupressure",
                    "aromatherapy",
                    "assist",
                    "chatter",
                    "copycat",
                    "counter",
                    "curse",
                    "doomdesire",
                    "feint",
                    "focuspunch",
                    "futuresight",
                    "gravity",
                    "hail",
                    "haze",
                    "healbell",
                    "helpinghand",
                    "lightscreen",
                    "luckychant",
                    "magiccoat",
                    "mefirst",
                    "metronome",
                    "mimic",
                    "mirrorcoat",
                    "mirrormove",
                    "mist",
                    "mudsport",
                    "naturepower",
                    "perishsong",
                    "psychup",
                    "raindance",
                    "reflect",
                    "roleplay",
                    "safeguard",
                    "sandstorm",
                    "sketch",
                    "sleeptalk",
                    "snatch",
                    "spikes",
                    "spitup",
                    "stealthrock",
                    "struggle",
                    "sunnyday",
                    "tailwind",
                    "toxicspikes",
                    "transform",
                    "watersport",
                ];
                let called_data = dex.move_data(called);
                // `source.lastMove`: none once it has switched out (clearVolatile).
                let source_moved = self.slot_of(s, p).is_some()
                    && self.st(s, p).volatiles.locks.last_move().is_some();
                if gen2_mirror.is_some() {
                    // (Checked above.)
                } else if !source_moved
                    || if self.rules.generation <= 3 {
                        NO_MIRROR_GEN3.contains(&called_data.id.as_str())
                    } else {
                        NO_MIRROR.contains(&called_data.id.as_str())
                    }
                    || !self.moves_of(s, p).contains(&Some(called))
                {
                    break 'used true;
                }
                self.st_mut(side, user).called_move = Some(called);
                let called_target = self.called_target(side, user, called_data);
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
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    called_target,
                    false,
                    false,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Copycat's onHit: useMove on the last move used in the battle (none: nothing
            // happens, gen 5's fails; a `failcopycat` one fails) at a random target, like Sleep
            // Talk.
            if data.script == Script::Copycat {
                // spreadMoveHit's TryPrimaryHit at the user comes before the onHit.
                self.try_primary_hit_ties(side, user);
                let dex = self.dex();
                let called = match self.last_move {
                    // (data/mods/gen5/moves.ts: `return false`, with no Updates after; gen 4's
                    // returns nothing, as the later gens'.)
                    LastMove::None if self.rules.generation == 5 => break 'used true,
                    LastMove::None => {
                        self.calling_move_hit_ends(side, user);
                        break 'used false;
                    }
                    // A Z-Move (`isZ`) fails.
                    LastMove::Struggle | LastMove::Z => break 'used true,
                    LastMove::Move(id) => id,
                };
                let called_data = dex.move_data(called);
                if called_data.flags.has("failcopycat") || called_data.is_max || called_data.is_z {
                    break 'used true;
                }
                self.st_mut(side, user).called_move = Some(called);
                // (A Z-Move's call aims as the called move's Z-Move: see Sleep Talk's.)
                let as_z = self.called_as_z(side, user, data, called_data);
                let called_target =
                    self.called_target(side, user, if as_z.is_z { as_z } else { called_data });
                // A non-Ghost user's Curse turns at itself (ModifyMove, then getRandomTarget for
                // the new target type, which draws nothing).
                let called_data = self.move_data(side, user, CALLED);
                let called_data = self.called_as_z(side, user, data, called_data);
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
                // The called move's `sourceEffect` is this one (Trump Card reads its PP).
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                called_action.z = false;
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    called_target,
                    false,
                    false,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Assist's onHit: useMove on a move drawn from the other team members' moves (not
            // `noassist` ones), in the team's order, at a random target, like Copycat; none:
            // it fails.
            if data.script == Script::Assist {
                // spreadMoveHit's TryPrimaryHit at the user comes before the onHit.
                self.try_primary_hit_ties(side, user);
                let dex = self.dex();
                let mut pool: Vec<crate::dex::MoveId> = Vec::new();
                let team: Vec<u8> = self.sides[side].in_battle().collect();
                // Gen 4's (data/mods/gen4/moves.ts) also leaves out Gravity's moves while it is
                // up, and healing moves for a user under Heal Block.
                let gen4 = self.rules.generation <= 4;
                let gravity = gen4 && self.field.gravity > 0;
                let heal_block = gen4 && self.st(side, user).volatiles.locks.heal_block() > 0;
                for p in team {
                    if p == user {
                        continue;
                    }
                    for m in self.moves_of(side, p).into_iter().flatten() {
                        let m_data = dex.move_data(m);
                        if !m_data.flags.has("noassist")
                            && !m_data.is_max
                            && !m_data.is_z
                            && !(gravity && m_data.flags.has("gravity"))
                            && !(heal_block && m_data.flags.has("heal"))
                        {
                            pool.push(m);
                        }
                    }
                }
                if pool.is_empty() {
                    break 'used true;
                }
                let called = pool[self.rng.sample(pool.len())];
                self.st_mut(side, user).called_move = Some(called);
                let called_data = self.move_data(side, user, CALLED);
                let called_data = self.called_as_z(side, user, data, called_data);
                // (A Z-Move's call aims as the called move's Z-Move: see Sleep Talk's.)
                let aim = if called_data.is_z {
                    called_data
                } else {
                    dex.move_data(called)
                };
                let called_target = self.called_target(side, user, aim);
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
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    called_target,
                    false,
                    false,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Metronome's onHit: useMove on a move drawn from the pool (none: it fails), at a
            // random target, like Copycat.
            if data.script == Script::Metronome {
                // spreadMoveHit's TryPrimaryHit at the user comes before the onHit.
                self.try_primary_hit_ties(side, user);
                let dex = self.dex();
                let mut pool: Vec<crate::dex::MoveId> = dex.metronome.clone();
                // Gens 2 and 4's onHit (Showdown's built onHit; gen 4's data/mods/gen4/moves.ts)
                // leaves out the user's own moves (`[2, 4].includes(this.gen)`), Gravity's moves
                // under Gravity and healing moves under Heal Block.
                if matches!(self.rules.generation, 2 | 4) {
                    let own = self.moves_of(side, user);
                    let gravity = self.field.gravity > 0;
                    let heal_block = self.st(side, user).volatiles.locks.heal_block() > 0;
                    pool.retain(|&m| {
                        let flags = &dex.move_data(m).flags;
                        !own.contains(&Some(m))
                            && !(gravity && flags.has("gravity"))
                            && !(heal_block && flags.has("heal"))
                    });
                }
                if pool.is_empty() {
                    break 'used true;
                }
                let called = pool[self.rng.sample(pool.len())];
                self.st_mut(side, user).called_move = Some(called);
                let called_data = self.move_data(side, user, CALLED);
                let called_data = self.called_as_z(side, user, data, called_data);
                // (A Z-Move's call aims as the called move's Z-Move: see Sleep Talk's.)
                let aim = if called_data.is_z {
                    called_data
                } else {
                    self.dex().move_data(called)
                };
                let called_target = self.called_target(side, user, aim);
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
                // The called move's `sourceEffect` is this one (Trump Card reads its PP).
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                called_action.z = false;
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    called_target,
                    false,
                    false,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                used_data = called;
                self.calling_move_hit_ends(side, user);
                called_result = Some(result);
                break 'used result == MoveResult::Failure;
            }
            // Future Sight's and Doom Desire's onTry: a future move on the target's position (if
            // there is none already, of either) instead of hitting now; its NOT_FAIL is a
            // success.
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
                // (Gen 5's Future Sight, not Doom Desire, also sets a duration; gen 4's both.)
                let generation = self.rules.generation;
                c.future_duration =
                    if generation <= 4 || generation == 5 && data.id == "futuresight" {
                        3
                    } else {
                        0
                    };
                c.future_doom = data.id == "doomdesire";
                // Gen 4's onTry works out the damage now: getDamage for a typeless special move
                // with no critical hit, which rolls (data/mods/gen4/moves.ts). Gen 3's Doom
                // Desire is a physical one (data/mods/gen3/moves.ts).
                if generation <= 4 {
                    let used = MoveUse {
                        side,
                        user,
                        data,
                        move_type: None,
                        spread: false,
                        after_round: false,
                        physical: generation <= 3 && data.id == "doomdesire",
                        beat_up: [0; MAX_TEAM],
                        parental_bond: false,
                        present: None,
                    };
                    self.move_no_crit = true;
                    let damage = self.get_damage(used, (s, p), 1);
                    self.move_no_crit = false;
                    self.sides[s].slot_conditions[slot].future_damage =
                        damage.min(u32::from(u16::MAX)) as u16;
                }
                // Gen 5's Future Sight (and generation 4's both) return null, not NOT_FAIL:
                // trySpreadMoveHit's false, a failure (the Metronome item's count starts over).
                break 'used generation <= 4 || generation == 5 && data.id == "futuresight";
            }
            // Gen 4's Endeavor's onTry (before the hit steps): it fails (null) unless the target
            // has more HP than the user (data/mods/gen4/moves.ts).
            if data.script == Script::Endeavor
                && self.rules.generation <= 4
                && targets
                    .first()
                    .is_some_and(|&(s, p)| self.mon(side, user).hp >= self.mon(s, p).hp)
            {
                break 'used true;
            }
            // Gen 4's Focus Punch's onTry: a Pokémon that lost its focus fails (null), its PP
            // spent (data/mods/gen4/moves.ts).
            if data.script == Script::FocusPunch
                && self.rules.generation <= 4
                && self.st(side, user).volatiles.lost_focus
            {
                break 'used true;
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
                && self.rules.generation != 2
                && !(state.volatiles.one_turn.has(counter_volatile(data))
                    && state.volatiles.counter_slot != 0)
                || data.script == Script::MetalBurst
                    && !state.last_foe_hit().is_some_and(|h| h.this_turn())
            {
                break 'used true;
            }
            // Try: Clangorous Soul needs more than a third of the user's HP, Fillet Away more than
            // half; No Retreat fails if already used; Rest needs an awake user missing HP;
            // Teleport someone to switch in (canSwitch).
            let mon = self.mon(side, user);
            let share = if data.id == "filletaway" { 50 } else { 33 };
            if data.script == Script::ClangorousSoul
                && (u32::from(mon.hp) * 100 <= u32::from(mon.max_hp()) * share
                    || mon.max_hp() == 1)
                || data.script == Script::Teleport
                    && (self.bench(side).is_empty()
                        || self.st(side, user).volatiles.commanded != 0
                        // Gen 7's (`onTry: false`, data/mods/gen7/moves.ts) always fails.
                        || self.rules.generation <= 7)
                || data.script == Script::NoRetreat && self.st(side, user).volatiles.no_retreat
                // Rest's onTry: fails if the user is asleep or has Comatose (false), at full HP
                // or has Insomnia (null, which fails all the same).
                || data.script == Script::Rest
                    && (mon.status == Status::Sleep && self.rules.generation != 2
                        || self.has_ability(side, user, Ability::Comatose)
                        || mon.hp == mon.max_hp()
                        || self.has_ability(side, user, Ability::Insomnia)
                        || self.has_ability(side, user, Ability::VitalSpirit))
            {
                break 'used true;
            }
            // Round's onTry: the first Round still queued, on either side (not one chosen as a
            // Z-Move), goes next (prioritizeAction) at double power.
            if data.script == Script::Round {
                // The queued action's own move (Showdown's action.move), which may no longer be in
                // the Pokémon's slots (Transform changes them).
                let next_round = self.queue.iter().position(|a| {
                    a.kind == ActionKind::Move
                        && !a.z
                        && self.aimed_move_data(&a).script == Script::Round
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
                let flung = item.and_then(|id| self.dex().item(id).fling.as_ref());
                // (`ignoringItem(true)`: before gen 5, Klutz does not stop it.)
                let ignored = if self.rules.generation <= 4 {
                    self.field.magic_room > 0 || self.st(side, user).volatiles.embargo > 0
                } else {
                    self.ignoring_item(side, user) || self.has_ability(side, user, Ability::Klutz)
                };
                if ignored
                    || item.is_some_and(|id| self.item_stays_with(id, (side, user)))
                    || flung.is_none()
                {
                    break 'used true;
                }
                // A berry: the user's Cud Chew keeps it (its onEatItem, as a singleEvent).
                if let Some(id) = item
                    && matches!(self.dex().item(id).effect, ItemEffect::Berry(_))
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
            // Natural Gift's onPrepareHit: it fails while the user ignores its item or holds
            // no berry; otherwise its power is the berry's, and the berry goes (`setItem('')`,
            // then `lastItem` and AfterUseItem, as useItem).
            if data.script == Script::NaturalGift {
                let Some((_, power)) = self.natural_gift_of(side, user) else {
                    break 'used true;
                };
                if let Some(gift) = &mut self.natural_gift {
                    gift.2 = power;
                }
                self.mon_mut(side, user)
                    .set_pending_staleness(Pokemon::STALE_INTERNAL);
                self.use_item(side, user);
            }
            // A pledge's onPrepareHit: the first move action in the queue of an active ally (not
            // fainted, nor chosen as a Z-Move) using another pledge goes next (prioritizeAction, order 3) with this move
            // as its `sourceEffect`, and this one fails (null).
            if data.script == Script::Pledge {
                let own = pledge_code(data);
                let ally_pledge = self.queue.iter().position(|a| {
                    let (s, p) = (usize::from(a.side), a.pokemon);
                    a.kind == ActionKind::Move
                        && !a.z
                        && s == side
                        && p != user
                        && self.slot_of(s, p).is_some()
                        && !self.mon(s, p).fainted()
                        && !matches!(pledge_code(self.aimed_move_data(&a)), 0)
                        && pledge_code(self.aimed_move_data(&a)) != own
                });
                if let Some(index) = ally_pledge {
                    let mut next = self.queue.remove(index);
                    next.order = 3;
                    next.set(Action::AFTER_ROUND, false);
                    self.pledge_source = Some((pokemon_code(side, next.pokemon), own));
                    self.queue.insert(0, next);
                    break 'used true;
                }
            }
            // Gen 7's Toxic's onPrepareHit (data/mods/gen7/moves.ts; gen 6's too, not gen 5's):
            // a Poison-type user gets `toxic`.
            if data.script == Script::Toxic
                && (6..=7).contains(&self.rules.generation)
                && self.types(side, user).contains(&Type::Poison)
            {
                self.add_volatile((side, user), "toxic", (side, user));
            }
            // PrepareHit: Protect fails if nothing else will act this turn, or its stall roll fails.
            if data.script == Script::Protect
                && !gen3_prepared
                && !(self.will_act() && self.stall_move(side, user))
            {
                break 'used true;
            }
            // Ally Switch's onPrepareHit (gen 9: the gen 8 mod deletes it, so used in a row it
            // never fails).
            if data.script == Script::AllySwitch
                && self.rules.generation >= 9
                && !self.ally_switch_prepare(side, user)
            {
                break 'used true;
            }
            // Destiny Bond's onPrepareHit: used again while it lasts, it ends instead and fails
            // (gen 6's, data/mods/gen6/moves.ts, ends it and goes on to start it again).
            if data.script == Script::DestinyBond && !gen3_prepared {
                let gen6 = self.rules.generation <= 6;
                let lingering = &mut self.st_mut(side, user).volatiles.lingering;
                if lingering.destiny_bond() {
                    lingering.set_destiny_bond(false);
                    if !gen6 {
                        break 'used true;
                    }
                }
            }
            // runEvent('PrepareHit'): Protean's and Libero's, then Snatch's.
            self.protean(action, data, move_type);
            if !gen3_prepared && self.snatch((usize::from(action.side), action.pokemon), data) {
                break 'used true;
            }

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
            // Gen 6 and before swap hit steps 1 and 2 (sim/battle-actions.ts): hitStepTypeImmunity
            // comes before hitStepTryHitEvent (an immune target is never protected, absorbed or
            // bounced). Gen 3's tryMoveHit only notes it (naturalImmunity): the target still
            // takes the accuracy roll and the TryHit event, and fails after them (below).
            // Gen 2's tryMoveHit (data/mods/gen2/scripts.ts): the type immunity and the move's
            // own TryImmunity, then the TryHit event (Protect), then the accuracy roll.
            let gen2 = self.rules.generation == 2;
            if (4..=6).contains(&self.rules.generation) || gen2 {
                let before = targets.len();
                targets.retain(|&t| self.run_immunity(side, user, data, move_type, t));
                if gen2 {
                    self.try_immunity(action, data, (side, user), &mut targets);
                }
                smart &= targets.len() == before;
                if targets.is_empty() {
                    break 'used true;
                }
            }
            // Gen 4 also swaps hitStepAccuracy in before hitStepTryImmunity and the TryHit event
            // (sim/battle-actions.ts): an absorbing ability (Water Absorb) or a move's own
            // immunity (Captivate's) comes after the accuracy roll, and the move's own immunity
            // before Magic Coat or Protect (Worry Seed at an Insomnia holder is not bounced).
            // Gen 3's tryMoveHit rolls the accuracy there too (data/mods/gen3/scripts.ts), its
            // move's own immunity failing only after the TryHit event.
            // Gen 3's spread move goes through tryMoveHit target by target (useMoveInner,
            // data/mods/gen3/scripts.ts): each target's accuracy roll comes just before its own
            // hit, after the earlier targets' (`gen3_spread`, rolled in the hit loop below, or at
            // a failure before it).
            let gen3_spread = self.rules.generation <= 3 && spread;
            let gen3_pending: PerTarget<(usize, u8)> = if gen3_spread {
                targets
            } else {
                PerTarget::default()
            };
            if self.rules.generation <= 4 && !gen3_spread && !gen2 {
                let sure = data.script == Script::Pursuit
                    && last_target.is_some_and(|(s, p)| self.switching_out(s, p));
                let before = targets.len();
                targets.retain(|&t| self.accuracy_check(side, user, data, physical, t, sure));
                if self.rules.generation == 4 {
                    self.try_immunity(action, data, (side, user), &mut targets);
                }
                smart &= targets.len() == before;
                if targets.is_empty() {
                    break 'used true;
                }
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
            // Max Guard's onTryHit (priority 3, with the Protect family's): it stops every move
            // but a few, Max Moves and status moves too (NOT_FAIL), and ends smartTarget.
            if targets
                .iter()
                .any(|&(s, p)| self.st(s, p).volatiles.one_turn.has(OneTurn::MAX_GUARD))
            {
                let passes = MAX_GUARD_BYPASS.contains(&data.id.as_str());
                targets.retain(|&(s, p)| {
                    let blocked =
                        !passes && self.st(s, p).volatiles.one_turn.has(OneTurn::MAX_GUARD);
                    smart &= !blocked;
                    !blocked
                });
            }
            // A Max Move or a damaging Z-Move (`isZOrMaxPowered`, with no protect flag) gets through
            // the Protect family, Wide Guard, Quick Guard and Mat Block (checkMoveBypassesProtect),
            // for a quarter of the damage (`bypassProtect`), but for G-Max One Blow and G-Max
            // Rapid Flow, at full damage. (A status move used as a Z-Move has the move's protect
            // flag, and stops as the move would.)
            if (data.base_move.is_some() || data.z_powered && !data.flags.has("protect"))
                && !["gmaxoneblow", "gmaxrapidflow"].contains(&data.id.as_str())
            {
                let spread_target = matches!(
                    target_kind,
                    MoveTarget::AllAdjacent | MoveTarget::AllAdjacentFoes
                );
                for &(s, p) in &targets {
                    let shielded = self.st(s, p).volatiles.one_turn.has(OneTurn::PROTECTING)
                        || self.sides[s].wide_guard && spread_target
                        || self.sides[s].quick_guard && action.priority > 0
                        || self.sides[s].mat_block && target_kind != MoveTarget::SelfTarget;
                    if shielded {
                        self.protect_pierced |= 1 << (pokemon_code(s, p) - 1);
                    }
                }
            }
            // The base game's Unseen Fist (onModifyMove): a contact move loses its protect flag,
            // so nothing in the Protect family stops it, at full damage.
            let unseen_fist = self.has_ability(side, user, Ability::UnseenFist)
                && self.makes_contact(side, user, data, physical);
            if data.flags.has("protect") && !(unseen_fist && !self.champions()) {
                let spread_target = matches!(
                    target_kind,
                    MoveTarget::AllAdjacent | MoveTarget::AllAdjacentFoes
                );
                // Piercing Drill's and (Champions) Unseen Fist's onHitProtect: a contact move gets
                // through the Protect family, Wide Guard and Quick Guard
                // (checkMoveBypassesProtect), for a quarter of the damage.
                let pierces = self.has_ability(side, user, Ability::PiercingDrill)
                    && self.makes_contact(side, user, data, physical)
                    || unseen_fist;
                let mut pierced = 0u16;
                // Gen 6's Wide Guard blocks only damaging moves (data/mods/gen6/moves.ts).
                let guarded = spread_target
                    && !(self.rules.generation <= 6 && data.category == Category::Status);
                // Gen 5's Quick Guard looks at the move's own priority, not Prankster's
                // (data/mods/gen5/moves.ts).
                let quick = if self.rules.generation <= 5 {
                    data.priority > 0
                } else {
                    action.priority > 0
                };
                targets.retain(|&(s, p)| {
                    if self.sides[s].wide_guard && guarded {
                        if !pierces {
                            return false;
                        }
                        pierced |= 1 << (pokemon_code(s, p) - 1);
                    }
                    if self.sides[s].quick_guard && quick {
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
                        // King's Shield, Burning Bulwark, Silk Trap and Obstruct let status moves
                        // through, as does Mat Block (a side condition's, after the volatiles').
                        || (shields.has(OneTurn::KINGS_SHIELD)
                            || shields.has(OneTurn::BURNING_BULWARK)
                            || shields.has(OneTurn::SILK_TRAP)
                            || shields.has(OneTurn::OBSTRUCT)
                            || self.sides[s].mat_block && target_kind != MoveTarget::SelfTarget)
                            && data.category != Category::Status;
                    if blocked && pierces {
                        pierced |= 1 << (pokemon_code(s, p) - 1);
                        unprotected.push((s, p));
                        continue;
                    }
                    // A block also ends Dragon Darts' smartTarget.
                    smart &= !blocked;
                    // Gen 4's Protect (data/mods/gen4/moves.ts) keeps a rampage going: the
                    // blocked user's `lockedmove` lasts 2 turns again while 2 or more are left
                    // of its true duration.
                    if blocked && self.rules.generation <= 4 {
                        let rampage = &mut self.st_mut(side, user).volatiles.rampage;
                        if rampage.locked() > 0 && rampage.true_duration() >= 2 {
                            rampage.set_locked(2);
                        }
                    }
                    if !blocked {
                        unprotected.push((s, p));
                    } else if self.contact_checked(side, user, data, physical, (side, user)) {
                        self.shield_contact(shields, (side, user), (s, p));
                    }
                }
                targets = unprotected;
                self.protect_pierced |= pierced;
            }
            // Crafty Shield's onTryHit (priority 3, a side condition's: after the Protect
            // family's): a status move not aimed at its user or the field stops on the side's
            // Pokémon (NOT_FAIL), whatever its flags.
            if data.category == Category::Status
                && !matches!(target_kind, MoveTarget::SelfTarget | MoveTarget::All)
            {
                targets.retain(|&(s, _)| !self.sides[s].crafty_shield);
            }
            // Magic Coat's onTryHit (priority 2, before the abilities'): a reflectable move from
            // another Pokémon (not one already bounced), at a holder not semi-invulnerable, is
            // used back at its user by the holder (`pranksterBoosted` as Magic Coat was), and
            // stops there (null, a failure). Gen 4's (data/mods/gen4/moves.ts) bounces at a
            // semi-invulnerable holder too, and removes the volatile first.
            // (A gen 3 spread move's targets bounce it after their own accuracy roll, in the
            // hit loop below.)
            let gen4 = self.rules.generation <= 4;
            let mut coated = PerTarget::default();
            let mut gen3_coated: PerTarget<(usize, u8)> = PerTarget::default();
            for (s, p) in targets {
                if (s, p) != (side, user)
                    && self.st(s, p).volatiles.one_turn.has(OneTurn::MAGIC_COAT)
                    && !action.has(Action::BOUNCED)
                    && data.flags.has("reflectable")
                    && (gen4 || self.semi_invulnerable(s, p).is_none())
                {
                    if gen3_spread {
                        gen3_coated.push((s, p));
                        coated.push((s, p));
                        continue;
                    }
                    if gen4 {
                        self.st_mut(s, p)
                            .volatiles
                            .one_turn
                            .remove(OneTurn::MAGIC_COAT);
                    }
                    let prankster = self.st(s, p).volatiles.magic_coat_prankster;
                    self.magic_bounce(action, data, (s, p), prankster);
                    try_hit_failed = true;
                    smart = false;
                    continue;
                }
                coated.push((s, p));
            }
            targets = coated;
            // The targets' abilities' onTryHit (after the guards and Protect; Magic Bounce's,
            // Sap Sipper's and Overcoat's at priority 1 first, the others at 0: each target has
            // one, so the order between targets changes nothing). Each null is a failure. Magic
            // Bounce sends the move back before the next target's handlers run. Flash Fire's also
            // makes the move sure to hit (`move.accuracy = true`) the targets left.
            let mut kept = PerTarget::default();
            // Pursuit's onModifyMove: it never misses a target switching out; Sky Drop's, as it
            // lifts its target.
            let mut sure_hit = data.script == Script::Pursuit
                && last_target.is_some_and(|(s, p)| self.switching_out(s, p))
                || data.script == Script::SkyDrop && self.move_sky_drop_lift;
            for (s, p) in targets {
                if (s, p) != (side, user) && self.bounces(action, data, (s, p), (s, p)) {
                    self.magic_bounce(action, data, (s, p), false);
                    try_hit_failed = true;
                    smart = false;
                    continue;
                }
                let flash_fire = self.breakable_ability(s, p) == Ability::FlashFire
                    && move_type == Some(Type::Fire);
                // (A gen 3 spread move's targets meet their abilities' TryHit after their own
                // accuracy roll, in the hit loop below.)
                let absorbed = if gen3_spread {
                    false
                } else if (s, p) != (side, user) {
                    self.ability_try_hit((side, user), data, move_type, (s, p))
                } else {
                    self.own_soundproof((side, user), data)
                };
                // Safety Goggles' onTryHit (an item's, after the abilities'): a powder move fails
                // on a holder the powder would reach.
                let goggles = !absorbed
                    && data.flags.has("powder")
                    && (s, p) != (side, user)
                    && self.item(s, p) == ItemEffect::SafetyGoggles
                    && !self
                        .dex()
                        .type_chart
                        .immune_to_effect("powder", &self.types(s, p));
                if absorbed || goggles {
                    try_hit_failed = true;
                    smart = false;
                    // (Gens 3 and 4's Flash Fire sets no `move.accuracy = true`: their onTryHit
                    // replaces the base one.)
                    sure_hit |= flash_fire && self.rules.generation >= 5;
                } else {
                    // Gen 4's Focus Sash's onTryHit (an item's): `focussash` at full HP.
                    if self.rules.generation <= 4
                        && (s, p) != (side, user)
                        && self.item(s, p) == ItemEffect::FocusSash
                        && self.mon(s, p).hp == self.mon(s, p).max_hp()
                        && !(effects.ohko.is_some()
                            && self.breakable_ability(s, p) == Ability::Sturdy)
                    {
                        self.sash_volatile |= 1 << (s * MAX_TEAM + usize::from(p));
                    }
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
                for &t in &gen3_pending {
                    self.accuracy_check(side, user, data, physical, t, sure_hit);
                }
                neither = !try_hit_failed;
                break 'used try_hit_failed;
            }
            // Gen 2's accuracy roll, after the TryHit event.
            // (Gen 2's Pursuit has no onModifyMove: it may miss a Pokémon switching out.)
            if gen2 {
                let sure = sure_hit && data.script != Script::Pursuit;
                targets.retain(|&t| self.accuracy_check(side, user, data, physical, t, sure));
                if targets.is_empty() {
                    break 'used true;
                }
            }

            // hitStepTypeImmunity (status moves ignore immunity), then hitStepAccuracy.
            let before = targets.len();
            let mut hit: PerTarget<(usize, u8)> = targets
                .into_iter()
                .filter(|&t| self.run_immunity(side, user, data, move_type, t))
                .collect();
            if self.rules.generation != 4 && !gen2 {
                self.try_immunity(action, data, (side, user), &mut hit);
            }
            if self.rules.generation > 4 {
                hit.retain(|&(s, p)| {
                    self.accuracy_check(side, user, data, physical, (s, p), sure_hit)
                });
            }
            if hit.is_empty() {
                for &t in &gen3_pending {
                    self.accuracy_check(side, user, data, physical, t, sure_hit);
                }
                break 'used true;
            }
            // The moves' own onTryHit (spreadMoveHit's, after the accuracy check): Foresight's
            // and Odor Sleuth's fail on a target with Miracle Eye's volatile, Miracle Eye's on
            // one with Foresight's; Spotlight's fails in singles.
            if data.script == Script::Identify {
                let miracle_eye = data.id == "miracleeye";
                hit.retain(|&(s, p)| {
                    let volatiles = &self.st(s, p).volatiles;
                    !if miracle_eye {
                        volatiles.foresight
                    } else {
                        volatiles.miracle_eye
                    }
                });
            }
            if data.script == Script::Spotlight && self.active_per_side() == 1 {
                hit.retain(|_| false);
            }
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
                    // Before gen 6 an ally's Feint leaves the side's guards.
                    if self.rules.generation >= 6 || s != side {
                        let guards = &mut self.sides[s];
                        broke |= guards.wide_guard
                            || guards.quick_guard
                            || guards.crafty_shield
                            || guards.mat_block;
                        guards.wide_guard = false;
                        guards.quick_guard = false;
                        guards.crafty_shield = false;
                        guards.mat_block = false;
                    }
                    // (Gen 5 keeps the stall counter.)
                    if broke && self.rules.generation >= 6 {
                        let volatiles = &mut self.st_mut(s, p).volatiles;
                        volatiles.stall_power = 0;
                        volatiles.stall_duration = 0;
                    }
                }
            }

            // hitStepStealBoosts: Spectral Thief's user takes its target's raised stages (a
            // boost from itself, then the target's go to 0).
            if data.script == Script::SpectralThief {
                let (s, p) = hit[0];
                let mut stolen = [0; 7];
                for (steal, &stage) in stolen.iter_mut().zip(&self.st(s, p).boosts) {
                    *steal = stage.max(0);
                }
                if stolen.iter().any(|&b| b > 0) {
                    self.boost((side, user), &stolen, (side, user));
                    for (stage, &steal) in self.st_mut(s, p).boosts.iter_mut().zip(&stolen) {
                        if steal > 0 {
                            *stage = 0;
                        }
                    }
                }
            }
            // Mirror Move's and Me First's onTryHit (spreadMoveHit's, after every hit step: the
            // abilities' TryHit, Prankster's Dark immunity, the accuracy check): the target's
            // last move (Mirror Move: one with the `mirror` flag) or its queued damaging move (Me
            // First: not one that fails Me First, nor from a Pokémon that must recharge) is used
            // at it instead (useMove; Me First's with its `mefirst` 1.5x power). Either fails
            // without one; otherwise its null fails the hit loop's first hit: the move did nothing
            // (no `lastSuccessfulMoveThisTurn`), but its result is the called move's (useMove).
            if matches!(data.script, Script::MirrorMove | Script::MeFirst)
                && let Some(&(s, p)) = hit.first()
            {
                let called = if data.script == Script::MirrorMove {
                    let locks = self.st(s, p).volatiles.locks;
                    match locks.last_move() {
                        Some(slot) if slot < STRUGGLE => self.moves_of(s, p)[usize::from(slot)],
                        Some(CALLED) => self.st(s, p).called_move,
                        _ => None,
                    }
                    .map(|m| self.dex().move_data(m))
                    // (A Max Move or Z-Move last: `isMax`, `isZ`, which no base move's slot
                    // shows.)
                    .filter(|m| {
                        m.flags.has("mirror")
                            && !m.is_z
                            && !locks.last_move_max()
                            && !self.last_move_is_z(s, p)
                    })
                } else {
                    self.queued_move(s, p)
                        .map(|(m, _)| m)
                        .filter(|m| {
                            self.st(s, p).volatiles.must_recharge == 0
                                && m.category != Category::Status
                                && !m.flags.has("failmefirst")
                                && !m.is_max
                                && !m.is_z
                        })
                        // (`action.zmove`: a Z choice.)
                        .filter(|_| {
                            !self.queue.iter().any(|a| {
                                a.kind == ActionKind::Move
                                    && usize::from(a.side) == s
                                    && a.pokemon == p
                                    && a.z
                            })
                        })
                };
                let Some(called) = called else {
                    break 'used true;
                };
                if data.script == Script::MeFirst {
                    self.add_volatile((side, user), "mefirst", (side, user));
                }
                self.st_mut(side, user).called_move = called.move_id;
                let called_data = self.move_data(side, user, CALLED);
                let called_data = self.called_as_z(side, user, data, called_data);
                let mut called_action = Action {
                    move_slot: CALLED,
                    target: self.loc_of(side, (s, p)),
                    ..*action
                };
                called_action.set(Action::AFTER_ROUND, false);
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    Some((s, p)),
                    false,
                    false,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                // The called move is the battle's `lastMove` after this (Copycat's).
                used_data = called;
                called_result = Some(result);
                self.move_did_nothing = true;
                break 'used true;
            }
            // Sky Drop's onTryHit (spreadMoveHit's, first). Dropping (its user's `skydrop` goes):
            // it fails at any Pokémon but the one lifted, and does nothing to a Flying type
            // (null). Lifting: it fails at a Substitute or an ally, does nothing to a Pokémon of
            // 200 kg or more, and otherwise adds `twoturnmove` with the target as its `source`
            // (its onStart adds `skydrop`, then runs PrepareHit), and stops (null). Either way
            // the hit loop's first hit fails, and so does the move.
            if data.script == Script::SkyDrop {
                let t = hit[0];
                if self.sky_drop_holder(side, user) {
                    let charging = &mut self.st_mut(side, user).volatiles.charging;
                    let lifted = charging.sky_drop();
                    charging.set_move(None, 0, 0);
                    if pokemon_code(t.0, t.1) != lifted
                        || self.types(t.0, t.1).contains(&Type::Flying)
                    {
                        break 'used true;
                    }
                } else {
                    if self.st(t.0, t.1).volatiles.substitute > 0
                        || t.0 == side
                        // (Gen 5's lifts any weight: data/mods/gen5/moves.ts.)
                        || self.rules.generation >= 6 && self.get_weight(t.0, t.1) >= 2000
                    {
                        break 'used true;
                    }
                    // twoturnmove's onStart: `targetLoc` as for the other two-turn moves (a
                    // called Sky Drop's at its target).
                    let target_loc = if caller_slot.is_none() {
                        action.target
                    } else {
                        self.loc_of(side, t)
                    };
                    // (As for the other two-turn moves: Immunity and TryAddVolatile twice, then
                    // PrepareHit again, Snatch's sort included.)
                    let gen5 = self.rules.generation >= 5;
                    if gen5 {
                        self.immunity_event((side, user));
                    }
                    self.try_add_volatile_abilities((side, user), "twoturnmove");
                    if gen5 {
                        self.immunity_event((side, user));
                    }
                    self.try_add_volatile_abilities((side, user), &data.id);
                    let charging = &mut self.st_mut(side, user).volatiles.charging;
                    charging.set_two_turn(2);
                    charging.set_move(Some(action.move_slot), 2, target_loc);
                    charging.set_sky_drop(pokemon_code(t.0, t.1));
                    self.protean(action, data, move_type);
                    if gen5 {
                        self.snatch((side, user), data);
                    }
                    break 'used true;
                }
            }
            // Nature Power's onTryHit (spreadMoveHit's, before any Substitute): useMove on the
            // terrain's move (Tri Attack without one) at the target, then null: the hit loop
            // ends at once (no Update), and the move takes the called move's result.
            if data.script == Script::NaturePower {
                // Gen 5's always calls Earthquake, with no target (getRandomTarget's), from a
                // move aimed at its user (data/mods/gen5/moves.ts).
                let gen5 = self.rules.generation <= 5;
                let id = match self.field.terrain {
                    // (Gen 4's calls Tri Attack, the same way.)
                    // Gen 3's calls Swift (data/mods/gen3/moves.ts).
                    _ if self.rules.generation <= 3 => "swift",
                    _ if self.rules.generation <= 4 => "triattack",
                    _ if gen5 => "earthquake",
                    Terrain::Electric => "thunderbolt",
                    Terrain::Grassy => "energyball",
                    Terrain::Misty => "moonblast",
                    Terrain::Psychic => "psychic",
                    Terrain::None => "triattack",
                };
                let called = self.dex().move_id(id).expect("Nature Power's moves exist");
                self.st_mut(side, user).called_move = Some(called);
                let called_data = self.move_data(side, user, CALLED);
                let called_data = self.called_as_z(side, user, data, called_data);
                let called_target = if gen5 {
                    self.random_target(side, user, called_data.target)
                        .unwrap_or((side, user))
                } else {
                    hit[0]
                };
                let mut called_action = Action {
                    move_slot: CALLED,
                    target: self.loc_of(side, called_target),
                    ..*action
                };
                called_action.set(Action::AFTER_ROUND, false);
                // The called move's `sourceEffect` is this one (Trump Card reads its PP).
                let caller = std::mem::replace(&mut self.move_caller, data.move_id);
                called_action.z = false;
                let (called, result) = self.use_move(
                    &called_action,
                    called_data,
                    Some(called_target),
                    false,
                    false,
                    Some(action.move_slot),
                );
                self.move_caller = caller;
                // Gen 5's calls it from onHit, in a hit of its own on its user, which goes on
                // after the called move: hitStepMoveHitLoop's Update, then (its damage counting
                // as 0) the one before afterMoveSecondary. (Gen 3's tryMoveHit has neither for
                // a status move's hit.) Between them hitStepMoveHitLoop runs faintMessages: a
                // user the called move's Life Orb knocked out is gone from the second Update.
                if gen5 && self.rules.generation > 3 {
                    self.update(); // eachEvent('Update')
                    let user_down = self.mon(side, user).hp == 0;
                    self.faint_messages(user_down);
                    self.update(); // eachEvent('Update')
                }
                used_data = called;
                called_result = Some(result);
                break 'used true;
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
                present,
            };
            // hitStepMoveHitLoop: a multi-hit move repeats the whole hit, rolling each time.
            let beat_up_hits = used.beat_up.iter().take_while(|&&power| power > 0).count() as u8;
            // Skill Link's onModifyMove: the most hits, and no accuracy check for each.
            let skill_link = self.has_ability(side, user, Ability::SkillLink);
            let loaded_dice = self.item(side, user) == ItemEffect::LoadedDice;
            let mut target_hits = match effects.multihit {
                // Beat Up's onModifyMove: one hit per party member it counts.
                None if data.script == Script::BeatUp => beat_up_hits,
                None if used.parental_bond => 2,
                None => 1,
                // Battle Bond's onModifyMove (priority -1, after Skill Link's): Greninja-Ash's
                // Water Shuriken hits 3 times.
                Some(_)
                    if data.script == Script::WaterShuriken && self.ash_greninja(side, user) =>
                {
                    3
                }
                Some((_, high)) if skill_link => high,
                // Gen 5+: 2, 3, 4 or 5 hits, 35-35-15-15 out of 100.
                // Loaded Dice turns 2 or 3 into 4 or 5.
                // Gen 4: 2, 2, 2, 3, 3, 3, 4 or 5 (battle-actions.ts 868).
                Some((2, 5)) if self.rules.generation <= 4 => {
                    [2, 2, 2, 3, 3, 3, 4, 5][self.rng.sample(8)]
                }
                Some((2, 5)) => {
                    let hits = [2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 5, 5, 5]
                        [self.rng.sample(20)];
                    if hits < 4 && loaded_dice {
                        5 - self.rng.random(2) as u8
                    } else {
                        hits
                    }
                }
                Some((low, high)) if low == high => low,
                Some((low, high)) => {
                    self.rng.random_range(u32::from(low), u32::from(high) + 1) as u8
                }
            };
            // Loaded Dice: a 10-hit move hits 4 to 10 times.
            if target_hits == 10 && loaded_dice {
                target_hits -= self.rng.random(7) as u8;
            }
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
            // The loop ended at a later hit's accuracy roll (Triple Kick), after `targetsCopy`
            // was set back to every target: a Substitute's holder is in it again.
            let mut accuracy_break = false;
            let scrappy_at_use = self.scrappy(side, user);
            // Gen 3's spread move: whether its last target's tryMoveHit reached its Update (one
            // that missed did not).
            let mut gen3_last_update = true;
            for hit_number in 1..=target_hits {
                self.move_last_hit = hit_number == target_hits;
                // A multi-hit move stops once its user is asleep, unless it is usable asleep
                // (`sleepUsable`: Snore, or a move Sleep Talk called); in gen 4 even then.
                if hit_number > 1
                    && self.mon(side, user).status == Status::Sleep
                    && (!called_by_sleep_talk && data.script != Script::Snore
                        || self.rules.generation == 4)
                {
                    break;
                }
                if hit.iter().all(|&(s, p)| self.mon(s, p).hp == 0) {
                    break;
                }
                // Population Bomb checks accuracy again for every hit after the first (not with
                // Loaded Dice's onModifyMove).
                if effects.multiaccuracy
                    && !skill_link
                    && !loaded_dice
                    && hit_number > 1
                    && !self.multi_accuracy_check(side, user, data, physical, hit[0], sure_hit)
                {
                    accuracy_break = true;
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
                self.move_smart_target = smart && hit.len() > 1;
                self.move_total_damage = total;
                let HitResult {
                    kept: hit_kept,
                    dealt: hit_dealt,
                    total: hit_total,
                    shielded: hit_shielded,
                    blocked_by_sub,
                } = if gen3_spread {
                    // Each pending target in turn: its accuracy roll, then (if it is still a
                    // target) its hit, with the Update after the one before.
                    let mut merged = HitResult::default();
                    let mut update_due = false;
                    for &t in &gen3_pending {
                        if update_due {
                            self.update();
                            update_due = false;
                        }
                        if !self.accuracy_check(side, user, data, physical, t, sure_hit) {
                            continue;
                        }
                        // Magic Coat's onTryHit (gen 4's, inherited: the volatile goes first).
                        if gen3_coated.contains(&t) {
                            self.st_mut(t.0, t.1)
                                .volatiles
                                .one_turn
                                .remove(OneTurn::MAGIC_COAT);
                            let prankster = self.st(t.0, t.1).volatiles.magic_coat_prankster;
                            self.magic_bounce(action, data, t, prankster);
                            continue;
                        }
                        if !aimed.contains(&t)
                            || t != (side, user)
                                && self.ability_try_hit((side, user), data, move_type, t)
                        {
                            continue;
                        }
                        let r = self.spread_move_hit(used, &[t], hit_number);
                        // Its tryMoveHit's gotAttacked, for a target the move reached even if it
                        // then did nothing (a Teeter Dance on a confused Pokémon is Mirror Move's
                        // record).
                        if !immune_break {
                            self.record_attacked_by((side, user), data, t);
                        }
                        // (A status move's tryMoveHit returns before its Update.)
                        update_due = data.category != Category::Status
                            && (!r.kept.is_empty() || r.blocked_by_sub);
                        for (&k, (&d, &sh)) in r.kept.iter().zip(r.dealt.iter().zip(&r.shielded)) {
                            merged.kept.push(k);
                            merged.dealt.push(d);
                            merged.shielded.push(sh);
                        }
                        // `move.totalDamage` starts over in each tryMoveHit: the last
                        // target's (Shell Bell's heal).
                        merged.total = r.total;
                        merged.blocked_by_sub |= r.blocked_by_sub;
                    }
                    gen3_last_update = update_due;
                    merged
                } else {
                    self.spread_move_hit(used, aimed, hit_number)
                };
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
                // Gen 3's tryMoveHit runs Update after each hit of a multi-hit move only
                // (data/mods/gen3/scripts.ts).
                if self.rules.generation > 3
                    || effects.multihit.is_some()
                    || data.script == Script::BeatUp
                {
                    self.update(); // eachEvent('Update')
                }
                if self.mon(side, user).hp == 0 && hit.len() == 1 {
                    break;
                }
            }

            // A move whose first hit affected nothing returns from the hit loop at once.
            // Gen 3's tryMoveHit calls gotAttacked for a target its move reached even when the
            // move then did nothing (a failed Spider Web is Mirror Move's record).
            if self.rules.generation <= 3 && !gen3_spread && !immune_break {
                for &t in &hit {
                    self.record_attacked_by((side, user), data, t);
                }
            }
            // Gen 2's tryMoveHit: gotAttacked for a damaging move, with its (last hit's) damage.
            if self.rules.generation == 2 && data.category != Category::Status {
                let id = data.move_id.or_else(|| self.dex().move_id("struggle"));
                for &t in &hit {
                    let damage = kept
                        .iter()
                        .zip(&dealt)
                        .find(|(k, _)| **k == t)
                        .and_then(|(_, d)| *d)
                        .unwrap_or(0);
                    if t != (side, user)
                        && let Some(slot) = self.slot_of(t.0, t.1)
                    {
                        self.sides[t.0].slots[slot].gen2_attacked = (
                            pokemon_code(side, user),
                            id,
                            damage.min(u32::from(u16::MAX)) as u16,
                        );
                    }
                }
            }
            if !any_hit {
                break 'used true;
            }
            hit_any = true;

            // The hit loop processes faints straight away, checking for a winner only if the user
            // is down; the turn carries on either way.
            // (Gen 3's tryMoveHit leaves them to runMove's; since Showdown 437926906 gen 4's hit
            // loop leaves them to useMoveInner's.)
            let user_down = self.mon(side, user).hp == 0;
            if self.rules.generation >= 5 {
                self.faint_messages(user_down);
            }
            // Recoil after any damage; Struggle's (`struggleRecoil`, gen 4 on) also when its
            // last hit did 0 to a target it reached (Disguise; not a Substitute: Showdown
            // 4148c1187).
            let struggle_zero = data.id == "struggle"
                && self.rules.generation >= 4
                && kept.iter().zip(&dealt).any(|(_, &d)| d == Some(0));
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
            for (i, (&(s, p), &dealt)) in kept.iter().zip(&dealt).enumerate() {
                // Gen 4's gotAttacked record for Mirror Move: every target but the user, damaged
                // or not, newest first (see ActiveState::last_attacked_by), but in gen 4 one whose
                // Substitute took the last hit (spreadMoveHit leaves it out of `targetsCopy`,
                // unless a later accuracy roll ended the loop). Struggle (no move id here) is
                // recorded with none: it is on Mirror Move's list.
                // (Gen 3's moves record every target reached: a single-target move's above, a
                // spread move's in its hit loop.)
                if self.rules.generation == 4
                    && !immune_break
                    && (self.rules.generation != 4
                        || smart
                        || accuracy_break
                        || !shielded.get(i).copied().unwrap_or(false))
                {
                    self.record_attacked_by((side, user), data, (s, p));
                }
                // The base hit loop's gotAttacked (gens 5 on): every target the move still
                // affects, damaged or not.
                if self.rules.generation >= 5
                    && (s, p) != (side, user)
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

            // Gen 3's tryMoveHit returns before them for a move whose hit returned no damage
            // (`!damage && damage !== 0`: a status move's undefined, a Present that heals, or
            // Bide's start: a physical move with no power or damage).
            let gen3_no_damage = self.rules.generation <= 3
                && (data.category == Category::Status
                    || present == Some(0)
                    || data.script == Script::Bide);
            // (Gen 2's tryMoveHit has no Update after the hit: data/mods/gen2/scripts.ts.)
            if !gen3_no_damage && gen3_last_update && self.rules.generation != 2 {
                self.update(); // eachEvent('Update')
            }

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
                present_heal: present == Some(0),
                move_type,
            };
            if !gen3_no_damage {
                self.after_move_secondary(side, user, data, &last_hit_targets, damage);
            }
            // `move.hasSheerForce && pokemon.hasAbility('sheerforce')`: a user that lost Sheer
            // Force mid-move (to Mummy or Wandering Spirit) runs these after all.
            let sheer_force = self.sheer_force(side, user, data)
                && self.has_ability(side, user, Ability::SheerForce);
            // Then, unless Sheer Force applies (`suppressingSecondaries`, around
            // afterMoveSecondaryEvent too), each target this move took from above half its HP to
            // half or less (its HP right after its last damage, `hurtThisTurn`, plus the move's:
            // the total for one target, the last hit's for a spread move): EmergencyExit. The
            // champions mod's hit loop runs it under Sheer Force too (Showdown a7ce30c06).
            if !sheer_force || self.champions() {
                // With one target the move's total counts even for a status move (0: Belly
                // Drum's own HP cost then counts against the HP of the turn's last hit). A
                // smartTarget move at two targets has only its last hit's damage recorded (at
                // that target's index), so only that target is checked.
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
            }

            // useMoveInner: Clanging Scales' selfBoost after a hit. Sheer Force's onModifyMove
            // deletes Clangorous Soulblaze's (its empty secondary makes it apply).
            if let Some(boosts) = &effects.self_boost
                && !(sheer_force && data.id == "clangoroussoulblaze")
            {
                self.boost((side, user), boosts, (side, user));
            }
            // Gen 4's useMoveInner resolves the faints now, with no win check (Showdown
            // 437926906: its hit loop no longer does; gen 3's useMoveInner leaves them to
            // runMove's).
            if self.rules.generation == 4 {
                self.resolve_faints(false, false);
            }
            // The user's item as AfterMoveSecondarySelf gathers its handlers (one Magician steals
            // has none), and its HP for Emergency Exit after the event.
            let held = self.item(side, user);
            let hp_before_self = u32::from(self.mon(side, user).hp);
            // Order Up's own onAfterMoveSecondarySelf: a commanded Dondozo gets +1 Defense from a
            // Droopy Tatsugiri inside it, +1 Speed from a Stretchy one, else +1 Attack; the
            // champions mod's only while that Tatsugiri is active (Showdown 7aa073fb2).
            if data.script == Script::OrderUp
                && !sheer_force
                && let Some(source) = self.st(side, user).volatiles.commanded.checked_sub(1)
                && (!self.champions()
                    || self.slot_of(side, source).is_some()
                        && !self.mon(side, source).fainted()
                        && !self.mon(side, source).revived_in_place())
            {
                let dex = self.dex();
                let tatsugiri = dex.species(
                    self.mon(side, source)
                        .base_species(dex, self.sheet(side, source)),
                );
                if tatsugiri.base_species == "Tatsugiri" {
                    let mut boosts = [0; 7];
                    boosts[match tatsugiri.id.as_str() {
                        "tatsugiridroopy" => 1,
                        "tatsugiristretchy" => 4,
                        _ => 0,
                    }] = 1;
                    self.boost((side, user), &boosts, (side, user));
                }
            }
            // Relic Song's own onAfterMoveSecondarySelf (a singleEvent, before the runEvent's
            // handlers): a Meloetta that has not transformed switches between its Aria and
            // Pirouette formes until it leaves the field.
            if data.script == Script::RelicSong
                && !sheer_force
                && self.st(side, user).transform.species.is_none()
            {
                let dex = self.dex();
                let base = self
                    .mon(side, user)
                    .base_species(dex, self.sheet(side, user));
                if dex.species(base).base_species == "Meloetta" {
                    let pirouette =
                        dex.species(self.species_of(side, user)).id == "meloettapirouette";
                    let forme = if pirouette {
                        "meloetta"
                    } else {
                        "meloettapirouette"
                    };
                    let forme = dex
                        .species_id(forme)
                        .expect("Meloetta's formes are in the dex");
                    self.forme_change(side, user, forme);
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
            // Fell Stinger's onAfterMoveSecondarySelf: +3 Attack (gen 6's +2) if its target is
            // down. Sheer Force skips the AfterMoveSecondarySelf event (Life Orb's and Shell
            // Bell's too).
            if data.script == Script::FellStinger
                && !sheer_force
                && last_target.is_some_and(|(s, p)| self.mon(s, p).hp == 0)
            {
                let mut boosts = [0; 7];
                boosts[0] = if self.rules.generation <= 6 { 2 } else { 3 };
                self.boost((side, user), &boosts, (side, user));
            }
            // Throat Spray's onAfterMoveSecondarySelf: used up after a sound move.
            if !sheer_force && held == ItemEffect::ThroatSpray {
                self.throat_spray(side, user, data);
            }
            // Life Orb's onAfterMoveSecondarySelf: a tenth of the user's max HP, unless the move
            // (last) targeted the user or the user is being dragged out.
            // Gen 4's: its `lifeorb` volatile, from a damage calculation against a target with no
            // Substitute (data/mods/gen4/items.ts).
            if self.rules.generation <= 4 {
                if self.move_life_orb {
                    self.move_life_orb = false;
                    self.life_orb_volatile &= !(1 << (side * MAX_TEAM + usize::from(user)));
                    let max_hp = u32::from(self.base_max_hp(side, user));
                    self.deal_damage(side, user, (max_hp / 10).max(1));
                }
            } else if held == ItemEffect::LifeOrb
                && !sheer_force
                && data.category != Category::Status
                && !data.flags.has("futuremove")
                && last_target != Some((side, user))
                // Gen 6's skips a one-hit KO instead (data/mods/gen6/items.ts).
                && if self.rules.generation <= 6 {
                    data.effects.ohko.is_none()
                } else {
                    !self.mon(side, user).force_switch_flag()
                }
            {
                let max_hp = u32::from(self.base_max_hp(side, user));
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
            // Gen 2's frz onAfterMoveSecondarySelf: a defrosting move thaws its user.
            if self.rules.generation == 2
                && data.flags.has("defrost")
                && self.mon(side, user).status == Status::Freeze
            {
                self.clear_status(side, user);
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
        // Sky Drop's onMoveFail: on the drop's turn (`twoturnmove` at 1), the user lets go.
        if tried
            && !hit_any
            && data.script == Script::SkyDrop
            && self.slot_of(side, user).is_some()
            && self.st(side, user).volatiles.charging.two_turn() == 1
        {
            self.st_mut(side, user).volatiles.charging = Default::default();
        }
        // Gen 2's Thrash, Petal Dance and Outrage's onMoveFail: the user is locked in anyway.
        if tried
            && !hit_any
            && self.rules.generation == 2
            && data.script == Script::Gen2Only
            && data.effects.self_volatile.as_deref() == Some("lockedmove")
            && self.slot_of(side, user).is_some()
        {
            self.add_volatile_from((side, user), "lockedmove", (side, user), &data.id);
        }
        if tried && !hit_any {
            let max_hp = u32::from(self.mon(side, user).max_hp());
            let before = u32::from(self.mon(side, user).hp);
            let crash = matches!(data.script, Script::Crash | Script::SteelBeam);
            match data.script {
                // Gen 4's onMoveFail: half the damage the move would have done to its target
                // (getDamage, rolling as it does; its full max HP if immune), at least 1 and at
                // most half the target's max HP, dealt by the move (data/mods/gen4/moves.ts).
                // Gen 3's crashes only if the target is not immune to Fighting
                // (`target.runImmunity('Fighting')`, data/mods/gen3/moves.ts).
                // (useMoveInner's `target`: the last target after redirection, Follow Me's;
                // gen 3's too, `targets[0]` for a single-target move.)
                Script::Crash
                    if self.rules.generation <= 3
                        && fail_target.is_some_and(|t| {
                            !self.run_immunity(side, user, data, Some(Type::Fighting), t)
                        }) => {}
                // Gen 2's: an eighth of getDamage (rolling as it does) against the target
                // (data/mods/gen2/moves.ts).
                Script::Crash if self.rules.generation == 2 && fail_target.is_some() => {
                    let t = fail_target.expect("checked");
                    let move_type = self.move_type(side, user, data, false);
                    let used = MoveUse {
                        side,
                        user,
                        data,
                        move_type,
                        spread: false,
                        after_round: false,
                        physical: data.category == Category::Physical,
                        beat_up: [0; MAX_TEAM],
                        parental_bond: false,
                        present: None,
                    };
                    let damage = self.get_damage(used, t, 1);
                    let crash = (damage / 8).max(1);
                    self.deal_damage_from(side, user, crash, super::hp::DamageEffect::Move);
                }
                // (useMoveInner's `target`: the last target after redirection, Follow Me's.)
                Script::Crash if self.rules.generation <= 4 && fail_target.is_some() => {
                    let t = fail_target.expect("checked");
                    let move_type = self.move_type(side, user, data, false);
                    let target_max = u32::from(self.mon(t.0, t.1).max_hp());
                    let damage = if self.run_immunity(side, user, data, move_type, t) {
                        let used = MoveUse {
                            side,
                            user,
                            data,
                            move_type,
                            spread: false,
                            after_round: false,
                            physical: data.category == Category::Physical,
                            beat_up: [0; MAX_TEAM],
                            parental_bond: false,
                            present: None,
                        };
                        self.move_crash_damage = true;
                        let damage = self.get_damage(used, t, 1);
                        self.move_crash_damage = false;
                        match damage {
                            0 => target_max,
                            d => d,
                        }
                    } else {
                        target_max
                    };
                    // The move is the effect: Magic Guard does not stop it.
                    let crash = (damage / 2).max(1).min(target_max / 2);
                    self.deal_damage_from(side, user, crash, super::hp::DamageEffect::Move);
                }
                // The crash moves' `baseMaxhp`, before any Dynamax.
                Script::Crash => {
                    let base = u32::from(self.base_max_hp(side, user));
                    self.deal_damage(side, user, (base / 2).max(1));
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
        // Magic Coat's onStart: `pranksterBoosted` as the Magic Coat that started it was.
        if data.script == Script::MagicCoat && !failed && self.slot_of(side, user).is_some() {
            self.st_mut(side, user).volatiles.magic_coat_prankster = action.has(Action::PRANKSTER);
        }
        // useMove: the calling move takes the called move's result.
        let result = called_result.unwrap_or(if failed {
            MoveResult::Failure
        } else if neither {
            MoveResult::Null
        } else {
            MoveResult::Success
        });
        (used_data, result)
    }

    /// hitStepTryImmunity: the moves' own onTryImmunity (and the powder and Prankster
    /// immunities) drop targets from `hit`. Gen 4 runs it before the TryHit event
    /// (sim/battle-actions.ts swaps the steps), the other gens after it.
    /// gotAttacked's `attackedBy` entry for gens 3-4's Mirror Move (see
    /// ActiveState::last_attacked_by): every target but the user, newest first. Struggle (no
    /// move id here) is recorded with none in gen 4 (on Mirror Move's list); gen 3's list
    /// leaves it off, so its record is Struggle.
    fn record_attacked_by(
        &mut self,
        (side, user): (usize, u8),
        data: &MoveData,
        (s, p): (usize, u8),
    ) {
        if (s, p) == (side, user)
            || self.slot_of(s, p).is_none()
            || data.move_id.is_none() && data.id != "struggle"
        {
            return;
        }
        let code = pokemon_code(side, user);
        let list = &self.st(s, p).last_attacked_by;
        let at = list
            .iter()
            .position(|e| e.0 == code)
            .unwrap_or(list.len() - 1);
        let id = data.move_id.or_else(|| {
            self.dex()
                .move_id("struggle")
                .filter(|_| self.rules.generation <= 3)
        });
        let list = &mut self.st_mut(s, p).last_attacked_by;
        list.copy_within(0..at, 1);
        list[0] = (code, id);
    }

    fn try_immunity(
        &self,
        action: &Action,
        data: &MoveData,
        (side, user): (usize, u8),
        hit: &mut PerTarget<(usize, u8)>,
    ) {
        let chart = &self.dex().type_chart;
        // Worry Seed's onTryImmunity: not on a Pokémon with Insomnia or Truant (suppressed or
        // not).
        if data.id == "worryseed" {
            hit.retain(|&(s, p)| {
                !matches!(self.st(s, p).ability, Ability::Insomnia | Ability::Truant)
            });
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
        // Dream Eater's onTryImmunity: only a sleeping target, or one with Comatose. Gen 4's
        // (data/mods/gen4/moves.ts; gens 2-3 inherit it): not one behind a Substitute.
        if data.script == Script::DreamEater {
            let gen4 = self.rules.generation <= 4;
            hit.retain(|&(s, p)| {
                (self.mon(s, p).status == Status::Sleep
                    || self.has_ability(s, p, Ability::Comatose))
                    && !(gen4 && self.st(s, p).volatiles.substitute > 0)
            });
        }
        // Synchronoise's onTryImmunity: only a target sharing a type with the user, `???` aside
        // (Showdown 035c1a1f3: a typeless user hits nothing).
        if data.script == Script::Synchronoise {
            let own = self.types(side, user);
            hit.retain(|&(s, p)| {
                self.types(s, p)
                    .iter()
                    .any(|&t| t != Type::Unknown && own.contains(&t))
            });
        }
        // hitStepTryImmunity: Leech Seed's onTryImmunity spares Grass types; Octolock's, Mean
        // Look's, Block's and Spider Web's (runTrappingImmunity, Showdown fa76963dc) Ghost types
        // from gen 6.
        if data.script == Script::LeechSeed {
            hit.retain(|&(s, p)| !self.types(s, p).contains(&Type::Grass));
        }
        if matches!(data.script, Script::Octolock | Script::MeanLook) {
            hit.retain(|&(s, p)| !self.trapping_immune(s, p));
        }
        // Attract's and Captivate's onTryImmunity: only a target of the opposite gender.
        if matches!(data.script, Script::Attract | Script::Captivate) {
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
        // user that still has Prankster (gen 7 on).
        if action.has(Action::PRANKSTER)
            && self.rules.generation >= 7
            && self.has_ability(side, user, Ability::Prankster)
        {
            hit.retain(|&(s, p)| {
                s == side || !chart.immune_to_effect("prankster", &self.types(s, p))
            });
        }
    }

    /// futuremove's onEnd: Future Sight (or Doom Desire) hits the Pokémon now in its position
    /// (unless it has fainted or is the user) through `trySpreadMoveHit`, as a typed Psychic
    /// (Steel) move that Protect does not block (and, since Showdown 0ac140354, that leaves
    /// Protect and Endure in place: from gen 5 Endure holds against it); then the win check.
    pub(super) fn future_sight_hit(
        &mut self,
        target: (usize, u8),
        source: (usize, u8),
        doom_desire: bool,
    ) {
        // The hit infiltrates (`moveData.infiltrates`) if its user, still active, has
        // Infiltrator: past a Substitute and the screens.
        if self.has_ability(source.0, source.1, Ability::Infiltrator) {
            self.infiltrator = pokemon_code(source.0, source.1);
        }
        self.future_sight_hit_now(target, source, doom_desire);
        self.infiltrator = 0;
    }

    /// [`Battle::future_sight_hit`] once its infiltration is known.
    fn future_sight_hit_now(
        &mut self,
        target: (usize, u8),
        source: (usize, u8),
        doom_desire: bool,
    ) {
        if self.mon(target.0, target.1).fainted() || target == source {
            return;
        }
        let dex = self.dex();
        let id = if doom_desire {
            "doomdesire"
        } else {
            "futuresight"
        };
        let data = dex.move_data(dex.move_id(id).expect("the future moves are in the dex"));
        let (side, user) = source;
        // Gen 4's hit: a typeless move of the damage worked out when it was used
        // (`moveData.damage`).
        let gen4 = self.rules.generation <= 4;
        let fixed = self.slot_of(target.0, target.1).map_or(0, |slot| {
            self.sides[target.0].slot_conditions[slot].future_damage
        });
        // Its `moveData`: Psychic for Future Sight, Steel for Doom Desire; futuremove's onEnd
        // (gen 6 on) makes a Normalize user's hit Normal-type (ModifyType never runs for the
        // hit, so it gets no typeChangerBoosted).
        let move_type = if gen4 {
            None
        } else if self.rules.generation >= 6 && self.has_ability(side, user, Ability::Normalize) {
            Some(Type::Normal)
        } else {
            Some(data.move_type)
        };
        // trySpreadMoveHit (notActive): setActiveMove, with the user as `activePokemon` (a Mega
        // Sol user's Future Sight sees sun; nothing clears it before the next action) and the
        // target as `activeTarget`.
        self.active_pokemon = pokemon_code(side, user);
        self.move_external = false;
        self.active_target = pokemon_code(target.0, target.1);
        // hitStepInvulnerabilityEvent, the target's ability's TryHit (Telepathy stops an ally's
        // Future Sight), hitStepTypeImmunity (the hit does not ignore immunity, but the
        // target's onNegateImmunity handlers negate it: Ring Target's, and Miracle Eye's for a
        // Dark type, Foresight's for a Normalize user's hit on a Ghost type; no ModifyMove ran,
        // so no Scrappy), then hitStepAccuracy.
        if self.misses_invulnerable(side, user, data, target)
            || target != source && self.ability_try_hit(source, data, move_type, target)
            || move_type.is_some_and(|t| self.immune_after_negation(t, target))
            || !if self.rules.generation == 2 {
                // (Gen 2's future move hits through trySpreadMoveHit: gen 4's
                // hitStepAccuracy, not its own tryMoveHit.)
                self.active_target = pokemon_code(target.0, target.1);
                self.accuracy_check_gen4(side, user, data, false, target, false)
            } else {
                self.accuracy_check(side, user, data, false, target, false)
            }
        {
            self.future_sight_life_orb(source);
            self.check_win(None);
            return;
        }
        // Gen 4's Focus Sash's onTryHit (the TryHit event of trySpreadMoveHit): `focussash` at
        // full HP, for the delayed hit too.
        if self.rules.generation == 4
            && self.item(target.0, target.1) == ItemEffect::FocusSash
            && self.mon(target.0, target.1).hp == self.mon(target.0, target.1).max_hp()
        {
            self.sash_volatile |= 1 << (target.0 * MAX_TEAM + usize::from(target.1));
        }
        let used = MoveUse {
            side,
            user,
            data,
            move_type,
            spread: false,
            after_round: false,
            physical: false,
            beat_up: [0; MAX_TEAM],
            parental_bond: false,
            present: None,
        };
        if gen4 {
            self.move_fixed_damage = fixed;
        }
        let HitResult {
            kept,
            dealt,
            total,
            shielded,
            ..
        } = self.spread_move_hit(used, &[target], 1);
        self.move_fixed_damage = 0;
        // Gens 3's and 4's gotAttacked for the delayed hit (the base trySpreadMoveHit's
        // hitStepMoveHitLoop, `targetsCopy`: not a Substitute's): Mirror Move then finds Doom
        // Desire or Future Sight, on its list.
        if matches!(self.rules.generation, 3 | 4) {
            for (&t, &sub) in kept.iter().zip(shielded.iter()) {
                if !sub {
                    self.record_attacked_by(source, data, t);
                }
            }
        }
        // (The hit loop's faints: gen 5 on, Showdown 437926906.)
        if !kept.is_empty() {
            self.update();
            if self.rules.generation >= 5 {
                self.faint_messages(self.mon(side, user).hp == 0);
            }
        }
        // gotAttacked; the attack stops counting at the end of the turn, so only Rage Fist's
        // count lasts.
        if self.rules.generation >= 5
            && !kept.is_empty()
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
                present_heal: false,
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
                // (Gen 4's: an ally's too, data/mods/gen4/abilities.ts.)
                (s != side || self.rules.generation <= 4 && p != user)
                    && self.slot_of(s, p).is_some()
                    && (self.has_ability(s, p, Ability::Pressure)
                        || self.rules.generation <= 4
                            && self.mon(s, p).fainted()
                            && self.st(s, p).ability == Ability::Pressure)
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
        // Max Guard's (priority 3): it stops all but the moves it lets through (NOT_FAIL, falsy).
        if self.st(s, p).volatiles.one_turn.has(OneTurn::MAX_GUARD)
            && !MAX_GUARD_BYPASS.contains(&data.id.as_str())
        {
            return true;
        }
        if (s, p) != (side, user) {
            let stopped = self.ability_try_hit((side, user), data, move_type, (s, p));
            // Gen 4's Focus Sash's onTryHit (data/mods/gen4/items.ts), after the ability's:
            // `focussash` at full HP, from Perish Song's TryHit too (gen4doublescustomgame
            // 38100 battle 122).
            if !stopped
                && self.rules.generation == 4
                && self.item(s, p) == ItemEffect::FocusSash
                && self.mon(s, p).hp == self.mon(s, p).max_hp()
            {
                self.sash_volatile |= 1 << (s * MAX_TEAM + usize::from(p));
            }
            stopped
        } else {
            self.own_soundproof((side, user), data)
        }
    }

    /// Gen 7's Soundproof (data/mods/gen7/abilities.ts) has no `target !== source`: it stops
    /// its holder's own sound move where the move's TryHit reaches the holder (Perish Song).
    fn own_soundproof(&self, (side, user): (usize, u8), data: &MoveData) -> bool {
        self.rules.generation <= 7
            && self.breakable_ability(side, user) == Ability::Soundproof
            && data.flags.has("sound")
    }

    /// `afterMoveSecondaryEvent`: runEvent('AfterMoveSecondary') over the move's targets (each
    /// with whether its Substitute took the hit, which leaves it out) gathers each one's
    /// handlers, sorted together (equally fast ones tie and draw a shuffle): a frozen one's frz
    /// handler (a status's), which thaws targets of Scald and others; Eject Button's (priority
    /// 2) and Red Card's (an item's); Berserk's (an ability's: see [`Battle::berserk`]).
    /// Champions runs it even with Sheer Force; the base game skips it when the move has Sheer
    /// Force and its user still has the ability.
    pub(super) fn after_move_secondary(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        targets: &[((usize, u8), bool)],
        damage: AfterMoveDamage,
    ) {
        if !self.champions()
            && self.sheer_force(side, user, data)
            && self.has_ability(side, user, Ability::SheerForce)
        {
            return;
        }
        #[derive(Clone, Copy)]
        enum AfterSecondary {
            Thaw((usize, u8)),
            EjectButton((usize, u8)),
            RedCard((usize, u8)),
            Berry((usize, u8)),
            Berserk((usize, u8)),
            Pickpocket((usize, u8)),
            ColorChange((usize, u8)),
            FocusSash((usize, u8)),
        }
        // A target the hit knocked out keeps its status (and handlers) until faint
        // messages; cureStatus then does nothing at 0 HP.
        let mut handlers: Handlers<AfterSecondary> = Handlers::new();
        // (Gen 2's tryMoveHit runs it at the target even behind a Substitute.)
        let gen2 = self.rules.generation == 2;
        for &(t, _) in targets.iter().filter(|(_, sub)| gen2 || !*sub) {
            if self.mon(t.0, t.1).status == Status::Freeze {
                let thaw = AfterSecondary::Thaw(t);
                handlers.push(self.handler(t, 0, sub_order::STATUS, thaw));
            }
            if self.sash_volatile & 1 << (t.0 * MAX_TEAM + usize::from(t.1)) != 0 {
                let sash = AfterSecondary::FocusSash(t);
                handlers.push(self.handler(t, 0, sub_order::CONDITION, sash));
            }
            match self.st(t.0, t.1).ability {
                // (Gen 4's acts on the hit instead: `damaging_hit_ability`.)
                Ability::ColorChange if self.rules.generation >= 5 => {
                    let color = AfterSecondary::ColorChange(t);
                    handlers.push(self.handler(t, 0, sub_order::ABILITY, color));
                }
                Ability::Berserk | Ability::AngerShell => {
                    let berserk = AfterSecondary::Berserk(t);
                    handlers.push(self.handler(t, 0, sub_order::ABILITY, berserk));
                }
                Ability::Pickpocket => {
                    let pickpocket = AfterSecondary::Pickpocket(t);
                    handlers.push(self.handler(t, 0, sub_order::ABILITY, pickpocket));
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
                ItemEffect::Berry(Berry::Kee | Berry::Maranga) => {
                    let berry = AfterSecondary::Berry(t);
                    handlers.push(self.handler(t, 0, sub_order::ITEM, berry));
                }
                _ => {}
            }
        }
        self.sort_handlers(&mut handlers);
        // Whether an active Pokémon is flagged with switchFlag `true` (which a U-turn user's
        // flag, the move's id, is not): an Emergency Exit or Eject Pack already, or an Eject
        // Button gone off.
        let mut ejected = self.switch_flag_true_on_field();
        // The targets a handler stopped (false): their later handlers do not run.
        let mut stopped: Vec<(usize, u8)> = Vec::new();
        for &h in &handlers {
            let (AfterSecondary::Thaw(t)
            | AfterSecondary::EjectButton(t)
            | AfterSecondary::RedCard(t)
            | AfterSecondary::Berry(t)
            | AfterSecondary::Berserk(t)
            | AfterSecondary::Pickpocket(t)
            | AfterSecondary::ColorChange(t)
            | AfterSecondary::FocusSash(t)) = h.effect;
            if stopped.contains(&t) {
                continue;
            }
            match h.effect {
                AfterSecondary::Thaw((s, p)) if data.effects.thaws_target => {
                    self.clear_status(s, p);
                }
                // Gen 2's frz onAfterMoveSecondary: a move whose one secondary burns thaws it.
                AfterSecondary::Thaw((s, p))
                    if self.rules.generation == 2
                        && matches!(&data.effects.secondaries[..], [one]
                            if one.status.as_deref() == Some("brn")) =>
                {
                    self.clear_status(s, p);
                }
                AfterSecondary::Thaw(_) => {}
                AfterSecondary::EjectButton(t) if !ejected => {
                    ejected = self.eject_button(side, user, data, t);
                }
                AfterSecondary::EjectButton(_) => {}
                AfterSecondary::RedCard(t) => self.red_card(side, user, data, t),
                // Kee Berry's and Maranga Berry's: eaten after a physical (special) move, not
                // Present's heal.
                AfterSecondary::Berry((s, p)) => {
                    let wanted = if damage.physical {
                        Berry::Kee
                    } else {
                        Berry::Maranga
                    };
                    if self.item(s, p) == ItemEffect::Berry(wanted)
                        && data.category != Category::Status
                        && !damage.present_heal
                    {
                        self.eat_item(s, p, false);
                    }
                }
                AfterSecondary::Berserk(t) => self.berserk(t, (side, user), &damage),
                AfterSecondary::Pickpocket(t) => {
                    self.pickpocket(t, (side, user), data, damage.physical)
                }
                AfterSecondary::ColorChange(t) => {
                    if self.color_change(t, data, damage.move_type) {
                        stopped.push(t);
                    }
                }
                // Gen 4's `focussash`: the item goes if it saved its holder; the volatile ends.
                AfterSecondary::FocusSash(t) => {
                    let bit = 1 << (t.0 * MAX_TEAM + usize::from(t.1));
                    if self.sash_activated & bit != 0 {
                        self.use_item(t.0, t.1);
                    }
                    self.sash_volatile &= !bit;
                    self.sash_activated &= !bit;
                }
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

    /// Color Change's onAfterMoveSecondary: a damaging move of a type (not typeless Struggle)
    /// the holder (with HP) does not have makes that its only type (setType: not for Arceus,
    /// Silvally or a Terastallized Pokémon). The Curse glitch: a holder in the second position
    /// of a doubles side that will still use Curse now aims it at location -1 (its ally, which
    /// Curse's onModifyMove then makes a random foe). Returns whether it stopped the event (a
    /// failed setType returns false: the holder's later handlers, a Kee Berry's, do not run).
    fn color_change(&mut self, t: (usize, u8), data: &MoveData, move_type: Option<Type>) -> bool {
        if self.ability(t.0, t.1) != Ability::ColorChange || self.mon(t.0, t.1).hp == 0 {
            return false;
        }
        let Some(move_type) = move_type else {
            return false;
        };
        if data.category == Category::Status || self.types(t.0, t.1).contains(&move_type) {
            return false;
        }
        if !self.set_types(t.0, t.1, &[move_type]) {
            return true;
        }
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
        false
    }

    /// Berserk's and Anger Shell's onAfterMoveSecondary: Sitrus and Oran may be eaten again;
    /// then, after another Pokémon's move that did damage, if the holder (with HP) went from
    /// above half its max HP to at most half (by the move's total damage for a multi-hit move,
    /// Dragon Darts too for Anger Shell but not for Berserk, else by the damage gotAttacked
    /// recorded): Berserk +1 Special Attack; Anger Shell +1 Attack, Special Attack and Speed,
    /// -1 Defense and Special Defense.
    fn berserk(&mut self, t: (usize, u8), source: (usize, u8), damage: &AfterMoveDamage) {
        let ability = self.ability(t.0, t.1);
        if !matches!(ability, Ability::Berserk | Ability::AngerShell) {
            return;
        }
        let anger_shell = ability == Ability::AngerShell;
        self.st_mut(t.0, t.1).ability_state = 0;
        let mon = self.mon(t.0, t.1);
        if source == t || mon.hp == 0 || damage.total == 0 {
            return;
        }
        let dealt = if self.move_multihit && (anger_shell || !damage.smart) {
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
            let boosts = if anger_shell {
                [1, -1, 1, -1, 1, 0, 0]
            } else {
                [0, 0, 1, 0, 0, 0, 0]
            };
            self.boost(t, &boosts, t);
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
        let volatiles = &self.st(s, p).volatiles;
        if self.item(s, p) != ItemEffect::EjectButton
            || (s, p) == (side, user)
            || mon.hp == 0
            || volatiles.commanding
            || volatiles.commanded != 0
            || data.category == Category::Status
            || data.flags.has("futuremove")
            || self.bench(s).is_empty()
            || mon.force_switch_flag()
            // (Nor for a Pokémon already switching out: Pursuit's hit.)
            || self.called_back == pokemon_code(s, p)
            || self.sky_dropped(s, p)
        {
            return false;
        }
        self.mon_mut(s, p).set_switch_flag(true);
        self.use_item(s, p);
        // The base game also takes back the attacker's own switch (a U-turn into the button);
        // Champions does not.
        if !self.champions() {
            self.mon_mut(side, user).set_switch_flag(false);
        }
        true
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
        prankster: bool,
    ) {
        let user = (usize::from(action.side), action.pokemon);
        // A fresh copy of the move (`getActiveMove(move.id)`): a status move used as a Z-Move
        // comes back as itself.
        let data = match data.move_id {
            Some(id) if data.z_powered => self.dex().move_data(id),
            _ => data,
        };
        let mut bounced = Action {
            z: false,
            side: holder.0 as u8,
            pokemon: holder.1,
            move_slot: CALLED,
            target: self.loc_of(holder.0, user),
            move_id: data.move_id,
            ..*action
        };
        bounced.set(Action::BOUNCED, true);
        bounced.set(Action::PRANKSTER, prankster);
        bounced.set(Action::AFTER_ROUND, false);
        let (_, result) = self.use_move(&bounced, data, Some(user), false, false, None);
        self.set_move_result(holder.0, holder.1, result);
    }

    /// `Pokemon.runImmunity` of the move in use at `(s, p)` (hitStepTypeImmunity, Wonder Guard):
    /// whether its type can hit. A grounded Pokémon can be hit by Ground moves, whatever its
    /// types; Ring Target's onNegateImmunity negates the type immunities; Scrappy's and Mind's
    /// Eye's onModifyMove ignore the immunities to Normal and Fighting moves; Thousand Arrows
    /// ignores the Ground immunities.
    pub(super) fn run_immunity(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        move_type: Option<Type>,
        (s, p): (usize, u8),
    ) -> bool {
        let scrappy = self.scrappy(side, user);
        self.run_immunity_as(data, move_type, (s, p), scrappy)
    }

    /// Whether Scrappy's or Mind's Eye's onModifyMove gives the user's move `ignoreImmunity`
    /// for Normal and Fighting.
    pub(super) fn scrappy(&self, side: usize, user: u8) -> bool {
        matches!(
            self.ability(side, user),
            Ability::Scrappy | Ability::MindsEye
        )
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
        let negate = self.item(s, p) == ItemEffect::RingTarget;
        data.effects.ignore_immunity
            || move_type.is_some_and(|t| self.identified(t, (s, p)))
            // Thousand Arrows' `ignoreImmunity: {Ground: true}`.
            || data.script == Script::ThousandArrows && move_type == Some(Type::Ground)
            || scrappy && matches!(move_type, Some(Type::Normal | Type::Fighting))
            || move_type.is_none_or(|t| {
                if t == Type::Ground {
                    self.grounded_negated(s, p, negate)
                } else {
                    negate || !self.dex().type_chart.immune(t, &self.types(s, p))
                }
            })
    }

    /// Foresight's and Miracle Eye's onNegateImmunity: Normal and Fighting moves on a Ghost
    /// type, Psychic moves on a Dark type.
    fn identified(&self, move_type: Type, (s, p): (usize, u8)) -> bool {
        let volatiles = &self.st(s, p).volatiles;
        let types = self.types(s, p);
        volatiles.foresight
            && matches!(move_type, Type::Normal | Type::Fighting)
            && types.contains(&Type::Ghost)
            || volatiles.miracle_eye && move_type == Type::Psychic && types.contains(&Type::Dark)
    }

    /// A future move's delayed hit's runImmunity (its `moveData` does not ignore immunity, nor
    /// does a Steel or Psychic hit meet a Ground immunity): whether the target's types are
    /// immune once its onNegateImmunity handlers have run (Ring Target's, Foresight's and
    /// Miracle Eye's).
    fn immune_after_negation(&self, move_type: Type, (s, p): (usize, u8)) -> bool {
        self.item(s, p) != ItemEffect::RingTarget
            && !self.identified(move_type, (s, p))
            && self.dex().type_chart.immune(move_type, &self.types(s, p))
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
    /// - Wind Rider takes wind moves (+1 Attack), Well-Baked Body Fire moves (+2 Defense);
    ///   Wonder Guard stops damaging moves that are not super effective or cannot hit its type
    ///   (but Sky Drop as it lifts its target).
    pub(super) fn ability_try_hit(
        &mut self,
        (side, user): (usize, u8),
        data: &MoveData,
        move_type: Option<Type>,
        (s, p): (usize, u8),
    ) -> bool {
        let quarter = || (u32::from(self.base_max_hp(s, p)) / 4).max(1);
        let boost = |b: &mut Battle, stat: usize| {
            let mut boosts = [0; 7];
            boosts[stat] = 1;
            b.boost((s, p), &boosts, (s, p));
        };
        // Gen 3's Volt Absorb lets Thunder Wave through, and its Flash Fire a Will-O-Wisp at a
        // Fire-type, statused or Substitute holder (data/mods/gen3/abilities.ts). Gens 3 and
        // 4's Flash Fire takes nothing while its holder is frozen (data/mods/gen4 and gen3
        // abilities.ts; gen 4's too: found while porting gen 3).
        let generation = self.rules.generation;
        if generation <= 4
            && match (self.breakable_ability(s, p), move_type) {
                (Ability::VoltAbsorb, Some(Type::Electric)) => {
                    generation <= 3 && data.id == "thunderwave"
                }
                (Ability::FlashFire, Some(Type::Fire)) => {
                    generation <= 3
                        && data.id == "willowisp"
                        && (self.types(s, p).contains(&Type::Fire)
                            || self.mon(s, p).status != Status::None
                            || self.st(s, p).volatiles.substitute > 0)
                        || self.mon(s, p).status == Status::Freeze
                }
                _ => false,
            }
        {
            return false;
        }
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
            // (Gen 4's only redirect: data/mods/gen4/abilities.ts.)
            (Ability::LightningRod, Some(Type::Electric))
            | (Ability::StormDrain, Some(Type::Water))
                if self.rules.generation >= 5 =>
            {
                boost(self, 2);
                true
            }
            (Ability::SapSipper, Some(Type::Grass)) => {
                boost(self, 0);
                true
            }
            (Ability::FlashFire, Some(Type::Fire)) => {
                // addVolatile('flashfire'): nothing when already there (no onRestart);
                // otherwise Immunity, then TryAddVolatile (gens 3+).
                if self.rules.generation >= 3 && !self.st(s, p).volatiles.flash_fire {
                    self.immunity_event((s, p));
                    self.try_add_volatile_abilities((s, p), "flashfire");
                }
                self.st_mut(s, p).volatiles.flash_fire = true;
                true
            }
            (Ability::Bulletproof, _) => data.flags.has("bullet"),
            (Ability::Soundproof, _) => data.flags.has("sound"),
            (Ability::Overcoat, _) => {
                self.rules.generation >= 6
                    && data.flags.has("powder")
                    && !self
                        .dex()
                        .type_chart
                        .immune_to_effect("powder", &self.types(s, p))
            }
            (Ability::GoodAsGold, _) => data.category == Category::Status,
            (Ability::Telepathy, _) => s == side && data.category != Category::Status,
            // (Gen 5's: Captivate only.)
            (Ability::Oblivious, _) => {
                if self.rules.generation <= 5 {
                    data.id == "captivate"
                } else {
                    matches!(data.id.as_str(), "attract" | "captivate" | "taunt")
                }
            }
            // Wind Rider takes wind moves (+1 Attack, the holder as the source); Well-Baked Body
            // Fire moves (+2 Defense).
            (Ability::WindRider, _) if data.flags.has("wind") => {
                boost(self, 0);
                true
            }
            (Ability::WellBakedBody, Some(Type::Fire)) => {
                let mut boosts = [0; 7];
                boosts[1] = 2;
                self.boost((s, p), &boosts, (side, user));
                true
            }
            // Wonder Guard: a damaging move other than Struggle that is not super effective on the
            // holder (runEffectiveness), or that its type cannot hit (runImmunity), stops.
            // Sky Drop as it lifts its target (no `skydrop` on its user yet) gets past it.
            // Gen 4's lets Fire Fang and typeless moves through (data/mods/gen4/abilities.ts).
            (Ability::WonderGuard, _) => {
                data.category != Category::Status
                    && data.id != "struggle"
                    && !(self.rules.generation <= 4
                        && (data.id == "firefang" || move_type.is_none()))
                    && !(data.script == Script::SkyDrop && !self.sky_drop_holder(side, user))
                    && (self.run_effectiveness(data, move_type, (s, p)) <= 0
                        || !self.run_immunity(side, user, data, move_type, (s, p)))
            }
            _ => false,
        }
    }

    /// `runEvent('TryMove')` (after the move's own TryMove): Damp's onAnyTryMove from every
    /// active holder (Explosion, Self-Destruct, Mind Blown and Misty Explosion fail), Queenly
    /// Majesty's and Armor Tail's onFoeTryMove from the user's foes (a move with raised priority
    /// aimed at the holder or its ally fails; as do those aimed at the whole field, except Perish
    /// Song, Flower Shield and Rototiller, which they leave alone like moves on the foes' side), and
    /// the `metronome` volatile's (priority -2), and Primordial Sea's and Desolate Land's
    /// weathers' (priority 1: a damaging Fire or Water move stops with null; not under Cloud
    /// Nine). Handlers of suppressed abilities are gathered too, and equally fast holders tie.
    /// Returns `None` if the move goes on, else whether it failed (false) rather than stopped
    /// with null.
    pub(super) fn try_move_event(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
        priority: i8,
        struggle: bool,
    ) -> Option<bool> {
        #[derive(Clone, Copy)]
        enum TryMove {
            Damp(usize, u8),
            Dazzling(usize, u8),
            Metronome,
            Powder,
            Weather,
        }
        let mut handlers: Handlers<TryMove> = Handlers::new();
        if matches!(self.field.weather, Weather::HeavyRain | Weather::HarshSun) {
            handlers.push(Handler::unheld(
                1,
                sub_order::FIELD_CONDITION,
                TryMove::Weather,
            ));
        }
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
                    Ability::QueenlyMajesty | Ability::Dazzling | Ability::ArmorTail
                        if s != side =>
                    {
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
        if self.st(side, user).volatiles.one_turn.has(OneTurn::POWDER) {
            // Gen 6's onTryMovePriority is 1 (data/mods/gen6/moves.ts).
            let priority = if self.rules.generation <= 6 { 1 } else { -1 };
            handlers.push(self.handler(
                (side, user),
                priority,
                sub_order::CONDITION,
                TryMove::Powder,
            ));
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
                        return Some(true);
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
                            Ability::QueenlyMajesty | Ability::Dazzling | Ability::ArmorTail
                        )
                        && (target.0 == s || data.target == MoveTarget::All)
                        && priority > 0
                    {
                        return Some(true);
                    }
                }
                TryMove::Metronome => self.metronome_try_move(side, user, data, struggle),
                // powder's onTryMove: a Fire move fails, costing its user Math.round(maxhp / 4)
                // (at least 1; the condition's damage, which Magic Guard stops).
                TryMove::Powder => {
                    if self.move_type(side, user, data, struggle) == Some(Type::Fire) {
                        let max_hp = u32::from(self.mon(side, user).max_hp());
                        self.deal_damage(side, user, ((max_hp + 2) / 4).max(1));
                        return Some(true);
                    }
                }
                TryMove::Weather => {
                    let stopped = match self.weather() {
                        Weather::HeavyRain => Type::Fire,
                        Weather::HarshSun => Type::Water,
                        _ => continue,
                    };
                    if data.category != Category::Status
                        && self.move_type(side, user, data, struggle) == Some(stopped)
                    {
                        return Some(false);
                    }
                }
            }
        }
        None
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
        // (Gen 4's counts the moves that call others, and has no two-turn move rule.)
        let gen4 = self.rules.generation <= 4;
        if data.script.calls_move() && !gen4 {
            return;
        }
        let id = if struggle {
            LastMove::Struggle
        } else {
            data.move_id.map_or(LastMove::None, LastMove::Move)
        };
        let state = self.st_mut(side, user);
        let same = state.metronome.last() == id;
        state.metronome.count = if same && state.move_result_last_turn == MoveResult::Success {
            state.metronome.count.saturating_add(1)
        } else if state.volatiles.charging.two_turn() > 0 && !gen4 {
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
        // (Gen 5 on.)
        if self.rules.generation >= 5
            && self.item(side, user) == ItemEffect::LifeOrb
            && (self.rules.generation <= 6 || !self.mon(side, user).force_switch_flag())
        {
            let max_hp = u32::from(self.base_max_hp(side, user));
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
    /// Present healed (`move.heal`).
    pub present_heal: bool,
    /// The move's type as used (`None`: typeless, Struggle).
    pub move_type: Option<Type>,
}

/// Gen 3's special types (data/mods/gen3/scripts.ts init): a damaging move of one of these
/// types is special, any other physical.
pub(super) fn gen3_special_type(t: Type) -> bool {
    matches!(
        t,
        Type::Fire
            | Type::Water
            | Type::Grass
            | Type::Ice
            | Type::Electric
            | Type::Dark
            | Type::Psychic
            | Type::Dragon
    )
}

//! Move targets: redirection, random targets and `getMoveTargets`.

use super::*;

/// [`Battle::foe_redirector`]'s pick: the Pokémon that draws the move, and whether that ends
/// Dragon Darts' smartTarget.
type RedirectPick = ((usize, u8), bool);

impl Battle {
    /// `priorityEvent('RedirectTarget')`: a live foe using Follow Me or Rage Powder, or else a
    /// live Lightning Rod holder, draws a single-target move it is a valid target of (see
    /// [`Battle::foe_redirector`], which the caller has found: `redirector`).
    pub(super) fn redirect(
        &self,
        side: usize,
        user: u8,
        data: &MoveData,
        target: (usize, u8),
        redirector: Option<(usize, u8)>,
    ) -> (usize, u8) {
        if let Some(redirector) = redirector {
            return redirector;
        }
        // Counter's and Mirror Coat's own onRedirectTarget (priority -1, so only if no foe drew
        // the move): back at the position of the foe that hit the user. Gen 3's (data/mods/gen3/
        // moves.ts) does not check the move: any move of a Pokémon that chose Counter or Mirror
        // Coat this turn (an encored one) goes there.
        let volatiles = &self.st(side, user).volatiles;
        let any_move = self.rules.generation <= 3
            && (volatiles.one_turn.has(OneTurn::COUNTER)
                || volatiles.one_turn.has(OneTurn::MIRROR_COAT));
        if (any_move
            || data.script == Script::Counter && volatiles.one_turn.has(counter_volatile(data)))
            && volatiles.counter_slot != 0
        {
            let (s, position) = slot_from_code(volatiles.counter_slot);
            if let Some(p) = self.sides[s].active[position] {
                return (s, p);
            }
        }
        target
    }

    /// The Pokémon that draws the move, if any: a foe in the Spotlight (onFoeRedirectTarget,
    /// priority 2), then a foe's Follow Me or Rage Powder (priority 1), then any Pokémon's Lightning Rod (onAnyRedirectTarget,
    /// breakable) for an Electric move, or Storm Drain for a Water move but a Pledge (its type as
    /// used: ModifyType comes first). Within a
    /// priority, faster holders (cached speed) go first, then the holder whose ability state is
    /// older (`compareRedirectOrder`: its `abilityState.effectOrder`, see
    /// [`crate::battle::Side::ability_order`]). The sort draws nothing, and the first that applies
    /// takes the move (priorityEvent). Rage Powder does not draw users immune to powder.
    /// Also whether the redirect ends Dragon Darts' smartTarget (all but Spotlight's), and the
    /// foes' slots (a bit each) whose gen 3 Follow Me handler ran: those sorted before the
    /// first that applied, and that one (see SlotConditions::follow_me_ran).
    pub(super) fn foe_redirector(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
    ) -> (Option<RedirectPick>, u8) {
        #[derive(Clone, Copy, PartialEq)]
        enum Redirect {
            Volatile(OneTurn),
            /// Lightning Rod or Storm Drain.
            Ability,
        }
        // The move's type only matters to a Lightning Rod or Storm Drain holder: found once,
        // when the first is met (most fields have none).
        let mut move_type = None;
        // Priority, cached speed, effectOrder, holder.
        type Redirector = (i32, i16, u16, (usize, u8), Redirect);
        // Rarely more than one: on the stack.
        let mut redirectors: Spill<Redirector, 4> = Spill::new();
        for s in 0..2 {
            for slot in 0..self.active_per_side() {
                let p = self.active(s, slot);
                let mon = self.mon(s, p);
                if mon.hp == 0 || mon.fainted() {
                    continue;
                }
                // The slot's state is its Pokémon's (`st` would find the slot again).
                let state = &self.sides[s].slots[slot];
                let order = self.sides[s].ability_order[slot];
                // Gen 3's Follow Me: its slot condition's onFoeRedirectTarget (priority 1), held
                // by whoever is in the position.
                if s != side && self.sides[s].slot_conditions[slot].follow_me {
                    let redirect = Redirect::Volatile(OneTurn::FOLLOW_ME);
                    redirectors.push((1, state.speed, order, (s, p), redirect));
                }
                if s != side {
                    // Spotlight's onFoeRedirectTarget has priority 2.
                    for (kind, priority) in [
                        (OneTurn::SPOTLIGHT, 2),
                        (OneTurn::FOLLOW_ME, 1),
                        (OneTurn::RAGE_POWDER, 1),
                    ] {
                        if state.volatiles.one_turn.has(kind) {
                            let redirect = Redirect::Volatile(kind);
                            redirectors.push((priority, state.speed, order, (s, p), redirect));
                        }
                    }
                }
                // Neither draws a pledge (an Electrified one, for Lightning Rod).
                let draws = match state.ability {
                    _ if data.flags.has("pledgecombo") => None,
                    Ability::LightningRod => Some(Type::Electric),
                    Ability::StormDrain => Some(Type::Water),
                    _ => None,
                };
                // Gen 3's Lightning Rod (data/mods/gen3/abilities.ts) has only an
                // onFoeRedirectTarget, by the move's dex type (not Hidden Power's).
                let gen3_rod = self.rules.generation <= 3 && state.ability == Ability::LightningRod;
                if let Some(t) = draws
                    && (if gen3_rod {
                        s != side && data.move_type == t
                    } else {
                        *move_type.get_or_insert_with(|| {
                            self.move_type(side, user, data, data.id == "struggle")
                        }) == Some(t)
                    })
                    && self.breakable_ability(s, p) == state.ability
                {
                    redirectors.push((0, state.speed, order, (s, p), Redirect::Ability));
                }
            }
        }
        if redirectors.is_empty() {
            return (None, 0);
        }
        redirectors.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let user_slot = self.slot_of(side, user).expect("the user is active");
        let user_powder_typed = self
            .dex()
            .type_chart
            .immune_to_effect("powder", &self.types(side, user));
        let mut follow_me_ran = 0u8;
        for &(_, _, _, holder, redirect) in &redirectors {
            // Gen 3's Follow Me (a slot condition) runs its handler, which sets its state's
            // `target`, whether or not it applies; priorityEvent stops at the first that does
            // (gen3doublescustomgame 39600 battle 26).
            if self.rules.generation <= 3
                && redirect == Redirect::Volatile(OneTurn::FOLLOW_ME)
                && let Some(slot) = self.slot_of(holder.0, holder.1)
            {
                follow_me_ran |= 1 << slot;
            }
            // Lightning Rod and Storm Drain aim a random-foe or adjacent-foe move as a normal one.
            let aim = match (redirect, data.target) {
                (Redirect::Ability, MoveTarget::RandomNormal | MoveTarget::AdjacentFoe) => {
                    MoveTarget::Normal
                }
                (_, aim) => aim,
            };
            let valid = self.valid_target_loc(self.loc_of(side, holder), user_slot, aim);
            // Follow Me's and Rage Powder's: not while their holder is in a Sky Drop.
            let aloft = matches!(
                redirect,
                Redirect::Volatile(OneTurn::FOLLOW_ME | OneTurn::RAGE_POWDER)
            ) && self.sky_dropped(holder.0, holder.1);
            // Then Rage Powder's runStatusImmunity('powder'), before validTarget: Grass types,
            // then the Immunity event (whose sort can draw: Dig and Magnet Rise on the user),
            // where Overcoat and Safety Goggles say no.
            // (Gen 5's Rage Powder draws them all: data/mods/gen5/moves.ts.)
            let powder_immune = redirect == Redirect::Volatile(OneTurn::RAGE_POWDER)
                && self.rules.generation >= 6
                && !aloft
                && (user_powder_typed || {
                    self.immunity_event((side, user));
                    self.has_ability(side, user, Ability::Overcoat)
                        || self.item(side, user) == ItemEffect::SafetyGoggles
                });
            if valid && !powder_immune && !aloft {
                let redirect = Some((holder, redirect != Redirect::Volatile(OneTurn::SPOTLIGHT)));
                return (redirect, follow_me_ran);
            }
        }
        (None, follow_me_ran)
    }

    /// `getRandomTarget` for a move whose target `ModifyMove` changed to all foes: in singles the
    /// foe, otherwise `randomFoe`, which samples the live foes.
    pub(super) fn random_foe(&mut self, side: usize, pokemon: u8) {
        self.random_target(side, pokemon, MoveTarget::AllAdjacentFoes);
    }

    /// getTarget's `pokemon.hasAbility(['stalwart', 'propellertail'])`: the user's moves track
    /// their target (`tracksTarget`).
    pub(super) fn tracks_target(&self, side: usize, pokemon: u8) -> bool {
        matches!(
            self.ability(side, pokemon),
            Ability::Stalwart | Ability::PropellerTail
        )
    }

    /// A Tatsugiri commanding from inside its Dondozo, which the champions mod's getTarget,
    /// getRandomTarget, getMoveTargets and getSmartTargets pass over (Showdown fa76963dc and
    /// 7aa073fb2); the base mods' do not.
    pub(super) fn commanding_target(&self, side: usize, pokemon: u8) -> bool {
        self.champions() && self.st(side, pokemon).volatiles.commanding
    }

    /// Live Pokémon on a side, in slot order (Showdown's `side.allies()`: HP above 0).
    pub(super) fn live_actives(&self, side: usize) -> Actives {
        let mut list = Actives {
            items: [(side, 0); MAX_ACTIVE],
            len: 0,
        };
        for slot in 0..self.active_per_side() {
            let p = self.active(side, slot);
            if self.mon(side, p).hp > 0 {
                list.items[list.len] = (side, p);
                list.len += 1;
            }
        }
        list
    }

    /// `getRandomTarget`, as a location relative to the user.
    pub(super) fn random_target(
        &mut self,
        side: usize,
        pokemon: u8,
        target: MoveTarget,
    ) -> Option<(usize, u8)> {
        match target {
            MoveTarget::SelfTarget
            | MoveTarget::All
            | MoveTarget::AllySide
            | MoveTarget::AllyTeam
            | MoveTarget::AdjacentAllyOrSelf => Some((side, pokemon)),
            MoveTarget::AdjacentAlly => {
                if self.active_per_side() == 1 {
                    return None;
                }
                let allies: Vec<_> = self
                    .live_actives(side)
                    .into_iter()
                    .filter(|&(s, p)| {
                        p != pokemon
                            && !self.mon(s, p).fainted()
                            && !self.mon(side, pokemon).fainted()
                            && !self.commanding_target(s, p)
                    })
                    .collect();
                if allies.is_empty() {
                    None
                } else {
                    Some(allies[self.rng.sample(allies.len())])
                }
            }
            _ => {
                let foe = 1 - side;
                if self.active_per_side() == 1 {
                    return Some((foe, self.active(foe, 0)));
                }
                // The champions mod samples the foes but a commanding Tatsugiri, and takes the
                // first foe position if that leaves none (7aa073fb2).
                let foes: Small<(usize, u8), MAX_ACTIVE> = self
                    .live_actives(foe)
                    .into_iter()
                    .filter(|&(s, p)| !self.commanding_target(s, p))
                    .collect();
                if foes.is_empty() {
                    Some((foe, self.active(foe, 0)))
                } else {
                    Some(foes[self.rng.sample(foes.len())])
                }
            }
        }
    }

    /// `getLocOf`: like [`Battle::loc_of`], but for a Pokémon no longer active too, by its
    /// `position` (its place in the team list, `brought`), which is no valid location.
    pub(super) fn position_loc(&self, side: usize, target: (usize, u8)) -> i8 {
        let position = match self.slot_of(target.0, target.1) {
            Some(slot) => slot as i8,
            None => self.sides[target.0]
                .brought
                .iter()
                .position(|&p| p == target.1)
                .unwrap_or(MAX_TEAM) as i8,
        };
        if target.0 == side {
            -(position + 1)
        } else {
            position + 1
        }
    }

    pub(super) fn loc_of(&self, side: usize, target: (usize, u8)) -> i8 {
        let slot = self
            .slot_of(target.0, target.1)
            .expect("targets are active") as i8;
        if target.0 == side {
            -(slot + 1)
        } else {
            slot + 1
        }
    }

    /// useMoveInner's target for a called move: ModifyTarget's (Metal Burst's, the position of
    /// the last foe that hit the user), else `getRandomTarget`.
    pub(super) fn called_target(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
    ) -> Option<(usize, u8)> {
        if data.script == Script::MetalBurst
            && let Some(hit) = self.st(side, user).last_foe_hit()
        {
            let (s, position) = slot_from_code(hit.slot());
            if let Some(p) = self.sides[s].active[position] {
                return Some((s, p));
            }
        }
        self.random_target(side, user, data.target)
    }

    pub(super) fn random_target_loc(
        &mut self,
        side: usize,
        pokemon: u8,
        target: MoveTarget,
    ) -> Option<i8> {
        self.random_target(side, pokemon, target)
            .map(|t| self.loc_of(side, t))
    }

    /// `getTarget`.
    pub(super) fn get_target(
        &mut self,
        side: usize,
        pokemon: u8,
        data: &MoveData,
        loc: i8,
    ) -> Option<(usize, u8)> {
        // Dragon Darts takes whoever is at the location unless they fainted (or, in the champions
        // mod, are commanding), else a random foe.
        if data.script == Script::DragonDarts {
            return match self.at_loc(side, loc) {
                Some((s, p)) if !self.mon(s, p).fainted() && !self.commanding_target(s, p) => {
                    Some((s, p))
                }
                _ => self.random_target(side, pokemon, data.target),
            };
        }
        let slot = self.slot_of(side, pokemon).expect("the user is active");
        let self_loc = -(slot as i8 + 1);
        // A move aimed at the user's own position (Ally Switch can move the user there) fails,
        // except a future move, which is aimed at the user, and the attack of a two-turn move or
        // a Rollout under way, which goes on to draw a random target.
        let volatiles = &self.st(side, pokemon).volatiles;
        if matches!(
            data.target,
            MoveTarget::AdjacentAlly | MoveTarget::Any | MoveTarget::Normal
        ) && loc == self_loc
            && volatiles.charging.two_turn() == 0
            && volatiles.repeats.rollout() == 0
        {
            return data.flags.has("futuremove").then_some((side, pokemon));
        }
        if data.target != MoveTarget::RandomNormal
            && self.valid_target_loc(loc, slot, data.target)
            && let Some((s, p)) = self.at_loc(side, loc)
        {
            // A fainted ally stays the target (the move fails); a fainted foe is retargeted. The
            // champions mod treats a commanding Tatsugiri as fainted here (fa76963dc).
            let gone = self.mon(s, p).fainted() || self.commanding_target(s, p);
            if gone && s == side {
                // (`this.gen !== 5`: gen 5 keeps the fainted ally.)
                return Some(
                    if data.target == MoveTarget::AdjacentAllyOrSelf && self.rules.generation != 5 {
                        (side, pokemon)
                    } else {
                        (s, p)
                    },
                );
            }
            if !gone {
                return Some((s, p));
            }
        }
        self.random_target(side, pokemon, data.target)
    }

    /// `getMoveTargets`.
    /// `getMoveTargets`, for the move's target kind after `ModifyMove`.
    pub(super) fn move_targets(
        &mut self,
        side: usize,
        pokemon: u8,
        data: &MoveData,
        kind: MoveTarget,
        target: (usize, u8),
    ) -> PerTarget<(usize, u8)> {
        // The champions getMoveTargets (Showdown 7aa073fb2) leaves a commanding Tatsugiri out of
        // every list, and a move left aimed at one has no target.
        let open =
            |b: &Battle, (s, p): (usize, u8)| !b.mon(s, p).fainted() && !b.commanding_target(s, p);
        match kind {
            MoveTarget::AllAdjacent | MoveTarget::AllAdjacentFoes => {
                let mut targets = PerTarget::default();
                if kind == MoveTarget::AllAdjacent && !self.mon(side, pokemon).fainted() {
                    for t in self.live_actives(side) {
                        if t.1 != pokemon && open(self, t) {
                            targets.push(t);
                        }
                    }
                }
                for t in self.live_actives(1 - side) {
                    if !self.commanding_target(t.0, t.1) {
                        targets.push(t);
                    }
                }
                targets
            }
            MoveTarget::Allies => self
                .live_actives(side)
                .into_iter()
                .filter(|&(s, p)| !self.commanding_target(s, p))
                .collect(),
            _ => {
                let mut target = target;
                if !open(self, target) && target.0 != side {
                    match self.random_target(side, pokemon, data.target) {
                        Some(t) => target = t,
                        None => return PerTarget::default(),
                    }
                }
                // Snipe Shot, Sky Drop and (Stalwart's onModifyMove) unscripted moves of a
                // Stalwart user track their target (`tracksTarget`): nothing redirects them.
                let tracks = matches!(data.script, Script::SnipeShot | Script::SkyDrop)
                    || data.target != MoveTarget::Scripted && self.tracks_target(side, pokemon);
                let redirects = self.active_per_side() > 1 && !tracks;
                // Follow Me, Rage Powder, Lightning Rod and Storm Drain also end Dragon Darts'
                // smartTarget (Spotlight does not).
                let (redirector, follow_me_ran) = if redirects {
                    self.foe_redirector(side, pokemon, data)
                } else {
                    (None, 0)
                };
                // Gen 3's Follow Me handlers that ran (see foe_redirector).
                for slot in 0..self.active_per_side() {
                    if follow_me_ran & 1 << slot != 0 {
                        self.sides[1 - side].slot_conditions[slot].follow_me_ran = true;
                    }
                }
                let drawn = redirector.is_some_and(|(_, ends_smart)| ends_smart);
                let redirector = redirector.map(|(holder, _)| holder);
                if redirects {
                    target = self.redirect(side, pokemon, data, target, redirector);
                }
                // getSmartTargets: Dragon Darts also takes the target's ally, unless that is the
                // user, has no HP or (champions) is commanding; and takes only the ally if the
                // target has no HP or is commanding.
                let mut targets = PerTarget::from_slice(&[target], (0, 0));
                if data.script == Script::DragonDarts && !drawn {
                    let ally = (0..self.active_per_side())
                        .filter_map(|slot| self.sides[target.0].active[slot])
                        .find(|&p| p != target.1 && self.mon(target.0, p).hp > 0);
                    if let Some(ally) = ally
                        && (target.0, ally) != (side, pokemon)
                        && !self.commanding_target(target.0, ally)
                    {
                        if self.mon(target.0, target.1).hp == 0
                            || self.commanding_target(target.0, target.1)
                        {
                            targets = PerTarget::from_slice(&[(target.0, ally)], (0, 0));
                        } else {
                            targets.push((target.0, ally));
                        }
                    }
                }
                // A fainted (or, champions, commanding) target, an ally not retargeted, is no
                // target, except for a future move, which goes to its position.
                if !open(self, targets[0]) && !data.flags.has("futuremove") {
                    PerTarget::default()
                } else {
                    targets
                }
            }
        }
    }
}

/// A side's active Pokémon with HP (see [`Battle::live_actives`]), kept on the stack.
#[derive(Clone, Copy)]
pub(super) struct Actives {
    items: [(usize, u8); MAX_ACTIVE],
    len: usize,
}

impl std::ops::Deref for Actives {
    type Target = [(usize, u8)];
    fn deref(&self) -> &[(usize, u8)] {
        &self.items[..self.len]
    }
}

impl IntoIterator for Actives {
    type Item = (usize, u8);
    type IntoIter = std::iter::Take<std::array::IntoIter<(usize, u8), MAX_ACTIVE>>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter().take(self.len)
    }
}

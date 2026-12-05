//! Move targets: redirection, random targets and `getMoveTargets`.

use super::*;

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
        // the move): back at the position of the foe that hit the user.
        let volatiles = &self.st(side, user).volatiles;
        if data.script == Script::Counter
            && volatiles.one_turn.has(counter_volatile(data))
            && volatiles.counter_slot != 0
        {
            let (s, position) = slot_from_code(volatiles.counter_slot);
            if let Some(p) = self.sides[s].active[position] {
                return (s, p);
            }
        }
        target
    }

    /// The Pokémon that draws the move, if any: a foe's Follow Me or Rage Powder
    /// (onFoeRedirectTarget, priority 1), then any Pokémon's Lightning Rod or Storm Drain
    /// (onAnyRedirectTarget, breakable) for an Electric or a Water move (its type as used:
    /// ModifyType comes first). Within a
    /// priority, faster holders (cached speed) go first, then the holder whose ability state is
    /// older (`compareRedirectOrder`: its `abilityState.effectOrder`, see
    /// [`crate::battle::Side::ability_order`]). The sort draws nothing, and the first that applies
    /// takes the move (priorityEvent). Rage Powder does not draw users immune to powder.
    pub(super) fn foe_redirector(
        &mut self,
        side: usize,
        user: u8,
        data: &MoveData,
    ) -> Option<(usize, u8)> {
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
                if s != side {
                    for kind in [OneTurn::FOLLOW_ME, OneTurn::RAGE_POWDER] {
                        if state.volatiles.one_turn.has(kind) {
                            let redirect = Redirect::Volatile(kind);
                            redirectors.push((1, state.speed, order, (s, p), redirect));
                        }
                    }
                }
                let draws = match state.ability {
                    Ability::LightningRod => Some(Type::Electric),
                    Ability::StormDrain => Some(Type::Water),
                    _ => None,
                };
                if let Some(t) = draws
                    && *move_type.get_or_insert_with(|| {
                        self.move_type(side, user, data, data.id == "struggle")
                    }) == Some(t)
                    && self.breakable_ability(s, p) == state.ability
                {
                    redirectors.push((0, state.speed, order, (s, p), Redirect::Ability));
                }
            }
        }
        if redirectors.is_empty() {
            return None;
        }
        redirectors.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let user_slot = self.slot_of(side, user).expect("the user is active");
        let user_powder_typed = Dex::get()
            .type_chart
            .immune_to_effect("powder", &self.types(side, user));
        for &(_, _, _, holder, redirect) in &redirectors {
            // Lightning Rod and Storm Drain aim a random-foe or adjacent-foe move as a normal one.
            let aim = match (redirect, data.target) {
                (Redirect::Ability, MoveTarget::RandomNormal | MoveTarget::AdjacentFoe) => {
                    MoveTarget::Normal
                }
                (_, aim) => aim,
            };
            let valid = self.valid_target_loc(self.loc_of(side, holder), user_slot, aim);
            // runStatusImmunity('powder'): Grass types, and Overcoat's onImmunity.
            // Rage Powder's runStatusImmunity('powder'), before validTarget: Grass types, then
            // the Immunity event (whose sort can draw: Dig and Magnet Rise on the user), where
            // Overcoat says no.
            let powder_immune = redirect == Redirect::Volatile(OneTurn::RAGE_POWDER)
                && (user_powder_typed || {
                    self.immunity_event((side, user));
                    self.has_ability(side, user, Ability::Overcoat)
                });
            if valid && !powder_immune {
                return Some(holder);
            }
        }
        None
    }

    /// `getRandomTarget` for a move whose target `ModifyMove` changed to all foes: in singles the
    /// foe, otherwise `randomFoe`, which samples the live foes.
    pub(super) fn random_foe(&mut self, side: usize, pokemon: u8) {
        self.random_target(side, pokemon, MoveTarget::AllAdjacentFoes);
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

    /// Whether the Pokémon is a Tatsugiri commanding from inside its Dondozo, which the
    /// champions mod's getTarget, getRandomTarget, getMoveTargets and getSmartTargets never aim
    /// at (Showdown fa76963dc and 7aa073fb2).
    pub(super) fn commanding(&self, side: usize, pokemon: u8) -> bool {
        self.st(side, pokemon).volatiles.lingering.commanding()
    }

    /// `getRandomTarget` (the champions mod's), as a location relative to the user.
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
                            && !self.commanding(s, p)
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
                let foes = self.live_actives(foe);
                if foes.is_empty() {
                    return Some((foe, self.active(foe, 0)));
                }
                // The champions mod samples the foes but a commanding Tatsugiri, and takes the
                // first foe position if that leaves none (7aa073fb2: a commanding Tatsugiri
                // whose Dondozo just fainted, until the next Update ends `commanding`).
                let mut open = Actives {
                    items: [(foe, 0); MAX_ACTIVE],
                    len: 0,
                };
                for &(s, p) in foes.iter() {
                    if !self.commanding(s, p) {
                        open.items[open.len] = (s, p);
                        open.len += 1;
                    }
                }
                if open.is_empty() {
                    return Some((foe, self.active(foe, 0)));
                }
                Some(open[self.rng.sample(open.len())])
            }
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

    /// `getTarget` (the champions mod's, Showdown fa76963dc: a commanding Tatsugiri is never the
    /// target; a move aimed at a commanding foe goes at a random foe instead, one aimed at a
    /// commanding ally stays on it and misses). A tracking move's original target (Snipe Shot,
    /// a Stalwart user's) is found by the caller, [`Battle::run_move`].
    pub(super) fn get_target(
        &mut self,
        side: usize,
        pokemon: u8,
        data: &MoveData,
        loc: i8,
    ) -> Option<(usize, u8)> {
        // Dragon Darts takes whoever is at the location unless they fainted or are commanding,
        // else a random foe.
        if data.script == Script::DragonDarts {
            return match self.at_loc(side, loc) {
                Some((s, p)) if !self.mon(s, p).fainted() && !self.commanding(s, p) => Some((s, p)),
                _ => self.random_target(side, pokemon, data.target),
            };
        }
        let slot = self.slot_of(side, pokemon).expect("the user is active");
        let self_loc = -(slot as i8 + 1);
        // A move aimed at the user's own position (Ally Switch can move the user there) fails,
        // except a future move, which is aimed at the user, and the attack of a two-turn move,
        // which goes on to draw a random target.
        if matches!(
            data.target,
            MoveTarget::AdjacentAlly | MoveTarget::Any | MoveTarget::Normal
        ) && loc == self_loc
            && self.st(side, pokemon).volatiles.charging.two_turn() == 0
        {
            return data.flags.has("futuremove").then_some((side, pokemon));
        }
        if data.target != MoveTarget::RandomNormal
            && self.valid_target_loc(loc, slot, data.target)
            && let Some((s, p)) = self.at_loc(side, loc)
        {
            let gone = self.mon(s, p).fainted() || self.commanding(s, p);
            // A fainted (or commanding) ally stays the target (the move fails, or misses); a
            // fainted or commanding foe is retargeted.
            if gone && s == side {
                return Some(if data.target == MoveTarget::AdjacentAllyOrSelf {
                    (side, pokemon)
                } else {
                    (s, p)
                });
            }
            if !gone {
                return Some((s, p));
            }
        }
        self.random_target(side, pokemon, data.target)
    }

    /// `getMoveTargets` (the champions mod's, Showdown 7aa073fb2: a commanding Tatsugiri is
    /// never among the targets, so a spread move at its Dondozo alone has no spread penalty, and
    /// a move left aimed at one has no target), for the move's target kind after `ModifyMove`.
    pub(super) fn move_targets(
        &mut self,
        side: usize,
        pokemon: u8,
        data: &MoveData,
        kind: MoveTarget,
        target: (usize, u8),
    ) -> PerTarget<(usize, u8)> {
        let open = |b: &Battle, (s, p): (usize, u8)| !b.mon(s, p).fainted() && !b.commanding(s, p);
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
                    if !self.commanding(t.0, t.1) {
                        targets.push(t);
                    }
                }
                targets
            }
            MoveTarget::Allies => self
                .live_actives(side)
                .into_iter()
                .filter(|&(s, p)| !self.commanding(s, p))
                .collect(),
            _ => {
                let mut target = target;
                if !open(self, target) && target.0 != side {
                    match self.random_target(side, pokemon, data.target) {
                        Some(t) => target = t,
                        None => return PerTarget::default(),
                    }
                }
                // Snipe Shot and (Stalwart's onModifyMove) unscripted moves of a Stalwart user
                // track their target (`tracksTarget`): nothing redirects them.
                let tracks = data.script == Script::SnipeShot
                    || data.target != MoveTarget::Scripted
                        && self.has_ability(side, pokemon, Ability::Stalwart);
                let redirects = self.active_per_side() > 1 && !tracks;
                // Follow Me and Rage Powder also end Dragon Darts' smartTarget.
                let redirector = if redirects {
                    self.foe_redirector(side, pokemon, data)
                } else {
                    None
                };
                let drawn = redirector.is_some();
                if redirects {
                    target = self.redirect(side, pokemon, data, target, redirector);
                }
                // getSmartTargets: Dragon Darts also takes the target's ally, unless that is the
                // user, has no HP or is commanding (and takes only the ally if the target has no
                // HP or is commanding).
                let mut targets = PerTarget::from_slice(&[target], (0, 0));
                if data.script == Script::DragonDarts && !drawn {
                    let ally = (0..self.active_per_side())
                        .filter_map(|slot| self.sides[target.0].active[slot])
                        .find(|&p| p != target.1 && self.mon(target.0, p).hp > 0);
                    if let Some(ally) = ally
                        && (target.0, ally) != (side, pokemon)
                        && !self.commanding(target.0, ally)
                    {
                        if self.mon(target.0, target.1).hp == 0
                            || self.commanding(target.0, target.1)
                        {
                            targets = PerTarget::from_slice(&[(target.0, ally)], (0, 0));
                        } else {
                            targets.push((target.0, ally));
                        }
                    }
                }
                // A fainted or commanding target (an ally, not retargeted; a commanding foe
                // drawn when no other foe is left) is no target, except for a future move, which
                // goes to its position.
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

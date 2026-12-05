//! Gathered event handlers, sorted as Showdown's `runEvent` sorts them.
//!
//! `runEvent` gathers every handler for an event (the target's, its allies' and foes' `onAlly`/
//! `onFoe`/`onAny` ones, the source's, the side's, the field's), sorts them with `speedSort` and
//! `comparePriority`, then runs them in that order. `speedSort` shuffles each group of handlers
//! that compare equal, which draws from the PRNG even when the order changes nothing. So an event
//! here gathers the same handlers with the same keys, whether or not each will apply (a
//! suppressed ability's handler is still gathered, it just does nothing), sorts them with
//! [`Battle::sort_handlers`], and runs them in the sorted order.
//!
//! To add a handler to an event: push a [`Handler`] where that event gathers, with the handler's
//! priority (`on<Event>Priority`), its holder's cached speed and its sub-order (see
//! [`sub_order`]). Handlers on a side or the field have no holder: [`Handler::unheld`].

use super::*;

/// Showdown's `subOrder` by effect type (`resolvePriority`), for handlers without their own
/// `on<Event>SubOrder`. The full table: a major status 0 (not listed, so 0), a volatile condition
/// 2, a slot condition 3, a side condition 4, a field condition (weather, terrain, pseudo-weather)
/// 5, Poison Touch and Perish Body 6, other abilities 7, items 8, Stall 9. A terrain or
/// pseudo-weather sorts as a volatile (2) until one of its handlers has run (see
/// [`Battle::gravity_handler`]); only Gravity and Wonder Room track that so far. A terrain's own
/// handlers are 0 ([`sub_order::TERRAIN`]).
pub(super) mod sub_order {
    pub const STATUS: u8 = 0;
    /// A terrain's handler without a sub-order of its own: the effect type Terrain is not in
    /// resolvePriority's table, and only Conditions become field conditions there (Electric
    /// Terrain's onSetStatus does not tie with Sleep Clause Mod's, a rule's 5).
    pub const TERRAIN: u8 = 0;
    pub const CONDITION: u8 = 2;
    pub const SLOT_CONDITION: u8 = 3;
    pub const SIDE_CONDITION: u8 = 4;
    pub const FIELD_CONDITION: u8 = 5;
    pub const ABILITY: u8 = 7;
    pub const ITEM: u8 = 8;
}

/// One gathered handler: the keys `comparePriority` sorts by, and what it does.
#[derive(Debug, Clone, Copy)]
pub(super) struct Handler<E> {
    /// `on<Event>Order`, low first; [`NO_ORDER`] for none (only Residual handlers have one).
    pub order: u8,
    /// `on<Event>Priority`, high first.
    pub priority: i16,
    /// The holder's cached speed (`Pokemon.speed`, negative under Trick Room), high first; 0 for
    /// a side's or the field's handler.
    pub speed: i16,
    /// See [`sub_order`], low first.
    pub sub_order: u8,
    pub effect: E,
}

/// Gathered handlers: on the stack while there are few (most events gather a handful), on the
/// heap past that.
pub(super) type Handlers<E> = Spill<Handler<E>, 8>;

impl<E> Handler<E> {
    /// A handler held by a Pokémon whose cached speed is `speed`.
    pub fn new(priority: i16, speed: i16, sub_order: u8, effect: E) -> Self {
        Handler {
            order: NO_ORDER,
            priority,
            speed,
            sub_order,
            effect,
        }
    }

    /// A handler of a side or the field: Showdown leaves its speed unset, which compares as 0,
    /// so it sorts after positive speeds but before the negative ones of Trick Room.
    pub fn unheld(priority: i16, sub_order: u8, effect: E) -> Self {
        Handler {
            order: NO_ORDER,
            priority,
            speed: 0,
            sub_order,
            effect,
        }
    }
}

/// What a handler of a stat event (ModifyAtk, ModifyDef, ...) does.
#[derive(Debug, Clone, Copy)]
pub(super) enum StatModifier {
    /// Nothing (a suppressed ability, or a condition that does not hold).
    None,
    /// `chainModify`: joins the event's modifier, applied to the stat after the last handler.
    Chain(calc::Modifier),
    /// `return this.modify(stat, m)`: modifies the stat at once.
    Modify(calc::Modifier),
    /// A Ruin ability's handler (see `Battle::push_ruin_handlers`): chains 0.75 if its holder
    /// (a `pokemon_code`) is the one that has ruined `stat` for the move in use, or claims it.
    Ruin { holder: u8, stat: u8 },
}

impl StatModifier {
    pub fn chain_if(applies: bool, modifier: calc::Modifier) -> Self {
        if applies {
            StatModifier::Chain(modifier)
        } else {
            StatModifier::None
        }
    }

    pub fn modify_if(applies: bool, modifier: calc::Modifier) -> Self {
        if applies {
            StatModifier::Modify(modifier)
        } else {
            StatModifier::None
        }
    }
}

/// Showdown's `comparePriority` (without `effectOrder`, which only SwitchIn and RedirectTarget
/// use): order (low first), priority (high first), speed (high first), sub-order (low first).
/// Negative means `a` goes first.
fn compare<E>(a: &Handler<E>, b: &Handler<E>) -> i64 {
    let order = i64::from(a.order) - i64::from(b.order);
    if order != 0 {
        return order;
    }
    let priority = i64::from(b.priority) - i64::from(a.priority);
    if priority != 0 {
        return priority;
    }
    let speed = i64::from(b.speed) - i64::from(a.speed);
    if speed != 0 {
        return speed;
    }
    i64::from(a.sub_order) - i64::from(b.sub_order)
}

/// Showdown's `speedSort`: a selection sort that shuffles each group of equal items, which is
/// how the games break speed ties. Used for the action queue and for event handlers.
pub(super) fn speed_sort<T>(
    rng: &mut crate::rng::Rng,
    items: &mut [T],
    compare: impl Fn(&T, &T) -> i64,
) {
    // A list already strictly in order (each item goes before the next, so, the comparison
    // being lexicographic, before every later one) stays as it is with no draws: the selection
    // sort finds each item first, alone, in what remains.
    if items.windows(2).all(|w| compare(&w[0], &w[1]) < 0) {
        return;
    }
    // The indexes of the next group of equal items, on the stack (lists are short: a heap
    // fallback only for a longer one). As u16, so the buffer zeroed every call stays small.
    const INLINE: usize = 64;
    let mut inline = [0u16; INLINE];
    let mut heap = Vec::new();
    assert!(
        items.len() <= usize::from(u16::MAX),
        "a list speed_sort can index"
    );
    let next: &mut [u16] = if items.len() <= INLINE {
        &mut inline
    } else {
        heap.resize(items.len(), 0);
        &mut heap
    };
    let mut sorted = 0;
    while sorted + 1 < items.len() {
        next[0] = sorted as u16;
        let mut len = 1;
        for i in sorted + 1..items.len() {
            let delta = compare(&items[usize::from(next[0])], &items[i]);
            if delta < 0 {
                continue;
            }
            if delta > 0 {
                len = 0;
            }
            next[len] = i as u16;
            len += 1;
        }
        for (i, &index) in next[..len].iter().enumerate() {
            let index = usize::from(index);
            if index != sorted + i {
                items.swap(sorted + i, index);
            }
        }
        if len > 1 {
            rng.shuffle(items, sorted, sorted + len);
        }
        sorted += len;
    }
}

/// A pseudo-weather's sub-order: its effect state has no `target` until one of its handlers has
/// run, so until then `resolvePriority` sorts it as a volatile's.
pub(super) fn field_sub_order(ran: bool) -> u8 {
    if ran {
        sub_order::FIELD_CONDITION
    } else {
        sub_order::CONDITION
    }
}

impl Battle {
    /// Sorts gathered handlers as `runEvent` does, shuffling ties.
    pub(super) fn sort_handlers<E>(&mut self, handlers: &mut [Handler<E>]) {
        speed_sort(&mut self.rng, handlers, compare);
    }

    /// Runs a stat event's handlers on `value` in sorted order: a `Modify` handler changes the
    /// value at once, the `Chain` ones build one modifier that `runEvent` applies at the end.
    pub(super) fn run_stat_event(
        &mut self,
        mut value: u32,
        mut handlers: Handlers<StatModifier>,
    ) -> u32 {
        self.sort_handlers(&mut handlers);
        let mut modifier = calc::MOD_1;
        for &h in &handlers {
            match h.effect {
                StatModifier::None => {}
                StatModifier::Chain(next) => modifier = calc::chain_modify(modifier, next),
                StatModifier::Modify(m) => value = calc::modify(value, m),
                StatModifier::Ruin { holder, stat } => {
                    let stat = usize::from(stat);
                    let claim = self.move_ruined[stat];
                    // Tablets and Vessel keep their claim; Sword and Beads hand it on once the
                    // claimant has lost the ability.
                    let lost = claim != 0 && stat >= 2 && {
                        let (s, p) = pokemon_from_code(claim);
                        !self.has_ability(s, p, RUINS[stat])
                    };
                    if claim == 0 || lost {
                        self.move_ruined[stat] = holder;
                    }
                    if self.move_ruined[stat] == holder {
                        modifier = calc::chain_modify(modifier, calc::MOD_0_75);
                    }
                }
            }
        }
        if modifier != calc::MOD_1 {
            value = calc::modify(value, modifier);
        }
        value
    }

    /// A handler held by `holder`, with its cached speed.
    pub(super) fn handler<E>(
        &self,
        (side, pokemon): (usize, u8),
        priority: i16,
        sub_order: u8,
        effect: E,
    ) -> Handler<E> {
        Handler::new(priority, self.st(side, pokemon).speed, sub_order, effect)
    }

    /// Gravity's handler, sorted as a field condition's once one of its handlers has run (see
    /// [`crate::battle::Field::gravity_ran`]), as a volatile's before that.
    pub(super) fn gravity_handler<E>(&self, priority: i16, effect: E) -> Handler<E> {
        let ran = self.field.gravity_ran;
        Handler::unheld(priority, field_sub_order(ran), effect)
    }

    /// Wonder Room's handler (see [`Battle::gravity_handler`]).
    pub(super) fn wonder_room_handler<E>(&self, priority: i16, effect: E) -> Handler<E> {
        let ran = self.field.wonder_room_ran;
        Handler::unheld(priority, field_sub_order(ran), effect)
    }

    /// The shuffle `speedSort` draws for `n` handlers that tie, where the event's outcome does
    /// not depend on their order (they do the same thing, or at most one of them applies).
    pub(super) fn tie_draw(&mut self, n: usize) {
        if n > 1 {
            speed_sort(&mut self.rng, &mut vec![(); n], |_, _| 0);
        }
    }
}

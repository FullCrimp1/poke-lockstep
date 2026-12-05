//! Forgetting what cannot matter: the battle keeps records that only some moves,
//! items and abilities read (the hits a Pokémon took, the last move used, how last turn's move
//! went, which moves it has used, PP far from running out). Two positions that differ only in
//! those play the same, but compare unequal, so a solver that remembers the positions it has
//! solved never meets one twice. [`Battle::forget`] clears each record that nothing in the
//! battle can read.

use poke_lockstep_api::{Battle as _, Decision};

use super::*;
use crate::battle::{Ability, FoeHit, LastMove, MoveResult};
use crate::dex::{ItemEffect, Script};

/// Moves that read a Pokémon's last move, call another move, copy another Pokémon's moves or
/// cut PP: with one in the battle, the last moves, the move records and PP are all kept.
const READERS: [&str; 19] = [
    "assist",
    "copycat",
    "disable",
    "eeriespell",
    "encore",
    "grudge",
    "instruct",
    "mefirst",
    "metronome",
    "mimic",
    "mirrormove",
    "naturepower",
    "sketch",
    "sleeptalk",
    "snatch",
    "spite",
    "torment",
    "transform",
    "uproar",
];

impl Battle {
    /// At the start of a full turn, clears the records that cannot change how the next `turns`
    /// turns go (any number of them for all but PP), so that positions differing only in them
    /// are equal: the hits taken (Metal Burst and Comeuppance read them), the hits counted
    /// (Rage Fist), the last move and the battle's (Encore, Disable, Torment, Instruct,
    /// Copycat and the rest of `READERS`, a move that cannot be used twice running, a
    /// Pokémon under Torment, recharging or rampaging), how
    /// last turn's move went (Stomping Tantrum, Temper Flare, the Metronome item), the moves
    /// used since switching in (Last Resort), each where no Pokémon able to fight has what
    /// reads it; and PP that cannot run out inside `turns` turns, back to full. What the
    /// evaluation at the end of those turns reads must not include any of these. Elsewhere
    /// than a full turn's start, nothing.
    pub fn forget(&mut self, turns: u32) {
        if self.decision() != Decision::Turn {
            return;
        }
        let dex = self.dex();
        // Each Pokémon in the battle and whether it can fight; one that cannot counts for what
        // it knows only if another could revive it.
        let mut members: Vec<(usize, u8)> = Vec::new();
        for side in 0..2 {
            let of: Vec<u8> = self.sides[side].in_battle().collect();
            members.extend(of.into_iter().map(|p| (side, p)));
        }
        let revival = members.iter().any(|&(side, p)| {
            !self.mon(side, p).fainted()
                && self
                    .sheet(side, p)
                    .knows_move(self.dex(), "revivalblessing")
        });
        let fighters: Vec<(usize, u8)> = members
            .iter()
            .copied()
            .filter(|&(side, p)| revival || !self.mon(side, p).fainted())
            .collect();
        let knows =
            |battle: &Battle, (side, p): (usize, u8), wanted: &dyn Fn(&MoveData) -> bool| {
                let own = battle.sheet(side, p).moves;
                let now = if battle.slot_of(side, p).is_some() {
                    battle.moves_of(side, p)
                } else {
                    own
                };
                own.iter()
                    .chain(&now)
                    .flatten()
                    .any(|&m| wanted(dex.move_data(m)))
            };
        let reader = fighters
            .iter()
            .any(|&f| knows(self, f, &|data| READERS.contains(&data.id.as_str())));
        // An ability here or in a forme to come.
        let ability = |wanted: Ability| {
            fighters.iter().any(|&(side, p)| {
                let sheet = self.sheet(side, p);
                sheet.ability == wanted
                    || sheet.forme_ability(true) == wanted
                    || self
                        .slot_of(side, p)
                        .is_some_and(|slot| self.sides[side].slots[slot].ability == wanted)
            })
        };
        // Imposter copies another Pokémon's moves and the hits it has counted.
        let reader = reader || ability(Ability::Imposter);
        // Under Pressure a move can cost up to three PP a turn.
        let pressure = ability(Ability::Pressure);
        if !reader {
            self.last_move = LastMove::None;
        }
        for &(side, p) in &members {
            let fighter = (side, p);
            if !knows(self, fighter, &|data| data.script == Script::RageFist) && !reader {
                self.mon_mut(side, p).set_times_attacked(0);
            }
            if !reader {
                let per_turn = if pressure { 3 } else { 1 };
                let max_pp = self.sheet(side, p).max_pp;
                let mon = self.mon_mut(side, p);
                for (pp, max) in mon.pp.iter_mut().zip(max_pp) {
                    // Reaching 0 matters too (a Leppa Berry).
                    if u32::from(*pp) > turns.saturating_mul(per_turn) {
                        *pp = max;
                    }
                }
            }
            if self.slot_of(side, p).is_none() {
                continue;
            }
            let metal_burst = knows(self, fighter, &|data| data.script == Script::MetalBurst);
            let tantrum = knows(self, fighter, &|data| {
                data.script == Script::StompingTantrum
            }) || self.held_item(side, p) == ItemEffect::Metronome;
            let last_resort = knows(self, fighter, &|data| data.script == Script::LastResort);
            let twice = knows(self, fighter, &|data| data.flags.has("cantusetwice"));
            let state = self.st_mut(side, p);
            if !metal_burst && !reader {
                state.foe_hits = [FoeHit::EMPTY; 2];
            }
            if !tantrum && !reader {
                state.move_result_last_turn = MoveResult::None;
            }
            if !last_resort && !reader {
                state.moves_used = 0;
            }
            // Torment outlives the Pokémon that used it; a recharge turn and a rampage go on at
            // the last move's target.
            let bound = state.volatiles.locks.torment()
                || state.volatiles.must_recharge > 0
                || state.volatiles.locked_slot().is_some();
            if !twice && !reader && !bound {
                state.volatiles.locks.clear_last_move();
            }
        }
    }
}

//! Z-Moves (gen 7 on, and gen 9 National Dex): the Z-Crystals, the Z choice (once per side),
//! the Z-Move a move becomes, status moves' Z effects (`runZPower`), and Ultra Burst's choice.

use super::choices::SlotList;
use super::*;
use crate::dex::{ZCrystal, ZEffect};

impl Battle {
    /// The Pokémon's Z-Crystal (`getItem()`: held, suppressed or not).
    pub(super) fn z_crystal(&self, side: usize, pokemon: u8) -> Option<&'static ZCrystal> {
        let id = self.mon(side, pokemon).item()?;
        self.dex().item(id).z_crystal.as_ref()
    }

    /// canZMove's checks on the Pokémon: its side has used no Z-Move, it is not transformed into
    /// a Mega, Primal or Ultra forme, and it holds a Z-Crystal its species (`species.name`) may
    /// use (`itemUser`).
    fn z_ready(&self, side: usize, pokemon: u8) -> Option<&'static ZCrystal> {
        if self.sides[side].z_used {
            return None;
        }
        let species = self.dex().species(self.species_of(side, pokemon));
        if self.st(side, pokemon).transform.species.is_some()
            && (species.is_mega || species.primal_or_ultra)
        {
            return None;
        }
        let crystal = self.z_crystal(side, pokemon)?;
        match crystal {
            ZCrystal::Signature { users, .. } if !users.contains(&species.name) => None,
            _ => Some(crystal),
        }
    }

    /// The Z-Move the move in a slot can be chosen as (`canZMove`'s list, which getZMove at
    /// chooseMove agrees with): the slot has PP left (disabled or not) and the crystal makes a
    /// Z-Move of it. It is the dex's entry the choice aims with (a status move's is the move).
    fn slot_z_move(
        &self,
        side: usize,
        pokemon: u8,
        slot: u8,
        crystal: &ZCrystal,
    ) -> Option<&'static MoveData> {
        let id = self.moves_of(side, pokemon)[usize::from(slot)]?;
        if self.pp_of(side, pokemon, slot) == 0 {
            return None;
        }
        let dex = self.dex();
        Some(dex.move_data(dex.z_move_id(crystal, dex.move_data(id))?))
    }

    /// The Z-Move choices of an active Pokémon (`canZMove`): each move slot that has one, at its
    /// Z-Move's targets. None unless one of its moves can be chosen at all (`mustStruggle`).
    pub(super) fn z_options(&self, side: usize, slot: usize, pokemon: u8, out: &mut impl SlotList) {
        let Some(crystal) = self.z_ready(side, pokemon) else {
            return;
        };
        for index in 0..4u8 {
            let Some(z) = self.slot_z_move(side, pokemon, index, crystal) else {
                continue;
            };
            for loc in self.target_locs_of(side, slot, pokemon, z) {
                out.push_action(SlotAction::Move {
                    index,
                    target: loc,
                    gimmick: Gimmick::ZMove,
                });
            }
        }
    }

    /// `canUltraBurst`: a Necrozma that can become Necrozma-Ultra, while no Pokémon on its side
    /// has Ultra Burst.
    pub(super) fn can_ultra_burst(&self, side: usize, pokemon: u8) -> bool {
        self.sheet(side, pokemon).mega.is_some_and(|m| m.ultra) && !self.sides[side].ultra_used
    }

    /// The Z-Move data an action chosen as a Z-Move uses: getZMove's choice for the move in the
    /// slot (skipping the checks made when it was chosen), as the dex has it. getActionSpeed
    /// takes its priority, and runMove's getTarget its target type.
    pub(super) fn chosen_z_move(
        &self,
        side: usize,
        pokemon: u8,
        base: &MoveData,
    ) -> &'static MoveData {
        let dex = self.dex();
        let z = self
            .z_crystal(side, pokemon)
            .and_then(|crystal| dex.z_move_id(crystal, base));
        z.map_or_else(
            || dex.move_data(base.move_id.expect("a move from the dex")),
            |z| dex.move_data(z),
        )
    }

    /// `getActiveZMove`: `base` used as a Z-Move by the Pokémon (with its crystal), a damaging
    /// one as the Z-Move of `move_type`.
    pub(super) fn active_z_move(
        &self,
        side: usize,
        pokemon: u8,
        base: &'static MoveData,
        move_type: Type,
    ) -> &'static MoveData {
        self.dex()
            .z_move(self.z_crystal(side, pokemon), base, move_type)
            .unwrap_or(base)
    }

    /// useMoveInner: a damaging move called by a status move used as a Z-Move (`sourceEffect.isZ`:
    /// Z-Sleep Talk, Z-Copycat, Z-Metronome, Z-Nature Power) is used as a Z-Move too, of its own
    /// type.
    pub(super) fn called_as_z(
        &self,
        side: usize,
        user: u8,
        caller: &MoveData,
        called: &'static MoveData,
    ) -> &'static MoveData {
        if caller.is_z && called.category != Category::Status {
            self.active_z_move(side, user, called, called.move_type)
        } else {
            called
        }
    }

    /// runMove for a Z-Move, once its PP is spent: an Illusion ends (its End), `-zpower`, and the
    /// side's one Z-Move is used.
    pub(super) fn use_z_power(&mut self, side: usize, user: u8) {
        self.st_mut(side, user)
            .volatiles
            .assorted
            .set_illusion(false);
        self.sides[side].z_used = true;
    }

    /// `runZPower` for a status move used as a Z-Move, after it is announced and before it
    /// looks for its target: its `zMove` boosts for the user (Z-Power's, which Contrary and
    /// Simple leave as they are), or its effect.
    pub(super) fn run_z_power(&mut self, side: usize, user: u8, data: &MoveData) {
        if data.category != Category::Status {
            return;
        }
        let z = data.z_move;
        if let Some(boosts) = z.boosts {
            self.boost_by(
                (side, user),
                &boosts,
                Some((side, user)),
                BoostCause::ZPower,
            );
            return;
        }
        match z.effect {
            ZEffect::None => {}
            ZEffect::Heal => self.z_heal(side, user),
            // A slot condition: the next Pokémon to switch into the position heals to full.
            ZEffect::HealReplacement => {
                if let Some(slot) = self.slot_of(side, user) {
                    self.sides[side].slot_conditions[slot].heal_replacement = true;
                }
            }
            ZEffect::ClearNegativeBoost => {
                for stage in &mut self.st_mut(side, user).boosts {
                    *stage = (*stage).max(0);
                }
            }
            ZEffect::Redirect => {
                self.add_volatile((side, user), "followme", (side, user));
            }
            ZEffect::Crit2 => {
                self.add_volatile((side, user), "focusenergy", (side, user));
            }
            ZEffect::Curse => {
                if self.types(side, user).contains(&Type::Ghost) {
                    self.z_heal(side, user);
                } else {
                    let mut boosts = [0; 7];
                    boosts[0] = 1;
                    self.boost_by(
                        (side, user),
                        &boosts,
                        Some((side, user)),
                        BoostCause::ZPower,
                    );
                }
            }
        }
    }

    /// The Pokémon's `lastMove` is a Z-Move (`isZ`): used as one, or one of its own known as a
    /// move. Encore, Instruct, Mimic, Sketch, Spite and Eerie Spell fail on it.
    pub(super) fn last_move_is_z(&self, side: usize, pokemon: u8) -> bool {
        let locks = self.st(side, pokemon).volatiles.locks;
        locks.last_move_z()
            || locks
                .last_move()
                .filter(|&slot| slot < STRUGGLE)
                .and_then(|slot| self.moves_of(side, pokemon)[usize::from(slot)])
                .is_some_and(|id| self.dex().move_data(id).is_z)
    }

    /// The Pokémon's `lastMove` is a move none of its move slots holds by id, a damaging move's
    /// Z-Move or a Max Move from a move that is not one: Torment, Gigaton Hammer and Disable's
    /// onStart find no slot for it.
    pub(super) fn last_move_off_slots(&self, side: usize, pokemon: u8) -> bool {
        let locks = self.st(side, pokemon).volatiles.locks;
        let max = locks.last_move_max()
            && locks
                .last_move()
                .filter(|&slot| slot < STRUGGLE)
                .and_then(|slot| self.moves_of(side, pokemon)[usize::from(slot)])
                .is_some_and(|id| !self.dex().move_data(id).is_max);
        max || self.last_z_off_slots(side, pokemon)
    }

    /// The Pokémon's `lastMove` is a damaging move's Z-Move (Grudge finds no slot for it, where
    /// it takes a Max Move's base move). A status move's Z-Move keeps the move's id.
    pub(super) fn last_z_off_slots(&self, side: usize, pokemon: u8) -> bool {
        let locks = self.st(side, pokemon).volatiles.locks;
        locks.last_move_z()
            && locks
                .last_move()
                .filter(|&slot| slot < STRUGGLE)
                .and_then(|slot| self.moves_of(side, pokemon)[usize::from(slot)])
                .is_some_and(|id| self.dex().move_data(id).category != Category::Status)
    }

    /// `heal(maxhp)` from Z-Power: Heal Block's onTryHeal lets it through.
    fn z_heal(&mut self, side: usize, user: u8) {
        let max_hp = u32::from(self.mon(side, user).max_hp());
        self.heal_through(side, user, max_hp, true);
    }

    /// healreplacement's onSwitchIn: a Pokémon (not fainted) switching into the position heals
    /// to full (`pokemon.heal`, no TryHeal), and the condition goes.
    pub(super) fn heal_replacement(&mut self, side: usize, pokemon: u8) {
        let Some(slot) = self.slot_of(side, pokemon) else {
            return;
        };
        if !self.sides[side].slot_conditions[slot].heal_replacement
            || self.mon(side, pokemon).fainted()
        {
            return;
        }
        let mon = self.mon_mut(side, pokemon);
        if mon.hp > 0 {
            mon.hp = mon.max_hp();
        }
        self.sides[side].slot_conditions[slot].heal_replacement = false;
    }
}

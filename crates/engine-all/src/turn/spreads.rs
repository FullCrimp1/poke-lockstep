//! What a player cannot see of the opponent, replaced by a guess mid-battle: its stat spreads
//! and which of its team it brought until each appears.

use super::*;
use crate::battle::{MegaForme, TeamSheet};
use crate::dex::{MoveId, StatArray};
use poke_lockstep_api::SetupError;

impl Battle {
    /// This battle with `player`'s team given other natures and stat points (`spreads`, by
    /// team index, one per team member; stat points in HP, Atk, Def, SpA, SpD, Spe order).
    /// Stats are recomputed from them (the Mega forme's too); each Pokémon keeps its HP as a
    /// fraction of its max HP (rounded, and at least 1 while it has any), which is what the
    /// opponent sees. An active Pokémon's stats are replaced where they are still its sheet's
    /// (not where Transform or a stat-swapping move changed them), and its cached speed is
    /// refreshed. Everything else is unchanged.
    pub fn with_spreads(
        &self,
        player: Player,
        spreads: &[(&str, [u8; 6])],
    ) -> Result<Battle, SetupError> {
        let dex = self.dex();
        let side = player.index();
        let team_size = usize::from(self.sides[side].team_size);
        if spreads.len() != team_size {
            return Err(SetupError(format!(
                "{} spreads for a team of {team_size}",
                spreads.len()
            )));
        }
        let mut sheet = self.sheet.clone();
        for (i, &(nature, points)) in spreads.iter().enumerate() {
            let Some(nature) = dex.nature_id(nature) else {
                return Err(SetupError(format!("unknown nature {nature}")));
            };
            let old = sheet.sides[side][i];
            let spread = calc::Spread {
                evs: points,
                ..old.spread
            };
            let stats_of = |species| {
                calc::stored_stats(
                    self.rules.stat_formula(),
                    dex.species(species),
                    spread,
                    old.level,
                    dex.nature(nature),
                )
            };
            sheet.sides[side][i] = PokemonSheet {
                nature,
                stats: stats_of(old.species),
                spread,
                mega: old.mega.map(|forme| MegaForme {
                    stats: stats_of(forme.species),
                    ..forme
                }),
                ..old
            };
        }
        // Padding past the team, as a new battle has it: copies of the first.
        for i in team_size..MAX_TEAM {
            sheet.sides[side][i] = sheet.sides[side][0];
        }
        let mut battle = *self;
        battle.sheet = TeamSheet::intern(sheet);
        for i in 0..team_size {
            let mon = &mut battle.sides[side].team[i];
            let (old_max, new_max) = (
                u32::from(mon.max_hp()),
                u32::from(battle.sheet.sides[side][i].stats[stat::HP]),
            );
            if mon.hp > 0 {
                let hp = (u32::from(mon.hp) * new_max + old_max / 2) / old_max.max(1);
                mon.hp = hp.clamp(1, new_max) as u16;
            }
            mon.set_max_hp(new_max as u16);
        }
        for slot in 0..self.active_per_side() {
            let Some(p) = self.sides[side].active[slot] else {
                continue;
            };
            let (old, old_fresh) = (self.sides[side].slots[slot], self.fresh_state(side, p));
            if old.stats == old_fresh.stats {
                let fresh = battle.fresh_state(side, p);
                let state = &mut battle.sides[side].slots[slot];
                state.stats = fresh.stats;
                // Gen 1's modified stats likewise while no stage or drop has moved them since
                // the switch-in; later gens keep them equal to the stats (unused).
                if old.modified == old_fresh.modified {
                    state.modified = fresh.modified;
                }
            }
            if !battle.mon(side, p).fainted() {
                let speed = battle.speed_event(side, p) as i16;
                battle.st_mut(side, p).speed = speed;
            }
        }
        Ok(battle)
    }

    /// The battle as `player` can know it, determinised by a guess: the opponent's
    /// brought Pokémon not yet seen replaced by `back` ([`Battle::with_back`]), its spreads by
    /// `spreads` ([`Battle::with_spreads`]), and each of its HP by what the percentage
    /// Champions shows (`floor(100 * hp / max)`, at least 1) tells: the middle of the HP that
    /// percentage allows under the guessed spread. Two battles that differ only in what
    /// `player` cannot see give the same observation (the RNG aside, which a search reseeds).
    pub fn observed(
        &self,
        player: Player,
        spreads: &[(&str, [u8; 6])],
        back: &[u8],
    ) -> Result<Battle, SetupError> {
        let foe = player.opponent();
        let mut battle = self.with_back(foe, back)?.with_spreads(foe, spreads)?;
        let side = foe.index();
        for i in 0..usize::from(self.sides[side].team_size) {
            let truth = &self.sides[side].team[i];
            if truth.hp == 0 {
                continue;
            }
            let shown = (100 * u32::from(truth.hp) / u32::from(truth.max_hp())).max(1);
            let mon = &mut battle.sides[side].team[i];
            let max = u32::from(mon.max_hp());
            // The HP h with floor(100 h / max) == shown: from ceil(shown max / 100) up to
            // ceil((shown + 1) max / 100) - 1 (from 1 when shown is 1, which 0% also shows).
            let low = (shown * max).div_ceil(100).max(1);
            let high = ((shown + 1) * max)
                .div_ceil(100)
                .saturating_sub(1)
                .clamp(low, max);
            mon.hp = (if shown >= 100 { max } else { (low + high) / 2 }) as u16;
        }
        Ok(battle)
    }

    /// `player`'s team indices the opponent has not seen: never active (before team preview,
    /// the whole team).
    pub fn unseen(&self, player: Player) -> Vec<u8> {
        let side = &self.sides[player.index()];
        (0..side.team_size)
            .filter(|&i| side.seen & (1 << i) == 0)
            .collect()
    }

    /// `player`'s brought Pokémon not yet seen, in brought order.
    pub fn hidden_brought(&self, player: Player) -> Vec<u8> {
        let side = &self.sides[player.index()];
        side.brought[..usize::from(side.brought_count)]
            .iter()
            .copied()
            .filter(|&i| side.seen & (1 << i) == 0)
            .collect()
    }

    /// This battle with `player`'s brought Pokémon not yet seen ([`Battle::hidden_brought`])
    /// replaced, in order, by `back` (distinct unseen team indices): what an opponent who
    /// guesses the back Pokémon searches. An unseen Pokémon has never been active,
    /// so its state is still as set up and it can stand in for another.
    pub fn with_back(&self, player: Player, back: &[u8]) -> Result<Battle, SetupError> {
        let hidden = self.hidden_brought(player);
        let unseen = self.unseen(player);
        if back.len() != hidden.len()
            || back.iter().any(|b| !unseen.contains(b))
            || (1..back.len()).any(|i| back[..i].contains(&back[i]))
        {
            return Err(SetupError(format!(
                "{back:?} cannot stand in for {hidden:?} (unseen {unseen:?})"
            )));
        }
        let mut battle = *self;
        let side = &mut battle.sides[player.index()];
        let count = usize::from(side.brought_count);
        // Every position first: a guess may be another hidden Pokémon's index.
        let at: Vec<usize> = hidden
            .iter()
            .map(|old| {
                side.brought[..count]
                    .iter()
                    .position(|p| p == old)
                    .expect("a hidden Pokémon is brought")
            })
            .collect();
        for (&at, &new) in at.iter().zip(back) {
            side.brought[at] = new;
        }
        Ok(battle)
    }

    /// `player`'s spreads as they are, for [`Battle::with_spreads`].
    pub fn spreads(&self, player: Player) -> Vec<(&'static str, [u8; 6])> {
        let side = player.index();
        (0..usize::from(self.sides[side].team_size))
            .map(|i| {
                let sheet = &self.sheet.sides[side][i];
                (
                    self.dex().nature(sheet.nature).name.as_str(),
                    sheet.spread.evs,
                )
            })
            .collect()
    }

    /// `player`'s team's species names as set up (the base species, not a Mega forme), by
    /// team index.
    pub fn species_names(&self, player: Player) -> Vec<&'static str> {
        let side = player.index();
        (0..usize::from(self.sides[side].team_size))
            .map(|i| {
                self.dex()
                    .species(self.sheet.sides[side][i].species)
                    .name
                    .as_str()
            })
            .collect()
    }

    /// A plain guess at `player`'s spreads, for [`Battle::with_spreads`], when no
    /// usage spread is known: [`plain_spread`] for each team member, its nature unknown.
    pub fn default_spreads(&self, player: Player) -> Vec<(&'static str, [u8; 6])> {
        let side = player.index();
        let dex = self.dex();
        (0..usize::from(self.sides[side].team_size))
            .map(|i| {
                let sheet = &self.sheet.sides[side][i];
                let base = dex
                    .species(sheet.mega.map_or(sheet.species, |m| m.species))
                    .base_stats;
                let moves: Vec<MoveId> = sheet.moves.iter().flatten().copied().collect();
                plain_spread(&base, &moves, None)
            })
            .collect()
    }
}

/// A plain guess at a set's spread from its base stats (its Mega forme's, if it holds the
/// stone) and moves, fitted on 390 tournament sets with known spreads. A
/// Pokémon whose base Speed is 80 or more puts 32 stat points in its attacking stat and 32 in
/// Speed (2 in HP), with a +Speed nature from base 105; a slower one puts 32 in HP and, with two
/// or more attacking moves, 32 in its attacking stat (2 in Defense), else 17 in each defence,
/// with a neutral nature. The attacking stat is the one most of its damaging moves use (ties by
/// the higher base stat). With `speed_effect`, the nature's known effect on Speed (an open
/// team sheet shows the nature), it decides the branch instead: +1 fast, -1 slow, 0 by base
/// Speed; the nature returned is then the guess's, for a caller that keeps its own.
pub fn plain_spread(
    base: &StatArray,
    moves: &[MoveId],
    speed_effect: Option<i8>,
) -> (&'static str, [u8; 6]) {
    let dex = Dex::champions();
    let (mut physical, mut special) = (0, 0);
    for &id in moves {
        match dex.move_data(id).category {
            Category::Physical => physical += 1,
            Category::Special => special += 1,
            Category::Status => {}
        }
    }
    let attack = if physical != special {
        physical > special
    } else {
        base[stat::ATK] >= base[stat::SPA]
    };
    let offence = if attack { stat::ATK } else { stat::SPA };
    let fast = match speed_effect {
        Some(e) if e != 0 => e > 0,
        _ => base[stat::SPE] >= 80,
    };
    let mut points = [0u8; 6];
    if fast {
        points[stat::HP] = 2;
        points[offence] = 32;
        points[stat::SPE] = 32;
        let nature = match (base[stat::SPE] >= 105, attack) {
            (true, true) => "Jolly",
            (true, false) => "Timid",
            (false, _) => "Serious",
        };
        return (nature, points);
    }
    points[stat::HP] = 32;
    if physical + special >= 2 {
        points[offence] = 32;
        points[stat::DEF] = 2;
    } else {
        points[stat::DEF] = 17;
        points[stat::SPD] = 17;
    }
    ("Serious", points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::battle::Pokemon;
    use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, Choice, PokemonSet};

    fn setup(teams: [Vec<PokemonSet>; 2]) -> BattleSetup {
        BattleSetup {
            format: "gen9championsvgc2026regmc".into(),
            chance: ChanceMode::Seeded { seed: 5 },
            teams,
        }
    }

    fn team(spe: u8, nature: &str) -> Vec<PokemonSet> {
        crate::teams::read_team(&format!(
            "Garchomp\nAbility: Rough Skin\nEVs: 2 HP / 32 Atk / {spe} Spe\n{nature} Nature\n\
             - Earthquake\n- Protect\n\n\
             Incineroar\nAbility: Intimidate\nEVs: 32 HP / 2 Def / 32 SpD\nCareful Nature\n\
             - Fake Out\n- Flare Blitz"
        ))
        .unwrap()
    }

    fn spread(set: &PokemonSet) -> (&str, [u8; 6]) {
        (set.nature.as_str(), set.stat_points.to_array())
    }

    #[test]
    fn the_back_two_are_unseen_until_they_come_in() {
        let six = crate::teams::read_team(
            "Garchomp\n- Earthquake\n- Protect\n\nIncineroar\n- Fake Out\n- Flare Blitz\n\n\
             Sinistcha\n- Matcha Gotcha\n\nGardevoir\n- Moonblast\n\n\
             Kingambit\n- Kowtow Cleave\n\nDragonite\n- Extreme Speed",
        )
        .unwrap();
        let mut battle = Battle::new(&setup([six.clone(), six])).unwrap();
        assert_eq!(battle.unseen(Player::P2), vec![0, 1, 2, 3, 4, 5]);
        let preview = Choice::team(&[0, 1, 2, 3]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        assert_eq!(battle.unseen(Player::P2), vec![2, 3, 4, 5]);
        assert_eq!(battle.hidden_brought(Player::P2), vec![2, 3]);
        // The same back two change nothing; others stand in for them.
        assert!(battle.with_back(Player::P2, &[2, 3]).unwrap() == battle);
        let guessed = battle.with_back(Player::P2, &[5, 2]).unwrap();
        assert_eq!(guessed.sides[1].brought[..4], [0, 1, 5, 2]);
        assert!(battle.with_back(Player::P2, &[0, 2]).is_err());
        assert!(battle.with_back(Player::P2, &[4, 4]).is_err());
        // A switch reveals one.
        let switch = Choice::Slots([
            poke_lockstep_api::SlotAction::Switch { team_index: 2 },
            poke_lockstep_api::SlotAction::plain_move(0, 1),
        ]);
        let stay = Choice::Slots([
            poke_lockstep_api::SlotAction::plain_move(1, 0),
            poke_lockstep_api::SlotAction::plain_move(0, 1),
        ]);
        battle.apply([Some(&stay), Some(&switch)]).unwrap();
        assert_eq!(battle.hidden_brought(Player::P2), vec![3]);
        assert_eq!(battle.unseen(Player::P2), vec![3, 4, 5]);
    }

    #[test]
    fn hidden_information_does_not_reach_the_observation() {
        // The same public battle with the opponent's spreads and back two different: equal
        // observations under the same guess.
        let six = |spe: u8, nature: &str| {
            crate::teams::read_team(&format!(
                "Garchomp\nEVs: 2 HP / 32 Atk / {spe} Spe\n{nature} Nature\n- Earthquake\n\
                 - Protect\n\nIncineroar\n- Fake Out\n- Flare Blitz\n\n\
                 Sinistcha\n- Matcha Gotcha\n\nGardevoir\n- Moonblast\n\n\
                 Kingambit\n- Kowtow Cleave\n\nDragonite\n- Extreme Speed"
            ))
            .unwrap()
        };
        let mine = six(32, "Jolly");
        let mut a = Battle::new(&setup([mine.clone(), six(0, "Brave")])).unwrap();
        let mut b = Battle::new(&setup([mine, six(32, "Jolly")])).unwrap();
        a.apply([
            Some(&Choice::team(&[0, 1, 2, 3])),
            Some(&Choice::team(&[0, 1, 2, 3])),
        ])
        .unwrap();
        b.apply([
            Some(&Choice::team(&[0, 1, 2, 3])),
            Some(&Choice::team(&[0, 1, 4, 5])),
        ])
        .unwrap();
        let guess = a.default_spreads(Player::P2);
        let mut seen_a = a.observed(Player::P1, &guess, &[5, 3]).unwrap();
        let seen_b = b.observed(Player::P1, &guess, &[5, 3]).unwrap();
        seen_a.rng = seen_b.rng;
        assert!(seen_a == seen_b);
        // And HP shows as Champions' percentage: 57.4% is any HP that floors to 57.
        let max = seen_a.sides[1].team[0].max_hp();
        a.sides[1].team[0].hp = (u32::from(a.sides[1].team[0].max_hp()) * 574 / 1000) as u16;
        let seen = a.observed(Player::P1, &guess, &[5, 3]).unwrap();
        assert_eq!(
            100 * u32::from(seen.sides[1].team[0].hp) / u32::from(max),
            57
        );
    }

    #[test]
    fn the_plain_guess_follows_base_speed_and_moves() {
        // The plain guess, one Pokémon per branch.
        let team = crate::teams::read_team(
            "Metagross @ Metagrossite\nAbility: Clear Body\n- Iron Head\n- Zen Headbutt\n\n\
             Metagross\nAbility: Clear Body\n- Iron Head\n- Zen Headbutt\n- Protect\n\n\
             Farigiraf\nAbility: Armor Tail\n- Psychic\n- Trick Room\n- Helping Hand\n\n\
             Garchomp\nAbility: Rough Skin\n- Earthquake\n- Dragon Claw\n\n\
             Dragapult\nAbility: Clear Body\n- Draco Meteor\n- Shadow Ball\n- U-turn\n\n\
             Kingambit\nAbility: Defiant\n- Kowtow Cleave\n- Sucker Punch",
        )
        .unwrap();
        let battle = Battle::new(&setup([team.clone(), team])).unwrap();
        assert_eq!(
            battle.default_spreads(Player::P2),
            vec![
                // Mega Metagross (base Speed 110): fast, a +Speed nature.
                ("Jolly", [2, 32, 0, 0, 0, 32]),
                // Metagross (70): slow, two attacks.
                ("Serious", [32, 32, 2, 0, 0, 0]),
                // Farigiraf (60): slow, one attack.
                ("Serious", [32, 0, 17, 0, 17, 0]),
                // Garchomp (102): fast, neutral.
                ("Serious", [2, 32, 0, 0, 0, 32]),
                // Dragapult (142): two special moves to one physical.
                ("Timid", [2, 0, 0, 32, 0, 32]),
                // Kingambit (50): slow, two attacks.
                ("Serious", [32, 32, 2, 0, 0, 0]),
            ]
        );
    }

    #[test]
    fn the_same_spreads_change_nothing() {
        let (mine, theirs) = (team(32, "Jolly"), team(0, "Adamant"));
        let mut battle = Battle::new(&setup([mine.clone(), theirs.clone()])).unwrap();
        let preview = Choice::team(&[0, 1]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        let spreads: Vec<_> = theirs.iter().map(spread).collect();
        assert!(battle.with_spreads(Player::P2, &spreads).unwrap() == battle);
    }

    #[test]
    fn new_spreads_give_the_stats_a_new_battle_would() {
        let (mine, slow, fast) = (team(32, "Jolly"), team(0, "Adamant"), team(32, "Jolly"));
        let mut battle = Battle::new(&setup([mine.clone(), slow.clone()])).unwrap();
        let mut fresh = Battle::new(&setup([mine, fast.clone()])).unwrap();
        let preview = Choice::team(&[0, 1]);
        battle.apply([Some(&preview), Some(&preview)]).unwrap();
        fresh.apply([Some(&preview), Some(&preview)]).unwrap();
        let spreads: Vec<_> = fast.iter().map(spread).collect();
        let changed = battle.with_spreads(Player::P2, &spreads).unwrap();
        assert_eq!(changed.sheet, fresh.sheet);
        assert_eq!(changed.sides[1].slots, fresh.sides[1].slots);
        assert_eq!(changed.sides[1].team, fresh.sides[1].team);
        // After a turn of damage, HP keeps its fraction.
        let attack = Choice::Slots([
            poke_lockstep_api::SlotAction::plain_move(0, 0),
            poke_lockstep_api::SlotAction::plain_move(1, 1),
        ]);
        battle.apply([Some(&attack), Some(&attack)]).unwrap();
        let changed = battle.with_spreads(Player::P2, &spreads).unwrap();
        for i in 0..2 {
            let (old, new) = (&battle.sides[1].team[i], &changed.sides[1].team[i]);
            let fraction = |m: &Pokemon| f64::from(m.hp) / f64::from(m.max_hp());
            assert!(
                (fraction(old) - fraction(new)).abs() < 0.01,
                "{old:?} {new:?}"
            );
            assert_eq!(new.max_hp(), fresh.sides[1].team[i].max_hp());
        }
    }
}

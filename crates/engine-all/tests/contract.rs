//! The engine must obey every interface rule in `poke_lockstep_api::contract`.

mod common;

use common::{BSS, SplitMix64, VGC, random_setup};
use poke_lockstep::battle::Battle;
use poke_lockstep_api::ChanceMode;
use poke_lockstep_api::contract::{ContractConfig, check};

fn check_mode(format: &str, chance: impl Fn(u64) -> ChanceMode) {
    let config = ContractConfig {
        battles: 150,
        max_decisions: 2_000,
    };
    let result = check::<Battle>(
        |seed| random_setup(&mut SplitMix64(seed), format, chance(seed)),
        &config,
    );
    if let Err(violation) = result {
        panic!("{format}: {violation}");
    }
}

#[test]
fn doubles_obeys_the_contract_with_seeded_chance() {
    check_mode(VGC, |seed| ChanceMode::Seeded { seed });
}

#[test]
fn doubles_obeys_the_contract_with_forced_chance() {
    check_mode(VGC, |seed| {
        if seed % 2 == 0 {
            ChanceMode::Min
        } else {
            ChanceMode::Max
        }
    });
}

#[test]
fn singles_obeys_the_contract() {
    check_mode(BSS, |seed| ChanceMode::Seeded { seed });
}

/// `Battle::member_sheet` names every team member as its set does, by Showdown
/// id, and nobody past the team.
#[test]
fn member_sheets_name_the_sets() {
    use poke_lockstep::dex::to_id;
    use poke_lockstep::teams::{TeamSplit, sample_teams};
    use poke_lockstep_api::{Battle as _, BattleSetup, Player};
    let teams = sample_teams(TeamSplit::Dev);
    let mut megas = 0;
    for pair in teams.chunks(2).filter(|p| p.len() == 2) {
        let sets = [pair[0].sets.clone(), pair[1].sets.clone()];
        let battle = Battle::new(&BattleSetup {
            format: VGC.into(),
            chance: ChanceMode::Seeded { seed: 7 },
            teams: sets.clone(),
        })
        .expect("a sample pair starts");
        for player in Player::BOTH {
            let team = &sets[player.index()];
            for (i, set) in team.iter().enumerate() {
                let sheet = battle.member_sheet(player, i as u8).expect("a team member");
                assert_eq!(sheet.species, to_id(&set.species));
                assert_eq!(sheet.item, set.item.as_deref().map(to_id));
                assert_eq!(sheet.ability, to_id(&set.ability));
                for (slot, id) in sheet.moves.iter().enumerate() {
                    assert_eq!(id.clone(), set.moves.get(slot).map(|m| to_id(m)));
                }
                if let Some(mega) = &sheet.mega {
                    assert!(mega.contains("mega"), "{mega} of {}", sheet.species);
                    megas += 1;
                }
            }
            assert!(battle.member_sheet(player, team.len() as u8).is_none());
        }
    }
    assert!(megas > 0, "no team with a Mega Stone");
}

/// `Battle::eval_state` agrees with the dump and the other accessors on what
/// they share, over random battles of sample teams.
#[test]
fn eval_state_agrees_with_the_dump() {
    use common::sample_setup;
    use poke_lockstep_api::{Battle as _, Decision, Player};
    let (mut positions, mut seen_bench, mut screens, mut statuses) = (0, 0, 0, 0);
    for seed in 0..40u64 {
        let mut rng = SplitMix64(seed + 9000);
        let setup = sample_setup(&mut rng, ChanceMode::Seeded { seed });
        let mut battle = Battle::new(&setup).expect("a sample pair starts");
        let mut legal = Vec::new();
        for _ in 0..200 {
            if matches!(battle.decision(), Decision::Ended { .. }) {
                break;
            }
            let picks = Player::BOTH.map(|p| {
                legal.clear();
                battle.legal_choices(p, &mut legal);
                (!legal.is_empty()).then(|| legal[rng.below(legal.len())])
            });
            battle
                .apply([picks[0].as_ref(), picks[1].as_ref()])
                .expect("a legal pair");
            let state = battle.eval_state().expect("the engine's state");
            let dump = battle.dump();
            let field = battle.field_summary();
            for player in Player::BOTH {
                let side = player.index();
                let actives = battle.active_members(player);
                let speeds = battle.active_speeds(player);
                for (index, pokemon) in &dump.sides[side].pokemon {
                    let member = state.members[side][usize::from(*index)];
                    assert_eq!(
                        member.is_some(),
                        pokemon.hp > 0,
                        "seed {seed}: who is alive"
                    );
                    let Some(m) = member else { continue };
                    assert_eq!((m.hp, m.max_hp), (pokemon.hp, pokemon.max_hp));
                    assert_eq!(m.status != 0, pokemon.status.is_some());
                    assert_eq!(m.no_item, pokemon.item.is_none());
                    assert!(m.stats.iter().all(|&v| v > 0) && m.types != 0);
                    match m.slot {
                        Some(slot) => {
                            let slot = usize::from(slot);
                            assert_eq!(actives[slot].map(|a| a.index), Some(*index));
                            assert_eq!(speeds[slot], Some(m.speed));
                            assert!(m.seen, "an active Pokémon has been seen");
                            assert!(state.actives[side][slot].is_some());
                        }
                        None => seen_bench += u32::from(m.seen),
                    }
                    statuses += u32::from(m.status != 0);
                }
                let s = &state.sides[side];
                assert_eq!(s.tailwind, field.tailwind[side]);
                assert_eq!(
                    s.reflect + s.light_screen + s.aurora_veil,
                    field.screens[side]
                );
                screens += u32::from(field.screens[side] > 0);
            }
            assert_eq!(state.field.weather_turns > 0, field.weather != 0);
            assert_eq!(state.field.terrain_turns > 0, field.terrain != 0);
            assert_eq!(state.field.trick_room, field.trick_room);
            positions += 1;
        }
    }
    assert!(positions > 500, "{positions} positions");
    assert!(
        seen_bench > 0 && statuses > 0,
        "{seen_bench} seen on the bench, {statuses} statused"
    );
    let _ = screens;
}

/// At a turn `apply` accepts exactly the choices `legal_choices` lists (it checks a turn's
/// choice slot by slot, without building the list): every candidate action pair, legal or
/// not, against the list, in random battles of Champions, Z-Move, Dynamax and Tera formats and a
/// singles one.
#[test]
fn apply_accepts_exactly_the_listed_turn_choices() {
    use poke_lockstep_api::{Battle as _, Choice, Decision, Gimmick, Player, SlotAction};
    let mut candidates = vec![SlotAction::Pass];
    for index in 0..5 {
        for target in -2..=2 {
            for gimmick in [
                Gimmick::None,
                Gimmick::Mega,
                Gimmick::Tera,
                Gimmick::Dynamax,
                Gimmick::ZMove,
                Gimmick::UltraBurst,
            ] {
                candidates.push(SlotAction::Move {
                    index,
                    target,
                    gimmick,
                });
            }
        }
    }
    candidates.extend((0..7).map(|team_index| SlotAction::Switch { team_index }));
    let (mut turns, mut accepted) = (0, 0);
    for (format, battles) in [
        (VGC, 6),
        (BSS, 3),
        ("gen7doublescustomgame", 4),
        ("gen8doublescustomgame", 4),
        ("gen9doublescustomgame", 4),
        ("gen4ou", 3),
    ] {
        for seed in 0..battles {
            let setup = random_setup(&mut SplitMix64(seed), format, ChanceMode::Seeded { seed });
            let mut battle = Battle::new(&setup).unwrap();
            let mut rng = SplitMix64(seed + 100);
            let mut legal = [Vec::new(), Vec::new()];
            let mut decisions = 0;
            while !battle.decision().is_ended() && decisions < 300 {
                decisions += 1;
                for p in Player::BOTH {
                    legal[p.index()].clear();
                    battle.legal_choices(p, &mut legal[p.index()]);
                }
                if battle.decision() == Decision::Turn {
                    turns += 1;
                    let other = legal[1].first().unwrap();
                    for &a in &candidates {
                        for &b in &candidates {
                            let choice = Choice::Slots([a, b]);
                            let ok = battle.clone().apply([Some(&choice), Some(other)]).is_ok();
                            assert_eq!(
                                ok,
                                legal[0].contains(&choice),
                                "{format} seed {seed}: {choice:?}"
                            );
                            accepted += usize::from(ok);
                        }
                    }
                    let team = Choice::team(&[0, 1, 2, 3]);
                    assert!(battle.clone().apply([Some(&team), Some(other)]).is_err());
                }
                let picks = [0, 1]
                    .map(|i| (!legal[i].is_empty()).then(|| legal[i][rng.below(legal[i].len())]));
                battle
                    .apply([picks[0].as_ref(), picks[1].as_ref()])
                    .unwrap();
            }
        }
    }
    assert!(
        turns > 100 && accepted > 1000,
        "{turns} turns, {accepted} accepted"
    );
}

/// What a stranger may send: odd setups and bad choices give errors, never a panic,
/// and a rejected choice leaves the battle as it was (`poke_lockstep_api::contract::check_odd_inputs`),
/// in every gen, singles and doubles.
#[test]
fn odd_inputs_give_errors_not_panics() {
    use poke_lockstep_api::contract::check_odd_inputs;
    let config = ContractConfig {
        battles: 300,
        max_decisions: 2_000,
    };
    for format in [
        VGC,
        BSS,
        "gen1customgame",
        "gen2customgame",
        "gen3doublescustomgame",
        "gen4customgame",
        "gen5doublescustomgame",
        "gen6doublescustomgame",
        "gen7doublescustomgame",
        "gen8doublescustomgame",
        "gen9doublescustomgame",
        "gen9customgame",
    ] {
        let result = check_odd_inputs::<Battle>(
            |seed| random_setup(&mut SplitMix64(seed), format, ChanceMode::Seeded { seed }),
            &config,
        );
        if let Err(violation) = result {
            panic!("{format}: {violation}");
        }
    }
}

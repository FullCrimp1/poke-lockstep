//! Differential test: hand-built battles aimed at mechanics that random battles rarely reach.
//!
//! Each scenario fixes both teams and a script of turn choices, and is played under both forced
//! chance modes and a number of seeds. Team preview keeps the submitted order. Moves that take no
//! target have the scripted one dropped. If a scripted choice is not legal when its turn comes
//! (its user fainted, say), the first legal choice is used instead; switch requests always take
//! the first legal choice. The battle stops when the script runs out or the battle ends. Every
//! state dump and decision must equal Showdown's.

mod common;

use common::{BSS, VGC, first_mismatch};
use poke_lockstep_api::choice::Gimmick;
use poke_lockstep_api::{
    Battle as _, BattleSetup, ChanceMode, Choice, Decision, Player, PokemonSet, SlotAction, Stats,
};
use poke_lockstep_sleek::battle::Battle;
use poke_lockstep_sleek::dex::Dex;
use poke_lockstep_sleek::types::Type;

/// Seeds per scenario, besides the two forced modes.
const SEEDS: u64 = 40;

struct Scenario {
    name: &'static str,
    format: &'static str,
    teams: [Vec<PokemonSet>; 2],
    /// The choices for each turn decision, in order.
    script: Vec<[Choice; 2]>,
}

fn mon(species: &str, moves: &[&str]) -> PokemonSet {
    PokemonSet {
        species: species.into(),
        item: None,
        ability: "No Ability".into(),
        moves: moves.iter().map(|m| m.to_string()).collect(),
        nature: "Hardy".into(),
        stat_points: Stats::default(),
        level: 50,
        gender: None,
        extra: Default::default(),
    }
}

fn holding(mut set: PokemonSet, item: &str) -> PokemonSet {
    set.item = Some(item.into());
    set
}

/// Use move `index` (from 0) at Showdown target location `target` (0 for none).
fn mv(index: u8, target: i8) -> SlotAction {
    SlotAction::Move {
        index,
        target,
        gimmick: Gimmick::None,
    }
}

fn doubles(left: SlotAction, right: SlotAction) -> Choice {
    Choice::Slots([left, right])
}

fn singles(action: SlotAction) -> Choice {
    Choice::Slots([action, SlotAction::Pass])
}

/// The same pair of singles choices for `turns` turns.
fn repeat(turns: usize, p1: SlotAction, p2: SlotAction) -> Vec<[Choice; 2]> {
    (0..turns).map(|_| [singles(p1), singles(p2)]).collect()
}

/// Plays a scenario in the engine and records the job for Showdown. The scripted choices listed in
/// `legal_choices`, as (script turn counting from 0, player), must be legal.
fn play(
    scenario: &Scenario,
    chance: ChanceMode,
    legal_choices: &[(usize, Player)],
) -> (poke_lockstep_oracle::Job, Vec<Battle>) {
    let setup = BattleSetup {
        format: scenario.format.into(),
        chance,
        teams: scenario.teams.clone(),
    };
    let mut battle = Battle::new(&setup).expect("supported setup");
    let mut states = vec![battle];
    let mut choices = Vec::new();
    let mut script = scenario.script.iter().enumerate();
    let mut legal = Vec::new();
    loop {
        let decision = battle.decision();
        let (turn_index, scripted) = match decision {
            Decision::Ended { .. } => break,
            Decision::Turn => match script.next() {
                Some((i, turn)) => (Some(i), Some(turn)),
                None => break,
            },
            _ => (None, None),
        };
        let mut picks: [Option<Choice>; 2] = [None, None];
        for player in Player::BOTH {
            legal.clear();
            battle.legal_choices(player, &mut legal);
            if legal.is_empty() {
                continue;
            }
            let mut wanted = match decision {
                Decision::TeamPreview => {
                    let size = match &legal[0] {
                        Choice::Team(order) => order.len() as u8,
                        _ => unreachable!("team preview offers team orders"),
                    };
                    Some(Choice::Team((0..size).collect()))
                }
                _ => scripted.map(|turn| turn[player.index()]),
            };
            if let Some(w) = &mut wanted {
                aim(scenario, &battle, player, w);
            }
            if let Some(w) = wanted.as_ref().filter(|w| !legal.contains(w))
                && turn_index.is_some_and(|i| legal_choices.contains(&(i, player)))
            {
                panic!(
                    "{} {chance:?}: script turn {} for {player:?} wants {w:?}, not legal: {legal:?}",
                    scenario.name,
                    turn_index.unwrap()
                );
            }
            if let Some(w) = wanted.as_ref().filter(|w| !legal.contains(w))
                && matches!(chance, ChanceMode::Seeded { .. })
                && std::env::var("PRINT_TURNS").ok().as_deref() == Some(scenario.name)
            {
                eprintln!("{player:?} cannot choose {w:?}; legal: {legal:?}");
            }
            let pick = wanted
                .filter(|w| legal.contains(w))
                .unwrap_or_else(|| legal[0]);
            picks[player.index()] = Some(pick);
        }
        battle
            .apply([picks[0].as_ref(), picks[1].as_ref()])
            .expect("legal choices are accepted");
        states.push(battle);
        choices.push(picks);
    }
    (poke_lockstep_oracle::Job { setup, choices }, states)
}

/// Aims a scripted choice as a player would: a move that takes no target (or any move in
/// singles) is sent without one, so scripts can give every move a target. A lead's move that
/// needs a target but has none is a script mistake the fallback to a legal choice would hide.
fn aim(scenario: &Scenario, battle: &Battle, player: Player, wanted: &mut Choice) {
    let Choice::Slots(slots) = wanted else { return };
    let side = &battle.sides[player.index()];
    let doubles = scenario.format == VGC;
    for (slot, action) in slots.iter_mut().enumerate() {
        let (SlotAction::Move { index, target, .. }, Some(team_index)) =
            (action, side.active[slot])
        else {
            continue;
        };
        // A Pokémon locked into a move (charging, rampaging, recharging) is offered it with no
        // target, whatever the script says.
        let volatiles = &side.slots[slot].volatiles;
        if volatiles.charging.two_turn() > 0
            || volatiles.rampage.lock_slot().is_some()
            || volatiles.must_recharge > 0
        {
            *index = 0;
            *target = 0;
            continue;
        }
        // The Pokémon's moves as they are now (Transform changes them). A Pokémon that replaced
        // a fainted one may have fewer moves: fall back.
        let Some(data) = battle.current_move(player.index(), team_index, *index) else {
            continue;
        };
        // Champions: Curse from a Pokémon that is not (now) a Ghost type targets the user.
        let types = battle.current_types(player.index(), team_index);
        let self_curse = data.id == "curse" && !types.contains(&Type::Ghost);
        let needs_target = data.target.needs_choice() && !self_curse;
        if !doubles || !needs_target {
            *target = 0;
        } else if usize::from(team_index) == slot {
            // Only a lead is sure to be the Pokémon the script was written for.
            assert_ne!(*target, 0, "{}: {} needs a target", scenario.name, data.id);
        }
    }
}

fn check(scenario: Scenario) {
    check_legal(scenario, &[]);
}

/// [`check`], where the scripted choices listed in `legal_choices`, as (script turn counting from
/// 0, player), must be legal in the engine: Showdown would reject a choice the engine wrongly
/// allows, but a choice the engine wrongly forbids would otherwise just fall back unnoticed.
fn check_legal(scenario: Scenario, legal_choices: &[(usize, Player)]) {
    let mut modes = vec![ChanceMode::Min, ChanceMode::Max];
    modes.extend((1..=SEEDS).map(|i| ChanceMode::Seeded {
        seed: i.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 11,
    }));
    let (jobs, engines): (Vec<_>, Vec<_>) = modes
        .iter()
        .map(|&m| play(&scenario, m, legal_choices))
        .unzip();
    print_turns_if_asked(scenario.name, &jobs, &engines);
    save_job_if_asked(scenario.name, &jobs);
    let runs = poke_lockstep_oracle::run_batch_cached(&jobs).expect("Showdown runs");
    let failures: Vec<String> = (0..jobs.len())
        .filter_map(|i| {
            let label = format!("{} {:?}", scenario.name, modes[i]);
            first_mismatch(&label, &jobs[i], &engines[i], &runs[i])
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} runs differ:\n{}",
        failures.len(),
        jobs.len(),
        failures.join("\n")
    );
}

/// With `PRINT_TURNS=<scenario name>` (and `--nocapture`), prints the first seeded run turn by
/// turn: each active Pokémon's team index and HP, then the choices made, and every seeded run's
/// scripted choices that were not legal (and so replaced by the first legal one). Shows quickly
/// when a script does not do what it says.
fn print_turns_if_asked(name: &str, jobs: &[poke_lockstep_oracle::Job], engines: &[Vec<Battle>]) {
    if std::env::var("PRINT_TURNS").ok().as_deref() != Some(name) {
        return;
    }
    for (turn, (state, picks)) in engines[2].iter().zip(&jobs[2].choices).enumerate() {
        let actives: Vec<Vec<(Option<u8>, u16)>> = state
            .sides
            .iter()
            .map(|side| {
                side.active
                    .iter()
                    .map(|&a| (a, a.map_or(0, |i| side.team[usize::from(i)].hp)))
                    .collect()
            })
            .collect();
        eprintln!("{turn}: {actives:?} then {picks:?}");
    }
}

/// With `SAVE_JOB=<scenario name>:<run index>:<path>` (run 0 is Min, 1 Max, then the seeds),
/// writes that run's job as JSON, to replay with the engine's `replay` example and
/// `tools/showdown-driver/rng-compare.js` when hunting a divergence.
fn save_job_if_asked(name: &str, jobs: &[poke_lockstep_oracle::Job]) {
    let Ok(request) = std::env::var("SAVE_JOB") else {
        return;
    };
    let mut parts = request.splitn(3, ':');
    let (Some(wanted), Some(index), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
        panic!("SAVE_JOB must be <scenario name>:<run index>:<path>");
    };
    if wanted == name {
        let job = &jobs[index.parse::<usize>().expect("a run index")];
        std::fs::write(path, serde_json::to_string(job).expect("jobs serialize"))
            .expect("writable");
    }
}

/// The first legal species with the given type.
fn species_of_type(t: Type) -> String {
    Dex::get()
        .species
        .iter()
        .find(|s| s.legal && s.types.contains(&t))
        .expect("a legal species of that type")
        .name
        .clone()
}

#[test]
fn sacred_sword_ignores_defense_and_evasion_boosts() {
    // A weak attacker into a bulky, neutral target that keeps raising Defense and evasion.
    let script = [0, 1, 0, 1, 0, 1, 0, 1]
        .into_iter()
        .map(|setup_move| [singles(mv(0, 0)), singles(mv(setup_move, 0))])
        .collect();
    check(Scenario {
        name: "sacred sword",
        format: BSS,
        teams: [
            vec![mon("Pikachu", &["Sacred Sword"])],
            vec![mon("Metagross", &["Iron Defense", "Double Team"])],
        ],
        script,
    });
}

#[test]
fn one_hit_kos_skip_their_checks_against_a_hidden_target() {
    // hitStepAccuracy skips the one-hit KO's own accuracy, level and type checks against a
    // semi-invulnerable target: a No Guard user's Sheer Cold reaches an Ice type in its Dig and
    // knocks it out (the Accuracy event's No Guard makes it hit).
    let ice = species_of_type(Type::Ice);
    check(Scenario {
        name: "ohko hidden",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Snorlax", &["Sheer Cold", "Iron Defense"]),
                "No Guard",
            )],
            vec![mon("Mamoswine", &["Dig"]), mon(&ice, &["Dig"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn explosion_faints_its_user_even_with_nothing_left_to_hit() {
    // Jolteon's Explosion knocks out both foes and its ally's turn comes with no target left.
    check(Scenario {
        name: "explosion",
        format: VGC,
        teams: [
            vec![
                mon("Jolteon", &["Explosion"]),
                mon("Snorlax", &["Explosion"]),
                mon("Metagross", &["Quick Attack"]),
            ],
            vec![
                mon("Pikachu", &["Iron Defense"]),
                mon("Ditto", &["Iron Defense"]),
                mon("Tyranitar", &["Quick Attack"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 1), mv(0, 1))],
        ],
    });
}

#[test]
fn memento_faints_its_user_even_when_its_drops_fail() {
    let mut script = repeat(3, mv(0, 0), mv(0, 0));
    script.extend(repeat(3, mv(1, 0), mv(0, 0)));
    script.extend(repeat(2, mv(2, 0), mv(0, 0)));
    check(Scenario {
        name: "memento",
        format: BSS,
        teams: [
            vec![
                mon("Sableye", &["Charm", "Eerie Impulse", "Memento"]),
                mon("Mawile", &["Memento"]),
            ],
            vec![mon("Snorlax", &["Iron Defense"])],
        ],
        script,
    });
}

#[test]
fn frozen_pokemon_thaw_at_champions_odds() {
    check(Scenario {
        name: "freeze",
        format: BSS,
        teams: [
            vec![mon("Jolteon", &["Ice Beam"])],
            vec![mon("Snorlax", &["Ice Beam"])],
        ],
        script: repeat(20, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn sheer_cold_misses_ice_types_and_is_less_accurate_from_others() {
    let ice = species_of_type(Type::Ice);
    check(Scenario {
        name: "sheer cold",
        format: VGC,
        teams: [
            // Snorlax (not Ice) aims Sheer Cold at Metagross, the Ice type at the Ice type.
            vec![
                mon("Snorlax", &["Sheer Cold", "Fissure"]),
                mon(&ice, &["Sheer Cold"]),
            ],
            vec![
                mon(&ice, &["Iron Defense"]),
                mon("Metagross", &["Iron Defense"]),
            ],
        ],
        script: (0..8)
            .map(|i| [doubles(mv(i % 2, 2), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn a_one_hit_ko_skips_its_checks_against_a_semi_invulnerable_target() {
    // hitStepAccuracy skips a one-hit KO's level and type checks (and its 30%) for a
    // semi-invulnerable target, which only No Guard or Lock-On reach: No Guard's Sheer Cold
    // knocks out the Ice type in the air (Fly), and the next turn the Ice type on the ground
    // is immune.
    let ice = species_of_type(Type::Ice);
    check(Scenario {
        name: "sheer cold semi-invulnerable",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Snorlax", &["Sheer Cold"]), "No Guard"),
                mon("Metagross", &["Iron Defense"]),
            ],
            vec![
                mon(&ice, &["Fly"]),
                mon(&ice, &["Iron Defense"]),
                mon(&ice, &["Iron Defense"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn an_infiltrators_future_sight_infiltrates() {
    // futuremove's onEnd makes the delayed hit infiltrate if its user, still active, has
    // Infiltrator: past Snorlax's Substitute and Gardevoir's Light Screen. Without the ability
    // (the twin) the Substitute takes it.
    for (name, ability) in [
        ("infiltrator future sight", "Infiltrator"),
        ("future sight substitute", "No Ability"),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                vec![
                    with_ability(mon("Gengar", &["Future Sight", "Haze"]), ability),
                    mon("Metagross", &["Iron Defense"]),
                ],
                vec![
                    mon("Snorlax", &["Substitute", "Haze"]),
                    mon("Gardevoir", &["Light Screen", "Haze"]),
                ],
            ],
            script: vec![
                [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
                [doubles(mv(0, 2), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
                [doubles(mv(1, 0), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
                [doubles(mv(1, 0), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
            ],
        });
    }
}

#[test]
fn foul_play_and_body_press_use_other_stats() {
    check(Scenario {
        name: "stat overrides",
        format: BSS,
        teams: [
            vec![mon("Mawile", &["Body Press", "Iron Defense", "Foul Play"])],
            vec![mon(
                "Snorlax",
                &["Swords Dance", "Psyshock", "Iron Defense"],
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn hyper_beam_users_must_recharge_and_cannot_switch() {
    // Doubles, so the recharge turn's random target draws are exercised too.
    check(Scenario {
        name: "hyper beam doubles",
        format: VGC,
        teams: [
            vec![
                mon("Snorlax", &["Hyper Beam", "Iron Defense"]),
                mon("Metagross", &["Giga Impact"]),
                mon("Tyranitar", &["Iron Defense"]),
            ],
            vec![
                mon("Kommo-o", &["Hyper Beam"]),
                mon("Salamence", &["Iron Defense", "Hyper Beam"]),
                mon("Mawile", &["Iron Defense"]),
            ],
        ],
        script: (0..8)
            .map(|_| [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 2), mv(1, 1))])
            .collect(),
    });
    check(Scenario {
        name: "hyper beam singles",
        format: BSS,
        teams: [
            vec![
                mon("Snorlax", &["Hyper Beam"]),
                mon("Mawile", &["Iron Defense"]),
            ],
            vec![mon("Metagross", &["Iron Defense", "Giga Impact"])],
        ],
        script: (0..6)
            .map(|i| [singles(mv(0, 0)), singles(mv(i % 2, 0))])
            .collect(),
    });
}

#[test]
fn switching_moves_bring_in_the_right_pokemon() {
    // Same-speed Pokémon, so the switch-out sorts that U-turn skips would draw.
    check(Scenario {
        name: "u-turn and phazing doubles",
        format: VGC,
        teams: [
            vec![
                mon("Jolteon", &["U-turn", "Volt Switch"]),
                mon("Snorlax", &["Dragon Tail", "Roar"]),
                mon("Jolteon", &["U-turn"]),
                mon("Mawile", &["Roar"]),
            ],
            vec![
                mon("Snorlax", &["Roar", "Dragon Tail"]),
                mon("Metagross", &["U-turn"]),
                mon("Snorlax", &["Iron Defense"]),
                mon("Tyranitar", &["Dragon Tail"]),
            ],
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(0, 1 + (i % 2)), mv(i as u8 % 2, 1)),
                    doubles(mv(i as u8 % 2, 2), mv(0, 1)),
                ]
            })
            .collect(),
    });
    check(Scenario {
        name: "u-turn and phazing singles",
        format: BSS,
        teams: [
            vec![
                mon("Jolteon", &["U-turn"]),
                mon("Snorlax", &["Roar"]),
                mon("Mawile", &["Dragon Tail"]),
            ],
            vec![
                mon("Metagross", &["Roar", "U-turn"]),
                mon("Snorlax", &["Dragon Tail"]),
                mon("Tyranitar", &["Iron Defense"]),
            ],
        ],
        script: (0..10)
            .map(|i| [singles(mv(0, 0)), singles(mv(i as u8 % 2, 0))])
            .collect(),
    });
    // Roar fails with nothing to bring in; the failed move skips a speed-tie sort.
    check(Scenario {
        name: "roar with no bench",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Roar"])],
            vec![mon("Snorlax", &["Body Press"])],
        ],
        script: repeat(4, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn protect_blocks_moves_and_gets_harder_to_repeat() {
    // Kommo-o protects every turn and Metagross some turns, so the stall counter climbs and
    // resets. Rock Slide into a protected Pokémon still counts as a spread move for the other.
    check(Scenario {
        name: "protect doubles",
        format: VGC,
        teams: [
            vec![
                mon("Kommo-o", &["Protect", "Rock Slide"]),
                mon("Metagross", &["Detect", "Iron Defense"]),
            ],
            vec![
                mon("Salamence", &["Rock Slide", "Dragon Claw"]),
                mon("Snorlax", &["Body Press", "Protect"]),
            ],
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(0, 0), mv((i % 3 == 2) as u8, 0)),
                    doubles(mv(0, 0), mv((i % 2) as u8, 1)),
                ]
            })
            .collect(),
    });
}

#[test]
fn fake_out_works_only_on_the_first_turn_out() {
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "fake out",
        format: VGC,
        teams: [
            vec![
                mon("Kommo-o", &["Fake Out", "Iron Defense"]),
                mon("Metagross", &["First Impression", "Iron Defense"]),
                mon("Snorlax", &["Fake Out"]),
            ],
            vec![
                mon("Salamence", &["Fake Out", "Dragon Claw"]),
                mon("Jolteon", &["Thunder Wave", "Fake Out"]),
                mon("Tyranitar", &["Fake Out"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 1), mv(0, 1))],
            // Fake Out is disabled now, so these fall back to another legal choice.
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 2), mv(1, 1))],
            [doubles(sw(2), mv(1, 0)), doubles(sw(2), mv(0, 2))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 1), mv(1, 1))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 1), mv(1, 2))],
        ],
    });
}

#[test]
fn tailwind_and_trick_room_reorder_turns_until_they_expire() {
    // Odd speed stats make the paralysis and Tailwind modifiers' rounding matter.
    let mut fast = mon("Aerodactyl", &["Tailwind", "Quick Attack", "Thunder Wave"]);
    fast.stat_points = Stats::from_array([0, 0, 0, 0, 0, 1]);
    check(Scenario {
        name: "tailwind and trick room",
        format: VGC,
        teams: [
            vec![fast, mon("Snorlax", &["Trick Room", "Body Press"])],
            vec![
                mon("Salamence", &["Tailwind", "Dragon Claw", "Thunder Wave"]),
                mon("Metagross", &["Trick Room", "Iron Defense"]),
            ],
        ],
        script: vec![
            [doubles(mv(2, 1), mv(0, 0)), doubles(mv(2, 1), mv(1, 0))],
            [doubles(mv(0, 0), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(1, 1), mv(1, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(1, 2), mv(1, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(1, 2), mv(0, 0))],
            [doubles(mv(0, 0), mv(1, 1)), doubles(mv(1, 1), mv(1, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(1, 2), mv(1, 0))],
            [doubles(mv(1, 2), mv(1, 1)), doubles(mv(1, 1), mv(1, 0))],
        ],
    });
}

#[test]
fn paralysis_and_tailwind_chain_their_modifiers() {
    // Paralysed under Tailwind, a 151-speed Aerodactyl stays at 151 when the modifiers chain,
    // just ahead of a 150-speed Salamence; halving then doubling would make them tie at 150.
    let mut aerodactyl = mon("Aerodactyl", &["Tailwind", "Rock Slide"]);
    aerodactyl.stat_points = Stats::from_array([0, 0, 0, 0, 0, 1]);
    let mut salamence = mon("Salamence", &["Thunder Wave", "Dragon Claw"]);
    salamence.stat_points = Stats::from_array([0, 0, 0, 0, 0, 30]);
    let mut script = vec![[singles(mv(0, 0)), singles(mv(0, 0))]];
    script.extend(repeat(3, mv(1, 0), mv(1, 0)));
    check(Scenario {
        name: "paralysis and tailwind",
        format: BSS,
        teams: [vec![aerodactyl], vec![salamence]],
        script,
    });
}

#[test]
fn follow_me_and_rage_powder_draw_single_target_moves() {
    // Two redirectors on one side at the same speed: the earlier switch-in wins. Venusaur-like
    // Grass attackers ignore Rage Powder; spread moves are never redirected.
    let grass = species_of_type(Type::Grass);
    check(Scenario {
        name: "redirection",
        format: VGC,
        teams: [
            vec![
                mon("Snorlax", &["Follow Me", "Rage Powder", "Iron Defense"]),
                mon("Snorlax", &["Rage Powder", "Follow Me", "Iron Defense"]),
            ],
            vec![
                mon(&grass, &["Quick Attack", "Rock Slide"]),
                mon("Salamence", &["Dragon Claw", "Rock Slide"]),
            ],
        ],
        script: (0..8)
            .map(|i| {
                [
                    doubles(mv((i % 3) as u8, 0), mv((i % 2) as u8, 0)),
                    doubles(mv((i % 4 == 3) as u8, 2), mv((i % 4 == 3) as u8, 2)),
                ]
            })
            .collect(),
    });
    // Follow Me fails in singles; a success would show as an extra speed-tie sort.
    check(Scenario {
        name: "follow me singles",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Follow Me"])],
            vec![mon("Snorlax", &["Body Press"])],
        ],
        script: repeat(3, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn triple_axel_hits_harder_each_time_and_rechecks_accuracy() {
    let mut script = vec![[singles(mv(0, 0)), singles(mv(1, 0))]];
    script.extend(repeat(5, mv(0, 0), mv(0, 0)));
    check(Scenario {
        name: "triple axel",
        format: BSS,
        teams: [
            vec![mon("Mawile", &["Triple Axel"])],
            vec![mon("Metagross", &["Iron Defense", "Double Team"])],
        ],
        script,
    });
}

#[test]
fn protect_fails_when_it_is_the_last_action_of_the_turn() {
    // Everyone protects. In singles the slower Snorlax always acts last, so its Protect fails
    // (with no stall roll); in doubles the slowest of four does.
    check(Scenario {
        name: "protect last singles",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Protect", "Body Press"])],
            vec![mon("Metagross", &["Detect", "Iron Defense"])],
        ],
        script: (0..6)
            .map(|i| [singles(mv((i == 5) as u8, 0)), singles(mv(0, 0))])
            .collect(),
    });
    check(Scenario {
        name: "protect last doubles",
        format: VGC,
        teams: [
            vec![mon("Snorlax", &["Protect"]), mon("Salamence", &["Detect"])],
            vec![mon("Metagross", &["Protect"]), mon("Mawile", &["Detect"])],
        ],
        script: repeat_doubles(4, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

/// A team followed by copies of itself, so fainted Pokémon are replaced by ones with the same
/// moves.
fn twice(team: Vec<PokemonSet>) -> Vec<PokemonSet> {
    [team.clone(), team].concat()
}

/// The same pair of doubles choices for `turns` turns.
fn repeat_doubles(turns: usize, p1: [SlotAction; 2], p2: [SlotAction; 2]) -> Vec<[Choice; 2]> {
    (0..turns)
        .map(|_| [doubles(p1[0], p1[1]), doubles(p2[0], p2[1])])
        .collect()
}

#[test]
fn wide_guard_blocks_spread_moves_and_quick_guard_raised_priority() {
    // Kommo-o alternates the guards against spread, priority and ordinary single-target moves, so
    // each guard is seen blocking what it should and letting the rest through. Earthquake also
    // checks that Wide Guard covers a move however many targets it has left (Salamence is
    // immune). Metagross sometimes raises Quick Guard too, so both sides' guards wear off
    // together and tie in the residual order. Fainted Pokémon are replaced by copies.
    let p1_guard = [0, 1, 1, 0, 0, 1];
    let salamence = [0, 1, 2];
    let metagross = [0, 1, 2, 3, 0, 1, 3];
    check(Scenario {
        name: "guards block",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["Wide Guard", "Quick Guard"]),
                mon("Snorlax", &["Body Press"]),
            ]),
            twice(vec![
                mon("Salamence", &["Rock Slide", "Extreme Speed", "Dragon Claw"]),
                mon(
                    "Metagross",
                    &["Earthquake", "Bullet Punch", "Meteor Mash", "Quick Guard"],
                ),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(p1_guard[i % 6], 0), mv(0, 1 + (i % 2) as i8)),
                    doubles(
                        mv(salamence[i % 3], 1 + (i % 2) as i8),
                        mv(metagross[i % 7], 2 - (i % 2) as i8),
                    ),
                ]
            })
            .collect(),
    });
}

#[test]
fn guards_raise_the_stall_counter_but_never_roll_it() {
    // Kommo-o mixes guards with Protect and Detect. The guards always work and triple the stall
    // counter, so a Protect after them is likelier to fail (always, under Max), while a guard
    // after a Protect still works. On turn 2 both p1 Pokémon use Wide Guard: the second finds it
    // already up but still raises its user's counter.
    let kommo_o = [2, 0, 1, 3, 0, 2, 1, 1, 3, 0, 0, 2];
    check(Scenario {
        name: "guards and stall",
        format: VGC,
        teams: [
            vec![
                mon(
                    "Kommo-o",
                    &["Wide Guard", "Quick Guard", "Protect", "Detect"],
                ),
                mon("Snorlax", &["Body Press", "Wide Guard"]),
            ],
            vec![
                mon("Salamence", &["Slash", "Rock Slide"]),
                mon("Metagross", &["Iron Defense"]),
            ],
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(kommo_o[i], 0), mv((i % 4 == 1) as u8, 1)),
                    doubles(mv((i % 3 == 0) as u8, 1), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn guards_fail_when_they_are_the_last_action_of_the_turn() {
    // Metagross is faster and its Protect and Quick Guard have at least the guards' priority, so
    // Snorlax's guards come last and fail, without touching its stall counter: its Protect on the
    // following turns rolls only for its own earlier Protects.
    let snorlax = [0, 2, 1, 2, 0, 1, 2, 2];
    let metagross = [0, 1, 2, 1, 0, 2, 1, 0];
    check(Scenario {
        name: "guards last singles",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Wide Guard", "Quick Guard", "Protect"])],
            vec![mon(
                "Metagross",
                &["Protect", "Iron Defense", "Quick Guard"],
            )],
        ],
        script: (0..8)
            .map(|i| [singles(mv(snorlax[i], 0)), singles(mv(metagross[i], 0))])
            .collect(),
    });
    // Everyone guards, so the slowest guard fails each turn.
    check(Scenario {
        name: "guards last doubles",
        format: VGC,
        teams: [
            vec![
                mon("Snorlax", &["Wide Guard"]),
                mon("Salamence", &["Quick Guard"]),
            ],
            vec![
                mon("Metagross", &["Quick Guard"]),
                mon("Mawile", &["Wide Guard"]),
            ],
        ],
        script: repeat_doubles(4, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn helping_hand_powers_up_its_allys_moves() {
    // Pikachu helps Kommo-o's spread and single-target moves, and the damage shows the 1.5 base
    // power multiplier. Helping Hand goes through Kommo-o's Protect and Pikachu's Quick Guard.
    check(Scenario {
        name: "helping hand boost",
        format: VGC,
        teams: [
            vec![
                mon("Pikachu", &["Helping Hand", "Quick Guard"]),
                mon("Kommo-o", &["Clanging Scales", "Close Combat", "Protect"]),
            ],
            twice(vec![
                mon("Snorlax", &["Body Press"]),
                mon("Metagross", &["Iron Defense"]),
            ]),
        ],
        script: (0..8)
            .map(|i| {
                [
                    doubles(mv((i % 4 == 3) as u8, -2), mv((i % 3) as u8, 1)),
                    doubles(mv(0, 1), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn helping_hand_fails_on_an_ally_that_will_not_move() {
    // Five Pokémon with the same Speed. When both p1 Pokémon help each other, the second Helping
    // Hand finds its target has already moved and fails. Helping Hand on an ally that switched
    // in this turn works, though it will not move. Either volatile shows only as an extra residual
    // handler tied with the others, so the seeded runs see it.
    let sw = |team_index| SlotAction::Switch { team_index };
    let (help_right, help_left) = (mv(0, -2), mv(0, -1));
    let script = [
        (help_right, help_left),
        (help_right, sw(2)),
        (mv(1, 1), help_left),
        (help_right, help_left),
        (sw(1), help_left),
        (help_right, mv(1, 2)),
        (help_right, help_left),
        (help_right, sw(0)),
        (mv(1, 1), help_left),
        (help_right, help_left),
        (sw(2), help_left),
        (help_right, mv(1, 2)),
    ];
    check(Scenario {
        name: "helping hand fails",
        format: VGC,
        teams: [
            vec![
                mon("Slowbro", &["Helping Hand", "Body Press"]),
                mon("Slowking", &["Helping Hand", "Body Press"]),
                mon("Reuniclus", &["Helping Hand", "Body Press"]),
            ],
            vec![
                mon("Snorlax", &["Body Press", "Protect"]),
                mon("Appletun", &["Body Press", "Protect"]),
            ],
        ],
        script: (0..12)
            .map(|i| {
                let (left, right) = script[i];
                let snorlax = i as u8 % 2;
                [
                    doubles(left, right),
                    doubles(mv(snorlax, 1), mv(snorlax, 2)),
                ]
            })
            .collect(),
    });
}

#[test]
fn wide_guard_blocks_an_allys_spread_move() {
    // Metagross's Earthquake hits its own ally, Kommo-o, unless Kommo-o's Wide Guard is up; the
    // foes are hit either way, unless Mawile raises its own side's Wide Guard too.
    let kommo_o = [0, 1, 0, 0, 1, 1];
    let mawile = [1, 1, 0, 1, 0, 1];
    check(Scenario {
        name: "wide guard ally",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["Wide Guard", "Iron Defense"]),
                mon("Metagross", &["Earthquake"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Body Press"]),
                mon("Mawile", &["Wide Guard", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(kommo_o[i % 6], 0), mv(0, 0)),
                    doubles(mv(0, 2), mv(mawile[i % 6], 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn endure_survives_any_move_and_shares_protects_counter() {
    // Pikachu cannot take a hit from Kommo-o, except with Endure, which leaves it at 1 HP against
    // single hits, every hit of Population Bomb and Sheer Cold, but not against poison at the end
    // of the turn. Endure and Protect share the stall counter, so repeated Endures fail more
    // often (always, under Max).
    let pikachu = [0, 0, 1, 2, 0, 0, 2, 0, 1, 0, 0, 0];
    let kommo_o = [0, 1, 2, 3, 0, 1, 3, 1, 0, 2, 0, 1];
    check(Scenario {
        name: "endure",
        format: BSS,
        teams: [
            vec![mon("Pikachu", &["Endure", "Protect", "Thunderbolt"]); 3],
            vec![mon(
                "Kommo-o",
                &["Close Combat", "Population Bomb", "Sheer Cold", "Toxic"],
            )],
        ],
        script: (0..12)
            .map(|i| [singles(mv(pikachu[i], 0)), singles(mv(kommo_o[i], 0))])
            .collect(),
    });
}

#[test]
fn rain_and_sun_change_fire_and_water_damage_for_five_turns() {
    // Snorlax sets sun, uses Sunny Day again while it is up (which fails), then replaces it with
    // rain; p2 restarts each weather after it ends. Metagross's Ice Beam cannot freeze in sun.
    let snorlax = [0, 2, 3, 0, 2, 3, 1, 3, 2, 1, 2, 3, 0, 2];
    let metagross = [0, 1, 2, 0, 1, 3, 2, 0, 1, 2, 0, 1, 2, 0];
    let p2_snorlax = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];
    let kommo_o = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0];
    check(Scenario {
        name: "rain and sun",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Sunny Day", "Rain Dance", "Flamethrower", "Surf"],
                ),
                mon(
                    "Metagross",
                    &["Ice Beam", "Heat Wave", "Scald", "Iron Defense"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Body Press", "Sunny Day"]),
                mon("Kommo-o", &["Iron Defense", "Rain Dance"]),
            ]),
        ],
        script: (0..14)
            .map(|i| {
                [
                    doubles(mv(snorlax[i], 1 + (i % 2) as i8), mv(metagross[i], 2)),
                    doubles(mv(p2_snorlax[i], 2), mv(kommo_o[i], 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn sandstorm_chips_all_but_rock_ground_and_steel_and_guards_rock_types() {
    // Sand hurts Snorlax and Pikachu every turn but not Tyranitar or Steelix, and raises
    // Tyranitar's Special Defense against Hyper Voice. Pikachu faints to the sand.
    check(Scenario {
        name: "sandstorm doubles",
        format: VGC,
        teams: [
            twice(vec![
                mon("Tyranitar", &["Sandstorm", "Rock Slide"]),
                mon("Pikachu", &["Thunderbolt", "Protect"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Hyper Voice", "Body Press"]),
                mon("Steelix", &["Iron Defense", "Sandstorm"]),
            ]),
        ],
        script: (0..14)
            .map(|i| {
                [
                    doubles(mv((i % 5 != 0) as u8, 0), mv(1, 0)),
                    doubles(mv((i % 3 == 2) as u8, 1), mv((i == 7) as u8, 0)),
                ]
            })
            .collect(),
    });
    // Two identical Jolteon keep the sand going until it takes both at once: a tie.
    check(Scenario {
        name: "sandstorm tie",
        format: BSS,
        teams: [
            vec![mon("Jolteon", &["Sandstorm"])],
            vec![mon("Jolteon", &["Sandstorm"])],
        ],
        script: repeat(20, mv(0, 0), mv(0, 0)),
    });
    // Jolteon and Flareon have the same HP but not the same Speed: the sand takes both on one
    // turn, faster first (eachEvent's order), and the side whose Pokémon fainted last wins.
    // Each way round, so either side's Pokémon is the faster one. Sandstorm again each time the
    // sand has run out, Iron Defense or Calm Mind otherwise (each move every turn would run out of
    // PP first).
    for (name, teams) in [
        ("sandstorm double knockout", ["Jolteon", "Flareon"]),
        ("sandstorm double knockout, swapped", ["Flareon", "Jolteon"]),
    ] {
        check(Scenario {
            name,
            format: BSS,
            teams: teams
                .map(|species| vec![mon(species, &["Sandstorm", "Iron Defense", "Calm Mind"])]),
            script: (0..30)
                .map(|i| {
                    let action = mv(if i % 5 == 0 { 0 } else { 1 + (i % 2) as u8 }, 0);
                    [singles(action), singles(action)]
                })
                .collect(),
        });
    }
}

#[test]
fn snow_raises_ice_types_defense_but_not_their_body_press() {
    // Abomasnow's Defense against Zen Headbutt is 1.5 times higher in snow, but its Body Press is
    // not stronger: Showdown applies attack modifiers by category (ModifyAtk), not to the Defense
    // stat Body Press attacks with. p2 only uses moves Abomasnow is not weak to, so it lives to
    // set the snow.
    check(Scenario {
        name: "snow",
        format: VGC,
        teams: [
            twice(vec![
                mon("Abomasnow", &["Snowscape", "Body Press"]),
                mon("Snorlax", &["Body Press"]),
            ]),
            twice(vec![
                mon("Metagross", &["Zen Headbutt", "Body Press"]),
                mon("Kommo-o", &["Iron Defense", "Snowscape"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv((i % 6 != 0) as u8, 1), mv(0, 2)),
                    doubles(mv((i % 2) as u8, 1 + (i % 2) as i8), mv((i == 8) as u8, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn snow_modifies_defense_before_fur_coat_chains() {
    // Snow's onModifyDef returns this.modify(def, 1.5) at once; Fur Coat's chainModify(2) joins
    // the event's modifier, applied after the last handler: Abomasnow's 95 Defense becomes 142,
    // then 284 (one 3x modifier would give 285). Metagross hits it once before the snow too.
    check(Scenario {
        name: "snow fur coat",
        format: BSS,
        teams: [
            vec![with_ability(mon("Abomasnow", &["Snowscape"]), "Fur Coat")],
            // 170 Attack: a Zen Headbutt's base damage is 21 against 284 Defense, 20 against 285.
            vec![PokemonSet {
                stat_points: Stats::from_array([0, 15, 0, 0, 0, 0]),
                ..mon("Metagross", &["Zen Headbutt"])
            }],
        ],
        script: (0..6)
            .map(|_| [singles(mv(0, 0)), singles(mv(0, 0))])
            .collect(),
    });
}

#[test]
fn weather_changes_weather_ball_accuracy_healing_and_growth() {
    // p1's Snorlax moves last, so Pikachu attacks in the weather left from the turn before:
    // none, sun (turns 1-4, Sunny Day failing while it is up), none once it ends, rain, sand,
    // snow, then a new weather each turn. Thunder and Hurricane never miss in rain and drop to
    // 50% in sun; Blizzard never misses in snow; Weather Ball changes type and doubles (in sand
    // it hits Kommo-o, which resists Rock but not Normal). Venusaur and Kommo-o heal 1/2, 2/3 in
    // sun or 1/4 in other weather (failing at full HP), and Growth gives +2 in sun.
    let weather = [0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 0, 1, 3, 2, 3];
    let pikachu = [1, 2, 0, 1, 3, 2, 1, 0, 3, 0, 3, 0, 2, 2, 1, 2];
    let venusaur = [0, 1, 2, 3, 0, 2, 1, 3, 0, 2, 3, 1, 0, 2, 3, 1];
    let kommo_o = [3, 0, 1, 2, 3, 1, 0, 3, 2, 1, 0, 3, 1, 2, 0, 3];
    check(Scenario {
        name: "weather moves",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Sunny Day", "Rain Dance", "Sandstorm", "Snowscape"],
                ),
                mon(
                    "Pikachu",
                    &["Weather Ball", "Thunder", "Hurricane", "Blizzard"],
                ),
            ]),
            twice(vec![
                mon(
                    "Venusaur",
                    &["Synthesis", "Growth", "Moonlight", "Morning Sun"],
                ),
                mon(
                    "Kommo-o",
                    &["Morning Sun", "Moonlight", "Growth", "Body Slam"],
                ),
            ]),
        ],
        script: (0..16)
            .map(|i| {
                [
                    doubles(mv(weather[i], 0), mv(pikachu[i], 1 + (i % 2) as i8)),
                    doubles(mv(venusaur[i], 0), mv(kommo_o[i], 1 + (i % 3 == 0) as i8)),
                ]
            })
            .collect(),
    });
}

#[test]
fn ally_switch_swaps_positions_with_a_stall_style_counter() {
    // Metagross's Ally Switch (+2 priority) moves it into the slot Venusaur's Sludge Bomb (which
    // cannot touch Steel) and Kommo-o's Dragon Claw aim at, and Snorlax keeps its Iron Defense
    // boosts when it moves. Used again while its volatile lasts (to the end of the next turn),
    // Ally Switch succeeds 1 time in 3, then 9; after a turn's gap it starts afresh.
    let metagross = [0, 0, 1, 0, 1, 1, 0, 0, 0, 1, 0, 1];
    check(Scenario {
        name: "ally switch",
        format: VGC,
        teams: [
            twice(vec![
                mon("Metagross", &["Ally Switch", "Iron Defense"]),
                mon("Snorlax", &["Body Slam", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Venusaur", &["Sludge Bomb"]),
                mon("Kommo-o", &["Dragon Claw"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(metagross[i], 0), mv((i % 3 == 0) as u8, 1)),
                    doubles(mv(0, 1), mv(0, 2)),
                ]
            })
            .collect(),
    });
    // In singles Ally Switch fails, but still starts and rolls its counter.
    check(Scenario {
        name: "ally switch singles",
        format: BSS,
        teams: [
            vec![mon("Pikachu", &["Ally Switch"])],
            vec![mon("Snorlax", &["Iron Defense"])],
        ],
        script: repeat(6, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn after_you_and_quash_move_the_targets_action() {
    // Both Snorlax set the weather at the same speed, so whoever goes last decides it, and
    // Kommo-o's Flamethrower and Scald on the next turn show which. Metagross's After You sends
    // its target next; Quash sends it after every other move. Either fails on a target that
    // has already moved (Kommo-o), and in singles.
    let metagross = [0, 1, 2, 0, 1, 3, 1, 0, 2, 1, 0, 3];
    let metagross_target = [2, 2, 1, 1, -2, 1, 1, -2, 2, 2, 2, 1];
    let p1_snorlax = [0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1];
    check(Scenario {
        name: "after you and quash",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Metagross",
                    &["After You", "Quash", "Flamethrower", "Iron Defense"],
                ),
                mon("Snorlax", &["Sunny Day", "Rain Dance"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Flamethrower", "Scald"]),
                mon("Snorlax", &["Rain Dance", "Sunny Day"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(metagross[i], metagross_target[i]), mv(p1_snorlax[i], 0)),
                    doubles(
                        mv((i % 2) as u8, 1 + (i % 3 == 0) as i8),
                        mv(p1_snorlax[i], 0),
                    ),
                ]
            })
            .collect(),
    });
    check(Scenario {
        name: "after you singles",
        format: BSS,
        teams: [
            vec![mon("Metagross", &["After You", "Quash"])],
            vec![mon("Snorlax", &["Iron Defense"])],
        ],
        script: (0..4)
            .map(|i| [singles(mv((i % 2) as u8, 1)), singles(mv(0, 0))])
            .collect(),
    });
}

#[test]
fn instruct_repeats_the_targets_last_move() {
    // Pikachu instructs Kommo-o (an ally) and Metagross (a foe). Kommo-o's Ancient Power (8 PP
    // with PP Ups) runs out: instructed with 1 PP left, its own move then has none and it cannot
    // move; with none, Instruct fails. Instruct also fails with no last move and after Hyper
    // Beam (a recharge move, whether it hit or missed), and repeats Protect with its stall roll
    // and Dragon Claw at its old target. p2 mostly sets up, so everyone lasts.
    let pikachu = [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    let pikachu_target = [-2, 1, -2, -2, -2, -2, -2, -2, -2, -2, 2, 1];
    let kommo_o = [0, 0, 0, 0, 0, 0, 3, 2, 1, 1, 2, 3];
    check(Scenario {
        name: "instruct",
        format: VGC,
        teams: [
            twice(vec![
                mon("Pikachu", &["Instruct", "Thunderbolt"]),
                mon(
                    "Kommo-o",
                    &["Ancient Power", "Hyper Beam", "Protect", "Dragon Claw"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense", "Body Slam"]),
                mon("Metagross", &["Iron Defense", "Zen Headbutt"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(
                        mv(pikachu[i], pikachu_target[i]),
                        mv(kommo_o[i], 1 + (i == 10) as i8),
                    ),
                    doubles(mv((i % 4 == 3) as u8, 2), mv((i == 9) as u8, 2)),
                ]
            })
            .collect(),
    });
}

#[test]
fn milk_drink_heal_pulse_and_pollen_puff_heal_allies() {
    // Milk Drink heals the user or (in Champions) its ally; Heal Pulse heals any target, ally or
    // foe, by half rounded up; Pollen Puff heals an ally by half rounded down instead of hitting
    // it, but not from a user under Heal Block (Metagross's Psychic Noise, turns 1, 5 and 9):
    // blocked when it moves, Snorlax's Pollen Puff on its ally fails, and blocked when choosing,
    // it may only aim Pollen Puff at foes. Heal Block also stops a heal-flagged move and any
    // heal of a blocked target. Protect blocks Heal Pulse and Pollen Puff. A heal fails at full
    // HP. Salamence keeps Snorlax (odd max HP) low enough for the rounding to show. Metagross
    // now ties with Venusaur, so Psychic Noise may land before or after Venusaur moves.
    let snorlax = [2, 1, 0, 0, 1, 0, 0, 3, 2, 0, 0, 0];
    let snorlax_target = [-1, -2, 1, -2, 1, -2, 2, 1, -1, -2, 1, -2];
    let venusaur = [2, 3, 1, 1, 0, 2, 0, 3, 2, 0, 0, 3];
    let venusaur_target = [-1, 0, -1, -1, -1, 1, -1, 0, -1, -2, -1, 0];
    check(Scenario {
        name: "ally heals",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Pollen Puff", "Heal Pulse", "Milk Drink", "Body Slam"],
                ),
                mon(
                    "Venusaur",
                    &["Milk Drink", "Heal Pulse", "Pollen Puff", "Protect"],
                ),
            ]),
            twice(vec![
                mon("Salamence", &["Dragon Claw", "Iron Defense"]),
                // 10 Speed points tie Metagross with Venusaur at 100, so the end-of-move
                // `eachEvent`s draw, and a heal counted as hitting would show.
                PokemonSet {
                    stat_points: Stats {
                        spe: 10,
                        ..Stats::default()
                    },
                    ..mon("Metagross", &["Psychic Noise", "Iron Defense"])
                },
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(
                        mv(snorlax[i], snorlax_target[i]),
                        mv(venusaur[i], venusaur_target[i]),
                    ),
                    doubles(mv((i % 4 == 3) as u8, 1), mv((i % 4 != 1) as u8, 1)),
                ]
            })
            .collect(),
    });
}

#[test]
fn status_conditions_power_up_facade_hex_and_venoshock() {
    // Kommo-o burns or paralyses p1's Snorlax, whose Facade then doubles (and ignores the burn's
    // halving); Venusaur poisons and sleeps the foes, doubling Venoshock and Barb Barrage on
    // poison and Hex and Infernal Parade on any status.
    let snorlax = [0, 1, 2, 3, 0, 1, 2, 3, 0, 2, 1, 0];
    let venusaur = [0, 1, 2, 0, 1, 3, 1, 2, 0, 3, 1, 2];
    let kommo_o = [0, 2, 2, 1, 2, 2, 0, 2, 2, 1, 2, 2];
    check(Scenario {
        name: "status power",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Facade", "Hex", "Venoshock", "Infernal Parade"],
                ),
                mon(
                    "Venusaur",
                    &["Toxic", "Barb Barrage", "Sleep Powder", "Venoshock"],
                ),
            ]),
            twice(vec![
                mon("Kommo-o", &["Will-O-Wisp", "Thunder Wave", "Iron Defense"]),
                mon("Salamence", &["Dragon Claw", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(
                        mv(snorlax[i], 1 + (i % 2) as i8),
                        mv(venusaur[i], 2 - (i % 3 == 0) as i8),
                    ),
                    doubles(mv(kommo_o[i], 1), mv((i % 3 != 0) as u8, 2)),
                ]
            })
            .collect(),
    });
    // Facade only counts major statuses: confusion alone does not double it, paralysis on top
    // of confusion does.
    check(Scenario {
        name: "facade while confused",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Facade"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Venusaur", &["Confuse Ray", "Iron Defense"]),
                mon("Metagross", &["Iron Defense", "Thunder Wave"]),
            ]),
        ],
        script: (0..8)
            .map(|i| {
                [
                    doubles(mv(0, 2), mv(0, 0)),
                    doubles(mv((i % 4 != 0) as u8, 1), mv((i == 5) as u8, 1)),
                ]
            })
            .collect(),
    });
}

#[test]
fn hp_and_boosts_set_the_power_of_reversal_eruption_and_stored_power() {
    // Metagross builds Iron Defense for Stored Power and Power Trip (20 more per positive stage)
    // and uses Hard Press (power from the target's HP). Kommo-o's Eruption and Water Spout lose
    // power as Snorlax's Body Slams wear it down, Reversal and Flail gain it, and Acrobatics
    // always doubles (there are no items yet).
    let metagross = [0, 1, 0, 2, 0, 3, 1, 2, 3, 1, 2, 3];
    let kommo_o = [2, 3, 2, 3, 0, 2, 3, 2, 1, 3, 2, 3];
    check(Scenario {
        name: "hp and boost power",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Metagross",
                    &["Iron Defense", "Stored Power", "Power Trip", "Hard Press"],
                ),
                mon("Kommo-o", &["Eruption", "Water Spout", "Reversal", "Flail"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Body Slam", "Acrobatics"]),
                mon("Salamence", &["Iron Defense", "Acrobatics"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(metagross[i], 1 + (i % 2) as i8), mv(kommo_o[i], 1)),
                    doubles(mv((i % 4 == 3) as u8, 2), mv((i % 3 != 2) as u8, 1)),
                ]
            })
            .collect(),
    });
}

#[test]
fn speed_and_weight_set_the_power_of_gyro_ball_low_kick_and_heavy_slam() {
    // Gyro Ball and Electro Ball compare the users' and targets' Speed after Tailwind and
    // paralysis (and under Trick Room, which does not change the stat); Low Kick and Grass Knot
    // use the target's weight, Heavy Slam and Heat Crash the ratio of the two weights.
    let metagross = [0, 1, 2, 0, 3, 1, 0, 2, 1, 0, 3, 0];
    let pikachu = [0, 1, 2, 3, 0, 1, 2, 0, 1, 2, 0, 1];
    check(Scenario {
        name: "speed and weight power",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Metagross",
                    &["Gyro Ball", "Heavy Slam", "Heat Crash", "Trick Room"],
                ),
                mon(
                    "Pikachu",
                    &["Electro Ball", "Grass Knot", "Low Kick", "Thunder Wave"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense", "Body Slam"]),
                mon("Salamence", &["Tailwind", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(
                        mv(metagross[i], 1 + (i % 2) as i8),
                        mv(pikachu[i], 2 - (i % 2) as i8),
                    ),
                    doubles(mv((i % 4 == 3) as u8, 1), mv((i % 5 != 0) as u8, 0)),
                ]
            })
            .collect(),
    });
    // Lighter targets: Altaria (20.6 kg) and Audino (31 kg) fall in Low Kick's lower brackets,
    // and Kommo-o (78.2 kg) is 2 to 4 times their weight.
    check(Scenario {
        name: "light targets",
        format: VGC,
        teams: [
            twice(vec![
                mon("Pikachu", &["Grass Knot", "Low Kick"]),
                mon("Kommo-o", &["Low Kick", "Heavy Slam"]),
            ]),
            twice(vec![
                mon("Altaria", &["Iron Defense"]),
                mon("Audino", &["Iron Defense"]),
            ]),
        ],
        script: (0..8)
            .map(|i| {
                [
                    doubles(
                        mv((i % 2) as u8, 1 + (i % 2) as i8),
                        mv((i / 2 % 2) as u8, 2 - (i % 2) as i8),
                    ),
                    doubles(mv(0, 0), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn burning_jealousy_and_alluring_voice_punish_stats_raised_this_turn() {
    // Metagross and Venusaur raise their stats before p1's Snorlax moves: Burning Jealousy then
    // burns and Alluring Voice confuses whoever rose this turn, not last turn, nor a Metagross
    // already at +6 Defense (whose Iron Defense raises nothing).
    let metagross = [0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0];
    let venusaur = [0, 1, 0, 1, 1, 0, 0, 1, 0, 1, 0, 1];
    let snorlax = [0, 1, 0, 1, 0, 1, 0, 1, 1, 0, 1, 0];
    check(Scenario {
        name: "stats raised",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Burning Jealousy", "Alluring Voice"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense", "Zen Headbutt"]),
                mon("Venusaur", &["Growth", "Sludge Bomb"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(snorlax[i], 1 + (i % 2) as i8), mv(0, 0)),
                    doubles(mv(metagross[i], 2), mv(venusaur[i], 1)),
                ]
            })
            .collect(),
    });
}

#[test]
fn payback_and_assurance_double_on_what_the_target_did_this_turn() {
    // Payback doubles against a target that has already moved: Metagross, faster than
    // Audino, but not Snorlax, nor a Metagross that has just switched in. Assurance doubles
    // against a target hurt this turn, by Salamence's Dragon Claw first, not by last turn's.
    let audino = [0, 0, 1, 1, 0, 1, 0, 1, 0, 0, 1, 1];
    let audino_target = [1, 2, 1, 2, 1, 1, 2, 2, 1, 2, 1, 2];
    let salamence = [1, 2, 1, 0, 2, 1, 0, 1, 2, 0, 2, 1];
    let p2_left = |i: usize| match i {
        4 => SlotAction::Switch { team_index: 2 },
        8 => SlotAction::Switch { team_index: 0 },
        _ => mv((i % 2) as u8, 2),
    };
    check(Scenario {
        name: "payback and assurance",
        format: VGC,
        teams: [
            twice(vec![
                mon("Audino", &["Payback", "Assurance", "Iron Defense"]),
                mon("Salamence", &["Dragon Claw", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense", "Zen Headbutt"]),
                mon("Snorlax", &["Iron Defense", "Body Slam"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                let dragon_claw = match salamence[i] {
                    0 => mv(1, 0),
                    t => mv(0, t),
                };
                [
                    doubles(mv(audino[i], audino_target[i]), dragon_claw),
                    doubles(p2_left(i), mv((i % 3 != 0) as u8, 1 + (i % 2) as i8)),
                ]
            })
            .collect(),
    });
}

#[test]
fn avalanche_doubles_against_a_foe_that_damaged_its_user_this_turn() {
    // Avalanche moves last (priority -4) and doubles against whichever foe damaged Snorlax this
    // turn: not one that hit Kommo-o, set up, or only hit Snorlax last turn.
    let metagross = [1, 2, 0, 1, 1, 2, 0, 0, 1, 2, 1, 0];
    let kingambit = [2, 1, 1, 0, 2, 1, 2, 1, 0, 0, 1, 2];
    let attack = |t: i8| if t == 0 { mv(1, 0) } else { mv(0, t) };
    check(Scenario {
        name: "avalanche",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Avalanche"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Metagross", &["Bullet Punch", "Iron Defense"]),
                mon("Kingambit", &["Iron Head", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(0, 1 + (i % 2) as i8), mv(0, 0)),
                    doubles(attack(metagross[i]), attack(kingambit[i])),
                ]
            })
            .collect(),
    });
}

#[test]
fn lash_out_and_stomping_tantrum_double_after_drops_and_failures() {
    // Lash Out doubles on turns Salamence's Charm has lowered Kingambit's Attack. Stomping
    // Tantrum and Temper Flare double after the user's move failed last turn: a second Thunder
    // Wave, Stomping Tantrum into Flying Salamence, a second Tailwind. Not after a move Protect
    // stopped, nor after Hyper Beam's recharge turn. (Champions disables Fake Out after the
    // first turn, so it cannot fail that way.)
    let snorlax = [
        (2, 2),
        (2, 2),
        (0, 2),
        (0, 1),
        (1, 2),
        (3, 0),
        (3, 0),
        (1, 2),
        (0, 2),
        (1, 2),
        (0, 1),
        (0, 2),
    ];
    let kingambit = [
        (0, 2),
        (0, 2),
        (1, 2),
        (2, 0),
        (3, 2),
        (0, 1),
        (0, 2),
        (3, 1),
        (1, 2),
        (2, 0),
        (0, 2),
        (0, 2),
    ];
    check(Scenario {
        name: "lash out and stomping tantrum",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &[
                        "Stomping Tantrum",
                        "Temper Flare",
                        "Thunder Wave",
                        "Tailwind",
                    ],
                ),
                mon(
                    "Kingambit",
                    &["Lash Out", "Hyper Beam", "Iron Defense", "Stomping Tantrum"],
                ),
            ]),
            twice(vec![
                mon("Salamence", &["Charm", "Dragon Claw"]),
                mon("Metagross", &["Iron Defense", "Protect"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                let (s, s_target) = snorlax[i];
                let (k, k_target) = kingambit[i];
                [
                    doubles(mv(s, s_target), mv(k, k_target)),
                    doubles(
                        // Charm on Kingambit, or Dragon Claw.
                        mv(
                            (i % 2) as u8,
                            if i % 2 == 0 {
                                2
                            } else {
                                1 + (i % 3 == 0) as i8
                            },
                        ),
                        mv((i == 8) as u8, 0),
                    ),
                ]
            })
            .collect(),
    });
}

#[test]
fn rage_fist_and_last_respects_count_hits_taken_and_teammates_lost() {
    // Rage Fist gains 50 power per hit Audino takes from others' damaging moves (each hit of
    // Bullet Seed, its ally's Surf; not Charm), up to 350, and starts over when it switches out.
    let audino = |i: usize| match i {
        6 => SlotAction::Switch { team_index: 2 },
        9 => SlotAction::Switch { team_index: 0 },
        _ => mv((i % 4 == 3) as u8, 1 + i.is_multiple_of(3) as i8),
    };
    let pikachu = [0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 1, 0];
    let venusaur = [0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1];
    check(Scenario {
        name: "rage fist",
        format: VGC,
        teams: [
            twice(vec![
                mon("Audino", &["Rage Fist", "Iron Defense"]),
                mon("Pikachu", &["Surf", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Venusaur", &["Bullet Seed", "Charm"]),
                mon("Kingambit", &["Bullet Punch", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(audino(i), mv(pikachu[i], 0)),
                    doubles(mv(venusaur[i], 1), mv((i % 3 != 0) as u8, 2)),
                ]
            })
            .collect(),
    });
    // Last Respects gains 50 power per fainted teammate, as the Pikachu beside Kingambit fall.
    check(Scenario {
        name: "last respects",
        format: VGC,
        teams: [
            vec![
                mon("Kingambit", &["Last Respects", "Iron Defense"]),
                mon("Pikachu", &["Iron Defense"]),
                mon("Pikachu", &["Iron Defense"]),
                mon("Pikachu", &["Iron Defense"]),
            ],
            twice(vec![
                mon("Salamence", &["Dragon Claw"]),
                mon("Kommo-o", &["Dragon Claw"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv((i % 3 == 2) as u8, 1 + (i % 2) as i8), mv(0, 0)),
                    doubles(mv(0, 2), mv(0, 2)),
                ]
            })
            .collect(),
    });
}

#[test]
fn round_calls_the_next_round_forward_at_double_power() {
    // After the first Round of a turn, the next Round still queued, from either side, moves up to
    // go straight after it and doubles. A Round with none queued behind it changes nothing.
    let pikachu = [0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0];
    let snorlax = [0, 1, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0];
    let kommo_o = [1, 0, 0, 1, 0, 0, 0, 1, 1, 0, 1, 0];
    let metagross = [1, 1, 0, 0, 0, 1, 1, 0, 1, 0, 0, 1];
    check(Scenario {
        name: "round",
        format: VGC,
        teams: [
            twice(vec![
                mon("Pikachu", &["Round", "Iron Defense"]),
                mon("Snorlax", &["Round", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Round", "Iron Defense"]),
                mon("Metagross", &["Round", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                let t = 1 + (i % 2) as i8;
                [
                    doubles(mv(pikachu[i], t), mv(snorlax[i], 3 - t)),
                    doubles(mv(kommo_o[i], t), mv(metagross[i], 3 - t)),
                ]
            })
            .collect(),
    });
}

#[test]
fn fickle_beam_doubles_three_times_in_ten() {
    check(Scenario {
        name: "fickle beam",
        format: BSS,
        teams: [
            vec![mon("Kommo-o", &["Fickle Beam"])],
            twice(vec![mon("Snorlax", &["Iron Defense"])]),
        ],
        script: repeat(10, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn super_fang_endeavor_and_final_gambit_deal_damage_from_hp() {
    // Super Fang halves the target's HP. Endeavor cuts it down to Audino's, once Snorlax's Body
    // Slams have worn Audino down, and fails against a target with no more HP than Audino. Final
    // Gambit deals Pikachu's HP and makes it faint, unless Metagross protects.
    let audino = [
        (0, 1),
        (1, 1),
        (0, 2),
        (1, 2),
        (2, 0),
        (1, 1),
        (0, 1),
        (1, 2),
        (0, 2),
        (1, 1),
    ];
    let pikachu = [
        (1, 0),
        (0, 2),
        (1, 0),
        (0, 1),
        (1, 0),
        (0, 2),
        (1, 0),
        (0, 1),
        (1, 0),
        (0, 2),
    ];
    let metagross = [1, 0, 1, 1, 0, 1, 0, 1, 1, 0];
    check(Scenario {
        name: "hp damage",
        format: VGC,
        teams: [
            twice(vec![
                mon("Audino", &["Super Fang", "Endeavor", "Iron Defense"]),
                mon("Pikachu", &["Final Gambit", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Body Slam", "Iron Defense"]),
                mon("Metagross", &["Protect", "Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(audino[i].0, audino[i].1), mv(pikachu[i].0, pikachu[i].1)),
                    doubles(mv((i % 3 == 2) as u8, 1), mv(metagross[i], 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn counter_mirror_coat_metal_burst_and_comeuppance_hit_back() {
    // An ally's hit never counts: Mirror Coat after only Pikachu's Surf fails.
    check(Scenario {
        name: "mirror coat after an ally's hit",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Mirror Coat"]),
                mon("Pikachu", &["Surf"]),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
        ],
        script: repeat_doubles(4, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
    // Counter and Mirror Coat (priority -5) hit back at twice the damage of the last physical or
    // special hit from a foe this turn, at that foe's position whatever target was drawn; they
    // fail after only the other category, or only Pikachu's Surf from beside them. When both
    // foes hit, the later (slower) one counts.
    let snorlax = [0, 1, 0, 1, 0, 2, 1, 0, 1, 0, 0, 1];
    let salamence = [0, 1, 2, 0, 1, 0, 2, 1, 0, 0, 1, 0];
    let metagross = [0, 0, 1, 1, 2, 0, 0, 2, 1, 0, 1, 2];
    let pikachu = [1, 0, 0, 1, 1, 0, 0, 0, 1, 1, 0, 0];
    let attack = |m: u8, i: usize| {
        if m == 2 {
            mv(2, 0)
        } else {
            mv(m, 1 + (i % 4 == 3) as i8)
        }
    };
    check(Scenario {
        name: "counter and mirror coat",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Counter", "Mirror Coat", "Iron Defense"]),
                mon("Pikachu", &["Surf", "Iron Defense"]),
            ]),
            twice(vec![
                mon(
                    "Salamence",
                    &["Dragon Claw", "Flamethrower", "Iron Defense"],
                ),
                mon(
                    "Metagross",
                    &["Zen Headbutt", "Flash Cannon", "Iron Defense"],
                ),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(snorlax[i], 0), mv(pikachu[i], 0)),
                    doubles(attack(salamence[i], i), attack(metagross[i], i)),
                ]
            })
            .collect(),
    });
    // Metal Burst and Comeuppance hit back at 1.5 times the last foe hit taken, if it was this
    // turn: Salamence (faster) hits Metagross first, Snorlax (slower) only after, so a Snorlax
    // hit last turn does not count.
    let metagross = [0, 1, 0, 2, 1, 0, 1, 0, 2, 0, 1, 0];
    let salamence = [0, 2, 1, 2, 0, 0, 2, 1, 0, 2, 0, 1];
    let snorlax = [0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0];
    check(Scenario {
        name: "metal burst",
        format: VGC,
        teams: [
            twice(vec![
                mon("Metagross", &["Metal Burst", "Comeuppance", "Iron Defense"]),
                mon("Pikachu", &["Surf", "Iron Defense"]),
            ]),
            twice(vec![
                mon(
                    "Salamence",
                    &["Dragon Claw", "Flamethrower", "Iron Defense"],
                ),
                mon("Snorlax", &["Body Slam", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(metagross[i], 0), mv((i % 3 != 0) as u8, 0)),
                    doubles(attack(salamence[i], i), mv(snorlax[i], 1)),
                ]
            })
            .collect(),
    });
}

#[test]
fn freeze_dry_and_flying_press_change_type_matchups() {
    // Freeze-Dry is super effective on Water (Gyarados takes 4x), and Flying Press adds Flying's
    // matchup to Fighting's (2x on Venusaur and Kingambit, 1x on Gyarados).
    let targets = [1, 2, 1, 2, 2, 1, 1, 2, 1, 2];
    check(Scenario {
        name: "freeze-dry and flying press",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["Freeze-Dry", "Flying Press"]),
                mon("Audino", &["Freeze-Dry", "Flying Press"]),
            ]),
            vec![
                mon("Gyarados", &["Iron Defense"]),
                mon("Venusaur", &["Iron Defense"]),
                mon("Kingambit", &["Iron Defense"]),
                mon("Metagross", &["Iron Defense"]),
            ],
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(
                        mv((i % 2) as u8, targets[i]),
                        mv((i % 3 == 0) as u8, 3 - targets[i]),
                    ),
                    doubles(mv(0, 0), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn double_shock_and_burn_up_cost_their_users_a_type_until_they_switch() {
    // After Double Shock, Pikachu has no type: Double Shock fails (but not as a failed move, so
    // Stomping Tantrum does not double), Thunderbolt loses STAB, Thunder Wave paralyses it and
    // Earthquake is no longer super effective. After Burn Up, Charizard is only Flying: Burn Up
    // fails and Will-O-Wisp burns it. Switching out restores the types.
    let pikachu = |i: usize| match i {
        4 => SlotAction::Switch { team_index: 2 },
        6 => SlotAction::Switch { team_index: 0 },
        _ => mv([0, 0, 2, 0, 0, 0, 0, 1, 0, 1][i], 1 + (i % 2) as i8),
    };
    let charizard = [0, 0, 1, 2, 0, 1, 0, 2, 1, 0];
    let kommo_o = [
        (2, 0),
        (0, 1),
        (1, 2),
        (0, 1),
        (2, 0),
        (3, 1),
        (2, 0),
        (0, 1),
        (1, 2),
        (3, 1),
    ];
    check(Scenario {
        name: "double shock and burn up",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Pikachu",
                    &["Double Shock", "Thunderbolt", "Stomping Tantrum"],
                ),
                mon("Charizard", &["Burn Up", "Flamethrower", "Iron Defense"]),
            ]),
            vec![
                mon(
                    "Kommo-o",
                    &["Thunder Wave", "Will-O-Wisp", "Iron Defense", "Earthquake"],
                ),
                mon("Snorlax", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
                mon(
                    "Kommo-o",
                    &["Thunder Wave", "Will-O-Wisp", "Iron Defense", "Earthquake"],
                ),
            ],
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(pikachu(i), mv(charizard[i], 2 - (i % 2) as i8)),
                    doubles(mv(kommo_o[i].0, kommo_o[i].1), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn tri_attack_and_dire_claw_draw_one_of_three_statuses() {
    // Each secondary that triggers draws its status, even one that cannot land (a Pokémon
    // already statused, freezing an Ice type).
    check(Scenario {
        name: "random statuses",
        format: VGC,
        teams: [
            twice(vec![
                mon("Audino", &["Tri Attack"]),
                mon("Venusaur", &["Dire Claw"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                let t = 1 + (i % 2) as i8;
                [doubles(mv(0, t), mv(0, 3 - t)), doubles(mv(0, 0), mv(0, 0))]
            })
            .collect(),
    });
}

#[test]
fn shell_side_arm_picks_the_category_that_deals_more() {
    // Venusaur's Shell Side Arm is physical into Snorlax (low Defense) and special into
    // Metagross, until Iron Defense flips it; Audino's is a coin flip into another Audino (equal
    // stats). Physical makes contact (Spiky Shield hurts) and meets Reflect, not Light Screen.
    let venusaur_target = [1, 2, 1, 2, 2, 1, 1, 2, 1, 2];
    let snorlax = [0, 1, 0, 0, 2, 0, 1, 0, 0, 2];
    check(Scenario {
        name: "shell side arm",
        format: VGC,
        teams: [
            twice(vec![
                mon("Venusaur", &["Shell Side Arm"]),
                mon("Audino", &["Shell Side Arm"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense", "Spiky Shield", "Light Screen"]),
                mon("Metagross", &["Reflect", "Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(0, venusaur_target[i]), mv(0, 3 - venusaur_target[i])),
                    doubles(mv(snorlax[i], 0), mv((i % 3 != 0) as u8, 0)),
                ]
            })
            .collect(),
    });
    check(Scenario {
        name: "shell side arm tie",
        format: BSS,
        teams: [
            vec![mon("Audino", &["Shell Side Arm"])],
            twice(vec![mon("Audino", &["Iron Defense"])]),
        ],
        script: repeat(6, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn sparkling_aria_cures_the_burns_of_the_pokemon_it_hits() {
    // Snorlax burns Kommo-o and Kommo-o burns the foes; Audino's Sparkling Aria (hitting all
    // three) cures them.
    let audino = [1, 0, 1, 0, 0, 1, 0, 1, 0, 0];
    let kommo_o = [
        (0, 1),
        (0, 2),
        (1, 0),
        (0, 1),
        (1, 0),
        (0, 2),
        (1, 0),
        (0, 1),
        (0, 2),
        (1, 0),
    ];
    check(Scenario {
        name: "sparkling aria",
        format: VGC,
        teams: [
            twice(vec![
                mon("Audino", &["Sparkling Aria", "Iron Defense"]),
                mon("Kommo-o", &["Will-O-Wisp", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Will-O-Wisp", "Iron Defense"]),
                mon("Metagross", &["Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(audino[i], 0), mv(kommo_o[i].0, kommo_o[i].1)),
                    doubles(mv((i % 3 != 0) as u8, 2), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn eerie_spell_and_spite_cut_the_pp_of_the_targets_last_move() {
    // Spite cuts 4 PP and Eerie Spell 3 from the last move the target used, down to 0 at most.
    // Spite fails on a target that has not moved yet (Metagross is slower than Audino).
    let audino = [
        (0, 2),
        (0, 1),
        (1, 1),
        (0, 1),
        (1, 2),
        (1, 1),
        (0, 1),
        (0, 2),
        (1, 1),
        (0, 1),
    ];
    check(Scenario {
        name: "eerie spell and spite",
        format: VGC,
        teams: [
            twice(vec![
                mon("Audino", &["Spite", "Eerie Spell"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Hyper Beam", "Iron Defense"]),
                mon("Metagross", &["Iron Defense", "Bullet Punch"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(audino[i].0, audino[i].1), mv(0, 0)),
                    doubles(mv((i % 3 == 2) as u8, 2), mv((i % 2) as u8, 2)),
                ]
            })
            .collect(),
    });
}

#[test]
fn snipe_shot_ignores_follow_me_and_tracks_its_target_through_ally_switch() {
    // Kommo-o's Snipe Shot still hits its target when the other foe uses Follow Me (unlike
    // Salamence's Dragon Claw), and follows it when Ally Switch moves it to the other slot. Both
    // foes know the same moves, so the script holds whichever slot each is in.
    let audino = [0, 1, 2, 0, 2, 1, 0, 2, 1, 0];
    let target = [2, 2, 1, 2, 1, 2, 2, 1, 2, 2];
    check(Scenario {
        name: "snipe shot",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["Snipe Shot"]),
                mon("Salamence", &["Dragon Claw"]),
            ]),
            twice(vec![
                mon("Audino", &["Follow Me", "Ally Switch", "Iron Defense"]),
                mon("Snorlax", &["Follow Me", "Ally Switch", "Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(0, target[i]), mv(0, target[i])),
                    doubles(mv(audino[i], 0), mv(2, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn dragon_darts_hits_each_foe_once_unless_one_cannot_be_hit() {
    // Dragon Darts sends a hit to each foe, and Rage Fist counts one hit from it. A foe that
    // protects or uses Follow Me ends that: both hits go to one Snorlax, which counts two.
    let left = [
        (0, 0),
        (1, 2),
        (0, 0),
        (2, 0),
        (1, 2),
        (3, 0),
        (1, 2),
        (0, 0),
    ];
    let right = [
        (0, 0),
        (0, 0),
        (2, 0),
        (0, 0),
        (1, 2),
        (0, 0),
        (0, 0),
        (1, 2),
    ];
    check(Scenario {
        name: "dragon darts split",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Dragon Darts"]),
                mon("Metagross", &["Iron Defense"]),
            ]),
            twice(vec![
                mon(
                    "Snorlax",
                    &["Iron Defense", "Rage Fist", "Protect", "Follow Me"],
                ),
                mon(
                    "Snorlax",
                    &["Iron Defense", "Rage Fist", "Protect", "Follow Me"],
                ),
            ]),
        ],
        script: (0..8)
            .map(|i| {
                [
                    doubles(mv(0, 1 + (i % 2) as i8), mv(0, 0)),
                    doubles(mv(left[i].0, left[i].1), mv(right[i].0, right[i].1)),
                ]
            })
            .collect(),
    });
    // Fairy Gardevoir is immune, so both hits go to Snorlax (two for its Rage Fist).
    check(Scenario {
        name: "dragon darts immune",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Dragon Darts"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense", "Rage Fist"]),
                mon("Gardevoir", &["Iron Defense"]),
            ]),
        ],
        script: (0..6)
            .map(|i| {
                [
                    doubles(mv(0, 1), mv(0, 0)),
                    doubles(mv((i % 2) as u8, 2), mv(0, 0)),
                ]
            })
            .collect(),
    });
    // Aimed at Kommo-o, both hits go to it (never to the user); Water Shuriken hits 2 to 5 times.
    check(Scenario {
        name: "dragon darts at an ally",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Dragon Darts"]),
                mon("Kommo-o", &["Water Shuriken"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense"]),
                mon("Metagross", &["Iron Defense"]),
            ]),
        ],
        script: (0..6)
            .map(|i| {
                [
                    doubles(mv(0, if i % 2 == 0 { -2 } else { 1 }), mv(0, 1)),
                    doubles(mv(0, 0), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn beat_up_hits_once_per_healthy_party_member() {
    // Kingambit's Beat Up hits once for itself and once for each teammate (benched ones too)
    // that has neither fainted nor a status, in team order, each with power from that
    // teammate's base Attack. Kommo-o burns Pikachu, then knocks it out.
    let kommo_o = [
        (1, 2),
        (2, 0),
        (2, 0),
        (0, 2),
        (2, 0),
        (0, 2),
        (2, 0),
        (0, 2),
        (1, 1),
        (2, 0),
    ];
    check(Scenario {
        name: "beat up",
        format: VGC,
        teams: [
            vec![
                mon("Kingambit", &["Beat Up", "Iron Defense"]),
                mon("Pikachu", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
                mon("Metagross", &["Iron Defense"]),
            ],
            twice(vec![
                mon("Kommo-o", &["Dragon Claw", "Will-O-Wisp", "Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv((i % 4 == 3) as u8, 2), mv(0, 0)),
                    doubles(mv(kommo_o[i].0, kommo_o[i].1), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn crash_moves_and_steel_beam_cost_hp_when_they_fail() {
    // High Jump Kick and Axe Kick crash (half max HP) on a miss, into Protect or into Ghost
    // Sinistcha; Supercell Slam into Ground Camerupt. Steel Beam costs half max HP, rounded,
    // whether it hits or fails. Axe Kick's confusion lasts 3 to 5 moves.
    let left = [
        (0, 2),
        (2, 1),
        (3, 1),
        (1, 1),
        (0, 2),
        (2, 2),
        (1, 2),
        (3, 2),
        (0, 1),
        (2, 1),
    ];
    let right = [
        (1, 2),
        (0, 1),
        (2, 1),
        (1, 2),
        (3, 1),
        (0, 2),
        (2, 1),
        (1, 1),
        (0, 2),
        (1, 2),
    ];
    let sinistcha = [1, 0, 1, 1, 0, 1, 1, 0, 1, 1];
    let camerupt = [1, 1, 0, 1, 1, 0, 1, 1, 0, 1];
    // Metagross has an odd max HP (155), so the two roundings differ.
    let metagross = || {
        mon(
            "Metagross",
            &["High Jump Kick", "Axe Kick", "Supercell Slam", "Steel Beam"],
        )
    };
    check(Scenario {
        name: "crash damage",
        format: VGC,
        teams: [
            twice(vec![metagross(), metagross()]),
            twice(vec![
                mon("Sinistcha", &["Protect", "Iron Defense"]),
                mon("Camerupt", &["Protect", "Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(left[i].0, left[i].1), mv(right[i].0, right[i].1)),
                    doubles(mv(sinistcha[i], 0), mv(camerupt[i], 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn glaive_rush_leaves_its_user_open_until_its_next_move() {
    // After Glaive Rush, Salamence (faster) takes double damage from Audino and Zen Headbutt (90%
    // accurate) cannot miss it, until Salamence next tries to move: Bullet Punch's priority gets
    // in before that the next turn, Zen Headbutt does not. A Glaive Rush that Protect blocks
    // leaves no drawback.
    let salamence = [0, 1, 0, 0, 1, 0, 1, 0, 0, 1];
    let audino = [0, 0, 0, 1, 1, 2, 1, 0, 1, 0];
    check(Scenario {
        name: "glaive rush",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Glaive Rush", "Iron Defense"]),
                mon("Kommo-o", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Audino", &["Zen Headbutt", "Bullet Punch", "Protect"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                [
                    doubles(mv(salamence[i], 1), mv(0, 0)),
                    doubles(mv(audino[i], 1), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn belly_drum_and_clangorous_soul_trade_hp_for_boosts() {
    // Belly Drum halves Snorlax's HP for +6 Attack, and fails at half HP or less (after Dragon
    // Claws) or at +6.
    // Clangorous Soul takes a third for +1 to each stat, and fails at a third or less or when
    // no stat can rise.
    let snorlax = [1, 1, 1, 0, 3, 0, 0, 2, 2, 2, 1, 1];
    check(Scenario {
        name: "belly drum",
        format: BSS,
        teams: [
            twice(vec![mon(
                "Snorlax",
                &["Belly Drum", "Body Slam", "Clangorous Soul", "Recover"],
            )]),
            twice(vec![mon("Kommo-o", &["Dragon Claw", "Iron Defense"])]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    singles(mv(snorlax[i], 0)),
                    singles(mv((i % 4 == 3) as u8, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn clangorous_soul_fails_without_cost_once_every_stat_is_maxed() {
    // Venusaur's Heal Pulse and Milk Drink (on its ally) keep Kommo-o above a third while six
    // Clangorous Souls take every stat to +6. The next two fail as no stat can rise, costing no
    // HP, and count as failures: Stomping Tantrum then doubles and knocks Snorlax out. Two Body
    // Slams from Snorlax give Venusaur something to Milk Drink back; the foes' Heal Pulses on
    // each other fail at full HP.
    let kommo_o = [0, 0, 0, 0, 0, 0, 0, 0, 1];
    let venusaur = [
        (0, -1),
        (1, -1),
        (0, -1),
        (1, -1),
        (0, -1),
        (1, -1),
        (1, -2),
        (1, -2),
        (1, -2),
    ];
    check(Scenario {
        name: "clangorous soul maxed",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["Clangorous Soul", "Stomping Tantrum"]),
                mon("Venusaur", &["Heal Pulse", "Milk Drink"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Heal Pulse", "Body Slam"]),
                mon("Metagross", &["Heal Pulse"]),
            ]),
        ],
        script: (0..9)
            .map(|i| {
                let (heal, target) = venusaur[i];
                [
                    doubles(
                        mv(kommo_o[i], if kommo_o[i] == 1 { 1 } else { 0 }),
                        mv(heal, target),
                    ),
                    if (5..7).contains(&i) {
                        doubles(mv(1, 2), mv(0, -1))
                    } else {
                        doubles(mv(0, -2), mv(0, -1))
                    },
                ]
            })
            .collect(),
    });
}

#[test]
fn roost_heals_and_drops_the_flying_type_for_the_turn() {
    // Roost heals half and leaves its user without the Flying type until the turn ends, so the
    // slower Earth Power hits that turn (Talonflame super effectively, or neutrally once Burn Up
    // has left it typeless) and Dragon-type Salamence resists Thunderbolt. A Roost at full HP
    // fails and keeps the Flying type. Its volatile ends at residual order 25, apart from
    // Helping Hand's (turn 9).
    let salamence = [0, 0, 0, 1, 0, 0, 1, 0, 0, 0];
    let talonflame = [
        (0, -1),
        (2, 0),
        (0, -1),
        (2, 0),
        (1, 1),
        (2, 0),
        (0, -1),
        (2, 0),
        (0, -1),
        (2, 0),
    ];
    let earth_power = [1, 2, 1, 2, 1, 2, 2, 1, 2, 2];
    let thunderbolt = [2, 1, 1, 1, 1, 1, 1, 1, 1, 1];
    check(Scenario {
        name: "roost",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Roost", "Dragon Claw"]),
                mon("Talonflame", &["Helping Hand", "Burn Up", "Roost"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Earth Power"]),
                mon("Metagross", &["Thunderbolt"]),
            ]),
        ],
        script: (0..10)
            .map(|i| {
                let (tal, tal_target) = talonflame[i];
                [
                    doubles(mv(salamence[i], 1), mv(tal, tal_target)),
                    doubles(mv(0, earth_power[i]), mv(0, thunderbolt[i])),
                ]
            })
            .collect(),
    });
}

#[test]
fn rest_sleeps_exactly_two_turns_and_heals_fully() {
    // Rest fails at full HP; otherwise it replaces any status (Snorlax's burn or poison) with
    // exactly two turns of sleep (after Champions' sleep-length draw) and heals fully. Woken, the
    // user can Rest again at once. Electric and Misty Terrain stop grounded Snorlax resting, but
    // not Salamence.
    let snorlax = [0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0];
    let salamence = [0, 0, 0, 0, 0, 1, 1, 0, 1, 0, 0, 0];
    let metagross = [
        (1, 1),
        (0, 1),
        (2, 0),
        (1, 1),
        (0, 1),
        (3, 0),
        (1, 1),
        (0, 1),
        (0, 2),
        (0, 1),
        (1, 1),
        (0, 1),
    ];
    let kommo_o = [
        (0, 2),
        (1, 1),
        (0, 2),
        (0, 2),
        (0, 2),
        (0, 2),
        (1, 1),
        (0, 2),
        (0, 2),
        (0, 2),
        (1, 1),
        (0, 2),
    ];
    check(Scenario {
        name: "rest",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Rest", "Body Slam"]),
                mon("Salamence", &["Rest", "Dragon Claw"]),
            ]),
            twice(vec![
                mon(
                    "Metagross",
                    &[
                        "Bullet Punch",
                        "Will-O-Wisp",
                        "Electric Terrain",
                        "Misty Terrain",
                    ],
                ),
                mon("Kommo-o", &["Iron Head", "Toxic"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(mv(snorlax[i], 1), mv(salamence[i], 1)),
                    doubles(
                        mv(metagross[i].0, metagross[i].1),
                        mv(kommo_o[i].0, kommo_o[i].1),
                    ),
                ]
            })
            .collect(),
    });
}

#[test]
fn pain_split_shares_hp_and_strength_sap_heals_by_attack() {
    // Pain Split sets both Pokémon to the average of their HP (rounded down), neither above its
    // max; Protect blocks it, and it works on an ally. Strength Sap heals Venusaur by the
    // target's Attack with its stages (Swords Dance, Charm), then lowers it; at full HP it still
    // succeeds by lowering (Stomping Tantrum next turn is not doubled), and at -6 it fails.
    let venusaur = [
        (0, 1),
        (2, 1),
        (1, 2),
        (0, 1),
        (0, 1),
        (1, 1),
        (0, 1),
        (0, 1),
        (0, -2),
        (0, 1),
        (1, 1),
        (0, 1),
    ];
    let snorlax = [
        (0, 1),
        (1, 1),
        (1, 1),
        (0, -1),
        (1, 1),
        (0, 2),
        (1, 1),
        (0, 1),
        (0, 1),
        (1, 1),
        (0, -1),
        (0, 1),
    ];
    let kommo_o = [0, 1, 1, 1, 0, 1, 1, 0, 1, 1, 1, 1];
    let kommo_o_target = [0, 1, 2, 1, 0, 1, 2, 0, 1, 1, 2, 1];
    let metagross = [0, 1, 0, 1, 1, 0, 1, 1, 1, 0, 1, 1];
    let metagross_target = [1, 2, 0, 1, 1, 0, 1, 2, 1, 0, 1, 1];
    check(Scenario {
        name: "pain split and strength sap",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Venusaur",
                    &["Strength Sap", "Pain Split", "Stomping Tantrum"],
                ),
                mon("Snorlax", &["Pain Split", "Charm"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Swords Dance", "Mach Punch"]),
                mon("Metagross", &["Protect", "Bullet Punch"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                [
                    doubles(
                        mv(venusaur[i].0, venusaur[i].1),
                        mv(snorlax[i].0, snorlax[i].1),
                    ),
                    doubles(
                        mv(kommo_o[i], kommo_o_target[i]),
                        mv(metagross[i], metagross_target[i]),
                    ),
                ]
            })
            .collect(),
    });
}

#[test]
fn heal_bell_cures_the_whole_team() {
    // Heal Bell cures every Pokémon on the team, the user and the bench included, and fails if
    // none has a status (doubling Stomping Tantrum). A faster Throat Chop stops it (a sound move), and then it cannot be
    // chosen.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 1), mv(0, 2), mv(0, 2)),
        (mv(2, 2), switch_to(3), mv(1, 2), mv(0, 2)),
        (mv(0, 0), mv(0, 1), mv(0, 1), mv(1, 2)),
        (mv(0, 0), switch_to(1), mv(2, 1), mv(0, 1)),
        (mv(1, 0), mv(0, 1), mv(0, 2), mv(1, 1)),
        (mv(0, 0), mv(0, 1), mv(1, 2), mv(0, 2)),
        (mv(0, 0), mv(0, 1), mv(0, 1), mv(1, 2)),
        (mv(0, 0), mv(0, 1), mv(2, 2), mv(0, 1)),
        (mv(1, 0), mv(1, 0), mv(1, 1), mv(1, 2)),
        (mv(0, 0), mv(0, 1), mv(0, 2), mv(0, 2)),
    ];
    check(Scenario {
        name: "heal bell",
        format: VGC,
        teams: [
            twice(vec![
                mon("Venusaur", &["Heal Bell", "Protect", "Stomping Tantrum"]),
                mon("Snorlax", &["Body Slam", "Heal Bell"]),
            ]),
            twice(vec![
                mon("Metagross", &["Will-O-Wisp", "Thunder Wave", "Toxic"]),
                mon("Kommo-o", &["Throat Chop", "Hypnosis"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(venusaur, snorlax, metagross, kommo_o)| {
                [doubles(venusaur, snorlax), doubles(metagross, kommo_o)]
            })
            .collect(),
    });
}

#[test]
fn wish_heals_whoever_holds_the_position_a_turn_later() {
    // Wish heals half the wisher's max HP at the end of the next turn (residual order 4, before
    // Snorlax's burn), to whoever is in its position then: Kommo-o's wish goes to the Snorlax
    // that replaces it. A second Wish fails while one is pending (so the first is not delayed).
    // Psychic Noise's Heal Block stops the heal (and the Wish itself).
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 2)),
        (mv(0, 0), switch_to(2), mv(1, 2), mv(2, 2)),
        (mv(1, 1), mv(0, 0), mv(2, 2), mv(0, 2)),
        (mv(0, 0), mv(1, 1), mv(1, 2), mv(0, 2)),
        (mv(1, 1), mv(0, 0), mv(2, 1), mv(0, 1)),
        (mv(1, 1), mv(1, 1), mv(1, 2), mv(0, 1)),
        (mv(0, 0), mv(1, 1), mv(1, 1), mv(1, 0)),
        (mv(1, 1), mv(0, 0), mv(1, 2), mv(0, 1)),
    ];
    check(Scenario {
        name: "wish",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Wish", "Body Slam"]),
                mon("Kommo-o", &["Wish", "Iron Head"]),
            ]),
            twice(vec![
                mon(
                    "Metagross",
                    &["Will-O-Wisp", "Bullet Punch", "Psychic Noise"],
                ),
                mon("Salamence", &["Quick Attack", "Protect", "Dragon Claw"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(left, right, metagross, salamence)| {
                [doubles(left, right), doubles(metagross, salamence)]
            })
            .collect(),
    });
}

#[test]
fn healing_wish_heals_the_next_pokemon_in_its_position_that_needs_it() {
    // Venusaur faints to Healing Wish, and the burned, hurt Snorlax that replaces it is fully
    // healed and cured. The second Healing Wish's full-HP replacement leaves the wish waiting,
    // until Ally Switch brings the hurt Snorlax into the position. With the bench empty, a third
    // Healing Wish fails without fainting its user.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(2, 1), mv(2, 1), mv(0, 2), mv(1, 2)),
        (mv(0, 0), switch_to(2), mv(1, 2), mv(1, 2)),
        (mv(2, 1), mv(0, 0), mv(1, 1), mv(1, 1)),
        (mv(1, 0), mv(2, 1), mv(1, 1), mv(1, 1)),
        (mv(0, 0), mv(2, 1), mv(1, 2), mv(1, 1)),
        (mv(2, 1), mv(2, 1), mv(1, 1), mv(0, 0)),
    ];
    check(Scenario {
        name: "healing wish",
        format: VGC,
        teams: [
            twice(vec![
                mon("Venusaur", &["Healing Wish", "Ally Switch", "Body Slam"]),
                mon("Snorlax", &["Healing Wish", "Ally Switch", "Body Slam"]),
            ]),
            twice(vec![
                mon("Metagross", &["Will-O-Wisp", "Bullet Punch"]),
                mon("Kommo-o", &["Protect", "Iron Head"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(left, right, metagross, kommo_o)| {
                [doubles(left, right), doubles(metagross, kommo_o)]
            })
            .collect(),
    });
}

#[test]
fn revival_blessing_revives_a_fainted_teammate_at_half_hp() {
    // Revival Blessing fails with no one fainted. Otherwise its switch request picks a fainted
    // teammate, revived with half its HP: on the bench (turn 3), or still in its position after
    // fainting earlier in the turn (turn 5), when it switches straight back in, before
    // Metagross's Payback (not doubled against a Pokémon that has just switched in).
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(2, 1), mv(0, 0), mv(1, 0), mv(0, 1)),
        (mv(1, 0), mv(2, 2), mv(0, 2), mv(0, 2)),
        (mv(0, 0), mv(2, 1), mv(1, 0), mv(0, 2)),
        (switch_to(1), mv(2, 1), mv(0, 2), mv(0, 1)),
        (mv(2, 2), mv(0, 0), mv(0, 1), mv(1, 1)),
        (mv(2, 2), mv(1, 0), mv(1, 0), mv(0, 1)),
        (mv(2, 2), mv(2, 1), mv(0, 2), mv(1, 1)),
    ];
    check(Scenario {
        name: "revival blessing",
        format: VGC,
        teams: [
            twice(vec![
                mon("Venusaur", &["Revival Blessing", "Protect", "Slash"]),
                mon("Snorlax", &["Revival Blessing", "Protect", "Slash"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Close Combat", "Protect"]),
                mon("Metagross", &["Bullet Punch", "Payback"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(left, right, kommo_o, metagross)| {
                [doubles(left, right), doubles(kommo_o, metagross)]
            })
            .collect(),
    });
}

#[test]
fn no_retreat_raises_every_stat_once_and_traps_its_user() {
    // No Retreat gives +1 to each stat and fails if used again. Afterwards Kommo-o cannot switch
    // out, but a Ghost type (Sinistcha) still can.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0)),
        (mv(1, 0), switch_to(3)),
        (switch_to(2), mv(1, 0)),
        (mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "no retreat",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["No Retreat", "Iron Defense"]),
                mon("Sinistcha", &["No Retreat", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(left, right)| [doubles(left, right), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn sucker_punch_and_upper_hand_need_the_right_move_from_their_target() {
    // Sucker Punch works only into a damaging move still to come: not into Iron Defense or a
    // recharge turn, nor into Salamence's Quick Attack, which goes first. Upper Hand works only
    // into a damaging priority move (Extreme Speed, Quick Attack), not Protect or Dragon Claw.
    let salamence = [0, 1, 2, 0, 3, 1, 0, 3, 2, 0, 1, 3];
    let snorlax = [0, 1, 2, 3, 0, 2, 1, 0, 3, 2, 0, 1];
    check(Scenario {
        name: "sucker punch and upper hand",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kingambit", &["Sucker Punch", "Iron Defense"]),
                mon("Kommo-o", &["Upper Hand", "Iron Defense"]),
            ]),
            twice(vec![
                mon(
                    "Salamence",
                    &["Extreme Speed", "Dragon Claw", "Hyper Beam", "Quick Attack"],
                ),
                mon(
                    "Snorlax",
                    &["Body Press", "Iron Defense", "Quick Attack", "Protect"],
                ),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                let target = 1 + (i % 2) as i8;
                [
                    doubles(mv(0, target), mv(0, 3 - target)),
                    doubles(mv(salamence[i], 1 + (i / 2 % 2) as i8), mv(snorlax[i], 2)),
                ]
            })
            .collect(),
    });
}

#[test]
fn shields_punish_contact_and_feint_breaks_protection() {
    // Kommo-o alternates a shield with Iron Defense (so Max mode's stall rolls do not fail):
    // Spiky Shield costs contact attackers 1/8 of their HP, King's Shield lowers their Attack and
    // lets status moves through, Baneful Bunker poisons them (Steel-type Metagross is immune).
    // Snorlax's Wide Guard and Quick Guard block first, so a shield behind them punishes no one.
    // Feint goes through protection and removes it (and Wide Guard) so later moves land, and
    // resets the stall counter only when it removed something (seen in the dump at U-turn's
    // mid-turn switch request).
    let (spiky, kings, bunker, iron) = (mv(0, 0), mv(1, 0), mv(2, 0), mv(3, 0));
    let (press, wide, quick) = (mv(0, 1), mv(1, 0), mv(2, 0));
    let (claw, swipe, feint, wisp) = (mv(0, 1), mv(1, 0), mv(2, 1), mv(3, 1));
    let (mash, bullet, uturn, quake) = (mv(0, 1), mv(1, 1), mv(2, 1), mv(3, 0));
    let script = [
        [doubles(spiky, press), doubles(claw, mash)],
        [doubles(iron, wide), doubles(swipe, quake)],
        [doubles(kings, press), doubles(claw, mash)],
        [doubles(iron, press), doubles(feint, bullet)],
        [doubles(spiky, quick), doubles(claw, bullet)],
        [doubles(iron, press), doubles(wisp, mv(0, 2))],
        [doubles(bunker, press), doubles(claw, mash)],
        [doubles(iron, wide), doubles(feint, quake)],
        [doubles(kings, press), doubles(wisp, mv(0, 2))],
        [doubles(iron, press), doubles(claw, mv(1, 2))],
        [doubles(spiky, press), doubles(feint, mash)],
        [doubles(spiky, press), doubles(claw, quake)],
        [doubles(iron, quick), doubles(claw, bullet)],
        [doubles(kings, press), doubles(feint, mash)],
        [doubles(spiky, press), doubles(claw, mash)],
        [doubles(iron, press), doubles(feint, uturn)],
    ];
    check(Scenario {
        name: "shields and feint",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Kommo-o",
                    &[
                        "Spiky Shield",
                        "King's Shield",
                        "Baneful Bunker",
                        "Iron Defense",
                    ],
                ),
                mon("Snorlax", &["Body Press", "Wide Guard", "Quick Guard"]),
            ]),
            twice(vec![
                mon(
                    "Salamence",
                    &["Dragon Claw", "Breaking Swipe", "Feint", "Will-O-Wisp"],
                ),
                mon(
                    "Metagross",
                    &["Meteor Mash", "Bullet Punch", "U-turn", "Earthquake"],
                ),
            ]),
        ],
        script: script.to_vec(),
    });
}

#[test]
fn screens_and_safeguard_protect_their_side_until_broken() {
    // Snorlax's Reflect and Light Screen cut physical and special damage (2732/4096 in doubles,
    // not on critical hits, which Min mode always rolls); Metagross's Aurora Veil fails without
    // snow and does both in it. Safeguard blocks status and confusion from any other Pokémon,
    // even Metagross's Swagger and Thunder Wave on its ally. Brick Break and Psychic Fangs remove the screens
    // before hitting, but not through Protect. Fainted Pokémon are replaced by copies.
    let (reflect, screen, safeguard, press) = (mv(0, 0), mv(1, 0), mv(2, 0), mv(3, 1));
    let (veil, swagger, protect, foe_wave) = (mv(0, 0), mv(1, -1), mv(2, 0), mv(3, 1));
    let ally_wave = mv(3, -1);
    let (brick, scales, wave, confuse) = (mv(0, 2), mv(1, 0), mv(2, 2), mv(3, 2));
    let (claw, fangs, wisp, snow) = (mv(0, 1), mv(1, 1), mv(2, 2), mv(3, 0));
    let script = [
        [doubles(reflect, veil), doubles(scales, claw)],
        [doubles(screen, foe_wave), doubles(scales, claw)],
        [doubles(safeguard, protect), doubles(wave, wisp)],
        [doubles(press, swagger), doubles(confuse, wisp)],
        [doubles(press, ally_wave), doubles(brick, snow)],
        [doubles(reflect, veil), doubles(scales, claw)],
        [doubles(screen, protect), doubles(brick, fangs)],
        [doubles(press, veil), doubles(scales, claw)],
        [doubles(reflect, foe_wave), doubles(scales, mv(0, 2))],
        [doubles(press, protect), doubles(brick, claw)],
        [doubles(screen, foe_wave), doubles(scales, claw)],
        [doubles(safeguard, swagger), doubles(confuse, wisp)],
        [doubles(press, foe_wave), doubles(scales, claw)],
        [doubles(press, foe_wave), doubles(scales, claw)],
    ];
    check(Scenario {
        name: "screens doubles",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Reflect", "Light Screen", "Safeguard", "Body Press"],
                ),
                mon(
                    "Metagross",
                    &["Aurora Veil", "Swagger", "Protect", "Thunder Wave"],
                ),
            ]),
            twice(vec![
                mon(
                    "Kommo-o",
                    &[
                        "Brick Break",
                        "Clanging Scales",
                        "Thunder Wave",
                        "Confuse Ray",
                    ],
                ),
                mon(
                    "Salamence",
                    &["Dragon Claw", "Psychic Fangs", "Will-O-Wisp", "Snowscape"],
                ),
            ]),
        ],
        script: script.to_vec(),
    });
    // In singles a screen halves damage.
    check(Scenario {
        name: "screens singles",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Reflect", "Light Screen", "Body Press"]); 2],
            vec![mon(
                "Kommo-o",
                &["Close Combat", "Clanging Scales", "Brick Break"],
            )],
        ],
        script: (0..10)
            .map(|i| {
                [
                    singles(mv([0, 1, 2, 2, 0, 2, 1, 2, 2, 2][i], 0)),
                    singles(mv([0, 1, 0, 1, 2, 0, 1, 0, 1, 0][i], 0)),
                ]
            })
            .collect(),
    });
    // Raging Bull takes a Paldean Tauros's type: Fire from the Blaze breed, super effective on
    // Metagross, whose Reflect it breaks first.
    check(Scenario {
        name: "raging bull",
        format: BSS,
        teams: [
            vec![mon("Tauros-Paldea-Blaze", &["Raging Bull", "Bulk Up"])],
            vec![mon("Metagross", &["Reflect", "Iron Defense"]); 2],
        ],
        script: (0..6)
            .map(|i| {
                [
                    singles(mv((i % 3 == 2) as u8, 0)),
                    singles(mv((i % 2) as u8, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn electric_and_misty_terrain_protect_and_power_up_grounded_pokemon() {
    // Speeds: Salamence 120, both Metagross 90 (a tie, so terrain changes' sorts draw), Snorlax
    // 50. Electric Terrain stops grounded Pokémon falling asleep (Flying-type Salamence is not
    // grounded) and powers up a grounded user's Electric moves; Rising Voltage doubles on a
    // grounded target and Terrain Pulse takes the terrain's type and doubles. Misty Terrain
    // replaces it, blocking status and confusion on grounded Pokémon and halving Dragon moves
    // against them. Using a terrain that is already up fails; each lasts 5 turns.
    let metagross = [
        (0, 0),
        (1, 2),
        (3, 2),
        (0, 0),
        (2, 0),
        (3, 1),
        (1, 2),
        (3, 2),
        (2, 0),
        (3, 1),
        (0, 0),
        (1, 2),
    ];
    let snorlax = [
        (0, 2),
        (0, 1),
        (1, 2),
        (2, 1),
        (2, 2),
        (1, 2),
        (0, 1),
        (3, 2),
        (1, 1),
        (0, 2),
        (3, 1),
        (0, 2),
    ];
    let salamence = [
        (0, 0),
        (0, 0),
        (1, 2),
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 0),
        (1, 1),
        (0, 0),
    ];
    let foe_metagross = [
        (0, 1),
        (1, 0),
        (0, 1),
        (1, 0),
        (0, 2),
        (0, 1),
        (1, 0),
        (0, 1),
        (1, 0),
        (0, 2),
        (1, 0),
        (0, 1),
    ];
    check(Scenario {
        name: "electric and misty terrain",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Metagross",
                    &[
                        "Electric Terrain",
                        "Rising Voltage",
                        "Misty Terrain",
                        "Terrain Pulse",
                    ],
                ),
                mon(
                    "Snorlax",
                    &["Hypnosis", "Confuse Ray", "Will-O-Wisp", "Body Press"],
                ),
            ]),
            twice(vec![
                mon("Salamence", &["Breaking Swipe", "Extreme Speed"]),
                mon("Metagross", &["Bullet Punch", "Iron Defense"]),
            ]),
        ],
        script: (0..12)
            .map(|i| {
                let m = |(index, target): (u8, i8)| mv(index, target);
                [
                    doubles(m(metagross[i]), m(snorlax[i])),
                    doubles(m(salamence[i]), m(foe_metagross[i])),
                ]
            })
            .collect(),
    });
}

#[test]
fn grassy_and_psychic_terrain_and_the_moves_that_use_them() {
    // Speeds: Salamence 120, Venusaur 100, both Metagross 90 (a tie). Grassy Terrain heals
    // grounded Pokémon at the end of each turn, powers up Grass moves, halves Earthquake on
    // grounded targets and gives Grassy Glide +1 priority (so Quick Guard blocks it). Psychic
    // Terrain blocks priority moves aimed at grounded foes (not allies or Salamence) and makes
    // Expanding Force a stronger spread move. Steel Roller fails without a terrain and ends it;
    // Ice Spinner ends it too.
    let venusaur = [
        (3, 1),
        (0, 0),
        (1, 2),
        (1, 2),
        (0, 0),
        (3, 2),
        (2, 0),
        (1, 2),
        (3, 1),
        (2, 0),
        (0, 0),
        (3, 1),
        (1, 2),
    ];
    let metagross = [
        (1, 2),
        (2, 0),
        (3, 1),
        (2, 0),
        (3, 2),
        (2, 0),
        (0, 1),
        (3, -1),
        (0, 1),
        (1, 1),
        (2, 0),
        (3, 2),
        (1, 1),
    ];
    let salamence = [
        (2, 1),
        (2, 2),
        (2, 1),
        (3, 0),
        (0, 1),
        (2, 2),
        (0, 1),
        (0, 1),
        (0, 2),
        (0, 1),
        (1, 1),
        (1, 2),
        (2, 1),
    ];
    let foe_metagross = [
        (2, 0),
        (0, 1),
        (3, 0),
        (1, 0),
        (2, 0),
        (0, 2),
        (0, 1),
        (0, 2),
        (3, 0),
        (1, 0),
        (2, 0),
        (3, 0),
        (0, 1),
    ];
    check(Scenario {
        name: "grassy and psychic terrain",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Venusaur",
                    &[
                        "Grassy Terrain",
                        "Grassy Glide",
                        "Psychic Terrain",
                        "Giga Drain",
                    ],
                ),
                mon(
                    "Metagross",
                    &[
                        "Expanding Force",
                        "Steel Roller",
                        "Earthquake",
                        "Bullet Punch",
                    ],
                ),
            ]),
            twice(vec![
                mon(
                    "Salamence",
                    &["Extreme Speed", "Ice Spinner", "Dragon Claw", "Quick Guard"],
                ),
                mon(
                    "Metagross",
                    &[
                        "Quick Attack",
                        "Clanging Scales",
                        "Iron Defense",
                        "Earthquake",
                    ],
                ),
            ]),
        ],
        script: (0..13)
            .map(|i| {
                let m = |(index, target): (u8, i8)| mv(index, target);
                [
                    doubles(m(venusaur[i]), m(metagross[i])),
                    doubles(m(salamence[i]), m(foe_metagross[i])),
                ]
            })
            .collect(),
    });
}

/// Singles turns from pairs of move indexes (no targets).
fn singles_turns(pairs: &[(u8, u8)]) -> Vec<[Choice; 2]> {
    pairs
        .iter()
        .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
        .collect()
}

#[test]
fn taunt_lasts_three_turns_and_one_more_after_the_target_has_moved() {
    // Sableye (slow) taunts Salamence after Salamence has moved on turn 2: 4 turns, not 3, as
    // Salamence has been out for a turn. Dragon Dance and Recover are then missing from its choices.
    check(Scenario {
        name: "taunt after the target moved",
        format: BSS,
        teams: [
            twice(vec![mon("Sableye", &["Recover", "Taunt", "Drain Punch"])]),
            twice(vec![mon(
                "Salamence",
                &["Dragon Claw", "Dragon Dance", "Recover", "Protect"],
            )]),
        ],
        script: singles_turns(&[
            (0, 1),
            (1, 1),
            (0, 1),
            (0, 2),
            (0, 1),
            (0, 1),
            (0, 2),
            (0, 1),
        ]),
    });
}

#[test]
fn taunt_stops_a_queued_status_move_and_can_leave_only_struggle() {
    // Alakazam (fast) taunts Snorlax on turn 1, as it chooses Iron Defense ("cant"). With only
    // status moves, Snorlax then has to Struggle for the rest of the 3 turns.
    check(Scenario {
        name: "taunt before the target moves",
        format: BSS,
        teams: [
            twice(vec![mon(
                "Alakazam",
                &["Taunt", "Recover", "Encore", "Disable"],
            )]),
            twice(vec![mon("Snorlax", &["Iron Defense", "Recover"])]),
        ],
        // Turns 3 and 4: neither Encore nor Disable can target the Struggle Snorlax last used.
        script: singles_turns(&[
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (1, 1),
            (0, 1),
            (1, 0),
            (1, 1),
        ]),
    });
}

#[test]
fn encore_locks_the_target_into_its_last_move_and_changes_its_queued_move() {
    // Alakazam (fast) encores Snorlax: it fails before Snorlax has moved or while already active,
    // and swaps Snorlax's queued Iron Defense for Body Press (turn 2) or Recover (turn 6).
    check(Scenario {
        name: "encore swaps the queued move",
        format: BSS,
        teams: [
            twice(vec![mon("Alakazam", &["Encore", "Recover"])]),
            twice(vec![mon(
                "Snorlax",
                &["Body Press", "Iron Defense", "Recover"],
            )]),
        ],
        script: singles_turns(&[
            (0, 0),
            (0, 1),
            (1, 1),
            (0, 0),
            (1, 2),
            (0, 1),
            (1, 0),
            (1, 0),
            (0, 0),
            (1, 1),
        ]),
    });
}

#[test]
fn encore_lasts_a_turn_longer_on_a_target_that_has_moved_and_fails_on_itself() {
    // Turn 1: Sableye's Encore fails against Alakazam's Encore (`failencore`), and Alakazam's
    // against a Sableye that has not moved yet. Turn 4: Sableye (slow) encores Alakazam after
    // it moved, for 4 turns.
    check(Scenario {
        name: "encore on a target that moved",
        format: BSS,
        teams: [
            twice(vec![mon("Sableye", &["Encore", "Recover"])]),
            twice(vec![mon("Alakazam", &["Encore", "Recover", "Drain Punch"])]),
        ],
        script: singles_turns(&[
            (0, 0),
            (1, 0),
            (1, 1),
            (0, 1),
            (1, 1),
            (1, 2),
            (1, 1),
            (1, 1),
            (1, 1),
        ]),
    });
}

#[test]
fn encore_ends_when_the_move_runs_out_of_pp_and_fails_without_pp() {
    // Snorlax uses Recover (8 PP) down to 1 PP. Sableye (faster) encores it, it uses the last PP,
    // and the encore ends at once. A second Encore then fails: no PP left.
    let mut turns = vec![(0, 0); 7];
    turns.extend([(1, 0), (1, 0), (0, 1)]);
    check(Scenario {
        name: "encore and pp",
        format: BSS,
        teams: [
            twice(vec![mon("Sableye", &["Recover", "Encore"])]),
            twice(vec![mon("Snorlax", &["Recover", "Body Press"])]),
        ],
        script: singles_turns(&turns),
    });
}

#[test]
fn disable_blocks_the_targets_last_move_for_five_turns() {
    // Alakazam (fast) disables Snorlax: it fails with no last move (turn 1), then catches a
    // queued Body Press ("cant", turn 2, lasting 4 turns since Snorlax has yet to move), fails
    // while active, and later hits Iron Defense.
    check(Scenario {
        name: "disable",
        format: BSS,
        teams: [
            twice(vec![mon("Alakazam", &["Disable", "Recover"])]),
            twice(vec![mon(
                "Snorlax",
                &["Body Press", "Iron Defense", "Recover"],
            )]),
        ],
        script: singles_turns(&[
            (0, 0),
            (0, 0),
            (1, 1),
            (0, 0),
            (1, 1),
            (1, 1),
            (0, 1),
            (1, 1),
            (1, 2),
        ]),
    });
}

#[test]
fn disable_fails_on_struggle_and_leaves_a_lone_move_disabled() {
    // Snorlax's only move gets disabled, so it Struggles; Disable cannot target Struggle.
    check(Scenario {
        name: "disable and struggle",
        format: BSS,
        teams: [
            twice(vec![mon("Alakazam", &["Disable", "Recover"])]),
            twice(vec![mon("Snorlax", &["Recover"])]),
        ],
        script: singles_turns(&[(0, 0), (0, 0), (1, 0), (0, 0), (1, 0), (0, 0), (0, 0)]),
    });
}

#[test]
fn torment_forbids_repeating_the_last_move_but_not_after_struggle() {
    // Snorlax alternates its two moves; the one with a single move alternates with Struggle.
    check(Scenario {
        name: "torment",
        format: BSS,
        teams: [
            twice(vec![mon("Sableye", &["Torment", "Recover"])]),
            twice(vec![mon("Snorlax", &["Body Press", "Iron Defense"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (0, 0), (1, 1), (1, 0), (1, 0), (1, 1)]),
    });
    check(Scenario {
        name: "torment and struggle",
        format: BSS,
        teams: [
            twice(vec![mon("Sableye", &["Torment", "Recover"])]),
            twice(vec![mon("Snorlax", &["Body Press"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (0, 0), (1, 0), (1, 0), (1, 0)]),
    });
}

#[test]
fn imprison_stops_foes_using_moves_the_user_knows() {
    // Two imprisoning Sableye (equal speeds, so their handlers tie and shuffle) shut Snorlax out
    // of Recover and Protect, even after they were chosen (turn 1); the second Snorlax knows
    // nothing else and Struggles. A second Imprison fails.
    let (imprison, recover, protect, punch) = (mv(0, 0), mv(1, 0), mv(2, 0), mv(3, 1));
    let (press, heal) = (mv(0, 1), mv(0, 0));
    let sableye = || {
        mon(
            "Sableye",
            &["Imprison", "Recover", "Protect", "Drain Punch"],
        )
    };
    let script = [
        [doubles(imprison, imprison), doubles(mv(1, 0), heal)],
        [doubles(imprison, recover), doubles(press, press)],
        [doubles(punch, recover), doubles(press, press)],
        [doubles(protect, punch), doubles(press, heal)],
        [doubles(recover, recover), doubles(press, press)],
    ];
    check(Scenario {
        name: "imprison",
        format: VGC,
        teams: [
            twice(vec![sableye(), sableye()]),
            twice(vec![
                mon(
                    "Snorlax",
                    &["Dragon Claw", "Recover", "Protect", "Drain Punch"],
                ),
                mon("Snorlax", &["Recover", "Protect"]),
            ]),
        ],
        script: script.to_vec(),
    });
}

#[test]
fn throat_chop_and_psychic_noise_cut_off_sound_and_healing_moves_for_two_turns() {
    // Kommo-o's Throat Chop and Metagross's Psychic Noise (heal block) both land on one Snorlax,
    // so its queued Hyper Voice is stopped by whichever handler the tie puts first. Both last
    // 2 turns and are not refreshed by a second hit; Recover and Hyper Voice are then
    // unavailable.
    let (chop, noise, voice, recover, press) = (mv(0, 1), mv(0, 1), mv(0, 0), mv(1, 0), mv(2, 1));
    let script = [
        [doubles(chop, noise), doubles(voice, recover)],
        [doubles(chop, noise), doubles(voice, voice)],
        [doubles(mv(0, 2), mv(0, 2)), doubles(recover, recover)],
        [doubles(mv(3, 0), mv(3, 1)), doubles(press, voice)],
        [doubles(mv(3, 0), mv(3, 1)), doubles(recover, recover)],
    ];
    check(Scenario {
        name: "throat chop and psychic noise",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Kommo-o",
                    &["Throat Chop", "Protect", "Iron Defense", "Hyper Voice"],
                ),
                mon(
                    "Metagross",
                    &["Psychic Noise", "Iron Defense", "Protect", "Meteor Mash"],
                ),
            ]),
            twice(vec![
                mon(
                    "Snorlax",
                    &["Hyper Voice", "Recover", "Body Press", "Protect"],
                ),
                mon(
                    "Snorlax",
                    &["Hyper Voice", "Recover", "Body Press", "Protect"],
                ),
            ]),
        ],
        script: script.to_vec(),
    });
}

#[test]
fn imprisoners_of_different_speeds_sort_without_ties() {
    // Sableye (50) and Alakazam (120) both imprison: unlike two equal speeds, no shuffle.
    let (imprison, recover, protect) = (mv(0, 0), mv(1, 0), mv(2, 0));
    let (press, heal) = (mv(0, 1), mv(1, 0));
    let script = [
        [doubles(imprison, imprison), doubles(heal, heal)],
        [doubles(recover, protect), doubles(press, press)],
        [doubles(imprison, recover), doubles(press, heal)],
        [doubles(recover, recover), doubles(press, press)],
    ];
    check(Scenario {
        name: "imprison at different speeds",
        format: VGC,
        teams: [
            twice(vec![
                mon("Sableye", &["Imprison", "Recover", "Protect"]),
                mon("Alakazam", &["Imprison", "Recover", "Protect"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Dragon Claw", "Recover", "Protect"]),
                mon("Snorlax", &["Dragon Claw", "Recover", "Protect"]),
            ]),
        ],
        script: script.to_vec(),
    });
}

#[test]
fn several_restrictions_expire_in_residual_order() {
    // Snorlax A is taunted, disabled and throat-chopped, B encored and heal-blocked, all with
    // the same speed: each kind has its own residual order, so nothing ties and shuffles, and
    // on turn 2 A's queued Body Press is stopped by Disable (priority 7) ahead of Taunt (5).
    let (body, recover) = (mv(0, 1), mv(1, 0));
    let script = [
        [doubles(mv(0, 1), mv(3, 2)), doubles(body, body)],
        [doubles(mv(2, 1), mv(2, 2)), doubles(body, recover)],
        [doubles(mv(3, 1), mv(0, 2)), doubles(body, body)],
        [doubles(mv(0, 1), mv(1, 2)), doubles(body, body)],
        [doubles(mv(0, 1), mv(1, 2)), doubles(body, body)],
    ];
    check(Scenario {
        name: "restrictions in residual order",
        format: VGC,
        teams: [
            twice(vec![
                mon("Sableye", &["Taunt", "Encore", "Disable", "Throat Chop"]),
                mon(
                    "Gardevoir",
                    &["Psychic Noise", "Taunt", "Encore", "Disable"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Body Press", "Recover", "Protect"]),
                mon("Snorlax", &["Body Press", "Recover", "Protect"]),
            ]),
        ],
        script: script.to_vec(),
    });
}

#[test]
fn taunt_on_a_pokemon_that_just_switched_in_gets_no_extra_turn() {
    // Snorlax switches in ahead of Alakazam's Taunt: it has not been out a turn, so 3 turns.
    let mut script = vec![[
        singles(mv(0, 0)),
        singles(SlotAction::Switch { team_index: 1 }),
    ]];
    script.extend(singles_turns(&[(1, 0), (1, 1), (1, 0), (1, 1)]));
    check(Scenario {
        name: "taunt after a switch",
        format: BSS,
        teams: [
            twice(vec![mon("Alakazam", &["Taunt", "Recover"])]),
            twice(vec![
                mon("Snorlax", &["Iron Defense", "Recover"]),
                mon("Snorlax", &["Iron Defense", "Recover"]),
            ]),
        ],
        script,
    });
}

#[test]
fn disable_fails_when_the_last_move_has_no_pp_left() {
    // Snorlax uses its 8 Recover PP; Sableye's Disable then fails on it.
    let mut turns = vec![(0, 0); 8];
    turns.extend([(2, 0), (0, 1)]);
    check(Scenario {
        name: "disable and pp",
        format: BSS,
        teams: [
            twice(vec![mon("Sableye", &["Recover", "Encore", "Disable"])]),
            twice(vec![mon("Snorlax", &["Recover", "Body Press"])]),
        ],
        script: singles_turns(&turns),
    });
}

#[test]
fn leech_seed_feeds_whoever_holds_the_seeders_position() {
    // Snorlax seeds Metagross; Kommo-o's seed fails on Grass-type Venusaur, and its second one
    // on the seeded Metagross (it would move the seed to Kommo-o's position). Venusaur seeds
    // Kommo-o. Each turn's end drains 1/8 of the seeded Pokémon's max HP into the Pokémon in
    // the seeder's position: not into Snorlax under Psychic Noise's Heal Block (the drain still
    // happens), but into the Snorlax that replaces it. A seed leaves with its Pokémon.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 1), mv(2, 2)),
        (mv(1, 2), mv(0, 1), mv(1, 1), mv(1, 1)),
        (switch_to(2), mv(1, 2), mv(0, 1), mv(1, 2)),
        (mv(1, 2), mv(2, 0), switch_to(2), mv(2, 1)),
        (mv(0, 1), mv(1, 1), mv(0, 2), mv(1, 1)),
        (mv(1, 1), mv(1, 2), mv(0, 1), mv(1, 2)),
    ];
    check(Scenario {
        name: "leech seed",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Leech Seed", "Slash", "Protect"]),
                mon("Kommo-o", &["Leech Seed", "Close Combat", "Protect"]),
            ]),
            twice(vec![
                mon("Metagross", &["Bullet Punch", "Psychic Noise", "Protect"]),
                mon("Venusaur", &["Protect", "Sludge Bomb", "Leech Seed"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(snorlax, kommo_o, metagross, venusaur)| {
                [doubles(snorlax, kommo_o), doubles(metagross, venusaur)]
            })
            .collect(),
    });
}

#[test]
fn aqua_ring_and_ingrain_heal_before_leech_seed_drains() {
    // Salamence, seeded at full HP with Aqua Ring and Ingrain up, heals nothing at the end of
    // the turn: both heals (orders 6 and 7) fail before the drain (order 8). A second Aqua Ring
    // or Ingrain fails, which doubles Stomping Tantrum the next turn. Ingrain heals 1/16, grounds
    // Flying-type Salamence for Earthquake, keeps its Pokémon in against Dragon Tail, and traps:
    // the scripted switches are refused (both use Ingrain instead).
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(1, 0), mv(3, 0), mv(0, 2)),
        (mv(1, 0), mv(0, 0), mv(2, 0), mv(0, 1)),
        (mv(1, 0), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(2, 1), mv(2, 1), mv(1, 2), mv(2, 2)),
        (switch_to(2), switch_to(3), mv(1, 1), mv(1, 0)),
        (mv(2, 1), mv(2, 1), mv(0, 0), mv(2, 1)),
    ];
    check(Scenario {
        name: "ingrain",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Ingrain", "Aqua Ring", "Stomping Tantrum"]),
                mon("Snorlax", &["Ingrain", "Aqua Ring", "Stomping Tantrum"]),
            ]),
            twice(vec![
                mon(
                    "Garchomp",
                    &["Earthquake", "Dragon Tail", "Protect", "Iron Defense"],
                ),
                mon("Venusaur", &["Leech Seed", "Protect", "Sludge Bomb"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(salamence, snorlax, garchomp, venusaur)| {
                [doubles(salamence, snorlax), doubles(garchomp, venusaur)]
            })
            .collect(),
    });
}

#[test]
fn curse_costs_a_ghost_half_its_hp_and_raises_anyone_elses_stats() {
    // Gengar's Curse goes through Protect, but Follow Me draws it to Clefable, which then loses
    // 1/4 of its max HP each turn; a second Curse on it fails without costing HP. Aimed at its
    // ally, it goes at a random foe instead, and its cost knocks out the weakened Gengar.
    // Snorlax's Curse takes no target and is not drawn: -1 Speed, +1 Attack and Defense, until
    // all three are maxed and it fails (Stomping Tantrum then doubles).
    let turns = [
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(0, 0), mv(2, 1), mv(2, 0)),
        (mv(0, -2), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 1), mv(0, 0), mv(1, 0), mv(2, 0)),
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(2, 0)),
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(2, 0)),
        (mv(2, 1), mv(0, 0), mv(1, 0), mv(2, 0)),
        (mv(2, 1), mv(1, 1), mv(1, 0), mv(2, 0)),
    ];
    check(Scenario {
        name: "curse",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Curse", "Protect", "Shadow Ball"]),
                mon("Snorlax", &["Curse", "Stomping Tantrum"]),
            ]),
            twice(vec![
                mon("Metagross", &["Protect", "Iron Defense", "Bullet Punch"]),
                mon("Clefable", &["Follow Me", "Protect", "Calm Mind"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(gengar, snorlax, metagross, clefable)| {
                [doubles(gengar, snorlax), doubles(metagross, clefable)]
            })
            .collect(),
    });
}

#[test]
fn salt_cure_and_syrup_bomb_last_until_their_end() {
    // Salt Cure takes 1/8 of max HP from Steel-type Metagross and Water-type Gyarados each turn,
    // 1/16 from Garchomp, and does not stack. Syrup Bomb lowers Speed at each turn's end (order
    // 14, after Salt Cure's 13) three times, ends when its user switches out (Kommo-o's next one
    // then starts afresh, and a second one from Kommo-o does not restart it), and leaves with
    // its Pokémon.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(1, 2), mv(1, 0), mv(1, 1)),
        (mv(1, 1), mv(0, 2), mv(1, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 2), mv(2, 2), mv(1, 2)),
        (switch_to(2), mv(0, 1), mv(1, 0), switch_to(2)),
        (mv(0, 2), mv(0, 1), mv(2, 1), mv(1, 1)),
        (mv(1, 2), mv(1, 1), mv(2, 2), mv(1, 2)),
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(1, 1)),
    ];
    check(Scenario {
        name: "salt cure and syrup bomb",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Salt Cure", "Syrup Bomb", "Protect"]),
                mon("Kommo-o", &["Syrup Bomb", "Salt Cure", "Protect"]),
            ]),
            vec![
                mon("Metagross", &["Protect", "Iron Defense", "Bullet Punch"]),
                mon("Garchomp", &["Protect", "Dragon Claw"]),
                mon("Gyarados", &["Protect", "Aqua Tail"]),
                mon("Metagross", &["Protect", "Iron Defense", "Bullet Punch"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(snorlax, kommo_o, metagross, garchomp)| {
                [doubles(snorlax, kommo_o), doubles(metagross, garchomp)]
            })
            .collect(),
    });
}

#[test]
fn lingering_volatiles_of_equal_speed_pokemon_tie_only_at_the_same_order() {
    // Four Gengar share a speed, so end-of-turn handlers of the same order on different Gengar
    // tie (a shuffle each), and those of different orders do not: Leech Seed (8), Curse (12),
    // Salt Cure (13) and Syrup Bomb (14) on one each, then Aqua Ring (6) and Ingrain (7) on two
    // each.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(1, 2), mv(1, 1)),
        (mv(2, 0), mv(2, 0), mv(2, 0), mv(2, 0)),
        (mv(1, 2), mv(0, 1), mv(1, 1), mv(0, 2)),
        (mv(1, 2), mv(0, 1), mv(1, 1), mv(0, 2)),
        (mv(3, 0), mv(1, 1), mv(1, 1), mv(3, 0)),
        (mv(1, 1), mv(0, 2), mv(1, 2), mv(0, 1)),
    ];
    let left = mon("Gengar", &["Curse", "Salt Cure", "Aqua Ring", "Protect"]);
    let right = mon(
        "Gengar",
        &["Syrup Bomb", "Leech Seed", "Ingrain", "Protect"],
    );
    check(Scenario {
        name: "lingering ties",
        format: VGC,
        teams: [vec![left.clone(), right.clone()], vec![left, right]],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn yawn_puts_its_target_to_sleep_at_the_end_of_the_next_turn() {
    // Snorlax's Yawn makes Metagross drowsy; a second one fails (it would restart the count),
    // and Metagross falls asleep at the end of the next turn even under the Safeguard it has
    // set up since. Yawn fails on a Pokémon that has a status and is blocked by Safeguard and,
    // for grounded Pokémon, by Electric Terrain; Misty Terrain lets the Yawn through but stops
    // the sleep.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(2, 0)),
        (mv(0, 1), mv(2, 2), mv(0, 0), mv(0, 2)),
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(2, 2), mv(2, 0)),
        (mv(2, 2), mv(2, 2), mv(1, 0), mv(0, 1)),
        (mv(2, 1), mv(1, 0), mv(2, 1), mv(0, 2)),
    ];
    check(Scenario {
        name: "yawn",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Yawn", "Electric Terrain", "Body Slam"]),
                mon("Kommo-o", &["Yawn", "Protect", "Close Combat"]),
            ]),
            twice(vec![
                mon("Metagross", &["Safeguard", "Iron Defense", "Bullet Punch"]),
                mon("Venusaur", &["Yawn", "Misty Terrain", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(snorlax, kommo_o, metagross, venusaur)| {
                [doubles(snorlax, kommo_o), doubles(metagross, venusaur)]
            })
            .collect(),
    });
}

#[test]
fn perish_song_knocks_out_every_pokemon_that_hears_it_three_turns_later() {
    // Perish Song gives every active Pokémon a count of 4, down one at each turn's end, fainting
    // at 0. Switching out clears it. A second Perish Song only reaches Pokémon without one (the
    // fresh Metagross), leaving the others' counts alone, and fails if all have one (doubling
    // Clefable's Stomping Tantrum the next turn).
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 1), mv(1, 0), switch_to(2), mv(2, 2)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(0, 0)),
        (mv(2, 1), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "perish song",
        format: VGC,
        teams: [
            vec![
                mon("Gengar", &["Perish Song", "Protect", "Shadow Ball"]),
                mon("Snorlax", &["Protect", "Iron Defense"]),
                mon("Snorlax", &["Protect", "Iron Defense"]),
            ],
            vec![
                mon("Metagross", &["Protect", "Iron Defense"]),
                mon(
                    "Clefable",
                    &["Perish Song", "Calm Mind", "Stomping Tantrum"],
                ),
                mon("Metagross", &["Protect", "Iron Defense"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(gengar, snorlax, metagross, clefable)| {
                [doubles(gengar, snorlax), doubles(metagross, clefable)]
            })
            .collect(),
    });
}

#[test]
fn perish_song_faints_wait_for_the_next_end_of_turn_handler() {
    // Every Pokémon left perishes at once. The faints are only processed after the next
    // handler that runs, here Tailwind's countdown (order 26), and then the side whose Pokémon
    // fainted last (the slowest, Snorlax) wins.
    let turns = [
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(2, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "perish song draw",
        format: VGC,
        teams: [
            vec![
                mon("Gengar", &["Perish Song", "Iron Defense", "Tailwind"]),
                mon("Snorlax", &["Protect", "Iron Defense"]),
            ],
            vec![
                mon("Metagross", &["Protect", "Iron Defense"]),
                mon("Clefable", &["Protect", "Calm Mind"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(gengar, snorlax, metagross, clefable)| {
                [doubles(gengar, snorlax), doubles(metagross, clefable)]
            })
            .collect(),
    });
}

#[test]
fn destiny_bond_takes_down_the_foe_that_knocks_out_its_user() {
    // Gengar, weakened by its own Curse, uses Destiny Bond and Garchomp's Earthquake knocks it
    // out, so Garchomp faints too. The second Gengar's Destiny Bond fails used twice in a row,
    // ends when it uses another move, and does not answer its ally Snorlax's Earthquake.
    let turns = [
        (mv(1, 1), mv(2, 0), mv(2, 2), mv(1, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(2, 0), mv(2, 2), mv(1, 0)),
        (mv(1, 1), mv(2, 0), mv(2, 2), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(2, 0), mv(0, 0), mv(0, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "destiny bond",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Destiny Bond", "Curse", "Protect"]),
                mon("Snorlax", &["Earthquake", "Protect", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Garchomp", &["Earthquake", "Protect", "Dragon Claw"]),
                mon("Metagross", &["Protect", "Iron Defense", "Bullet Punch"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(gengar, snorlax, garchomp, metagross)| {
                [doubles(gengar, snorlax), doubles(garchomp, metagross)]
            })
            .collect(),
    });
}

#[test]
fn destiny_bond_on_the_last_pokemon_hands_the_win_to_the_foe() {
    // Gengar's Destiny Bond ends when it uses Curse, so Garchomp survives knocking it out. The
    // second Gengar's Curse fails on the cursed Garchomp, and its Destiny Bond takes Garchomp
    // down with it. The faint it queues makes faintMessages check for a winner (the hit loop
    // would not, its user being unhurt), and Garchomp, fainting last, wins for its side.
    check(Scenario {
        name: "destiny bond last",
        format: BSS,
        teams: [
            vec![
                mon("Gengar", &["Destiny Bond", "Curse"]),
                mon("Gengar", &["Destiny Bond", "Curse"]),
            ],
            vec![mon("Garchomp", &["Earthquake", "Protect"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn yawn_fails_on_a_drowsy_or_statused_target() {
    // A second Yawn does not restart the count, so Kommo-o falls asleep at the end of the second
    // turn; a third fails on the sleeping Kommo-o.
    check(Scenario {
        name: "yawn again",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Yawn"])],
            vec![mon("Kommo-o", &["Iron Defense"])],
        ],
        script: repeat(4, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn yawn_and_perish_song_of_equal_speed_pokemon_tie_only_at_the_same_order() {
    // Four Gengar share a speed: Perish Song's countdowns (order 24) tie with each other, and
    // Yawn's (23) on one of them does not.
    let gengar = mon("Gengar", &["Perish Song", "Yawn", "Shadow Ball", "Protect"]);
    let turns = [
        (mv(0, 0), mv(1, 1), mv(2, 1), mv(3, 0)),
        (mv(2, 2), mv(1, 2), mv(2, 1), mv(1, 1)),
        (mv(2, 1), mv(2, 2), mv(2, 2), mv(2, 1)),
    ];
    check(Scenario {
        name: "perish ties",
        format: VGC,
        teams: [
            vec![gengar.clone(), gengar.clone()],
            vec![gengar.clone(), gengar],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn terrains_block_yawn_and_its_sleep_for_grounded_pokemon_only() {
    // Misty Terrain lets Kommo-o's Yawn onto Metagross; Psychic Terrain replaces it before the
    // sleep, which then lands. Snorlax yawns its ally Kommo-o under Psychic Terrain, but the
    // Electric Terrain it sets the next turn stops that sleep, and also stops Kommo-o's Yawn on
    // Snorlax. Flying-type Salamence is not grounded: Snorlax's Yawn lands on it in Electric
    // Terrain and it falls asleep in Misty Terrain. Under Misty Terrain the allies yawn each
    // other, and fall asleep once Psychic Terrain replaces it.
    let turns = [
        (mv(0, 0), mv(2, 0)),
        (mv(1, 0), mv(0, 1)),
        (mv(3, -2), mv(1, 0)),
        (mv(2, 0), mv(1, 0)),
        (mv(3, 2), mv(0, -1)),
        (mv(0, 0), mv(1, 0)),
        (mv(3, -2), mv(0, -1)),
        (mv(1, 0), mv(1, 0)),
        (mv(3, 1), mv(1, 0)),
    ];
    check(Scenario {
        name: "yawn and terrains",
        format: VGC,
        teams: [
            vec![
                mon(
                    "Snorlax",
                    &[
                        "Misty Terrain",
                        "Psychic Terrain",
                        "Electric Terrain",
                        "Yawn",
                    ],
                ),
                mon("Kommo-o", &["Yawn", "Iron Defense", "Protect"]),
            ],
            vec![
                mon("Metagross", &["Iron Defense"]),
                mon("Salamence", &["Iron Defense"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(snorlax, kommo_o)| [doubles(snorlax, kommo_o), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn mean_look_and_jaw_lock_trap_until_either_side_of_the_link_leaves() {
    // Snorlax's Mean Look traps Metagross through Protect; Kommo-o's Block fails on Ghost-type
    // Gengar (doubling its Stomping Tantrum the next turn). Kommo-o's Jaw Lock at the already
    // trapped Metagross traps neither (Showdown fa76963dc: it fails when either side is trapped
    // or a Ghost type), so Kommo-o switches out at once. Metagross's switch is refused until
    // Snorlax leaves; Block then traps the incoming Metagross until Kommo-o leaves.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(1, 0)),
        (mv(1, 1), mv(3, -1), sw(2), mv(1, 0)),
        (mv(2, 0), mv(1, 1), mv(1, 0), mv(0, 0)),
        (mv(1, 1), sw(3), mv(1, 0), mv(2, 0)),
        (sw(2), mv(2, 0), mv(1, 0), mv(0, 0)),
        (mv(1, 1), mv(0, 1), sw(2), mv(1, 0)),
        (mv(0, 1), sw(1), mv(1, 0), mv(2, 0)),
        (mv(1, 1), mv(2, 0), sw(0), mv(1, 0)),
    ];
    check_legal(
        Scenario {
            name: "mean look",
            format: VGC,
            teams: [
                twice(vec![
                    mon("Snorlax", &["Mean Look", "Body Slam", "Protect"]),
                    mon(
                        "Kommo-o",
                        &["Block", "Jaw Lock", "Protect", "Stomping Tantrum"],
                    ),
                ]),
                twice(vec![
                    mon("Metagross", &["Protect", "Iron Defense"]),
                    mon("Gengar", &["Protect", "Iron Defense", "Calm Mind"]),
                ]),
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[
            (3, Player::P1),
            (4, Player::P1),
            (5, Player::P2),
            (6, Player::P1),
        ],
    );
}

#[test]
fn binding_moves_trap_and_hurt_for_four_or_five_turns_while_their_user_stays() {
    // Snap Trap binds Metagross, which takes 1/8 of its max HP at each turn's end (order 13)
    // and cannot switch out; Infestation binds Ghost-type Gengar, which is hurt but not trapped.
    // A second binding fails. When Snorlax leaves, Metagross is free at once, and its binding
    // ends silently at the turn's end. The new bindings run their 5 or 6 turns out.
    let sw = |team_index| SlotAction::Switch { team_index };
    let mut turns = vec![
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(1, 0)),
        (mv(2, 0), mv(2, 0), sw(2), mv(1, 0)),
        (mv(2, 0), mv(2, 0), mv(1, 0), sw(3)),
        (sw(2), mv(0, 1), mv(1, 0), mv(1, 0)),
        (mv(2, 0), mv(2, 0), sw(2), mv(1, 0)),
        (mv(0, 2), mv(0, 1), mv(1, 0), mv(1, 0)),
    ];
    turns.extend([(mv(2, 0), mv(2, 0), mv(1, 0), mv(1, 0)); 6]);
    check_legal(
        Scenario {
            name: "binding",
            format: VGC,
            teams: [
                twice(vec![
                    mon("Snorlax", &["Snap Trap", "Protect", "Iron Defense"]),
                    mon("Kommo-o", &["Infestation", "Protect", "Iron Defense"]),
                ]),
                twice(vec![
                    mon("Metagross", &["Protect", "Iron Defense"]),
                    mon("Gengar", &["Protect", "Iron Defense"]),
                ]),
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(2, Player::P2), (3, Player::P1), (4, Player::P2)],
    );
}

#[test]
fn octolock_and_fairy_lock_trap_all_but_ghost_types() {
    // Octolock traps Metagross and lowers its Defense and Special Defense each turn (order 14)
    // while Snorlax stays; it fails on Ghost-type Gengar and on a target that already has it.
    // Fairy Lock stops everyone but Ghost types switching out during the next turn, then ends.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(1, 0)),
        (mv(2, 0), mv(1, 0), sw(2), mv(1, 0)),
        (mv(0, 1), mv(1, 0), mv(1, 0), sw(3)),
        (sw(2), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), sw(2), mv(1, 0)),
        (mv(2, 0), sw(3), mv(1, 0), sw(1)),
        (mv(2, 0), sw(3), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), sw(0), mv(1, 0)),
    ];
    check_legal(
        Scenario {
            name: "octolock and fairy lock",
            format: VGC,
            teams: [
                twice(vec![
                    mon("Snorlax", &["Octolock", "Fairy Lock", "Iron Defense"]),
                    mon("Kommo-o", &["Octolock", "Iron Defense", "Protect"]),
                ]),
                twice(vec![
                    mon("Metagross", &["Protect", "Iron Defense"]),
                    mon("Gengar", &["Protect", "Iron Defense"]),
                ]),
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[
            (2, Player::P2),
            (3, Player::P1),
            (4, Player::P2),
            (5, Player::P2),
            (6, Player::P1),
        ],
    );
}

#[test]
fn several_traps_on_one_pokemon_tie_at_the_end_of_the_turn() {
    // Metagross gathers Mean Look's trap, a binding, Octolock and its own Ingrain: their
    // TrapPokemon handlers tie at each turn's end, a shuffle each time. Already trapped, its No
    // Retreat only raises its stats, so it can be used again.
    let mut script = vec![
        [singles(mv(0, 0)), singles(mv(0, 0))],
        [singles(mv(1, 0)), singles(mv(2, 0))],
        [singles(mv(2, 0)), singles(mv(2, 0))],
        [singles(mv(3, 0)), singles(mv(1, 0))],
    ];
    script.extend(repeat(4, mv(3, 0), mv(0, 0)));
    check(Scenario {
        name: "trap ties",
        format: BSS,
        teams: [
            vec![mon(
                "Snorlax",
                &["Mean Look", "Fire Spin", "Octolock", "Body Slam"],
            )],
            vec![mon("Metagross", &["Bullet Punch", "Ingrain", "No Retreat"])],
        ],
        script,
    });
}

#[test]
fn spirit_shackle_traps_the_pokemon_it_hits() {
    // Metagross, hit by Spirit Shackle, cannot switch out (the scripted switch is refused).
    let sw = SlotAction::Switch { team_index: 1 };
    check(Scenario {
        name: "spirit shackle",
        format: BSS,
        teams: [
            vec![mon("Gengar", &["Spirit Shackle", "Protect"])],
            vec![
                mon("Metagross", &["Iron Defense", "Protect"]),
                mon("Metagross", &["Iron Defense", "Protect"]),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(sw)],
            [singles(mv(1, 0)), singles(sw)],
        ],
    });
}

#[test]
fn rage_fist_keeps_the_hit_that_knocked_its_user_out() {
    // Fainting resets the hits Simisage has taken, but the knockout hit is counted afterwards:
    // revived by Revival Blessing and back in, its Rage Fist has 50 more power for it.
    let mut script = repeat(5, mv(0, 0), mv(0, 0));
    script.push([
        singles(SlotAction::Switch { team_index: 0 }),
        singles(mv(1, 0)),
    ]);
    script.extend(repeat(3, mv(0, 0), mv(1, 0)));
    check(Scenario {
        name: "rage fist revived",
        format: BSS,
        teams: [
            vec![
                mon("Simisage", &["Rage Fist"]),
                mon("Toxtricity", &["Revival Blessing", "Protect"]),
            ],
            vec![mon("Metagross", &["Iron Head", "Iron Defense"])],
        ],
        script,
    });
}

#[test]
fn power_guard_and_speed_swap_trade_stages_and_speed_with_the_target() {
    // Snorlax takes Garchomp's Swords Dance with Power Swap and Metagross's Iron Defense and
    // Calm Mind with Guard Swap (giving back its own stages), then trades its low Speed for
    // Garchomp's with Speed Swap, which changes the turn order until it switches out.
    // Topsy-Turvy fails on Metagross with no stages yet (doubling Kommo-o's Stomping Tantrum
    // the next turn), and inverts Garchomp's.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(3, 2), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(1, 1), mv(1, 0), mv(1, -1)),
        (mv(1, 1), mv(2, 1), mv(2, 2), mv(0, 0)),
        (mv(2, 2), mv(3, 0), mv(0, 0), mv(0, 0)),
        (mv(3, 1), mv(0, 2), mv(2, 1), mv(0, 0)),
        (sw(2), mv(2, 2), mv(1, 0), mv(1, 2)),
        (mv(3, 1), mv(3, 0), mv(2, 1), mv(2, 0)),
    ];
    check(Scenario {
        name: "stat swaps",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Power Swap", "Guard Swap", "Speed Swap", "Body Slam"],
                ),
                mon(
                    "Kommo-o",
                    &["Topsy-Turvy", "Stomping Tantrum", "Close Combat", "Protect"],
                ),
            ]),
            twice(vec![
                mon(
                    "Metagross",
                    &["Iron Defense", "Calm Mind", "Bullet Punch", "Protect"],
                ),
                mon("Garchomp", &["Swords Dance", "Dragon Claw", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn power_and_guard_split_average_stats_and_power_trick_swaps_attack_and_defense() {
    // Power Split gives Snorlax and Metagross, then Pikachu, the average of their Attack and
    // Special Attack (felt by Pikachu's Thunderbolt); Guard Split gives Snorlax and Pikachu the average of their Defense and
    // Special Defense (felt by Pikachu's Thunderbolt). Power Trick swaps Snorlax's Attack and
    // Defense, and again swaps them back. Switching out restores the stats.
    let sw = |team_index| SlotAction::Switch { team_index };
    let snorlax = [
        mv(0, 1),
        mv(0, 2),
        mv(1, 2),
        mv(2, 0),
        mv(3, 1),
        mv(2, 0),
        mv(2, 0),
        sw(2),
        mv(3, 1),
    ];
    let metagross = [0, 1, 1, 0, 1, 1, 0, 1, 0].map(|m| if m == 0 { mv(1, 1) } else { mv(0, 0) });
    let pikachu = [1, 0, 0, 1, 0, 1, 0, 1, 0].map(|m| if m == 0 { mv(0, 1) } else { mv(1, 0) });
    let kommo_o = [
        mv(0, 0),
        mv(1, 1),
        mv(2, 0),
        mv(1, 1),
        mv(1, 1),
        mv(2, 0),
        mv(1, 1),
        mv(1, 1),
        mv(1, 1),
    ];
    let turns: Vec<_> = (0..9)
        .map(|i| (snorlax[i], kommo_o[i], metagross[i], pikachu[i]))
        .collect();
    check(Scenario {
        name: "stat splits",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Power Split", "Guard Split", "Power Trick", "Body Slam"],
                ),
                mon("Kommo-o", &["Iron Defense", "Close Combat", "Protect"]),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense", "Bullet Punch"]),
                mon("Pikachu", &["Thunderbolt", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn haze_clear_smog_acupressure_and_fell_stinger() {
    // Acupressure raises a random stat of the user or its ally by 2 (one draw). Clear Smog
    // resets Pikachu's stages, Haze everyone's. Fell Stinger gives Kommo-o +3 Attack only
    // when its target faints.
    let turns = [
        (mv(2, -1), mv(1, -2), mv(0, 0), mv(0, 0)),
        (mv(2, -2), mv(1, -1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(0, 0), mv(1, 1), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(2, -1), mv(2, 2), mv(1, 1), mv(1, 1)),
        (mv(2, -1), mv(2, 2), mv(1, 1), mv(2, 0)),
        (mv(2, -1), mv(2, 2), mv(1, 1), mv(1, 1)),
        (mv(2, -1), mv(2, 2), mv(1, 1), mv(1, 1)),
        (mv(3, 2), mv(2, 1), mv(1, 1), mv(1, 1)),
    ];
    check(Scenario {
        name: "haze",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Haze", "Clear Smog", "Acupressure", "Body Slam"],
                ),
                mon(
                    "Kommo-o",
                    &["Swords Dance", "Acupressure", "Fell Stinger", "Protect"],
                ),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense", "Bullet Punch"]),
                mon("Pikachu", &["Nasty Plot", "Thunderbolt", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn focus_energy_dragon_cheer_and_psych_up_raise_critical_hit_odds() {
    // Snorlax's Dragon Cheer gives Dragon-type Kommo-o +2 critical-hit stages, so its Focus
    // Energy fails; Kommo-o's gives Snorlax +1, so its own Focus Energy fails. Psych Up copies
    // Garchomp's Swords Dance (and drops Snorlax's Dragon Cheer, Garchomp having none); Snorlax's
    // Focus Energy (+2) then works, and Kommo-o's Dragon Cheer fails on it. A second Psych Up
    // copies Kommo-o's stages and Dragon Cheer. The seeded runs show the critical hits.
    let p1 = [
        (mv(3, -2), mv(2, 1)),
        (mv(2, 1), mv(0, 0)),
        (mv(0, 0), mv(1, -1)),
        (mv(1, 2), mv(2, 1)),
        (mv(0, 0), mv(2, 1)),
        (mv(2, 1), mv(1, -1)),
        (mv(2, 1), mv(2, 1)),
        (mv(1, -2), mv(3, 0)),
        (mv(2, 1), mv(2, 1)),
        (mv(2, 1), mv(2, 1)),
    ];
    let garchomp = [0, 2, 0, 2, 0, 2, 0, 2, 0, 2];
    let turns: Vec<_> = (0..10)
        .map(|i| (p1[i].0, p1[i].1, mv(0, 0), mv(garchomp[i], 0)))
        .collect();
    check(Scenario {
        name: "crit stages",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Focus Energy", "Psych Up", "Body Slam", "Dragon Cheer"],
                ),
                mon(
                    "Kommo-o",
                    &["Focus Energy", "Dragon Cheer", "Close Combat", "Protect"],
                ),
            ]),
            twice(vec![
                mon("Metagross", &["Iron Defense", "Bullet Punch"]),
                mon("Garchomp", &["Swords Dance", "Dragon Claw", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn stockpile_layers_feed_spit_up_and_swallow_and_take_back_their_boosts() {
    // At +6 Defense (then Special Defense), Stockpile only raises the other, so Spit Up (200
    // power for two layers) only takes that back. Spit Up and Swallow fail without layers, and
    // a fourth Stockpile fails. Swallow heals by the layers (1/4, 1/2, all).
    let moves = [3, 3, 3, 0, 0, 1, 1, 0, 2, 2, 0, 0, 2, 0, 0, 0, 0, 2, 1];
    for booster in ["Iron Defense", "Amnesia"] {
        check(Scenario {
            name: "stockpile",
            format: BSS,
            teams: [
                vec![mon(
                    "Snorlax",
                    &["Stockpile", "Spit Up", "Swallow", booster],
                )],
                vec![mon("Metagross", &["Bullet Punch", "Iron Defense"])],
            ],
            script: moves
                .iter()
                .map(|&m| [singles(mv(m, 0)), singles(mv(0, 0))])
                .collect(),
        });
    }
}

#[test]
fn charge_electrify_and_magnet_rise() {
    // Charge doubles Pikachu's next Electric move and ends after any Electric move, even one
    // that fails (Thunderbolt at Ground-type Garchomp), but not after Protect. Magnet Rise lifts
    // Snorlax over Earthquake for 5 turns. Electrify turns Snorlax's Body Slam Electric, which
    // Garchomp is immune to; it fails on a target that has already moved.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(2, 2), mv(1, 0)),
        (mv(1, 2), mv(1, 1), mv(2, 2), mv(1, 0)),
        (mv(3, 0), mv(1, 1), mv(0, 0), mv(1, 0)),
        (mv(0, 0), mv(3, 0), mv(2, 2), mv(0, 1)),
        (mv(1, 1), mv(1, 1), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(1, 1), mv(2, 2), mv(1, 0)),
        (mv(3, 0), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(2, -2), mv(1, 1), mv(2, 2), mv(2, 1)),
        (mv(1, 2), mv(1, 2), mv(2, 2), mv(1, 0)),
    ];
    check(Scenario {
        name: "charge",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Pikachu",
                    &["Charge", "Thunderbolt", "Electrify", "Protect"],
                ),
                mon(
                    "Snorlax",
                    &["Magnet Rise", "Body Slam", "Electrify", "Protect"],
                ),
            ]),
            twice(vec![
                mon("Garchomp", &["Earthquake", "Protect", "Dragon Claw"]),
                mon("Corviknight", &["Brave Bird", "Iron Defense", "Electrify"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

/// A set with a fixed gender ("M" or "F").
fn gendered(mut set: PokemonSet, gender: &str) -> PokemonSet {
    set.gender = Some(gender.into());
    set
}

#[test]
fn minimize_lock_on_attract_and_tidy_up() {
    // Snorlax's Attract infatuates female Clefable (who then loses half her turns) but fails
    // on genderless Metagross; the infatuation ends when Snorlax switches out. Moves that stomp
    // (Body Slam, Heavy Slam) never miss a Minimized target and deal it double damage. Lock-On
    // makes the next Snorlax's Sheer Cold hit its target the next turn, through evasion. Tidy
    // Up raises Attack and Speed.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(3, 1), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(3, 2), mv(1, 0), mv(1, 1), mv(1, 0)),
        (mv(2, 1), mv(2, 0), mv(1, 1), mv(0, 1)),
        (sw(2), mv(0, 0), mv(0, 0), mv(0, 1)),
        (mv(0, 2), mv(2, 0), mv(1, 1), mv(1, 0)),
        (mv(1, 2), mv(0, 0), mv(1, 1), mv(1, 0)),
        (mv(0, 1), mv(2, 0), mv(0, 0), mv(1, 0)),
        (mv(1, 1), mv(0, 0), mv(1, 1), mv(1, 0)),
    ];
    let snorlax = gendered(
        mon(
            "Snorlax",
            &["Lock-On", "Sheer Cold", "Body Slam", "Attract"],
        ),
        "M",
    );
    let kommo_o = gendered(mon("Kommo-o", &["Tidy Up", "Minimize", "Protect"]), "M");
    check(Scenario {
        name: "minimize",
        format: VGC,
        teams: [
            twice(vec![snorlax, kommo_o]),
            twice(vec![
                gendered(mon("Clefable", &["Minimize", "Moonblast", "Protect"]), "F"),
                mon("Metagross", &["Heavy Slam", "Iron Defense"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn a_pokemon_revived_in_place_is_not_active_until_it_switches_back_in() {
    // Jolteon wishes, then knocks itself out with Final Gambit; the slower Snorlax's Revival
    // Blessing revives it while it is still in its position. It only switches back in after
    // the turn's end, when the wish runs out: not being active, it is not healed.
    let turns = [
        (mv(0, 0), mv(1, 0)),
        (mv(1, 1), mv(0, 0)),
        (mv(0, 0), mv(1, 0)),
        (mv(0, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "revived in place",
        format: VGC,
        teams: [
            vec![
                mon("Jolteon", &["Wish", "Final Gambit"]),
                mon("Snorlax", &["Revival Blessing", "Protect"]),
                mon("Snorlax", &["Protect"]),
            ],
            vec![
                mon("Metagross", &["Iron Defense"]),
                mon("Kommo-o", &["Iron Defense"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b)| [doubles(a, b), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn baton_pass_passes_stages_and_most_volatiles_to_the_replacement() {
    // Snorlax gathers Swords Dance, Kommo-o's Dragon Cheer, Leech Seed, Minimize's evasion and
    // its volatile, Gengar's Curse and Power Trick, then Baton Passes: the next Snorlax takes the
    // stages, Dragon Cheer, Leech Seed, Curse and Power Trick (swapping its own Attack and
    // Defense), but not Minimize's volatile. They pass everything back and forth
    // (Venusaur's Seed Bomb feels the passed Power Trick).
    let turns = [
        (mv(1, 0), mv(1, -1), mv(0, 1), mv(1, 0)),
        (mv(2, 0), mv(2, 0), mv(1, 0), mv(0, 1)),
        (mv(3, 0), mv(0, 0), mv(0, 1), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(2, 0), mv(2, 1), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(3, 0), mv(2, 0), mv(2, 1), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
    ];
    let snorlax = mon(
        "Snorlax",
        &["Baton Pass", "Swords Dance", "Minimize", "Power Trick"],
    );
    check(Scenario {
        name: "baton pass",
        format: VGC,
        teams: [
            vec![
                snorlax.clone(),
                mon("Kommo-o", &["Iron Defense", "Dragon Cheer", "Protect"]),
                snorlax,
            ],
            vec![
                mon("Venusaur", &["Leech Seed", "Protect", "Seed Bomb"]),
                mon("Gengar", &["Curse", "Protect"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn parting_shot_switches_out_only_if_a_stat_fell() {
    // Each Parting Shot lowers Metagross's Attack and Special Attack and switches its user out,
    // unless Protect blocks it or both stats are already at -6.
    let script = [0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0]
        .iter()
        .map(|&m| [singles(mv(0, 0)), singles(mv(m, 0))])
        .collect();
    check(Scenario {
        name: "parting shot",
        format: BSS,
        teams: [
            vec![
                mon("Snorlax", &["Parting Shot"]),
                mon("Kommo-o", &["Parting Shot"]),
            ],
            vec![mon("Metagross", &["Iron Defense", "Protect"])],
        ],
        script,
    });
}

#[test]
fn chilly_reception_starts_snow_and_switches_out() {
    // Chilly Reception's volatile, added before the turn's moves, still shows at its switch
    // request. It switches its user out even with snow already up; with no one to switch in it
    // succeeds only by starting the snow.
    check(Scenario {
        name: "chilly reception",
        format: BSS,
        teams: [
            vec![
                mon("Snorlax", &["Chilly Reception"]),
                mon("Kommo-o", &["Chilly Reception", "Protect"]),
            ],
            vec![mon("Metagross", &["Iron Defense", "Bullet Punch"])],
        ],
        script: repeat(12, mv(0, 0), mv(1, 0)),
    });
}

#[test]
fn substitute_takes_the_hits_and_blocks_status_moves() {
    // A Substitute costs a quarter of max HP and fails while one is up or at a quarter or less.
    // Damage goes to it instead (at most its HP; Double-Edge's recoil and Giga Drain's drain,
    // rounded up, follow that damage), Body Slam's paralysis and Fire Spin's binding do not get
    // through, and Will-O-Wisp fails; Hyper Voice (a sound move) goes straight through.
    // Earthquake damages the Substitutes before Venusaur, and Bullet Seed breaks one and hits
    // on. A new Substitute ends a binding.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(2, 0), mv(1, 2)),
        (mv(1, 2), mv(2, 0), mv(0, 0), mv(0, 1)),
        (mv(0, 0), mv(0, 0), mv(1, 1), mv(2, 0)),
        (mv(2, 0), mv(2, 0), mv(3, 2), mv(3, 2)),
        (mv(0, 0), mv(0, 0), mv(3, 2), mv(1, 1)),
        (mv(1, 2), mv(0, 0), mv(0, 0), mv(3, 1)),
        (mv(0, 0), mv(2, 0), mv(1, 2), mv(0, 2)),
        (mv(1, 2), mv(0, 0), mv(0, 0), mv(3, 1)),
    ];
    check(Scenario {
        name: "substitute",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Substitute", "Body Slam", "Protect"]),
                mon("Kommo-o", &["Substitute", "Protect", "Iron Defense"]),
            ]),
            twice(vec![
                mon(
                    "Garchomp",
                    &["Earthquake", "Double-Edge", "Protect", "Fire Spin"],
                ),
                mon(
                    "Venusaur",
                    &["Giga Drain", "Will-O-Wisp", "Hyper Voice", "Bullet Seed"],
                ),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn shed_tail_leaves_its_substitute_to_the_replacement() {
    // Shed Tail costs half of max HP (rounded up) for a Substitute that the replacement takes
    // over, without Snorlax's Swords Dance; it fails with a Substitute up or at half HP or
    // less. Baton Pass passes a Substitute too, and Metagross's Tidy Up clears it.
    let moves = [
        (1, 2),
        (0, 2),
        (0, 0),
        (2, 2),
        (3, 1),
        (3, 2),
        (0, 0),
        (2, 0),
        (1, 2),
        (0, 2),
    ];
    check(Scenario {
        name: "shed tail",
        format: BSS,
        teams: [
            vec![
                mon(
                    "Snorlax",
                    &["Shed Tail", "Swords Dance", "Baton Pass", "Substitute"],
                ),
                mon(
                    "Kommo-o",
                    &["Shed Tail", "Substitute", "Baton Pass", "Iron Defense"],
                ),
            ],
            vec![mon(
                "Metagross",
                &["Bullet Punch", "Tidy Up", "Iron Defense"],
            )],
        ],
        script: moves
            .iter()
            .map(|&(p1, p2)| [singles(mv(p1, 0)), singles(mv(p2, 0))])
            .collect(),
    });
}

#[test]
fn substitute_ends_a_binding_and_lets_self_boosts_and_drain_through() {
    // Snorlax's Substitute ends Fire Spin's binding. Flame Charge into it still raises
    // Garchomp's Speed (a secondary's self boost); Giga Drain into it heals half the damage the
    // Substitute took, rounded up.
    let moves = [
        (0, 0),
        (1, 1),
        (1, 2),
        (0, 2),
        (1, 2),
        (0, 1),
        (1, 2),
        (0, 2),
    ];
    check(Scenario {
        name: "substitute drain",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Substitute", "Body Slam"])],
            vec![mon(
                "Garchomp",
                &["Fire Spin", "Flame Charge", "Giga Drain"],
            )],
        ],
        script: moves
            .iter()
            .map(|&(p1, p2)| [singles(mv(p1, 0)), singles(mv(p2, 0))])
            .collect(),
    });
}

#[test]
fn fly_and_dig_charge_a_turn_hidden_then_strike() {
    // Fly and Dig charge a turn (no target choice or switch the next turn, and no PP spent on
    // it), the user out of reach: Thunderbolt and Iron Head miss, but Thunder reaches Salamence
    // in the sky and Earthquake hits Snorlax underground for double. Lock-On lets Gyarados's
    // Hurricane reach the digging Snorlax, and Lock-On itself misses it.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(1, 2), mv(0, 1)),
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 1)),
        (mv(1, 0), mv(0, 1), mv(1, 2), mv(2, 2)),
        (mv(2, 0), mv(0, 1), mv(2, 0), mv(2, 2)),
        (mv(2, 0), mv(1, 0), mv(1, 1), mv(3, 0)),
        (mv(2, 0), mv(0, 1), mv(2, 0), mv(2, 2)),
        (mv(2, 0), mv(0, 1), mv(1, 1), mv(1, 2)),
        (mv(0, 2), mv(1, 0), mv(1, 1), mv(1, 2)),
    ];
    check(Scenario {
        name: "fly and dig",
        format: VGC,
        teams: [
            twice(vec![
                mon("Salamence", &["Fly", "Protect", "Iron Defense"]),
                mon("Snorlax", &["Dig", "Protect", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Garchomp", &["Earthquake", "Iron Head", "Protect"]),
                mon("Gyarados", &["Thunder", "Hurricane", "Lock-On", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn charge_moves_follow_the_weather_and_can_be_cut_short() {
    // Solar Beam charges a turn unless in sun (and is halved in rain); Electro Shot raises
    // Special Attack and charges unless in rain; Meteor Beam raises it and charges. Paralysis
    // stopping the second turn ends the charge. Phantom Force breaks Protect.
    let moves = [
        (0, 2),
        (0, 1),
        (1, 1),
        (1, 0),
        (1, 3),
        (0, 0),
        (2, 3),
        (2, 2),
        (0, 1),
        (3, 2),
        (3, 2),
        (0, 2),
        (0, 2),
    ];
    check(Scenario {
        name: "charge moves",
        format: BSS,
        teams: [
            vec![mon(
                "Venusaur",
                &["Solar Beam", "Electro Shot", "Meteor Beam", "Phantom Force"],
            )],
            vec![
                mon(
                    "Umbreon",
                    &["Sunny Day", "Rain Dance", "Protect", "Thunder Wave"],
                ),
                mon(
                    "Umbreon",
                    &["Sunny Day", "Rain Dance", "Protect", "Thunder Wave"],
                ),
                mon(
                    "Umbreon",
                    &["Sunny Day", "Rain Dance", "Protect", "Thunder Wave"],
                ),
            ],
        ],
        script: moves
            .iter()
            .map(|&(p1, p2)| [singles(mv(p1, 0)), singles(mv(p2, 0))])
            .collect(),
    });
}

#[test]
fn a_semi_invulnerable_pokemon_escapes_terrain_and_perish_song() {
    // Underground, the hurt Snorlax gets no Grassy Terrain healing at the turn's end, and
    // Kommo-o's Perish Song misses it.
    let moves = [(1, 2), (0, 0), (0, 1), (1, 2), (1, 2), (1, 2)];
    check(Scenario {
        name: "dig terrain",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Dig", "Iron Defense"])],
            vec![mon(
                "Kommo-o",
                &["Grassy Terrain", "Perish Song", "Iron Head"],
            )],
        ],
        script: moves
            .iter()
            .map(|&(p1, p2)| [singles(mv(p1, 0)), singles(mv(p2, 0))])
            .collect(),
    });
}

#[test]
fn future_sight_hits_its_position_two_turns_later() {
    // Future Sight hits the target's position at the end of the turn after next, as its user was
    // when it hit (Alakazam has switched out by then); a second one fails while one is pending,
    // even on the turn it hits. It misses Kommo-o in the air, goes through Snorlax's Protect,
    // hits Kommo-o's Substitute, cannot touch the Umbreon that replaced Snorlax, and ends
    // Kommo-o's Endure.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 1), mv(1, 0), mv(1, 0)),
        (switch_to(2), mv(0, 2), mv(3, 0), mv(1, 0)),
        (mv(0, 1), mv(2, 0), mv(2, 2), mv(1, 0)),
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(0, 2), mv(0, 0), mv(1, 0)),
        (mv(2, 0), mv(1, 2), mv(3, 0), switch_to(2)),
        (mv(0, 1), mv(2, 0), mv(1, 0), mv(1, 0)),
        (mv(2, 0), mv(1, 2), mv(3, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 2), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "future sight",
        format: VGC,
        teams: [
            twice(vec![
                mon("Alakazam", &["Future Sight", "Psychic", "Protect"]),
                mon("Gardevoir", &["Future Sight", "Psychic", "Protect"]),
            ]),
            vec![
                mon("Kommo-o", &["Substitute", "Endure", "Fly", "Destiny Bond"]),
                mon("Snorlax", &["Protect", "Bulk Up"]),
                mon("Umbreon", &["Protect", "Bulk Up"]),
                mon("Kommo-o", &["Substitute", "Endure", "Fly", "Destiny Bond"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn future_sight_hits_without_its_user_but_not_the_user_itself() {
    // Alakazam's Future Sight hits Kommo-o after Alakazam has fainted to Healing Wish. Gardevoir's
    // aimed at its ally's position does not hit Gardevoir itself after Ally Switch takes it
    // there, nor does Snorlax's hit the fainted Gardevoir in its target position (turn 9). A
    // Future Sight knockout does not trigger Destiny Bond. Stomping Tantrum is not doubled after
    // a Future Sight is set (turns 4 and 5), only after one fails (turns 6 and 7).
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, -2), mv(0, 1), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(0, 0)),
        (mv(0, 1), mv(3, 2), mv(1, 0), mv(1, 0)),
        (mv(3, 2), mv(0, 2), mv(1, 0), mv(1, 0)),
        (mv(0, 2), mv(0, 1), mv(0, 0), switch_to(3)),
        (mv(3, 2), mv(3, 1), mv(2, 2), mv(1, 0)),
        (mv(3, 2), mv(3, 2), mv(1, 0), mv(1, 0)),
        (mv(3, 2), mv(2, 0), mv(1, 0), mv(1, 0)),
        (mv(3, 1), mv(0, 1), mv(1, 0), mv(1, 0)),
        (mv(3, 2), mv(2, 0), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "future sight user",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Gardevoir",
                    &[
                        "Future Sight",
                        "Ally Switch",
                        "Healing Wish",
                        "Stomping Tantrum",
                    ],
                ),
                mon("Alakazam", &["Future Sight", "Healing Wish", "Protect"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Destiny Bond", "Bulk Up"]),
                mon("Snorlax", &["Protect", "Bulk Up", "Future Sight"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn future_sight_goes_to_a_fainted_allys_position_and_instruct_fails_on_focus() {
    // Instruct fails on Kommo-o focusing for Focus Punch and on Snorlax heating up Beak Blast
    // (instead of repeating their last moves). Gardevoir's Future Sight aimed at Alakazam, which
    // has just fainted to Healing Wish, still goes to its position and hits its replacement.
    let turns = [
        (mv(2, 0), mv(1, 0), mv(2, 1), mv(1, 2)),
        (mv(1, 2), mv(2, 1), mv(0, 1), mv(1, 2)),
        (mv(2, 0), mv(2, 2), mv(2, 2), mv(0, 1)),
        (mv(0, 0), mv(0, -1), mv(1, 0), mv(2, 0)),
        (mv(2, 0), mv(1, 0), mv(2, 2), mv(1, 2)),
        (mv(1, 1), mv(2, 2), mv(1, 0), mv(2, 0)),
    ];
    check(Scenario {
        name: "future sight ally",
        format: VGC,
        teams: [
            twice(vec![
                mon("Alakazam", &["Healing Wish", "Psychic", "Protect"]),
                mon("Gardevoir", &["Future Sight", "Protect", "Instruct"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Focus Punch", "Protect", "Dragon Claw"]),
                mon("Snorlax", &["Beak Blast", "Body Slam", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn future_sight_hits_before_wish_and_counts_for_rage_fist() {
    // Future Sight (residual order 3) hits before Wish (order 4) heals, and counts as an attack
    // for Rage Fist.
    check(Scenario {
        name: "future sight wish",
        format: BSS,
        teams: [
            vec![mon(
                "Hippowdon",
                &["Future Sight", "Wish", "Rage Fist", "Protect"],
            )],
            vec![mon(
                "Hippowdon",
                &["Future Sight", "Wish", "Rage Fist", "Protect"],
            )],
        ],
        script: [(0, 0), (1, 3), (3, 1), (2, 2), (2, 2)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn rampaging_moves_lock_in_for_two_or_three_turns_then_confuse() {
    // Outrage, Thrash, Petal Dance and Raging Fury lock their user in for 2 or 3 turns (a draw),
    // at a random foe each turn, spending PP only on the first, then confuse it from fatigue. A
    // turn that hits nothing (Protect) does not extend it, and may end it without confusion.
    // Falling asleep (Yawn) ends it silently; Misty Terrain stops the confusion. Garchomp's
    // Charge and its rampage tie after each move.
    let turns = [
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(3, 2), mv(1, 0)),
        (mv(0, 0), mv(1, 0), mv(2, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(2, 0), mv(3, 2), mv(0, 0)),
        (mv(0, 0), mv(2, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(2, 0), mv(3, 1), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "rampage",
        format: VGC,
        teams: [
            twice(vec![
                mon("Garchomp", &["Outrage", "Charge", "Protect"]),
                mon(
                    "Kommo-o",
                    &["Thrash", "Petal Dance", "Raging Fury", "Protect"],
                ),
            ]),
            twice(vec![
                mon(
                    "Snorlax",
                    &["Yawn", "Protect", "Misty Terrain", "Body Slam"],
                ),
                mon("Metagross", &["Protect", "Iron Defense"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn uproar_wakes_everyone_and_keeps_them_awake_for_three_turns() {
    // Uproar locks its user in for 3 turns, waking every Pokémon on the field each time it is
    // used: Sleep Powder, Yawn's sleep and Rest all fail meanwhile. A second Uproar while one is going
    // just hits. Throat Chop stops Kommo-o's (it cannot use it, and it ends at the end of the
    // turn). The two Snorlax's uproars tie whenever a status is set.
    let turns = [
        (mv(2, 0), mv(0, 2), mv(1, 0), mv(3, 0)),
        (mv(0, 0), mv(0, 1), mv(0, 0), mv(2, 2)),
        (mv(0, 0), mv(0, 2), mv(2, 1), mv(1, 0)),
        (mv(0, 0), mv(2, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 2), mv(1, 0), mv(0, 0)),
        (mv(2, 0), mv(0, 1), mv(2, 2), mv(1, 0)),
        (mv(1, 0), mv(0, 2), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "uproar",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Uproar", "Rest", "Protect"]),
                mon("Lucario", &["Sleep Powder", "Throat Chop", "Protect"]),
            ]),
            twice(vec![
                mon("Kommo-o", &["Uproar", "Protect", "Yawn"]),
                mon("Snorlax", &["Uproar", "Rest", "Yawn", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn gigaton_hammer_cannot_be_chosen_twice_in_a_row() {
    // Gigaton Hammer is disabled right after it was used (even if it missed nothing but a
    // Protect), so the scripted second one falls back; after another move it is usable again.
    // With nothing else to use, the Pokémon struggles.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let p1 = [
        mv(0, 0),
        mv(0, 0),
        mv(0, 0),
        mv(1, 0),
        mv(0, 0),
        switch_to(1),
        mv(0, 0),
        mv(0, 0),
        mv(0, 0),
    ];
    let p2 = [
        mv(1, 0),
        mv(0, 0),
        mv(1, 0),
        mv(1, 0),
        mv(0, 0),
        mv(1, 0),
        mv(1, 0),
        mv(1, 0),
        mv(1, 0),
    ];
    check_legal(
        Scenario {
            name: "gigaton hammer",
            format: BSS,
            teams: [
                vec![
                    mon("Tinkaton", &["Gigaton Hammer", "Protect"]),
                    mon("Metagross", &["Gigaton Hammer"]),
                ],
                vec![mon("Snorlax", &["Protect", "Slack Off"])],
            ],
            script: p1
                .iter()
                .zip(&p2)
                .map(|(&a, &b)| [singles(a), singles(b)])
                .collect(),
        },
        &[
            (0, Player::P1),
            (2, Player::P1),
            (3, Player::P1),
            (4, Player::P1),
        ],
    );
}

#[test]
fn entry_hazards_hit_pokemon_switching_in() {
    // Stealth Rock (1/8 of max HP by Rock effectiveness: Charizard loses half), Spikes (1/8,
    // 1/6, 1/4 by layers, at most 3), Toxic Spikes (poison, badly with 2 layers) and Sticky Web
    // (-1 Speed) hit Pokémon switching in, in the order they were set; only Stealth Rock reaches
    // Charizard. Gengar absorbs Toxic Spikes, so they poison Snorlax (turn 4) only as reset to
    // 1 layer; set again to 2, Gengar absorbs them first in a double switch, being faster than
    // Garchomp, who comes in clean (turn 6), and is badly poisoned by 2 layers later (turn 9).
    // A fourth Spikes fails, so Hippowdon's Stomping Tantrum at Garchomp is doubled after it.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(0, 0), switch_to(3), mv(1, 0)),
        (mv(2, 0), mv(1, 0), mv(1, 0), switch_to(2)),
        (mv(3, 0), mv(0, 0), switch_to(0), mv(0, 0)),
        (mv(2, 0), mv(1, 0), mv(0, 0), switch_to(1)),
        (mv(1, 0), mv(0, 0), switch_to(3), switch_to(2)),
        (mv(2, 0), mv(3, 1), mv(1, 0), mv(1, 0)),
        (mv(2, 0), mv(1, 0), switch_to(0), mv(1, 0)),
        (mv(1, 0), mv(0, 0), switch_to(3), mv(1, 0)),
    ];
    check(Scenario {
        name: "hazards",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Glimmora",
                    &["Stealth Rock", "Spikes", "Toxic Spikes", "Sticky Web"],
                ),
                mon(
                    "Hippowdon",
                    &["Spikes", "Protect", "Toxic Spikes", "Stomping Tantrum"],
                ),
            ]),
            // HP and Defence points, Leftovers and a Sitrus Berry keep Snorlax (poisoned since
            // turn 4) and Garchomp (hit by the doubled Stomping Tantrum) alive through the
            // hazards to the end.
            vec![
                PokemonSet {
                    stat_points: Stats {
                        hp: 32,
                        def: 32,
                        ..Stats::default()
                    },
                    item: Some("Leftovers".into()),
                    ..mon("Snorlax", &["Protect", "Bulk Up"])
                },
                mon("Charizard", &["Protect", "Bulk Up"]),
                mon("Gengar", &["Protect", "Bulk Up"]),
                PokemonSet {
                    stat_points: Stats {
                        hp: 32,
                        def: 32,
                        ..Stats::default()
                    },
                    item: Some("Sitrus Berry".into()),
                    ..mon("Garchomp", &["Protect", "Bulk Up"])
                },
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn defog_and_rapid_spin_clear_their_own_side_too() {
    // Defog clears Reflect and Spikes from the target's side and Stealth Rock from the user's.
    // Rapid Spin frees Corviknight from Bind and clears its side.
    check(Scenario {
        name: "defog",
        format: BSS,
        teams: [
            vec![mon("Corviknight", &["Defog", "Spikes", "Rapid Spin"])],
            vec![mon("Glimmora", &["Stealth Rock", "Reflect", "Bind"])],
        ],
        script: [(1, 0), (0, 1), (1, 0), (0, 0), (1, 0), (2, 2), (1, 1)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn comeuppance_aims_at_an_older_attacker_once_the_last_has_left() {
    // Snorlax hits Pangoro after Alakazam, then switches out, which drops its hit at the end of
    // the turn: Pangoro's Comeuppance then aims at Alakazam's position (and fails, the hit not
    // being this turn's), so when Alakazam's second Protect fails and it is knocked out first,
    // it draws a random foe instead.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(2, 2), mv(0, 1), mv(0, 1)),
        (mv(1, 0), mv(1, 0), mv(1, 0), switch_to(2)),
        (mv(0, 0), mv(0, 1), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(2, 2), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(2, 2), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "comeuppance fallback",
        format: VGC,
        teams: [
            twice(vec![
                mon("Pangoro", &["Comeuppance", "Protect"]),
                mon("Garchomp", &["Crunch", "Protect", "Dragon Claw"]),
            ]),
            vec![
                mon("Alakazam", &["Energy Ball", "Protect"]),
                mon("Snorlax", &["Body Slam", "Protect"]),
                mon("Metagross", &["Bullet Punch", "Protect"]),
                mon("Gengar", &["Protect"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn replacements_switching_in_together_take_hazards_fastest_first() {
    // Both Alakazam faint to Healing Wish, and their replacements switch in together at the end
    // of the turn: Gengar, being faster, absorbs the Toxic Spikes before Garchomp would be
    // badly poisoned.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "hazard replacements",
        format: VGC,
        teams: [
            twice(vec![
                mon("Glimmora", &["Toxic Spikes", "Protect"]),
                mon("Hippowdon", &["Toxic Spikes", "Protect"]),
            ]),
            vec![
                mon("Alakazam", &["Healing Wish", "Protect"]),
                mon("Alakazam", &["Healing Wish", "Protect"]),
                mon("Gengar", &["Protect"]),
                mon("Garchomp", &["Protect"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn hazards_are_set_by_attacks_and_cleared_spun_defogged_and_swapped() {
    // Ceaseless Edge and Stone Axe set Spikes and Stealth Rock after hitting, even a Substitute.
    // Court Change swaps the sides' hazards and screens, and fails with none (so Stomping
    // Tantrum is doubled after it). Rapid Spin and Mortal Spin clear the user's side of hazards,
    // and Rapid Spin frees Excadrill of Leech Seed. Tidy Up clears hazards and
    // Substitutes. Defog lowers evasion (not behind a Substitute) and clears the target's
    // screens and hazards, the user's hazards and the terrain. Ice Spinner ends the terrain,
    // even hitting a Substitute.
    let turns = [
        (mv(0, 0), mv(0, 2), mv(1, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 2), mv(3, 0), mv(1, 2)),
        (mv(0, 0), mv(1, 1), mv(2, 0), mv(3, 0)),
        (mv(0, 0), mv(0, 1), mv(3, 0), mv(2, 0)),
        (mv(3, 1), mv(2, 2), mv(3, 0), mv(0, 0)),
        (mv(3, 1), mv(3, 2), mv(2, 0), mv(2, 0)),
        (mv(1, 0), mv(0, 1), mv(3, 0), mv(0, 0)),
        (mv(2, 0), mv(2, 2), mv(0, -2), mv(3, 0)),
        (mv(1, 0), mv(3, 2), mv(2, 0), mv(1, 1)),
        (mv(3, 2), mv(0, 1), mv(0, 1), mv(2, 0)),
    ];
    check(Scenario {
        name: "hazard removal",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Glimmora",
                    &[
                        "Stealth Rock",
                        "Court Change",
                        "Mortal Spin",
                        "Stomping Tantrum",
                    ],
                ),
                mon(
                    "Excadrill",
                    &["Ceaseless Edge", "Stone Axe", "Rapid Spin", "Ice Spinner"],
                ),
            ]),
            twice(vec![
                mon("Corviknight", &["Defog", "Reflect", "Tidy Up", "Spikes"]),
                mon(
                    "Snorlax",
                    &["Substitute", "Leech Seed", "Psychic Terrain", "Slack Off"],
                ),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn sleep_talk_and_snore_work_only_asleep() {
    // Sleep Talk and Snore fail while awake. Asleep, Snore hits (and may flinch) and Sleep Talk
    // uses a random one of the user's other moves (never itself) at a random target, spending
    // only its own PP: Rest fails (a failed Sleep Talk, so Snorlax's Stomping Tantrum on waking
    // is doubled), Bullet Seed keeps hitting, Outrage's rampage ends when the turn ends with its
    // user asleep, and Curse aims at a random foe before turning at its non-Ghost user.
    let turns = [
        (mv(0, 0), mv(2, 1), mv(0, 2), mv(2, 1)),
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(0, 0), mv(2, 0), mv(0, 0)),
        (mv(3, 1), mv(2, 1), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(0, 0), mv(3, 1), mv(2, 2)),
        (mv(1, 0), mv(0, 0), mv(0, 2), mv(1, 0)),
        (mv(1, 0), mv(2, 1), mv(2, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(0, 0), mv(2, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "sleep talk",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Snorlax",
                    &["Rest", "Sleep Talk", "Bullet Seed", "Stomping Tantrum"],
                ),
                mon("Kommo-o", &["Sleep Talk", "Outrage", "Snore", "Curse"]),
            ]),
            twice(vec![
                mon(
                    "Lucario",
                    &["Yawn", "Protect", "Iron Defense", "Sleep Powder"],
                ),
                mon("Metagross", &["Protect", "Iron Defense", "Bullet Punch"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn a_move_called_by_sleep_talk_is_the_one_after_move_sees() {
    // When Raichu's Sleep Talk calls Thunderbolt, AfterMove sees the Electric move, so Charge
    // ends.
    check(Scenario {
        name: "sleep talk charge",
        format: BSS,
        teams: [
            vec![mon("Raichu", &["Charge", "Sleep Talk", "Thunderbolt"])],
            vec![mon("Snorlax", &["Yawn", "Protect"])],
        ],
        script: [
            (0, 0),
            (0, 1),
            (1, 0),
            (1, 1),
            (1, 0),
            (0, 1),
            (1, 0),
            (1, 1),
            (1, 0),
            (0, 1),
            (1, 0),
            (1, 1),
        ]
        .iter()
        .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
        .collect(),
    });
}

#[test]
fn a_future_sight_knockout_ends_the_battle_before_later_residuals() {
    // Future Sight knocks out Gengar, the last Pokémon on its side, at the end of the turn: the
    // battle ends there, before Alakazam's burn (residual order 10) would hurt it.
    check(Scenario {
        name: "future sight win",
        format: BSS,
        teams: [
            vec![mon("Alakazam", &["Future Sight", "Protect", "Calm Mind"])],
            vec![mon("Gengar", &["Will-O-Wisp", "Protect"])],
        ],
        script: [(0, 0), (2, 1), (2, 1)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn gravity_grounds_everyone_and_sharpens_aim() {
    // Gravity (5 turns, failing while up) brings Charizard down from its Fly, so Earthquake hits
    // it that turn, and ends Corviknight's Magnet Rise; the Magnet Rise Corviknight chose cannot
    // be used (BeforeMove), nor chosen again, nor called by Sleep Talk (ModifyMove), and High
    // Jump Kick cannot be chosen either (the scripted ones fall back). Hypnosis's 60% accuracy
    // becomes 6840/4096 of it.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(1, 0), mv(2, 0), mv(0, 1), mv(0, 0)),
        (mv(2, 2), mv(0, 0), mv(2, 0), mv(2, 0)),
        (mv(1, 0), mv(1, 1), mv(1, 0), mv(3, 0)),
        (mv(2, 1), mv(3, 0), mv(2, 0), mv(3, 0)),
        (mv(0, 0), mv(2, 0), mv(2, 0), mv(3, 0)),
        (mv(2, 2), mv(1, 1), mv(1, 0), mv(3, 0)),
        (mv(0, 0), mv(3, 0), mv(2, 0), mv(2, 0)),
    ];
    check(Scenario {
        name: "gravity",
        format: VGC,
        teams: [
            twice(vec![
                mon("Alakazam", &["Protect", "Gravity", "Hypnosis"]),
                mon(
                    "Garchomp",
                    &["Protect", "High Jump Kick", "Earthquake", "Swords Dance"],
                ),
            ]),
            twice(vec![
                mon("Charizard", &["Fly", "Protect", "Roost"]),
                mon(
                    "Corviknight",
                    &["Magnet Rise", "Protect", "Roost", "Sleep Talk"],
                ),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn smack_down_grounds_its_target() {
    // Smack Down grounds Flying types (smackdown), bringing Corviknight down from Fly and
    // ending Dragonite's Magnet Rise, so Earthquake hits them, and Magnet Rise then fails.
    // Garchomp, not airborne, gets no smackdown. Grav Apple is 1.5x stronger in Gravity.
    let turns = [
        (mv(0, 1), mv(1, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 2), mv(2, 0), mv(1, 0), mv(2, 0)),
        (mv(1, 0), mv(2, 0), mv(2, 0), mv(0, 0)),
        (mv(0, -2), mv(2, 0), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(0, 0), mv(2, 0), mv(2, 0)),
        (mv(2, 2), mv(2, 0), mv(1, 0), mv(1, 0)),
        (mv(3, 0), mv(1, 0), mv(2, 0), mv(2, 0)),
        (mv(2, 2), mv(2, 0), mv(1, 0), mv(2, 0)),
        (mv(2, 1), mv(1, 0), mv(2, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "smack down",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Tyranitar",
                    &["Smack Down", "Protect", "Grav Apple", "Gravity"],
                ),
                mon("Garchomp", &["Earthquake", "Protect", "Iron Defense"]),
            ]),
            twice(vec![
                mon("Corviknight", &["Fly", "Protect", "Roost"]),
                mon("Dragonite", &["Magnet Rise", "Protect", "Roost"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn wonder_room_swaps_defenses_and_rooms_end_when_used_again() {
    // Wonder Room swaps Defense and Special Defense values (stages stay with their stat) for
    // damage, Body Press (which then attacks with Defense's value and Special Defense's stage)
    // and the confusion self-hit, while Shell Side Arm reads each defense's value with the
    // other's stage. Using a room again ends it. Magic Room does nothing without items.
    check(Scenario {
        name: "wonder room",
        format: BSS,
        teams: [
            vec![mon(
                "Slowbro",
                &["Wonder Room", "Body Press", "Shell Side Arm", "Magic Room"],
            )],
            vec![mon(
                "Snorlax",
                &["Iron Defense", "Psyshock", "Confuse Ray", "Zen Headbutt"],
            )],
        ],
        script: [
            (0, 0),
            (1, 1),
            (2, 2),
            (1, 1),
            (2, 0),
            (1, 2),
            (0, 3),
            (2, 0),
            (3, 2),
            (0, 1),
            (2, 2),
            (1, 1),
        ]
        .iter()
        .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
        .collect(),
    });
}

#[test]
fn item_moves_without_items() {
    // With no items: Knock Off (no boost), Thief, Covet, Bug Bite, Pluck and Corrosive Gas just
    // hit; Teatime does nothing (and does not fail); Poltergeist, Belch and Stuff Cheeks fail at
    // Try, Fling at PrepareHit, Trick, Switcheroo and Recycle at onHit, so Stomping Tantrum is
    // doubled after them.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(3, 1), mv(0, 0), mv(0, 0)),
        (mv(2, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(3, 2), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(2, 1), mv(0, 0), mv(0, 0)),
        (switch_to(2), mv(3, 1), mv(0, 0), mv(0, 0)),
        (mv(0, 1), switch_to(3), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(3, 1), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(2, 0), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(3, 1), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "item moves",
        format: VGC,
        teams: [
            vec![
                mon("Snorlax", &["Knock Off", "Thief", "Covet", "Bug Bite"]),
                mon(
                    "Gengar",
                    &["Poltergeist", "Trick", "Fling", "Stomping Tantrum"],
                ),
                mon(
                    "Snorlax",
                    &["Pluck", "Belch", "Stuff Cheeks", "Stomping Tantrum"],
                ),
                mon(
                    "Gengar",
                    &["Recycle", "Teatime", "Corrosive Gas", "Switcheroo"],
                ),
            ],
            twice(vec![
                mon("Snorlax", &["Bulk Up", "Protect"]),
                mon("Hippowdon", &["Iron Defense", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn type_changes_and_the_curse_they_pick() {
    // Trick-or-Treat adds Ghost (Charizard, in the right position with Curse chosen, gets the
    // Curse glitch: its Curse is aimed at location -1), Forest's Curse adds Grass instead (a
    // second fails; Snorlax's Curse stays the non-Ghost kind), and Trick-or-Treat then replaces
    // it with Ghost, which Body Slam cannot touch and which makes Snorlax's Curse the Ghost kind.
    // Soak and Magic Powder replace every type (failing on a Pokémon already of only that type),
    // which makes Curse the non-Ghost kind again. Reflect Type copies the target's types.
    let turns = [
        (mv(0, 2), mv(3, 0), mv(0, 1), mv(0, 1)),
        (mv(1, 1), mv(1, 2), mv(0, 1), mv(2, 1)),
        (mv(1, 1), mv(0, 1), mv(0, 1), mv(1, 0)),
        (mv(0, 1), mv(1, 1), mv(0, 1), mv(1, 0)),
        (mv(2, 1), mv(0, 1), mv(0, 1), mv(2, 1)),
        (mv(3, 2), mv(2, 1), mv(0, 1), mv(1, 0)),
        (mv(2, 2), mv(0, 2), mv(1, 0), mv(0, 1)),
        (mv(2, 2), mv(3, 0), mv(0, 1), mv(1, 0)),
        (mv(0, 1), mv(1, 1), mv(0, 1), mv(2, 1)),
    ];
    check(Scenario {
        name: "type changes",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Gengar",
                    &["Trick-or-Treat", "Forest's Curse", "Soak", "Magic Powder"],
                ),
                mon(
                    "Raichu",
                    &["Thunderbolt", "Body Slam", "Reflect Type", "Protect"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Curse", "Protect", "Body Slam"]),
                mon("Charizard", &["Curse", "Protect", "Flamethrower"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn soak_fails_on_a_pokemon_already_only_water() {
    // Soak makes Gyarados (Water/Flying) only Water, so Stomping Tantrum hits it; a second Soak
    // then fails, so the next Stomping Tantrum is doubled.
    check(Scenario {
        name: "soak",
        format: BSS,
        teams: [
            vec![mon("Raichu", &["Soak", "Stomping Tantrum"])],
            vec![mon("Gyarados", &["Bulk Up"])],
        ],
        script: [(0, 0), (1, 0), (0, 0), (1, 0)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn ability_moves_on_no_ability() {
    // Everyone starts with No Ability. Simple Beam gives Simple (stat changes doubled, until
    // Gastro Acid suppresses it); Role Play copies it and Entrainment passes on No Ability, both
    // failing between equal abilities; Skill Swap swaps them. Worry Seed gives Insomnia: no sleep
    // (Rest and Yawn fail) and it wakes a sleeper; it fails on a Pokémon that already has it.
    let turns = [
        (mv(2, 1), mv(0, 1), mv(0, 0), mv(1, 2)),
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(2, 1)),
        (mv(2, 1), mv(2, 0), mv(0, 0), mv(3, 1)),
        (mv(1, -2), mv(2, 0), mv(2, 1), mv(0, 0)),
        (mv(3, 1), mv(3, 1), mv(1, 0), mv(1, 1)),
        (mv(3, 1), mv(1, 1), mv(1, 0), mv(3, 1)),
        (mv(1, 2), mv(2, 0), mv(0, 0), mv(1, 1)),
        (mv(0, 2), mv(3, 2), mv(1, 0), mv(0, 0)),
        (mv(3, 2), mv(1, 2), mv(2, 1), mv(3, 1)),
    ];
    check(Scenario {
        name: "ability moves",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Alakazam",
                    &["Simple Beam", "Skill Swap", "Entrainment", "Worry Seed"],
                ),
                mon(
                    "Gardevoir",
                    &["Role Play", "Gastro Acid", "Calm Mind", "Sleep Powder"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Bulk Up", "Rest", "Yawn", "Protect"]),
                mon("Kommo-o", &["Bulk Up", "Yawn", "Protect", "Dragon Claw"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn insomnia_simple_and_gastro_acid() {
    // Entrainment between equal abilities fails, and Worry Seed on a Pokémon with Insomnia fails
    // before its accuracy check, as does Simple Beam on one with Simple: Stomping Tantrum is
    // doubled after each. Worry Seed wakes Snorlax; Insomnia then stops Yawn and Rest, until
    // Gastro Acid suppresses it. A sleeping Kommo-o that gains Insomnia by Entrainment wakes up.
    // Gastro Acid also stops Simple doubling Kommo-o's Bulk Up, and Baton Pass passes it on.
    let turns = [
        (mv(2, 1), mv(1, 1), mv(0, 0), mv(2, 0)),
        (mv(3, 1), mv(1, 2), mv(0, 0), mv(3, 0)),
        (mv(0, 1), mv(2, 1), mv(0, 0), mv(3, 0)),
        (mv(0, 1), mv(3, 2), mv(1, 0), mv(3, 0)),
        (mv(3, 1), mv(0, 1), mv(1, 0), mv(0, -1)),
        (mv(1, 2), mv(2, 2), mv(0, 0), mv(3, 0)),
        (mv(1, 2), mv(0, 2), mv(0, 0), mv(3, 0)),
        (mv(3, 2), mv(1, 1), mv(0, 0), mv(3, 0)),
        (mv(2, 2), mv(2, 1), mv(2, 0), mv(3, 0)),
        (mv(3, 1), mv(0, 2), mv(0, 0), mv(2, 0)),
    ];
    check(Scenario {
        name: "insomnia",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Alakazam",
                    &[
                        "Worry Seed",
                        "Simple Beam",
                        "Entrainment",
                        "Stomping Tantrum",
                    ],
                ),
                mon(
                    "Gardevoir",
                    &["Gastro Acid", "Sleep Powder", "Role Play", "Entrainment"],
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Bulk Up", "Rest", "Baton Pass", "Protect"]),
                mon("Kommo-o", &["Yawn", "Dragon Claw", "Protect", "Bulk Up"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn population_bomb_rechecks_accuracy_with_gravity() {
    // Each of Population Bomb's hits after the first checks its 90% accuracy again, raised by
    // Gravity.
    check(Scenario {
        name: "population bomb gravity",
        format: BSS,
        teams: [
            vec![mon("Maushold", &["Population Bomb", "Gravity"])],
            vec![mon("Snorlax", &["Bulk Up", "Slack Off"])],
        ],
        script: [(0, 0), (1, 1), (0, 0), (0, 1)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn last_resort_aura_wheel_and_magnetic_flux() {
    // Last Resort works only once the user has used each of its other moves since switching in
    // (a failed Aura Wheel counts). Aura Wheel fails for anyone but Morpeko. Magnetic Flux finds
    // no ally with Plus or Minus and fails, so Stomping Tantrum is doubled after it.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let p1 = [
        mv(1, 0),
        mv(0, 0),
        mv(1, 0),
        mv(2, 0),
        mv(1, 0),
        switch_to(1),
        mv(1, 0),
        mv(0, 0),
        mv(1, 0),
        switch_to(0),
        mv(1, 0),
    ];
    check(Scenario {
        name: "last resort",
        format: BSS,
        teams: [
            vec![
                mon("Morpeko", &["Aura Wheel", "Last Resort", "Protect"]),
                mon("Snorlax", &["Aura Wheel", "Last Resort"]),
            ],
            vec![mon("Alakazam", &["Magnetic Flux", "Stomping Tantrum"])],
        ],
        script: p1
            .iter()
            .enumerate()
            .map(|(i, &a)| [singles(a), singles(mv((i % 2) as u8, 0))])
            .collect(),
    });
}

#[test]
fn copycat_uses_the_last_move_in_the_battle() {
    // Copycat uses the last move anyone used (even last turn's) at a random target: nothing
    // before any move, a failure after Protect (failcopycat), Curse as its user's kind, and
    // Outrage or Solar Beam, which then lock the user into a move it does not know.
    let turns = [
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(1, 0), mv(0, 0), mv(2, 1), mv(3, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(2, 2), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(2, 1), mv(2, 0)),
        (mv(0, 0), mv(0, 0), mv(2, 1), mv(0, 0)),
    ];
    check(Scenario {
        name: "copycat",
        format: VGC,
        teams: [
            twice(vec![
                mon("Raichu", &["Copycat", "Protect"]),
                mon("Gardevoir", &["Copycat", "Curse"]),
            ]),
            twice(vec![
                mon("Garchomp", &["Fly", "Protect", "Dragon Claw"]),
                mon("Snorlax", &["Outrage", "Solar Beam", "Protect", "Curse"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn gravity_and_wonder_room_tie_on_every_move() {
    // With Gravity and Wonder Room both up, their ModifyMove handlers tie on every move used,
    // which draws a shuffle each time, but only once both have run a handler in an event (until
    // then a field condition sorts as a volatile): Gravity runs one at every BeforeMove, Wonder
    // Room only at ModifyMove, so a restarted Wonder Room does not tie on the next move.
    check(Scenario {
        name: "gravity wonder room",
        format: BSS,
        teams: [
            vec![mon("Slowbro", &["Gravity", "Wonder Room", "Body Press"])],
            vec![mon("Snorlax", &["Body Slam", "Bulk Up"])],
        ],
        script: [(0, 1), (1, 1), (2, 0), (2, 0), (2, 0)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
    check(Scenario {
        name: "wonder room gravity",
        format: BSS,
        teams: [
            vec![mon("Alakazam", &["Wonder Room", "Gravity", "Psychic"])],
            vec![mon("Snorlax", &["Bulk Up", "Body Slam"])],
        ],
        script: [(0, 0), (1, 0), (0, 0), (0, 0), (2, 0), (2, 0), (2, 1)]
            .iter()
            .map(|&(a, b)| [singles(mv(a, 0)), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn transform_copies_its_target() {
    // Ditto transforms into Garchomp (Protect does not stop it): its species, weight (Heavy
    // Slam), types (Dragon Claw is super effective on it), stats and speed, stat stages, Focus
    // Energy and ability (Simple, from Simple Beam) and its moves with 5 PP each. The Disable on
    // Ditto's Protect follows Protect to its new slot (the scripted Protect falls back).
    // Transform fails against a Substitute and on a transformed Pokémon, and switching out
    // undoes it.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 1), mv(2, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(3, 1)),
        (mv(1, 1), mv(1, 0), mv(1, 0), mv(1, 1)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 1)),
        (mv(3, 1), mv(1, 0), mv(1, 0), mv(2, 1)),
        (mv(1, 2), mv(1, 0), mv(1, 0), mv(1, 2)),
        (switch_to(2), mv(1, 0), mv(1, 0), mv(1, 1)),
        (mv(1, 1), mv(1, 0), mv(1, 0), mv(1, 2)),
        (mv(0, 0), mv(2, -1), mv(3, 2), mv(2, 1)),
    ];
    check(Scenario {
        name: "transform",
        format: VGC,
        teams: [
            twice(vec![
                mon("Ditto", &["Protect", "Transform"]),
                mon("Gardevoir", &["Simple Beam", "Protect", "Transform"]),
            ]),
            twice(vec![
                mon(
                    "Garchomp",
                    &["Swords Dance", "Protect", "Focus Energy", "Dragon Claw"],
                ),
                mon(
                    "Snorlax",
                    &["Substitute", "Body Slam", "Heavy Slam", "Disable"],
                ),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn transform_fails_once_either_side_has_transformed() {
    // Ditto transforms into Gardevoir, and its Last Resort's count starts over: Transform must be
    // used again too, so Last Resort fails (turn 5). The second Ditto, transformed into
    // Gardevoir, learns Transform, but using it fails, as does Gardevoir's Transform on it.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    let p1 = [
        mv(1, 0),
        mv(0, 0),
        mv(2, 0),
        mv(3, 0),
        mv(1, 0),
        switch_to(1),
        mv(0, 0),
        mv(0, 0),
    ];
    let p2 = [3, 3, 3, 2, 3, 3, 3, 0];
    check(Scenario {
        name: "transform twice",
        format: BSS,
        teams: [
            vec![
                mon("Ditto", &["Transform", "Last Resort"]),
                mon("Ditto", &["Transform", "Last Resort"]),
            ],
            vec![mon(
                "Gardevoir",
                &["Transform", "Last Resort", "Protect", "Calm Mind"],
            )],
        ],
        script: p1
            .iter()
            .zip(p2)
            .map(|(&a, b)| [singles(a), singles(mv(b, 0))])
            .collect(),
    });
}

#[test]
fn focus_punch_and_beak_blast_act_from_the_start_of_the_turn() {
    // Kommo-o focuses before the turn's moves: Thunder Wave (a status move) does not break its
    // focus, but a damaging hit does, and the Focus Punch then fails without spending PP.
    // Snorlax heats up Beak Blast the same way, burning foes whose contact moves reach it first
    // (Dragon Claw, Bullet Punch) but not Stone Edge, nor anyone after it has moved.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 2), mv(1, 1)),
        (mv(0, 2), mv(1, 0), mv(1, 1), mv(2, 0)),
        (mv(1, 0), mv(0, 1), mv(2, 2), mv(0, 2)),
        (mv(0, 1), mv(0, 2), mv(3, 0), mv(0, 1)),
        (mv(0, 1), mv(1, 0), mv(1, 2), mv(2, 0)),
        (mv(0, 2), mv(0, 1), mv(0, 2), mv(0, 2)),
    ];
    check(Scenario {
        name: "focus punch",
        format: VGC,
        teams: [
            twice(vec![
                mon("Kommo-o", &["Focus Punch", "Protect"]),
                mon("Snorlax", &["Beak Blast", "Protect"]),
            ]),
            twice(vec![
                mon(
                    "Garchomp",
                    &["Dragon Claw", "Iron Head", "Stone Edge", "Protect"],
                ),
                mon(
                    "Metagross",
                    &["Bullet Punch", "Thunder Wave", "Iron Defense"],
                ),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn power_items_boost_their_category_or_type_and_light_ball_doubles_pikachus_attacks() {
    // Black Belt boosts Close Combat but not Rock Slide; Wise Glasses boosts Psyshock (special,
    // though it hits Defense) but not Brick Break; Muscle Band the reverse for Snorlax. Light Ball
    // doubles Pikachu's Attack and Special Attack.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 1), mv(0, 2)),
        (mv(1, 0), mv(1, 1), mv(1, 0), mv(1, 2)),
        (mv(0, 2), mv(0, 1), mv(0, 2), mv(0, 1)),
        (mv(1, 0), mv(1, 2), mv(1, 0), mv(1, 1)),
    ];
    check(Scenario {
        name: "power items",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    mon("Machamp", &["Close Combat", "Rock Slide"]),
                    "Black Belt",
                ),
                holding(
                    mon("Gardevoir", &["Psyshock", "Brick Break"]),
                    "Wise Glasses",
                ),
            ]),
            twice(vec![
                holding(mon("Snorlax", &["Body Slam", "Hyper Voice"]), "Muscle Band"),
                holding(mon("Pikachu", &["Thunderbolt", "Iron Tail"]), "Light Ball"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn life_orb_strengthens_and_hurts_its_holder_and_expert_belt_super_effective_hits() {
    // Life Orb costs a tenth of max HP after a damaging move that hits (once for a spread move),
    // not after a Protect block or a status move. Expert Belt boosts only super-effective hits.
    // Under Magic Room neither does anything.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(2, 0)),
        (mv(1, 0), mv(1, 0), mv(1, 1), mv(1, 2)),
        (mv(2, 0), mv(2, 0), mv(2, 0), mv(0, 1)),
        (mv(3, 0), mv(0, 1), mv(1, 2), mv(1, 1)),
        (mv(0, 2), mv(0, 1), mv(2, 0), mv(1, 1)),
        (mv(3, 0), mv(0, 1), mv(0, 0), mv(1, 1)),
        (mv(0, 2), mv(0, 1), mv(2, 0), mv(1, 2)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "life orb",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    mon(
                        "Dragonite",
                        &["Dragon Claw", "Roost", "Earthquake", "Magic Room"],
                    ),
                    "Life Orb",
                ),
                holding(
                    mon("Tyranitar", &["Crunch", "Rock Slide", "Protect"]),
                    "Expert Belt",
                ),
            ]),
            twice(vec![
                bulky(mon("Slowbro", &["Protect", "Night Shade", "Slack Off"])),
                bulky(mon("Snorlax", &["Swords Dance", "Night Shade", "Protect"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn scope_lens_and_leek_raise_the_critical_hit_ratio() {
    // Leek gives Sirfetch'd +2 (Leaf Blade then always crits), but nothing to Kangaskhan.
    // Scope Lens gives +1, stacking with Focus Energy.
    let sw = |team_index| SlotAction::Switch { team_index };
    let script = vec![
        [singles(mv(1, 0)), singles(mv(0, 0))],
        [singles(mv(0, 0)), singles(mv(1, 0))],
        [singles(mv(2, 0)), singles(mv(0, 0))],
        [singles(sw(1)), singles(mv(0, 0))],
        [singles(mv(0, 0)), singles(mv(0, 0))],
        [singles(mv(1, 0)), singles(mv(0, 0))],
    ];
    check(Scenario {
        name: "crit items",
        format: BSS,
        teams: [
            vec![
                holding(
                    mon("Sirfetch’d", &["Leaf Blade", "Brick Break", "Focus Energy"]),
                    "Leek",
                ),
                holding(mon("Kangaskhan", &["Body Slam", "Leaf Blade"]), "Leek"),
            ],
            vec![
                holding(mon("Snorlax", &["Body Slam", "Focus Energy"]), "Scope Lens"),
                holding(mon("Snorlax", &["Body Slam"]), "Scope Lens"),
            ],
        ],
        script,
    });
}

#[test]
fn accuracy_items_modify_accuracy_after_gravity_in_holder_speed_order() {
    // Wide Lens against Bright Powder on equally fast Starmie: the handlers tie and are
    // shuffled, even for Aerial Ace, which cannot miss. Zoom Lens helps only against a target that
    // has already moved. Gravity's modifier chains first.
    let turns = [
        (mv(2, 1), mv(0, 0), mv(1, 0), mv(2, 2)),
        (mv(0, 1), mv(0, 0), mv(1, 0), mv(2, 2)),
        (mv(1, 2), mv(1, 1), mv(0, 2), mv(0, 0)),
        (mv(0, 1), mv(0, 0), mv(2, 1), mv(2, 1)),
        (mv(0, 1), mv(1, 2), mv(0, 1), mv(2, 2)),
        (mv(0, 1), mv(0, 0), mv(1, 0), mv(1, 1)),
    ];
    check(Scenario {
        name: "accuracy items",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    mon("Starmie", &["Hydro Pump", "Hypnosis", "Aerial Ace"]),
                    "Wide Lens",
                ),
                holding(
                    mon("Excadrill", &["Rock Slide", "Drill Run", "Protect"]),
                    "Zoom Lens",
                ),
            ]),
            twice(vec![
                holding(
                    mon("Starmie", &["Hydro Pump", "Double Team", "Hypnosis"]),
                    "Bright Powder",
                ),
                holding(
                    mon("Snorlax", &["Gravity", "Body Slam", "Stone Edge"]),
                    "Zoom Lens",
                ),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn wide_lens_skips_a_fractional_multiaccuracy_value() {
    // Population Bomb rechecks accuracy per hit with the stages applied in floating point;
    // runEvent applies Wide Lens's modifier only when that leaves a whole number (90 at +0, 54 at
    // +2 evasion and 45 at +3, but not 67.5 at +1).
    check(Scenario {
        name: "wide lens multiaccuracy",
        format: BSS,
        teams: [
            vec![holding(mon("Maushold", &["Population Bomb"]), "Wide Lens")],
            vec![mon("Snorlax", &["Double Team"])],
        ],
        script: repeat(5, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn a_last_active_pokemon_struggling_under_imprison_aims_its_first_move() {
    // Imprison disables moves "hidden": the request shows them as usable to the last active
    // Pokémon on a side, so its Struggle is chosen as its first move with that move's target
    // (Toxic Thread needs one), while the Pokémon to its left just struggles.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 1)),
        (mv(2, 1), mv(1, 2), mv(0, 0), mv(0, 1)),
        (mv(2, 2), mv(0, 0), mv(0, 0), mv(0, 2)),
        (mv(2, 1), mv(1, 1), mv(0, 0), mv(0, -1)),
    ];
    check_legal(
        Scenario {
            name: "imprison struggle",
            format: VGC,
            teams: [
                twice(vec![
                    mon("Arcanine", &["Imprison", "Toxic Thread", "Snarl"]),
                    mon("Snorlax", &["Protect", "Body Slam"]),
                ]),
                twice(vec![
                    mon("Vivillon", &["Snarl"]),
                    mon("Vivillon", &["Toxic Thread"]),
                ]),
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(1, Player::P2), (2, Player::P2), (3, Player::P2)],
    );
}

#[test]
fn life_orb_hurts_when_future_sight_lands_even_on_an_immune_target() {
    // Future Sight costs nothing when used, but its hit two turns later runs Life Orb's recoil
    // for a user still in battle, even against a Dark type it cannot touch. A Psychic move into
    // that Dark type costs nothing. Once the user has switched out, there is no recoil.
    let sw = |team_index| SlotAction::Switch { team_index };
    let script = vec![
        [singles(mv(0, 0)), singles(mv(1, 0))],
        [singles(mv(1, 0)), singles(mv(1, 0))],
        [singles(mv(2, 0)), singles(mv(0, 0))],
        [singles(mv(0, 0)), singles(sw(1))],
        [singles(sw(1)), singles(mv(0, 0))],
        [singles(mv(0, 0)), singles(mv(0, 0))],
        [singles(sw(0)), singles(mv(0, 0))],
    ];
    check(Scenario {
        name: "life orb future sight",
        format: BSS,
        teams: [
            vec![
                holding(
                    mon("Slowbro", &["Future Sight", "Protect", "Psychic"]),
                    "Life Orb",
                ),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                mon("Umbreon", &["Protect", "Foul Play"]),
                mon("Snorlax", &["Body Slam"]),
            ],
        ],
        script,
    });
}

#[test]
fn choice_scarf_speeds_up_its_holder_and_locks_it_into_one_move() {
    // Tyranitar is locked into Smack Down (Bite falls back to it). Paralysed, its Scarf Speed of
    // 121 halves to 60 (rounded down after the modifier, not chained to 61), so Snorlax at 61
    // moves first. Throat Chop's DisableMove handler ties with choicelock's. Magic Room lets
    // Tyranitar choose other moves, but when it ends first in the turn, Tyranitar's Trick Room
    // fails. Ditto locked into Transform loses the lock with the move; under Magic Room its
    // next move locks nothing.
    let sw = |team_index| SlotAction::Switch { team_index };
    let mut snorlax = mon(
        "Snorlax",
        &["Thunder Wave", "Body Slam", "Magic Room", "Throat Chop"],
    );
    snorlax.stat_points = Stats::from_array([32, 0, 23, 0, 0, 11]);
    let script = vec![
        [singles(mv(0, 0)), singles(mv(0, 0))],
        [singles(mv(1, 0)), singles(mv(1, 0))],
        [singles(mv(0, 0)), singles(mv(3, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(1, 0)), singles(mv(1, 0))],
        [singles(mv(2, 0)), singles(mv(2, 0))],
        [singles(mv(1, 0)), singles(mv(1, 0))],
        [singles(sw(1)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(1, 0))],
        [singles(mv(1, 0)), singles(mv(1, 0))],
        [singles(mv(0, 0)), singles(mv(1, 0))],
    ];
    check_legal(
        Scenario {
            name: "choice scarf",
            format: BSS,
            teams: [
                vec![
                    PokemonSet {
                        nature: "Modest".into(),
                        ..holding(
                            mon("Tyranitar", &["Smack Down", "Bite", "Trick Room"]),
                            "Choice Scarf",
                        )
                    },
                    holding(mon("Ditto", &["Transform"]), "Choice Scarf"),
                ],
                vec![snorlax],
            ],
            script,
        },
        &[
            (4, Player::P1),
            (5, Player::P1),
            (9, Player::P1),
            (10, Player::P1),
        ],
    );
}

#[test]
fn iron_ball_grounds_flying_holders_and_halves_their_speed() {
    // Earthquake reaches Corviknight and Dragonite holding Iron Balls, even under Magnet Rise,
    // and is neutral on each of their types (so not super effective on Steel) unless Gravity
    // grounds them. Under Magic Room the Iron Balls do nothing.
    let turns = [
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(1, 0)),
        (mv(2, 0), mv(2, 1), mv(2, 2), mv(2, 1)),
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(3, 0), mv(2, 2), mv(2, 1), mv(2, 2)),
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(0, 0)),
        (mv(1, 0), mv(2, 1), mv(2, 2), mv(1, 0)),
        (mv(0, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(2, 1)),
        (mv(0, 0), mv(2, 1), mv(1, 0), mv(1, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "iron ball",
        format: VGC,
        teams: [
            twice(vec![
                mon(
                    "Garchomp",
                    &["Earthquake", "Protect", "Gravity", "Magic Room"],
                ),
                mon("Excadrill", &["Earthquake", "Protect", "Drill Run"]),
            ]),
            twice(vec![
                bulky(holding(
                    mon("Corviknight", &["Magnet Rise", "Roost", "Body Press"]),
                    "Iron Ball",
                )),
                bulky(holding(
                    mon("Dragonite", &["Magnet Rise", "Roost", "Extreme Speed"]),
                    "Iron Ball",
                )),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn transform_lifts_a_choice_lock_on_transform() {
    // Ditto is locked into Transform, which its copied moves lack, so the lock ends at the end
    // of the turn and it may pick any copied move; it is then locked into that one.
    check_legal(
        Scenario {
            name: "choice transform",
            format: BSS,
            teams: [
                vec![holding(mon("Ditto", &["Transform"]), "Choice Scarf")],
                vec![mon("Snorlax", &["Thunder Wave", "Body Slam", "Protect"])],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(2, 0))],
                [singles(mv(1, 0)), singles(mv(2, 0))],
                [singles(mv(0, 0)), singles(mv(1, 0))],
            ],
        },
        &[(1, Player::P1)],
    );
}

#[test]
fn metronome_strengthens_a_move_used_again_and_again() {
    // Aerial Ace in a row counts up; it is counted before Protect blocks it, but the block leaves
    // no success, so the next one starts over; Protect between resets it. Solar Beam is not
    // counted on its charging turn, and its attack counts as at least the first use. Equally
    // fast, the user's Metronome handler ties with the target's Minimize in ModifyDamage. Magic
    // Room ends the volatile at the next move.
    let snorlax = |moves: &[&str]| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..mon("Snorlax", moves)
    };
    let script = vec![
        [singles(mv(0, 0)), singles(mv(0, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(1, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(1, 0)), singles(mv(2, 0))],
        [singles(mv(2, 0)), singles(mv(2, 0))],
        [singles(mv(2, 0)), singles(mv(2, 0))],
        [singles(mv(2, 0)), singles(mv(1, 0))],
        [singles(mv(2, 0)), singles(mv(2, 0))],
        [singles(mv(3, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
    ];
    check(Scenario {
        name: "metronome",
        format: BSS,
        teams: [
            vec![holding(
                snorlax(&["Aerial Ace", "Protect", "Solar Beam", "Magic Room"]),
                "Metronome",
            )],
            vec![snorlax(&["Minimize", "Protect", "Slack Off"])],
        ],
        script,
    });
}

#[test]
fn normal_gem_powers_up_one_normal_move_and_is_used_up() {
    // Under Magic Room the Gems are not used. Then Double Hit uses Snorlax's on a Substitute,
    // and its second hit stays boosted (the gem volatile lasts the turn); Kangaskhan's waits
    // through Dragon Claw for a spread Hyper Voice, boosted on both targets.
    let turns = [
        (mv(2, 0), mv(2, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(1, 2), mv(2, 0), mv(0, 0)),
        (mv(2, 0), mv(2, 0), mv(0, 0), mv(2, 0)),
        (mv(1, 1), mv(1, 2), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 1), mv(1, 0), mv(1, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "normal gem",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    mon("Kangaskhan", &["Hyper Voice", "Dragon Claw", "Magic Room"]),
                    "Normal Gem",
                ),
                holding(
                    mon("Snorlax", &["Body Slam", "Double Hit", "Protect"]),
                    "Normal Gem",
                ),
            ]),
            twice(vec![
                bulky(mon("Slowbro", &["Substitute", "Slack Off", "Protect"])),
                bulky(mon("Corviknight", &["Roost", "Substitute", "Protect"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn kings_rock_gives_damaging_moves_a_flinch_chance() {
    // King's Rock adds a 10% flinch to Body Slam and to each hit of Population Bomb, but not to
    // Bite (it already flinches) or a status move; the roll comes after the move's own
    // secondaries (Tri Attack's status draw is not repeated for it).
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 2), mv(1, 1), mv(1, 2)),
        (mv(2, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(1, 1), mv(1, 2), mv(1, 1)),
        (mv(3, 1), mv(2, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 0, 2]),
        ..set
    };
    check(Scenario {
        name: "kings rock",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    mon(
                        "Kangaskhan",
                        &["Body Slam", "Bite", "Swords Dance", "Tri Attack"],
                    ),
                    "King's Rock",
                ),
                holding(
                    mon(
                        "Maushold",
                        &["Population Bomb", "Protect", "Sparkling Aria"],
                    ),
                    "King's Rock",
                ),
            ]),
            twice(vec![
                bulky(mon("Snorlax", &["Slack Off", "Body Slam"])),
                bulky(mon("Slowbro", &["Slack Off", "Scald"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn transformed_pokemon_rampage_with_copied_moves_and_beat_up_as_themselves() {
    // Ditto transforms into Kommo-o: its Raging Fury locks it into the copied move's slot, and
    // its own hit of Beat Up has the power of its set species (Ditto), not Kommo-o's.
    let script = vec![
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(1, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(0, 0)), singles(mv(2, 0))],
        [singles(mv(1, 0)), singles(mv(2, 0))],
    ];
    check(Scenario {
        name: "transform rampage",
        format: BSS,
        teams: [
            vec![mon("Ditto", &["Transform"]), mon("Snorlax", &["Body Slam"])],
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                ..mon("Kommo-o", &["Raging Fury", "Beat Up", "Protect"])
            }],
        ],
        script,
    });
}

#[test]
fn smack_down_does_not_ground_an_iron_ball_holder_again() {
    // An Iron Ball already grounds Corviknight, so Smack Down adds no volatile; under Magic Room
    // it does.
    check(Scenario {
        name: "smack down iron ball",
        format: BSS,
        teams: [
            vec![mon("Garchomp", &["Smack Down", "Magic Room"])],
            vec![holding(
                mon("Corviknight", &["Roost", "Iron Defense"]),
                "Iron Ball",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn copycat_curse_turns_on_a_non_ghost_user() {
    // Copycat calls the Curse used just before at a random foe, but from Slowbro (not a Ghost)
    // it turns on Slowbro itself, even when the foe drawn is underground (Dig); from Gengar it
    // curses a foe.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 2)),
    ];
    check(Scenario {
        name: "copycat curse",
        format: VGC,
        teams: [
            vec![
                mon("Slowbro", &["Copycat"]),
                mon("Snorlax", &["Protect"]),
                mon("Gengar", &["Copycat"]),
            ],
            vec![mon("Kangaskhan", &["Curse"]), mon("Garchomp", &["Dig"])],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn disable_takes_a_last_move_the_pokemon_does_not_know() {
    // Slowbro's Copycat calls Dig, and its second turn makes Dig its last move. Disable then
    // works on Slowbro, though Dig is not one of its moves (so nothing is restricted).
    check(Scenario {
        name: "disable called",
        format: BSS,
        teams: [
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                ..mon("Slowbro", &["Copycat", "Slack Off"])
            }],
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                ..mon("Garchomp", &["Dig", "Disable"])
            }],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn hits_on_a_substitute_do_not_count_for_metal_burst_or_rage_fist() {
    // Garchomp's hit on Banette's Substitute leaves Metal Burst nothing to return, and Rage
    // Fist counts only the hit that reached Banette.
    check(Scenario {
        name: "substitute attacked",
        format: BSS,
        teams: [
            vec![mon("Garchomp", &["Dragon Claw"])],
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                ..mon("Banette", &["Substitute", "Metal Burst", "Rage Fist"])
            }],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
        ],
    });
}

#[test]
fn metronome_does_not_count_sleep_talk_itself() {
    // Asleep, Snorlax's Sleep Talk calls its other moves; Metronome counts the called moves
    // (Body Slam twice in a row) and ignores Sleep Talk.
    let script = (0..16)
        .map(|i| [singles(mv(u8::from(i % 4 != 0), 0)), singles(mv(0, 0))])
        .collect();
    check(Scenario {
        name: "metronome sleep talk",
        format: BSS,
        teams: [
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                ..holding(
                    mon("Snorlax", &["Rest", "Sleep Talk", "Body Slam"]),
                    "Metronome",
                )
            }],
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 2, 0, 0, 32]),
                ..mon("Snorlax", &["Body Slam"])
            }],
        ],
        script,
    });
}

#[test]
fn knock_off_powers_up_against_an_item_and_knocks_it_off() {
    // Knock Off is 1.5x against Snorlax's Life Orb and removes it before Snorlax moves (so no
    // recoil); then it is plain. Under Magic Room it still powers up and removes Slowbro's
    // Metronome. A Substitute keeps the item.
    let sw = |team_index| SlotAction::Switch { team_index };
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "knock off",
        format: BSS,
        teams: [
            vec![mon("Weavile", &["Knock Off", "Protect"])],
            vec![
                bulky(holding(
                    mon("Snorlax", &["Body Slam", "Substitute"]),
                    "Life Orb",
                )),
                bulky(holding(
                    mon("Slowbro", &["Magic Room", "Substitute"]),
                    "Metronome",
                )),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(sw(1))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn thief_and_covet_take_the_target_item_for_an_itemless_user() {
    // Weavile steals Slowbro's Metronome (gaining the volatile), then cannot steal again while
    // holding it. Kangaskhan's Covet uses up its Normal Gem first, and the gem volatile stops it
    // stealing that turn; the next Covet takes Snorlax's Choice Scarf, which then locks it.
    let sw = |team_index| SlotAction::Switch { team_index };
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "thief covet",
        format: BSS,
        teams: [
            vec![
                mon("Weavile", &["Thief", "Protect"]),
                holding(mon("Kangaskhan", &["Covet", "Body Slam"]), "Normal Gem"),
            ],
            vec![
                bulky(holding(
                    mon("Slowbro", &["Slack Off", "Psychic"]),
                    "Metronome",
                )),
                bulky(holding(
                    mon("Snorlax", &["Body Slam", "Protect"]),
                    "Choice Scarf",
                )),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(sw(1)), singles(sw(1))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn fling_throws_the_held_item_with_its_power_and_effect() {
    // Light Ball flies for 30 and paralyses; with nothing left to throw Fling fails, until
    // Recycle brings the item back (Recycle fails while holding one). Under Magic Room Fling
    // fails and keeps the item. A Fling Protect blocks still uses the item up. Life Orb boosts
    // its own Fling but, gone by then, costs no HP; King's Rock's flinch comes with its own 10%.
    let sw = |team_index| SlotAction::Switch { team_index };
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "fling",
        format: BSS,
        teams: [
            vec![
                holding(mon("Kangaskhan", &["Fling", "Recycle"]), "Light Ball"),
                holding(mon("Weavile", &["Fling"]), "Life Orb"),
                holding(mon("Snorlax", &["Fling"]), "King's Rock"),
            ],
            vec![bulky(mon(
                "Corviknight",
                &["Roost", "Protect", "Magic Room", "Iron Defense"],
            ))],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(sw(1)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [singles(sw(2)), singles(mv(3, 0))],
            [singles(mv(0, 0)), singles(mv(3, 0))],
        ],
    });
}

#[test]
fn trick_and_switcheroo_swap_items() {
    // Alakazam tricks its Choice Scarf onto Snorlax for its Metronome (Alakazam gains the
    // volatile; Snorlax is locked by its next move). Slowbro's Switcheroo gives its Normal Gem
    // to an itemless Kangaskhan; a Switcheroo between two itemless Pokémon fails.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 1), mv(0, 1)),
        (mv(1, 1), mv(0, 2), mv(1, 1), mv(0, 1)),
        (mv(0, 2), mv(1, 1), mv(0, 1), mv(0, 2)),
        (mv(1, 2), mv(0, 2), mv(1, 1), mv(0, 1)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "trick",
        format: VGC,
        teams: [
            twice(vec![
                holding(mon("Alakazam", &["Trick", "Psychic"]), "Choice Scarf"),
                holding(mon("Slowbro", &["Switcheroo", "Slack Off"]), "Normal Gem"),
            ]),
            twice(vec![
                bulky(holding(
                    mon("Snorlax", &["Body Slam", "Protect"]),
                    "Metronome",
                )),
                bulky(mon("Kangaskhan", &["Body Slam", "Protect"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn poltergeist_acrobatics_and_corrosive_gas_read_and_remove_items() {
    // Poltergeist fails on a target with no item and hits one holding Life Orb. Acrobatics
    // doubles only for a user with no item: Corrosive Gas (which spreads to the ally too, but not
    // past a Substitute) takes Talonflame's Normal Gem away.
    let turns = [
        (mv(0, 2), mv(0, 1), mv(1, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 2), mv(0, 0), mv(1, 0)),
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(1, 0)),
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(1, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "poltergeist",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Poltergeist", "Corrosive Gas"]),
                holding(mon("Talonflame", &["Acrobatics", "Protect"]), "Normal Gem"),
            ]),
            twice(vec![
                bulky(holding(
                    mon("Snorlax", &["Protect", "Substitute"]),
                    "Life Orb",
                )),
                bulky(mon("Slowbro", &["Slack Off", "Protect"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn instruct_only_runs_the_charge_or_setup_of_focus_punch_and_counter() {
    // Focus Punch cannot be instructed (failinstruct). Instructed, Counter only sets itself up
    // (its before-turn action): the queue puts that first, and Instruct moves only the first
    // action, so no Counter is used and no PP spent.
    let turns = [
        (mv(1, 0), mv(0, 1), mv(1, 0), mv(1, 0)),
        (mv(0, -2), mv(1, 0), mv(0, 1), mv(0, 0)),
        (mv(1, 0), mv(1, 0), mv(0, 1), mv(0, 0)),
        (mv(0, -2), mv(1, 0), mv(0, 2), mv(1, 0)),
        (mv(0, -2), mv(1, 0), mv(0, 1), mv(1, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "instruct charge",
        format: VGC,
        teams: [
            twice(vec![
                bulky(mon("Oranguru", &["Instruct", "Protect"])),
                bulky(mon("Kommo-o", &["Focus Punch", "Counter", "Protect"])),
            ]),
            twice(vec![
                bulky(mon("Snorlax", &["Body Slam", "Protect"])),
                bulky(mon("Slowbro", &["Slack Off", "Protect"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn a_two_turn_move_aimed_at_the_users_new_position_draws_a_foe() {
    // Pelipper dives aimed at its ally's position; Ally Switch then puts Pelipper there, and
    // the attack (twoturnmove skips getTarget's own-position failure) goes at a random foe.
    let turns = [
        (mv(0, -2), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(0, -2), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "dive ally switch",
        format: VGC,
        teams: [
            twice(vec![
                mon("Pelipper", &["Dive"]),
                mon("Alcremie", &["Ally Switch", "Protect"]),
            ]),
            twice(vec![
                bulky(mon("Snorlax", &["Slack Off"])),
                bulky(mon("Slowbro", &["Slack Off"])),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn a_status_move_stopped_by_a_substitute_does_not_fail() {
    // Toxic Thread into Slowbro's Substitute does nothing, but the hit counts (TryPrimaryHit's
    // null becomes 0 damage), so Stomping Tantrum next turn is not doubled.
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "status into substitute",
        format: BSS,
        teams: [
            vec![mon("Kommo-o", &["Toxic Thread", "Stomping Tantrum"])],
            vec![bulky(mon("Slowbro", &["Substitute", "Slack Off"]))],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn pollen_puff_heals_an_ally_through_its_substitute() {
    // Aimed at an ally, Pollen Puff infiltrates the ally's Substitute to heal it. At full HP the
    // heal fails (NOT_FAIL): the target is left alone, without even King's Rock's roll.
    let turns = [
        (mv(1, 0), mv(1, 0), mv(0, 1), mv(0, 1)),
        (mv(0, -2), mv(0, 1), mv(0, 1), mv(0, 2)),
        (mv(0, -2), mv(0, 1), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "pollen puff substitute",
        format: VGC,
        teams: [
            twice(vec![
                holding(mon("Vivillon", &["Pollen Puff", "Protect"]), "King's Rock"),
                mon("Snorlax", &["Body Slam", "Substitute"]),
            ]),
            twice(vec![
                mon("Kangaskhan", &["Body Slam", "Protect"]),
                mon("Slowbro", &["Water Pulse", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn the_accuracy_event_shuffles_glaive_rush_and_minimize() {
    // Floette with both Minimize and Glaive Rush up: the Accuracy event's two handlers on it
    // tie and are shuffled before Glaive Rush lets the move hit, even for Aerial Ace, which
    // cannot miss anyway.
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 0, 32]),
        ..set
    };
    check(Scenario {
        name: "accuracy event ties",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Aerial Ace", "Slack Off"])],
            vec![
                bulky(mon("Floette-Eternal", &["Minimize", "Glaive Rush"])),
                bulky(mon("Slowbro", &["Slack Off"])),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn teatime_without_berries_leaves_no_success_for_metronome() {
    // With no berries, Teatime returns NOT_FAIL: its result is neither success nor failure, so
    // Metronome does not count the next Teatime.
    check(Scenario {
        name: "teatime metronome",
        format: BSS,
        teams: [
            vec![holding(
                mon("Slowbro", &["Teatime", "Slack Off"]),
                "Metronome",
            )],
            vec![mon("Snorlax", &["Slack Off"])],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]; 3],
    });
}

#[test]
fn a_choice_scarf_received_ends_the_choice_lock() {
    // Alakazam, locked into Trick by its Choice Scarf, swaps Scarves with Snorlax, which then
    // locks itself into Body Slam. A second Trick swaps them back: each new Scarf's Start ends
    // its holder's lock, so both may then pick any move.
    check_legal(
        Scenario {
            name: "trick scarf",
            format: BSS,
            teams: [
                vec![holding(
                    mon("Alakazam", &["Psychic", "Trick", "Protect"]),
                    "Choice Scarf",
                )],
                vec![PokemonSet {
                    stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                    ..holding(mon("Snorlax", &["Body Slam", "Protect"]), "Choice Scarf")
                }],
            ],
            script: vec![
                [singles(mv(1, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(1, 0))],
            ],
        },
        &[(1, Player::P1), (2, Player::P1), (2, Player::P2)],
    );
}

#[test]
fn a_pokemon_locked_into_a_called_uproar_can_faint_before_it_acts() {
    // Slowbro's Copycat calls Uproar, which then locks it in; knocked out before it moves on the
    // next turn, its waiting action still has to be sorted with the rest.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 1)),
    ];
    check(Scenario {
        name: "called uproar faint",
        format: VGC,
        teams: [
            twice(vec![
                mon("Slowbro", &["Copycat"]),
                mon("Snorlax", &["Protect"]),
            ]),
            twice(vec![
                mon("Hydreigon", &["Uproar"]),
                mon("Gengar", &["Shadow Ball", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

fn with_ability(mut set: PokemonSet, ability: &str) -> PokemonSet {
    set.ability = ability.into();
    set
}

#[test]
fn switch_in_abilities_run_by_priority_then_speed() {
    // At the start the leads' abilities run in one SwitchIn event: Unnerve (priority 1) first,
    // then by speed the faster weather and terrain setters lose to the slower ones, Intimidate
    // lowers both foes' Attack (twice for a Simple foe; not one behind a Substitute later), and
    // Hospitality (priority -2) heals last. Screen Cleaner ends the screens; Supersweet Syrup
    // acts only once a battle.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (sw(2), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(0, 0), sw(3), mv(0, 0), mv(0, 0)),
        (sw(0), mv(0, 0), mv(0, 0), mv(1, 1)),
        (sw(2), mv(0, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "switch-in abilities",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Garchomp", &["Protect", "Earthquake"]), "Intimidate"),
                with_ability(mon("Pelipper", &["Protect", "Hurricane"]), "Drizzle"),
                with_ability(mon("Hatterene", &["Protect", "Psychic"]), "Screen Cleaner"),
                with_ability(mon("Slowbro", &["Slack Off"]), "Supersweet Syrup"),
            ],
            vec![
                with_ability(
                    mon("Tyranitar", &["Reflect", "Light Screen"]),
                    "Sand Stream",
                ),
                with_ability(mon("Snorlax", &["Substitute", "Body Slam"]), "Simple"),
                with_ability(mon("Kangaskhan", &["Protect"]), "Unnerve"),
                with_ability(mon("Indeedee", &["Protect"]), "Hospitality"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn terrain_setters_and_forewarn() {
    // Electric Surge and Psychic Surge leads: the slower one's terrain stands. Forewarn draws
    // among the foes' strongest moves (ties: Counter and the OHKO move count high).
    check(Scenario {
        name: "terrain surge",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Pikachu", &["Protect"]), "Electric Surge"),
                with_ability(mon("Alakazam", &["Protect"]), "Forewarn"),
            ],
            vec![
                with_ability(mon("Indeedee", &["Protect", "Psychic"]), "Psychic Surge"),
                with_ability(
                    mon("Kommo-o", &["Counter", "Sheer Cold", "Close Combat"]),
                    "Anticipation",
                ),
            ],
        ],
        script: vec![[doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(2, 1))]; 2],
    });
}

#[test]
fn pressure_costs_an_extra_pp_from_foes_that_target_it() {
    // Moves aimed at a Pressure foe cost 2 PP (spread moves too, once per Pressure target; the
    // hazards and Imprison count every foe); moves at an ally or the user do not. A two-turn
    // move pays on its charging turn only; Sleep Talk pays for the move it calls.
    let turns = [
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(1, 1), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(2, 0), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(1, 1), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(3, 0), mv(0, 0), mv(0, 0)),
        (mv(0, -2), mv(3, 0), mv(0, 0), mv(0, 0)),
    ];
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
        ..set
    };
    check(Scenario {
        name: "pressure",
        format: VGC,
        teams: [
            twice(vec![
                mon("Garchomp", &["Dragon Claw", "Spikes", "Earthquake", "Dig"]),
                mon(
                    "Kangaskhan",
                    &["Rest", "Body Slam", "Stealth Rock", "Sleep Talk"],
                ),
            ]),
            twice(vec![
                bulky(with_ability(mon("Corviknight", &["Roost"]), "Pressure")),
                bulky(with_ability(mon("Snorlax", &["Slack Off"]), "Pressure")),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn illusion_stops_transform_until_a_hit_breaks_it() {
    // Zoroark-like Sirfetch'd with Illusion is disguised while a teammate stands after it in
    // the team list: Ditto's Transform fails against it, until a damaging hit ends the
    // disguise.
    check(Scenario {
        name: "illusion transform",
        format: VGC,
        teams: [
            vec![
                mon("Ditto", &["Transform"]),
                mon("Garchomp", &["Dragon Claw", "Protect"]),
            ],
            vec![
                with_ability(mon("Sirfetch’d", &["Protect", "Leaf Blade"]), "Illusion"),
                mon("Snorlax", &["Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(1, 1), mv(0, 1))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(1, 2), mv(0, 2))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(1, 2), mv(0, 2))],
        ],
    });
}

#[test]
fn grassy_glide_loses_its_priority_when_the_terrain_changes_first() {
    // Grassy Glide chosen in Grassy Terrain has priority, but after Psychic Surge replaces the
    // terrain the queue is sorted again with its plain priority, so Psychic Terrain does not
    // block it.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "grassy glide resort",
        format: BSS,
        teams: [
            vec![
                mon("Snorlax", &["Body Slam"]),
                with_ability(mon("Indeedee", &["Psychic"]), "Psychic Surge"),
            ],
            vec![with_ability(
                mon("Rillaboom", &["Grassy Glide"]),
                "Grassy Surge",
            )],
        ],
        script: vec![
            [singles(sw(1)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn sleep_talk_pays_pressure_for_the_move_it_calls() {
    // Asleep after Rest, Snorlax's Sleep Talk calls Body Slam at the Pressure foe: the extra PP
    // comes off Sleep Talk.
    check(Scenario {
        name: "pressure sleep talk",
        format: BSS,
        teams: [
            vec![PokemonSet {
                stat_points: Stats::from_array([32, 0, 32, 0, 2, 0]),
                ..mon("Snorlax", &["Rest", "Sleep Talk", "Body Slam"])
            }],
            vec![with_ability(
                mon("Corviknight", &["Brave Bird"]),
                "Pressure",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn cloud_nine_suppresses_the_weather_while_it_is_out() {
    // Altaria's Cloud Nine keeps the rain from boosting Water moves, helping Hurricane's
    // accuracy or turning Weather Ball; once it switches out the rain works again, and when it
    // comes back in the sand does no damage.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 2), mv(1, 1), mv(1, 1)),
        (mv(1, 2), mv(0, 1), sw(2), mv(1, 1)),
        (sw(2), mv(0, 1), mv(0, 0), mv(0, 1)),
        (mv(0, 1), mv(0, 1), sw(2), mv(1, 2)),
        (mv(1, 1), mv(0, 2), mv(1, 1), mv(0, 1)),
    ];
    check(Scenario {
        name: "cloud nine",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Pelipper", &["Hurricane", "Weather Ball"]), "Drizzle"),
                mon("Gyarados", &["Waterfall", "Protect"]),
                with_ability(mon("Tyranitar", &["Rock Slide", "Protect"]), "Sand Stream"),
            ],
            vec![
                with_ability(mon("Altaria", &["Protect", "Hydro Pump"]), "Cloud Nine"),
                mon("Venusaur", &["Synthesis", "Weather Ball"]),
                mon("Snorlax", &["Body Slam", "Protect"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn trace_copies_a_random_foe_and_waits_for_a_traceable_one() {
    // Facing Imposter and Illusion (neither traceable), Trace keeps looking; when Garchomp
    // switches in it copies Intimidate, which then acts. A second Trace user copies at once.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), sw(2), mv(0, 0)),
        (sw(2), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(0, 0), mv(0, 0), sw(3)),
    ];
    check(Scenario {
        name: "trace",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Gardevoir", &["Protect", "Moonblast"]), "Trace"),
                mon("Snorlax", &["Protect", "Body Slam"]),
                with_ability(mon("Alakazam", &["Protect", "Psychic"]), "Trace"),
            ],
            vec![
                with_ability(mon("Ditto", &["Transform"]), "Imposter"),
                with_ability(mon("Sirfetch’d", &["Protect"]), "Illusion"),
                with_ability(mon("Garchomp", &["Protect"]), "Intimidate"),
                with_ability(mon("Pelipper", &["Protect"]), "Drizzle"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn imposter_transforms_into_the_foe_opposite() {
    // Ditto with Imposter becomes the foe across from it on entry, but not one behind a
    // Substitute; Transform then copies the other foe.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 0)),
        (sw(2), mv(0, 0), mv(0, 1), mv(0, 0)),
        (sw(0), mv(0, 0), mv(0, 2), mv(0, 0)),
        (mv(0, 1), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 2), mv(0, 0), mv(0, 1), mv(0, 0)),
    ];
    check(Scenario {
        name: "imposter",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Ditto", &["Transform"]), "Imposter"),
                mon("Snorlax", &["Protect"]),
                mon("Gyarados", &["Protect"]),
            ],
            vec![
                mon("Garchomp", &["Dragon Claw", "Protect"]),
                mon("Kangaskhan", &["Protect", "Substitute"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn a_ditto_transformed_into_a_foe_ghost_runs_maybe_trap_pokemon() {
    // Transforming into a foe makes `knownType` false, so the turn's end runs MaybeTrapPokemon
    // for the Ditto even as a Ghost type: the foes' two equally fast Shadow Tag holders (a
    // Gengar-Mega and the other Ditto, copying an identical one) tie a second time. From gen 7
    // an attack on the Ditto makes its type known at the turn's end (turn 4's Night Shade on
    // one Ditto; the other protects). Both Gengars Mega Evolve, then both Dittos come in (for Dragapults: a Ghost type, which
    // Shadow Tag does not trap) and copy the Gengar across.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mega(0, 0), mv(0, 0), mega(0, 0), mv(0, 0)),
        (mv(0, 0), sw(2), mv(0, 0), sw(2)),
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(0, 0), mv(0, 0), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
    ];
    let gengar = holding(mon("Gengar", &["Protect", "Night Shade"]), "Gengarite");
    let ditto = with_ability(mon("Ditto", &["Transform"]), "Imposter");
    check(Scenario {
        name: "imposter ghost maybe trap",
        format: VGC,
        teams: [
            vec![
                gengar.clone(),
                sponge_with("Dragapult", &["Protect"]),
                ditto.clone(),
            ],
            vec![gengar, sponge_with("Dragapult", &["Protect"]), ditto],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn mold_breaker_ignores_the_target_ability_during_its_moves() {
    // Excadrill's Charm lowers a Simple foe two stages (Venusaur's, four); its Sleep Powder puts an
    // Insomnia foe to sleep (Venusaur's fails), but its Yawn's drowsiness does not.
    let turns = [
        (mv(2, 2), mv(1, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(1, 1), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "mold breaker",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Excadrill", &["Sleep Powder", "Charm", "Yawn", "Protect"]),
                    "Mold Breaker",
                ),
                mon("Venusaur", &["Sleep Powder", "Charm"]),
            ],
            vec![
                with_ability(mon("Snorlax", &["Curse", "Protect"]), "Simple"),
                with_ability(mon("Slowbro", &["Slack Off", "Protect"]), "Insomnia"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn copycat_comeuppance_aims_at_the_last_foe_to_hit_without_a_draw() {
    // Slowbro's Copycat calls Comeuppance, whose ModifyTarget picks the last foe to hit the
    // user before any random target is drawn (it fails: that hit was not this turn).
    let turns = [
        (mv(0, 1), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(0, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "copycat comeuppance",
        format: VGC,
        teams: [
            vec![
                mon("Kangaskhan", &["Body Slam", "Protect"]),
                mon("Sylveon", &["Comeuppance", "Protect"]),
            ],
            vec![mon("Slowbro", &["Copycat"]), mon("Snorlax", &["Protect"])],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn a_fainted_cloud_nine_holder_stops_suppressing_the_weather() {
    // Altaria falls with no one to replace it: the sand hurts Venusaur and Synthesis heals by
    // the sand again at once.
    check(Scenario {
        name: "cloud nine fainted",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Tyranitar", &["Rock Slide", "Protect"]), "Sand Stream"),
                mon("Garchomp", &["Dragon Claw", "Protect"]),
            ],
            vec![
                with_ability(mon("Altaria", &["Protect", "Hurricane"]), "Cloud Nine"),
                mon("Venusaur", &["Synthesis", "Protect"]),
            ],
        ],
        script: vec![[doubles(mv(0, 0), mv(0, 1)), doubles(mv(1, 1), mv(0, 0))]; 4],
    });
}

#[test]
fn tied_residuals_keep_showdowns_gathering_order() {
    // Imposter Ditto copies Snorlax, speed included, and both seed each other at full HP in
    // Grassy Terrain: which Leech Seed drains first decides whose heal is wasted. The tied
    // handlers run in the order fieldEvent gathers them (by side, each Pokémon's own handlers
    // before the terrain's healing), as the selection sort's swaps leave it, then shuffled.
    check(Scenario {
        name: "residual gathering",
        format: BSS,
        teams: [
            vec![with_ability(mon("Ditto", &["Transform"]), "Imposter")],
            vec![with_ability(
                mon("Snorlax", &["Leech Seed", "Protect"]),
                "Grassy Surge",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn encore_takes_a_called_two_turn_move_the_user_knows() {
    // Snorlax's Copycat copies Dig; the attack turn makes Dig its last move, and as Snorlax
    // knows Dig, Garchomp's Encore locks it in (a called move it did not know would fail).
    check(Scenario {
        name: "encore called dig",
        format: BSS,
        teams: [
            vec![mon("Garchomp", &["Dig", "Encore"])],
            vec![mon("Snorlax", &["Copycat", "Dig"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn skill_swap_role_play_and_entrainment_move_real_abilities() {
    // Skill Swap trades Intimidate for Drizzle, and the target's new ability starts first;
    // Role Play copies Sand Stream; Entrainment passes abilities on. Illusion cannot be swapped
    // (by its holder either) or copied, but Entrainment replaces it (ending the disguise);
    // allies swap too, and of two swapped weather setters the user's weather stays.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(2, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 2), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(2, 2), mv(0, 0), sw(2)),
        (mv(3, 0), mv(3, 0), mv(0, 0), mv(1, 1)),
        (mv(2, 2), mv(1, -1), mv(0, 0), mv(0, 0)),
        (mv(3, 0), mv(1, -1), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "ability moves",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon(
                        "Gardevoir",
                        &["Skill Swap", "Role Play", "Entrainment", "Rest"],
                    ),
                    "Intimidate",
                ),
                with_ability(
                    mon(
                        "Indeedee",
                        &["Entrainment", "Skill Swap", "Role Play", "Rest"],
                    ),
                    "Psychic Surge",
                ),
            ],
            vec![
                with_ability(mon("Pelipper", &["Rest"]), "Drizzle"),
                with_ability(mon("Tyranitar", &["Rest"]), "Sand Stream"),
                with_ability(mon("Sirfetch’d", &["Rest", "Skill Swap"]), "Illusion"),
                mon("Snorlax", &["Rest"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn trace_cannot_be_copied_or_passed_on_but_can_be_swapped() {
    // Facing a foe with No Ability, Alakazam's Trace stays Trace: Role Play cannot copy it and
    // Entrainment cannot pass it on, but Skill Swap takes it, and it starts for its new holder.
    check(Scenario {
        name: "trace ability moves",
        format: VGC,
        teams: [
            vec![
                mon("Garchomp", &["Role Play", "Rest"]),
                mon("Kangaskhan", &["Rest", "Skill Swap"]),
            ],
            vec![
                with_ability(mon("Alakazam", &["Entrainment", "Rest"]), "Trace"),
                with_ability(mon("Pelipper", &["Rest"]), "Drizzle"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn encore_into_beak_blast_queues_its_charge() {
    // Mabosstiff used Beak Blast last; Encore changes its chosen move to Beak Blast, and the
    // re-queued action brings its heating-up action with it (drawing its own random target),
    // which runs at once: a contact move after that burns the attacker.
    check(Scenario {
        name: "encore beak blast",
        format: VGC,
        teams: [
            vec![
                mon("Delphox", &["Encore", "Protect"]),
                mon("Mabosstiff", &["Crunch", "Beak Blast"]),
            ],
            vec![
                mon("Snorlax", &["Body Slam", "Protect"]),
                mon("Kangaskhan", &["Protect", "Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(1, 1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, -2), mv(0, 1)), doubles(mv(0, 2), mv(1, 2))],
        ],
    });
}

#[test]
fn encore_into_counter_queues_its_before_turn_action() {
    // Kommo-o used Counter last; Encore changes its chosen Close Combat to Counter, and the
    // re-queued action brings Counter's before-turn action, so the hits that follow are
    // countered.
    check(Scenario {
        name: "encore counter",
        format: VGC,
        teams: [
            vec![
                mon("Delphox", &["Encore", "Protect"]),
                mon("Kommo-o", &["Close Combat", "Counter"]),
            ],
            vec![
                mon("Snorlax", &["Body Slam", "Protect"]),
                mon("Kangaskhan", &["Protect", "Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, -2), mv(0, 1)), doubles(mv(0, 2), mv(1, 2))],
        ],
    });
}

#[test]
fn leftovers_heal_at_the_end_of_the_turn() {
    // Leftovers heal 1/16 of max HP (order 5), before Leech Seed (order 8) drains: a holder at
    // full HP gains nothing first. Magic Room silences it; Knock Off takes it away.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 2), mv(0, 1)),
        (mv(1, 0), mv(0, 2), mv(1, 0), mv(0, 1)),
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(0, 1)),
        (mv(0, 1), mv(0, 2), mv(2, 1), mv(0, 1)),
        (mv(0, 1), mv(0, 2), mv(2, 2), mv(0, 1)),
    ];
    check(Scenario {
        name: "leftovers",
        format: VGC,
        teams: [
            vec![
                holding(mon("Snorlax", &["Body Slam", "Protect"]), "Leftovers"),
                mon("Venusaur", &["Leech Seed", "Protect"]),
            ],
            vec![
                mon("Garchomp", &["Dragon Claw", "Magic Room", "Knock Off"]),
                holding(mon("Kangaskhan", &["Body Slam", "Protect"]), "Leftovers"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn shell_bell_heals_an_eighth_of_the_damage_dealt() {
    // Shell Bell heals 1/8 of the move's total damage: every target of a spread move (an ally
    // too) and every hit of a multi-hit move, but not damage to a Substitute.
    let turns = [
        (mv(1, 1), mv(1, 0), mv(1, 0), mv(0, 1)),
        (mv(0, 0), mv(0, 1), mv(0, 1), mv(0, 2)),
        (mv(1, 2), mv(0, 1), mv(0, 1), mv(0, 1)),
    ];
    check(Scenario {
        name: "shell bell",
        format: VGC,
        teams: [
            vec![
                holding(
                    mon("Garchomp", &["Earthquake", "Dual Wingbeat"]),
                    "Shell Bell",
                ),
                holding(mon("Snorlax", &["Double Hit", "Protect"]), "Shell Bell"),
            ],
            vec![
                mon("Kangaskhan", &["Body Slam", "Substitute"]),
                mon("Tyranitar", &["Body Slam", "Protect"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn big_root_boosts_draining_and_seeding_heals() {
    // Big Root makes the heals of Leech Seed, Strength Sap, Ingrain, Giga Drain (also from a
    // Substitute), Aqua Ring and Drain Punch 5324/4096 times as large. Kangaskhan moves first,
    // so slow Snorlax is hurt whenever it heals.
    let turns = [
        (mv(1, 0), mv(0, 0)),
        (mv(2, 0), mv(0, 0)),
        (mv(3, 0), mv(1, 0)),
        (mv(0, 0), mv(2, 0)),
        (mv(0, 0), mv(3, 0)),
        (mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "big root",
        format: BSS,
        teams: [
            vec![holding(
                mon(
                    "Snorlax",
                    &["Giga Drain", "Leech Seed", "Strength Sap", "Ingrain"],
                ),
                "Big Root",
            )],
            vec![holding(
                mon(
                    "Kangaskhan",
                    &["Body Slam", "Substitute", "Aqua Ring", "Drain Punch"],
                ),
                "Big Root",
            )],
        ],
        script: turns
            .iter()
            .map(|&(a, b)| [singles(a), singles(b)])
            .collect(),
    });
}

#[test]
fn binding_band_makes_binding_take_a_sixth() {
    // Gyarados's Whirlpool with a Binding Band takes 1/6 of max HP a turn, even after Knock Off
    // takes the band; Snorlax's Wrap without one takes 1/8.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "binding band",
        format: BSS,
        teams: [
            vec![
                holding(mon("Gyarados", &["Whirlpool", "Protect"]), "Binding Band"),
                mon("Garchomp", &["Dragon Claw"]),
            ],
            vec![mon("Snorlax", &["Knock Off", "Wrap"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(sw(1)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn magic_room_silenced_leftovers_still_join_the_residual_sort() {
    // Under Magic Room the two equally fast Snorlax's Leftovers do nothing, but their handlers
    // are still gathered and tie, so the shuffle draws and later rolls shift.
    check(Scenario {
        name: "silenced leftovers",
        format: BSS,
        teams: [
            vec![holding(
                mon("Snorlax", &["Magic Room", "Body Slam"]),
                "Leftovers",
            )],
            vec![holding(mon("Snorlax", &["Body Slam"]), "Leftovers")],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn sitrus_berry_is_eaten_at_half_hp_even_between_hits() {
    // Snorlax eats its Sitrus Berry at the first Update at half HP or less, which comes after
    // each hit of Dual Wingbeat too.
    check(Scenario {
        name: "sitrus",
        format: BSS,
        teams: [
            vec![holding(
                mon("Snorlax", &["Body Slam", "Protect"]),
                "Sitrus Berry",
            )],
            vec![mon("Garchomp", &["Dragon Claw", "Dual Wingbeat"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn heal_block_keeps_an_oran_berry_uneaten() {
    // Psychic Noise's Heal Block makes Oran Berry's TryHeal fail, so Kangaskhan keeps it below
    // half HP until the block ends.
    check(Scenario {
        name: "oran heal block",
        format: BSS,
        teams: [
            vec![holding(mon("Kangaskhan", &["Body Slam"]), "Oran Berry")],
            vec![mon("Garchomp", &["Dragon Claw", "Psychic Noise"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn unnerve_keeps_foes_from_eating_berries() {
    // While Tyranitar's Unnerve is out, Snorlax and Kangaskhan cannot eat their berries at half
    // HP; the Update right after Tyranitar switches out lets them, before the Unnerve of
    // Corviknight coming in has started.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 2), mv(0, 1), mv(0, 2), mv(0, 1)),
        (mv(0, 2), mv(0, 1), mv(0, 2), mv(0, 1)),
        (mv(1, 0), mv(1, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 2), mv(0, 1), sw(2), mv(1, 0)),
    ];
    check(Scenario {
        name: "unnerve berries",
        format: VGC,
        teams: [
            vec![
                holding(mon("Snorlax", &["Body Slam", "Protect"]), "Sitrus Berry"),
                holding(mon("Kangaskhan", &["Body Slam", "Protect"]), "Oran Berry"),
            ],
            vec![
                with_ability(mon("Tyranitar", &["Crunch", "Protect"]), "Unnerve"),
                mon("Garchomp", &["Dragon Claw", "Protect"]),
                with_ability(mon("Corviknight", &["Protect"]), "Unnerve"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn status_berries_cure_their_status() {
    // Lum Berry is eaten as soon as Toxic lands (AfterSetStatus); Rest with a Chesto Berry
    // heals and wakes at the next Update; Rawst cures a burn, Cheri paralysis, Persim
    // confusion, but a berry for another status stays.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(1, 1), mv(1, 2), mv(3, 1), mv(0, 2)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(0, 1)),
        (sw(2), sw(3), mv(0, 1), mv(1, 2)),
        (mv(0, 0), mv(0, 0), mv(1, 1), mv(2, 2)),
        (mv(0, 0), mv(0, 0), mv(2, 1), mv(1, 2)),
    ];
    check(Scenario {
        name: "status berries",
        format: VGC,
        teams: [
            vec![
                holding(mon("Snorlax", &["Rest", "Body Slam"]), "Lum Berry"),
                holding(mon("Kangaskhan", &["Rest", "Body Slam"]), "Chesto Berry"),
                holding(mon("Gyarados", &["Rest"]), "Rawst Berry"),
                holding(mon("Venusaur", &["Rest"]), "Persim Berry"),
            ],
            vec![
                mon(
                    "Gengar",
                    &["Will-O-Wisp", "Confuse Ray", "Thunder Wave", "Toxic"],
                ),
                holding(
                    mon("Garchomp", &["Dragon Claw", "Will-O-Wisp", "Confuse Ray"]),
                    "Cheri Berry",
                ),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn leppa_berry_restores_an_empty_move() {
    // Against Pressure, Hydro Pump's 8 PP run out in four uses; Leppa Berry then gives 10 back
    // (up to the max).
    check(Scenario {
        name: "leppa",
        format: BSS,
        teams: [
            vec![holding(
                mon("Snorlax", &["Hydro Pump", "Body Slam"]),
                "Leppa Berry",
            )],
            vec![with_ability(
                PokemonSet {
                    stat_points: Stats::from_array([32, 0, 32, 0, 32, 0]),
                    ..mon("Corviknight", &["Roost", "Protect"])
                },
                "Pressure",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn bug_bite_fling_and_belch_with_berries() {
    // Belch fails before its user has eaten a berry. Bug Bite eats the target's Sitrus Berry
    // (healing the user); Fling throws Snorlax's Lum Berry, which its burned target eats and is
    // cured by; both can then Belch. Recycle brings back the flung berry; Pluck eats the
    // target's Oran Berry.
    let turns = [
        (mv(2, 1), mv(0, 1), mv(2, -2), mv(0, 0)),
        (mv(0, 1), mv(1, 2), mv(1, 1), mv(0, 0)),
        (mv(2, 1), mv(2, 0), mv(0, 1), mv(1, 2)),
        (mv(1, 2), mv(0, 1), mv(0, 1), mv(0, 0)),
    ];
    check(Scenario {
        name: "berry moves",
        format: VGC,
        teams: [
            vec![
                mon("Garchomp", &["Bug Bite", "Pluck", "Belch"]),
                holding(
                    mon("Snorlax", &["Body Slam", "Fling", "Recycle"]),
                    "Lum Berry",
                ),
            ],
            vec![
                holding(
                    mon("Kangaskhan", &["Body Slam", "Belch", "Will-O-Wisp"]),
                    "Sitrus Berry",
                ),
                holding(mon("Tyranitar", &["Rock Slide", "Belch"]), "Oran Berry"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn teatime_and_stuff_cheeks_eat_berries_regardless() {
    // Stuff Cheeks raises Defense and eats the berry even past Unnerve; Teatime makes everyone
    // in reach eat theirs, Protect or not, but not Tyranitar underground. Without a berry
    // Stuff Cheeks fails; with no berry left Teatime does nothing, which is no failure for
    // Stomping Tantrum.
    let turns = [
        (mv(2, 1), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 1)),
        (mv(0, 0), mv(1, 0), mv(0, 1), mv(0, 1)),
        (mv(1, 1), mv(1, 0), mv(0, 2), mv(1, 0)),
        (mv(2, 1), mv(2, 1), mv(0, 2), mv(1, 0)),
    ];
    check(Scenario {
        name: "teatime stuff cheeks",
        format: VGC,
        teams: [
            vec![
                holding(
                    mon("Snorlax", &["Teatime", "Belch", "Body Slam"]),
                    "Sitrus Berry",
                ),
                holding(
                    mon(
                        "Kangaskhan",
                        &["Stuff Cheeks", "Teatime", "Stomping Tantrum"],
                    ),
                    "Lum Berry",
                ),
            ],
            vec![
                holding(mon("Garchomp", &["Dragon Claw", "Protect"]), "Oran Berry"),
                holding(
                    with_ability(mon("Tyranitar", &["Dig", "Protect"]), "Unnerve"),
                    "Sitrus Berry",
                ),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn lum_aspear_and_pecha_berries() {
    // Lum Berry cures confusion at the next Update; Aspear Berry thaws a frozen Snorlax (when
    // Ice Beam freezes it); Pecha Berry cures Toxic's poison.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 1), mv(0, 0)),
        (mv(0, 1), mv(0, 1), mv(1, 2), mv(0, 0)),
        (mv(0, 1), sw(2), mv(1, 2), mv(0, 0)),
        (mv(0, 1), mv(1, 1), mv(2, 2), mv(0, 0)),
    ];
    check(Scenario {
        name: "lum aspear pecha",
        format: VGC,
        teams: [
            vec![
                holding(mon("Kangaskhan", &["Body Slam"]), "Lum Berry"),
                holding(mon("Snorlax", &["Body Slam"]), "Aspear Berry"),
                holding(mon("Gyarados", &["Protect", "Waterfall"]), "Pecha Berry"),
            ],
            vec![
                mon("Gengar", &["Confuse Ray", "Ice Beam", "Toxic"]),
                mon("Garchomp", &["Protect"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn magic_room_keeps_berries_from_working() {
    // Under Magic Room no berry is eaten at an Update, and berries eaten anyway (Bug Bite,
    // Stuff Cheeks) do nothing; once it ends, Tyranitar eats its Sitrus Berry.
    let turns = [
        (mv(1, 1), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 1), mv(2, 0), mv(0, 1), mv(0, 0)),
        (mv(1, 2), mv(1, 2), mv(0, 1), mv(0, 0)),
        (mv(1, 2), mv(0, 0), mv(0, 1), mv(0, 0)),
    ];
    check(Scenario {
        name: "magic room berries",
        format: VGC,
        teams: [
            vec![
                mon("Garchomp", &["Bug Bite", "Dragon Claw"]),
                holding(
                    mon("Snorlax", &["Magic Room", "Body Slam", "Stuff Cheeks"]),
                    "Sitrus Berry",
                ),
            ],
            vec![
                holding(mon("Kangaskhan", &["Body Slam"]), "Sitrus Berry"),
                holding(mon("Tyranitar", &["Rock Slide"]), "Sitrus Berry"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

/// A bulky Pokémon that only uses Haze (nothing happens), to measure damage on.
fn sponge(species: &str) -> PokemonSet {
    PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 32, 0]),
        ..mon(species, &["Haze"])
    }
}

/// A bulky Pokémon with the given moves.
fn sponge_with(species: &str, moves: &[&str]) -> PokemonSet {
    PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 32, 0]),
        ..mon(species, moves)
    }
}

/// Two attackers against two sponges, a pair of the attackers' choices per turn.
fn attack_sponges(
    name: &'static str,
    attackers: [PokemonSet; 2],
    turns: &[(SlotAction, SlotAction)],
) {
    let [a, b] = attackers;
    check(Scenario {
        name,
        format: VGC,
        teams: [vec![a, b], vec![sponge("Snorlax"), sponge("Slowbro")]],
        script: turns
            .iter()
            .map(|&(x, y)| [doubles(x, y), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn technician_and_tough_claws() {
    // Technician: 1.5x for Bullet Seed (25 power), not Body Slam. Tough Claws: 5325/4096 for a
    // contact move (Dragon Claw), not Rock Slide.
    attack_sponges(
        "technician tough claws",
        [
            with_ability(
                mon("Kangaskhan", &["Bullet Seed", "Body Slam"]),
                "Technician",
            ),
            with_ability(
                mon("Garchomp", &["Dragon Claw", "Rock Slide"]),
                "Tough Claws",
            ),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(1, 0))],
    );
}

#[test]
fn iron_fist_strong_jaw_mega_launcher_sharpness() {
    // Punching, biting, pulse and slicing moves get their ability's boost; others do not.
    attack_sponges(
        "punch bite",
        [
            with_ability(mon("Snorlax", &["Thunder Punch", "Body Slam"]), "Iron Fist"),
            with_ability(mon("Mabosstiff", &["Crunch", "Body Slam"]), "Strong Jaw"),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(1, 1))],
    );
    attack_sponges(
        "pulse slice",
        [
            with_ability(
                mon("Gengar", &["Dark Pulse", "Shadow Ball"]),
                "Mega Launcher",
            ),
            with_ability(
                mon("Sirfetch’d", &["Leaf Blade", "Close Combat"]),
                "Sharpness",
            ),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(1, 1))],
    );
}

#[test]
fn reckless_and_rock_head() {
    // Reckless: 1.2x for recoil moves and High Jump Kick, not Body Slam. Rock Head: no recoil
    // from Head Smash or Double-Edge.
    attack_sponges(
        "reckless rock head",
        [
            with_ability(
                mon(
                    "Kangaskhan",
                    &["Double-Edge", "Body Slam", "High Jump Kick"],
                ),
                "Reckless",
            ),
            with_ability(
                mon("Tyranitar", &["Head Smash", "Double-Edge"]),
                "Rock Head",
            ),
        ],
        &[
            (mv(0, 1), mv(0, 2)),
            (mv(1, 2), mv(1, 1)),
            (mv(2, 1), mv(0, 1)),
        ],
    );
}

#[test]
fn huge_power_pure_power_hustle_adaptability() {
    // Huge Power and Pure Power double Attack (not Special Attack); Hustle makes Attack 1.5
    // and physical moves less accurate; Adaptability makes STAB double.
    attack_sponges(
        "attack abilities",
        [
            with_ability(
                mon("Kangaskhan", &["Body Slam", "Hyper Voice"]),
                "Huge Power",
            ),
            with_ability(mon("Gardevoir", &["Body Slam", "Moonblast"]), "Pure Power"),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(1, 1))],
    );
    attack_sponges(
        "hustle adaptability",
        [
            with_ability(mon("Garchomp", &["Dragon Claw", "Draco Meteor"]), "Hustle"),
            with_ability(mon("Gyarados", &["Waterfall", "Body Slam"]), "Adaptability"),
        ],
        &[
            (mv(0, 1), mv(0, 2)),
            (mv(1, 2), mv(1, 1)),
            (mv(0, 2), mv(0, 1)),
        ],
    );
}

#[test]
fn guts_ignores_the_burn_and_strengthens_attack() {
    // A burned or poisoned Guts user hits 1.5x as hard, and the burn does not halve it.
    check(Scenario {
        name: "guts",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Kangaskhan", &["Body Slam", "Protect"]), "Guts"),
                mon("Gengar", &["Will-O-Wisp", "Toxic"]),
            ],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, -1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn sand_force_and_solar_power_in_their_weather() {
    // Sand Force: Rock, Ground and Steel moves 5325/4096 in sand (not Body Slam), and no sand
    // damage. Solar Power: Special Attack 1.5 in sun, 1/8 of max HP lost each turn.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "sand force solar power",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Kangaskhan", &["Iron Head", "Body Slam", "Rock Slide"]),
                    "Sand Force",
                ),
                with_ability(mon("Tyranitar", &["Protect"]), "Sand Stream"),
                with_ability(mon("Venusaur", &["Leaf Storm", "Body Slam"]), "Solar Power"),
                with_ability(mon("Torkoal", &["Protect"]), "Drought"),
            ],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(sw(2), sw(3)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn pinch_abilities_at_a_third_of_max_hp() {
    // Blaze, Torrent, Overgrow and Swarm: 1.5x for moves of their type once at a third of max
    // HP or less (Super Fang twice leaves a quarter).
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 1), mv(0, 2)),
        (mv(0, 1), mv(0, 2), mv(0, 1), mv(0, 2)),
        (mv(0, 1), mv(0, 2), mv(1, 0), mv(1, 0)),
    ];
    for (name, a, b) in [
        (
            "blaze torrent",
            with_ability(mon("Delphox", &["Flamethrower"]), "Blaze"),
            with_ability(mon("Gyarados", &["Waterfall"]), "Torrent"),
        ),
        (
            "overgrow swarm",
            with_ability(mon("Venusaur", &["Leaf Storm"]), "Overgrow"),
            with_ability(mon("Kleavor", &["X-Scissor"]), "Swarm"),
        ),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                vec![a, b],
                vec![
                    PokemonSet {
                        stat_points: Stats::from_array([32, 0, 32, 0, 32, 0]),
                        ..mon("Snorlax", &["Super Fang", "Haze"])
                    },
                    PokemonSet {
                        stat_points: Stats::from_array([32, 0, 32, 0, 32, 0]),
                        ..mon("Corviknight", &["Super Fang", "Haze"])
                    },
                ],
            ],
            script: turns
                .iter()
                .map(|&(w, x, y, z)| [doubles(w, x), doubles(y, z)])
                .collect(),
        });
    }
}

#[test]
fn analytic_steely_spirit_and_fairy_aura() {
    // Analytic: 5325/4096 when no one else is left to move (slow Snorlax), not for faster
    // Gengar. Steely Spirit boosts its holder's and its ally's Steel moves; Fairy Aura boosts
    // Fairy moves from anyone.
    attack_sponges(
        "analytic",
        [
            with_ability(mon("Snorlax", &["Body Slam"]), "Analytic"),
            with_ability(mon("Gengar", &["Shadow Ball"]), "Analytic"),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(0, 2), mv(0, 1))],
    );
    attack_sponges(
        "steely spirit",
        [
            with_ability(
                mon("Excadrill", &["Iron Head", "Body Slam"]),
                "Steely Spirit",
            ),
            mon("Corviknight", &["Flash Cannon", "Body Slam"]),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(1, 1))],
    );
    attack_sponges(
        "fairy aura",
        [
            with_ability(mon("Sylveon", &["Moonblast", "Hyper Voice"]), "Fairy Aura"),
            mon("Gardevoir", &["Dazzling Gleam", "Psychic"]),
        ],
        &[(mv(0, 1), mv(0, 0)), (mv(1, 0), mv(1, 2))],
    );
}

#[test]
fn rivalry_depends_on_gender() {
    // Rivalry: 1.25x against the same gender, 0.75x against the other, nothing against a
    // genderless target.
    let gendered = |set: PokemonSet, g: &str| PokemonSet {
        gender: Some(g.into()),
        ..set
    };
    check(Scenario {
        name: "rivalry",
        format: VGC,
        teams: [
            vec![
                gendered(
                    with_ability(mon("Kangaskhan", &["Body Slam"]), "Rivalry"),
                    "F",
                ),
                gendered(
                    with_ability(mon("Garchomp", &["Dragon Claw"]), "Rivalry"),
                    "M",
                ),
            ],
            vec![gendered(sponge("Snorlax"), "F"), sponge("Metagross")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn stakeout_sniper_super_luck_supreme_overlord() {
    // Stakeout doubles against a foe that switched in this turn. With Focus Energy, Super Luck
    // makes Body Slam always crit, and Sniper makes a crit 1.5x stronger.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "stakeout",
        format: BSS,
        teams: [
            vec![with_ability(mon("Mabosstiff", &["Crunch"]), "Stakeout")],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(sw(1))],
        ],
    });
    attack_sponges(
        "crit abilities",
        [
            with_ability(
                mon("Kangaskhan", &["Focus Energy", "Body Slam"]),
                "Super Luck",
            ),
            with_ability(mon("Sirfetch’d", &["Focus Energy", "Leaf Blade"]), "Sniper"),
        ],
        &[(mv(0, 0), mv(0, 0)), (mv(1, 1), mv(1, 2))],
    );
    // Supreme Overlord counts the fainted teammates when it switches in: Final Gambit from
    // two leads leaves it 1.2x stronger.
    check(Scenario {
        name: "supreme overlord",
        format: VGC,
        teams: [
            vec![
                mon("Pikachu", &["Final Gambit"]),
                mon("Alakazam", &["Final Gambit"]),
                with_ability(mon("Kingambit", &["Iron Head"]), "Supreme Overlord"),
                mon("Garchomp", &["Dragon Claw"]),
            ],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn mega_launcher_heal_pulse_and_fainted_abilities() {
    // Mega Launcher's Heal Pulse heals 3/4 of max HP. A Future Sight lands after its Rivalry
    // user has fainted (with no one to replace it): the ability no longer counts.
    let gendered = |set: PokemonSet, g: &str| PokemonSet {
        gender: Some(g.into()),
        ..set
    };
    check(Scenario {
        name: "heal pulse fainted rivalry",
        format: VGC,
        teams: [
            vec![
                gendered(
                    with_ability(
                        mon("Gardevoir", &["Future Sight", "Final Gambit"]),
                        "Rivalry",
                    ),
                    "F",
                ),
                with_ability(
                    mon("Slowbro", &["Heal Pulse", "Body Slam"]),
                    "Mega Launcher",
                ),
            ],
            vec![
                gendered(mon("Kangaskhan", &["Body Slam", "Haze"]), "F"),
                gendered(sponge("Snorlax"), "F"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(1, 1)), doubles(mv(0, -2), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, -1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn equally_fast_steely_spirit_and_fairy_aura_holders_tie() {
    // Two equally fast Steely Spirit holders and two equally fast Fairy Aura holders: their
    // BasePower handlers are shuffled on every move, whatever its type.
    let bulky = |set: PokemonSet| PokemonSet {
        stat_points: Stats::from_array([32, 0, 32, 0, 32, 0]),
        ..set
    };
    check(Scenario {
        name: "aura ties",
        format: VGC,
        teams: [
            vec![
                bulky(with_ability(
                    mon("Excadrill", &["Iron Head", "Body Slam"]),
                    "Steely Spirit",
                )),
                bulky(with_ability(
                    mon("Excadrill", &["Iron Head", "Body Slam"]),
                    "Steely Spirit",
                )),
            ],
            vec![
                bulky(with_ability(
                    mon("Sylveon", &["Moonblast", "Hyper Voice"]),
                    "Fairy Aura",
                )),
                bulky(with_ability(
                    mon("Sylveon", &["Moonblast", "Hyper Voice"]),
                    "Fairy Aura",
                )),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 2)), doubles(mv(0, 1), mv(1, 0))],
            [doubles(mv(1, 1), mv(0, 2)), doubles(mv(1, 0), mv(0, 2))],
            [doubles(mv(0, 2), mv(0, 1)), doubles(mv(0, 2), mv(0, 1))],
        ],
    });
}

#[test]
fn fire_mane_strengthens_fire_moves() {
    // Champions' Fire Mane: Fire moves 1.5x, physical or special; others unchanged.
    attack_sponges(
        "fire mane",
        [
            with_ability(mon("Arcanine", &["Flare Blitz", "Body Slam"]), "Fire Mane"),
            with_ability(mon("Delphox", &["Flamethrower", "Psychic"]), "Fire Mane"),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(1, 1))],
    );
}

#[test]
fn ate_abilities_and_liquid_voice_change_move_types() {
    // Pixilate, Aerilate, Refrigerate and Dragonize turn Normal moves (not Weather Ball) into
    // their type with 4915/4096 power, so Body Slam hits a Ghost; Electrify after them makes the
    // move Electric but keeps the boost. Liquid Voice makes sound moves Water.
    check(Scenario {
        name: "ate abilities",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Sylveon", &["Hyper Voice", "Weather Ball", "Body Slam"]),
                    "Pixilate",
                ),
                with_ability(mon("Corviknight", &["Body Slam", "Brave Bird"]), "Aerilate"),
                with_ability(mon("Glalie", &["Body Slam", "Ice Shard"]), "Refrigerate"),
                with_ability(
                    mon("Primarina", &["Hyper Voice", "Moonblast"]),
                    "Liquid Voice",
                ),
            ],
            vec![sponge("Gengar"), mon("Pikachu", &["Electrify", "Haze"])],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 1)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(1, 1), mv(1, 1)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(2, 2), mv(0, 1)), doubles(mv(0, 0), mv(0, 1))],
        ],
    });
    check(Scenario {
        name: "dragonize liquid voice",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Garchomp", &["Body Slam", "Dragon Claw"]), "Dragonize"),
                with_ability(
                    mon("Primarina", &["Hyper Voice", "Moonblast"]),
                    "Liquid Voice",
                ),
            ],
            vec![sponge("Snorlax"), sponge("Torkoal")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn refrigerate_turns_normal_moves_ice() {
    // Refrigerate: Body Slam becomes a boosted Ice move; Ice Shard is unchanged.
    attack_sponges(
        "refrigerate",
        [
            with_ability(mon("Glalie", &["Body Slam", "Ice Shard"]), "Refrigerate"),
            mon("Garchomp", &["Body Slam"]),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(1, 2), mv(0, 1))],
    );
}

#[test]
fn compound_eyes_and_no_guard_accuracy() {
    // Compound Eyes: 5325/4096 accuracy (Focus Blast, Stone Edge). No Guard: moves from or at
    // its holder never miss, even one underground; a Self-Destruct user's own No Guard no
    // longer counts (it is at 0 HP when accuracy is checked).
    attack_sponges(
        "compound eyes",
        [
            with_ability(mon("Alakazam", &["Focus Blast"]), "Compound Eyes"),
            with_ability(mon("Tyranitar", &["Stone Edge"]), "Compound Eyes"),
        ],
        &[
            (mv(0, 1), mv(0, 2)),
            (mv(0, 2), mv(0, 1)),
            (mv(0, 1), mv(0, 2)),
        ],
    );
    check(Scenario {
        name: "no guard",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Golurk", &["Stone Edge", "Self-Destruct"]), "No Guard"),
                mon("Garchomp", &["Dynamic Punch"]),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Excadrill", &["Dig", "Haze"]),
                with_ability(sponge("Slowbro"), "No Guard"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 1)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 2)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn scrappy_hits_ghosts_and_ignores_intimidate() {
    // Scrappy: Normal and Fighting moves hit a Ghost type (neutrally); Intimidate does not
    // lower its Attack.
    check(Scenario {
        name: "scrappy",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Kangaskhan", &["Body Slam", "Close Combat"]), "Scrappy"),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                with_ability(sponge("Gengar"), "Intimidate"),
                sponge("Slowbro"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn infiltrator_passes_substitutes_screens_and_safeguard() {
    // Infiltrator: Body Slam hits past a Substitute and Reflect, Toxic past Safeguard; a
    // Pokémon without it is stopped by all three.
    check(Scenario {
        name: "infiltrator",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Gengar", &["Body Slam", "Toxic"]), "Infiltrator"),
                mon("Kangaskhan", &["Body Slam", "Toxic"]),
            ],
            vec![
                mon("Snorlax", &["Substitute", "Reflect", "Haze"]),
                mon("Slowbro", &["Safeguard", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(1, 2), mv(1, 2)), doubles(mv(2, 0), mv(1, 0))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(2, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn long_reach_makes_no_contact() {
    // Long Reach: Body Slam no longer touches a Spiky Shield user or a Beak Blast user.
    check(Scenario {
        name: "long reach",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Kangaskhan", &["Body Slam"]), "Long Reach"),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Venusaur", &["Spiky Shield", "Haze"]),
                sponge_with("Corviknight", &["Beak Blast", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 1))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(1, 0), mv(0, 1))],
        ],
    });
}

#[test]
fn toxic_counter_resets_in_a_switch_in_handler() {
    // tox's onSwitchIn is a SwitchIn handler like the rest: after Explosion's double faint,
    // the faster Volcarona's entry hazards end the battle before badly poisoned Snorlax's
    // handler runs, so its counter is not reset.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "toxic counter after an ended battle",
        format: BSS,
        teams: [
            vec![
                mon(
                    "Forretress",
                    &["Stealth Rock", "Spikes", "Protect", "Explosion"],
                ),
                mon("Snorlax", &["Protect"]),
            ],
            vec![
                mon("Alakazam", &["Toxic", "Recover"]),
                mon("Volcarona", &["Roost"]),
            ],
        ],
        script: vec![
            [singles(sw(1)), singles(mv(0, 0))],
            [singles(sw(0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(sw(1))],
            [singles(mv(2, 0)), singles(sw(0))],
            [singles(mv(3, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn future_sight_into_a_substitute_runs_no_after_move_secondary() {
    // Future Sight's hit runs afterMoveSecondaryEvent only for targets its damage reached: a
    // Substitute that takes it leaves Snorlax's Red Card alone (Alakazam stays in).
    check(Scenario {
        name: "future sight into a substitute",
        format: BSS,
        teams: [
            vec![
                mon("Alakazam", &["Future Sight", "Protect"]),
                mon("Gengar", &["Protect"]),
            ],
            vec![holding(
                mon("Snorlax", &["Substitute", "Protect"]),
                "Red Card",
            )],
        ],
        script: singles_turns(&[(0, 0), (1, 1), (1, 1), (1, 1)]),
    });
}

#[test]
fn after_move_has_no_handlers_once_its_user_and_target_are_gone() {
    // Healing Wish's user faints, and it is its own target: runEvent('AfterMove') gathers no
    // handlers, so the two equally fast White Herb holders' onAnyAfterMove do not tie (no
    // shuffle); the damage rolls after line up.
    let turns = [
        (mv(0, 0), mv(0, 1), mv(0, 1), mv(0, 1)),
        (mv(0, 1), mv(0, 1), mv(0, 1), mv(0, 1)),
    ];
    check(Scenario {
        name: "after move without handlers",
        format: VGC,
        teams: [
            vec![
                mon("Gardevoir", &["Healing Wish"]),
                mon("Snorlax", &["Facade"]),
                mon("Clefable", &["Facade"]),
            ],
            vec![
                holding(mon("Snorlax", &["Facade"]), "White Herb"),
                holding(mon("Snorlax", &["Facade"]), "White Herb"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn magician_after_dragon_darts_steals_from_its_last_target() {
    // Dragon Darts at two foes: its hit loop's damage array keeps the last hit's entry only, so
    // `move.hitTargets` is the second target alone, and Magician steals from it (not from the
    // faster first target). Found by engine-all's sweeps.
    check(Scenario {
        name: "magician dragon darts",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Delphox", &["Dragon Darts"]), "Magician"),
                mon("Snorlax", &["Calm Mind"]),
            ],
            vec![
                holding(mon("Dragapult", &["Calm Mind"]), "Sitrus Berry"),
                holding(mon("Snorlax", &["Calm Mind"]), "Leftovers"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn metronome_item_volatile_regained_in_one_move_goes_last() {
    // Alakazam Tricks Snorlax's Metronome away; Snorlax's own Trick then ends its `metronome`
    // (TryMove, the item gone) and takes the item back, which starts it again after Perish
    // Song's volatile.
    check(Scenario {
        name: "metronome volatile regained",
        format: BSS,
        teams: [
            vec![holding(
                mon("Snorlax", &["Calm Mind", "Perish Song", "Trick"]),
                "Metronome",
            )],
            vec![holding(
                mon("Alakazam", &["Calm Mind", "Trick"]),
                "Leftovers",
            )],
        ],
        script: singles_turns(&[(0, 0), (1, 0), (2, 1)]),
    });
}

#[test]
fn try_trap_runs_the_immunity_event() {
    // At the end of the turn, `trapped`'s TrapPokemon handler calls tryTrap. Its
    // runStatusImmunity('trapped') ran the Immunity event (underground with Magnet Rise, Dig's
    // and Magnet Rise's handlers tied and drew a shuffle); since Showdown fa76963dc its
    // runTrappingImmunity runs none, so no draw: the damage rolls after line up.
    check(Scenario {
        name: "try trap immunity",
        format: BSS,
        teams: [
            vec![mon("Excadrill", &["Magnet Rise", "Dig", "Protect"])],
            vec![mon("Snorlax", &["Block", "Body Slam"])],
        ],
        script: singles_turns(&[(0, 0), (1, 1), (1, 1), (1, 1)]),
    });
}

#[test]
fn skill_link_and_toxic_debris() {
    // Skill Link: Bullet Seed always hits 5 times; Population Bomb makes no accuracy check per
    // hit. Toxic Debris: a physical hit lays Toxic Spikes on the attacker's side, up to two
    // layers; a special hit does not.
    check(Scenario {
        name: "skill link toxic debris",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Kangaskhan", &["Bullet Seed", "Population Bomb"]),
                    "Skill Link",
                ),
                mon("Gardevoir", &["Psychic", "Body Slam"]),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                with_ability(sponge("Glimmora"), "Toxic Debris"),
                sponge("Slowbro"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 2), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn steel_roller_through_a_substitute_ends_the_terrain() {
    // Steel Roller's AfterSubDamage ends the terrain too.
    check(Scenario {
        name: "steel roller sub",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Excadrill", &["Steel Roller", "Haze"]),
                "Psychic Surge",
            )],
            vec![mon("Snorlax", &["Substitute", "Haze"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn sheer_force_with_life_orb() {
    // Sheer Force with Life Orb: Flamethrower and Crunch lose their secondaries for 5325/4096
    // power and take no Life Orb recoil; Dragon Claw (no secondary) gets no boost and pays the
    // recoil; Electro Shot (hasSheerForceBoost, in rain) is boosted and still pays it.
    check(Scenario {
        name: "sheer force life orb",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(
                        mon(
                            "Garchomp",
                            &["Flamethrower", "Crunch", "Dragon Claw", "Electro Shot"],
                        ),
                        "Sheer Force",
                    ),
                    "Life Orb",
                ),
                with_ability(mon("Pelipper", &["Haze"]), "Drizzle"),
            ],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(3, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn sheer_force_with_kings_rock_shell_bell_and_rapid_spin() {
    // Sheer Force drops Crunch's secondary before King's Rock adds its flinch, which stays;
    // Shell Bell does not heal after a Sheer Force move; a Sheer Force Rapid Spin leaves the
    // hazards and does not raise Speed.
    check(Scenario {
        name: "sheer force items",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(mon("Mabosstiff", &["Crunch", "Rapid Spin"]), "Sheer Force"),
                    "King's Rock",
                ),
                holding(
                    with_ability(mon("Kangaskhan", &["Crunch", "Body Slam"]), "Sheer Force"),
                    "Shell Bell",
                ),
            ],
            vec![
                sponge_with("Snorlax", &["Spikes", "Body Slam"]),
                sponge_with("Slowbro", &["Haze", "Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(1, 2))],
            [doubles(mv(1, 1), mv(0, 1)), doubles(mv(1, 1), mv(1, 1))],
            [doubles(mv(0, 2), mv(1, 2)), doubles(mv(1, 2), mv(0, 0))],
        ],
    });
}

#[test]
fn parental_bond_hits_twice() {
    // Parental Bond: Body Slam hits again for a quarter, Seismic Toss again in full; a spread
    // move aimed at two Pokémon hits once; Fling (noparentalbond) once.
    check(Scenario {
        name: "parental bond",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon(
                        "Kangaskhan",
                        &["Body Slam", "Seismic Toss", "Rock Slide", "Fling"],
                    ),
                    "Parental Bond",
                ),
                mon("Snorlax", &["Haze"]),
            ],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "parental bond fling",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(mon("Kangaskhan", &["Fling"]), "Parental Bond"),
                "Iron Ball",
            )],
            vec![sponge("Snorlax")],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
}

#[test]
fn piercing_drill_and_unseen_fist_hit_through_protection() {
    // A contact move from Piercing Drill or Unseen Fist gets through Protect and Quick Guard for
    // a quarter of the damage; Rock Slide (no contact) is blocked, and Wide Guard holds.
    check(Scenario {
        name: "piercing drill",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Excadrill", &["Iron Head", "Rock Slide", "Bullet Punch"]),
                    "Piercing Drill",
                ),
                with_ability(
                    mon("Kommo-o", &["Close Combat", "Mach Punch"]),
                    "Unseen Fist",
                ),
            ],
            vec![
                sponge_with("Snorlax", &["Protect", "Quick Guard", "Wide Guard", "Haze"]),
                sponge_with("Slowbro", &["Protect", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(2, 1), mv(1, 2)), doubles(mv(3, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 1)), doubles(mv(2, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn eelevate_floats_and_grows_on_knockouts() {
    // Eelevate: Tyranitar's Earthquake misses its holder, a Mold Breaker Excadrill's does not;
    // Smack Down grounds it. Knocking a Pokémon out raises its best stat.
    check(Scenario {
        name: "eelevate",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Garchomp", &["Dragon Claw", "Protect"]), "Eelevate"),
                mon("Pikachu", &["Protect"]),
            ],
            vec![
                with_ability(
                    mon("Excadrill", &["Earthquake", "Smack Down"]),
                    "Mold Breaker",
                ),
                mon("Tyranitar", &["Earthquake", "Haze"]),
                sponge("Slowbro"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(1, 1), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn eelevate_counts_a_future_sight_knockout() {
    // A Future Sight that knocks a Pokémon out counts for Eelevate (its user is the faint's
    // source), though Destiny Bond would ignore it.
    check(Scenario {
        name: "eelevate future sight",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Alakazam", &["Future Sight", "Psychic", "Protect"]),
                "Eelevate",
            )],
            vec![mon("Garchomp", &["Protect", "Haze"]), sponge("Snorlax")],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn infiltrator_tri_attack_stays_out_of_safeguard() {
    // An Infiltrator's own secondary statuses get past Safeguard, but Tri Attack's random
    // status (set by its secondary's onHit without the move as the effect) does not.
    check(Scenario {
        name: "infiltrator tri attack",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Gengar", &["Tri Attack", "Body Slam"]),
                "Infiltrator",
            )],
            vec![sponge_with("Snorlax", &["Safeguard", "Haze", "Rest"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

/// A bulky Pokémon with the given ability and moves.
fn wall(species: &str, ability: &str, moves: &[&str]) -> PokemonSet {
    with_ability(sponge_with(species, moves), ability)
}

/// Two attackers against two walls; the walls use their first move every turn.
fn attack_walls(
    name: &'static str,
    attackers: [PokemonSet; 2],
    walls: [PokemonSet; 2],
    turns: &[(SlotAction, SlotAction)],
) {
    check(Scenario {
        name,
        format: VGC,
        teams: [attackers.to_vec(), walls.to_vec()],
        script: turns
            .iter()
            .map(|&(x, y)| [doubles(x, y), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn multiscale_and_thick_fat() {
    // Multiscale halves the damage taken at full HP only. Thick Fat halves the attacking stat
    // for Fire and Ice moves.
    attack_walls(
        "multiscale thick fat",
        [
            mon("Garchomp", &["Ice Beam", "Flamethrower"]),
            mon("Weavile", &["Ice Punch", "Ice Shard", "Body Slam"]),
        ],
        [
            wall("Dragonite", "Multiscale", &["Haze"]),
            wall("Snorlax", "Thick Fat", &["Haze"]),
        ],
        &[
            (mv(0, 1), mv(0, 2)),
            (mv(0, 1), mv(1, 2)),
            (mv(1, 2), mv(2, 2)),
        ],
    );
}

#[test]
fn filter_and_solid_rock() {
    // Filter and Solid Rock make a super-effective hit 0.75 (chained with the screens and Life
    // Orb), and leave other hits alone.
    check(Scenario {
        name: "filter solid rock",
        format: VGC,
        teams: [
            vec![
                holding(mon("Machamp", &["Close Combat", "Body Slam"]), "Life Orb"),
                holding(mon("Raichu", &["Thunderbolt", "Ice Beam"]), "Expert Belt"),
            ],
            vec![
                wall("Snorlax", "Filter", &["Reflect", "Haze"]),
                wall("Slowbro", "Solid Rock", &["Light Screen", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn fluffy_punk_rock_and_friend_guard() {
    // Fluffy doubles Fire damage and halves contact damage (both: neutral). Punk Rock powers
    // up its holder's sound moves and halves the sound damage it takes. Friend Guard makes the
    // damage to its holder's ally 0.75, not to itself.
    attack_walls(
        "fluffy punk rock friend guard",
        [
            mon("Arcanine", &["Flamethrower", "Fire Punch", "Body Slam"]),
            with_ability(mon("Primarina", &["Hyper Voice", "Moonblast"]), "Punk Rock"),
        ],
        [
            wall("Snorlax", "Fluffy", &["Hyper Voice"]),
            wall("Slowbro", "Friend Guard", &["Haze"]),
        ],
        &[
            (mv(0, 1), mv(0, 0)),
            (mv(1, 1), mv(1, 1)),
            (mv(2, 1), mv(0, 0)),
            (mv(2, 2), mv(1, 2)),
        ],
    );
    attack_walls(
        "punk rock target",
        [
            mon("Arcanine", &["Hyper Voice", "Body Slam"]),
            mon("Primarina", &["Hyper Voice", "Moonblast"]),
        ],
        [
            wall("Snorlax", "Punk Rock", &["Haze"]),
            wall("Slowbro", "Friend Guard", &["Haze"]),
        ],
        &[(mv(0, 0), mv(0, 0)), (mv(1, 1), mv(1, 2))],
    );
}

#[test]
fn fur_coat_and_marvel_scale() {
    // Fur Coat doubles Defense, also against Psyshock. Marvel Scale makes Defense 1.5 once
    // its holder has a status.
    check(Scenario {
        name: "fur coat marvel scale",
        format: VGC,
        teams: [
            vec![
                mon("Machamp", &["Body Slam", "Psyshock", "Thunder Wave"]),
                mon("Garchomp", &["Body Slam", "Psyshock"]),
            ],
            vec![
                wall("Snorlax", "Marvel Scale", &["Haze"]),
                wall("Slowbro", "Fur Coat", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn grass_pelt_in_grassy_terrain() {
    // Grass Pelt makes Defense 1.5 in Grassy Terrain (not Special Defense), until it ends.
    attack_walls(
        "grass pelt",
        [
            with_ability(mon("Rillaboom", &["Body Slam", "Psychic"]), "Grassy Surge"),
            mon("Machamp", &["Body Slam"]),
        ],
        [
            wall("Snorlax", "Grass Pelt", &["Haze"]),
            wall("Slowbro", "No Ability", &["Haze"]),
        ],
        &[
            (mv(0, 1), mv(0, 1)),
            (mv(1, 1), mv(0, 2)),
            (mv(0, 1), mv(0, 1)),
            (mv(0, 1), mv(0, 1)),
            (mv(0, 1), mv(0, 1)),
            (mv(0, 1), mv(0, 1)),
        ],
    );
}

#[test]
fn heatproof_and_water_bubble() {
    // Heatproof halves Fire moves' attacking stat and a burn's damage. Water Bubble halves
    // Fire moves too, cannot be burned, and doubles its holder's Water moves.
    check(Scenario {
        name: "heatproof water bubble",
        format: VGC,
        teams: [
            vec![
                mon("Arcanine", &["Flamethrower", "Will-O-Wisp", "Fire Punch"]),
                mon("Gengar", &["Will-O-Wisp", "Shadow Ball"]),
            ],
            vec![
                wall("Snorlax", "Heatproof", &["Haze"]),
                wall("Slowbro", "Water Bubble", &["Scald", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(0, 2), mv(1, 1)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(2, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 2))],
        ],
    });
}

#[test]
fn purifying_salt_blocks_statuses_and_ghost_moves() {
    // Purifying Salt: no status (Rest fails too), no Yawn, half the attacking stat for Ghost
    // moves.
    check(Scenario {
        name: "purifying salt",
        format: VGC,
        teams: [
            vec![
                mon("Gengar", &["Shadow Ball", "Toxic", "Yawn"]),
                mon("Arcanine", &["Will-O-Wisp", "Body Slam", "Thunder Wave"]),
            ],
            vec![
                wall("Garganacl", "Purifying Salt", &["Rest", "Haze"]),
                wall("Slowbro", "No Ability", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 1), mv(2, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn dry_skin_absorbs_water_and_feels_the_weather() {
    // Dry Skin: a Water move heals a quarter instead (nothing at full HP, but it still
    // fails), Surf included; Fire moves get 1.25 times the power; rain heals an eighth each
    // turn, sun takes an eighth.
    check(Scenario {
        name: "dry skin",
        format: VGC,
        teams: [
            vec![
                mon("Blastoise", &["Hydro Pump", "Surf", "Rain Dance"]),
                mon("Charizard", &["Flamethrower", "Sunny Day", "Protect"]),
            ],
            vec![
                wall("Snorlax", "Dry Skin", &["Haze"]),
                wall("Slowbro", "Dry Skin", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 0), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(2, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn unaware_ignores_the_other_sides_stages() {
    // An Unaware target ignores the user's attacking stages (and accuracy); an Unaware user
    // ignores the target's defensive stages and evasion.
    check(Scenario {
        name: "unaware",
        format: VGC,
        teams: [
            vec![
                sponge_with("Garchomp", &["Swords Dance", "Dragon Claw", "Double Team"]),
                wall("Clefable", "Unaware", &["Calm Mind", "Moonblast"]),
            ],
            vec![
                wall("Snorlax", "Unaware", &["Swords Dance", "Bite"]),
                wall(
                    "Slowbro",
                    "No Ability",
                    &["Amnesia", "Double Team", "Iron Defense"],
                ),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(1, 2), mv(1, 0))],
            [doubles(mv(2, 0), mv(1, 1)), doubles(mv(1, 1), mv(2, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(1, 2), mv(1, 0))],
            [doubles(mv(0, 0), mv(1, 2)), doubles(mv(1, 2), mv(1, 0))],
        ],
    });
}

#[test]
fn battle_armor_and_shell_armor_stop_critical_hits() {
    // Battle Armor and Shell Armor stop critical hits, even from moves that always land one.
    attack_walls(
        "battle armor shell armor",
        [
            mon("Weavile", &["Frost Breath", "Storm Throw"]),
            mon("Garchomp", &["Focus Energy", "Dragon Claw"]),
        ],
        [
            wall("Snorlax", "Battle Armor", &["Haze"]),
            wall("Slowbro", "Shell Armor", &["Haze"]),
        ],
        &[
            (mv(0, 1), mv(0, 0)),
            (mv(1, 2), mv(1, 1)),
            (mv(0, 2), mv(1, 2)),
        ],
    );
}

#[test]
fn heavy_metal_and_light_metal_change_weight() {
    // Heavy Metal doubles its holder's weight, Light Metal halves it: Heavy Slam, Low Kick and
    // Grass Knot follow.
    check(Scenario {
        name: "heavy light metal",
        format: VGC,
        teams: [
            vec![
                mon("Garchomp", &["Heavy Slam", "Low Kick", "Grass Knot"]),
                with_ability(
                    mon("Corviknight", &["Heavy Slam", "Low Kick"]),
                    "Heavy Metal",
                ),
            ],
            vec![
                wall("Corviknight", "Light Metal", &["Haze"]),
                wall("Slowbro", "Heavy Metal", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 1), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn mold_breaker_breaks_defensive_abilities() {
    // A Mold Breaker user's moves ignore Multiscale, Dry Skin, Battle Armor, Heavy Metal, Fur
    // Coat and Unaware; its ally's do not.
    check(Scenario {
        name: "mold breaker defensive",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon(
                        "Excadrill",
                        &["Iron Head", "Liquidation", "Frost Breath", "Heavy Slam"],
                    ),
                    "Mold Breaker",
                ),
                mon("Blastoise", &["Hydro Pump", "Frost Breath", "Swords Dance"]),
            ],
            vec![
                wall("Dragonite", "Multiscale", &["Haze"]),
                wall("Snorlax", "Dry Skin", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "mold breaker defensive 2",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon(
                        "Excadrill",
                        &["Body Slam", "Frost Breath", "Heavy Slam", "Swords Dance"],
                    ),
                    "Mold Breaker",
                ),
                mon("Blastoise", &["Body Slam", "Frost Breath", "Heavy Slam"]),
            ],
            vec![
                wall("Snorlax", "Battle Armor", &["Haze"]),
                wall("Slowbro", "Heavy Metal", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 1), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 2), mv(2, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "mold breaker defensive 3",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Excadrill", &["Swords Dance", "Body Slam"]),
                    "Mold Breaker",
                ),
                mon("Blastoise", &["Swords Dance", "Body Slam"]),
            ],
            vec![
                wall("Snorlax", "Unaware", &["Calm Mind"]),
                wall("Slowbro", "Fur Coat", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(1, 1), mv(1, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(1, 2), mv(1, 2)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn defensive_ability_handlers_tie_with_equally_fast_ones() {
    // Equally fast Pokémon: Water Bubble's onSourceModifySpA ties with Torrent's onModifySpA
    // (both priority 5), Multiscale's onSourceModifyDamage with Sniper's onModifyDamage, and
    // two Unaware holders' onAnyModifyBoost handlers; each tie draws a shuffle.
    check(Scenario {
        name: "defensive ties",
        format: VGC,
        teams: [
            vec![
                wall("Slowbro", "Torrent", &["Scald", "Focus Energy"]),
                wall("Slowbro", "Sniper", &["Focus Energy", "Body Slam"]),
            ],
            vec![
                wall("Slowbro", "Water Bubble", &["Haze"]),
                wall("Slowbro", "Multiscale", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    attack_walls(
        "unaware ties",
        [
            wall("Slowbro", "Unaware", &["Scald", "Body Slam"]),
            wall("Slowbro", "No Ability", &["Scald", "Body Slam"]),
        ],
        [
            wall("Slowbro", "Unaware", &["Haze"]),
            wall("Slowbro", "No Ability", &["Haze"]),
        ],
        &[
            (mv(0, 1), mv(1, 2)),
            (mv(1, 2), mv(0, 1)),
            (mv(1, 1), mv(1, 1)),
        ],
    );
}

#[test]
fn water_bubble_gained_while_burned_cures_the_burn() {
    // A burned Pokémon given Water Bubble by Skill Swap is cured at the next Update.
    check(Scenario {
        name: "water bubble cure",
        format: VGC,
        teams: [
            vec![
                mon("Arcanine", &["Will-O-Wisp", "Body Slam"]),
                with_ability(mon("Slowbro", &["Skill Swap", "Haze"]), "Water Bubble"),
            ],
            vec![
                wall("Snorlax", "No Ability", &["Haze"]),
                wall("Garchomp", "No Ability", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn an_instructed_helping_hand_multiplies_again() {
    // Instruct makes Helping Hand restart on the same ally: its 1.5 becomes 2.25. Parental
    // Bond's second hit makes a missed Steel Beam a multi-hit move, which costs no HP.
    check(Scenario {
        name: "instructed helping hand",
        format: VGC,
        teams: [
            vec![
                mon("Cofagrigus", &["Helping Hand"]),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![mon("Scolipede", &["Instruct", "Haze"]), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, -2), mv(0, 2)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, -2), mv(0, 2)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
    attack_walls(
        "parental bond steel beam",
        [
            with_ability(mon("Kangaskhan", &["Steel Beam"]), "Parental Bond"),
            mon("Snorlax", &["Double Team"]),
        ],
        [
            wall("Snorlax", "No Ability", &["Double Team"]),
            wall("Slowbro", "No Ability", &["Double Team"]),
        ],
        &[(mv(0, 1), mv(0, 0)); 5],
    );
}

#[test]
fn glaive_rush_ties_with_chilly_reception_before_moving() {
    // After Glaive Rush, Chilly Reception's priority-charge volatile and glaiverush both have
    // BeforeMove handlers at priority 100: they tie, which draws a shuffle.
    check(Scenario {
        name: "glaive rush chilly reception",
        format: BSS,
        teams: [
            vec![
                mon("Arcanine-Hisui", &["Glaive Rush", "Chilly Reception"]),
                sponge_with("Snorlax", &["Body Slam"]),
            ],
            vec![sponge_with("Slowbro", &["Body Slam"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn ally_switch_leaves_a_healing_wish_dormant_for_switch_ins() {
    // Healing Wish waits for a hurt Pokémon. Once Ally Switch has run its onSwap for a healthy
    // one, Showdown's fieldEvent takes its state for a stale volatile: a hurt Pokémon switching
    // into the position later is not healed.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "dormant healing wish",
        format: VGC,
        teams: [
            vec![
                mon("Diggersby", &["Healing Wish"]),
                mon("Skarmory", &["Ally Switch", "Protect"]),
                sponge_with("Vileplume", &["Haze", "Protect"]),
                sponge_with("Mr. Rime", &["Haze"]),
            ],
            vec![
                mon("Garchomp", &["Body Slam"]),
                mon("Snorlax", &["Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 2), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(0, 2))],
            [doubles(mv(1, 0), sw(3)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(sw(2), mv(0, 0)), doubles(mv(0, 2), mv(0, 2))],
        ],
    });
}

#[test]
fn metal_burst_leaves_a_substitute_at_half_points() {
    // Metal Burst returns 1.5 times the damage taken, unrounded: on a Substitute it can leave
    // half a point (which Showdown's state shows as no `hp`), and a later hit of the same
    // whole number does not break it.
    check(Scenario {
        name: "metal burst substitute",
        format: BSS,
        teams: [
            vec![sponge_with("Steelix", &["Metal Burst", "Body Slam"])],
            vec![sponge_with(
                "Snorlax",
                &["Substitute", "Body Slam", "Protect"],
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
        ],
    });
}

#[test]
fn a_called_charge_move_remembers_its_redirected_target() {
    // twoturnmove's targetLoc is the location chosen for a move used directly, but where its
    // (redirected) target is for a called one: Copycat's Bounce goes for the Rage Powder user.
    check(Scenario {
        name: "called bounce target",
        format: VGC,
        teams: [
            vec![
                mon("Chandelure", &["Bounce", "Protect"]),
                mon("Farfetch’d", &["Copycat", "Protect"]),
            ],
            vec![
                sponge_with("Avalugg", &["Rage Powder", "Haze"]),
                sponge_with("Snorlax", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn a_ghost_curse_aimed_at_its_own_position_curses_a_random_foe() {
    // Ally Switch moves the Curse user into the position it aimed at (its ally's): getTarget
    // finds no target, and Curse's onModifyMove makes it randomNormal.
    check(Scenario {
        name: "curse after ally switch",
        format: VGC,
        teams: [
            vec![sponge("Snorlax"), sponge("Slowbro")],
            vec![
                mon("Polteageist", &["Curse"]),
                mon("Tauros", &["Ally Switch", "Protect"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, -2), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(1, 0))],
        ],
    });
}

#[test]
fn burn_up_drops_an_added_type() {
    // Burn Up's setType replaces the types, so a type Trick-or-Treat added goes too: Crunch is
    // no longer super effective on the Ghost it was.
    check(Scenario {
        name: "burn up added type",
        format: BSS,
        teams: [
            vec![sponge_with("Salazzle", &["Burn Up", "Haze"])],
            vec![sponge_with(
                "Weavile",
                &["Trick-or-Treat", "Crunch", "Haze"],
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn disable_stops_a_called_move_that_goes_on() {
    // Copycat's Raging Fury becomes the user's last move once the rampage repeats it, though
    // the user does not know it: Disable takes it, and the rampage stops when it would go on.
    check(Scenario {
        name: "disable called rampage",
        format: VGC,
        teams: [
            vec![sponge_with("Emboar", &["Copycat"]), sponge("Snorlax")],
            vec![
                sponge_with("Absol", &["Disable", "Quick Attack"]),
                mon("Garchomp", &["Raging Fury", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(0, 2))],
        ],
    });
}

#[test]
fn an_older_stall_counter_ends_the_battle_before_protect_ends() {
    // Volatiles are visited in the order they were added: a stall counter from an earlier
    // Protect comes before this turn's protect volatile. When Perish Song's end knocks out the
    // last foe, the stall counter's turn processes the faint and ends the battle, leaving the
    // protect volatile in place.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "stall before protect",
        format: BSS,
        teams: [
            vec![
                mon("Gengar", &["Perish Song"]),
                sponge_with("Snorlax", &["Protect", "Haze"]),
            ],
            vec![sponge_with("Slowbro", &["Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(sw(1)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn dry_skin_absorbing_a_move_counts_as_a_failure() {
    // Dry Skin's null from TryHit is a failure: Stomping Tantrum doubles next turn.
    check(Scenario {
        name: "dry skin failure",
        format: BSS,
        teams: [
            vec![mon("Blastoise", &["Hydro Pump", "Stomping Tantrum"])],
            vec![wall("Snorlax", "Dry Skin", &["Haze"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn unaware_ignores_accuracy_drops_but_not_from_a_fainted_holder() {
    // An Unaware target ignores the user's lowered accuracy. An Unaware Explosion user is at 0
    // HP when it hits, so its handler (an onAny one, which needs HP) no longer ignores the
    // targets' Defense.
    check(Scenario {
        name: "unaware accuracy explosion",
        format: VGC,
        teams: [
            vec![
                sponge_with("Garchomp", &["Dragon Claw"]),
                wall("Clefable", "Unaware", &["Calm Mind", "Explosion"]),
            ],
            vec![
                wall("Snorlax", "Unaware", &["Mud-Slap", "Iron Defense"]),
                wall("Slowbro", "No Ability", &["Mud-Slap", "Iron Defense"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 1), mv(1, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 1), mv(1, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(1, 0), mv(0, 1))],
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn unaware_ties_in_gyro_ball_future_sight_and_for_the_fainted() {
    // Equally fast Unaware holders tie whenever a ModifyBoost runs: in Gyro Ball's
    // getStat('spe') for both Pokémon, and in getActionSpeed. A Future Sight user that has left
    // runs none for its own stats, nor does a Pokémon that fainted before acting.
    attack_walls(
        "unaware gyro ball",
        [
            wall("Slowbro", "Unaware", &["Gyro Ball"]),
            wall("Slowbro", "No Ability", &["Gyro Ball"]),
        ],
        [
            wall("Slowbro", "Unaware", &["Haze"]),
            wall("Slowbro", "No Ability", &["Haze"]),
        ],
        &[(mv(0, 1), mv(0, 2)), (mv(0, 2), mv(0, 1))],
    );
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "unaware future sight",
        format: VGC,
        teams: [
            vec![
                mon("Alakazam", &["Future Sight", "Protect"]),
                wall("Slowbro", "Unaware", &["Haze"]),
                wall("Snorlax", "No Ability", &["Haze"]),
            ],
            vec![
                wall("Slowbro", "Unaware", &["Haze"]),
                wall("Slowbro", "No Ability", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(sw(2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "unaware fainted action",
        format: VGC,
        teams: [
            vec![
                wall("Slowbro", "Unaware", &["Scald"]),
                mon("Ditto", &["Body Slam"]),
            ],
            vec![
                wall("Slowbro", "Unaware", &["Haze"]),
                mon("Garchomp", &["Close Combat"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 2))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 1))],
        ],
    });
}

#[test]
fn damage_modifiers_chain_in_handler_order() {
    // Sniper (on a critical hit), Expert Belt and Filter chain by their holders' speed and
    // sub-order: the 4096ths round differently in another order.
    check(Scenario {
        name: "damage modifier order",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(mon("Machamp", &["Focus Energy", "Cross Chop"]), "Sniper"),
                    "Expert Belt",
                ),
                holding(
                    with_ability(
                        sponge_with("Machamp", &["Focus Energy", "Cross Chop"]),
                        "Sniper",
                    ),
                    "Expert Belt",
                ),
            ],
            vec![
                wall("Snorlax", "Filter", &["Recover"]),
                wall("Steelix", "Filter", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

/// An attacker with full Attack and Special Attack points.
fn hitter(species: &str, ability: &str, moves: &[&str]) -> PokemonSet {
    PokemonSet {
        stat_points: Stats::from_array([0, 32, 0, 32, 0, 0]),
        ..with_ability(mon(species, moves), ability)
    }
}

#[test]
fn sturdy_stops_one_hit_kos_and_holds_on_from_full_hp() {
    // Sturdy's onTryHit: Fissure fails (a failure, so Stomping Tantrum doubles), with no
    // accuracy roll. Its onDamage leaves 1 HP after a knockout blow from full HP only.
    check(Scenario {
        name: "sturdy",
        format: BSS,
        teams: [
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Fissure", "Stomping Tantrum", "Dragon Claw"],
            )],
            vec![with_ability(
                mon("Alakazam", &["Haze", "Recover"]),
                "Sturdy",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn mold_breaker_breaks_sturdy() {
    // A Mold Breaker's Fissure rolls for accuracy against Sturdy, and its knockout blow from full
    // HP knocks out; another Pokémon's Fissure still fails.
    attack_walls(
        "mold breaker sturdy",
        [
            hitter("Excadrill", "Mold Breaker", &["Iron Head", "Fissure"]),
            hitter("Garchomp", "No Ability", &["Fissure", "Dragon Claw"]),
        ],
        [
            with_ability(mon("Gengar", &["Haze"]), "Sturdy"),
            with_ability(mon("Alakazam", &["Haze"]), "Sturdy"),
        ],
        &[
            (mv(0, 2), mv(0, 1)),
            (mv(1, 1), mv(1, 1)),
            (mv(1, 1), mv(0, 1)),
        ],
    );
}

#[test]
fn disguise_takes_the_first_hit_then_busts() {
    // Disguise: a Mold Breaker's hit does full damage and leaves it up. Gastro Acid fails on it
    // (cantsuppress). Bullet Seed's first hit does nothing and busts it; the Update after that
    // hit makes Mimikyu Mimikyu-Busted and takes 1/8 of its max HP, and the later hits do full
    // damage, as does every hit after.
    check(Scenario {
        name: "disguise",
        format: VGC,
        teams: [
            vec![
                hitter(
                    "Garchomp",
                    "No Ability",
                    &["Gastro Acid", "Dragon Claw", "Protect"],
                ),
                hitter(
                    "Tyranitar",
                    "No Ability",
                    &["Bullet Seed", "Crunch", "Protect"],
                ),
            ],
            vec![
                wall("Mimikyu", "Disguise", &["Haze", "Swords Dance"]),
                wall("Excadrill", "Mold Breaker", &["Drill Run", "Protect"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, -1))],
            [doubles(mv(1, 1), mv(1, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 1), mv(2, 0)), doubles(mv(0, 0), mv(0, -1))],
        ],
    });
}

#[test]
fn disguise_busting_resets_types_and_is_ignored_when_transformed() {
    // An Imposter Ditto copies Mimikyu's Disguise but ignores it (notransform). Busting a Soaked
    // Mimikyu resets its types to Ghost and Fairy (setSpecies), so Shadow Ball is super
    // effective again. A Ditto that switches in later copies Mimikyu-Busted.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "disguise transform",
        format: VGC,
        teams: [
            vec![
                wall("Mimikyu", "Disguise", &["Haze", "Protect"]),
                wall("Gengar", "No Ability", &["Soak", "Confuse Ray", "Haze"]),
            ],
            vec![
                mon("Alakazam", &["Shadow Ball", "Haze"]),
                with_ability(mon("Ditto", &["Transform"]), "Imposter"),
                mon("Snorlax", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, -1)), doubles(mv(0, -2), mv(0, 0))],
            [doubles(mv(0, 0), mv(1, -1)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 0), mv(2, 0)), doubles(mv(0, 1), sw(2))],
            [doubles(mv(0, 0), mv(2, 0)), doubles(mv(1, 0), sw(1))],
            [doubles(mv(0, 0), mv(2, 0)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn disguise_busts_when_mimikyu_hits_itself_in_confusion() {
    // A confusion self-hit is move damage: Disguise takes it and busts. Busting resets the stored
    // stats (setSpecies), so Power Trick's swap is undone (its volatile stays) and later
    // self-hits use Mimikyu's own Attack and Defense.
    check(Scenario {
        name: "disguise confusion",
        format: BSS,
        teams: [
            vec![wall(
                "Mimikyu",
                "Disguise",
                &["Power Trick", "Swords Dance"],
            )],
            vec![mon("Gengar", &["Confuse Ray", "Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn disguise_shields_nothing_behind_a_substitute_and_keeps_its_ability_through_baton_pass() {
    // A hit on Mimikyu's Substitute ignores Disguise: it can be critical and super effective.
    // Gastro Acid passed by Baton Pass drops off Disguise (onCopy), which still busts.
    check(Scenario {
        name: "disguise substitute",
        format: BSS,
        teams: [
            vec![wall("Mimikyu", "Disguise", &["Substitute", "Haze"])],
            vec![mon("Excadrill", &["Haze", "Bullet Punch"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
    check(Scenario {
        name: "disguise baton pass",
        format: BSS,
        teams: [
            vec![
                mon("Snorlax", &["Baton Pass"]),
                wall("Mimikyu", "Disguise", &["Haze"]),
            ],
            vec![mon("Alakazam", &["Gastro Acid", "Shadow Ball"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn thermal_exchange_turns_fire_into_attack() {
    // Thermal Exchange: each Fire hit raises Attack, an ally's Lava Plume too, but not a Mold
    // Breaker's Fire Fang or a hit on its Substitute; no burn (an ally's Will-O-Wisp fails, so
    // its Stomping Tantrum doubles). A
    // burned Pokémon that gains it by Skill Swap is cured at the next Update, and its next Fire
    // hit raises its Attack.
    let foes = doubles(mv(0, 1), mv(0, 1));
    check(Scenario {
        name: "thermal exchange",
        format: VGC,
        teams: [
            vec![
                wall(
                    "Baxcalibur",
                    "Thermal Exchange",
                    &["Swords Dance", "Substitute", "Skill Swap", "Recover"],
                ),
                mon(
                    "Arcanine",
                    &[
                        "Will-O-Wisp",
                        "Lava Plume",
                        "Flamethrower",
                        "Stomping Tantrum",
                    ],
                ),
            ],
            vec![
                wall("Excadrill", "Mold Breaker", &["Fire Fang"]),
                mon("Torkoal", &["Flame Charge"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(1, 0)), foes],
            [doubles(mv(1, 0), mv(0, -1)), foes],
            [doubles(mv(3, 0), mv(3, 2)), foes],
            [doubles(mv(3, 0), mv(0, 1)), foes],
            [doubles(mv(2, 1), mv(0, 2)), foes],
            [doubles(mv(0, 0), mv(2, 1)), foes],
        ],
    });
}

#[test]
fn stalwart_keeps_to_its_target() {
    // Stalwart: the holder's moves ignore Follow Me and follow their target through Ally Switch
    // (tracksTarget); under Gastro Acid Follow Me draws them again.
    check(Scenario {
        name: "stalwart",
        format: VGC,
        teams: [
            vec![
                hitter("Archaludon", "Stalwart", &["Dragon Pulse", "Flash Cannon"]),
                hitter("Garchomp", "No Ability", &["Dragon Claw", "Protect"]),
            ],
            vec![
                wall(
                    "Clefable",
                    "No Ability",
                    &["Follow Me", "Ally Switch", "Haze"],
                ),
                wall("Snorlax", "No Ability", &["Haze", "Gastro Acid"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(1, 1), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn mold_breaker_leaves_unbreakable_abilities_alone() {
    // Mold Breaker ignores only `breakable` abilities. During its user's moves these still act:
    // the target's Illusion ends on a hit (so Transform can copy it), its Toxic Debris lays Toxic
    // Spikes, its Pressure takes extra PP, and the user's ally's Steely Spirit powers up Steel
    // moves (onAllyBasePower).
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "mold breaker unbreakable",
        format: VGC,
        teams: [
            vec![
                wall("Excadrill", "Mold Breaker", &["Iron Head", "Haze"]),
                wall("Corviknight", "Steely Spirit", &["Haze", "Transform"]),
            ],
            vec![
                wall("Zoroark", "Illusion", &["Haze"]),
                wall("Slowbro", "Toxic Debris", &["Haze"]),
                wall("Snorlax", "Pressure", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(sw(2), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn mold_breaker_leaves_unbreakable_field_abilities_alone() {
    // Cloud Nine (a target's) still cancels the rain's boost to a Mold Breaker's Liquidation,
    // Fairy Aura (a target's, onAnyBasePower) still powers up its Play Rough, and its ally's
    // Unnerve still stops a target eating its Sitrus Berry at the hit's Update.
    check(Scenario {
        name: "mold breaker unbreakable field",
        format: VGC,
        teams: [
            vec![
                hitter(
                    "Excadrill",
                    "Mold Breaker",
                    &["Liquidation", "Play Rough", "Haze"],
                ),
                wall("Pelipper", "Unnerve", &["Rain Dance", "Haze"]),
            ],
            vec![
                holding(
                    with_ability(mon("Slowbro", &["Haze"]), "Cloud Nine"),
                    "Sitrus Berry",
                ),
                holding(wall("Clefable", "Fairy Aura", &["Haze"]), "Sitrus Berry"),
            ],
        ],
        script: vec![
            [doubles(mv(2, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn thermal_exchange_gained_while_burned_cures_the_burn() {
    // A burned Pokémon given Thermal Exchange by Skill Swap is cured at the next Update, and a
    // Fire hit then raises its Attack.
    check(Scenario {
        name: "thermal exchange cure",
        format: VGC,
        teams: [
            vec![
                mon("Arcanine", &["Will-O-Wisp", "Flamethrower", "Haze"]),
                wall("Baxcalibur", "Thermal Exchange", &["Skill Swap", "Protect"]),
            ],
            vec![
                wall("Snorlax", "No Ability", &["Recover"]),
                wall("Garchomp", "No Ability", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 0), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn a_confused_unaware_pokemon_hits_itself_with_its_own_boosts() {
    // A confusion self-hit counts the confused Pokémon's own Attack and Defense stages, even
    // with Unaware: Unaware never ignores its holder's stages, and the self-hit makes the
    // confused Pokémon its own target, so other Unaware holders (an ally's, a foe's) ignore
    // nothing either. Their onAnyModifyBoost handlers still tie.
    check(Scenario {
        name: "unaware confusion",
        format: VGC,
        teams: [
            vec![
                wall("Snorlax", "Unaware", &["Swords Dance", "Iron Defense"]),
                wall("Clefable", "Unaware", &["Calm Mind"]),
            ],
            vec![
                mon("Gengar", &["Confuse Ray", "Calm Mind"]),
                wall("Slowbro", "Unaware", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn a_multi_stat_boost_with_one_stat_maxed_raises_the_others() {
    // At +6 Defense, Bulk Up still raises Attack and Clangorous Soul the other stats (costing
    // its HP): both succeed, so the Stomping Tantrums after them are not doubled. Iron Defense
    // at +6 fails, and the next Stomping Tantrums double.
    attack_walls(
        "one stat maxed",
        [
            sponge_with("Snorlax", &["Iron Defense", "Bulk Up", "Stomping Tantrum"]),
            sponge_with(
                "Kommo-o",
                &["Iron Defense", "Clangorous Soul", "Stomping Tantrum"],
            ),
        ],
        [
            wall("Slowbro", "No Ability", &["Recover"]),
            wall("Clefable", "No Ability", &["Recover"]),
        ],
        &[
            (mv(0, 0), mv(0, 0)),
            (mv(0, 0), mv(0, 0)),
            (mv(0, 0), mv(0, 0)),
            (mv(1, 0), mv(1, 0)),
            (mv(2, 1), mv(2, 2)),
            (mv(0, 0), mv(0, 0)),
            (mv(2, 1), mv(2, 2)),
        ],
    );
}

#[test]
fn a_stalwart_pokemon_recharges_at_its_last_target() {
    // The recharge turn is queued at the last move's target location. Showdown's Recharge has no
    // target type and draws a random foe, unless a Stalwart user's original target (the Pokémon
    // at that location when the turn began) is still active: the foe its Hyper Beam hit stays,
    // the other switches out, and no target is drawn.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "stalwart recharge",
        format: VGC,
        teams: [
            vec![
                hitter("Archaludon", "Stalwart", &["Hyper Beam", "Flash Cannon"]),
                hitter("Garchomp", "No Ability", &["Hyper Beam", "Dragon Claw"]),
            ],
            vec![
                wall("Snorlax", "No Ability", &["Recover"]),
                wall("Slowbro", "No Ability", &["Recover"]),
                wall("Clefable", "No Ability", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(1, 1)), doubles(sw(2), mv(0, 0))],
            [doubles(mv(1, 2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn an_infiltrator_defog_lowers_evasion_behind_a_substitute() {
    // Defog's onHit skips the evasion drop on a Pokémon behind a Substitute, unless the move
    // infiltrates (Infiltrator).
    for (name, ability) in [
        ("infiltrator defog", "Infiltrator"),
        ("defog substitute", "No Ability"),
    ] {
        check(Scenario {
            name,
            format: BSS,
            teams: [
                vec![wall("Tyranitar", "No Ability", &["Substitute", "Haze"])],
                vec![with_ability(
                    mon("Klefki", &["Defog", "Calm Mind"]),
                    ability,
                )],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(1, 0))],
                [singles(mv(1, 0)), singles(mv(1, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
            ],
        });
    }
}

#[test]
fn dry_skin_absorbs_a_liquid_voice_perish_song() {
    // Liquid Voice makes Perish Song a Water move; Perish Song runs each Pokémon's TryHit, so
    // Dry Skin (a foe's or an ally's, not the user's own) absorbs it and gets no perish count.
    check(Scenario {
        name: "liquid voice perish song",
        format: VGC,
        teams: [
            vec![
                wall("Slowbro", "Liquid Voice", &["Perish Song", "Haze"]),
                wall("Snorlax", "Dry Skin", &["Haze"]),
            ],
            vec![
                wall("Clefable", "Dry Skin", &["Haze"]),
                wall("Gengar", "No Ability", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn equally_fast_unnerve_holders_tie_when_a_berry_is_tried() {
    // A Sitrus Berry holder below half HP tries to eat it at every Update; the TryEatItem event
    // gathers both foes' Unnerve handlers, which tie when equally fast (and stop the eating).
    check(Scenario {
        name: "unnerve ties",
        format: VGC,
        teams: [
            vec![
                holding(
                    wall("Snorlax", "No Ability", &["Belly Drum", "Haze"]),
                    "Sitrus Berry",
                ),
                wall("Slowbro", "No Ability", &["Haze"]),
            ],
            vec![
                wall("Houndoom", "Unnerve", &["Snarl"]),
                wall("Houndoom", "Unnerve", &["Snarl"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn future_sight_aimed_at_the_users_own_position_targets_the_user() {
    // Alakazam aims Future Sight at its ally's position, but Ally Switch moves it there first:
    // getTarget gives a future move its own user, so Future Sight lands on that position.
    check(Scenario {
        name: "future sight own position",
        format: VGC,
        teams: [
            vec![
                wall("Avalugg", "No Ability", &["Ally Switch", "Haze"]),
                mon("Alakazam", &["Future Sight", "Haze"]),
            ],
            vec![
                wall("Snorlax", "No Ability", &["Haze"]),
                wall("Slowbro", "No Ability", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, -1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn unnerve_starts_before_the_hazards_of_pokemon_switching_in_with_it() {
    // Glimmora sets Toxic Spikes, then its Explosion knocks out Pikachu and itself, so Slowbro
    // and the faster Jolteon replace them together (one SwitchIn event). Unnerve's handler has
    // priority 1, so it starts before the Toxic Spikes poison Jolteon: its Lum Berry is not
    // eaten, then or later. (Switches chosen for a turn run one at a time instead.)
    check(Scenario {
        name: "unnerve hazards",
        format: BSS,
        teams: [
            vec![
                mon("Glimmora", &["Toxic Spikes", "Explosion"]),
                with_ability(mon("Slowbro", &["Protect"]), "Unnerve"),
            ],
            vec![
                mon("Pikachu", &["Calm Mind"]),
                holding(mon("Jolteon", &["Protect"]), "Lum Berry"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn a_fainted_cloud_nine_holder_no_longer_suppresses_the_weather() {
    // Persian's Cloud Nine holds off Tyranitar's sandstorm until Persian faints to its own
    // Memento; the sandstorm then hurts Snorlax and Pikachu at the end of that turn.
    check(Scenario {
        name: "cloud nine fainted",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Persian", &["Memento", "Protect"]), "Cloud Nine"),
                mon("Snorlax", &["Protect", "Calm Mind"]),
            ]),
            twice(vec![
                with_ability(mon("Tyranitar", &["Protect", "Calm Mind"]), "Sand Stream"),
                mon("Pikachu", &["Protect", "Calm Mind"]),
            ]),
        ],
        script: vec![
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn life_orb_costs_nothing_to_set_up_future_sight_and_hurts_when_it_lands() {
    // Future Sight's first turn is not a hit, so Life Orb takes nothing; when it lands two turns
    // later the user (still in) loses a tenth of its max HP.
    check(Scenario {
        name: "life orb future sight",
        format: BSS,
        teams: [
            vec![holding(
                mon("Alakazam", &["Future Sight", "Calm Mind"]),
                "Life Orb",
            )],
            vec![mon("Snorlax", &["Calm Mind"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn a_u_turn_user_knocked_out_by_life_orb_is_replaced_not_switched() {
    // Night Shade (50 each) wears Dragapult down to 13 HP; its Life Orb U-turn then knocks it out, which clears the
    // U-turn's switch: Dragapult is replaced at the end of the turn instead.
    check(Scenario {
        name: "u-turn life orb faint",
        format: BSS,
        teams: [
            vec![
                holding(mon("Dragapult", &["U-turn", "Dragon Dance"]), "Life Orb"),
                mon("Snorlax", &["Calm Mind"]),
            ],
            vec![mon("Lopunny", &["Night Shade", "Calm Mind"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn recycle_fails_while_its_user_holds_an_item() {
    // Snorlax eats its Sitrus Berry after the second Super Fang; Lopunny's Trick then hands it
    // an Iron Ball, so its Recycle fails until the ball is gone.
    check(Scenario {
        name: "recycle holding",
        format: BSS,
        teams: [
            vec![holding(
                mon("Snorlax", &["Recycle", "Calm Mind"]),
                "Sitrus Berry",
            )],
            vec![holding(
                mon("Lopunny", &["Super Fang", "Trick"]),
                "Iron Ball",
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn sleep_talk_cannot_call_charge_moves() {
    // Asleep from Sleep Powder, Snorlax's Sleep Talk has nothing to call and fails: Meteor Beam
    // charges (unlike Solar Beam, it has no nosleeptalk flag, so only the charge flag rules it out).
    check(Scenario {
        name: "sleep talk charge",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Sleep Talk", "Meteor Beam"])],
            vec![mon("Roserade", &["Sleep Powder", "Swords Dance"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn hazards_run_in_the_order_they_were_set() {
    // Stealth Rock was set before Toxic Spikes, so it knocks out the worn-down Beedrill before
    // Beedrill (a grounded Poison type) can absorb the Toxic Spikes, which then poison Snorlax.
    let sw = |team_index| SlotAction::Switch { team_index };
    check_legal(
        Scenario {
            name: "hazard order",
            format: BSS,
            teams: [
                vec![mon(
                    "Glimmora",
                    &["Super Fang", "Stealth Rock", "Toxic Spikes", "Protect"],
                )],
                vec![
                    mon("Beedrill", &["Quiver Dance"]),
                    mon("Snorlax", &["Protect"]),
                ],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(sw(1))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
                [singles(mv(3, 0)), singles(sw(0))],
                [singles(mv(3, 0)), singles(mv(0, 0))],
            ],
        },
        &[(3, Player::P2), (5, Player::P2)],
    );
}

/// A Gyro Ball user: Gyro Ball's power (25 times the target's Speed over the user's, after every
/// ModifySpe modifier) shows each target's Speed. Garchomp hits hard enough that a doubled Speed
/// shows in the damage; the weak Alakazam lets frail targets survive many hits (and Min mode's
/// critical hits).
fn gyro_baller(species: &str) -> PokemonSet {
    mon(species, &["Gyro Ball", "Protect"])
}

#[test]
fn chlorophyll_and_swift_swim_double_speed_in_their_weather() {
    // Garchomp's Gyro Ball (before Abomasnow sets the weather each turn) hits harder at Venusaur
    // (Chlorophyll) in sun and at Golurk (Swift Swim) in rain, and at neither otherwise.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(2, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 0)),
    ];
    check(Scenario {
        name: "chlorophyll swift swim",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Venusaur", &["Iron Defense"]), "Chlorophyll"),
                with_ability(mon("Golurk", &["Iron Defense"]), "Swift Swim"),
            ]),
            twice(vec![
                gyro_baller("Garchomp"),
                mon("Abomasnow", &["Sunny Day", "Rain Dance", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn sand_rush_and_slush_rush_double_speed_and_sand_rush_shields_from_sand() {
    // Venusaur (Sand Rush) is faster in sandstorm and takes no sandstorm damage; Golurk (Slush
    // Rush) is faster in snow. Garchomp's Gyro Ball comes before Abomasnow sets the weather.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(2, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 0)),
    ];
    check(Scenario {
        name: "sand rush slush rush",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Venusaur", &["Iron Defense"]), "Sand Rush"),
                with_ability(mon("Golurk", &["Iron Defense"]), "Slush Rush"),
            ]),
            twice(vec![
                gyro_baller("Garchomp"),
                mon("Abomasnow", &["Sandstorm", "Snowscape", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn surge_surfer_in_electric_terrain_and_quick_feet_with_a_status() {
    // Raichu-Alola (Surge Surfer) is twice as fast in Electric Terrain. Arcanine (Quick Feet),
    // once paralysed, is 1.5 times as fast instead of half as fast. Garchomp's Gyro Ball comes
    // before Pikachu's moves.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 2)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 0)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 0)),
    ];
    check(Scenario {
        name: "surge surfer quick feet",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Raichu-Alola", &["Iron Defense"]), "Surge Surfer"),
                with_ability(mon("Arcanine", &["Iron Defense"]), "Quick Feet"),
            ]),
            twice(vec![
                gyro_baller("Garchomp"),
                mon("Pikachu", &["Electric Terrain", "Thunder Wave", "Protect"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn unburden_doubles_speed_once_its_item_is_gone() {
    // Corviknight's Leftovers are knocked off, and Hawlucha eats its Sitrus Berry: both get the
    // unburden volatile and twice their Speed. Trick hands Hawlucha Leftovers (no boost while it
    // holds an item); Gastro Acid ends Corviknight's (the ability's End). Hawlucha's Baton Pass
    // does not pass the volatile: its ability's End removes it before volatiles are copied.
    // Alakazam's Gyro Ball comes before Lopunny's moves, so it measures the turn before's.
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(0, 2)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(3, 2)),
        (mv(0, 0), mv(0, 0), mv(0, 2), mv(2, 1)),
        (mv(1, 0), mv(0, 0), mv(0, 1), mv(1, 2)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 1)),
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 2)),
    ];
    check(Scenario {
        name: "unburden",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(mon("Hawlucha", &["Iron Defense", "Baton Pass"]), "Unburden"),
                    "Sitrus Berry",
                ),
                holding(
                    with_ability(mon("Corviknight", &["Iron Defense"]), "Unburden"),
                    "Leftovers",
                ),
                mon("Snorlax", &["Iron Defense"]),
                mon("Arcanine", &["Iron Defense"]),
            ],
            vec![
                gyro_baller("Alakazam"),
                holding(
                    mon(
                        "Lopunny",
                        &["Knock Off", "Super Fang", "Trick", "Gastro Acid"],
                    ),
                    "Leftovers",
                ),
                mon("Snorlax", &["Iron Defense"]),
                mon("Arcanine", &["Iron Defense"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn speed_boost_raises_speed_at_the_end_of_each_full_turn() {
    // Blaziken's Speed Boost: +1 Speed at the end of each turn it began on the field, not the
    // turn it switches back in, and not while Gastro Acid suppresses it.
    let sw = |team_index| SlotAction::Switch { team_index };
    check_legal(
        Scenario {
            name: "speed boost",
            format: BSS,
            teams: [
                vec![
                    with_ability(mon("Blaziken", &["Calm Mind"]), "Speed Boost"),
                    mon("Snorlax", &["Calm Mind"]),
                ],
                vec![mon("Snorlax", &["Calm Mind", "Gastro Acid"])],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(sw(1)), singles(mv(0, 0))],
                [singles(sw(0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(1, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
            ],
        },
        &[(1, Player::P1), (2, Player::P1)],
    );
}

#[test]
fn prankster_raises_status_moves_except_against_dark_foes() {
    // Lopunny's Prankster Taunt beats the faster Jolteon's Calm Mind; Incineroar (Dark) is immune
    // to a Prankster Taunt, but its ally Tyranitar (Dark) is not to a Prankster Thunder Wave.
    // Once the taunt ends, Lopunny's Body Slam (not a status move) comes after Jolteon's Iron
    // Defense.
    let turns = [
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(1, -2), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 1), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(2, 1), mv(0, 0), mv(1, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "prankster",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(
                    mon("Lopunny", &["Taunt", "Thunder Wave", "Body Slam"]),
                    "Prankster",
                ),
                mon("Tyranitar", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Jolteon", &["Calm Mind", "Iron Defense"]),
                mon("Incineroar", &["Calm Mind"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn gale_wings_raises_flying_moves_at_full_hp() {
    // At full HP Corviknight's Brave Bird goes first, before the faster Jolteon's Iron Defense;
    // after its recoil it goes after.
    check(Scenario {
        name: "gale wings",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Corviknight", &["Brave Bird"]),
                "Gale Wings",
            )],
            vec![mon("Jolteon", &["Iron Defense"])],
        ],
        script: (0..4)
            .map(|_| [singles(mv(0, 0)), singles(mv(0, 0))])
            .collect(),
    });
}

#[test]
fn quick_draw_sometimes_moves_first_with_an_attack() {
    // Slowbro's Quick Draw moves it first 3 times in 10 with Body Slam (before Jolteon's Iron
    // Defense), but never rolls for Calm Mind.
    check(Scenario {
        name: "quick draw",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Slowbro", &["Body Slam", "Calm Mind"]),
                "Quick Draw",
            )],
            vec![mon("Jolteon", &["Iron Defense"])],
        ],
        script: [0, 0, 1, 0, 0, 1, 0]
            .iter()
            .map(|&m| [singles(mv(m, 0)), singles(mv(0, 0))])
            .collect(),
    });
}

#[test]
fn stall_moves_last_within_its_priority() {
    // Jolteon's Stall makes its Body Slam come after the slower Snorlax's Iron Defense, but its
    // Quick Attack (+1) still comes first.
    check(Scenario {
        name: "stall",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Jolteon", &["Body Slam", "Quick Attack"]),
                "Stall",
            )],
            vec![mon("Snorlax", &["Iron Defense"])],
        ],
        script: [0, 1, 0, 1]
            .iter()
            .map(|&m| [singles(mv(m, 0)), singles(mv(0, 0))])
            .collect(),
    });
}

#[test]
fn quick_draw_rolls_again_for_a_move_encore_requeues() {
    // Jolteon's Encore turns Slowbro's Calm Mind into Body Slam before Slowbro moves; the new
    // action is resolved as at the turn's start, so Quick Draw rolls for it.
    check(Scenario {
        name: "quick draw encore",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Slowbro", &["Body Slam", "Calm Mind"]),
                "Quick Draw",
            )],
            vec![mon("Jolteon", &["Encore", "Iron Defense"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn a_recharge_turn_has_no_category_for_prankster_or_quick_draw() {
    // Showdown's recharge turn runs a move that does not exist, with no category: Prankster does
    // not raise Lopunny's (Jolteon's Payback still comes first, not doubled), and Quick Draw rolls
    // for Slowbro's.
    check(Scenario {
        name: "recharge category",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Lopunny", &["Hyper Beam"]), "Prankster"),
                with_ability(mon("Slowbro", &["Hyper Beam"]), "Quick Draw"),
            ]),
            twice(vec![
                mon("Jolteon", &["Payback", "Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 1), mv(0, 0))],
        ],
    });
}

#[test]
fn prankster_gained_mid_turn_boosts_a_move_already_queued() {
    // Mamoswine's Skill Swap gives its ally Snorlax Prankster; the queue's next re-sort works
    // Snorlax's priority out again, which marks its Thunder Wave pranksterBoosted, so Liepard
    // (Dark) is immune to it.
    check(Scenario {
        name: "prankster skill swap",
        format: VGC,
        teams: [
            twice(vec![
                mon("Liepard", &["Calm Mind"]),
                mon("Garchomp", &["Calm Mind"]),
            ]),
            twice(vec![
                with_ability(mon("Mamoswine", &["Skill Swap", "Protect"]), "Prankster"),
                mon("Snorlax", &["Thunder Wave", "Calm Mind"]),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, -2), mv(0, 1))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 1))],
        ],
    });
}

#[test]
fn equally_fast_frozen_targets_tie_after_a_spread_move() {
    // Blizzard freezes the two equally fast Snorlax now and then; after a spread move hits both
    // while frozen, their frz handlers (onAfterMoveSecondary) tie and draw a shuffle.
    check(Scenario {
        name: "frozen ties",
        format: VGC,
        teams: [
            twice(vec![
                mon("Abomasnow", &["Blizzard", "Protect"]),
                mon("Glalie", &["Blizzard", "Protect"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: (0..6)
            .map(|_| [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn volt_absorb_and_water_absorb_heal_from_their_type() {
    // Snorlax (Volt Absorb) and Audino (Water Absorb) take no damage from Electric and Water
    // moves and heal a quarter instead (nothing at full HP), also from Surf and Discharge's
    // spread; Excadrill's Mold Breaker Thunder Punch and Liquidation go through.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 2), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "volt water absorb",
        format: VGC,
        teams: [
            twice(vec![
                mon("Raichu", &["Thunderbolt", "Surf", "Discharge"]),
                hitter(
                    "Excadrill",
                    "Mold Breaker",
                    &["Thunder Punch", "Liquidation"],
                ),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Volt Absorb"),
                with_ability(mon("Audino", &["Iron Defense"]), "Water Absorb"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn motor_drive_sap_sipper_earth_eater_and_flash_fire_take_their_type() {
    // Jolteon (Motor Drive) gains Speed from Thunderbolt, Venusaur (Sap Sipper) Attack from
    // Seed Bomb and Energy Ball. Golurk (Earth Eater) and Arcanine (Flash Fire) switch in:
    // Earth Power and Earthquake heal Golurk, Fire Fang and Flamethrower start Arcanine's Flash
    // Fire, after which its own Flamethrower hits harder.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(0, 1), sw(2), sw(3)),
        (mv(2, 1), mv(3, 2), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(2, 0), mv(1, 1), mv(1, 1)),
        (mv(0, 1), mv(0, 1), mv(1, 1), mv(1, 2)),
    ];
    check_legal(
        Scenario {
            name: "motor drive sap sipper",
            format: VGC,
            teams: [
                twice(vec![
                    mon(
                        "Raichu",
                        &["Thunderbolt", "Energy Ball", "Earth Power", "Flamethrower"],
                    ),
                    hitter(
                        "Excadrill",
                        "No Ability",
                        &["Iron Head", "Seed Bomb", "Earthquake", "Fire Fang"],
                    ),
                ]),
                vec![
                    with_ability(mon("Jolteon", &["Iron Defense"]), "Motor Drive"),
                    with_ability(mon("Venusaur", &["Iron Defense"]), "Sap Sipper"),
                    with_ability(
                        mon("Golurk", &["Iron Defense", "Shadow Ball"]),
                        "Earth Eater",
                    ),
                    with_ability(
                        mon("Arcanine", &["Iron Defense", "Flamethrower"]),
                        "Flash Fire",
                    ),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(1, Player::P2)],
    );
}

#[test]
fn bulletproof_and_good_as_gold_block_moves() {
    // Corviknight (Bulletproof) is not hit by Shadow Ball or Sludge Bomb; Gholdengo (Good as
    // Gold) is immune to Thunder Wave and Taunt. Scald's burn still reaches Gholdengo, and
    // Corviknight's Heal Bell leaves it burned.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 2), mv(2, 2), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(3, 1), mv(1, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "bulletproof good as gold",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Shadow Ball", "Thunder Wave", "Scald"]),
                mon("Alakazam", &["Sludge Bomb", "Taunt", "Scald", "Calm Mind"]),
            ]),
            twice(vec![
                with_ability(
                    mon("Corviknight", &["Iron Defense", "Heal Bell"]),
                    "Bulletproof",
                ),
                with_ability(mon("Gholdengo", &["Iron Defense"]), "Good as Gold"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn soundproof_and_telepathy_block_moves() {
    // Snorlax (Soundproof) is not hit by Hyper Voice (its ally Alakazam is) and takes no Perish
    // Song; Alakazam (Telepathy) is spared by Snorlax's Earthquake, which hits the foes, but not
    // by its Thunder Wave (a status move).
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(2, -2), mv(0, 0)),
    ];
    check(Scenario {
        name: "soundproof telepathy",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Hyper Voice", "Perish Song"]),
                mon("Corviknight", &["Iron Defense"]),
            ]),
            twice(vec![
                with_ability(
                    mon("Snorlax", &["Iron Defense", "Earthquake", "Thunder Wave"]),
                    "Soundproof",
                ),
                with_ability(mon("Alakazam", &["Iron Defense"]), "Telepathy"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn overcoat_shields_from_powder_sandstorm_and_rage_powder() {
    // Snorlax (Overcoat) is not put to sleep by Sleep Powder, takes no sandstorm damage, and its
    // Body Slam is not drawn by Amoonguss's Rage Powder (Garchomp's is).
    let turns = [
        (mv(0, 0), mv(0, 1), mv(0, 1), mv(0, 2)),
        (mv(1, 2), mv(0, 2), mv(1, 0), mv(1, 0)),
        (mv(1, 2), mv(0, 2), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "overcoat",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Snorlax", &["Sandstorm", "Body Slam"]), "Overcoat"),
                hitter("Garchomp", "No Ability", &["Dragon Claw"]),
            ]),
            twice(vec![
                mon("Venusaur", &["Sleep Powder", "Rage Powder"]),
                mon("Raichu", &["Sleep Powder", "Iron Defense"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn queenly_majesty_armor_tail_and_damp_stop_moves() {
    // Corviknight's Queenly Majesty stops Quick Attack and a Prankster Thunder Wave aimed at it
    // or its ally, but not at the user's own side (Prankster Iron Defense). Golurk's Damp stops
    // Explosion (its user does not faint). An ordinary Thunder Wave at Corviknight works, and so
    // does Golurk's Helping Hand for it (Queenly Majesty only stops foes).
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(2, 1), mv(1, 1), mv(0, 0)),
        (mv(1, 1), mv(1, 0), mv(1, 1), mv(1, -1)),
    ];
    check(Scenario {
        name: "queenly majesty damp",
        format: VGC,
        teams: [
            twice(vec![
                mon("Jolteon", &["Quick Attack", "Thunder Wave", "Explosion"]),
                with_ability(
                    mon("Lopunny", &["Thunder Wave", "Iron Defense", "Explosion"]),
                    "Prankster",
                ),
            ]),
            twice(vec![
                with_ability(
                    mon("Corviknight", &["Iron Defense", "Quick Attack"]),
                    "Queenly Majesty",
                ),
                with_ability(mon("Golurk", &["Iron Defense", "Helping Hand"]), "Damp"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn armor_tail_stops_raised_priority_moves_at_its_side() {
    // Like Queenly Majesty: Snorlax's Armor Tail stops Jolteon's Quick Attack at Snorlax and
    // Lopunny's Prankster Thunder Wave at its ally.
    check(Scenario {
        name: "armor tail",
        format: VGC,
        teams: [
            twice(vec![
                mon("Jolteon", &["Quick Attack"]),
                with_ability(mon("Lopunny", &["Thunder Wave"]), "Prankster"),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Armor Tail"),
                mon("Garchomp", &["Iron Defense"]),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn levitate_lifts_its_holder_unless_mold_breaker() {
    // Gengar (Levitate) is not hit by Drill Run or hurt by Spikes on switching in; Excadrill's
    // Mold Breaker Drill Run hits it. Smack Down grounds a Levitate holder, which Drill Run then
    // hits.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(1, 0), sw(2), mv(0, 0)),
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(2, 1), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check_legal(
        Scenario {
            name: "levitate",
            format: VGC,
            teams: [
                twice(vec![
                    hitter(
                        "Garchomp",
                        "No Ability",
                        &["Drill Run", "Spikes", "Smack Down"],
                    ),
                    hitter("Excadrill", "Mold Breaker", &["Drill Run", "Spikes"]),
                ]),
                vec![
                    with_ability(mon("Gengar", &["Iron Defense"]), "Levitate"),
                    mon("Corviknight", &["Iron Defense"]),
                    with_ability(mon("Gengar", &["Iron Defense"]), "Levitate"),
                    mon("Snorlax", &["Iron Defense"]),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(1, Player::P2)],
    );
}

#[test]
fn limber_and_vital_spirit_block_statuses() {
    // Thunder Wave fails on Snorlax (Limber), but Excadrill's Mold Breaker gets it through and
    // the next Update cures it. Yawn and Hypnosis fail on Audino (Vital Spirit), whose Rest fails
    // too; Toxic does not.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 2), mv(1, 1), mv(0, 0), mv(1, 0)),
        (mv(3, 2), mv(0, 2), mv(0, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "limber vital spirit",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Thunder Wave", "Yawn", "Hypnosis", "Toxic"]),
                hitter("Excadrill", "Mold Breaker", &["Thunder Wave", "Toxic"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Limber"),
                with_ability(mon("Audino", &["Iron Defense", "Rest"]), "Vital Spirit"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn immunity_and_magma_armor_block_statuses() {
    // Toxic fails on Snorlax (Immunity); Glalie's Blizzard freezes Audino (Min mode makes every
    // chance happen) but never Slowbro (Magma Armor).
    let turns = [
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "immunity magma armor",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Toxic"]),
                mon("Glalie", &["Blizzard"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Immunity"),
                with_ability(mon("Slowbro", &["Iron Defense"]), "Magma Armor"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn leaf_guard_blocks_statuses_in_sun() {
    // Before the sun, Will-O-Wisp burns Venusaur (Leaf Guard); in sun Thunder Wave and Yawn fail
    // on it, while its ally Snorlax is still paralysed.
    let turns = [
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(1, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 1), mv(1, 1), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "leaf guard",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Will-O-Wisp", "Thunder Wave", "Yawn"]),
                mon("Alakazam", &["Calm Mind", "Thunder Wave"]),
            ]),
            twice(vec![
                with_ability(mon("Venusaur", &["Iron Defense"]), "Leaf Guard"),
                mon("Snorlax", &["Iron Defense", "Sunny Day"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn own_tempo_inner_focus_and_oblivious_block_volatiles() {
    // Lopunny's Fake Out does not flinch Snorlax (Inner Focus), which still uses Iron Defense;
    // Attract and Taunt fail on Audino (Oblivious), while Taunt works on Snorlax. Incineroar's
    // Intimidate lowers neither's Attack. Confuse Ray fails on Raichu (Own Tempo).
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 2), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 1), mv(0, 0), mv(0, 0)),
        (sw(2), mv(2, 1), mv(0, 0), sw(2)),
        (mv(0, 1), mv(2, 2), mv(0, 0), mv(0, 0)),
    ];
    check_legal(
        Scenario {
            name: "own tempo inner focus oblivious",
            format: VGC,
            teams: [
                vec![
                    gendered(mon("Gengar", &["Attract", "Taunt"]), "M"),
                    mon("Lopunny", &["Fake Out", "Taunt", "Confuse Ray"]),
                    with_ability(mon("Incineroar", &["Iron Defense"]), "Intimidate"),
                    mon("Pikachu", &["Iron Defense"]),
                ],
                vec![
                    with_ability(mon("Snorlax", &["Iron Defense"]), "Inner Focus"),
                    gendered(
                        with_ability(mon("Audino", &["Iron Defense"]), "Oblivious"),
                        "F",
                    ),
                    with_ability(mon("Raichu", &["Iron Defense"]), "Own Tempo"),
                    mon("Pikachu", &["Iron Defense"]),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(2, Player::P1), (2, Player::P2)],
    );
}

#[test]
fn sweet_veil_keeps_its_side_awake() {
    // Audino's Sweet Veil stops Hypnosis and Yawn on its ally Snorlax; Thunder Wave still works.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "sweet veil",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Hypnosis", "Thunder Wave"]),
                mon("Alakazam", &["Yawn"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense"]),
                with_ability(mon("Audino", &["Iron Defense"]), "Sweet Veil"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn flower_veil_guards_grass_types_and_aroma_veil_its_side() {
    // Clefable's Flower Veil stops Thunder Wave and Yawn on its Grass ally Venusaur, not on
    // itself, and not Venusaur's own Rest; Venusaur's Aroma Veil stops Taunt and Encore on both.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 1), mv(3, 1), mv(1, 0), mv(0, 0)),
        (mv(2, 2), mv(3, 1), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "flower veil aroma veil",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Thunder Wave", "Taunt", "Yawn"]),
                mon(
                    "Alakazam",
                    &["Thunder Wave", "Encore", "Calm Mind", "Psychic"],
                ),
            ]),
            twice(vec![
                with_ability(mon("Venusaur", &["Iron Defense", "Rest"]), "Aroma Veil"),
                with_ability(mon("Clefable", &["Iron Defense"]), "Flower Veil"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn shield_dust_skips_secondaries_aimed_at_its_holder() {
    // Venusaur's Shield Dust: Fire Fang neither burns nor flinches it and Nuzzle does not
    // paralyse it (none of them is even rolled), but Flame Charge still raises its user's Speed.
    // Excadrill's Mold Breaker Nuzzle paralyses it.
    check(Scenario {
        name: "shield dust",
        format: BSS,
        teams: [
            vec![
                hitter(
                    "Arcanine",
                    "No Ability",
                    &["Fire Fang", "Nuzzle", "Flame Charge"],
                ),
                hitter("Excadrill", "Mold Breaker", &["Nuzzle"]),
            ],
            vec![with_ability(
                mon("Venusaur", &["Iron Defense"]),
                "Shield Dust",
            )],
        ],
        script: [0, 1, 2, 0]
            .iter()
            .map(|&m| [singles(mv(m, 0)), singles(mv(0, 0))])
            .chain([[
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(0, 0)),
            ]])
            .chain([[singles(mv(0, 0)), singles(mv(0, 0))]])
            .collect(),
    });
}

#[test]
fn equally_fast_set_status_holders_tie() {
    // Two Snorlax: one with Limber, its ally with Sweet Veil. A status move at the Limber one
    // gathers both their SetStatus handlers, which tie and draw a shuffle; Thunder Wave fails,
    // Toxic lands.
    check(Scenario {
        name: "set status ties",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Thunder Wave", "Toxic"]),
                mon("Alakazam", &["Calm Mind"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Limber"),
                with_ability(mon("Snorlax", &["Iron Defense"]), "Sweet Veil"),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn an_ability_gained_cures_what_it_guards_against() {
    // Thunder Wave paralyses Snorlax and Confuse Ray confuses Audino; Skill Swap then gives
    // Snorlax Audino's Limber and Audino Snorlax's Own Tempo, and the next Update cures both.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(1, 0), mv(0, 0), mv(1, -1)),
        (mv(2, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "abilities gained cure",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Thunder Wave", "Confuse Ray", "Calm Mind"]),
                mon("Alakazam", &["Confuse Ray", "Calm Mind"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Own Tempo"),
                with_ability(mon("Audino", &["Iron Defense", "Skill Swap"]), "Limber"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn abilities_gained_cure_other_conditions() {
    // Skill Swap hands a poisoned Pokémon Immunity and a frozen one Magma Armor, and the next
    // Update cures each.
    let turns = [
        (mv(0, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 0), mv(1, -2), mv(0, 0)),
    ];
    check(Scenario {
        name: "abilities gained cure more",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Toxic", "Calm Mind"]),
                mon("Glalie", &["Calm Mind", "Blizzard"]),
            ]),
            twice(vec![
                with_ability(
                    mon("Snorlax", &["Iron Defense", "Skill Swap"]),
                    "Magma Armor",
                ),
                with_ability(mon("Audino", &["Iron Defense", "Skill Swap"]), "Immunity"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn abilities_gained_wake_and_end_taunt() {
    // Hypnosis puts Snorlax to sleep and Taunt taunts Audino; Skill Swap then gives Snorlax
    // Gengar's Vital Spirit and Audino Alakazam's Oblivious, and the next Update ends both.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(1, 2), mv(0, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "abilities gained wake",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Gengar", &["Hypnosis", "Skill Swap"]), "Vital Spirit"),
                with_ability(mon("Alakazam", &["Taunt", "Skill Swap"]), "Oblivious"),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Thick Fat"),
                with_ability(mon("Audino", &["Iron Defense", "Hyper Voice"]), "Thick Fat"),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn status_abilities_keep_a_lum_berry() {
    // The statuses Limber, Immunity and Magma Armor stop never land, so their Lum Berries stay (a
    // status that landed would eat the berry at once, before the ability could cure it).
    check(Scenario {
        name: "status abilities lum",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Thunder Wave", "Toxic"]),
                mon("Glalie", &["Blizzard"]),
            ]),
            twice(vec![
                holding(
                    with_ability(mon("Snorlax", &["Iron Defense"]), "Limber"),
                    "Lum Berry",
                ),
                holding(
                    with_ability(mon("Slowbro", &["Iron Defense"]), "Magma Armor"),
                    "Lum Berry",
                ),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "immunity lum",
        format: BSS,
        teams: [
            vec![mon("Gengar", &["Toxic"])],
            vec![holding(
                with_ability(mon("Snorlax", &["Iron Defense"]), "Immunity"),
                "Lum Berry",
            )],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
}

#[test]
fn flash_fire_outlasts_gastro_acid() {
    // Charizard's Flamethrower starts Arcanine's Flash Fire (its Flamethrower then hits harder);
    // Gastro Acid suppresses the ability, but the champions Flash Fire has no onEnd and its
    // volatile boosts whatever the ability (Showdown 7aa073fb2; before, the volatile ended with
    // the ability: engine-all's copy, at its own pin, still shows that).
    check(Scenario {
        name: "flash fire end",
        format: BSS,
        teams: [
            vec![mon("Charizard", &["Flamethrower", "Gastro Acid"])],
            vec![with_ability(
                mon("Arcanine", &["Flamethrower"]),
                "Flash Fire",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn equally_fast_holders_tie_in_try_move_and_try_add_volatile() {
    // Two equally fast Snorlax with Damp (onAnyTryMove) tie on every move; one with Own Tempo and
    // one with Sweet Veil tie whenever a volatile is added to either.
    check(Scenario {
        name: "try move ties",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Confuse Ray", "Taunt"]),
                mon("Alakazam", &["Calm Mind"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Damp"),
                with_ability(mon("Snorlax", &["Iron Defense"]), "Damp"),
            ]),
        ],
        script: (0..3)
            .map(|_| [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
    check(Scenario {
        name: "try add volatile ties",
        format: VGC,
        teams: [
            twice(vec![
                mon("Gengar", &["Confuse Ray", "Taunt"]),
                mon("Alakazam", &["Calm Mind"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Iron Defense"]), "Own Tempo"),
                with_ability(mon("Snorlax", &["Iron Defense"]), "Sweet Veil"),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn clear_body_and_its_kin_stop_falls_from_others() {
    // Clear Body (Metagross) stops every fall another Pokémon causes (Icy Wind, Snarl, Feather
    // Dance) but not its own Close Combat's; Hyper Cutter (Snorlax) only an Attack fall (Charm,
    // not Icy Wind, Snarl, Screech or its own Superpower's); Big Pecks (Corviknight) only a
    // Defense fall (Screech, not Icy Wind or Feather Dance); White Smoke (Torkoal) every fall,
    // Mud-Slap's accuracy fall included.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(1, 2)),
        (mv(1, 2), mv(1, 1), mv(1, 0), mv(0, 0)),
        (mv(2, 2), mv(2, 1), mv(1, 0), mv(0, 0)),
        (mv(2, 2), mv(1, 2), mv(1, 0), sw(2)),
        (mv(0, 0), mv(0, 0), sw(3), mv(0, 0)),
        (mv(3, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
    ];
    check_legal(
        Scenario {
            name: "clear body",
            format: VGC,
            teams: [
                vec![
                    mon("Garchomp", &["Icy Wind", "Charm", "Screech", "Mud-Slap"]),
                    mon("Alakazam", &["Snarl", "Feather Dance", "Psychic"]),
                ],
                vec![
                    with_ability(mon("Metagross", &["Close Combat", "Recover"]), "Clear Body"),
                    with_ability(
                        sponge_with("Snorlax", &["Recover", "Superpower"]),
                        "Hyper Cutter",
                    ),
                    with_ability(sponge_with("Corviknight", &["Recover"]), "Big Pecks"),
                    with_ability(sponge_with("Torkoal", &["Recover"]), "White Smoke"),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(3, Player::P2), (4, Player::P2)],
    );
}

#[test]
fn keen_eye_and_illuminate_keep_accuracy_and_ignore_evasion() {
    // Keen Eye (Garchomp) and Illuminate (Snorlax) stop another Pokémon's accuracy fall
    // (Mud-Slap), unless it comes from Mold Breaker (Excadrill), and their holders' moves ignore
    // the target's evasion (Double Team, Minimize): Snorlax's Mud-Slaps at Excadrill after it
    // used Double Team.
    let turns = [
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 1)),
        (mv(1, 2), mv(1, 0), mv(0, 0), mv(1, 0)),
        (mv(0, 2), mv(1, 0), mv(1, 2), mv(1, 0)),
        (mv(0, 1), mv(1, 0), mv(0, 0), mv(0, 1)),
        (mv(0, 2), mv(1, 0), mv(1, 2), mv(1, 0)),
        (mv(0, 1), mv(2, 0), mv(0, 0), mv(0, 2)),
        (mv(0, 1), mv(2, 0), mv(0, 0), mv(0, 2)),
        (mv(0, 1), mv(1, 0), mv(0, 0), mv(0, 2)),
    ];
    check(Scenario {
        name: "keen eye",
        format: VGC,
        teams: [
            vec![
                hitter("Garchomp", "Keen Eye", &["Stone Edge", "Mud-Slap"]),
                hitter(
                    "Excadrill",
                    "Mold Breaker",
                    &["Mud-Slap", "Rock Slide", "Double Team"],
                ),
            ],
            vec![
                sponge_with("Slowbro", &["Double Team", "Mud-Slap"]),
                with_ability(
                    sponge_with("Snorlax", &["Mud-Slap", "Minimize"]),
                    "Illuminate",
                ),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn mirror_armor_sends_falls_back() {
    // Mirror Armor sends another Pokémon's falls back to it: Intimidate's (to Arcanine; Clear
    // Body stops Metagross's), Screech's and Charm's. A fall it sent back is not sent back again
    // (Corviknight against Corviknight), and Clear Body stops one sent back to Metagross. Sticky
    // Web's fall goes back to the foe's first active Pokémon (Arcanine), as does Snarl's.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(1, 0), mv(0, 1), mv(1, 2), mv(0, 1)),
        (mv(0, 0), mv(1, 1), sw(2), mv(0, 2)),
        (mv(0, 0), mv(0, 2), mv(1, 2), mv(0, 1)),
    ];
    check_legal(
        Scenario {
            name: "mirror armor",
            format: VGC,
            teams: [
                vec![
                    with_ability(mon("Arcanine", &["Snarl", "Sticky Web"]), "Intimidate"),
                    with_ability(
                        sponge_with("Corviknight", &["Screech", "Feather Dance"]),
                        "Mirror Armor",
                    ),
                ],
                vec![
                    with_ability(
                        sponge_with("Corviknight", &["Screech", "Charm"]),
                        "Mirror Armor",
                    ),
                    with_ability(mon("Metagross", &["Screech", "Recover"]), "Clear Body"),
                    with_ability(
                        sponge_with("Kingambit", &["Screech", "Charm"]),
                        "Mirror Armor",
                    ),
                    sponge("Snorlax"),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(1, Player::P2)],
    );
}

#[test]
fn guard_dog_and_suction_cups_hold_their_ground() {
    // Guard Dog raises Attack instead of losing it to Intimidate. Guard Dog (Mabosstiff) keeps
    // its holder in against Arcanine's Roar and Suction Cups (Snorlax) against its Dragon Tail
    // (which still hits), but neither against Excadrill's Mold Breaker. Every Pokémon on the
    // bench has one of them too.
    let turns = [
        (mv(0, 1), mv(1, 1), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "guard dog",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Arcanine", &["Roar", "Dragon Tail"]), "Intimidate"),
                hitter("Excadrill", "Mold Breaker", &["Roar", "Dragon Tail"]),
            ],
            vec![
                with_ability(sponge_with("Mabosstiff", &["Calm Mind"]), "Guard Dog"),
                with_ability(sponge_with("Snorlax", &["Calm Mind"]), "Suction Cups"),
                with_ability(sponge_with("Slowbro", &["Calm Mind"]), "Suction Cups"),
                with_ability(sponge_with("Kingambit", &["Calm Mind"]), "Guard Dog"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn sticky_hold_keeps_its_item() {
    // Sticky Hold keeps its holder's item from Thief, Bug Bite, Knock Off (still 1.5x as strong)
    // and Corrosive Gas, but not from Mold Breaker's (Excadrill) Knock Off. Trick fails on it,
    // Mold Breaker or not (Weavile and Excadrill hold Leftovers to swap). Snorlax's Body Slam
    // leaves Weavile with HP for Bug Bite's Sitrus Berry to heal, had it taken it. A Sticky Hold
    // holder that Knock Off knocks out loses its item.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(1, 1), mv(0, 2), mv(1, 1), mv(0, 0)),
        (mv(2, 2), mv(1, 1), mv(0, 0), mv(0, 0)),
        (mv(3, 1), sw(2), mv(0, 0), mv(0, 0)),
        (mv(0, 2), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(3, 2), mv(1, 2), mv(0, 0), mv(0, 0)),
    ];
    check_legal(
        Scenario {
            name: "sticky hold",
            format: VGC,
            teams: [
                vec![
                    holding(
                        mon(
                            "Weavile",
                            &["Knock Off", "Trick", "Bug Bite", "Corrosive Gas"],
                        ),
                        "Leftovers",
                    ),
                    mon("Sneasler", &["Thief", "Knock Off"]),
                    holding(
                        hitter("Excadrill", "Mold Breaker", &["Knock Off", "Trick"]),
                        "Leftovers",
                    ),
                ],
                vec![
                    holding(
                        with_ability(
                            sponge_with("Snorlax", &["Recover", "Body Slam"]),
                            "Sticky Hold",
                        ),
                        "Leftovers",
                    ),
                    holding(
                        with_ability(sponge_with("Slowbro", &["Recover"]), "Sticky Hold"),
                        "Sitrus Berry",
                    ),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(2, Player::P1)],
    );
    check(Scenario {
        name: "sticky hold fainted",
        format: BSS,
        teams: [
            vec![hitter("Weavile", "No Ability", &["Knock Off"])],
            vec![
                holding(
                    with_ability(mon("Alakazam", &["Calm Mind"]), "Sticky Hold"),
                    "Leftovers",
                ),
                sponge("Snorlax"),
            ],
        ],
        script: repeat(1, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn sand_veil_snow_cloak_and_tangled_feet_dodge() {
    // Sand Veil: 3277/4096 accuracy against its holder in sandstorm, which does not hurt it.
    // Tangled Feet: half accuracy against its confused holder. Mold Breaker (Excadrill) ignores
    // both.
    let turns = [
        (mv(0, 0), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "sand veil",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Tyranitar", &["Rock Slide"]), "Sand Stream"),
                hitter("Excadrill", "Mold Breaker", &["Confuse Ray", "Rock Slide"]),
            ],
            vec![
                with_ability(sponge("Snorlax"), "Sand Veil"),
                with_ability(sponge("Slowbro"), "Tangled Feet"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
    // Snow Cloak: 3277/4096 accuracy against its holder in snow.
    attack_sponges_with(
        "snow cloak",
        [
            with_ability(mon("Abomasnow", &["Icy Wind"]), "Snow Warning"),
            mon("Garchomp", &["Stone Edge"]),
        ],
        [
            with_ability(sponge("Snorlax"), "Snow Cloak"),
            sponge("Slowbro"),
        ],
        &[
            (mv(0, 0), mv(0, 1)),
            (mv(0, 0), mv(0, 1)),
            (mv(0, 0), mv(0, 1)),
        ],
    );
}

/// Two attackers against two given sponges, a pair of the attackers' choices per turn.
fn attack_sponges_with(
    name: &'static str,
    attackers: [PokemonSet; 2],
    sponges: [PokemonSet; 2],
    turns: &[(SlotAction, SlotAction)],
) {
    check(Scenario {
        name,
        format: VGC,
        teams: [attackers.to_vec(), sponges.to_vec()],
        script: turns
            .iter()
            .map(|&(x, y)| [doubles(x, y), doubles(mv(0, 0), mv(0, 0))])
            .collect(),
    });
}

#[test]
fn equally_fast_holders_tie_in_try_boost_and_modify_accuracy() {
    // Two equally fast Flower Veil Florges: each Calm Mind's TryBoost gathers both handlers,
    // which tie. A Compound Eyes Garchomp's Dragon Claw at an equally fast Sand Veil Garchomp
    // (no sandstorm): their ModifyAccuracy handlers (both priority -1) tie.
    check(Scenario {
        name: "try boost ties",
        format: VGC,
        teams: [
            twice(vec![with_ability(
                mon("Florges", &["Calm Mind", "Moonblast"]),
                "Flower Veil",
            )]),
            vec![
                with_ability(mon("Garchomp", &["Dragon Claw"]), "Compound Eyes"),
                with_ability(mon("Garchomp", &["Dragon Claw"]), "Sand Veil"),
            ],
        ],
        script: repeat_doubles(3, [mv(0, 0), mv(0, 0)], [mv(0, -2), mv(0, 1)]),
    });
}

#[test]
fn guard_dog_raises_attack_before_flower_veil_acts() {
    // Intimidate against a Grass-type Guard Dog Venusaur beside a faster Flower Veil Weavile:
    // Guard Dog's TryBoost (priority 2) goes first and turns the fall into a rise. Flower Veil
    // guards only Grass types: Weavile's own Attack falls, and Snarl lowers its Special Attack
    // but not Venusaur's.
    check(Scenario {
        name: "guard dog flower veil",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Arcanine", &["Snarl"]), "Intimidate"),
                sponge("Snorlax"),
            ],
            vec![
                with_ability(sponge_with("Venusaur", &["Calm Mind"]), "Guard Dog"),
                with_ability(sponge_with("Weavile", &["Calm Mind"]), "Flower Veil"),
            ],
        ],
        script: repeat_doubles(1, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn falls_from_lingering_effects_come_from_their_source() {
    // King's Shield's Attack fall comes from its user: Clear Body (Metagross) stops it, and
    // Mirror Armor (Corviknight) sends it back to Snorlax. So do Syrup Bomb's Speed falls and
    // Octolock's Defense and Special Defense falls at the end of each turn: Metagross keeps its
    // stats, and Corviknight sends Syrup Bomb's back to Slowbro.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 1)),
        (mv(1, 0), mv(1, 0), mv(1, 1), mv(0, 2)),
        (mv(1, 0), mv(1, 0), mv(2, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 0), mv(2, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "lingering sources",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Metagross", &["Meteor Mash", "Recover"]), "Clear Body"),
                with_ability(mon("Corviknight", &["Brave Bird", "Roost"]), "Mirror Armor"),
            ],
            vec![
                sponge_with("Snorlax", &["King's Shield", "Octolock", "Recover"]),
                sponge_with("Slowbro", &["Syrup Bomb", "Recover"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn mold_breaker_stops_when_its_user_faints() {
    // Excadrill (Mold Breaker, Life Orb) drags a Guard Dog or Suction Cups holder out with
    // Dragon Tail, until a Dragon Tail's Life Orb recoil knocks it out: Mold Breaker no longer
    // counts by the time the target would be dragged in, so the target stays. (Substitute and
    // Steel Beam, with its Life Orb recoil, bring Excadrill down to 28 HP; each Life Orb recoil
    // costs 18.)
    check(Scenario {
        name: "mold breaker faints",
        format: BSS,
        teams: [
            vec![
                holding(
                    with_ability(
                        mon("Excadrill", &["Substitute", "Steel Beam", "Dragon Tail"]),
                        "Mold Breaker",
                    ),
                    "Life Orb",
                ),
                sponge("Snorlax"),
                sponge("Slowbro"),
            ],
            vec![
                with_ability(sponge_with("Mabosstiff", &["Calm Mind"]), "Guard Dog"),
                with_ability(sponge_with("Kingambit", &["Calm Mind"]), "Guard Dog"),
                with_ability(sponge_with("Snorlax", &["Calm Mind"]), "Suction Cups"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 1)), singles(mv(0, 0))],
            [singles(mv(2, 1)), singles(mv(0, 0))],
            [singles(mv(2, 1)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn a_fainted_holders_residual_handler_is_skipped() {
    // Alakazam (Speed Boost) faints on the first turn with no one to replace it. Perish Song
    // knocks out both Snorlax at the end of the fourth turn, after Garchomp (Soundproof, so
    // spared) has started an Outrage: the Perish Song handlers end without processing faints,
    // the fainted Alakazam's Speed Boost handler is skipped (still no faints processed), and
    // Outrage's lockedmove counts down before the faints end the battle.
    let turns = [
        (mv(0, 1), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "fainted residual holder",
        format: VGC,
        teams: [
            vec![
                hitter(
                    "Garchomp",
                    "Soundproof",
                    &["Dragon Claw", "Outrage", "Haze"],
                ),
                sponge_with("Snorlax", &["Perish Song", "Haze"]),
            ],
            vec![
                with_ability(mon("Alakazam", &["Haze"]), "Speed Boost"),
                sponge("Snorlax"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn magic_guard_takes_only_damage_from_moves() {
    // Magic Guard (both Snorlax and Clefable): no damage from sandstorm, a burn, Leech Seed
    // (whose seeder then heals nothing), Toxic, Double-Edge's recoil, Life Orb, Steel Beam or
    // Stealth Rock, but a hit in confusion still hurts. Its Damage handler ties with the equally
    // fast Damp Snorlax's.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 1), mv(0, 0)),
        (mv(1, 0), mv(1, 2), mv(1, 1), sw(2)),
        (mv(2, 1), mv(0, 2), mv(0, 1), sw(1)),
        (mv(3, 0), mv(1, 1), mv(1, 1), mv(0, 0)),
    ];
    check_legal(
        Scenario {
            name: "magic guard",
            format: VGC,
            teams: [
                vec![
                    with_ability(
                        mon(
                            "Tyranitar",
                            &["Will-O-Wisp", "Stealth Rock", "Confuse Ray", "Rock Slide"],
                        ),
                        "Sand Stream",
                    ),
                    with_ability(sponge_with("Snorlax", &["Leech Seed", "Toxic"]), "Damp"),
                ],
                vec![
                    holding(
                        with_ability(
                            sponge_with("Snorlax", &["Double-Edge", "Steel Beam"]),
                            "Magic Guard",
                        ),
                        "Life Orb",
                    ),
                    with_ability(sponge("Clefable"), "Magic Guard"),
                    with_ability(sponge("Slowbro"), "Magic Guard"),
                    sponge("Corviknight"),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(1, Player::P2), (2, Player::P2)],
    );
}

#[test]
fn lightning_rod_draws_and_takes_electric_moves() {
    // Lightning Rod (Manectric) draws Jolteon's single-target Electric moves aimed at Snorlax
    // (Thunderbolt, Thunder Wave) and takes them for +1 Special Attack; Electroweb, aimed at
    // both, is not drawn but still taken. Excadrill's Mold Breaker Thunder Punch is neither
    // drawn nor taken. An ally's Lightning Rod (Raichu, faster than Manectric) draws its
    // partner's move first; Electrify makes Snorlax's Body Slam Electric, which is drawn too.
    // (No one uses Haze: the Special Attack rises show who took each move.)
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(1, 0)),
        (mv(1, 1), mv(0, 2), mv(0, 0), mv(1, 0)),
        (mv(2, 0), mv(0, 1), mv(0, 0), mv(1, 0)),
        (mv(0, 1), sw(2), mv(0, 0), mv(1, 0)),
        (mv(1, 1), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(2, 0), sw(3), mv(0, 0), mv(1, 0)),
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 2)),
    ];
    check_legal(
        Scenario {
            name: "lightning rod",
            format: VGC,
            teams: [
                vec![
                    mon("Jolteon", &["Thunderbolt", "Thunder Wave", "Electroweb"]),
                    hitter("Excadrill", "Mold Breaker", &["Thunder Punch"]),
                    with_ability(sponge_with("Raichu", &["Recover"]), "Lightning Rod"),
                    sponge_with("Snorlax", &["Body Slam"]),
                ],
                vec![
                    sponge_with("Snorlax", &["Recover"]),
                    with_ability(
                        sponge_with("Manectric", &["Electrify", "Recover"]),
                        "Lightning Rod",
                    ),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(3, Player::P1), (5, Player::P1)],
    );
}

#[test]
fn magic_bounce_sends_reflectable_moves_back() {
    // Magic Bounce (Corviknight) sends Grimmsnarl's Prankster Thunder Wave back at it (no longer
    // Prankster-boosted, so it works on the Dark type), its Spikes back to its own side, and its
    // String Shot back at it while Snorlax still takes it; not Excadrill's Mold Breaker moves. A
    // bounced move keeps the priority it was used with: Prankster Taunt at Corviknight (not
    // grounded) comes back at grounded Grimmsnarl in Psychic Terrain and is stopped. Snorlax's
    // Heal Pulse at its ally comes back too. Bouncing locks no Choice Scarf: Corviknight stays
    // locked into Calm Mind.
    let turns = [
        (mv(0, 1), mv(0, 1), mv(0, 0), mv(0, 0)),
        (mv(3, 1), mv(1, 0), mv(0, 0), mv(1, -1)),
        (mv(1, 0), mv(0, 2), mv(0, 0), mv(1, -1)),
        (mv(2, 0), mv(1, 0), mv(0, 0), mv(1, -1)),
    ];
    check(Scenario {
        name: "magic bounce",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with(
                        "Grimmsnarl",
                        &["Thunder Wave", "Spikes", "String Shot", "Taunt"],
                    ),
                    "Prankster",
                ),
                hitter("Excadrill", "Mold Breaker", &["Thunder Wave", "Spikes"]),
            ],
            vec![
                holding(
                    with_ability(
                        sponge_with("Corviknight", &["Calm Mind", "Haze"]),
                        "Magic Bounce",
                    ),
                    "Choice Scarf",
                ),
                sponge_with("Snorlax", &["Psychic Terrain", "Heal Pulse"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn equally_fast_magic_bounce_holders_tie_for_a_side_move() {
    // Two equally fast Magic Bounce Espeon: Spikes' and Stealth Rock's TryHitSide gathers both
    // handlers, which tie; whichever goes first sends the move back. Garchomp's Mold Breaker
    // Spikes is not sent back, but the handlers are gathered and tie all the same.
    check(Scenario {
        name: "magic bounce ties",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Garchomp", &["Spikes", "Dragon Claw"]), "Mold Breaker"),
                mon("Tyranitar", &["Stealth Rock", "Rock Slide"]),
            ],
            twice(vec![with_ability(sponge("Espeon"), "Magic Bounce")]),
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn flash_fire_makes_a_spread_move_sure_to_hit() {
    // Arcanine's Flash Fire takes Heat Wave and sets its accuracy to `true`: Snorlax, however
    // evasive after Double Team, is hit.
    check(Scenario {
        name: "flash fire sure hit",
        format: VGC,
        teams: [
            vec![mon("Ninetales", &["Heat Wave"]), sponge("Slowbro")],
            vec![
                with_ability(sponge_with("Arcanine", &["Recover"]), "Flash Fire"),
                sponge_with("Snorlax", &["Double Team"]),
            ],
        ],
        script: repeat_doubles(4, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn field_moves_run_try_hit_for_each_pokemon() {
    // Teatime's and Perish Song's TryHit for each Pokémon: Good as Gold (Gholdengo) keeps its
    // berry. In Psychic Terrain, a Prankster Teatime or Perish Song (raised priority) skips the
    // grounded foe (Snorlax) but not the airborne one (Corviknight).
    check(Scenario {
        name: "teatime good as gold",
        format: VGC,
        teams: [
            vec![mon("Grimmsnarl", &["Teatime"]), sponge("Slowbro")],
            vec![
                holding(
                    with_ability(sponge_with("Gholdengo", &["Recover"]), "Good as Gold"),
                    "Sitrus Berry",
                ),
                holding(sponge_with("Snorlax", &["Recover"]), "Lum Berry"),
            ],
        ],
        script: repeat_doubles(1, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
    let turns = [
        (mv(2, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
        (mv(1, 0), mv(1, 0), mv(0, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "prankster field moves psychic terrain",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Grimmsnarl", &["Teatime", "Perish Song", "Calm Mind"]),
                    "Prankster",
                ),
                sponge_with("Slowbro", &["Psychic Terrain", "Recover"]),
            ],
            vec![
                holding(sponge_with("Snorlax", &["Recover"]), "Lum Berry"),
                holding(sponge_with("Corviknight", &["Roost"]), "Lum Berry"),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn parting_shot_still_switches_out_against_mirror_armor() {
    // Mirror Armor sends Parting Shot's falls back, but Grimmsnarl still switches out.
    check(Scenario {
        name: "parting shot mirror armor",
        format: VGC,
        teams: [
            vec![
                mon("Grimmsnarl", &["Parting Shot"]),
                sponge("Slowbro"),
                sponge("Snorlax"),
            ],
            vec![
                with_ability(sponge_with("Corviknight", &["Roost"]), "Mirror Armor"),
                sponge("Clefable"),
            ],
        ],
        script: repeat_doubles(2, [mv(0, 1), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn telepathy_stops_an_allys_future_sight() {
    // Alakazam's Future Sight at its ally Snorlax lands two turns later; Telepathy stops it.
    check(Scenario {
        name: "telepathy future sight",
        format: VGC,
        teams: [
            vec![
                mon("Alakazam", &["Future Sight", "Calm Mind"]),
                with_ability(sponge("Snorlax"), "Telepathy"),
            ],
            vec![sponge("Slowbro"), sponge("Clefable")],
        ],
        script: vec![
            [doubles(mv(0, -2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn shield_dust_does_not_stop_rolls_against_a_substitute() {
    // A hit on a Shield Dust holder's Substitute still rolls its secondary (the target is null
    // to ModifySecondaries), which the later rolls show.
    check(Scenario {
        name: "shield dust substitute",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Mud-Slap", "Body Slam"])],
            vec![with_ability(
                sponge_with("Vivillon", &["Substitute", "Recover"]),
                "Shield Dust",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn magnet_rise_and_dig_tie_in_the_immunity_event() {
    // Typhlosion under Magnet Rise digs underground in a sandstorm: the sandstorm's Immunity
    // event gathers Dig's and Magnet Rise's handlers, which tie.
    check(Scenario {
        name: "immunity ties",
        format: VGC,
        teams: [
            vec![
                mon("Typhlosion", &["Magnet Rise", "Dig"]),
                with_ability(mon("Tyranitar", &["Rock Slide"]), "Sand Stream"),
            ],
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn linked_and_charge_volatiles_run_try_add_volatile() {
    // Two equally fast Flower Veil Florges: Mean Look's linked `trapper` on its user and Focus
    // Punch's `focuspunch` both go through addVolatile, whose TryAddVolatile handlers tie. A
    // second Mean Look from a user that already traps someone adds no `trapper`.
    check(Scenario {
        name: "linked volatile ties",
        format: VGC,
        teams: [
            twice(vec![with_ability(
                mon("Florges", &["Mean Look", "Focus Punch", "Moonblast"]),
                "Flower Veil",
            )]),
            vec![sponge("Snorlax"), sponge("Slowbro")],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 1), mv(2, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 1), mv(2, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn queenly_majesty_checks_the_moves_last_target() {
    // Prankster Life Dew (raised priority) heals Grimmsnarl's side: its targets are the user and
    // its ally, so Queenly Majesty on the other side does not stop it.
    check(Scenario {
        name: "queenly majesty life dew",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Grimmsnarl", &["Life Dew"]), "Prankster"),
                sponge("Snorlax"),
            ],
            vec![
                with_ability(mon("Sneasler", &["Close Combat"]), "Queenly Majesty"),
                sponge("Slowbro"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
        ],
    });
}

#[test]
fn unaware_acts_only_on_the_active_target() {
    // Mamoswine's Unaware ignores the Defense boosts of `activeTarget`, which the accuracy and
    // damage steps set to each target in turn. A hit on a Substitute is worked out first, while
    // the last target to have its accuracy checked (Slowbro) is still `activeTarget`: Snorlax's
    // boosted Defense counts for the damage to its Substitute. Slowbro's own does not.
    let turns = [
        (mv(1, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(1, 0), mv(0, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "unaware active target",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Mamoswine", &["Brutal Swing", "Rest"]), "Unaware"),
                sponge_with("Clefable", &["Recover"]),
            ],
            vec![
                sponge_with("Snorlax", &["Substitute", "Iron Defense"]),
                sponge_with("Slowbro", &["Iron Defense"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
    // Without Substitutes, each target is `activeTarget` as its damage is worked out: both
    // boosted foes' Defense is ignored.
    check(Scenario {
        name: "unaware active target spread",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Mamoswine", &["Brutal Swing", "Rest"]), "Unaware"),
                sponge_with("Clefable", &["Recover"]),
            ],
            vec![
                sponge_with("Snorlax", &["Iron Defense"]),
                sponge_with("Slowbro", &["Iron Defense"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn resist_berries_halve_one_super_effective_hit() {
    // Occa Berry (Metagross) halves a super-effective Fire hit and is eaten; on Slowbro, which
    // resists Fire, it stays. Chilan Berry (Snorlax) is eaten for any Normal hit, but not for a
    // neutral Ice Beam. Under Magic Room, Yache Berry (Garchomp) does nothing.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 1), mv(1, 2), mv(0, 0), mv(0, 0)),
        (mv(1, 2), mv(1, 1), sw(2), mv(0, 0)),
        (mv(0, 1), mv(0, 2), mv(0, 0), mv(0, 0)),
        (mv(2, 0), mv(0, 2), sw(3), mv(0, 0)),
        (mv(0, 2), mv(1, 1), mv(0, 0), mv(0, 0)),
    ];
    check_legal(
        Scenario {
            name: "resist berries",
            format: VGC,
            teams: [
                vec![
                    mon("Arcanine", &["Flamethrower", "Extreme Speed", "Magic Room"]),
                    mon("Weavile", &["Ice Shard", "Ice Beam"]),
                ],
                vec![
                    holding(sponge_with("Metagross", &["Recover"]), "Occa Berry"),
                    holding(sponge_with("Snorlax", &["Recover"]), "Chilan Berry"),
                    holding(sponge_with("Slowbro", &["Recover"]), "Occa Berry"),
                    holding(sponge_with("Garchomp", &["Recover"]), "Yache Berry"),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(1, Player::P2), (3, Player::P2)],
    );
}

#[test]
fn resist_berries_spare_a_substitute_and_fear_unnerve() {
    // A hit on Metagross's Substitute leaves its Occa Berry alone; Infiltrator's Fire hit goes
    // past the Substitute and the berry is eaten. With Unnerve on the field (Weavile), Snorlax
    // cannot eat its Chilan Berry.
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(1, 0), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(1, 0), mv(1, 1), mv(1, 0), mv(1, 0)),
        (mv(1, 0), mv(0, 0), mv(0, 0), mv(1, 0)),
        (mv(0, 1), mv(0, 0), mv(1, 0), mv(1, 0)),
        (mv(2, 2), sw(2), mv(1, 0), mv(1, 0)),
    ];
    check_legal(
        Scenario {
            name: "resist berry substitute",
            format: VGC,
            teams: [
                vec![
                    with_ability(
                        mon("Arcanine", &["Flamethrower", "Recover", "Extreme Speed"]),
                        "Infiltrator",
                    ),
                    mon("Excadrill", &["Rock Slide", "Fire Fang"]),
                    with_ability(sponge("Weavile"), "Unnerve"),
                ],
                vec![
                    holding(
                        sponge_with("Metagross", &["Substitute", "Recover"]),
                        "Occa Berry",
                    ),
                    holding(
                        sponge_with("Snorlax", &["Ice Beam", "Recover"]),
                        "Chilan Berry",
                    ),
                ],
            ],
            script: turns
                .iter()
                .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
                .collect(),
        },
        &[(4, Player::P1)],
    );
}

#[test]
fn an_attackers_item_and_a_resist_berry_tie() {
    // Equally fast Garchomp: Life Orb's ModifyDamage handler (the attacker's item) and Yache
    // Berry's (the target's item) tie, which draws a shuffle.
    check(Scenario {
        name: "resist berry ties",
        format: VGC,
        teams: [
            vec![
                holding(mon("Garchomp", &["Ice Fang"]), "Life Orb"),
                sponge("Snorlax"),
            ],
            vec![
                holding(mon("Garchomp", &["Recover"]), "Yache Berry"),
                sponge("Slowbro"),
            ],
        ],
        script: repeat_doubles(2, [mv(0, 1), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
    // Under Magic Room both handlers are still gathered (neither does anything) and tie.
    check(Scenario {
        name: "resist berry ties magic room",
        format: VGC,
        teams: [
            vec![
                holding(mon("Garchomp", &["Ice Fang", "Recover"]), "Life Orb"),
                sponge_with("Snorlax", &["Magic Room"]),
            ],
            vec![
                holding(mon("Garchomp", &["Recover"]), "Yache Berry"),
                sponge("Slowbro"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn a_resist_berry_waits_for_a_super_effective_hit() {
    // Snorlax's Occa Berry stays through neutral Fire hits.
    check(Scenario {
        name: "resist berry neutral",
        format: BSS,
        teams: [
            vec![mon("Arcanine", &["Flamethrower"])],
            vec![holding(sponge_with("Snorlax", &["Recover"]), "Occa Berry")],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn magic_bounce_needs_the_side_moves_first_target_out_of_the_air() {
    // Spikes' TryHitSide has the foes' first Pokémon as its target: while Talonflame is up in the
    // air (Fly), Espeon's Magic Bounce does not send Spikes back; once it lands, it does.
    check(Scenario {
        name: "magic bounce semi-invulnerable target",
        format: VGC,
        teams: [
            vec![mon("Garchomp", &["Spikes"]), sponge("Snorlax")],
            vec![
                mon("Talonflame", &["Fly"]),
                with_ability(sponge("Espeon"), "Magic Bounce"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
        ],
    });
}

#[test]
fn keen_eye_does_not_reach_a_future_sights_hit() {
    // Future Sight's delayed hit uses a copy of the move that ModifyMove never saw: its Keen Eye
    // user does not ignore the target's evasion then.
    check(Scenario {
        name: "keen eye future sight",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Meowstic", &["Future Sight", "Calm Mind"]),
                "Keen Eye",
            )],
            vec![sponge_with("Snorlax", &["Double Team"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn move_aborted_handlers_tie() {
    // Jolteon charges up (Charge), starts a Solar Beam and falls asleep: when it cannot move, the
    // MoveAborted handlers of Charge and twoturnmove tie (Snorlax's later Mud-Slaps' rolls show
    // it).
    check(Scenario {
        name: "move aborted ties",
        format: BSS,
        teams: [
            vec![mon("Jolteon", &["Charge", "Solar Beam"])],
            vec![sponge_with("Snorlax", &["Hypnosis", "Mud-Slap"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn focus_sash_and_sturdy_hold_on_from_full_hp() {
    // Focus Sash leaves Weavile (4x weak) at 1 HP against Close Combat from full HP and is used
    // up; the next hit knocks it out. With Sturdy (priority -30, before the sash at -40), Gengar holds on
    // through Earthquake by Sturdy and keeps its sash.
    check(Scenario {
        name: "focus sash",
        format: BSS,
        teams: [
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Close Combat", "Earthquake"],
            )],
            vec![
                holding(mon("Weavile", &["Swords Dance"]), "Focus Sash"),
                holding(
                    with_ability(mon("Gengar", &["Protect"]), "Sturdy"),
                    "Focus Sash",
                ),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn focus_band_rolls_in_every_damage_event() {
    // Focus Band rolls 1 in 10 in each Damage event before anything else, sandstorm chip
    // included; when it comes up against a knockout blow from a move its holder holds on at 1 HP.
    check(Scenario {
        name: "focus band",
        format: VGC,
        teams: [
            vec![
                hitter("Garchomp", "No Ability", &["Close Combat"]),
                with_ability(mon("Tyranitar", &["Rock Slide"]), "Sand Stream"),
            ],
            vec![
                holding(mon("Alakazam", &["Calm Mind"]), "Focus Band"),
                holding(sponge("Snorlax"), "Focus Band"),
            ],
        ],
        script: repeat_doubles(3, [mv(0, 1), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn rocky_helmet_hurts_contact_attackers() {
    // Rocky Helmet costs a contact attacker 1/6 of its max HP (Close Combat, not Rock Slide; not
    // a Magic Guard attacker). Knock Off that knocks out the holder while the helmet knocks out
    // the attacker still knocks the helmet off (Champions runs onAfterHit for a fainted user).
    check(Scenario {
        name: "rocky helmet",
        format: VGC,
        teams: [
            vec![
                hitter("Garchomp", "No Ability", &["Close Combat", "Rock Slide"]),
                with_ability(
                    hitter("Weavile", "Magic Guard", &["Knock Off"]),
                    "Magic Guard",
                ),
            ],
            vec![
                holding(sponge("Snorlax"), "Rocky Helmet"),
                holding(sponge("Slowbro"), "Rocky Helmet"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    // Weavile Belly Drums and takes Dazzling Gleam, so the helmet knocks it out as its Knock Off
    // knocks out Alakazam.
    check(Scenario {
        name: "rocky helmet knock off",
        format: BSS,
        teams: [
            vec![
                sponge_with("Weavile", &["Belly Drum", "Knock Off"]),
                sponge("Snorlax"),
            ],
            vec![holding(
                mon("Alakazam", &["Dazzling Gleam"]),
                "Rocky Helmet",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn air_balloon_lifts_until_hit() {
    // Air Balloon: Earthquake misses its holder (Snorlax) until any hit pops it (Rock Slide),
    // even one on its Substitute (Slowbro); under Gravity it is grounded. Losing the balloon
    // triggers Unburden.
    check(Scenario {
        name: "air balloon",
        format: VGC,
        teams: [
            vec![
                hitter(
                    "Garchomp",
                    "No Ability",
                    &["Earthquake", "Rock Slide", "Gravity"],
                ),
                sponge_with("Clefable", &["Protect"]),
            ],
            vec![
                holding(sponge_with("Snorlax", &["Calm Mind"]), "Air Balloon"),
                holding(
                    with_ability(
                        sponge_with("Slowbro", &["Substitute", "Calm Mind"]),
                        "Unburden",
                    ),
                    "Air Balloon",
                ),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(1, 0))],
        ],
    });
    check(Scenario {
        name: "air balloon gravity",
        format: BSS,
        teams: [
            vec![hitter("Garchomp", "No Ability", &["Gravity", "Earthquake"])],
            vec![holding(sponge("Snorlax"), "Air Balloon")],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn shed_shell_frees_a_trapped_holder() {
    // Mean Look traps Snorlax, but its Shed Shell lets it switch out.
    let sw = |team_index| SlotAction::Switch { team_index };
    check_legal(
        Scenario {
            name: "shed shell",
            format: BSS,
            teams: [
                vec![mon("Snorlax", &["Block", "Body Slam"])],
                vec![holding(sponge("Snorlax"), "Shed Shell"), sponge("Slowbro")],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(sw(1))],
            ],
        },
        &[(1, Player::P2)],
    );
}

#[test]
fn quick_claw_sometimes_moves_first() {
    // Quick Claw rolls 1 in 5 as the action is resolved (after Stall's -0.1, which it
    // overrides; not after Quick Draw's +0.1): a slow holder sometimes acts before faster Pokémon
    // of the same priority.
    check(Scenario {
        name: "quick claw",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Snorlax", &["Body Slam"]), "Quick Draw"),
                    "Quick Claw",
                ),
                holding(
                    with_ability(sponge_with("Slowbro", &["Scald"]), "Stall"),
                    "Quick Claw",
                ),
            ],
            vec![
                mon("Garchomp", &["Dragon Claw"]),
                mon("Weavile", &["Night Slash"]),
            ],
        ],
        script: repeat_doubles(4, [mv(0, 1), mv(0, 2)], [mv(0, 1), mv(0, 2)]),
    });
}

#[test]
fn eject_button_switches_its_holder_out() {
    // Eject Button: a damaging move (not Charm) switches its holder out, the button used up.
    // Champions leaves the U-turn user's own switch alone, so both sides switch. Of two holders
    // a spread move hits, only the first goes; Sheer Force does not stop it (Champions).
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "eject button",
        format: VGC,
        teams: [
            vec![
                mon("Weavile", &["U-turn", "Charm", "Rock Slide"]),
                with_ability(mon("Garchomp", &["Rock Slide", "Air Slash"]), "Sheer Force"),
                sponge("Snorlax"),
                sponge("Slowbro"),
            ],
            vec![
                holding(sponge("Snorlax"), "Eject Button"),
                holding(sponge("Slowbro"), "Eject Button"),
                sponge("Clefable"),
                holding(sponge("Corviknight"), "Eject Button"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(2, 0), sw(3)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    // A spread move hits two holders: only the first one's button goes off.
    check(Scenario {
        name: "eject button spread",
        format: VGC,
        teams: [
            vec![
                mon("Garchomp", &["Rock Slide"]),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![
                holding(sponge_with("Snorlax", &["Recover"]), "Eject Button"),
                holding(sponge_with("Slowbro", &["Recover"]), "Eject Button"),
                sponge("Clefable"),
                sponge("Corviknight"),
            ],
        ],
        script: repeat_doubles(1, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
    // A hit on the holder's Substitute does not set it off (the target is null to
    // AfterMoveSecondary).
    check(Scenario {
        name: "eject button substitute",
        format: BSS,
        teams: [
            vec![mon("Snorlax", &["Body Slam"])],
            vec![
                holding(
                    sponge_with("Weavile", &["Substitute", "Recover"]),
                    "Eject Button",
                ),
                sponge("Slowbro"),
            ],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn red_card_drags_the_attacker_out() {
    // Red Card: a damaging move's user is dragged out, the card used up; one with Suction Cups
    // stays (the card is still used up); Charm does nothing.
    check(Scenario {
        name: "red card",
        format: VGC,
        teams: [
            vec![
                mon("Weavile", &["Night Slash", "Charm"]),
                with_ability(mon("Garchomp", &["Dragon Claw"]), "Suction Cups"),
                sponge("Snorlax"),
                sponge("Slowbro"),
            ],
            vec![
                holding(sponge("Snorlax"), "Red Card"),
                holding(sponge("Slowbro"), "Red Card"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn mental_herb_ends_taunt_and_encore() {
    // Mental Herb: Taunt is ended at the next Update and the herb used up; Encore then sticks.
    check(Scenario {
        name: "mental herb",
        format: BSS,
        teams: [
            vec![mon("Grimmsnarl", &["Taunt", "Encore"])],
            vec![holding(
                sponge_with("Snorlax", &["Calm Mind", "Body Slam"]),
                "Mental Herb",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn white_herb_resets_lowered_stages() {
    // White Herb resets lowered stages and is used up: after Intimidate on switching in (its
    // onAnySwitchIn and onStart).
    check(Scenario {
        name: "white herb intimidate",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Arcanine", &["Charm"]), "Intimidate"),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![
                holding(mon("Garchomp", &["Close Combat"]), "White Herb"),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: repeat_doubles(1, [mv(0, 1), mv(0, 0)], [mv(0, 1), mv(0, 0)]),
    });
    // After a move (onAnyAfterMove): Close Combat's own drops; two equally fast holders' handlers
    // tie in each AfterMove.
    check(Scenario {
        name: "white herb after move",
        format: VGC,
        teams: [
            vec![
                mon("Arcanine", &["Charm"]),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![
                holding(mon("Garchomp", &["Close Combat"]), "White Herb"),
                holding(mon("Garchomp", &["Close Combat"]), "White Herb"),
            ],
        ],
        script: repeat_doubles(2, [mv(0, 1), mv(0, 0)], [mv(0, 1), mv(0, 2)]),
    });
    // After a foe's move (Charm), and at the end of the turn (Octolock's drops, order 29 after
    // Octolock's 14).
    check(Scenario {
        name: "white herb charm octolock",
        format: VGC,
        teams: [
            vec![
                mon("Arcanine", &["Charm", "Octolock"]),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![
                holding(sponge_with("Garchomp", &["Recover"]), "White Herb"),
                holding(sponge_with("Slowbro", &["Recover"]), "White Herb"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn weather_rocks_light_clay_and_terrain_extender_last_eight_turns() {
    // Drizzle from a Damp Rock holder and Sunny Day from a Heat Rock holder last 8 turns, Sand
    // Stream without a rock 5; Reflect from a Light Clay holder 8; Electric Surge from a Terrain
    // Extender holder 8, Grassy Terrain without one 5.
    check(Scenario {
        name: "weather rocks",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Politoed", &["Recover"]), "Drizzle"),
                "Damp Rock",
            )],
            vec![holding(
                sponge_with("Torkoal", &["Sunny Day", "Recover"]),
                "Heat Rock",
            )],
        ],
        script: (0..10)
            .map(|turn| {
                let p2 = if turn == 9 { mv(0, 0) } else { mv(1, 0) };
                [singles(mv(0, 0)), singles(p2)]
            })
            .collect(),
    });
    // A rock for another weather does nothing: Drizzle with an Icy Rock lasts 5 turns.
    check(Scenario {
        name: "wrong rock",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Politoed", &["Recover"]), "Drizzle"),
                "Icy Rock",
            )],
            vec![sponge_with("Torkoal", &["Recover"])],
        ],
        script: repeat(7, mv(0, 0), mv(0, 0)),
    });
    check(Scenario {
        name: "heat rock",
        format: BSS,
        teams: [
            vec![sponge_with("Politoed", &["Recover"])],
            vec![holding(
                sponge_with("Torkoal", &["Sunny Day", "Recover"]),
                "Heat Rock",
            )],
        ],
        script: (0..10)
            .map(|turn| {
                let p2 = if turn == 0 { mv(0, 0) } else { mv(1, 0) };
                [singles(mv(0, 0)), singles(p2)]
            })
            .collect(),
    });
    check(Scenario {
        name: "light clay terrain extender",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(
                        sponge_with("Raichu", &["Reflect", "Recover"]),
                        "Electric Surge",
                    ),
                    "Terrain Extender",
                ),
                holding(
                    sponge_with("Snorlax", &["Light Screen", "Recover"]),
                    "Light Clay",
                ),
            ],
            vec![
                with_ability(sponge_with("Tyranitar", &["Recover"]), "Sand Stream"),
                sponge_with("Slowbro", &["Grassy Terrain", "Recover"]),
            ],
        ],
        script: (0..10)
            .map(|turn| {
                let (a, b) = if turn == 0 {
                    (mv(0, 0), mv(0, 0))
                } else {
                    (mv(1, 0), mv(1, 0))
                };
                let p2b = if turn == 8 { mv(0, 0) } else { mv(1, 0) };
                [doubles(a, b), doubles(mv(0, 0), p2b)]
            })
            .collect(),
    });
}

#[test]
fn seeds_are_used_up_in_their_terrain() {
    // Electric Seed: Raichu's Electric Surge on switching in sets Snorlax's off (TerrainChange)
    // for +1 Defense; Slowbro's goes as it switches into Electric Terrain (its onStart, a
    // SwitchIn handler). Psychic Terrain sets off Clefable's Psychic Seed (+1 Special Defense),
    // and Grassy Terrain Corviknight's Grassy Seed (+1 Defense).
    let sw = |team_index| SlotAction::Switch { team_index };
    check_legal(
        Scenario {
            name: "seeds",
            format: VGC,
            teams: [
                vec![
                    with_ability(sponge_with("Raichu", &["Recover"]), "Electric Surge"),
                    holding(sponge_with("Snorlax", &["Recover"]), "Electric Seed"),
                    holding(sponge_with("Slowbro", &["Recover"]), "Electric Seed"),
                ],
                vec![
                    sponge_with("Indeedee", &["Psychic Terrain", "Grassy Terrain"]),
                    holding(sponge_with("Clefable", &["Recover"]), "Psychic Seed"),
                    holding(sponge_with("Corviknight", &["Recover"]), "Grassy Seed"),
                ],
            ],
            script: vec![
                [doubles(mv(0, 0), sw(2)), doubles(mv(0, 0), mv(0, 0))],
                [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), sw(2))],
                [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            ],
        },
        &[(0, Player::P1), (1, Player::P2)],
    );
}

#[test]
fn encore_leaves_a_mental_herb_holders_move_alone() {
    // Champions: Encore does not change the queued move of a Mental Herb holder, whose herb then
    // ends Encore: Snorlax uses the Body Slam it chose.
    check(Scenario {
        name: "encore mental herb",
        format: BSS,
        teams: [
            vec![mon("Grimmsnarl", &["Encore", "Spirit Break"])],
            vec![holding(
                sponge_with("Snorlax", &["Calm Mind", "Body Slam"]),
                "Mental Herb",
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn dragon_darts_and_future_sight_reach_after_move_secondary() {
    // Dragon Darts hitting both foes runs AfterMoveSecondary for both (its targetsCopy is all its
    // targets, not just the last hit's): the first one's Eject Button goes off. Future Sight's delayed hit runs it too:
    // the Red Card drags Alakazam out.
    check(Scenario {
        name: "dragon darts eject button",
        format: VGC,
        teams: [
            vec![
                hitter("Dragapult", "No Ability", &["Dragon Darts"]),
                sponge("Snorlax"),
            ],
            vec![
                holding(sponge_with("Snorlax", &["Recover"]), "Eject Button"),
                sponge_with("Slowbro", &["Recover"]),
                sponge("Clefable"),
            ],
        ],
        script: repeat_doubles(2, [mv(0, 1), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
    check(Scenario {
        name: "future sight red card",
        format: BSS,
        teams: [
            vec![
                mon("Alakazam", &["Future Sight", "Calm Mind"]),
                sponge("Snorlax"),
            ],
            vec![holding(sponge_with("Garchomp", &["Recover"]), "Red Card")],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn herbs_and_seeds_work_when_given_or_flung() {
    // White Herb has no switch-in onStart of its own (it has onAnySwitchIn, priority -2): it goes
    // after both Intimidates, though Mamoswine is between the two Intimidate users in speed. A seed or White Herb Recycle gives back runs its onStart at once; a
    // flung White Herb resets the target's lowered stages, a flung Mental Herb ends its Taunt.
    check(Scenario {
        name: "white herb two intimidates",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Arcanine", &["Charm"]), "Intimidate"),
                with_ability(mon("Incineroar", &["Charm"]), "Intimidate"),
            ],
            vec![
                holding(sponge_with("Mamoswine", &["Recover"]), "White Herb"),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: repeat_doubles(1, [mv(0, 1), mv(0, 2)], [mv(0, 0), mv(0, 0)]),
    });
    check(Scenario {
        name: "recycled seed",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Indeedee", &["Recover"]),
                "Psychic Surge",
            )],
            vec![holding(
                sponge_with("Snorlax", &["Recycle", "Recover"]),
                "Psychic Seed",
            )],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
    check(Scenario {
        name: "flung herbs",
        format: VGC,
        teams: [
            vec![
                holding(mon("Weavile", &["Fling", "Swords Dance"]), "White Herb"),
                holding(sponge_with("Alakazam", &["Fling", "Taunt"]), "Mental Herb"),
            ],
            vec![
                sponge_with("Garchomp", &["Close Combat"]),
                sponge_with("Grimmsnarl", &["Spirit Break"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(1, 2)), doubles(mv(0, 2), mv(0, 2))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 2), mv(0, 2))],
        ],
    });
}

#[test]
fn a_dragged_in_pokemon_meets_hazards_after_the_win() {
    // Moonblast and Body Slam wear the foes down; then Sparkling Aria knocks out both and hits
    // Primarina's ally, whose Red Card drags Primarina out anyway; the Pokémon dragged in still
    // takes Stealth Rock (only handlers that exist are gathered: no Healing Wish one to stop the
    // event after the win).
    check(Scenario {
        name: "drag after win",
        format: VGC,
        teams: [
            vec![
                hitter("Primarina", "No Ability", &["Sparkling Aria", "Moonblast"]),
                holding(hitter("Snorlax", "No Ability", &["Body Slam"]), "Red Card"),
                sponge("Slowbro"),
            ],
            vec![
                mon("Alakazam", &["Stealth Rock"]),
                mon("Weavile", &["Swords Dance"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 2), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn psych_up_moves_a_kept_focus_energy_behind_newer_volatiles() {
    // Psych Up removes the user's critical-hit volatiles before copying the target's, so
    // Aromatisse's Focus Energy (copied from Absol on turn 1) goes behind the Yawn Espeon gives
    // it on turn 2 (Showdown's volatiles keep insertion order, which the dump compares).
    check(Scenario {
        name: "psych up order",
        format: VGC,
        teams: [
            twice(vec![
                mon("Aromatisse", &["Psych Up", "Protect"]),
                mon("Espeon", &["Yawn", "Protect"]),
            ]),
            twice(vec![
                mon("Absol", &["Focus Energy", "Protect"]),
                mon("Kommo-o", &["Protect"]),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, -1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn a_choice_lock_comes_before_the_volatiles_its_move_adds() {
    // The Choice item's onModifyMove adds choicelock before Dig's twoturnmove (and its own
    // `dig`) or Ally Switch's allyswitch.
    check(Scenario {
        name: "choice lock order",
        format: BSS,
        teams: [
            vec![holding(mon("Garchomp", &["Dig"]), "Choice Scarf")],
            vec![mon("Snorlax", &["Protect", "Body Slam"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
    check(Scenario {
        name: "choice lock ally switch order",
        format: VGC,
        teams: [
            twice(vec![
                holding(mon("Aromatisse", &["Ally Switch"]), "Choice Scarf"),
                mon("Snorlax", &["Protect"]),
            ]),
            twice(vec![
                mon("Absol", &["Protect"]),
                mon("Kommo-o", &["Protect"]),
            ]),
        ],
        script: repeat_doubles(3, [mv(0, 0), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn residual_handlers_follow_the_order_volatiles_were_added_in() {
    // Aegislash's King's Shield and stall come before the Perish Song Gengar sings after them,
    // and on later turns the restarted stall keeps its place while King's Shield goes to the
    // end. The duration-only volatiles tie in the residual sort, and the swaps of the
    // selection sort carry their input order into the shuffle (sweep offset 16200).
    let mut script = vec![[singles(mv(0, 0)), singles(mv(0, 0))]];
    script.extend(repeat(3, mv(0, 0), mv(1, 0)));
    check(Scenario {
        name: "residual volatile order",
        format: BSS,
        teams: [
            vec![
                mon("Aegislash", &["King's Shield"]),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                mon("Gengar", &["Perish Song", "Shadow Ball"]),
                mon("Snorlax", &["Body Slam"]),
            ],
        ],
        script,
    });
}

#[test]
fn a_volatile_from_an_earlier_action_stays_ahead_of_a_later_one() {
    // The Metronome item's volatile comes with its holder's switch-in (its onStart), so it stays
    // ahead of the flashfire volatile Arcanine's Flash Fire adds when Charizard's Flamethrower
    // hits it later, though both are set without addVolatile's own bookkeeping.
    check(Scenario {
        name: "volatile order across actions",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(mon("Arcanine", &["Protect", "Flare Blitz"]), "Flash Fire"),
                "Metronome",
            )],
            vec![mon("Charizard", &["Flamethrower"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

/// Use move `index` with Mega Evolution, at Showdown target location `target`.
fn mega(index: u8, target: i8) -> SlotAction {
    SlotAction::Move {
        index,
        target,
        gimmick: Gimmick::Mega,
    }
}

#[test]
fn mega_evolution_changes_forme_before_the_moves_and_lasts() {
    // Manectric Mega Evolves before the moves (megaEvo, order 104) and then outspeeds Weavile
    // (135 to 125 base Speed: the queue is re-sorted before the first move), so its Roost fails
    // at full HP before Knock Off hits; Mega Manectric's Intimidate starts at once. Knock Off neither gets its 1.5x nor removes the Mega Stone,
    // Trick and Thief fail to take it, and a later turn offers no second Mega Evolution. Switched
    // out and back, it is still Mega Manectric, and its Intimidate (now its base ability) runs
    // again on switch-in.
    check_legal(
        Scenario {
            name: "mega manectric",
            format: BSS,
            teams: [
                vec![
                    holding(
                        sponge_with("Manectric", &["Thunderbolt", "Roost"]),
                        "Manectite",
                    ),
                    sponge("Snorlax"),
                ],
                vec![
                    sponge_with("Weavile", &["Knock Off", "Trick", "Thief", "Swords Dance"]),
                    sponge("Snorlax"),
                ],
            ],
            script: vec![
                [singles(mega(1, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(mv(1, 0))],
                [singles(mv(1, 0)), singles(mv(2, 0))],
                [
                    singles(SlotAction::Switch { team_index: 1 }),
                    singles(mv(3, 0)),
                ],
                [
                    singles(SlotAction::Switch { team_index: 0 }),
                    singles(mv(0, 0)),
                ],
                [singles(mv(0, 0)), singles(mv(0, 0))],
            ],
        },
        &[(0, Player::P1)],
    );
}

#[test]
fn one_mega_evolution_per_side_in_speed_order() {
    // Each side Mega Evolves one Pokémon: the megaEvo actions go by speed (Manectric first), so
    // Mega Manectric's Intimidate meets Weavile's White Herb (used up at AfterMega), then Mega
    // Scrafty's Intimidate lowers both of p1's. Kangaskhan cannot Mega Evolve once Manectric has
    // (the turn after, the script's choice is not offered and a plain move is used).
    check_legal(
        Scenario {
            name: "mega doubles",
            format: VGC,
            teams: [
                vec![
                    holding(sponge_with("Manectric", &["Protect"]), "Manectite"),
                    holding(
                        sponge_with("Kangaskhan", &["Protect", "Double-Edge"]),
                        "Kangaskhanite",
                    ),
                ],
                vec![
                    holding(sponge_with("Scrafty", &["Protect"]), "Scraftinite"),
                    holding(
                        sponge_with("Weavile", &["Protect", "Swords Dance"]),
                        "White Herb",
                    ),
                ],
            ],
            script: vec![
                [doubles(mega(0, 0), mv(0, 0)), doubles(mega(0, 0), mv(1, 0))],
                [doubles(mv(0, 0), mega(1, 1)), doubles(mv(0, 0), mv(1, 0))],
            ],
        },
        &[(0, Player::P1), (0, Player::P2)],
    );
    // White Herb's onAnyAfterMega: Mega Scrafty's Intimidate lowers Weavile's Attack, and its
    // White Herb restores it at once, before Weavile (faster than everyone else) attacks.
    check(Scenario {
        name: "white herb after mega",
        format: VGC,
        teams: [
            vec![
                holding(sponge_with("Scrafty", &["Swords Dance"]), "Scraftinite"),
                sponge_with("Kangaskhan", &["Swords Dance"]),
            ],
            vec![
                holding(mon("Weavile", &["Night Slash"]), "White Herb"),
                sponge_with("Snorlax", &["Swords Dance"]),
            ],
        ],
        script: vec![[doubles(mega(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(0, 0))]],
    });
    // Two Mega Evolutions of the same speed: the tie is shuffled.
    check(Scenario {
        name: "mega speed tie",
        format: BSS,
        teams: [
            vec![holding(mon("Charizard", &["Roost"]), "Charizardite Y")],
            vec![holding(mon("Charizard", &["Roost"]), "Charizardite Y")],
        ],
        script: vec![[singles(mega(0, 0)), singles(mega(0, 0))]],
    });
}

#[test]
fn a_mega_stone_stays_with_its_species() {
    // Its own Mega Stone cannot be flung, knocked off (no 1.5x either), stolen, tricked away or
    // corroded, before or after Mega Evolution.
    check(Scenario {
        name: "mega stone stays",
        format: BSS,
        teams: [
            vec![holding(
                sponge_with("Charizard", &["Fling", "Roost"]),
                "Charizardite Y",
            )],
            vec![sponge_with(
                "Snorlax",
                &["Knock Off", "Thief", "Trick", "Corrosive Gas"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mega(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(3, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    // Another species' Mega Stone can be taken from its holder and flung, but not given to its
    // own species: Alakazam's Trick of a Charizardite onto Charizard fails, and Charizard's
    // Thief takes it only to give it back; then Alakazam flings it (80 power).
    check(Scenario {
        name: "mega stone other species",
        format: BSS,
        teams: [
            vec![holding(
                sponge_with("Alakazam", &["Trick", "Fling", "Recover"]),
                "Charizardite Y",
            )],
            vec![sponge_with("Charizard", &["Thief", "Roost"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
    // Floettite and Meowsticite keep to the exact formes in their megaStone (Floette-Eternal):
    // Knock Off leaves it, and Snorlax's Trick fails, both items staying where they were.
    check(Scenario {
        name: "floettite stays",
        format: BSS,
        teams: [
            vec![holding(
                sponge_with("Floette-Eternal", &["Moonblast", "Roost"]),
                "Floettite",
            )],
            vec![holding(
                sponge_with("Snorlax", &["Knock Off", "Trick"]),
                "Leftovers",
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mega(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn mega_evolution_of_a_transformed_or_disguised_pokemon() {
    // A transformed Charizard Mega Evolves into Charizard-Mega-Y (types, stats, Drought) but
    // keeps the moves it copied. One with Imposter does the same after transforming on entry.
    check(Scenario {
        name: "mega after transform",
        format: BSS,
        teams: [
            vec![holding(
                sponge_with("Charizard", &["Transform", "Roost"]),
                "Charizardite Y",
            )],
            vec![sponge_with("Venusaur", &["Sludge Bomb", "Giga Drain"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mega(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "mega imposter",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Charizard", &["Roost"]), "Imposter"),
                "Charizardite Y",
            )],
            vec![sponge_with("Venusaur", &["Sludge Bomb", "Giga Drain"])],
        ],
        script: vec![
            [singles(mega(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
    // A Charizard disguised by Illusion loses the ability but keeps the disguise when it Mega
    // Evolves (Champions clears the ability first, so Illusion never Ends): the foe's
    // Transform still fails on it, and a hit no longer breaks it.
    check(Scenario {
        name: "mega illusion",
        format: BSS,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Charizard", &["Roost"]), "Illusion"),
                    "Charizardite Y",
                ),
                sponge("Snorlax"),
            ],
            vec![sponge_with("Venusaur", &["Transform", "Sludge Bomb"])],
        ],
        script: vec![
            [singles(mega(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    // The disguise belongs to the Pokémon: it is still up after switching out and back in
    // (Drought, its ability now, does not disguise it again, and nothing ends it).
    check(Scenario {
        name: "mega illusion kept",
        format: BSS,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Charizard", &["Roost"]), "Illusion"),
                    "Charizardite Y",
                ),
                sponge("Snorlax"),
            ],
            vec![sponge_with("Venusaur", &["Transform", "Recover"])],
        ],
        script: vec![
            [singles(mega(0, 0)), singles(mv(1, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [
                singles(SlotAction::Switch { team_index: 0 }),
                singles(mv(1, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn mega_evolution_resets_types_and_keeps_unburden_on_a_kept_stone() {
    // Soaked into a Water type, Charizard is Fire and Flying again once it Mega Evolves
    // (setSpecies resets the types): Venusaur's Thunderbolt is super effective on it again. Unburden's onTakeItem runs before the Mega Stone's, so Knock Off
    // leaves an Unburden Charizard its stone but gives it the unburden volatile.
    check(Scenario {
        name: "mega type reset",
        format: BSS,
        teams: [
            vec![holding(
                sponge_with("Charizard", &["Roost"]),
                "Charizardite Y",
            )],
            vec![sponge_with("Venusaur", &["Soak", "Thunderbolt"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mega(0, 0)), singles(mv(1, 0))],
        ],
    });
    check(Scenario {
        name: "mega stone unburden",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Charizard", &["Roost"]), "Unburden"),
                "Charizardite Y",
            )],
            vec![sponge_with("Snorlax", &["Knock Off"])],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn throat_chop_and_heal_block_stop_called_moves() {
    // Throat Chop's and Heal Block's onModifyMove stop a sound or healing move that Copycat
    // calls (BeforeMove only sees Copycat), and useMoveInner then draws a random foe before
    // failing (the turn after shows the draw). Doubles: in singles getRandomTarget returns the
    // one foe without a draw. Dragapult and Jolteon, faster than Weavile, only Bulk Up, so
    // Copycat (Snorlax, slowest) copies Weavile's move. Throat Chop lasts through turn 2;
    // Psychic Noise heal-blocks Snorlax on turn 3; Earthquake leaves Weavile something to
    // Recover.
    let turns = [(1, 0), (0, 1), (1, 2), (0, 3), (1, 0)];
    check(Scenario {
        name: "called move stopped",
        format: VGC,
        teams: [
            twice(vec![
                sponge_with("Snorlax", &["Copycat", "Earthquake"]),
                sponge_with("Dragapult", &["Bulk Up"]),
            ]),
            twice(vec![
                sponge_with(
                    "Weavile",
                    &["Throat Chop", "Hyper Voice", "Psychic Noise", "Recover"],
                ),
                sponge_with("Jolteon", &["Bulk Up"]),
            ]),
        ],
        script: turns
            .iter()
            .map(|&(snorlax, weavile)| {
                [
                    doubles(mv(snorlax, 0), mv(0, 0)),
                    doubles(mv(weavile, 1), mv(0, 0)),
                ]
            })
            .collect(),
    });
}

#[test]
fn ties_found_once_mega_stones_joined_random_teams() {
    // Two equally fast redirectors: the older Follow Me or Rage Powder volatile (its
    // effectOrder) takes the move (priorityEvent: the first that applies wins). The +2 moves
    // tie, so the seeds try both orders.
    check(Scenario {
        name: "redirect volatile order",
        format: VGC,
        teams: [
            twice(vec![
                mon("Weavile", &["Night Slash"]),
                mon("Garchomp", &["Protect"]),
            ]),
            twice(vec![
                sponge_with("Snorlax", &["Follow Me"]),
                sponge_with("Slowbro", &["Rage Powder"]),
            ]),
        ],
        script: repeat_doubles(3, [mv(0, 1), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
    // A new ability state comes after every earlier one: Worry Seed, or Transform (into its
    // ally Snorlax, same speed), makes Slowbro's Rage Powder lose the tie to Snorlax's Follow Me
    // though Slowbro switched in first.
    check(Scenario {
        name: "redirect after worry seed",
        format: VGC,
        teams: [
            twice(vec![
                mon("Weavile", &["Night Slash", "Protect"]),
                mon("Garchomp", &["Worry Seed", "Protect"]),
            ]),
            twice(vec![
                sponge_with("Slowbro", &["Rage Powder", "Slack Off"]),
                sponge_with("Snorlax", &["Follow Me", "Rest"]),
            ]),
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "redirect after transform",
        format: VGC,
        teams: [
            twice(vec![
                mon("Weavile", &["Night Slash", "Protect"]),
                mon("Garchomp", &["Protect"]),
            ]),
            twice(vec![
                sponge_with("Slowbro", &["Transform"]),
                sponge_with("Snorlax", &["Follow Me", "Rest"]),
            ]),
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, -2), mv(1, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    // ModifySecondaries' handlers, the target's Shield Dust and the user's Parental Bond, tie
    // between equally fast Pokémon, also for Ceaseless Edge's empty secondary.
    check(Scenario {
        name: "modify secondaries tie",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Vivillon", &["Ceaseless Edge", "Apple Acid"]),
                "Parental Bond",
            )],
            vec![with_ability(
                sponge_with("Vivillon", &["Roost"]),
                "Shield Dust",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    // Two equally fast Sweet Veil allies tie at every TryAddVolatile: twoturnmove and the
    // move's own volatile when Sky Attack charges, and the volatile Sparkling Aria's secondary
    // adds to each target.
    check(Scenario {
        name: "try add volatile ties",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(sponge_with("Snorlax", &["Sky Attack"]), "Sweet Veil"),
                with_ability(sponge_with("Slowbro", &["Protect"]), "Sweet Veil"),
            ]),
            twice(vec![
                sponge_with("Primarina", &["Sparkling Aria"]),
                sponge_with("Garchomp", &["Protect"]),
            ]),
        ],
        script: repeat_doubles(2, [mv(0, 1), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn mega_sol_moves_act_as_if_in_sun() {
    // Meganium Mega Evolves into Meganium-Mega (Mega Sol). In rain, its moves see sun: Weather
    // Ball is a 100-power Fire move with sun's 1.5x, Hydro Pump is halved, Solar Beam fires at
    // once at full power, Synthesis heals 2/3, Growth raises by 2, Electro Shot charges, and
    // Thunder has 50% accuracy; the foe's Water move still gets rain's boost.
    check_legal(
        Scenario {
            name: "mega sol rain",
            format: BSS,
            teams: [
                vec![holding(
                    sponge_with(
                        "Meganium",
                        &["Weather Ball", "Solar Beam", "Synthesis", "Growth"],
                    ),
                    "Meganiumite",
                )],
                vec![with_ability(
                    sponge_with("Politoed", &["Hydro Pump", "Rain Dance"]),
                    "Drizzle",
                )],
            ],
            script: vec![
                [singles(mega(0, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(mv(0, 0))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
                [singles(mv(3, 0)), singles(mv(0, 0))],
            ],
        },
        &[(0, Player::P1)],
    );
    check(Scenario {
        name: "mega sol charge and accuracy",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Meganium", &["Electro Shot", "Thunder", "Hydro Pump"]),
                "Mega Sol",
            )],
            vec![with_ability(
                sponge_with("Politoed", &["Recover"]),
                "Drizzle",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
        ],
    });
    // Sand's and snow's defence boosts are the weather condition's own handlers, which see sun
    // during a Mega Sol user's move: Tyranitar gets no Special Defense, Abomasnow no Defense.
    check(Scenario {
        name: "mega sol sand",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Meganium", &["Energy Ball", "Sandstorm"]),
                "Mega Sol",
            )],
            vec![sponge_with("Tyranitar", &["Recover"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    // Blizzard's sure hit in snow reads the field's weather (field.isWeather), not the user's
    // effective weather, so a Mega Sol user's Blizzard never misses in snow.
    check(Scenario {
        name: "mega sol snow",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Meganium", &["Wood Hammer", "Snowscape", "Blizzard"]),
                "Mega Sol",
            )],
            // Calm Mind, not Recover, so every hit shows.
            vec![sponge_with("Abomasnow", &["Calm Mind"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
        ],
    });
    // With no weather at all, a Mega Sol user's Weather Ball is still a 100-power Fire move.
    check(Scenario {
        name: "mega sol clear skies",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Meganium", &["Weather Ball"]),
                "Mega Sol",
            )],
            vec![sponge_with("Snorlax", &["Bulk Up"])],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
    // Future Sight lands through trySpreadMoveHit with notActive, whose setActiveMove makes its
    // user the active Pokémon: a Mega Sol user's Future Sight sees sun, so in sandstorm the
    // Rock-type Glimmora gets no Special Defense from it. Snorlax's Future Sight, the same
    // turn order otherwise, lands against the boost.
    for user in ["Meganium", "Snorlax"] {
        check(Scenario {
            name: if user == "Meganium" {
                "mega sol future sight"
            } else {
                "mega sol future sight control"
            },
            format: BSS,
            teams: [
                vec![with_ability(
                    sponge_with(user, &["Future Sight", "Sandstorm", "Protect"]),
                    if user == "Meganium" {
                        "Mega Sol"
                    } else {
                        "No Ability"
                    },
                )],
                vec![sponge_with("Glimmora", &["Recover"])],
            ],
            script: vec![
                [singles(mv(1, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
            ],
        });
    }
    // Cloud Nine skips the weather's handlers altogether, sun's freeze immunity included, so a
    // Mega Sol user's Ice Beam can still freeze in sun. Gastro Acid stops Mega Sol.
    check(Scenario {
        name: "mega sol freeze",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Meganium", &["Sunny Day", "Ice Beam"]),
                "Mega Sol",
            )],
            vec![with_ability(
                sponge_with("Snorlax", &["Recover"]),
                "Cloud Nine",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "mega sol suppressed",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Meganium", &["Weather Ball", "Hydro Pump"]),
                "Mega Sol",
            )],
            vec![with_ability(
                sponge_with("Politoed", &["Gastro Acid", "Recover"]),
                "Drizzle",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn aura_guard_halves_contact_damage() {
    // Lucario Mega Evolves (Lucarionite Z) into Aura Guard: contact moves do half, others full;
    // a Mold Breaker's contact move ignores it.
    check(Scenario {
        name: "aura guard",
        format: VGC,
        teams: [
            vec![
                holding(
                    sponge_with("Lucario", &["Protect", "Swords Dance"]),
                    "Lucarionite Z",
                ),
                sponge_with("Snorlax", &["Protect"]),
            ],
            vec![
                with_ability(
                    mon("Garchomp", &["Dragon Claw", "Stone Edge"]),
                    "No Ability",
                ),
                with_ability(mon("Excadrill", &["Iron Head"]), "Mold Breaker"),
            ],
        ],
        script: vec![
            [doubles(mega(1, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(1, 1), mv(0, 1))],
        ],
    });
}

#[test]
fn items_and_hits_the_mega_stone_sweep_found() {
    // A White Herb Recycle gives back under Magic Room is used up at once (its onStart runs
    // anyway), but its onUse, suppressed, does not reset the Attack Charm lowered.
    check(Scenario {
        name: "white herb recycled in magic room",
        format: BSS,
        teams: [
            vec![holding(
                sponge_with("Vivillon", &["Recycle", "Magic Room", "Roost"]),
                "White Herb",
            )],
            vec![sponge_with("Weavile", &["Charm", "Roost"])],
        ],
        script: vec![
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
        ],
    });
    // Snore is usable asleep, so Parental Bond's second hit still lands on a sleeping user.
    check(Scenario {
        name: "parental bond snore",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Kangaskhan", &["Snore"]),
                "Parental Bond",
            )],
            vec![sponge_with("Weavile", &["Sleep Powder", "Roost"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn defiant_and_competitive_answer_falls_from_foes() {
    // Each fall from a foe gives +2 (AfterEachBoost, stat by stat): Intimidate and Snarl once,
    // Parting Shot's two falls twice, a reflected Mirror Armor fall too; the holder's own Close
    // Combat falls do not count.
    check(Scenario {
        name: "defiant",
        format: BSS,
        teams: [
            vec![
                with_ability(
                    sponge_with("Kingambit", &["Close Combat", "Recover"]),
                    "Defiant",
                ),
                with_ability(sponge_with("Milotic", &["Recover"]), "Competitive"),
            ],
            vec![
                with_ability(
                    sponge_with("Slowbro", &["Parting Shot", "Snarl"]),
                    "Intimidate",
                ),
                sponge_with("Snorlax", &["Recover"]),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "defiant mirror armor",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Kingambit", &["Charm", "Recover"]),
                "Defiant",
            )],
            vec![with_ability(
                sponge_with("Corviknight", &["Roost"]),
                "Mirror Armor",
            )],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn contrary_reverses_every_change() {
    // Swords Dance lowers, Leaf Storm raises, Intimidate raises; a Mold Breaker's Charm ignores
    // Contrary (breakable). Contrary reverses the change before the cap: two more Leaf Storms
    // take Special Attack to +6, and Calm Mind then lowers it to +5 (capping first would leave
    // no change).
    check(Scenario {
        name: "contrary",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with(
                    "Serperior",
                    &["Swords Dance", "Leaf Storm", "Recover", "Calm Mind"],
                ),
                "Contrary",
            )],
            vec![
                with_ability(sponge_with("Incineroar", &["Recover"]), "Intimidate"),
                with_ability(sponge_with("Excadrill", &["Charm"]), "Mold Breaker"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [
                singles(mv(2, 0)),
                singles(SlotAction::Switch { team_index: 1 }),
            ],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(3, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn on_hit_stat_abilities() {
    // Justified (Dark), Rattled (Dark, Bug, Ghost, and Intimidate), Stamina (any hit), Weak
    // Armor (physical: -1 Defense, +2 Speed).
    check(Scenario {
        name: "on hit boosts",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge_with("Lucario", &["Recover"]), "Justified"),
                with_ability(sponge_with("Arcanine", &["Recover"]), "Rattled"),
                with_ability(sponge_with("Mudsdale", &["Recover"]), "Stamina"),
                with_ability(sponge_with("Skarmory", &["Recover"]), "Weak Armor"),
            ],
            vec![
                with_ability(
                    mon("Weavile", &["Night Slash", "X-Scissor", "Ice Shard"]),
                    "Intimidate",
                ),
                mon("Garchomp", &["Dragon Claw", "Shadow Claw"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(1, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(0, 1))],
            [
                doubles(
                    SlotAction::Switch { team_index: 2 },
                    SlotAction::Switch { team_index: 3 },
                ),
                doubles(mv(2, 1), mv(0, 2)),
            ],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
        ],
    });
    // Electromorphosis gives its holder `charge` (order 1, before Rocky Helmet's recoil in the
    // left-to-right order of DamagingHit); the charged Thunderbolt does double.
    check(Scenario {
        name: "electromorphosis",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(
                        sponge_with("Bellibolt", &["Thunderbolt", "Recover"]),
                        "Electromorphosis",
                    ),
                    "Rocky Helmet",
                ),
                with_ability(sponge_with("Rotom", &["Recover"]), "Electromorphosis"),
            ],
            vec![
                mon("Garchomp", &["Dragon Claw", "Earthquake"]),
                sponge_with("Snorlax", &["Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
        ],
    });
}

#[test]
fn anger_point_steadfast_and_moxie() {
    // Anger Point maxes Attack after a critical hit (Focus Energy and Night Slash make them
    // likely; Min mode crits every hit).
    check(Scenario {
        name: "anger point",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Tauros", &["Recover", "Swords Dance"]),
                "Anger Point",
            )],
            vec![mon("Weavile", &["Night Slash", "Focus Energy"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    // Steadfast gains Speed when it flinches.
    check(Scenario {
        name: "steadfast",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Gallade", &["Recover"]),
                "Steadfast",
            )],
            vec![mon("Weavile", &["Fake Out", "Night Slash"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
    // Moxie gains Attack for each Pokémon its move knocks out (two at once for Earthquake).
    check(Scenario {
        name: "moxie",
        format: VGC,
        teams: [
            vec![
                hitter("Krookodile", "Moxie", &["Earthquake", "Crunch"]),
                mon("Corviknight", &["Roost"]),
            ],
            vec![
                mon("Pikachu", &["Recover"]),
                mon("Raichu", &["Recover"]),
                sponge_with("Snorlax", &["Recover"]),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn berserk_holds_its_berry_until_after_the_move() {
    // A single-hit move that takes Berserk's holder to half or less: no Sitrus Berry during the
    // hit, +1 Special Attack at AfterMoveSecondary, then the berry at the next Update. After a
    // multi-hit move (Dual Wingbeat) it eats at once, and Berserk measures the move's total.
    for (name, second) in [("berserk", 0), ("berserk multihit", 1)] {
        check(Scenario {
            name,
            format: BSS,
            teams: [
                vec![holding(
                    with_ability(sponge_with("Drampa", &["Calm Mind"]), "Berserk"),
                    "Sitrus Berry",
                )],
                vec![mon("Garchomp", &["Dragon Claw", "Dual Wingbeat"])],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(second, 0))],
                [singles(mv(0, 0)), singles(mv(second, 0))],
                [singles(mv(0, 0)), singles(mv(second, 0))],
            ],
        });
    }
}

#[test]
fn moody_and_opportunist() {
    // Moody raises a random stat by 2 and lowers another each turn; the foe's Opportunist copies
    // the raises at the residual.
    check(Scenario {
        name: "moody",
        format: BSS,
        teams: [
            vec![with_ability(sponge_with("Glimmora", &["Recover"]), "Moody")],
            vec![with_ability(
                sponge_with("Snorlax", &["Recover"]),
                "Opportunist",
            )],
        ],
        script: repeat(4, mv(0, 0), mv(0, 0)),
    });
    // Opportunist copies a foe's raises after the foe's move (AfterMove: Swords Dance, and
    // Defiant's answer to Intimidate on a switch-in), but not another Opportunist's copy.
    check(Scenario {
        name: "opportunist",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with("Espathra", &["Swords Dance", "Protect"]),
                    "Opportunist",
                ),
                with_ability(sponge_with("Kingambit", &["Protect"]), "Defiant"),
            ],
            vec![
                with_ability(
                    sponge_with("Garchomp", &["Swords Dance", "Protect"]),
                    "Opportunist",
                ),
                with_ability(sponge_with("Incineroar", &["Parting Shot"]), "Intimidate"),
                with_ability(sponge_with("Arcanine", &["Protect"]), "Intimidate"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 1))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 2))],
        ],
    });
}

#[test]
fn contact_abilities_punish_the_attacker() {
    // Static, Flame Body and Poison Point (3 in 10 on contact), Effect Spore (a 0-99 draw on
    // contact, not on a Grass type), Gooey (-1 Speed), Cute Charm (3 in 10 attraction), Rough
    // Skin (1/8, order 1), each hit in turn by a contact move and a non-contact one.
    for (name, holder, ability) in [
        ("static", "Pikachu", "Static"),
        ("flame body", "Volcarona", "Flame Body"),
        ("poison point", "Toxapex", "Poison Point"),
        ("effect spore", "Vileplume", "Effect Spore"),
        ("gooey", "Goodra", "Gooey"),
        ("cute charm", "Sylveon", "Cute Charm"),
        ("rough skin", "Garchomp", "Rough Skin"),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                vec![
                    with_ability(sponge_with(holder, &["Recover"]), ability),
                    sponge_with("Snorlax", &["Recover"]),
                ],
                vec![
                    PokemonSet {
                        gender: Some("M".into()),
                        ..sponge_with("Weavile", &["Night Slash", "Ice Beam"])
                    },
                    PokemonSet {
                        gender: Some("F".into()),
                        ..sponge_with("Leafeon", &["Leaf Blade", "Recover"])
                    },
                ],
            ],
            script: vec![
                [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
                [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 1), mv(0, 1))],
                [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(1, 0))],
            ],
        });
    }
}

#[test]
fn fainting_and_on_hit_abilities() {
    // Aftermath (1/4 to a contact attacker that knocked the holder out, unless Damp is on the
    // field), Innards Out (the HP the holder lost, every hit of the move), Cursed Body (3 in
    // 10 disables any move but Struggle), Seed Sower and Sand Spit (terrain, weather), Spicy
    // Spray (burns the attacker), and the attacker's Poison Touch (3 in 10 on contact, not
    // through Shield Dust).
    check(Scenario {
        name: "aftermath innards out",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Gengar", &["Recover"]), "Aftermath"),
                with_ability(mon("Goodra", &["Recover"]), "Innards Out"),
                sponge_with("Snorlax", &["Recover"]),
                sponge_with("Slowbro", &["Recover"]),
            ],
            vec![
                hitter("Weavile", "No Ability", &["Night Slash", "Triple Axel"]),
                hitter("Kingambit", "No Ability", &["Kowtow Cleave"]),
            ],
        ],
        script: vec![[doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(0, 1))]],
    });
    check(Scenario {
        name: "aftermath damp",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Gengar", &["Recover"]), "Aftermath"),
                with_ability(sponge_with("Politoed", &["Recover"]), "Damp"),
            ],
            vec![
                hitter("Weavile", "No Ability", &["Night Slash"]),
                sponge_with("Snorlax", &["Recover"]),
            ],
        ],
        script: vec![[doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))]],
    });
    // Damp's onAnyDamage is breakable: a Mold Breaker Weavile's knockout gets the Aftermath.
    check(Scenario {
        name: "aftermath damp mold breaker",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Gengar", &["Recover"]), "Aftermath"),
                with_ability(sponge_with("Politoed", &["Recover"]), "Damp"),
            ],
            vec![
                hitter("Weavile", "Mold Breaker", &["Night Slash"]),
                sponge_with("Snorlax", &["Recover"]),
            ],
        ],
        script: vec![[doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))]],
    });
    check(Scenario {
        name: "cursed body",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Froslass", &["Recover"]),
                "Cursed Body",
            )],
            vec![sponge_with("Weavile", &["Night Slash", "Ice Shard"])],
        ],
        script: repeat(6, mv(0, 0), mv(0, 0)),
    });
    check(Scenario {
        name: "seed sower sand spit spicy spray",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge_with("Arboliva", &["Recover"]), "Seed Sower"),
                with_ability(sponge_with("Sandaconda", &["Recover"]), "Sand Spit"),
                with_ability(sponge_with("Scovillain", &["Recover"]), "Spicy Spray"),
            ],
            vec![
                sponge_with("Weavile", &["Night Slash"]),
                sponge_with("Garchomp", &["Dragon Claw"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
            [
                doubles(SlotAction::Switch { team_index: 2 }, mv(0, 0)),
                doubles(mv(0, 1), mv(0, 1)),
            ],
        ],
    });
    check(Scenario {
        name: "poison touch",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with("Weavile", &["Night Slash", "Ice Beam"]),
                    "Poison Touch",
                ),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![
                sponge_with("Garchomp", &["Recover"]),
                with_ability(sponge_with("Vivillon", &["Recover"]), "Shield Dust"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn ability_swapping_and_item_stealing_abilities() {
    // Mummy spreads to a contact attacker (ending its ability: Intimidate does not come back);
    // Wandering Spirit swaps abilities with one (the attacker's new Intimidate starts after the
    // holder's new ability).
    check(Scenario {
        name: "mummy wandering spirit",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge_with("Runerigus", &["Recover"]), "Mummy"),
                with_ability(sponge_with("Runerigus", &["Recover"]), "Wandering Spirit"),
            ],
            vec![
                with_ability(sponge_with("Weavile", &["Night Slash"]), "Intimidate"),
                with_ability(sponge_with("Garchomp", &["Dragon Claw"]), "Rough Skin"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(0, 1))],
        ],
    });
    // Pickpocket takes a contact attacker's item; Magician's user takes the item of a Pokémon
    // its move hit, the fastest first.
    check(Scenario {
        name: "pickpocket magician",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with("Weavile", &["Night Slash", "Recover"]),
                    "Pickpocket",
                ),
                with_ability(
                    sponge_with("Delphox", &["Heat Wave", "Recover"]),
                    "Magician",
                ),
            ],
            vec![
                holding(sponge_with("Garchomp", &["Dragon Claw"]), "Life Orb"),
                holding(sponge_with("Snorlax", &["Body Slam"]), "Sitrus Berry"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 2), mv(0, 1))],
        ],
    });
}

#[test]
fn status_and_crit_abilities() {
    // Synchronize passes poison, burn and paralysis back to their source (not sleep, not Toxic
    // Spikes'); Corrosion poisons Steel and Poison types; Merciless always crits a poisoned
    // target; Stench adds a 10% flinch (one, with King's Rock).
    check(Scenario {
        name: "synchronize",
        format: BSS,
        teams: [
            vec![
                with_ability(sponge_with("Espeon", &["Recover"]), "Synchronize"),
                with_ability(sponge_with("Gardevoir", &["Recover"]), "Synchronize"),
            ],
            vec![sponge_with(
                "Alakazam",
                &["Sleep Powder", "Toxic", "Recover"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(2, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
        ],
    });
    // Toxic Spikes' poison (the foe in front counts as its source) is not passed back.
    check(Scenario {
        name: "synchronize toxic spikes",
        format: BSS,
        teams: [
            vec![sponge_with("Snorlax", &["Toxic Spikes", "Recover"])],
            vec![
                sponge_with("Slowbro", &["Recover"]),
                with_ability(sponge_with("Espeon", &["Recover"]), "Synchronize"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(mv(1, 0)),
                singles(SlotAction::Switch { team_index: 1 }),
            ],
        ],
    });
    check(Scenario {
        name: "corrosion merciless",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Toxapex", &["Toxic", "Liquidation"]),
                "Corrosion",
            )],
            vec![
                sponge_with("Corviknight", &["Roost"]),
                with_ability(sponge_with("Garchomp", &["Recover"]), "Merciless"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "merciless",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Toxapex", &["Toxic", "Liquidation"]),
                "Merciless",
            )],
            vec![sponge_with("Snorlax", &["Calm Mind"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "stench",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Garbodor", &["Gunk Shot", "Recover"]),
                "Stench",
            )],
            vec![sponge_with("Snorlax", &["Recover"])],
        ],
        script: repeat(4, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn shadow_tag_traps_and_run_away_escapes() {
    // Shadow Tag traps its foes (not a Ghost type, not another Shadow Tag); Run Away
    // (Champions) escapes any trap.
    check_legal(
        Scenario {
            name: "shadow tag",
            format: BSS,
            teams: [
                vec![
                    with_ability(sponge_with("Snorlax", &["Recover"]), "Run Away"),
                    sponge_with("Garchomp", &["Recover"]),
                ],
                vec![
                    with_ability(sponge_with("Gengar", &["Recover"]), "Shadow Tag"),
                    sponge_with("Slowbro", &["Recover"]),
                ],
            ],
            script: vec![
                [
                    singles(SlotAction::Switch { team_index: 1 }),
                    singles(mv(0, 0)),
                ],
                [
                    singles(SlotAction::Switch { team_index: 0 }),
                    singles(mv(0, 0)),
                ],
            ],
        },
        &[(0, Player::P1)],
    );
}

#[test]
fn piercing_drill_through_wide_guard() {
    // Piercing Drill's contact spread move breaks through Wide Guard on both foes (a quarter of
    // the damage each).
    check(Scenario {
        name: "piercing drill wide guard",
        format: VGC,
        teams: [
            vec![
                hitter("Tauros-Paldea-Blaze", "Piercing Drill", &["Brutal Swing"]),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![
                sponge_with("Pikachu", &["Wide Guard"]),
                sponge_with("Decidueye", &["Recover"]),
            ],
        ],
        script: vec![[doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))]],
    });
}

#[test]
fn shadow_tag_holders_tie_and_abilities_mid_move() {
    // Two equally fast Shadow Tag holders tie at each foe's TrapPokemon and MaybeTrapPokemon.
    check(Scenario {
        name: "shadow tag tie",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(sponge_with("Gengar", &["Recover"]), "Shadow Tag"),
                with_ability(sponge_with("Gengar", &["Recover"]), "Shadow Tag"),
            ]),
            twice(vec![
                sponge_with("Snorlax", &["Recover", "Shadow Ball"]),
                sponge_with("Slowbro", &["Recover", "Shadow Ball"]),
            ]),
        ],
        script: repeat_doubles(3, [mv(0, 0), mv(0, 0)], [mv(1, 1), mv(1, 2)]),
    });
    // A Wandering Spirit holder knocked out by the hit still swaps, and the Intimidate it gets
    // starts at 0 HP; a Mummy that replaces the attacker's ability mid-move leaves its Poison
    // Touch (gathered already) and its Sheer Force (decided at ModifyMove) in effect.
    check(Scenario {
        name: "wandering spirit knocked out",
        format: BSS,
        teams: [
            vec![
                with_ability(mon("Runerigus", &["Recover"]), "Wandering Spirit"),
                sponge("Snorlax"),
            ],
            vec![hitter("Weavile", "Intimidate", &["Night Slash"])],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
    check(Scenario {
        name: "mummy poison touch",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Runerigus", &["Recover"]),
                "Mummy",
            )],
            vec![with_ability(
                sponge_with("Weavile", &["Night Slash"]),
                "Poison Touch",
            )],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
    check(Scenario {
        name: "mummy sheer force",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Runerigus", &["Recover"]),
                "Mummy",
            )],
            vec![with_ability(
                sponge_with("Sableye", &["Ceaseless Edge"]),
                "Sheer Force",
            )],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
    // The AfterMoveSecondarySelf skip asks that the user still have Sheer Force: one that lost
    // it to Mummy or Wandering Spirit mid-move takes Life Orb's recoil and Shell Bell's heal.
    for (name, ability, item) in [
        ("mummy sheer force life orb", "Mummy", "Life Orb"),
        (
            "wandering spirit sheer force shell bell",
            "Wandering Spirit",
            "Shell Bell",
        ),
    ] {
        check(Scenario {
            name,
            format: BSS,
            teams: [
                vec![with_ability(
                    sponge_with("Runerigus", &["Recover"]),
                    ability,
                )],
                vec![holding(
                    with_ability(sponge_with("Sableye", &["Ceaseless Edge"]), "Sheer Force"),
                    item,
                )],
            ],
            script: repeat(2, mv(0, 0), mv(0, 0)),
        });
    }
    // Stench's flinch was added at ModifyMove: when Mummy or Wandering Spirit takes Stench
    // away after the first hit of a multi-hit move, the later hits still roll it (found by
    // engine-all's gen 9 sweeps).
    for ability in ["Mummy", "Wandering Spirit"] {
        check(Scenario {
            name: "stench lost mid-move",
            format: BSS,
            teams: [
                vec![with_ability(sponge_with("Snorlax", &["Recover"]), ability)],
                vec![with_ability(
                    sponge_with("Weavile", &["Double Hit"]),
                    "Stench",
                )],
            ],
            script: repeat(2, mv(0, 0), mv(0, 0)),
        });
    }
}

#[test]
fn more_fixes_from_a_sweep() {
    // Disable bounced back by Magic Bounce: the bouncer is the active Pokémon then, so the
    // original user, Disabled, gets the full 5 turns.
    check(Scenario {
        name: "magic bounce disable",
        format: BSS,
        teams: [
            vec![sponge_with("Alakazam", &["Disable", "Recover"])],
            vec![with_ability(
                sponge_with("Espeon", &["Recover"]),
                "Magic Bounce",
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    // Innards Out's damage does nothing to a Future Sight user that has left the field.
    check(Scenario {
        name: "innards out future sight",
        format: BSS,
        teams: [
            vec![with_ability(mon("Pikachu", &["Recover"]), "Innards Out")],
            vec![
                hitter("Alakazam", "No Ability", &["Future Sight"]),
                sponge("Snorlax"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(mv(0, 0)),
                singles(SlotAction::Switch { team_index: 1 }),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    // A Normal Gem used up by an Unburden holder: AfterUseItem's `unburden` comes before
    // `gem`. Pickpocket answers a physical Shell Side Arm (it makes contact then).
    check(Scenario {
        name: "gem unburden",
        format: BSS,
        teams: [
            vec![holding(
                hitter("Slurpuff", "Unburden", &["Hyper Voice"]),
                "Normal Gem",
            )],
            vec![mon("Pikachu", &["Recover"])],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
    check(Scenario {
        name: "pickpocket shell side arm",
        format: BSS,
        teams: [
            vec![holding(
                hitter("Slowbro-Galar", "No Ability", &["Shell Side Arm"]),
                "Leftovers",
            )],
            vec![with_ability(
                sponge_with("Weavile", &["Recover"]),
                "Pickpocket",
            )],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
}

#[test]
fn emergency_exit_switches_out_below_half() {
    // Emergency Exit (Champions) flags its holder to switch out when a move takes it from above
    // half its HP to half or less (not under Sheer Force), and likewise for residual damage and
    // for hazards as it switches in.
    check(Scenario {
        name: "emergency exit hit",
        format: BSS,
        teams: [
            vec![
                with_ability(mon("Golisopod", &["Swords Dance"]), "Emergency Exit"),
                sponge_with("Snorlax", &["Recover"]),
            ],
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Dragon Claw", "Stealth Rock"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 0 }),
                singles(mv(0, 0)),
            ],
        ],
    });
    check(Scenario {
        name: "emergency exit sheer force",
        format: BSS,
        teams: [
            vec![
                with_ability(mon("Golisopod", &["Swords Dance"]), "Emergency Exit"),
                sponge("Snorlax"),
            ],
            vec![hitter("Kingambit", "Sheer Force", &["Iron Head"])],
        ],
        script: repeat(3, mv(0, 0), mv(0, 0)),
    });
    check(Scenario {
        name: "emergency exit residual",
        format: BSS,
        teams: [
            vec![
                with_ability(mon("Golisopod", &["Swords Dance"]), "Emergency Exit"),
                sponge("Snorlax"),
            ],
            vec![sponge_with("Toxapex", &["Toxic", "Recover"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn emergency_exit_from_recoil_keeps_the_targets_eject_button() {
    // An attacker's Emergency Exit set off by its own recoil flags it with switchFlag `true`
    // before the target's Eject Button runs (AfterMoveSecondary), and the button then stays:
    // it does nothing while any active Pokémon is flagged so (gen9championsbssregmc Max 450,
    // battle 41: Avalugg's Flare Blitz into Alcremie). Night Shade first takes Golisopod near
    // half.
    check(Scenario {
        name: "emergency exit recoil eject button",
        format: BSS,
        teams: [
            vec![
                with_ability(mon("Golisopod", &["Wave Crash"]), "Emergency Exit"),
                sponge("Snorlax"),
            ],
            vec![
                holding(sponge_with("Gengar", &["Night Shade"]), "Eject Button"),
                sponge("Snorlax"),
            ],
        ],
        script: repeat(2, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn emergency_exit_after_belly_drum_and_future_sight() {
    // The hit loop checks a single target whatever the move: Belly Drum's own HP cost counts
    // against the HP of the last hit this turn (hurtThisTurn). Future Sight's delayed hit runs
    // the same check.
    check(Scenario {
        name: "emergency exit belly drum",
        format: BSS,
        teams: [
            vec![
                with_ability(sponge_with("Golisopod", &["Belly Drum"]), "Emergency Exit"),
                sponge("Snorlax"),
            ],
            vec![mon("Weavile", &["Ice Shard"])],
        ],
        script: vec![[singles(mv(0, 0)), singles(mv(0, 0))]],
    });
    check(Scenario {
        name: "emergency exit future sight",
        format: BSS,
        teams: [
            vec![
                with_ability(mon("Golisopod", &["Swords Dance"]), "Emergency Exit"),
                sponge("Snorlax"),
            ],
            vec![hitter(
                "Alakazam",
                "No Ability",
                &["Future Sight", "Recover"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn regenerator_and_natural_cure_act_on_switching_out() {
    // SwitchOut: Regenerator (Champions: Pokemon.heal, past Heal Block) heals a third of max HP;
    // Natural Cure cures the status. Neither works under Gastro Acid.
    check(Scenario {
        name: "regenerator natural cure",
        format: BSS,
        teams: [
            vec![
                with_ability(sponge("Slowbro"), "Regenerator"),
                with_ability(sponge("Starmie"), "Natural Cure"),
            ],
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Psychic Noise", "Toxic", "Gastro Acid", "Earthquake"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [
                singles(SlotAction::Switch { team_index: 0 }),
                singles(mv(2, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [
                singles(SlotAction::Switch { team_index: 0 }),
                singles(mv(2, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(3, 0))],
        ],
    });
}

#[test]
fn shed_skin_hydration_and_healer_cure_at_the_end_of_the_turn() {
    // Residual (order 5, sub-order 3): Shed Skin cures its holder 33 times in 100, Hydration in
    // rain, Healer (Champions) each statused ally 1 time in 2.
    check(Scenario {
        name: "shed skin healer",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge("Scrafty"), "Shed Skin"),
                with_ability(sponge("Audino"), "Healer"),
            ],
            vec![
                sponge_with("Toxapex", &["Toxic", "Will-O-Wisp"]),
                sponge_with("Jolteon", &["Thunder Wave", "Toxic"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 1), mv(1, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(1, 1))],
        ],
    });
    check(Scenario {
        name: "hydration",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge("Vaporeon"), "Hydration"),
                sponge_with("Pelipper", &["Rain Dance", "Haze"]),
            ],
            vec![
                sponge_with("Toxapex", &["Toxic", "Will-O-Wisp"]),
                sponge_with("Jolteon", &["Thunder Wave", "Toxic"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 2), mv(0, 1))],
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 1), mv(1, 2))],
        ],
    });
}

#[test]
fn rain_dish_and_ice_body_heal_in_their_weather() {
    // The weather's eachEvent('Weather'): Rain Dish heals 1/16 of max HP in rain, Ice Body in
    // snow.
    check(Scenario {
        name: "rain dish ice body",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Pelipper", &["Rain Dance", "Snowscape", "Surf"]),
                "Rain Dish",
            )],
            vec![with_ability(
                sponge_with("Glalie", &["Ice Shard", "Snowscape", "Rain Dance"]),
                "Ice Body",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(2, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn poison_heal_turns_poison_into_healing() {
    // Poison Heal's onDamage (priority 1): poison heals 1/8 of max HP instead, through TryHeal
    // (Heal Block stops the heal, but the damage is still stopped); under Gastro Acid it hurts.
    check(Scenario {
        name: "poison heal",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Gliscor", &["Haze", "Earthquake"]),
                "Poison Heal",
            )],
            vec![sponge_with(
                "Toxapex",
                &["Toxic", "Psychic Noise", "Gastro Acid", "Surf"],
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn liquid_ooze_hurts_whoever_drains_its_holder() {
    // Liquid Ooze's onSourceTryHeal: a draining move (also through a Substitute), Leech Seed
    // and Strength Sap hurt the healer by the heal instead (Big Root's modifier is applied only
    // when TryHeal ends, so not to this). Under Heal Block (Leech Seed's heal still runs
    // TryHeal) the faster holder's handler runs first; under Gastro Acid it does nothing.
    check(Scenario {
        name: "liquid ooze",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with(
                    "Swalot",
                    &["Haze", "Substitute", "Psychic Noise", "Recover"],
                ),
                "Liquid Ooze",
            )],
            vec![holding(
                sponge_with(
                    "Venusaur",
                    &["Leech Seed", "Giga Drain", "Strength Sap", "Gastro Acid"],
                ),
                "Big Root",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(3, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "liquid ooze gastro acid",
        format: BSS,
        teams: [
            vec![with_ability(sponge("Swalot"), "Liquid Ooze")],
            vec![holding(
                hitter("Venusaur", "No Ability", &["Gastro Acid", "Giga Drain"]),
                "Big Root",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn early_bird_wakes_twice_as_fast() {
    // slp's onBeforeMove counts down twice for an Early Bird Pokémon.
    check(Scenario {
        name: "early bird",
        format: BSS,
        teams: [
            vec![with_ability(
                hitter("Kangaskhan", "Early Bird", &["Earthquake"]),
                "Early Bird",
            )],
            vec![sponge_with("Venusaur", &["Sleep Powder", "Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn klutz_silences_its_holders_item() {
    // ignoringItem: a Klutz holder's Choice Scarf neither speeds it up (Jolteon paralyses it
    // first, doubling Facade) nor locks its move, and its Sitrus Berry stays uneaten; it cannot
    // Fling, and a berry it Bug Bites does nothing. Gastro Acid brings the item back (Fling
    // throws it).
    check(Scenario {
        name: "klutz scarf",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(
                    sponge_with("Lopunny", &["Facade", "Bug Bite", "Fling", "Haze"]),
                    "Klutz",
                ),
                "Choice Scarf",
            )],
            vec![holding(
                sponge_with(
                    "Jolteon",
                    &["Thunder Wave", "Thunderbolt", "Gastro Acid", "Haze"],
                ),
                "Sitrus Berry",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(3, 0))],
            [singles(mv(2, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(3, 0))],
            [singles(mv(1, 0)), singles(mv(3, 0))],
        ],
    });
    check(Scenario {
        name: "klutz berry",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Golurk", &["Fling", "Haze"]), "Klutz"),
                "Sitrus Berry",
            )],
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Earthquake", "Gastro Acid"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn curious_medicine_clears_its_allys_stat_stages() {
    // Curious Medicine's Start: the adjacent ally's stat stages are cleared, the foes' are not.
    check(Scenario {
        name: "curious medicine",
        format: VGC,
        teams: [
            vec![
                sponge_with("Garchomp", &["Swords Dance"]),
                sponge_with("Snorlax", &["Haze", "Curse"]),
                with_ability(sponge_with("Slowking-Galar", &["Haze"]), "Curious Medicine"),
            ],
            vec![
                sponge_with("Garchomp", &["Swords Dance"]),
                sponge_with("Snorlax", &["Curse"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [
                doubles(mv(0, 0), SlotAction::Switch { team_index: 2 }),
                doubles(mv(0, 0), mv(0, 0)),
            ],
        ],
    });
}

#[test]
fn harvest_regrows_a_used_berry() {
    // Harvest's residual (order 28): in sun, or else 1 time in 2, a holder with no item gets
    // back the berry it last used, which is then no longer its `lastItem` (once knocked off,
    // it does not grow back).
    check(Scenario {
        name: "harvest",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Arboliva", &["Haze", "Sunny Day"]), "Harvest"),
                "Sitrus Berry",
            )],
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Dragon Claw", "Knock Off", "Haze"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
        ],
    });
}

#[test]
fn cheek_pouch_and_ripen_add_to_eaten_berries() {
    // EatItem: Cheek Pouch heals a third of max HP more (also for a berry taken with Bug Bite).
    // Ripen doubles a berry's healing, and after a damage-halving berry halves the damage again
    // (its own onSourceModifyDamage, priority -1).
    check(Scenario {
        name: "cheek pouch",
        format: BSS,
        teams: [
            vec![holding(
                with_ability(sponge_with("Dedenne", &["Haze", "Bug Bite"]), "Cheek Pouch"),
                "Sitrus Berry",
            )],
            vec![holding(
                hitter("Garchomp", "No Ability", &["Body Slam", "Haze"]),
                "Oran Berry",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
    check(Scenario {
        name: "ripen",
        format: BSS,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Appletun", &["Haze"]), "Ripen"),
                    "Yache Berry",
                ),
                holding(
                    with_ability(sponge_with("Flapple", &["Haze"]), "Ripen"),
                    "Sitrus Berry",
                ),
            ],
            vec![hitter(
                "Glaceon",
                "No Ability",
                &["Ice Beam", "Dragon Claw"],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn cud_chew_eats_its_berry_again() {
    // Cud Chew's onEatItem keeps the berry and its residual eats it again at the end of the
    // next turn, or of this turn if eaten once the actions were over (bad poison at the end of
    // the turn). A berry flung by the holder counts; one taken with Bug Bite does not.
    check(Scenario {
        name: "cud chew",
        format: BSS,
        teams: [
            vec![
                holding(
                    with_ability(
                        sponge_with("Farigiraf", &["Haze", "Bug Bite", "Fling"]),
                        "Cud Chew",
                    ),
                    "Sitrus Berry",
                ),
                holding(
                    with_ability(sponge_with("Tauros-Paldea-Aqua", &["Haze"]), "Cud Chew"),
                    "Sitrus Berry",
                ),
            ],
            vec![holding(
                hitter("Garchomp", "No Ability", &["Earthquake", "Toxic", "Haze"]),
                "Sitrus Berry",
            )],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(2, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
        ],
    });
}

#[test]
fn pickup_takes_an_item_used_this_turn() {
    // Pickup's residual (order 28): a holder with no item takes the `lastItem` of an adjacent
    // Pokémon that used its item this turn (`usedItemThisTurn`, not one used on an earlier turn).
    check(Scenario {
        name: "pickup",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Diggersby", &["Haze", "Body Slam"]), "Pickup"),
                    "Oran Berry",
                ),
                holding(
                    sponge_with("Snorlax", &["Haze", "Body Slam", "Charm"]),
                    "Sitrus Berry",
                ),
            ],
            vec![
                holding(
                    hitter("Garchomp", "No Ability", &["Dragon Claw", "Haze"]),
                    "White Herb",
                ),
                holding(
                    hitter("Hydreigon", "No Ability", &["Dragon Pulse", "Haze"]),
                    "Sitrus Berry",
                ),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(1, 2)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 0), mv(1, 2)), doubles(mv(0, 2), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(0, 0), mv(2, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn symbiosis_passes_its_item_to_an_ally_that_used_one() {
    // Symbiosis's onAllyAfterUseItem: an ally that uses up its item (a berry, a Normal Gem, a
    // popped Air Balloon) gets the holder's item, unless it is switching out (Eject Button).
    check(Scenario {
        name: "symbiosis",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Florges", &["Haze"]), "Symbiosis"),
                    "Sitrus Berry",
                ),
                holding(
                    hitter("Snorlax", "No Ability", &["Body Slam", "Haze"]),
                    "Normal Gem",
                ),
                holding(sponge_with("Garchomp", &["Haze"]), "Air Balloon"),
            ],
            vec![
                hitter("Garchomp", "No Ability", &["Dragon Claw", "Haze"]),
                hitter("Hydreigon", "No Ability", &["Dragon Pulse", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 1)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 2), mv(0, 2))],
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 2), mv(0, 2))],
        ],
    });
    check(Scenario {
        name: "symbiosis air balloon eject button",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(sponge_with("Florges", &["Haze"]), "Symbiosis"),
                    "Sitrus Berry",
                ),
                holding(sponge_with("Snorlax", &["Haze"]), "Eject Button"),
                holding(sponge_with("Garchomp", &["Haze"]), "Air Balloon"),
            ],
            vec![
                hitter("Garchomp", "No Ability", &["Dragon Claw", "Haze"]),
                hitter("Hydreigon", "No Ability", &["Dragon Pulse", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(1, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(1, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn receiver_takes_a_fainted_allys_ability() {
    // Receiver's onAllyFaint: the holder takes the fainted ally's ability, which Starts
    // (Intimidate lowers the foes' Attack).
    check(Scenario {
        name: "receiver",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge_with("Passimian", &["Bulk Up"]), "Receiver"),
                with_ability(mon("Gyarados", &["Bulk Up"]), "Intimidate"),
                sponge_with("Snorlax", &["Haze"]),
            ],
            vec![
                hitter("Garchomp", "No Ability", &["Thunderbolt", "Swords Dance"]),
                hitter("Raichu", "No Ability", &["Thunderbolt", "Swords Dance"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 2), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn uproar_stops_sleep_only_from_a_holder_with_hp() {
    // Uproar's onAnySetStatus is gathered from `allies()` and `foes()`, which leave out a
    // Pokémon at 0 HP: Effect Spore can put the attacker to sleep as its hit knocks out the
    // Uproar user.
    check(Scenario {
        name: "uproar fainting",
        format: BSS,
        teams: [
            vec![
                hitter("Machamp", "No Ability", &["Close Combat", "Haze"]),
                sponge("Snorlax"),
            ],
            vec![
                hitter("Raichu", "Effect Spore", &["Uproar"]),
                sponge("Snorlax"),
            ],
        ],
        script: repeat(3, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn disable_fails_before_try_add_volatile_on_a_target_that_has_not_moved() {
    // Disable's onTryHit fails on a target with no last move, so TryAddVolatile (two equally
    // fast Aroma Veil holders' handlers, a tie) never runs and draws nothing.
    check(Scenario {
        name: "disable no last move",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge_with("Vivillon", &["Haze", "Psychic"]), "Aroma Veil"),
                with_ability(sponge_with("Vivillon", &["Haze", "Psychic"]), "Aroma Veil"),
            ],
            vec![
                sponge_with("Raichu", &["Disable", "Thunderbolt"]),
                sponge_with("Garchomp", &["Dragon Claw"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(1, 1), mv(0, 2))],
            [doubles(mv(1, 1), mv(1, 2)), doubles(mv(1, 2), mv(0, 1))],
        ],
    });
}

#[test]
fn dragon_darts_at_two_targets_checks_only_the_last_for_emergency_exit() {
    // A smartTarget move at two targets records only its last hit's damage (at that target's
    // index), so the first target's Emergency Exit is never checked.
    check(Scenario {
        name: "emergency exit dragon darts",
        format: VGC,
        teams: [
            vec![
                with_ability(sponge_with("Golisopod", &["Haze"]), "Emergency Exit"),
                sponge_with("Snorlax", &["Haze"]),
                sponge("Clefable"),
            ],
            vec![
                hitter("Dragapult", "No Ability", &["Dragon Darts"]),
                hitter("Garchomp", "No Ability", &["Dragon Claw", "Haze"]),
            ],
        ],
        script: repeat_doubles(5, [mv(0, 0), mv(0, 0)], [mv(0, 1), mv(1, 0)]),
    });
}

#[test]
fn a_terrain_set_during_the_residual_keeps_its_full_duration() {
    // Seed Sower sets Grassy Terrain as Future Sight hits at the end of the turn, replacing
    // Electric Terrain: the terrain residual handler gathered for Electric Terrain counts down
    // only that terrain's old state, so the new one keeps all 5 turns.
    check(Scenario {
        name: "terrain replaced in residual",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Arboliva", &["Haze"]),
                "Seed Sower",
            )],
            vec![with_ability(
                sponge_with("Pangoro", &["Future Sight", "Haze"]),
                "Electric Surge",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn an_instructed_endure_counts_as_doing_something_even_with_endure_up() {
    // A Protect-family move's onHit (adding `stall`) returns nothing, which counts as success:
    // Endure used again through Instruct, with its volatile already up, still hits (the hit
    // loop's Updates run, which draw for the tied Pokémon).
    check(Scenario {
        name: "instructed endure",
        format: VGC,
        teams: [
            vec![
                sponge_with("Slurpuff", &["Instruct", "Haze"]),
                sponge_with("Slurpuff", &["Draining Kiss", "Haze"]),
            ],
            vec![
                sponge_with("Umbreon", &["Endure", "Foul Play"]),
                sponge_with("Umbreon", &["Foul Play", "Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 3), mv(0, 1)), doubles(mv(0, 0), mv(0, 1))],
            [doubles(mv(0, 3), mv(0, 2)), doubles(mv(0, 0), mv(0, 2))],
            [doubles(mv(1, 0), mv(0, 1)), doubles(mv(1, 1), mv(0, 2))],
        ],
    });
}

#[test]
fn dragon_darts_into_a_substitute_beside_an_unaware_target_ignores_the_users_stages() {
    // The accuracy step leaves the last target (Unaware) as `activeTarget`, and the first
    // dart's damage to the other target's Substitute (TryPrimaryHit, before getSpreadDamage)
    // is worked out with it: the user's lowered Attack is ignored.
    check(Scenario {
        name: "dragon darts substitute unaware",
        format: VGC,
        teams: [
            vec![
                hitter("Dragapult", "No Ability", &["Dragon Darts", "Rain Dance"]),
                sponge_with("Snorlax", &["Protect", "Haze"]),
            ],
            vec![
                sponge_with("Vivillon", &["Substitute", "Haze"]),
                with_ability(sponge_with("Reuniclus", &["Charm", "Recover"]), "Unaware"),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 1))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn forecast_changes_castforms_forme_with_the_weather() {
    // Forecast's onWeatherChange (and its Start, SwitchIn priority -2): Castform takes the forme
    // of the weather in effect (Sunny, Rainy, Snowy), and its base forme without one, also while
    // Cloud Nine holds the weather off (its Start and End run WeatherChange; once it ends, the
    // weather counts again).
    check(Scenario {
        name: "forecast",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with(
                    "Castform",
                    &["Sunny Day", "Rain Dance", "Snowscape", "Weather Ball"],
                ),
                "Forecast",
            )],
            vec![
                sponge_with("Snorlax", &["Haze", "Body Slam"]),
                with_ability(sponge_with("Altaria", &["Haze"]), "Cloud Nine"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(3, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [
                singles(mv(3, 0)),
                singles(SlotAction::Switch { team_index: 1 }),
            ],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [
                singles(mv(3, 0)),
                singles(SlotAction::Switch { team_index: 0 }),
            ],
            [singles(mv(3, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn mimicry_takes_the_terrains_type() {
    // Mimicry's onTerrainChange (and its Start, SwitchIn priority -1): the holder's type becomes
    // the terrain's (Electric, Grass, Fairy, Psychic); when the terrain ends (Steel Roller), its
    // base species' types come back (Dragon Claw: neutral on Electric, resisted by Steel, Fairy
    // is immune).
    check(Scenario {
        name: "mimicry",
        format: BSS,
        teams: [
            vec![
                with_ability(
                    sponge_with("Stunfisk-Galar", &["Haze", "Electroweb"]),
                    "Mimicry",
                ),
                sponge_with("Snorlax", &["Haze"]),
            ],
            vec![sponge_with(
                "Garchomp",
                &[
                    "Electric Terrain",
                    "Dragon Claw",
                    "Steel Roller",
                    "Misty Terrain",
                ],
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(3, 0)),
            ],
            [
                singles(SlotAction::Switch { team_index: 0 }),
                singles(mv(2, 0)),
            ],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn protean_and_libero_change_type_once_per_switch_in() {
    // Protean's and Libero's onPrepareHit: the user's type becomes its move's, once per
    // switch-in (a Status move counts too, also one on a side, Spikes; none if it already is
    // that type alone).
    check(Scenario {
        name: "protean",
        format: BSS,
        teams: [
            vec![
                with_ability(
                    hitter(
                        "Greninja",
                        "Protean",
                        &["Dark Pulse", "Ice Beam", "Swords Dance", "Surf"],
                    ),
                    "Protean",
                ),
                with_ability(
                    hitter("Cinderace", "Libero", &["Pyro Ball", "U-turn", "Spikes"]),
                    "Libero",
                ),
            ],
            vec![sponge_with("Snorlax", &["Body Slam", "Haze"])],
        ],
        script: vec![
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(1, 0)),
            ],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(3, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn stance_change_swaps_aegislash_between_blade_and_shield() {
    // Stance Change's onModifyMove (priority 1): an attack turns Aegislash into its Blade forme
    // (its stored stats and cached speed with it), King's Shield back into its Shield forme.
    // It cannot be suppressed (Gastro Acid fails on it).
    check(Scenario {
        name: "stance change",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Aegislash", &["Shadow Sneak", "King's Shield", "Iron Head"]),
                "Stance Change",
            )],
            vec![hitter(
                "Garchomp",
                "No Ability",
                &["Earthquake", "Gastro Acid", "Haze"],
            )],
        ],
        script: vec![
            [singles(mv(2, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
        ],
    });
}

#[test]
fn zero_to_hero_makes_palafin_a_hero_for_good() {
    // Zero to Hero's onSwitchOut: Palafin becomes Palafin-Hero for the rest of the battle (a
    // permanent forme change: Hero's stats from the next switch-in).
    check(Scenario {
        name: "zero to hero",
        format: BSS,
        teams: [
            vec![
                with_ability(
                    hitter("Palafin", "Zero to Hero", &["Wave Crash", "Jet Punch"]),
                    "Zero to Hero",
                ),
                sponge_with("Snorlax", &["Haze"]),
            ],
            vec![sponge_with("Garchomp", &["Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(0, 0)),
            ],
            [
                singles(SlotAction::Switch { team_index: 0 }),
                singles(mv(0, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn hunger_switch_flips_morpekos_forme_every_turn() {
    // Hunger Switch's residual (order 29): Morpeko switches between its Full Belly and Hangry
    // formes, which turns Aura Wheel Electric (Garchomp is immune) or Dark.
    check(Scenario {
        name: "hunger switch",
        format: BSS,
        teams: [
            vec![with_ability(
                hitter("Morpeko", "Hunger Switch", &["Aura Wheel"]),
                "Hunger Switch",
            )],
            vec![sponge_with("Garchomp", &["Haze"])],
        ],
        script: repeat(5, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn plus_and_minus_power_up_beside_each_other() {
    // Plus's and Minus's onModifySpA: 1.5 with an ally that has Plus or Minus; Magnetic Flux
    // raises the Defense and Special Defense of every Pokémon on the user's side with one.
    check(Scenario {
        name: "plus minus",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    hitter("Ampharos", "Plus", &["Thunderbolt", "Magnetic Flux"]),
                    "Plus",
                ),
                with_ability(
                    hitter("Manectric", "Minus", &["Thunderbolt", "Protect"]),
                    "Minus",
                ),
                sponge_with("Snorlax", &["Haze"]),
            ],
            vec![
                sponge_with("Snorlax", &["Swords Dance"]),
                sponge_with("Snorlax", &["Swords Dance"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [
                doubles(mv(0, 2), SlotAction::Switch { team_index: 2 }),
                doubles(mv(0, 0), mv(0, 0)),
            ],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn forecast_and_stance_change_at_switch_in_and_the_cached_speed() {
    // Forecast's Start: a Castform switching in under the sun takes its Sunny forme. A forme
    // change resets the cached speed to the new forme's stored Speed (setSpecies): an Aegislash
    // at +1 Speed returning to its Shield forme ties its unboosted mirror again in the
    // following Updates (a shuffle draw).
    check(Scenario {
        name: "forecast switch in",
        format: BSS,
        teams: [
            vec![
                sponge_with("Snorlax", &["Haze"]),
                with_ability(sponge_with("Castform", &["Weather Ball"]), "Forecast"),
            ],
            vec![with_ability(sponge_with("Torkoal", &["Haze"]), "Drought")],
        ],
        script: vec![
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(0, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "stance change cached speed",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with("Aegislash", &["Flame Charge", "King's Shield"]),
                    "Stance Change",
                ),
                sponge_with("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Aegislash", &["Iron Head", "Swords Dance"]),
                sponge_with("Snorlax", &["Body Slam"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(1, 0), mv(0, 2))],
            [doubles(mv(1, 0), mv(0, 1)), doubles(mv(0, 2), mv(0, 1))],
            [doubles(mv(0, 2), mv(0, 2)), doubles(mv(0, 2), mv(0, 1))],
            [doubles(mv(1, 0), mv(0, 1)), doubles(mv(0, 2), mv(0, 1))],
        ],
    });
}

#[test]
fn mold_breaker_leaves_liquid_ooze_receiver_symbiosis_and_mimicry_alone() {
    // None of these is `breakable`, so they still act during a Mold Breaker's moves: Liquid
    // Ooze hurts its Drain Punch (also once Receiver has taken it from a fainted ally), and
    // Symbiosis passes an item to the ally whose Air Balloon it popped, and Mimicry changes
    // type as its Steel Roller ends the terrain.
    check(Scenario {
        name: "mold breaker liquid ooze receiver",
        format: VGC,
        teams: [
            vec![
                hitter("Excadrill", "Mold Breaker", &["Drain Punch", "Iron Head"]),
                hitter("Garchomp", "No Ability", &["Dragon Claw", "Haze"]),
            ],
            vec![
                with_ability(mon("Swalot", &["Haze"]), "Liquid Ooze"),
                with_ability(sponge_with("Passimian", &["Haze"]), "Receiver"),
                sponge_with("Snorlax", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "mold breaker symbiosis mimicry",
        format: VGC,
        teams: [
            vec![
                hitter("Excadrill", "Mold Breaker", &["Iron Head", "Steel Roller"]),
                sponge_with("Pelipper", &["Electric Terrain", "Haze"]),
            ],
            vec![
                holding(
                    with_ability(sponge_with("Stunfisk-Galar", &["Haze"]), "Mimicry"),
                    "Air Balloon",
                ),
                holding(
                    with_ability(sponge_with("Florges", &["Haze"]), "Symbiosis"),
                    "Sitrus Berry",
                ),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn fixes_from_another_sweep() {
    // Protean's PrepareHit also runs on a charging turn (twoturnmove's onStart), but not for
    // Aurora Veil without snow (its onTry fails first). Flamethrower shows the type: resisted by
    // Water, super effective on Grass and Ice.
    check(Scenario {
        name: "protean charge and aurora veil",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Greninja", &["Aurora Veil", "Solar Beam", "Haze"]),
                "Protean",
            )],
            vec![hitter("Charizard", "No Ability", &["Flamethrower"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    // Champions' Curse checks the user's type at TryHit and Hit: a Libero user it has just made
    // a Ghost type pays half its HP and curses a foe.
    check(Scenario {
        name: "libero curse",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Volcarona", &["Curse", "Haze"]),
                "Libero",
            )],
            vec![sponge_with("Snorlax", &["Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    // A Future Sight lands with its user's current stats even after it left: Palafin-Hero's.
    check(Scenario {
        name: "future sight palafin hero",
        format: BSS,
        teams: [
            vec![
                with_ability(
                    sponge_with("Palafin", &["Future Sight", "Haze"]),
                    "Zero to Hero",
                ),
                sponge_with("Snorlax", &["Haze"]),
            ],
            vec![sponge_with("Snorlax", &["Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(0, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
    // Psychic Terrain's power boost skips a semi-invulnerable user: a Future Sight landing while
    // its user is in the air for Fly.
    check(Scenario {
        name: "future sight psychic terrain fly",
        format: BSS,
        teams: [
            vec![sponge_with(
                "Torterra",
                &["Psychic Terrain", "Future Sight", "Fly", "Haze"],
            )],
            vec![sponge_with("Snorlax", &["Haze"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(3, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn an_emergency_exit_replacement_skips_a_queued_switch_in() {
    // Golisopod switches in onto Stealth Rock and three layers of Spikes and Emergency Exit takes
    // it out again. Its replacement cannot be Corviknight, the Pokémon the slower Snorlax's queued
    // switch brings in (possibleSwitches leaves out queued switch-ins since Showdown 437926906;
    // before, Corviknight came in and Snorlax's switch failed as "already in"), so Jolteon comes
    // in and Snorlax's switch goes ahead.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "emergency exit skips a queued switch-in",
        format: VGC,
        teams: [
            vec![
                mon("Corviknight", &["Protect"]),
                mon("Jolteon", &["Protect"]),
                mon("Snorlax", &["Protect"]),
                PokemonSet {
                    // 152 HP: Stealth Rock and the Spikes take exactly half.
                    stat_points: Stats::from_array([2, 0, 0, 0, 0, 0]),
                    ..with_ability(mon("Golisopod", &["Protect"]), "Emergency Exit")
                },
            ],
            vec![
                mon("Skarmory", &["Stealth Rock", "Spikes"]),
                mon("Forretress", &["Spikes"]),
            ],
        ],
        script: vec![
            [doubles(sw(2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(sw(0), sw(3)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn sparkling_aria_cures_only_where_its_volatile_landed() {
    // Sparkling Aria's onAfterMove cures a burn on a target its `sparklingaria` secondary
    // reached: not past Shield Dust when it hits one target, but past it when it hits two.
    check(Scenario {
        name: "sparkling aria shield dust",
        format: BSS,
        teams: [
            vec![sponge_with("Primarina", &["Will-O-Wisp", "Sparkling Aria"])],
            vec![
                with_ability(sponge_with("Vivillon", &["Haze"]), "Shield Dust"),
                sponge("Snorlax"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "sparkling aria shield dust doubles",
        format: VGC,
        teams: [
            vec![
                sponge_with("Primarina", &["Will-O-Wisp", "Sparkling Aria"]),
                sponge_with("Snorlax", &["Will-O-Wisp", "Protect"]),
            ],
            vec![
                with_ability(sponge_with("Vivillon", &["Haze"]), "Shield Dust"),
                with_ability(sponge_with("Vivillon", &["Haze"]), "Shield Dust"),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn a_guard_that_fails_runs_no_prepare_hit() {
    // Quick Guard's and Wide Guard's onTry (nothing else will act) comes before PrepareHit: a
    // last-moving Protean user's failed guard leaves its type alone, so its next move still
    // changes it.
    check(Scenario {
        name: "failed quick guard protean",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Greninja", &["Quick Guard", "Wide Guard", "Surf"]),
                "Protean",
            )],
            vec![sponge_with("Weavile", &["Protect", "Knock Off"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn a_later_hit_on_a_type_turned_immune_ends_the_move() {
    // getDamage checks the type's immunity on every hit: a soaked Mimikyu (Water) whose
    // Disguise busts on the first hit is Ghost again, so the second hit of a Normal move (Double
    // Hit; Parental Bond's Body Slam) fails and the move ends.
    for moves in [["Soak", "Double Hit"], ["Soak", "Body Slam"]] {
        check(Scenario {
            name: "later hit immune",
            format: BSS,
            teams: [
                vec![with_ability(mon("Kangaskhan", &moves), "Parental Bond")],
                vec![with_ability(mon("Mimikyu", &["Swords Dance"]), "Disguise")],
            ],
            script: singles_turns(&[(0, 0), (1, 0), (1, 0)]),
        });
    }
}

#[test]
fn a_later_hit_keeps_scrappy_after_mummy_takes_it() {
    // Scrappy's onModifyMove gave the move `ignoreImmunity`: Mummy taking the ability on the
    // first hit leaves the second hit on the Ghost type.
    check(Scenario {
        name: "later hit scrappy mummy",
        format: BSS,
        teams: [
            vec![with_ability(mon("Kangaskhan", &["Double Hit"]), "Scrappy")],
            vec![with_ability(mon("Cofagrigus", &["Trick Room"]), "Mummy")],
        ],
        script: singles_turns(&[(0, 0)]),
    });
}

#[test]
fn fling_runs_try_add_volatile_for_its_own_volatile() {
    // Fling's onPrepareHit adds `fling` to its user through addVolatile, whose TryAddVolatile
    // sorts the user's Inner Focus with its equally fast ally's Sweet Veil: a shuffle, though
    // neither stops it (gen9championsdoublescustomgame seeded 45900, battle 89: Insomnia and
    // Flower Veil).
    check(Scenario {
        name: "fling try add volatile",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    with_ability(mon("Snorlax", &["Fling", "Iron Defense"]), "Inner Focus"),
                    "Leftovers",
                ),
                with_ability(mon("Snorlax", &["Iron Defense"]), "Sweet Veil"),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn choice_scarf_and_normal_gem_run_try_add_volatile() {
    // A Choice item's onModifyMove adds `choicelock` and a Gem's onSourceTryPrimaryHit `gem`,
    // both through addVolatile: TryAddVolatile sorts the user's Inner Focus with its equally
    // fast ally's Sweet Veil, a shuffle each time (found beside Fling's).
    for (name, item, moves) in [
        (
            "choicelock try add volatile",
            "Choice Scarf",
            ["Body Slam", "Iron Defense"],
        ),
        (
            "gem try add volatile",
            "Normal Gem",
            ["Body Slam", "Iron Defense"],
        ),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                twice(vec![
                    holding(with_ability(mon("Snorlax", &moves), "Inner Focus"), item),
                    // (The ally holds the same item, to be as fast as a Choice Scarf user.)
                    holding(
                        with_ability(mon("Snorlax", &["Iron Defense"]), "Sweet Veil"),
                        item,
                    ),
                ]),
                twice(vec![
                    mon("Snorlax", &["Iron Defense"]),
                    mon("Snorlax", &["Iron Defense"]),
                ]),
            ],
            script: vec![
                [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
                [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            ],
        });
    }
}

#[test]
fn rage_powder_runs_the_powder_immunity_event() {
    // Rage Powder's onFoeRedirectTarget runs the user's runStatusImmunity('powder'): its Immunity
    // event sorts Dig's and Magnet Rise's onImmunity on a digging Pokémon, a shuffle at each
    // redirect (gen7doublescustomgame seeded 36900, battle 106).
    check(Scenario {
        name: "rage powder immunity event",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Magnet Rise", "Dig"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Rage Powder"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn psych_up_runs_add_volatile_events_for_copied_crit_volatiles() {
    // Psych Up's onHit adds each critical-hit volatile it copies with addVolatile:
    // TryAddVolatile ties the user's Inner Focus with its equally fast Sweet Veil ally (found
    // by engine-all).
    check(Scenario {
        name: "psych up copies focus energy",
        format: VGC,
        teams: [
            twice(vec![
                with_ability(mon("Snorlax", &["Psych Up", "Body Slam"]), "Inner Focus"),
                with_ability(
                    mon("Snorlax", &["Focus Energy", "Iron Defense"]),
                    "Sweet Veil",
                ),
            ]),
            twice(vec![
                mon("Snorlax", &["Iron Defense"]),
                mon("Snorlax", &["Iron Defense"]),
            ]),
        ],
        script: vec![
            [doubles(mv(1, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, -2), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn soundproof_and_sap_sipper_are_sorted_in_try_hit_side() {
    // A move on a side runs TryHitSide, gathering every onAllyTryHitSide on that side: Magic
    // Bounce's, Sap Sipper's and Soundproof's (which only announces a sound move). Two equally
    // fast holders tie, a shuffle at each such move (gen9championsvgc2026regmc seeded 22950,
    // battle 72: Light Screen from a Lycanroc transformed into its ally Mr. Mime).
    for (name, ability) in [
        ("try hit side soundproof", "Soundproof"),
        ("try hit side sap sipper", "Sap Sipper"),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                twice(vec![
                    with_ability(mon("Snorlax", &["Light Screen", "Tailwind"]), "Soundproof"),
                    with_ability(mon("Snorlax", &["Iron Defense"]), ability),
                ]),
                twice(vec![
                    mon("Snorlax", &["Body Slam"]),
                    mon("Snorlax", &["Body Slam"]),
                ]),
            ],
            script: vec![
                [doubles(mv(0, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
                [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 1), mv(0, 2))],
            ],
        });
    }
}

#[test]
fn ripen_does_not_tie_with_unnerve_in_try_eat_item() {
    // TryEatItem gathers the holder's Ripen and each foe's Unnerve, but Ripen's onTryEatItem
    // has priority -1: equally fast, they still do not tie (a guess made beside TryHitSide's
    // Soundproof that Showdown proved wrong).
    check(Scenario {
        name: "ripen unnerve try eat item",
        format: VGC,
        teams: [
            twice(vec![
                holding(
                    with_ability(mon("Snorlax", &["Iron Defense"]), "Ripen"),
                    "Sitrus Berry",
                ),
                mon("Snorlax", &["Iron Defense"]),
            ]),
            twice(vec![
                with_ability(mon("Snorlax", &["Body Slam", "Double-Edge"]), "Unnerve"),
                mon("Snorlax", &["Body Slam", "Double-Edge"]),
            ]),
        ],
        script: (0..3)
            .map(|_| [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 1), mv(1, 1))])
            .collect(),
    });
}

// Showdown changes between de9d7f9 and 035c1a1f3 (sleek's Showdown pin moved; engine-all's
// stayed at de9d7f9 until later).

#[test]
fn endure_holds_against_future_sight() {
    // Future Sight's delayed hit no longer ends Protect and Endure first (Showdown 0ac140354):
    // Sneasler, enduring on the turn it lands, keeps 1 HP; a Protect that turn does not block
    // it either way.
    check(Scenario {
        name: "endure future sight",
        format: BSS,
        teams: [
            vec![hitter(
                "Alakazam",
                "No Ability",
                &["Future Sight", "Recover"],
            )],
            vec![
                mon("Sneasler", &["Endure", "Protect", "Swords Dance"]),
                mon("Sneasler", &["Endure", "Protect", "Swords Dance"]),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(2, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn no_retreat_traps_through_a_trapped_of_its_own() {
    // The champions mod's No Retreat (Showdown d12b9c1e9) adds a `trapped` linked to no trapper.
    // Baton Pass passes noretreat but not trapped, so Snorlax can leave again; a Mean Look on
    // the No Retreat user fails (it is already trapped). A Falinks already trapped by Mean Look
    // gets noretreat all the same, so its second No Retreat fails, and once Gengar leaves it is
    // free.
    let switch_to = |team_index| SlotAction::Switch { team_index };
    check_legal(
        Scenario {
            name: "no retreat baton pass",
            format: BSS,
            teams: [
                vec![
                    mon("Falinks", &["No Retreat", "Baton Pass", "Iron Defense"]),
                    mon("Snorlax", &["Iron Defense"]),
                ],
                vec![mon("Gengar", &["Mean Look", "Curse", "Protect"])],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(2, 0))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(mv(2, 0))],
                [singles(switch_to(0)), singles(mv(2, 0))],
            ],
        },
        &[(3, Player::P1)],
    );
    check_legal(
        Scenario {
            name: "no retreat after mean look",
            format: BSS,
            teams: [
                vec![
                    mon("Falinks", &["No Retreat", "Iron Defense"]),
                    mon("Snorlax", &["Iron Defense"]),
                ],
                vec![
                    mon("Gengar", &["Mean Look", "Protect"]),
                    mon("Snorlax", &["Iron Defense"]),
                ],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(1, 0))],
                [singles(mv(0, 0)), singles(switch_to(1))],
                [singles(mv(1, 0)), singles(mv(0, 0))],
                [singles(switch_to(1)), singles(mv(0, 0))],
            ],
        },
        &[(4, Player::P1)],
    );
}

#[test]
fn struggle_recoils_from_a_hit_that_did_no_damage() {
    // Struggle recoils even when its hit does 0 damage (Showdown 4148c1187): into Mimikyu's
    // Disguise. Alakazam's Taunt leaves Snorlax only Struggle.
    check(Scenario {
        name: "struggle disguise",
        format: BSS,
        teams: [
            vec![
                mon("Alakazam", &["Taunt", "Recover"]),
                with_ability(mon("Mimikyu", &["Swords Dance"]), "Disguise"),
            ],
            vec![mon("Snorlax", &["Iron Defense", "Recover"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [
                singles(SlotAction::Switch { team_index: 1 }),
                singles(mv(0, 0)),
            ],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn a_called_two_turn_move_at_fainted_foes_draws_its_position() {
    // A two-turn move called (Copycat) at a foe that has fainted, with both foes down, takes a
    // `targetLoc` drawn among the foes' positions (`foes(true)`). Gengar's Memento and Venusaur's
    // Solar Beam leave no foe standing before Snorlax copies the Solar Beam. Ported from
    // engine-all; sleek's sweep at the new pin met it (offset 21600, battle 17).
    check(Scenario {
        name: "called two-turn move at fainted foes",
        format: VGC,
        teams: [
            vec![
                hitter("Venusaur", "No Ability", &["Solar Beam"]),
                mon("Snorlax", &["Copycat", "Calm Mind"]),
            ],
            vec![
                mon("Rhyperior", &["Calm Mind"]),
                mon("Gengar", &["Memento", "Calm Mind"]),
                mon("Metagross", &["Calm Mind"]),
                mon("Snorlax", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(1, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 1))],
            [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn baton_pass_skips_the_update_before_its_switch_request() {
    // Before a switch request, runPursuitActivation runs eachEvent('Update') for a Pokémon
    // flagged to switch (Showdown 437926906), whose speed sort shuffles these equally fast
    // Snorlax; Baton Pass's skipPursuit skips it, so its seeded runs draw one shuffle fewer.
    check(Scenario {
        name: "baton pass no update",
        format: VGC,
        teams: [
            twice(vec![
                mon("Snorlax", &["Baton Pass", "Body Slam"]),
                mon("Snorlax", &["Body Slam"]),
            ]),
            twice(vec![
                mon("Snorlax", &["Body Slam"]),
                mon("Snorlax", &["Body Slam"]),
            ]),
        ],
        script: repeat_doubles(3, [mv(0, 0), mv(0, 1)], [mv(0, 1), mv(0, 1)]),
    });
}

// An audit of noted mutation specs: scenarios for mutation specs whose notes said they could not be
// observed.

#[test]
fn a_mold_breaker_roar_drags_in_an_intimidate_under_its_move() {
    // Since gen 5 a dragged-in Pokémon's switch-in runs at once, inside the Roar: Gyarados's
    // Intimidate meets the Mold Breaker user's ally with its breakable ability suppressed, so
    // Clear Body lets the drop through, while Scrappy (not breakable) still stops it.
    for (name, ability) in [
        ("mold breaker roar scrappy", "Scrappy"),
        ("mold breaker roar clear body", "Clear Body"),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                vec![
                    with_ability(sponge_with("Excadrill", &["Roar"]), "Mold Breaker"),
                    with_ability(sponge_with("Kangaskhan", &["Calm Mind"]), ability),
                ],
                vec![
                    sponge_with("Snorlax", &["Calm Mind"]),
                    sponge_with("Snorlax", &["Calm Mind"]),
                    with_ability(sponge("Gyarados"), "Intimidate"),
                ],
            ],
            script: vec![[doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))]],
        });
    }
}

#[test]
fn follow_me_takes_an_electric_move_before_a_faster_lightning_rod() {
    // Follow Me's onFoeRedirectTarget has priority 1 and Lightning Rod's none, and the first
    // redirection that applies takes the move: Clefable keeps Pikachu's Thunderbolt from its
    // faster Lightning Rod ally.
    check(Scenario {
        name: "follow me before lightning rod",
        format: VGC,
        teams: [
            vec![
                mon("Pikachu", &["Thunderbolt"]),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
            vec![
                sponge_with("Clefable", &["Follow Me"]),
                with_ability(sponge_with("Jolteon", &["Calm Mind"]), "Lightning Rod"),
            ],
        ],
        script: repeat_doubles(2, [mv(0, 2), mv(0, 0)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn a_bounced_move_is_not_bounced_again() {
    // Two Magic Bounce Espeon: the Taunt one sends back lands on its user (hasBounced: the
    // user's own Magic Bounce lets it through).
    check(Scenario {
        name: "magic bounce twice",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Espeon", &["Taunt", "Psychic"]),
                "Magic Bounce",
            )],
            vec![with_ability(
                sponge_with("Espeon", &["Calm Mind", "Psychic"]),
                "Magic Bounce",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn magic_bounce_gives_its_holder_the_bounced_moves_result() {
    // Espeon's own Rest fails at full HP, then it bounces Snorlax's Taunt back with success: its
    // moveThisTurnResult is the bounced move's, so its Stomping Tantrum next turn is not doubled.
    check(Scenario {
        name: "magic bounce result",
        format: BSS,
        teams: [
            vec![with_ability(
                mon("Espeon", &["Rest", "Stomping Tantrum"]),
                "Magic Bounce",
            )],
            vec![sponge_with("Snorlax", &["Taunt", "Calm Mind"])],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn no_guard_reaches_a_digger_under_magnet_rise_and_runs_its_immunity_event() {
    // Garchomp under Magnet Rise digs: No Guard's Taunt, Will-O-Wisp, Knock Off (Unburden's
    // volatile) and Salt Cure still reach it, and each addVolatile or setStatus runs the
    // Immunity event, where Dig's and Magnet Rise's onImmunity tie (a shuffle). A second Salt
    // Cure finds the volatile there and runs no event.
    let turns = [
        (mv(3, 0), mv(2, 0), mv(0, 0), mv(0, 0)),
        (mv(0, 1), mv(0, 1), mv(1, 1), mv(0, 0)),
        (mv(2, 1), mv(2, 0), mv(1, 1), mv(0, 0)),
        (mv(1, 1), mv(1, 1), mv(1, 1), mv(0, 0)),
        (mv(0, 1), mv(0, 1), mv(1, 1), mv(0, 0)),
    ];
    check(Scenario {
        name: "no guard digger immunity event",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with("Machamp", &["Taunt", "Knock Off", "Salt Cure", "Protect"]),
                    "No Guard",
                ),
                with_ability(
                    sponge_with("Machamp", &["Will-O-Wisp", "Salt Cure", "Protect"]),
                    "No Guard",
                ),
            ],
            vec![
                with_ability(
                    holding(
                        sponge_with("Garchomp", &["Magnet Rise", "Dig"]),
                        "Leftovers",
                    ),
                    "Unburden",
                ),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
    // Yawn's onTryHit runs runStatusImmunity('slp') on the digger the same way.
    check(Scenario {
        name: "no guard digger yawn",
        format: BSS,
        teams: [
            vec![with_ability(
                sponge_with("Machamp", &["Yawn", "Protect", "Bulk Up"]),
                "No Guard",
            )],
            vec![sponge_with("Garchomp", &["Magnet Rise", "Dig"])],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
            [singles(mv(2, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn a_sound_move_through_a_substitute_meets_a_resist_berry() {
    // Hyper Voice ignores Snorlax's Substitute (bypasssub), so its Chilan Berry halves the hit.
    check(Scenario {
        name: "sound move resist berry substitute",
        format: BSS,
        teams: [
            vec![mon("Kangaskhan", &["Calm Mind", "Hyper Voice"])],
            vec![holding(
                sponge_with("Snorlax", &["Substitute", "Calm Mind"]),
                "Chilan Berry",
            )],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
            [singles(mv(1, 0)), singles(mv(1, 0))],
        ],
    });
}

#[test]
fn endure_at_one_hp_stops_the_damage_event_before_focus_band() {
    // Final Gambit takes Alakazam to 1 HP through Endure. Two turns later its Endure leaves 0
    // damage, which ends the Damage event: its Focus Band does not roll (the next draws show it).
    check(Scenario {
        name: "endure at one hp focus band",
        format: VGC,
        teams: [
            vec![
                holding(mon("Alakazam", &["Endure", "Calm Mind"]), "Focus Band"),
                sponge_with("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Snorlax", &["Final Gambit"]),
                sponge_with("Snorlax", &["Body Slam"]),
                mon("Garchomp", &["Dragon Claw", "Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 2)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(1, 0), mv(0, 2)), doubles(mv(1, 0), mv(0, 2))],
            [doubles(mv(0, 0), mv(0, 2)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(1, 0), mv(0, 2)), doubles(mv(1, 0), mv(0, 2))],
        ],
    });
}

#[test]
fn eject_button_goes_before_an_equally_fast_red_card() {
    // Dazzling Gleam hits an Eject Button Snorlax and an equally fast Red Card Snorlax: Eject
    // Button's AfterMoveSecondary has priority 2, so the two do not tie (no shuffle).
    check(Scenario {
        name: "eject button before red card",
        format: VGC,
        teams: [
            vec![
                sponge_with("Gardevoir", &["Dazzling Gleam", "Psychic"]),
                sponge_with("Kangaskhan", &["Body Slam", "Calm Mind"]),
                sponge_with("Machamp", &["Close Combat"]),
            ],
            vec![
                holding(sponge_with("Snorlax", &["Body Slam"]), "Eject Button"),
                holding(sponge_with("Snorlax", &["Body Slam"]), "Red Card"),
                sponge_with("Garchomp", &["Dragon Claw"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 1), mv(0, 2))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(0, 1), mv(0, 2))],
        ],
    });
}

#[test]
fn a_white_herb_given_by_symbiosis_after_the_residual_acts_at_once() {
    // Toxic takes Garchomp under half at the fourth residual; the Update after it eats its
    // Sitrus Berry and Symbiosis hands it Gardevoir's White Herb, whose onStart clears the Charm
    // drop at once (the herb's own residual check has passed): Garchomp's Dragon Claw next turn
    // comes before any AfterMove.
    let idle = (mv(1, 0), mv(0, 0), mv(1, 0), mv(1, 0));
    let turns = [
        (mv(1, 0), mv(0, 0), mv(0, 1), mv(0, 1)),
        idle,
        idle,
        idle,
        (mv(0, 1), mv(0, 0), mv(1, 0), mv(1, 0)),
    ];
    check(Scenario {
        name: "symbiosis white herb after residual",
        format: VGC,
        teams: [
            vec![
                holding(
                    mon("Garchomp", &["Dragon Claw", "Iron Defense"]),
                    "Sitrus Berry",
                ),
                with_ability(
                    holding(sponge_with("Gardevoir", &["Iron Defense"]), "White Herb"),
                    "Symbiosis",
                ),
            ],
            vec![
                sponge_with("Toxapex", &["Toxic", "Iron Defense"]),
                sponge_with("Snorlax", &["Charm", "Iron Defense"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn bind_stops_trapping_once_its_user_is_replaced() {
    // Snorlax binds the Soundproof Kangaskhan, then faints to its own Perish Song at the fourth
    // residual (after Bind's): with its replacement in, Kangaskhan may switch (onTrapPokemon
    // needs the source active), though the bind has turns left.
    check_legal(
        Scenario {
            name: "bind source replaced",
            format: BSS,
            teams: [
                vec![
                    sponge_with("Snorlax", &["Perish Song", "Bind", "Calm Mind"]),
                    sponge_with("Snorlax", &["Calm Mind"]),
                ],
                vec![
                    with_ability(sponge_with("Kangaskhan", &["Calm Mind"]), "Soundproof"),
                    sponge_with("Snorlax", &["Calm Mind"]),
                ],
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(1, 0)), singles(mv(0, 0))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
                [singles(mv(2, 0)), singles(mv(0, 0))],
                [
                    singles(mv(0, 0)),
                    singles(SlotAction::Switch { team_index: 1 }),
                ],
            ],
        },
        &[(4, Player::P2)],
    );
}

#[test]
fn oblivious_given_while_infatuated_still_sorts_attract_in_the_update() {
    // Snorlax is infatuated and syrup-bombed; Entrainment gives it Oblivious. The next Update
    // gathers Attract's and Syrup Bomb's onUpdate before Oblivious's ends Attract, so the two tie
    // (a shuffle) even though Attract is gone by the end.
    check(Scenario {
        name: "entrainment oblivious attract",
        format: VGC,
        teams: [
            vec![
                gendered(
                    with_ability(sponge_with("Snorlax", &["Body Slam"]), "Thick Fat"),
                    "M",
                ),
                with_ability(
                    sponge_with("Kangaskhan", &["Entrainment", "Body Slam"]),
                    "Oblivious",
                ),
            ],
            vec![
                gendered(sponge_with("Gardevoir", &["Attract", "Psychic"]), "F"),
                sponge_with("Snorlax", &["Syrup Bomb", "Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(1, 2)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(mv(0, 1), mv(0, -1)), doubles(mv(1, 2), mv(1, 0))],
            [doubles(mv(0, 1), mv(1, 2)), doubles(mv(1, 1), mv(0, 1))],
            [doubles(mv(0, 2), mv(1, 1)), doubles(mv(1, 2), mv(1, 0))],
        ],
    });
    // An Oblivious attacker under Syrup Bomb hits a Cute Charm holder: Oblivious's onImmunity
    // keeps Attract off, so no Attract handler joins the Update.
    check(Scenario {
        name: "oblivious cute charm syrup",
        format: BSS,
        teams: [
            vec![gendered(
                with_ability(sponge_with("Snorlax", &["Body Slam"]), "Oblivious"),
                "M",
            )],
            vec![gendered(
                with_ability(sponge_with("Clefable", &["Syrup Bomb"]), "Cute Charm"),
                "F",
            )],
        ],
        script: repeat(4, mv(0, 0), mv(0, 0)),
    });
}

#[test]
fn hospitality_heals_on_a_later_switch_in_and_supersweet_syrup_acts_once() {
    // Garchomp's Dragon Claw hurts Snorlax; Indeedee switching in beside it heals it a quarter
    // (Hospitality). Slowbro's Supersweet Syrup lowers the foes' evasion at the start, but not when
    // it comes back in (once a battle).
    let sw = |team_index| SlotAction::Switch { team_index };
    let turns = [
        (mv(0, 0), mv(0, 0), mv(0, 1), mv(0, 0)),
        (mv(0, 0), sw(2), mv(1, 0), mv(0, 0)),
        (mv(0, 0), sw(1), mv(1, 0), mv(0, 0)),
        (mv(0, 0), mv(0, 0), mv(1, 0), mv(0, 0)),
    ];
    check(Scenario {
        name: "hospitality and syrup once",
        format: VGC,
        teams: [
            vec![
                sponge_with("Snorlax", &["Calm Mind"]),
                with_ability(sponge_with("Slowbro", &["Calm Mind"]), "Supersweet Syrup"),
                with_ability(sponge_with("Indeedee", &["Calm Mind"]), "Hospitality"),
            ],
            vec![
                mon("Garchomp", &["Dragon Claw", "Calm Mind"]),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
        ],
        script: turns
            .iter()
            .map(|&(a, b, c, d)| [doubles(a, b), doubles(c, d)])
            .collect(),
    });
}

#[test]
fn disguise_shields_only_mimikyu_and_hides_effectiveness_from_a_resist_berry() {
    // Disguise does nothing for a Snorlax holding it. Mimikyu's Disguise makes Iron Head
    // neutral (onEffectiveness), so its Babiri Berry stays for the next, super-effective hit.
    check(Scenario {
        name: "disguise species and resist berry",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    holding(sponge_with("Mimikyu", &["Calm Mind"]), "Babiri Berry"),
                    "Disguise",
                ),
                with_ability(sponge_with("Snorlax", &["Calm Mind"]), "Disguise"),
            ],
            vec![
                mon("Metagross", &["Iron Head"]),
                mon("Machamp", &["Close Combat"]),
            ],
        ],
        script: repeat_doubles(2, [mv(0, 0), mv(0, 0)], [mv(0, 1), mv(0, 2)]),
    });
}

#[test]
fn iron_ball_halves_speed_muscle_band_and_life_orb_after_a_status_move() {
    // Jolteon's Iron Ball halves its Speed, so its Haze comes after Garchomp's Swords Dance and
    // clears it; Muscle Band powers Snorlax's Body Slam (x1.1); Life Orb costs nothing after
    // Gengar's Taunt at a foe (a status move).
    check(Scenario {
        name: "iron ball muscle band life orb status",
        format: VGC,
        teams: [
            vec![
                holding(mon("Jolteon", &["Haze"]), "Iron Ball"),
                holding(sponge_with("Snorlax", &["Body Slam"]), "Muscle Band"),
            ],
            vec![
                sponge_with("Garchomp", &["Swords Dance"]),
                holding(sponge_with("Gengar", &["Taunt"]), "Life Orb"),
            ],
        ],
        script: repeat_doubles(3, [mv(0, 0), mv(0, 1)], [mv(0, 0), mv(0, 2)]),
    });
}

// Reg M-D (Showdown fa76963dc): Pokémon newly in the pool whose rules sleek lacked.

#[test]
fn battle_bond_boosts_greninja_bond_once_and_it_can_mega_evolve() {
    // Greninja-Bond is legal from M-D. Battle Bond's onSourceAfterFaint: its first knockout
    // gives +1 Attack, Special Attack and Speed; the second gives nothing (`bondTriggered`).
    // Greninjite works for Greninja-Bond too (0f3a6311e): it Mega Evolves into Greninja-Mega.
    check(Scenario {
        name: "battle bond",
        format: VGC,
        teams: [
            vec![
                hitter("Greninja-Bond", "Battle Bond", &["Dark Pulse", "Surf"]),
                mon("Corviknight", &["Roost"]),
            ],
            vec![
                mon("Pikachu", &["Recover"]),
                mon("Raichu", &["Recover"]),
                sponge_with("Snorlax", &["Recover"]),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check(Scenario {
        name: "greninja bond mega",
        format: VGC,
        teams: [
            vec![
                holding(
                    hitter("Greninja-Bond", "Battle Bond", &["Dark Pulse", "Surf"]),
                    "Greninjite",
                ),
                mon("Corviknight", &["Roost"]),
            ],
            vec![
                mon("Pikachu", &["Recover"]),
                sponge_with("Snorlax", &["Recover"]),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mega(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn flash_fire_carries_into_a_mega_forme_and_through_baton_pass() {
    // The champions mod's Flash Fire (d5a4a8f1e; since 7aa073fb2 it has no onEnd and boosts
    // whatever the ability): Heatran's `flashfire`, from Arcanine's Flamethrower, survives its
    // Mega Evolution and still boosts Heatran-Mega's Flamethrower. Heatran-Mega's Water
    // Compaction takes Slowbro's Surf with +2 Defense.
    check(Scenario {
        name: "flash fire mega",
        format: VGC,
        teams: [
            vec![
                holding(
                    with_ability(mon("Heatran", &["Flamethrower", "Protect"]), "Flash Fire"),
                    "Heatranite",
                ),
                mon("Corviknight", &["Roost"]),
            ],
            vec![
                mon("Arcanine", &["Flamethrower", "Protect"]),
                sponge_with("Slowbro", &["Surf", "Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 1), mv(1, 0))],
            [doubles(mega(0, 2), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
    // Flareon's `flashfire` does not reach Arcanine through Baton Pass: it is `noCopy` (again
    // since 7aa073fb2; at d5a4a8f1e Flareon's Flash Fire Ended before copyVolatileFrom instead).
    check(Scenario {
        name: "flash fire baton pass",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Flareon", &["Baton Pass", "Protect", "Will-O-Wisp"]),
                    "Flash Fire",
                ),
                mon("Corviknight", &["Roost"]),
                mon("Arcanine", &["Flamethrower", "Protect"]),
            ],
            vec![
                mon("Arcanine", &["Flamethrower", "Protect"]),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(2, 2), mv(0, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 0), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn jaw_lock_and_spirit_shackle_spare_ghost_types() {
    // runTrappingImmunity (Showdown fa76963dc): Mabosstiff's Jaw Lock at Ghost-type Sableye traps
    // neither of them (Mabosstiff switches out the next turn), and Decidueye's Spirit Shackle does
    // not trap Sableye either (it switches out the turn after).
    let sw = |team_index| SlotAction::Switch { team_index };
    check_legal(
        Scenario {
            name: "jaw lock ghost",
            format: VGC,
            teams: [
                vec![
                    mon("Mabosstiff", &["Jaw Lock", "Protect"]),
                    mon("Decidueye", &["Spirit Shackle", "Protect"]),
                    sponge("Snorlax"),
                ],
                vec![
                    sponge_with("Sableye", &["Recover"]),
                    sponge_with("Gengar", &["Taunt"]),
                    sponge("Snorlax"),
                    sponge("Slowbro"),
                ],
            ],
            script: vec![
                [doubles(mv(0, 1), mv(1, 0)), doubles(mv(0, 0), mv(0, 1))],
                [doubles(sw(2), mv(0, 1)), doubles(mv(0, 0), mv(0, 2))],
                [doubles(mv(0, 0), mv(1, 0)), doubles(sw(2), mv(0, 2))],
            ],
        },
        &[(1, Player::P1), (2, Player::P2)],
    );
}

// Reg M-D, group "moves": Conversion, Conversion 2, Crush Grip, Doodle and Dragon Energy.

#[test]
fn conversion_takes_the_type_of_the_first_move() {
    // Electric from Thunderbolt (Earthquake then hits hard); again it fails, having the type
    // (Stomping Tantrum doubles).
    let p = |a: u8, b: u8| [doubles(mv(a, 1), mv(0, 0)), doubles(mv(b, 1), mv(0, 0))];
    check(Scenario {
        name: "regmd conversion",
        format: VGC,
        teams: [
            vec![
                sponge_with(
                    "Porygon-Z",
                    &["Thunderbolt", "Conversion", "Stomping Tantrum", "Recover"],
                ),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
            vec![
                sponge_with("Garchomp", &["Calm Mind", "Earthquake"]),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
        ],
        script: vec![p(1, 0), p(3, 1), p(1, 0), p(2, 0), p(3, 1)],
    });
}

#[test]
fn conversion_2_draws_a_type_resisting_the_targets_last_move() {
    // Before the foe has moved it fails (Stomping Tantrum doubles); then a type resisting Fire,
    // drawn among those the user lacks; then Flamethrower's type again with the user's own
    // types excluded.
    let p = |a: u8, t: i8, b: u8| [doubles(mv(a, t), mv(0, 0)), doubles(mv(b, 1), mv(b, 1))];
    check(Scenario {
        name: "regmd conversion 2",
        format: VGC,
        teams: [
            vec![
                sponge_with(
                    "Porygon-Z",
                    &["Conversion 2", "Stomping Tantrum", "Recover"],
                ),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
            vec![
                PokemonSet {
                    level: 25,
                    ..sponge_with("Torkoal", &["Flamethrower", "Calm Mind"])
                },
                PokemonSet {
                    level: 25,
                    ..sponge_with("Torkoal", &["Flamethrower", "Calm Mind"])
                },
            ],
        ],
        script: vec![
            p(0, 1, 0),
            p(1, 1, 0),
            p(0, 1, 0),
            p(2, 1, 0),
            p(0, 2, 0),
            p(0, 1, 1),
            p(0, 2, 0),
            p(0, 1, 0),
            p(0, 1, 0),
            p(0, 1, 0),
            p(0, 1, 0),
        ],
    });
}

#[test]
fn crush_grip_and_dragon_energy_lose_power_as_hp_goes() {
    // Regigigas's Crush Grip (up to 120) and Regidrago's Dragon Energy (up to 150) weaken as the
    // target's, and the user's, HP falls under the foes' Body Slams.
    let turns: Vec<[Choice; 2]> = (0..8)
        .map(|i| {
            [
                doubles(mv(0, 1 + (i % 2) as i8), mv(0, 0)),
                doubles(mv(0, 1 + (i % 2) as i8), mv(0, 2 - (i % 2) as i8)),
            ]
        })
        .collect();
    check(Scenario {
        name: "regmd crush grip dragon energy",
        format: VGC,
        teams: [
            vec![
                sponge_with("Regigigas", &["Crush Grip", "Protect"]),
                sponge_with("Regidrago", &["Dragon Energy", "Protect"]),
            ],
            vec![
                sponge_with("Snorlax", &["Body Slam", "Calm Mind"]),
                sponge_with("Snorlax", &["Body Slam", "Calm Mind"]),
            ],
        ],
        script: turns,
    });
}

#[test]
fn doodle_gives_the_user_and_its_ally_the_targets_ability() {
    // Speed Boost for both (from the next residual); again it changes nothing (NOT_FAIL:
    // Stomping Tantrum is not doubled); Forecast cannot be copied (`failroleplay`).
    let foes = [mv(0, 0), mv(0, 0)];
    let mut script = repeat_doubles(1, [mv(0, 1), mv(0, 0)], foes);
    script.extend(repeat_doubles(1, [mv(0, 1), mv(0, 0)], foes));
    script.extend(repeat_doubles(1, [mv(1, 2), mv(0, 0)], foes));
    script.extend(repeat_doubles(1, [mv(0, 2), mv(0, 0)], foes));
    script.extend(repeat_doubles(1, [mv(1, 2), mv(0, 0)], foes));
    check(Scenario {
        name: "regmd doodle",
        format: VGC,
        teams: [
            vec![
                sponge_with("Grafaiai", &["Doodle", "Stomping Tantrum"]),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
            vec![
                with_ability(sponge_with("Blaziken", &["Calm Mind"]), "Speed Boost"),
                with_ability(sponge_with("Castform", &["Calm Mind"]), "Forecast"),
            ],
        ],
        script,
    });
}

// ===== Reg M-D, group "items": Choice Band and Specs, Assault Vest, Weakness Policy, Mirror Herb,
// Adrenaline Orb, Flame Orb and Toxic Orb, and the champions mod's Toxic Boost. Showdown fa76963dc.

#[test]
fn regmd_items_choice_band_and_specs_boost_and_lock() {
    // Choice Band: 1.5x Attack (Body Slam, then locked into it: Facade is not offered); Choice
    // Specs: 1.5x Special Attack, locked likewise. Switching out frees the lock.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "regmd choice band",
        format: BSS,
        teams: [
            twice(vec![holding(
                mon("Snorlax", &["Body Slam", "Facade"]),
                "Choice Band",
            )]),
            twice(vec![sponge_with("Slowbro", &["Calm Mind"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (1, 0)]),
    });
    check(Scenario {
        name: "regmd choice specs",
        format: BSS,
        teams: [
            twice(vec![holding(
                mon("Gengar", &["Shadow Ball", "Energy Ball"]),
                "Choice Specs",
            )]),
            twice(vec![sponge_with("Slowbro", &["Calm Mind"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (1, 0)]),
    });
    // The lock ends when the Pokémon switches out, and a physical move is not boosted by Specs.
    check(Scenario {
        name: "regmd choice switch",
        format: BSS,
        teams: [
            vec![
                holding(mon("Gengar", &["Shadow Ball", "Body Slam"]), "Choice Specs"),
                holding(mon("Snorlax", &["Body Slam", "Facade"]), "Choice Band"),
            ],
            twice(vec![sponge_with("Slowbro", &["Calm Mind"])]),
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(sw(1)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(sw(0)), singles(mv(0, 0))],
            [singles(mv(1, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_items_assault_vest_boosts_special_defense_and_bans_status_moves() {
    // Slowbro's Calm Mind is not offered (Seismic Toss is the only choice), and its Special
    // Defense is 1.5x against Gengar's Shadow Ball.
    check(Scenario {
        name: "regmd assault vest",
        format: BSS,
        teams: [
            twice(vec![holding(
                sponge_with("Slowbro", &["Calm Mind", "Seismic Toss"]),
                "Assault Vest",
            )]),
            twice(vec![mon("Gengar", &["Shadow Ball", "Body Slam"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 1), (0, 0)]),
    });
    // A vest holder with only status moves has to Struggle.
    check(Scenario {
        name: "regmd assault vest struggle",
        format: BSS,
        teams: [
            twice(vec![holding(
                sponge_with("Slowbro", &["Calm Mind", "Protect"]),
                "Assault Vest",
            )]),
            twice(vec![mon("Gengar", &["Shadow Ball", "Body Slam"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 1)]),
    });
}

#[test]
fn regmd_items_weakness_policy_needs_a_super_effective_hit() {
    // Seismic Toss (fixed damage) and Facade (neutral) leave Snorlax's Weakness Policy; Close
    // Combat is super effective and uses it up (+2 Attack and Special Attack: Body Slam after it).
    check(Scenario {
        name: "regmd weakness policy",
        format: BSS,
        teams: [
            twice(vec![mon(
                "Machamp",
                &["Seismic Toss", "Facade", "Close Combat"],
            )]),
            twice(vec![holding(
                sponge_with("Snorlax", &["Body Slam"]),
                "Weakness Policy",
            )]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (2, 0), (2, 0)]),
    });
}

#[test]
fn regmd_items_adrenaline_orb_needs_intimidate_to_land() {
    // Intimidate uses it up (+1 Speed), even when Hyper Cutter keeps the Attack; not behind a
    // Substitute, nor at +6 Speed, nor with Attack already at -6.
    let sw = |team_index| SlotAction::Switch { team_index };
    for ability in ["Thick Fat", "Hyper Cutter"] {
        check(Scenario {
            name: "regmd adrenaline orb",
            format: BSS,
            teams: [
                vec![
                    mon("Snorlax", &["Body Slam"]),
                    with_ability(mon("Gyarados", &["Body Slam"]), "Intimidate"),
                ],
                twice(vec![holding(
                    with_ability(
                        sponge_with("Machamp", &["Substitute", "Swords Dance"]),
                        ability,
                    ),
                    "Adrenaline Orb",
                )]),
            ],
            script: vec![
                [singles(sw(1)), singles(mv(1, 0))],
                [singles(sw(0)), singles(mv(0, 0))],
                [singles(sw(1)), singles(mv(1, 0))],
            ],
        });
    }
    for (foe_move, own_move) in [("Charm", "Calm Mind"), ("Body Slam", "Agility")] {
        check(Scenario {
            name: "regmd adrenaline orb capped",
            format: BSS,
            teams: [
                vec![
                    sponge_with("Snorlax", &[foe_move]),
                    with_ability(mon("Gyarados", &["Body Slam"]), "Intimidate"),
                ],
                twice(vec![holding(
                    sponge_with("Slowbro", &[own_move]),
                    "Adrenaline Orb",
                )]),
            ],
            script: vec![
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(mv(0, 0)), singles(mv(0, 0))],
                [singles(sw(1)), singles(mv(0, 0))],
            ],
        });
    }
}

#[test]
fn regmd_items_mirror_herb_copies_a_foes_raises() {
    let sw = |team_index| SlotAction::Switch { team_index };
    // After the foe's move, before the holder's own (an Opportunist does not copy the copy, nor
    // Mirror Herb an Opportunist's).
    check(Scenario {
        name: "regmd mirror herb",
        format: BSS,
        teams: [
            twice(vec![with_ability(
                mon("Jolteon", &["Swords Dance", "Body Slam"]),
                "Opportunist",
            )]),
            twice(vec![holding(
                mon("Snorlax", &["Body Slam", "Calm Mind"]),
                "Mirror Herb",
            )]),
        ],
        script: singles_turns(&[(1, 1), (0, 0), (1, 0)]),
    });
    // A foe's fall (Charm on the foe) is not a raise: the herb stays for Calm Mind's.
    check(Scenario {
        name: "regmd mirror herb falls",
        format: BSS,
        teams: [
            twice(vec![holding(
                mon("Snorlax", &["Charm", "Body Slam"]),
                "Mirror Herb",
            )]),
            twice(vec![sponge_with("Slowbro", &["Calm Mind"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (1, 0)]),
    });
    // At the end of the turn (Speed Boost).
    check(Scenario {
        name: "regmd mirror herb residual",
        format: BSS,
        teams: [
            twice(vec![with_ability(
                mon("Blaziken", &["Body Slam"]),
                "Speed Boost",
            )]),
            twice(vec![holding(
                sponge_with("Slowbro", &["Calm Mind"]),
                "Mirror Herb",
            )]),
        ],
        script: singles_turns(&[(0, 0), (0, 0)]),
    });
    // At a switch-in (an Electric Seed's Defense, before Snorlax's move).
    check(Scenario {
        name: "regmd mirror herb switch-in",
        format: VGC,
        teams: [
            vec![
                mon("Pikachu", &["Electric Terrain"]),
                mon("Snorlax", &["Body Slam"]),
                holding(mon("Slowbro", &["Calm Mind"]), "Electric Seed"),
            ],
            vec![
                holding(mon("Slowbro", &["Calm Mind"]), "Mirror Herb"),
                mon("Slowbro", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 0), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(sw(2), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_items_orbs_burn_and_poison_at_the_end_of_the_turn() {
    // Flame Orb and Toxic Orb status their holder at the end of the turn (switching in as well).
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "regmd orbs",
        format: BSS,
        teams: [
            vec![
                holding(mon("Garchomp", &["Body Slam"]), "Flame Orb"),
                holding(mon("Snorlax", &["Body Slam"]), "Toxic Orb"),
            ],
            vec![
                mon("Slowbro", &["Calm Mind"]),
                holding(sponge_with("Slowbro", &["Calm Mind"]), "Toxic Orb"),
            ],
        ],
        script: vec![
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(sw(1)), singles(sw(1))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_items_toxic_boost_doubles_physical_moves_when_poisoned() {
    // The champions mod's Toxic Boost: 2x (the mainline's 1.5x) for a poisoned (or badly
    // poisoned) holder's physical moves; Hyper Voice is not boosted. Poison from Slowbro's
    // Toxic, and from a Toxic Orb.
    check(Scenario {
        name: "regmd toxic boost",
        format: BSS,
        teams: [
            twice(vec![with_ability(
                mon("Zangoose", &["Body Slam", "Hyper Voice"]),
                "Toxic Boost",
            )]),
            twice(vec![sponge_with("Slowbro", &["Calm Mind", "Toxic"])]),
        ],
        script: singles_turns(&[(0, 0), (1, 0), (0, 1), (0, 0), (1, 0)]),
    });
    check(Scenario {
        name: "regmd toxic boost orb",
        format: BSS,
        teams: [
            twice(vec![holding(
                with_ability(
                    mon("Zangoose", &["Body Slam", "Hyper Voice"]),
                    "Toxic Boost",
                ),
                "Toxic Orb",
            )]),
            twice(vec![sponge_with("Slowbro", &["Calm Mind"])]),
        ],
        script: singles_turns(&[(0, 0), (0, 0), (1, 0), (0, 0)]),
    });
}

// Reg M-D abilities (group "abilities"): one scenario per ability.

#[test]
fn regmd_water_veil_blocks_a_burn_from_a_status_move() {
    // Dondozo's Water Veil (hidden ability): Arcanine's Will-O-Wisp never burns it, so its
    // Body Slams are not halved by a burn at any point.
    check(Scenario {
        name: "regmd water veil",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Dondozo", &["Body Slam"]), "Water Veil"),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                mon("Arcanine", &["Will-O-Wisp", "Body Slam"]),
                wall("Garchomp", "No Ability", &["Haze"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(1, 1), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 1), mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_transistor_boosts_electric_attack_and_special_attack() {
    // Regieleki's Transistor: 5325/4096 on an Electric move's Attack (Wild Charge) and Special
    // Attack (Thunderbolt), so both hits are a little stronger than their base damage.
    check(Scenario {
        name: "regmd transistor",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Regieleki", &["Thunderbolt", "Wild Charge"]),
                    "Transistor",
                ),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![sponge("Gyarados"), sponge("Slowbro")],
        ],
        script: repeat_doubles(3, [mv(0, 1), mv(1, 1)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn regmd_dragons_maw_boosts_dragon_attack_and_special_attack() {
    // Regidrago's Dragon's Maw: 1.5 on a Dragon move's Attack (Dragon Claw) and Special Attack
    // (Dragon Pulse), at priority 5 like Transistor.
    check(Scenario {
        name: "regmd dragons maw",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Regidrago", &["Dragon Pulse", "Dragon Claw"]),
                    "Dragon's Maw",
                ),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![sponge("Garchomp"), sponge("Slowbro")],
        ],
        script: repeat_doubles(3, [mv(0, 1), mv(1, 1)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn regmd_download_raises_attack_against_a_special_defense_wall() {
    // Porygon-Z's Download: the foes' Defense (Snorlax, Garchomp) is below their Special Defense,
    // so it raises Attack, and Thunderbolt's damage shows the unboosted Special Attack.
    check(Scenario {
        name: "regmd download attack",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Porygon-Z", &["Thunderbolt", "Ice Beam"]), "Download"),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Snorlax", &["Body Slam"]),
                sponge_with("Garchomp", &["Dragon Claw"]),
            ],
        ],
        script: repeat_doubles(3, [mv(0, 1), mv(0, 2)], [mv(0, 1), mv(0, 1)]),
    });
}

#[test]
fn regmd_download_raises_special_attack_against_a_defense_wall() {
    // The foes' Defense (Skarmory, Garchomp) is above their Special Defense: Download raises
    // Special Attack, so Porygon-Z's Thunderbolt and Ice Beam hit harder.
    check(Scenario {
        name: "regmd download special attack",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Porygon-Z", &["Thunderbolt", "Ice Beam"]), "Download"),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Skarmory", &["Haze"]),
                sponge_with("Garchomp", &["Dragon Claw"]),
            ],
        ],
        script: repeat_doubles(3, [mv(0, 1), mv(1, 2)], [mv(0, 1), mv(0, 1)]),
    });
}

#[test]
fn regmd_costar_copies_the_ally_stages_when_switching_in() {
    // Flamigo's Costar: switching in for Snorlax beside Garchomp (two Swords Dances, +2 Attack),
    // it copies that +2 Attack at its switch-in, so its Body Slam hits harder.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "regmd costar",
        format: VGC,
        teams: [
            vec![
                mon("Snorlax", &["Body Slam"]),
                mon("Garchomp", &["Swords Dance", "Dragon Claw"]),
                with_ability(mon("Flamigo", &["Calm Mind", "Body Slam"]), "Costar"),
            ],
            vec![
                sponge_with("Gyarados", &["Calm Mind"]),
                sponge_with("Slowbro", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(sw(2), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(1, 1), mv(1, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_color_change_takes_the_type_of_a_damaging_move_that_hits_it() {
    // Kecleon's Color Change: a damaging move that hits it makes it that move's type. Jolteon's
    // Thunderbolt makes it Electric on turn 1 (Jolteon moves first), so its Thunderbolt on turn 2
    // is resisted instead of neutral. Kecleon's own moves change nothing: only a hit does.
    check(Scenario {
        name: "regmd color change",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    sponge_with(
                        "Kecleon",
                        &["Thunderbolt", "Ice Beam", "Thunder Wave", "Shadow Ball"],
                    ),
                    "Color Change",
                ),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Jolteon", &["Thunderbolt"]),
                sponge_with("Garchomp", &["Earthquake"]),
            ],
        ],
        script: vec![
            [doubles(mv(3, 2), mv(0, 1)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(3, 2), mv(0, 1)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(3, 2), mv(0, 1)), doubles(mv(0, 1), mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_slow_start_halves_attack_and_speed_for_five_turns() {
    // Regigigas's Slow Start: its counter runs down at each Residual once it has been in since
    // the turn began, so Attack and Speed are halved for five turns (Garchomp outruns it, and its
    // Body Slam hits for half) and the sixth turn is unhalved.
    check(Scenario {
        name: "regmd slow start",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Regigigas", &["Body Slam"]), "Slow Start"),
                mon("Snorlax", &["Body Slam"]),
            ],
            vec![
                sponge_with("Garchomp", &["Dragon Claw"]),
                sponge_with("Gyarados", &["Calm Mind"]),
            ],
        ],
        script: repeat_doubles(6, [mv(0, 1), mv(0, 1)], [mv(0, 1), mv(0, 0)]),
    });
}

// ---- Reg M-D, group "commander": Commander and Order Up, the champions mod's targeting around a
// commanding Tatsugiri (Showdown fa76963dc), Storm Drain, Special Order and Tatsugirinite, and
// Stalwart's bypasssub.

#[test]
fn regmd_commander_sends_tatsugiri_inside_dondozo() {
    // Commander: Tatsugiri goes inside its Dondozo ally at the start (+2 to all of Dondozo's
    // stats); it passes its turns and every move misses it (Bulldoze, Dondozo's Pollen Puff) but
    // Helping Hand; foes' single-target moves aimed at it go at Dondozo instead (the champions
    // mod's getTarget), as do Dragon Darts (smartTarget); Roar fails on Dondozo, which cannot
    // switch; Order Up raises its Attack (a plain Tatsugiri). Perish Song misses Tatsugiri; once
    // Dondozo faints to it, Tatsugiri is free.
    let sw = |team_index| SlotAction::Switch { team_index };
    let pass = SlotAction::Pass;
    check(Scenario {
        name: "regmd commander",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Tatsugiri", &["Quick Attack", "Calm Mind"]),
                    "Commander",
                ),
                mon("Dondozo", &["Order Up", "Helping Hand", "Pollen Puff"]),
                mon("Snorlax", &["Calm Mind"]),
            ],
            vec![
                sponge_with(
                    "Garchomp",
                    &["Bulldoze", "Quick Attack", "Roar", "Dragon Darts"],
                ),
                sponge_with("Snorlax", &["Helping Hand", "Quick Attack", "Perish Song"]),
                mon("Metagross", &["Iron Defense"]),
                mon("Corviknight", &["Iron Defense"]),
            ],
        ],
        script: vec![
            [doubles(pass, mv(0, 2)), doubles(mv(1, 1), mv(1, 1))],
            [doubles(pass, sw(2)), doubles(mv(2, 2), mv(0, -1))],
            [doubles(pass, mv(1, -1)), doubles(mv(0, 0), mv(2, 0))],
            [doubles(pass, mv(2, -1)), doubles(mv(3, 1), mv(1, 2))],
            [doubles(pass, mv(0, 2)), doubles(mv(1, 1), mv(1, 1))],
            [doubles(pass, mv(0, 2)), doubles(mv(1, 1), mv(1, 2))],
            [doubles(mv(0, 1), mv(0, 0)), doubles(mv(0, 0), mv(2, 0))],
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(2, 0))],
        ],
    });
}

#[test]
fn regmd_commander_starts_when_dondozo_switches_in() {
    // Dondozo switching in beside Tatsugiri sends it inside, and Tatsugiri's chosen move is
    // cancelled. The foes' moves at Tatsugiri, chosen before it went in, go at Dondozo: a
    // Stalwart user's (which tracks its original target, unless that target is commanding),
    // Snipe Shot (tracksTarget), Dragon Darts; Outrage (randomNormal) never picks Tatsugiri.
    let sw = |team_index| SlotAction::Switch { team_index };
    let pass = SlotAction::Pass;
    check(Scenario {
        name: "regmd commander switching in",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Tatsugiri", &["Quick Attack", "Calm Mind"]),
                    "Commander",
                ),
                sponge_with("Snorlax", &["Calm Mind", "Quick Attack"]),
                sponge_with("Dondozo", &["Order Up", "Quick Attack"]),
            ],
            vec![
                with_ability(
                    mon("Archaludon", &["Flash Cannon", "Iron Defense"]),
                    "Stalwart",
                ),
                mon("Garchomp", &["Snipe Shot", "Dragon Darts", "Outrage"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 1), sw(2)), doubles(mv(0, 1), mv(0, 1))],
            [doubles(pass, mv(0, 1)), doubles(mv(0, 1), mv(1, 1))],
            [doubles(pass, mv(1, 2)), doubles(mv(1, 0), mv(2, 1))],
            [doubles(pass, mv(1, 2)), doubles(mv(0, 1), mv(2, 1))],
            [doubles(pass, mv(1, 2)), doubles(mv(0, 1), mv(2, 1))],
        ],
    });
}

#[test]
fn regmd_order_up_boosts_by_the_tatsugiris_forme() {
    // A Droopy Tatsugiri switching in beside Dondozo goes inside it, and Order Up then raises
    // Defense; a Stretchy one's raises Speed.
    let sw = |team_index| SlotAction::Switch { team_index };
    let pass = SlotAction::Pass;
    for (name, forme) in [
        ("regmd commander droopy", "Tatsugiri-Droopy"),
        ("regmd commander stretchy", "Tatsugiri-Stretchy"),
    ] {
        check(Scenario {
            name,
            format: VGC,
            teams: [
                vec![
                    sponge_with("Dondozo", &["Order Up", "Quick Attack"]),
                    sponge_with("Snorlax", &["Calm Mind", "Quick Attack"]),
                    with_ability(mon(forme, &["Quick Attack"]), "Commander"),
                ],
                vec![
                    sponge_with("Garchomp", &["Calm Mind", "Quick Attack"]),
                    sponge_with("Snorlax", &["Calm Mind", "Quick Attack"]),
                ],
            ],
            script: vec![
                [doubles(mv(1, 1), sw(2)), doubles(mv(1, 1), mv(1, 2))],
                [doubles(mv(0, 1), pass), doubles(mv(1, 1), mv(1, 2))],
                [doubles(mv(0, 2), pass), doubles(mv(0, 0), mv(1, 1))],
            ],
        });
    }
}

#[test]
fn regmd_commanded_dondozo_cannot_be_moved_out() {
    // A commanded Dondozo: hit, its Eject Button stays; U-turn, Baton Pass, Chilly Reception and
    // Shed Tail do not switch it out (Baton Pass and Shed Tail fail); Whirlwind fails on it
    // (DragOut's false: Stomping Tantrum then doubles) and Dragon Tail does not drag it out.
    let pass = SlotAction::Pass;
    check(Scenario {
        name: "regmd commanded switching",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Tatsugiri", &["Quick Attack"]), "Commander"),
                holding(
                    sponge_with(
                        "Dondozo",
                        &["U-turn", "Baton Pass", "Chilly Reception", "Shed Tail"],
                    ),
                    "Eject Button",
                ),
                mon("Snorlax", &["Calm Mind"]),
            ],
            vec![
                sponge_with(
                    "Snorlax",
                    &["Calm Mind", "Quick Attack", "Whirlwind", "Stomping Tantrum"],
                ),
                mon("Garchomp", &["Dragon Tail", "Quick Attack"]),
            ],
        ],
        script: vec![
            [doubles(pass, mv(0, 1)), doubles(mv(1, 2), mv(1, 2))],
            [doubles(pass, mv(1, 0)), doubles(mv(2, 2), mv(0, 2))],
            [doubles(pass, mv(2, 0)), doubles(mv(3, 2), mv(0, 2))],
            [doubles(pass, mv(3, 0)), doubles(mv(2, 2), mv(1, 2))],
        ],
    });
}

#[test]
fn regmd_commander_switch_in_runs_before_white_herb() {
    // Commander's onAnySwitchIn (priority -2) sends Tatsugiri in as it arrives to replace a
    // fainted ally, after the Intimidate of a foe arriving with it (priority 0), and before the
    // slower Dondozo's White Herb (-2): Dondozo's Attack goes -1, then +2, and the herb stays.
    let pass = SlotAction::Pass;
    check(Scenario {
        name: "regmd commander switch-in order",
        format: VGC,
        teams: [
            vec![
                holding(
                    sponge_with("Dondozo", &["Order Up", "Calm Mind"]),
                    "White Herb",
                ),
                mon("Garchomp", &["Explosion"]),
                with_ability(mon("Tatsugiri", &["Quick Attack"]), "Commander"),
            ],
            vec![
                mon("Pikachu", &["Calm Mind"]),
                sponge_with("Snorlax", &["Calm Mind", "Quick Attack"]),
                with_ability(
                    mon("Gyarados", &["Calm Mind", "Quick Attack"]),
                    "Intimidate",
                ),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), pass), doubles(mv(1, 1), mv(1, 1))],
            [doubles(mv(0, 2), pass), doubles(mv(1, 2), mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_storm_drain_draws_and_absorbs_water_moves() {
    // Storm Drain draws Water moves (a single-target one at either foe) and takes them for +1
    // Special Attack; a Mold Breaker's Surf hits it and is not drawn.
    check(Scenario {
        name: "regmd storm drain",
        format: VGC,
        teams: [
            vec![
                mon("Vaporeon", &["Scald", "Haze"]),
                with_ability(mon("Excadrill", &["Surf", "Scald"]), "Mold Breaker"),
            ],
            vec![
                with_ability(sponge_with("Tatsugiri", &["Recover"]), "Storm Drain"),
                sponge_with("Snorlax", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(1, 2)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn regmd_tatsugirinite_mega_evolves_into_special_order() {
    // A Stretchy Tatsugiri Mega Evolves (Special Order: +1 Special Attack). The Mega has no
    // Commander, so Dondozo switching in beside it changes nothing, and Order Up raises nothing;
    // switched out and in again, it gets +1 Special Attack again.
    // A Droopy Tatsugiri choosing Mega Evolution as Dondozo switches in goes inside instead:
    // its Mega Evolution and move are cancelled, and it passes from then on.
    let sw = |team_index| SlotAction::Switch { team_index };
    check(Scenario {
        name: "regmd tatsugirinite",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    holding(
                        mon("Tatsugiri-Stretchy", &["Draco Meteor", "Calm Mind"]),
                        "Tatsugirinite",
                    ),
                    "Commander",
                ),
                sponge_with("Snorlax", &["Calm Mind"]),
                sponge_with("Dondozo", &["Order Up", "Calm Mind"]),
            ],
            vec![
                sponge_with("Corviknight", &["Iron Defense", "Quick Attack"]),
                sponge_with("Snorlax", &["Iron Defense", "Quick Attack"]),
            ],
        ],
        script: vec![
            [doubles(mega(1, 0), mv(0, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), sw(2)), doubles(mv(1, 1), mv(1, 1))],
            [doubles(mv(0, 2), mv(0, 1)), doubles(mv(1, 1), mv(1, 2))],
            [doubles(sw(1), mv(1, 0)), doubles(mv(1, 1), mv(1, 2))],
            [doubles(sw(0), mv(1, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(0, 0), mv(0, 0))],
        ],
    });
    check_legal(
        Scenario {
            name: "regmd tatsugirinite commander",
            format: VGC,
            teams: [
                vec![
                    with_ability(
                        holding(
                            mon("Tatsugiri-Droopy", &["Draco Meteor", "Calm Mind"]),
                            "Tatsugirinite",
                        ),
                        "Commander",
                    ),
                    sponge_with("Snorlax", &["Calm Mind"]),
                    sponge_with("Dondozo", &["Order Up", "Calm Mind"]),
                ],
                vec![
                    sponge_with("Garchomp", &["Iron Defense", "Quick Attack"]),
                    sponge_with("Snorlax", &["Iron Defense", "Quick Attack"]),
                ],
            ],
            script: vec![
                [doubles(mega(1, 0), sw(2)), doubles(mv(1, 1), mv(1, 1))],
                [
                    doubles(SlotAction::Pass, mv(0, 1)),
                    doubles(mv(1, 1), mv(1, 2)),
                ],
            ],
        },
        &[(0, Player::P1), (1, Player::P1)],
    );
}

#[test]
fn regmd_stalwart_moves_bypass_substitutes() {
    // The champions mod's Stalwart gives its user's moves `bypasssub`: its Flash Cannon and Yawn
    // get past a Substitute, a Sturdy Archaludon's do not. It does not infiltrate: Light Screen
    // still weakens its Flash Cannon.
    check(Scenario {
        name: "regmd stalwart substitute",
        format: VGC,
        teams: [
            vec![
                with_ability(
                    mon("Archaludon", &["Flash Cannon", "Yawn", "Iron Defense"]),
                    "Stalwart",
                ),
                with_ability(
                    mon("Archaludon", &["Flash Cannon", "Yawn", "Iron Defense"]),
                    "Sturdy",
                ),
            ],
            vec![
                sponge_with("Snorlax", &["Substitute", "Calm Mind"]),
                sponge_with("Garchomp", &["Substitute", "Light Screen"]),
            ],
        ],
        script: vec![
            [doubles(mv(2, 0), mv(2, 0)), doubles(mv(0, 0), mv(0, 0))],
            [doubles(mv(0, 1), mv(0, 2)), doubles(mv(1, 0), mv(1, 0))],
            [doubles(mv(1, 2), mv(1, 1)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn a_base_power_halved_to_zero_does_no_damage() {
    // `if (!basePower) return 0` after the BasePower event: Diggersby's and Chesnaught's Super
    // Fangs halve Typhlosion each turn, so its Dragon Energy (150 x HP / max HP, clamped to 1)
    // drops to 1 and Misty Terrain's 0.5 rounds it to 0 against grounded Diggersby: no damage, no
    // damage roll. (Sweep offset 12150, battle 32, met it with Eruption's formula.)
    let turn = |b| [doubles(mv(0, 1), mv(b, 0)), doubles(mv(0, 1), mv(0, 1))];
    check(Scenario {
        name: "base power zero",
        format: VGC,
        teams: [
            vec![
                mon("Typhlosion", &["Dragon Energy"]),
                mon("Alcremie", &["Misty Terrain", "Protect"]),
            ],
            vec![
                sponge_with("Diggersby", &["Super Fang"]),
                sponge_with("Chesnaught", &["Super Fang"]),
            ],
        ],
        script: vec![turn(0), turn(1), turn(1), turn(1), turn(1)],
    });
}

// Showdown changes between fa76963dc and 7aa073fb2 (both engines' Showdown pin moved).

#[test]
fn flash_fire_outlasts_its_ability() {
    // The champions Flash Fire (7aa073fb2) has no onEnd, and its volatile boosts Fire moves
    // whatever the holder's ability: Heatran takes Arcanine's Flamethrower, Corviknight Skill
    // Swaps Flash Fire away from it, and Heatran's Flamethrower is still 1.5x.
    check(Scenario {
        name: "flash fire skill swap",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Heatran", &["Flamethrower", "Calm Mind"]), "Flash Fire"),
                with_ability(mon("Corviknight", &["Skill Swap", "Roost"]), "Pressure"),
            ],
            vec![
                mon("Arcanine", &["Flamethrower", "Protect"]),
                sponge_with("Slowbro", &["Recover"]),
            ],
        ],
        script: vec![
            [doubles(mv(1, 0), mv(1, 0)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(1, 0), mv(0, -1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

#[test]
fn commanding_tatsugiri_is_left_out_of_the_targets() {
    // The champions getMoveTargets (7aa073fb2) leaves a commanding Tatsugiri out: Garchomp's Rock
    // Slide hits Dondozo alone (no spread penalty); Dondozo's Helping Hand and High Jump Kick at
    // Tatsugiri have no target (before, they failed and missed: High Jump Kick crashed), and its
    // Stomping Tantrum follows each; Dragon Darts hits Dondozo twice. Once Snorlax's Memento leaves Garchomp alone,
    // Dondozo's Bulldoze hits Garchomp alone (no spread penalty either).
    let pass = SlotAction::Pass;
    check_legal(
        Scenario {
            name: "regmd commander targets",
            format: VGC,
            teams: [
                vec![
                    with_ability(mon("Tatsugiri", &["Quick Attack"]), "Commander"),
                    sponge_with(
                        "Dondozo",
                        &[
                            "Helping Hand",
                            "Stomping Tantrum",
                            "High Jump Kick",
                            "Bulldoze",
                        ],
                    ),
                    mon("Snorlax", &["Calm Mind"]),
                ],
                vec![
                    sponge_with("Garchomp", &["Rock Slide", "Dragon Darts", "Calm Mind"]),
                    sponge_with("Snorlax", &["Calm Mind", "Memento"]),
                ],
            ],
            script: vec![
                [doubles(pass, mv(0, -1)), doubles(mv(0, 1), mv(0, 0))],
                [doubles(pass, mv(1, 1)), doubles(mv(2, 0), mv(0, 0))],
                [doubles(pass, mv(2, -1)), doubles(mv(1, 2), mv(0, 0))],
                [doubles(pass, mv(1, 1)), doubles(mv(2, 0), mv(0, 0))],
                [doubles(pass, mv(3, 0)), doubles(mv(2, 0), mv(1, 2))],
                [doubles(pass, mv(3, 0)), doubles(mv(0, 1), mv(0, 0))],
            ],
        },
        &[(0, Player::P1), (2, Player::P1)],
    );
}

#[test]
fn order_up_needs_its_tatsugiri_active() {
    // The champions Order Up (7aa073fb2) boosts only while the Tatsugiri inside is active: a
    // level 1 Tatsugiri commanding Dondozo poisons itself with its Toxic Orb and faints at the
    // end of turn 6; Order Up raised Dondozo's Attack before, and raises nothing after.
    let pass = SlotAction::Pass;
    let order_up = doubles(SlotAction::Pass, mv(0, 1));
    let foes = doubles(mv(0, 0), mv(0, 0));
    let mut script = vec![[order_up, foes]];
    script.extend((0..5).map(|_| [doubles(pass, mv(1, 0)), foes]));
    script.extend((0..2).map(|_| [doubles(mv(0, 1), mv(0, 1)), foes]));
    check(Scenario {
        name: "regmd order up fainted tatsugiri",
        format: VGC,
        teams: [
            vec![
                PokemonSet {
                    level: 1,
                    ..holding(
                        with_ability(mon("Tatsugiri", &["Quick Attack"]), "Commander"),
                        "Toxic Orb",
                    )
                },
                sponge_with("Dondozo", &["Order Up", "Calm Mind"]),
                mon("Snorlax", &["Calm Mind"]),
            ],
            vec![
                sponge_with("Garchomp", &["Calm Mind"]),
                sponge_with("Snorlax", &["Calm Mind"]),
            ],
        ],
        script,
    });
}

#[test]
fn octolock_ends_when_its_user_is_revived_in_place() {
    // Octolock's onResidual ends it when its source is not `isActive`: Garchomp's Dragon Claw
    // and Corviknight's Seismic Toss knock out the Octolock user, the slower Mawile's Revival
    // Blessing brings it back in its own position (no one else to send in; it switches in after
    // the residual), and at the residual Corviknight's Octolock ends instead of lowering its
    // defenses again (found by a sweep at the new pin, offset 14100, with Reg M-D's mechanics
    // favoured).
    check(Scenario {
        name: "octolock revived source",
        format: VGC,
        teams: [
            vec![
                mon("Garchomp", &["Dragon Claw"]),
                sponge_with("Corviknight", &["Seismic Toss", "Calm Mind"]),
            ],
            vec![
                mon("Sceptile", &["Octolock", "Calm Mind"]),
                PokemonSet {
                    nature: "Brave".into(),
                    ..mon("Mawile", &["Revival Blessing", "Calm Mind"])
                },
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(0, 2), mv(1, 0))],
            [doubles(mv(0, 1), mv(0, 1)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(1, 0), mv(1, 0))],
        ],
    });
}

#[test]
fn a_fling_user_knocked_out_before_the_update_keeps_its_item() {
    // Weavile's +2 Fling knocks out Vivillon, whose Innards Out knocks Weavile out in turn
    // before fling's onUpdate: setItem('') refuses at 0 HP, so Weavile keeps its Iron Ball
    // (as engine-all found first; met by a sweep at the new pin, offset 16200, BSS battle
    // 66).
    check(Scenario {
        name: "fling user fainted keeps its item",
        format: BSS,
        teams: [
            vec![
                holding(mon("Weavile", &["Fling", "Swords Dance"]), "Iron Ball"),
                mon("Snorlax", &["Calm Mind"]),
            ],
            vec![
                with_ability(mon("Vivillon", &["Calm Mind"]), "Innards Out"),
                mon("Snorlax", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [singles(mv(1, 0)), singles(mv(0, 0))],
            [singles(mv(0, 0)), singles(mv(0, 0))],
        ],
    });
}

#[test]
fn levels_outside_fifty_play_as_showdown_plays_them() {
    // The simulator plays any level (the validator's Adjust Level Down = 50 is not
    // the battle's); a level of 0 is the driver's default, 50. Seismic Toss and Night Shade deal
    // the user's level; the damage formula and Champions' stats read it too.
    let at = |mut set: PokemonSet, level: u8| {
        set.level = level;
        set
    };
    check(Scenario {
        name: "levels 0 1 100 255",
        format: VGC,
        teams: [
            vec![
                at(mon("Annihilape", &["Seismic Toss", "Close Combat"]), 0),
                at(mon("Dragapult", &["Night Shade", "Dragon Darts"]), 1),
            ],
            vec![
                at(mon("Snorlax", &["Body Slam", "Seismic Toss"]), 100),
                at(mon("Gengar", &["Night Shade", "Shadow Ball"]), 255),
            ],
        ],
        script: (0..4)
            .map(|i| {
                [
                    doubles(mv(i % 2, 1), mv(i % 2, 2)),
                    doubles(mv(i % 2, 1), mv(i % 2, 2)),
                ]
            })
            .collect(),
    });
}

#[test]
fn regmd_heatran_latias_latios_and_regieleki_moves() {
    // The Reg M-D mechanics no scenario named: Heatran-Mega's
    // Water Compaction (Surf, a spread move, hits it), Magma Storm and Thunder Cage (partial
    // trapping), Luster Purge's Special Defense drop, Latias-Mega and Latios-Mega.
    let mega = |index: u8, target: i8| SlotAction::Move {
        index,
        target,
        gimmick: Gimmick::Mega,
    };
    let bulky = |mut set: PokemonSet| {
        set.stat_points = Stats::from_array([32, 0, 2, 0, 32, 0]);
        set
    };
    // Both of P1's attacks into Latias (resisting each); Surf hits Heatran-Mega and Regieleki,
    // Thunder Cage traps Latios.
    let mut script = vec![[doubles(mega(0, 1), mv(0, 1)), doubles(mega(0, 0), mv(0, 2))]];
    script.extend((0..4).map(|i| {
        [
            doubles(mv(i % 2, 1), mv(0, 1)),
            doubles(mv(0, 0), mv(i % 2, 2)),
        ]
    }));
    check(Scenario {
        name: "regmd heatran latias regieleki",
        format: VGC,
        teams: [
            vec![
                bulky(holding(
                    mon("Heatran", &["Magma Storm", "Protect"]),
                    "Heatranite",
                )),
                bulky(mon("Latios", &["Luster Purge", "Protect"])),
            ],
            vec![
                bulky(holding(mon("Latias", &["Surf", "Calm Mind"]), "Latiasite")),
                bulky(mon("Regieleki", &["Thunder Cage", "Protect"])),
            ],
        ],
        script,
    });
    check(Scenario {
        name: "regmd latios mega luster purge",
        format: BSS,
        teams: [
            vec![holding(mon("Latios", &["Luster Purge"]), "Latiosite")],
            vec![
                mon("Regieleki", &["Thunder Cage"]),
                mon("Snorlax", &["Rest"]),
            ],
        ],
        script: std::iter::once([singles(mega(0, 0)), singles(mv(0, 0))])
            .chain((0..4).map(|_| [singles(mv(0, 0)), singles(mv(0, 0))]))
            .collect(),
    });
}

#[test]
fn an_instructed_move_the_target_does_not_know_runs_before_move_then_fails() {
    // Sweep offset 307950 (singles Min, battle 60): Instruct on a Pokémon whose
    // last move came from Copycat (it does not know it) still queues that move (the PP check is
    // only for a known move). A called move becomes `lastMove` when a lock carries it on: Raging
    // Fury (the one rampage move without `failinstruct`). While the lock lasts the instructed
    // Raging Fury goes on, spending nothing; after it, runMove's BeforeMove runs (the fatigue
    // confusion counts down and may hit) and deductPP, finding no slot, stops it ("cant nopp").
    // The engine's Instruct did nothing.
    let mut script = vec![[doubles(mv(0, 0), mv(1, 0)), doubles(mv(0, 1), mv(1, 0))]];
    script.extend((0..6).map(|_| [doubles(mv(0, 0), mv(0, -1)), doubles(mv(0, 1), mv(1, 0))]));
    check(Scenario {
        name: "instruct called move",
        format: VGC,
        teams: [
            vec![
                mon("Heatran", &["Copycat", "Calm Mind"]),
                mon("Dragapult", &["Instruct", "Calm Mind"]),
            ],
            vec![
                mon("Jolteon", &["Raging Fury", "Calm Mind"]),
                mon("Snorlax", &["Body Slam", "Calm Mind"]),
            ],
        ],
        script,
    });
}

#[test]
fn terrain_pulse_reads_the_grounding_before_libero_changes_the_type() {
    // Sweep offsets 309300 and 319350: Terrain Pulse's onModifyType and
    // onModifyMove read isGrounded before Libero's onPrepareHit makes a Flying user pure Normal:
    // the first Terrain Pulse is a 50-power Normal move; the next, from a now grounded Normal
    // Vivillon, a 100-power Psychic one. The engine doubled the first.
    check(Scenario {
        name: "terrain pulse libero",
        format: VGC,
        teams: [
            vec![
                with_ability(mon("Indeedee-F", &["Protect"]), "Psychic Surge"),
                with_ability(mon("Vivillon", &["Terrain Pulse"]), "Libero"),
            ],
            vec![
                mon("Snorlax", &["Calm Mind"]),
                mon("Garchomp", &["Calm Mind"]),
            ],
        ],
        script: repeat_doubles(3, [mv(0, 0), mv(0, 1)], [mv(0, 0), mv(0, 0)]),
    });
}

#[test]
fn sucker_punch_fails_into_an_encored_recharge_turn() {
    // Sweep offset 318750 (sample teams, battle 133): Champions' Encore changes a
    // recharging Sylveon's queued action into the Hyper Beam it encored, and Sucker Punch's onTry
    // fails only by `target.volatiles['mustrecharge']`. The engine's Sucker Punch hit.
    check(Scenario {
        name: "sucker punch encored recharge",
        format: VGC,
        teams: [
            vec![
                mon("Sylveon", &["Hyper Beam", "Protect"]),
                mon("Kingambit", &["Sucker Punch", "Protect"]),
            ],
            vec![
                with_ability(mon("Whimsicott", &["Encore", "Protect"]), "Prankster"),
                mon("Snorlax", &["Calm Mind"]),
            ],
        ],
        script: vec![
            [doubles(mv(0, 2), mv(1, 0)), doubles(mv(1, 0), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, -1)), doubles(mv(0, 1), mv(0, 0))],
            [doubles(mv(0, 2), mv(0, -1)), doubles(mv(1, 0), mv(0, 0))],
        ],
    });
}

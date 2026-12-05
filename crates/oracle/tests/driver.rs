//! Checks the Rust side can drive Showdown and read its dumps and decisions.

use poke_lockstep_api::choice::Gimmick;
use poke_lockstep_api::{BattleSetup, ChanceMode, Choice, Decision, PokemonSet, SlotAction};

fn set(species: &str, ability: &str, moves: &[&str]) -> PokemonSet {
    PokemonSet {
        species: species.into(),
        item: None,
        ability: ability.into(),
        moves: moves.iter().map(|m| m.to_string()).collect(),
        nature: "Hardy".into(),
        stat_points: Default::default(),
        level: 50,
        gender: None,
        extra: Default::default(),
    }
}

fn setup() -> BattleSetup {
    let team = vec![
        set("Garchomp", "Rough Skin", &["Dragon Claw"]),
        set("Gyarados", "Intimidate", &["Waterfall"]),
        set("Sylveon", "Pixilate", &["Moonblast"]),
        set("Incineroar", "Blaze", &["Knock Off"]),
    ];
    BattleSetup {
        format: poke_lockstep_sleek::FORMAT.into(),
        chance: ChanceMode::Min,
        teams: [team.clone(), team],
    }
}

fn attack(target: i8) -> SlotAction {
    SlotAction::Move {
        index: 0,
        target,
        gimmick: Gimmick::None,
    }
}

#[test]
fn runs_a_turn_and_reads_dumps_and_decisions() {
    let order = Choice::team(&[0, 1, 2, 3]);
    let turn = Choice::Slots([attack(2), attack(1)]);
    let choices = [[Some(order), Some(order)], [Some(turn), Some(turn)]];
    let run = poke_lockstep_oracle::run(&setup(), &choices).unwrap();

    assert_eq!(run.error, None);
    assert_eq!(run.decisions[0], Decision::TeamPreview);
    assert_eq!(run.decisions[1], Decision::Turn);
    assert_eq!(run.dumps.len(), 3);
    let p2_gyarados = &run.dumps[2].sides[1].pokemon[&1];
    assert_eq!(p2_gyarados.species, "gyarados");
    assert!(
        p2_gyarados.hp < p2_gyarados.max_hp,
        "Dragon Claw should have hit"
    );
}

#[test]
fn reports_a_rejected_choice() {
    let order = Choice::team(&[0, 1, 2, 3]);
    let bad = Choice::Slots([
        SlotAction::Move {
            index: 3,
            target: 1,
            gimmick: Gimmick::None,
        },
        attack(1),
    ]);
    let choices = [[Some(order), Some(order)], [Some(bad), Some(bad)]];
    let run = poke_lockstep_oracle::run(&setup(), &choices).unwrap();
    assert!(run.error.unwrap().contains("rejected"));
    assert_eq!(run.dumps.len(), 2);
}

#[test]
fn batch_runs_match_single_runs() {
    let order = Choice::team(&[0, 1, 2, 3]);
    let turn = Choice::Slots([attack(2), attack(1)]);
    let choices = vec![[Some(order), Some(order)], [Some(turn), Some(turn)]];
    let single = poke_lockstep_oracle::run(&setup(), &choices).unwrap();
    let job = poke_lockstep_oracle::Job {
        setup: setup(),
        choices,
    };
    let batch = poke_lockstep_oracle::run_batch(&[job.clone(), job]).unwrap();
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0], single);
    assert_eq!(batch[1], single);
}

#[test]
fn cached_runs_match_fresh_ones() {
    // A cold cache runs the battles; a warm one returns the same results without Showdown; an
    // entry whose stored input does not match (as after a hash collision) is not used.
    let order = Choice::team(&[0, 1, 2, 3]);
    let job = |target| poke_lockstep_oracle::Job {
        setup: setup(),
        choices: vec![
            [Some(order), Some(order)],
            [
                Some(Choice::Slots([attack(target), attack(1)])),
                Some(Choice::Slots([attack(2), attack(1)])),
            ],
        ],
    };
    let jobs = [job(1), job(2)];
    let fresh = poke_lockstep_oracle::run_batch(&jobs).unwrap();
    assert_ne!(fresh[0], fresh[1], "the swap below must be noticed");
    let dir = std::env::temp_dir().join(format!("oracle-cache-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        poke_lockstep_oracle::run_batch_cached_in(&dir, &jobs).unwrap(),
        fresh
    );
    // One results directory (for this oracle's stamp) holding one entry per battle.
    let results: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(results.len(), 1);
    let entries: Vec<_> = std::fs::read_dir(results[0].path())
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        poke_lockstep_oracle::run_batch_cached_in(&dir, &jobs).unwrap(),
        fresh
    );
    // Swap the two entries' contents: each now holds the other battle's input and result.
    let (a, b) = (entries[0].path(), entries[1].path());
    let (text_a, text_b) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    std::fs::write(&a, text_b).unwrap();
    std::fs::write(&b, text_a).unwrap();
    assert_eq!(
        poke_lockstep_oracle::run_batch_cached_in(&dir, &jobs).unwrap(),
        fresh
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn battles_matching_their_digest_skip_showdown() {
    // The first call runs everything; a battle whose engine digest matches Showdown's earlier
    // run is skipped (None); one that differs runs again and is returned in full.
    let order = Choice::team(&[0, 1, 2, 3]);
    let job = |target| poke_lockstep_oracle::Job {
        setup: setup(),
        choices: vec![
            [Some(order), Some(order)],
            [
                Some(Choice::Slots([attack(target), attack(1)])),
                Some(Choice::Slots([attack(2), attack(1)])),
            ],
        ],
    };
    let jobs = [job(1), job(2)];
    let fresh = poke_lockstep_oracle::run_batch(&jobs).unwrap();
    let matching: Vec<u128> = fresh
        .iter()
        .map(poke_lockstep_oracle::Digest::of_run)
        .collect();
    let dir = std::env::temp_dir().join(format!("oracle-digest-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let run = |digests: &[u128]| {
        poke_lockstep_oracle::run_batch_unless_matched_in(&dir, "test", &jobs, digests).unwrap()
    };
    assert_eq!(
        run(&matching),
        [Some(fresh[0].clone()), Some(fresh[1].clone())]
    );
    assert_eq!(run(&matching), [None, None]);
    assert_eq!(
        run(&[matching[0], matching[1] ^ 1]),
        [None, Some(fresh[1].clone())]
    );
    assert_eq!(run(&matching), [None, None]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn random_teams_come_from_showdowns_generator_by_seed() {
    let job = |format: &str, seed| poke_lockstep_oracle::RandomTeamJob {
        format: format.into(),
        seed,
    };
    let jobs = [
        job("gen9randombattle", [1, 2, 3, 4]),
        job("gen9randombattle", [1, 2, 3, 4]),
        job("gen9randombattle", [4, 3, 2, 1]),
        job("gen1randombattle", [1, 2, 3, 4]),
    ];
    let teams = poke_lockstep_oracle::random_teams(&jobs).unwrap();
    assert!(teams.iter().all(|t| t.len() == 6));
    assert_eq!(teams[0], teams[1]);
    assert_ne!(teams[0], teams[2]);
    // Random Battle levels its sets by strength rather than playing at 50 or 100.
    assert!(teams[0].iter().any(|s| s.level != 100 && s.level != 50));
}

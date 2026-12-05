//! The sample teams against Showdown: its validator accepts every one, and reading a paste with
//! our parser and `teams::validated` gives exactly the team Showdown's own import and validator
//! give, so a battle between them starts as Showdown's would.

use poke_lockstep_oracle::{TeamInput, ValidateJob};
use poke_lockstep_sleek::teams::{TeamSplit, sample_teams, teams_dir};

const VGC: &str = poke_lockstep_sleek::FORMAT;

#[test]
fn sample_teams_read_as_showdown_reads_them() {
    #[allow(unused_mut)]
    let mut teams = sample_teams(TeamSplit::All);
    let mut jobs = Vec::new();
    for team in &teams {
        let path = teams_dir().join("pastes").join(format!("{}.txt", team.id));
        let text = std::fs::read_to_string(path).expect("committed paste");
        jobs.push(ValidateJob {
            format: VGC.into(),
            team: TeamInput::Text(text),
        });
        jobs.push(ValidateJob {
            format: VGC.into(),
            team: TeamInput::Team(team.sets.clone()),
        });
    }
    let results = poke_lockstep_oracle::validate(&jobs).expect("Showdown runs");
    let mut failures = Vec::new();
    for (team, pair) in teams.iter().zip(results.chunks(2)) {
        for (what, result) in [("Showdown's import", &pair[0]), ("our sets", &pair[1])] {
            if let Some(problems) = &result.problems {
                failures.push(format!("{} ({what}): refused: {problems:?}", team.id));
            }
            for (ours, theirs) in team.sets.iter().zip(&result.team) {
                if ours != theirs {
                    failures.push(format!(
                        "{} ({what}): ours {ours:?}\n    Showdown's {theirs:?}",
                        team.id
                    ));
                }
            }
            if team.sets.len() != result.team.len() {
                failures.push(format!("{} ({what}): team sizes differ", team.id));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

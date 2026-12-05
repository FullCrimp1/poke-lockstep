//! The Showdown driver's battle format, for any engine: a [`Job`] (a setup and its choices) in, a
//! [`Run`] (a state dump and decision after every step) out.
//!
//! `tools/showdown-driver/driver.js` reads and writes exactly these shapes, so [`play`] gives an
//! engine's answer to the same question the driver puts to Showdown, and [`first_run_difference`]
//! compares two answers, from any engines, dump by dump.

use serde::{Deserialize, Serialize};

use crate::dump::{Difference, first_difference};
use crate::{Battle, BattleSetup, Choice, Decision, StateDump};

/// One battle to run: a setup and the choices for each decision point, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub setup: BattleSetup,
    /// One pair per decision point: player 1's choice, then player 2's; `None` for a player the
    /// decision does not need.
    pub choices: Vec<[Option<Choice>; 2]>,
}

/// What an engine produced for one [`Job`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// The state before any choice, then after each applied pair of choices.
    pub dumps: Vec<StateDump>,
    /// The decision the battle was waiting for at each dump.
    pub decisions: Vec<Decision>,
    /// Set if a choice was rejected (or the setup was); everything before it is still reported.
    /// The text is the engine's own: compare whether it is set, not what it says.
    pub error: Option<String>,
}

/// Plays `job` in engine `B` as the Showdown driver plays it in Showdown: stops at the first
/// rejected choice, at a choice given after the battle ended, or when a needed player has no
/// choice, and reports it in [`Run::error`]. A rejected setup gives no dumps and the error.
pub fn play<B: Battle>(job: &Job) -> Run {
    let mut battle = match B::new(&job.setup) {
        Ok(battle) => battle,
        Err(e) => {
            return Run {
                dumps: Vec::new(),
                decisions: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };
    let mut run = Run {
        dumps: vec![battle.dump()],
        decisions: vec![battle.decision()],
        error: None,
    };
    for pair in &job.choices {
        let decision = battle.decision();
        if decision.is_ended() {
            run.error = Some("choices given after the battle ended".into());
            break;
        }
        if let Some(player) = crate::Player::BOTH
            .into_iter()
            .find(|&p| decision.needs(p) && pair[p.index()].is_none())
        {
            run.error = Some(format!("{player:?} is needed but made no choice"));
            break;
        }
        if let Err(e) = battle.apply([pair[0].as_ref(), pair[1].as_ref()]) {
            run.error = Some(e.to_string());
            break;
        }
        run.dumps.push(battle.dump());
        run.decisions.push(battle.decision());
    }
    run
}

/// The driver's input as JSON text (`{"setup", "choices"}`, or `{"batch": [...]}` of those)
/// played in engine `B`, and the driver's output for it (a [`Run`], or `{"results": [...]}`).
pub fn play_json<B: Battle>(input: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Batch {
        batch: Vec<Job>,
    }
    #[derive(Serialize)]
    struct Results {
        results: Vec<Run>,
    }
    // Not an untagged enum: serde's untagged buffering cannot read the dumps' numeric map keys.
    let out = if is_batch(input, "batch")? {
        let input: Batch = serde_json::from_str(input).map_err(|e| format!("not a batch: {e}"))?;
        serde_json::to_string(&Results {
            results: input.batch.iter().map(play::<B>).collect(),
        })
    } else {
        let job: Job = serde_json::from_str(input).map_err(|e| format!("not a battle job: {e}"))?;
        serde_json::to_string(&play::<B>(&job))
    };
    Ok(out.expect("runs serialize"))
}

/// The driver's output as JSON text, a [`Run`] or `{"results": [...]}`, as a list of runs.
pub fn runs_from_json(output: &str) -> Result<Vec<Run>, String> {
    #[derive(Deserialize)]
    struct Results {
        results: Vec<Run>,
    }
    if is_batch(output, "results")? {
        let out: Results =
            serde_json::from_str(output).map_err(|e| format!("not a batch of runs: {e}"))?;
        Ok(out.results)
    } else {
        Ok(vec![
            serde_json::from_str(output).map_err(|e| format!("not a run: {e}"))?,
        ])
    }
}

/// Whether the JSON object in `text` has the member `key` (a batch).
fn is_batch(text: &str, key: &str) -> Result<bool, String> {
    #[derive(Deserialize)]
    struct Keys(std::collections::HashMap<String, serde::de::IgnoredAny>);
    let keys: Keys = serde_json::from_str(text).map_err(|e| format!("not a JSON object: {e}"))?;
    Ok(keys.0.contains_key(key))
}

/// Where two runs of one job first disagree.
#[derive(Debug, Clone, PartialEq)]
pub enum RunDifference {
    /// The dumps after step `step` differ (step 0 is the state before any choice).
    Dump { step: usize, difference: Difference },
    /// The decisions after step `step` differ.
    Decision {
        step: usize,
        left: Decision,
        right: Decision,
    },
    /// One run stopped (an error, or fewer steps) where the other went on: `left` and `right`
    /// are each run's number of dumps and whether it reported an error.
    Length {
        left: (usize, bool),
        right: (usize, bool),
    },
}

impl std::fmt::Display for RunDifference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunDifference::Dump { step, difference } => write!(f, "step {step}: {difference}"),
            RunDifference::Decision { step, left, right } => {
                write!(f, "step {step}: decision {left:?} != {right:?}")
            }
            RunDifference::Length { left, right } => write!(
                f,
                "one run stopped early: {} dumps{} != {} dumps{}",
                left.0,
                if left.1 { " and an error" } else { "" },
                right.0,
                if right.1 { " and an error" } else { "" },
            ),
        }
    }
}

/// Compares two runs of the same job step by step and returns the first difference: a dump field
/// (by [`first_difference`], skipping the `ignore` paths), a decision, or one run stopping where
/// the other did not. Error texts are not compared, only whether each run has one.
pub fn first_run_difference(left: &Run, right: &Run, ignore: &[&str]) -> Option<RunDifference> {
    let steps = left.dumps.len().min(right.dumps.len());
    for step in 0..steps {
        if let Some(difference) = first_difference(&left.dumps[step], &right.dumps[step], ignore) {
            return Some(RunDifference::Dump { step, difference });
        }
        let (l, r) = (left.decisions.get(step), right.decisions.get(step));
        if l != r
            && let (Some(&left), Some(&right)) = (l, r)
        {
            return Some(RunDifference::Decision { step, left, right });
        }
    }
    let shape = |run: &Run| (run.dumps.len(), run.error.is_some());
    if shape(left) != shape(right) {
        return Some(RunDifference::Length {
            left: shape(left),
            right: shape(right),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_and_run_json_match_the_driver() {
        // tools/showdown-driver/driver.js reads and writes these shapes.
        let job: Job = serde_json::from_str(
            r#"{"setup":{"format":"gen9customgame","chance":{"mode":"min"},"teams":[[],[]]},
                "choices":[[{"team":[1,0]},null],[{"slots":[{"move":{"index":0,"target":1,"gimmick":"tera"}},"pass"]},{"slots":[{"switch":{"team_index":2}},"pass"]}]]}"#,
        )
        .unwrap();
        assert_eq!(job.choices.len(), 2);
        assert_eq!(job.choices[0][0], Some(Choice::team(&[1, 0])));
        let run: Run = serde_json::from_str(
            r#"{"dumps":[],"decisions":["team_preview","turn",{"switch":{"p1":true,"p2":false}},{"ended":{"winner":"p2"}},{"ended":{"winner":null}}],"error":null}"#,
        )
        .unwrap();
        assert_eq!(
            run.decisions,
            vec![
                Decision::TeamPreview,
                Decision::Turn,
                Decision::Switch {
                    p1: true,
                    p2: false
                },
                Decision::Ended {
                    winner: Some(crate::Player::P2)
                },
                Decision::Ended { winner: None },
            ]
        );
    }

    #[test]
    fn runs_differ_by_length_and_error_but_not_by_error_text() {
        let a = Run {
            dumps: Vec::new(),
            decisions: Vec::new(),
            error: Some("rejected".into()),
        };
        let mut b = a.clone();
        b.error = Some("said otherwise".into());
        assert_eq!(first_run_difference(&a, &b, &[]), None);
        b.error = None;
        assert_eq!(
            first_run_difference(&a, &b, &[]),
            Some(RunDifference::Length {
                left: (0, true),
                right: (0, false)
            })
        );
    }
}

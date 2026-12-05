//! Lists the moves the engine cannot simulate yet, grouped by reason, with the number of species
//! that can learn each in the format (a rough measure of how much it matters), and counts the
//! supported items.

use std::collections::BTreeMap;

use poke_lockstep_sleek::dex::Dex;
use poke_lockstep_sleek::support::{is_supported_item, unsupported_reason};

fn main() {
    let dex = Dex::get();
    let learners = learner_counts();
    let mut by_reason: BTreeMap<String, Vec<(usize, &str)>> = BTreeMap::new();
    let mut supported = 0;
    for m in &dex.moves {
        match unsupported_reason(m) {
            None => supported += 1,
            Some(reason) => by_reason.entry(reason).or_default().push((
                learners.get(m.id.as_str()).copied().unwrap_or(0),
                m.name.as_str(),
            )),
        }
    }
    println!("{supported} of {} moves supported", dex.moves.len());
    let items = dex.items.iter().filter(|i| is_supported_item(i)).count();
    println!("{items} of {} items supported\n", dex.items.len());
    let mut groups: Vec<_> = by_reason.into_iter().collect();
    groups.sort_by_key(|(_, moves)| std::cmp::Reverse(moves.iter().map(|m| m.0).sum::<usize>()));
    for (reason, mut moves) in groups {
        moves.sort_by(|a, b| b.cmp(a));
        let list: Vec<String> = moves
            .iter()
            .map(|(n, name)| format!("{name} ({n})"))
            .collect();
        println!("{reason}: {}", list.join(", "));
    }
}

/// Species per move, from the format's learnsets.
fn learner_counts() -> BTreeMap<String, usize> {
    let path = format!(
        "{}/{}",
        env!("CARGO_MANIFEST_DIR"),
        poke_lockstep_sleek::LEARNSETS_PATH
    );
    let text = std::fs::read_to_string(path).expect("learnsets exported");
    let learnsets: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    let mut counts = BTreeMap::new();
    for moves in learnsets["learnsets"]
        .as_object()
        .expect("by species")
        .values()
    {
        for id in moves.as_array().expect("move ids") {
            *counts
                .entry(id.as_str().expect("an id").to_string())
                .or_insert(0) += 1;
        }
    }
    counts
}

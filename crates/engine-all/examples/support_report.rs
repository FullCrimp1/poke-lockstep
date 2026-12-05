//! Lists the moves the engine cannot simulate yet, grouped by reason, with the number of species
//! that can learn each in the format (a rough measure of how much it matters), and counts the
//! supported items.
//!
//!     cargo run -p poke-lockstep --example support_report [-- --mod <mod>] [--json]
//!
//! Without `--mod`, the Reg M-C pool. With it, a mod's whole dex (data/all/<mod>.json), and the
//! abilities and items it has that the engine refuses too. `--json` prints the unsupported and
//! supported ids instead, for other tools to read.

use std::collections::BTreeMap;

use poke_lockstep::battle::Ability;
use poke_lockstep::dex::{Dex, to_id};
use poke_lockstep::support::{is_supported_ability_in, is_supported_item, unsupported_reason_in};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let module = args
        .iter()
        .position(|a| a == "--mod")
        .map(|i| args.get(i + 1).expect("--mod <mod>").as_str());
    let dex = match module {
        Some(m) => Dex::for_mod(m).unwrap_or_else(|| panic!("no data for mod {m}")),
        None => Dex::champions(),
    };
    let ability_ok = |name: &str| {
        Ability::from_id(&to_id(name)).is_some_and(|a| is_supported_ability_in(dex, a))
    };
    if args.iter().any(|a| a == "--json") {
        let (moves_ok, moves_not): (Vec<_>, Vec<_>) = dex
            .moves
            .iter()
            .partition(|m| unsupported_reason_in(dex, m).is_none());
        let (abilities_ok, abilities_not): (Vec<_>, Vec<_>) =
            dex.abilities.iter().partition(|a| ability_ok(&a.name));
        let (items_ok, items_not): (Vec<_>, Vec<_>) =
            dex.items.iter().partition(|i| is_supported_item(dex, i));
        let ids = |list: Vec<&String>| serde_json::json!(list);
        let report = serde_json::json!({
            "unsupported": {
                "moves": moves_not.iter().map(|m| serde_json::json!({
                    "id": m.id, "reason": unsupported_reason_in(dex, m),
                })).collect::<Vec<_>>(),
                "abilities": ids(abilities_not.iter().map(|a| &a.id).collect()),
                "items": ids(items_not.iter().map(|i| &i.id).collect()),
            },
            "supported": {
                "moves": ids(moves_ok.iter().map(|m| &m.id).collect()),
                "abilities": ids(abilities_ok.iter().map(|a| &a.id).collect()),
                "items": ids(items_ok.iter().map(|i| &i.id).collect()),
            },
        });
        println!("{report}");
        return;
    }
    let learners = learner_counts(module);
    let mut by_reason: BTreeMap<String, Vec<(usize, &str)>> = BTreeMap::new();
    let mut supported = 0;
    for m in &dex.moves {
        match unsupported_reason_in(dex, m) {
            None => supported += 1,
            Some(reason) => by_reason.entry(reason).or_default().push((
                learners.get(m.id.as_str()).copied().unwrap_or(0),
                m.name.as_str(),
            )),
        }
    }
    println!("{supported} of {} moves supported", dex.moves.len());
    let items = dex
        .items
        .iter()
        .filter(|i| is_supported_item(dex, i))
        .count();
    println!("{items} of {} items supported", dex.items.len());
    let abilities = dex.abilities.iter().filter(|a| ability_ok(&a.name)).count();
    println!(
        "{abilities} of {} abilities supported\n",
        dex.abilities.len()
    );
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
    if module.is_some() {
        let names = |list: Vec<&str>| list.join(", ");
        let not_abilities = dex.abilities.iter().filter(|a| !ability_ok(&a.name));
        println!(
            "\nabilities: {}",
            names(not_abilities.map(|a| a.name.as_str()).collect())
        );
        let not_items = dex.items.iter().filter(|i| !is_supported_item(dex, i));
        println!(
            "\nitems: {}",
            names(not_items.map(|i| i.name.as_str()).collect())
        );
    }
}

/// Species per move, from the format's (or the mod's) learnsets.
fn learner_counts(module: Option<&str>) -> BTreeMap<String, usize> {
    let path = match module {
        Some(m) => format!("{}/data/all/{m}.learnsets.json", env!("CARGO_MANIFEST_DIR")),
        None => concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/data/all/gen9championsvgc2026regmc.learnsets.json"
        )
        .to_string(),
    };
    let text = std::fs::read_to_string(&path).expect("learnsets exported");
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

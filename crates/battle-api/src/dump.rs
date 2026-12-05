//! The shared state snapshot written by every engine, and the comparison between two snapshots.
//!
//! Each engine and the Showdown driver write a [`StateDump`] after every decision point. The
//! comparison reports the first field that differs. Anything an engine does not model yet is
//! excluded from a comparison explicitly, by path, never by loosening the format.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bumped whenever the format changes; dumps of different versions never compare equal.
pub const DUMP_VERSION: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateDump {
    pub version: u32,
    /// Showdown's turn counter: 0 during team preview, 1 for the first turn.
    pub turn: u32,
    pub sides: [SideDump; 2],
    pub field: FieldDump,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideDump {
    /// Every Pokémon brought to the battle, by its index in the submitted team.
    pub pokemon: BTreeMap<u8, PokemonDump>,
    /// For each active slot (left first), the team index of the Pokémon in it.
    pub active: Vec<Option<u8>>,
    /// Side conditions (Tailwind, Reflect, ...) by Showdown id, with turns remaining where the
    /// condition has a duration, else the layers of a hazard (0 for Stealth Rock and Sticky Web).
    pub conditions: BTreeMap<String, Option<u8>>,
    /// For each active position, its slot conditions (Wish, Healing Wish, ...) by Showdown id,
    /// each with the integer fields of its effect state.
    #[serde(default)]
    pub slot_conditions: Vec<BTreeMap<String, BTreeMap<String, i32>>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PokemonDump {
    /// Showdown species id of the current forme, for example `charizardmegay`.
    pub species: String,
    pub hp: u16,
    pub max_hp: u16,
    /// Showdown status id (`brn`, `par`, `slp`, `frz`, `psn`, `tox`, or `fnt` once fainted), if any.
    pub status: Option<String>,
    /// The status's hidden counters, from Showdown's `statusState`: `time` and `startTime` for
    /// sleep and freeze, `stage` for toxic. Empty with no status or once fainted.
    #[serde(default)]
    pub status_state: BTreeMap<String, i32>,
    /// Non-zero stat stages only, by Showdown stat id.
    pub boosts: BTreeMap<String, i8>,
    /// Volatile conditions by Showdown id, each with the integer fields of its Showdown effect
    /// state (for example `time` for confusion, `duration` for flinch).
    pub volatiles: BTreeMap<String, BTreeMap<String, i32>>,
    /// The volatiles' ids in the order they were added (Showdown's `volatiles` object keeps
    /// insertion order, and every event gathers their handlers in it).
    #[serde(default)]
    pub volatile_order: Vec<String>,
    /// Remaining PP of each move slot. Signed: a gen 1 Custom Game's PP goes below 0 (its
    /// Math.trunc keeps the cartridge's underflow from wrapping to 63).
    pub pp: Vec<i16>,
    pub item: Option<String>,
    pub ability: String,
    /// Whether it can still Mega Evolve (Showdown's `canMegaEvo`; no Pokémon on a side can once
    /// one has).
    #[serde(default)]
    pub can_mega_evo: bool,
    /// The type it has Terastallized into (`terastallized`), in gen 9; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terastallized: Option<String>,
    /// Whether it can still Terastallize (`canTerastallize`); absent when it cannot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_terastallize: bool,
    /// Gen 1's `modifiedStats` (the stats with stages and the paralysis and burn drops applied),
    /// by Showdown stat id; absent in later gens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_stats: Option<BTreeMap<String, u16>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDump {
    pub weather: Option<String>,
    pub terrain: Option<String>,
    /// Field conditions (Trick Room, ...) by Showdown id, with turns remaining where the
    /// condition has a duration.
    pub pseudo_weather: BTreeMap<String, Option<u8>>,
}

/// The first place two dumps disagree.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    /// Slash-separated path, for example `sides/1/pokemon/3/hp`.
    pub path: String,
    pub left: Value,
    pub right: Value,
}

impl std::fmt::Display for Difference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} != {}", self.path, self.left, self.right)
    }
}

/// Compares two dumps and returns the first difference, ignoring any path matched by `ignore`.
///
/// An ignore pattern is a slash-separated path where `*` matches any single segment, for example
/// `sides/*/pokemon/*/volatiles`. A pattern matches the path itself and everything under it.
pub fn first_difference(
    left: &StateDump,
    right: &StateDump,
    ignore: &[&str],
) -> Option<Difference> {
    let patterns: Vec<Vec<&str>> = ignore.iter().map(|p| p.split('/').collect()).collect();
    let left = serde_json::to_value(left).expect("dumps always serialize");
    let right = serde_json::to_value(right).expect("dumps always serialize");
    let mut path = Vec::new();
    compare(&left, &right, &mut path, &patterns)
}

fn ignored(path: &[String], patterns: &[Vec<&str>]) -> bool {
    patterns.iter().any(|pattern| {
        pattern.len() <= path.len() && pattern.iter().zip(path).all(|(p, s)| *p == "*" || p == s)
    })
}

fn compare(
    left: &Value,
    right: &Value,
    path: &mut Vec<String>,
    patterns: &[Vec<&str>],
) -> Option<Difference> {
    if ignored(path, patterns) {
        return None;
    }
    let mismatch = |path: &[String]| {
        Some(Difference {
            path: path.join("/"),
            left: left.clone(),
            right: right.clone(),
        })
    };
    match (left, right) {
        (Value::Object(l), Value::Object(r)) => {
            let keys: BTreeSet<&String> = l.keys().chain(r.keys()).collect();
            for key in keys {
                path.push(key.clone());
                let found = compare(
                    l.get(key).unwrap_or(&Value::Null),
                    r.get(key).unwrap_or(&Value::Null),
                    path,
                    patterns,
                );
                path.pop();
                if found.is_some() {
                    return found;
                }
            }
            None
        }
        (Value::Array(l), Value::Array(r)) => {
            if l.len() != r.len() {
                return mismatch(path);
            }
            for (i, (a, b)) in l.iter().zip(r).enumerate() {
                path.push(i.to_string());
                let found = compare(a, b, path, patterns);
                path.pop();
                if found.is_some() {
                    return found;
                }
            }
            None
        }
        _ if left == right => None,
        _ => mismatch(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> StateDump {
        let mut side = SideDump::default();
        side.pokemon.insert(
            0,
            PokemonDump {
                species: "incineroar".into(),
                hp: 170,
                max_hp: 170,
                pp: vec![10, 15],
                ability: "intimidate".into(),
                ..Default::default()
            },
        );
        side.active = vec![Some(0), None];
        StateDump {
            version: DUMP_VERSION,
            turn: 1,
            sides: [side.clone(), side],
            field: FieldDump::default(),
        }
    }

    #[test]
    fn identical_dumps_have_no_difference() {
        assert_eq!(first_difference(&sample(), &sample(), &[]), None);
    }

    #[test]
    fn reports_the_first_differing_field_with_its_path() {
        let a = sample();
        let mut b = sample();
        b.sides[1].pokemon.get_mut(&0).unwrap().hp = 100;
        let diff = first_difference(&a, &b, &[]).unwrap();
        assert_eq!(diff.path, "sides/1/pokemon/0/hp");
        assert_eq!(diff.left, Value::from(170));
        assert_eq!(diff.right, Value::from(100));
    }

    #[test]
    fn ignore_patterns_with_wildcards_skip_whole_subtrees() {
        let a = sample();
        let mut b = sample();
        b.sides[0]
            .pokemon
            .get_mut(&0)
            .unwrap()
            .volatiles
            .insert("protect".into(), BTreeMap::new());
        b.sides[1]
            .pokemon
            .get_mut(&0)
            .unwrap()
            .volatiles
            .insert("flinch".into(), BTreeMap::new());
        assert!(first_difference(&a, &b, &[]).is_some());
        assert_eq!(
            first_difference(&a, &b, &["sides/*/pokemon/*/volatiles"]),
            None
        );
        // A pattern only covers what it names.
        assert!(first_difference(&a, &b, &["sides/0/pokemon/*/volatiles"]).is_some());
    }

    #[test]
    fn a_pokemon_missing_on_one_side_is_a_difference() {
        let a = sample();
        let mut b = sample();
        b.sides[0].pokemon.insert(3, PokemonDump::default());
        assert_eq!(
            first_difference(&a, &b, &[]).unwrap().path,
            "sides/0/pokemon/3"
        );
    }

    #[test]
    fn different_versions_never_compare_equal() {
        let a = sample();
        let mut b = sample();
        b.version += 1;
        assert_eq!(first_difference(&a, &b, &[]).unwrap().path, "version");
    }
}

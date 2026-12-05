//! Describing a battle before it starts.

use serde::{Deserialize, Serialize};

/// Everything needed to start a battle. Also the input format of the Showdown driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleSetup {
    /// Showdown format id, for example `gen9championsvgc2026regmc`.
    pub format: String,
    pub chance: ChanceMode,
    /// Player 1's team, then player 2's, in the order the sets were submitted.
    pub teams: [Vec<PokemonSet>; 2],
}

/// How random events are resolved.
///
/// The two forced modes exist so different engines can be compared without sharing a random number
/// generator. In both, every random draw returns an end of its range, and a chance check
/// `chance(num, den)` is defined as `draw(den) < num`, as in Showdown:
///
/// - [`ChanceMode::Min`]: every draw returns the lowest value. Damage rolls are the top roll,
///   every accuracy check, critical hit and secondary effect succeeds, and speed ties keep their
///   original order.
/// - [`ChanceMode::Max`]: every draw returns the highest value. Damage rolls are the bottom roll,
///   and any chance check below certainty fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ChanceMode {
    /// Ordinary randomness from a seed. The engines and the Showdown driver all use Showdown's
    /// Gen 5 generator seeded from it, so they draw the same numbers and must agree exactly. Keep
    /// seeds below 2^53 when they pass through JSON to the driver (it rejects larger ones).
    Seeded {
        seed: u64,
    },
    Min,
    Max,
}

/// One Pokémon as submitted in a team. Names use Showdown's spelling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PokemonSet {
    pub species: String,
    #[serde(default)]
    pub item: Option<String>,
    pub ability: String,
    pub moves: Vec<String>,
    pub nature: String,
    /// Champions stat points: at most 32 per stat and 66 in total.
    #[serde(default)]
    pub stat_points: Stats<u8>,
    /// 1 to 255 (Showdown's simulator plays any level; the 50 or 100 caps are its validator's).
    /// 0 is read as the default, 50, as the Showdown driver does.
    #[serde(default = "default_level")]
    pub level: u8,
    #[serde(default)]
    pub gender: Option<String>,
    /// What formats other than Champions add. Every member is absent by default and left out of
    /// the JSON when absent, so a Champions set serializes exactly as before these fields existed
    /// (the oracle cache is keyed by that JSON).
    #[serde(flatten)]
    pub extra: SetExtras,
}

fn default_level() -> u8 {
    50
}

/// The parts of a set that Champions has no use for, in Showdown's `PokemonSet` terms.
///
/// The Showdown driver sends each one that is present and otherwise does what it always did:
/// `stat_points` as the EVs, every IV 31, a dynamax level of 10, happiness 255.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetExtras {
    /// Effort values, 0 to 255 each (`set.evs`). `None`: `stat_points` are the EVs, as in
    /// Champions, where Showdown keeps stat points in `set.evs`. In gens 1-2 they stand for stat
    /// experience: Showdown's stat formula is the same, with 252 EVs for the maximum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evs: Option<Stats<u8>>,
    /// Individual values, 0 to 31 each (`set.ivs`). `None`: 31 each. Gens 1-2 keep DVs here as
    /// Showdown does, as IVs of twice the DV (the battle rounds odd ones down: 31 is DV 15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ivs: Option<Stats<u8>>,
    /// `set.teraType` (gen 9); Showdown's default is the species' first type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tera_type: Option<String>,
    /// `set.gigantamax` (gen 8).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gigantamax: bool,
    /// `set.dynamaxLevel`, 0 to 10 (gen 8); Showdown's default is 10.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamax_level: Option<u8>,
    /// `set.happiness`, 0 to 255; Showdown's default is 255 (Return, Frustration).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub happiness: Option<u8>,
    /// `set.hpType`, Hidden Power's type when the set names it; Showdown otherwise takes it from a
    /// typed Hidden Power move, then from the IVs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_power_type: Option<String>,
    /// `set.teraCaptain` (Draft Factory's generator marks its Tera Captains so): under the format's
    /// Tera Captain rule, only these sets can Terastallize.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tera_captain: bool,
}

/// A value per stat, in Showdown's order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stats<T> {
    pub hp: T,
    pub atk: T,
    pub def: T,
    pub spa: T,
    pub spd: T,
    pub spe: T,
}

impl<T: Copy> Stats<T> {
    pub fn to_array(self) -> [T; 6] {
        [self.hp, self.atk, self.def, self.spa, self.spd, self.spe]
    }

    pub fn from_array(a: [T; 6]) -> Self {
        Stats {
            hp: a[0],
            atk: a[1],
            def: a[2],
            spa: a[3],
            spd: a[4],
            spe: a[5],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chance_mode_json_shape_is_stable() {
        // The Showdown driver reads this format, so its shape is part of the interface.
        assert_eq!(
            serde_json::to_string(&ChanceMode::Seeded { seed: 7 }).unwrap(),
            r#"{"mode":"seeded","seed":7}"#
        );
        assert_eq!(
            serde_json::to_string(&ChanceMode::Min).unwrap(),
            r#"{"mode":"min"}"#
        );
        assert_eq!(
            serde_json::to_string(&ChanceMode::Max).unwrap(),
            r#"{"mode":"max"}"#
        );
    }

    #[test]
    fn set_defaults_fill_level_and_stat_points() {
        let set: PokemonSet = serde_json::from_str(
            r#"{"species":"Incineroar","ability":"Intimidate","moves":["Fake Out"],"nature":"Careful"}"#,
        )
        .unwrap();
        assert_eq!(set.level, 50);
        assert_eq!(set.stat_points, Stats::default());
        assert_eq!(set.item, None);
        assert_eq!(set.extra, SetExtras::default());
    }

    #[test]
    fn champions_set_json_is_unchanged_by_the_extras() {
        // The oracle cache is keyed by the setup's exact JSON: a Champions set must serialize as
        // it did before `extra` existed, or every cached Showdown run misses.
        let set = PokemonSet {
            species: "Incineroar".into(),
            item: Some("Sitrus Berry".into()),
            ability: "Intimidate".into(),
            moves: vec!["Fake Out".into(), "Parting Shot".into()],
            nature: "Careful".into(),
            stat_points: Stats::from_array([32, 2, 0, 0, 32, 0]),
            level: 50,
            gender: Some("M".into()),
            extra: SetExtras::default(),
        };
        let json = r#"{"species":"Incineroar","item":"Sitrus Berry","ability":"Intimidate","moves":["Fake Out","Parting Shot"],"nature":"Careful","stat_points":{"hp":32,"atk":2,"def":0,"spa":0,"spd":32,"spe":0},"level":50,"gender":"M"}"#;
        assert_eq!(serde_json::to_string(&set).unwrap(), json);
        assert_eq!(serde_json::from_str::<PokemonSet>(json).unwrap(), set);
    }

    #[test]
    fn extras_round_trip_at_the_top_level() {
        let json = r#"{"species":"Snorlax","item":"Leftovers","ability":"","moves":["Body Slam"],"nature":"","stat_points":{"hp":0,"atk":0,"def":0,"spa":0,"spd":0,"spe":0},"level":100,"gender":null,"evs":{"hp":252,"atk":252,"def":252,"spa":252,"spd":252,"spe":252},"ivs":{"hp":26,"atk":30,"def":30,"spa":30,"spd":30,"spe":30},"tera_type":"Ghost","gigantamax":true,"dynamax_level":5,"happiness":0,"hidden_power_type":"Ice","tera_captain":true}"#;
        let set: PokemonSet = serde_json::from_str(json).unwrap();
        assert_eq!(set.extra.evs, Some(Stats::from_array([252; 6])));
        assert_eq!(set.extra.ivs.unwrap().hp, 26);
        assert_eq!(set.extra.tera_type.as_deref(), Some("Ghost"));
        assert!(set.extra.gigantamax);
        assert_eq!(set.extra.dynamax_level, Some(5));
        assert_eq!(set.extra.happiness, Some(0));
        assert_eq!(set.extra.hidden_power_type.as_deref(), Some("Ice"));
        assert!(set.extra.tera_captain);
        assert_eq!(serde_json::to_string(&set).unwrap(), json);
    }
}

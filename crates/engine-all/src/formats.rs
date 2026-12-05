//! The formats engine-all knows, from data/all/formats.json (tools/datagen/formats.js): each
//! format's mod, game type, team sizes and the battle rules it runs.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

/// The battle rules a format runs (formats.js BATTLE_RULES): rules that change what happens in
/// a battle, as a bit set. An unknown name fails loading, so a rule added to formats.js is noticed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BattleRules(u16);

impl BattleRules {
    pub const NAMES: [&str; 16] = [
        "teampreview",
        "pickedteamsize",
        "sleepclausemod",
        "freezeclausemod",
        "endlessbattleclause",
        "terastalclause",
        "dynamaxclause",
        "natdexmod",
        "megarayquazaclause",
        "illusionlevelmod",
        "beatupnicknamesmod",
        "teracaptain",
        "restrictedpick",
        "mathtrunc",
        "levelclausemod",
        "pastmegas",
    ];

    fn from_names(names: &[String]) -> Result<BattleRules, String> {
        let mut bits = 0;
        for name in names {
            let index = BattleRules::NAMES
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("unknown battle rule {name}"))?;
            bits |= 1 << index;
        }
        Ok(BattleRules(bits))
    }

    /// Whether the format runs rule `name` (one of [`BattleRules::NAMES`]).
    pub fn has(self, name: &str) -> bool {
        let index = BattleRules::NAMES
            .iter()
            .position(|n| *n == name)
            .unwrap_or_else(|| panic!("unknown battle rule {name}"));
        self.0 & (1 << index) != 0
    }
}

/// One format's entry in formats.json.
#[derive(Debug, Clone)]
pub struct Format {
    pub id: String,
    pub name: String,
    pub module: String,
    pub generation: u8,
    /// `singles` or `doubles`.
    pub game_type: String,
    /// Showdown builds the teams (Random Battle, Factory, Challenge Cup).
    pub random_teams: bool,
    pub team_preview: bool,
    pub max_team_size: u8,
    pub picked_team_size: Option<u8>,
    pub max_level: u16,
    pub default_level: u8,
    pub adjust_level: Option<u8>,
    pub adjust_level_down: Option<u8>,
    pub battle_rules: BattleRules,
}

impl Format {
    /// The level a valid set of `level` battles at in this format (0: none given), as Showdown's
    /// validator leaves it: no level is the Default Level, then Adjust Level Down applies to a
    /// level at or above it, else Adjust Level to any (VGC: every Pokémon at 50; Little Cup: 5).
    ///
    /// The battle itself does not apply these (the Pokemon constructor takes `set.level`, or 100),
    /// and the Showdown driver does not validate, so a battle compared with Showdown gets its sets
    /// through this first, not inside the engine.
    pub fn validated_level(&self, level: u8) -> u8 {
        let level = if level == 0 {
            self.default_level
        } else {
            level
        };
        match self.adjust_level_down {
            Some(down) if level >= down => down,
            _ => self.adjust_level.unwrap_or(level),
        }
    }
}

mod raw {
    use super::*;

    #[derive(Deserialize)]
    pub struct File {
        pub formats: Vec<Format>,
    }

    #[derive(Deserialize)]
    pub struct Format {
        pub id: String,
        pub name: String,
        #[serde(rename = "mod")]
        pub module: String,
        #[serde(rename = "gen")]
        pub generation: u8,
        pub game_type: String,
        pub random_teams: bool,
        pub team_preview: bool,
        pub max_team_size: u8,
        pub picked_team_size: Option<u8>,
        pub max_level: u16,
        pub default_level: u8,
        pub adjust_level: Option<u8>,
        pub adjust_level_down: Option<u8>,
        pub battle_rules: Vec<String>,
    }
}

fn parse(json: &str) -> Result<HashMap<String, Format>, String> {
    let file: raw::File = serde_json::from_str(json).map_err(|e| e.to_string())?;
    file.formats
        .into_iter()
        .map(|f| {
            let format = Format {
                battle_rules: BattleRules::from_names(&f.battle_rules)
                    .map_err(|e| format!("{}: {e}", f.id))?,
                id: f.id,
                name: f.name,
                module: f.module,
                generation: f.generation,
                game_type: f.game_type,
                random_teams: f.random_teams,
                team_preview: f.team_preview,
                max_team_size: f.max_team_size,
                picked_team_size: f.picked_team_size,
                max_level: f.max_level,
                default_level: f.default_level,
                adjust_level: f.adjust_level,
                adjust_level_down: f.adjust_level_down,
            };
            Ok((format.id.clone(), format))
        })
        .collect()
}

/// Every in-scope format by id, read from data/all/formats.json on first use.
pub fn all() -> &'static HashMap<String, Format> {
    static FORMATS: OnceLock<HashMap<String, Format>> = OnceLock::new();
    FORMATS.get_or_init(|| {
        let path = crate::dex::data_path("formats.json");
        let json = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        parse(&json).unwrap_or_else(|e| panic!("{path}: {e}"))
    })
}

/// A format by id, if it is in scope.
pub fn get(id: &str) -> Option<&'static Format> {
    all().get(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_in_scope_format() {
        // 232 at the pin (7aa073fb2): tools/datagen/formats.js prints the count per mod.
        assert_eq!(all().len(), 232);
        let ou = get("gen1ou").unwrap();
        assert_eq!(
            (ou.module.as_str(), ou.generation, ou.team_preview),
            ("gen1", 1, false)
        );
        assert!(ou.battle_rules.has("sleepclausemod") && ou.battle_rules.has("freezeclausemod"));
        let vgc = get("gen6vgc2016").unwrap();
        assert_eq!(
            (vgc.game_type.as_str(), vgc.picked_team_size),
            ("doubles", Some(4))
        );
        assert!(vgc.team_preview && !vgc.battle_rules.has("sleepclausemod"));
        let randoms = get("gen9randombattle").unwrap();
        assert!(randoms.random_teams && !randoms.team_preview);
        assert!(get("gen9natdex").is_none() && get("gen9balancedhackmons").is_none());
    }

    #[test]
    fn validated_levels_follow_the_format() {
        let level = |format: &str, level: u8| get(format).unwrap().validated_level(level);
        // Adjust Level Down = 50 (VGC 2016): only levels above it come down.
        assert_eq!(
            [0, 1, 49, 50, 100].map(|l| level("gen6vgc2016", l)),
            [50, 1, 49, 50, 50]
        );
        // Adjust Level = 50 (VGC 2024): every level becomes 50, Champions' formats too.
        assert_eq!([0, 1, 100].map(|l| level("gen9vgc2024regg", l)), [50; 3]);
        assert_eq!(level("gen9championsvgc2026regmc", 51), 50);
        // Default Level = 5 (Little Cup); gen 1's has Adjust Level = 5 as well.
        assert_eq!([level("gen9lc", 0), level("gen9lc", 3)], [5, 3]);
        assert_eq!(level("gen1lc", 3), 5);
        assert_eq!([level("gen9ou", 0), level("gen9ou", 77)], [100, 77]);
    }

    #[test]
    fn unknown_battle_rules_fail_loading() {
        let json = r#"{"formats": [{"id": "x", "name": "X", "mod": "gen9", "gen": 9,
            "game_type": "singles", "random_teams": false, "team_preview": true,
            "max_team_size": 6, "picked_team_size": null, "max_level": 100,
            "default_level": 100, "adjust_level": null, "adjust_level_down": null,
            "battle_rules": ["inversemod"]}]}"#;
        assert_eq!(
            parse(json).unwrap_err(),
            "x: unknown battle rule inversemod"
        );
    }
}

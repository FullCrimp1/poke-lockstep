//! Reading teams in Showdown's export format, the text pokepast.es and Showdown's teambuilder show:
//!
//! ```text
//! Nickname (Species) (F) @ Item
//! Ability: Intimidate
//! Level: 50
//! EVs: 2 HP / 32 Atk / 32 Spe
//! Jolly Nature
//! - Move
//! ```
//!
//! This follows Showdown's `Teams.import`, keeping names as written: it does not know which names
//! exist, so it does not correct them. Showdown's validator then changes some sets (a Mega forme
//! becomes the forme it starts as, a level above 50 becomes 50); the engine's `teams` module does
//! the same. Two differences from `Teams.import`, both deliberate: a missing level is 50 (Champions;
//! Showdown says 100 and its validator then lowers it to 50), and a line this format does not
//! have is an error instead of being skipped, so a paste in some other format is noticed.
//!
//! In Champions the `EVs:` line holds stat points (at most 32 per stat, 66 in all). A missing
//! nature is left empty; Showdown's validator makes it Serious.
//!
//! [`parse_team_any`] reads a paste for any other format into the set's [`SetExtras`]: EVs, IVs
//! (DVs in gens 1-2, written as Showdown writes them: twice the DV), Tera Type, Gigantamax,
//! Dynamax Level, Happiness and Hidden Power. It follows `Teams.import` where the Champions reader
//! does not: a missing level is 100, `Hidden Power [Fire]` becomes the move `Hidden Power Fire`,
//! and Frustration with no happiness given sets happiness 0. Unlike `Teams.import`, it also reads
//! `Dynamax Level:`, which Showdown exports but does not import.
//!
//! [`SetExtras`]: crate::SetExtras

use crate::{PokemonSet, Stats};

/// Which format's meaning a paste's lines take.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// `EVs:` are stat points, IVs are all 31, the level defaults to 50.
    Champions,
    /// Any format: [`parse_team_any`].
    Any,
}

/// Parses a whole team: sets separated by blank lines (or `---`).
pub fn parse_team(text: &str) -> Result<Vec<PokemonSet>, String> {
    parse_team_as(text, Reading::Champions)
}

/// Parses one set, given as its lines (header first).
pub fn parse_set(text: &str) -> Result<PokemonSet, String> {
    one_set(parse_team(text)?)
}

/// Parses a whole team for any format (the module's header says how it differs from
/// [`parse_team`]).
pub fn parse_team_any(text: &str) -> Result<Vec<PokemonSet>, String> {
    parse_team_as(text, Reading::Any)
}

/// Parses one set for any format.
pub fn parse_set_any(text: &str) -> Result<PokemonSet, String> {
    one_set(parse_team_any(text)?)
}

fn one_set(mut sets: Vec<PokemonSet>) -> Result<PokemonSet, String> {
    match sets.len() {
        1 => Ok(sets.remove(0)),
        n => Err(format!("expected one set, found {n}")),
    }
}

fn parse_team_as(text: &str, reading: Reading) -> Result<Vec<PokemonSet>, String> {
    let mut sets = Vec::new();
    let mut block: Vec<(usize, &str)> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line == "---" {
            if !block.is_empty() {
                sets.push(parse_block(&block, reading)?);
                block.clear();
            }
        } else if !line.starts_with("===") {
            // `=== [format] name ===` heads a team in a teambuilder backup; it holds no set data.
            block.push((number + 1, line));
        }
    }
    if !block.is_empty() {
        sets.push(parse_block(&block, reading)?);
    }
    Ok(sets)
}

fn parse_block(lines: &[(usize, &str)], reading: Reading) -> Result<PokemonSet, String> {
    let (header_number, header) = lines[0];
    let mut set = parse_header(header).map_err(|e| format!("line {header_number}: {e}"))?;
    if reading == Reading::Any {
        set.level = 100;
    }
    for &(number, line) in &lines[1..] {
        let parsed = match reading {
            Reading::Champions => parse_line(line, &mut set),
            Reading::Any => parse_line_any(line, &mut set),
        };
        parsed.map_err(|e| format!("line {number}: {e}"))?;
    }
    Ok(set)
}

/// `Nickname (Species) (G) @ Item`, every part but the species optional.
fn parse_header(line: &str) -> Result<PokemonSet, String> {
    let (mut name, item) = match line.split_once(" @ ") {
        Some((name, item)) => (name.trim(), Some(item.trim())),
        None => (line, None),
    };
    let mut gender = None;
    for (suffix, letter) in [(" (M)", "M"), (" (F)", "F")] {
        if let Some(rest) = name.strip_suffix(suffix) {
            name = rest;
            gender = Some(letter.to_string());
        }
    }
    // A nickname puts the species in brackets after it.
    let species = match name.strip_suffix(')').and_then(|n| n.rsplit_once('(')) {
        Some((_nickname, species)) => species.trim(),
        None => name.trim(),
    };
    if species.is_empty() {
        return Err(format!("no species in {line:?}"));
    }
    let item = item
        .filter(|i| !i.is_empty() && !i.eq_ignore_ascii_case("no item"))
        .map(str::to_string);
    Ok(PokemonSet {
        species: species.to_string(),
        item,
        ability: String::new(),
        moves: Vec::new(),
        nature: String::new(),
        stat_points: Stats::default(),
        level: 50,
        gender,
        extra: Default::default(),
    })
}

fn parse_line(line: &str, set: &mut PokemonSet) -> Result<(), String> {
    if let Some(ability) = line
        .strip_prefix("Ability:")
        .or_else(|| line.strip_prefix("Trait:"))
    {
        set.ability = ability.trim().to_string();
    } else if let Some(level) = line.strip_prefix("Level:") {
        set.level = level
            .trim()
            .parse()
            .map_err(|_| format!("bad level {level:?}"))?;
    } else if let Some(points) = line.strip_prefix("EVs:") {
        set.stat_points = parse_stats(points, 0)?;
    } else if let Some(ivs) = line.strip_prefix("IVs:") {
        // PokemonSet has no IVs: every stat's is 31, which is all Champions allows.
        if parse_stats(ivs, 31)? != (Stats::from_array([31; 6])) {
            return Err(format!("IVs below 31 are not supported: {line:?}"));
        }
    } else if let Some(nature) = line
        .strip_suffix(" Nature")
        .or_else(|| line.strip_suffix(" nature"))
        .filter(|n| n.chars().all(|c| c.is_ascii_alphabetic()))
    {
        set.nature = nature.to_string();
    } else if let Some(name) = line.strip_prefix('-').or_else(|| line.strip_prefix('~')) {
        set.moves.push(name.trim().to_string());
    } else if [
        "Shiny:",
        "Tera Type:",
        "Happiness:",
        "Pokeball:",
        "Hidden Power:",
        "Gigantamax:",
        "Dynamax Level:",
    ]
    .iter()
    .all(|prefix| !line.starts_with(prefix))
    {
        // The lines above say nothing a Champions battle uses.
        return Err(format!("unrecognised line {line:?}"));
    }
    Ok(())
}

/// A line of a paste for any format: what [`parse_line`] reads, with the EVs, IVs and the lines
/// Champions ignores going into the set's extras.
fn parse_line_any(line: &str, set: &mut PokemonSet) -> Result<(), String> {
    let number = |text: &str, what: &str| {
        text.trim()
            .parse::<u8>()
            .map_err(|_| format!("bad {what} {text:?}"))
    };
    let extra = &mut set.extra;
    if let Some(evs) = line.strip_prefix("EVs:") {
        extra.evs = Some(parse_stats(evs, 0)?);
    } else if let Some(ivs) = line.strip_prefix("IVs:") {
        extra.ivs = Some(parse_stats(ivs, 31)?);
    } else if let Some(tera) = line.strip_prefix("Tera Type:") {
        extra.tera_type = Some(tera.trim().to_string());
    } else if let Some(gigantamax) = line.strip_prefix("Gigantamax:") {
        extra.gigantamax = gigantamax.trim() == "Yes";
    } else if let Some(level) = line.strip_prefix("Dynamax Level:") {
        extra.dynamax_level = Some(number(level, "dynamax level")?);
    } else if let Some(happiness) = line.strip_prefix("Happiness:") {
        extra.happiness = Some(number(happiness, "happiness")?);
    } else if let Some(kind) = line.strip_prefix("Hidden Power:") {
        extra.hidden_power_type = Some(kind.trim().to_string());
    } else if let Some(name) = line.strip_prefix('-').or_else(|| line.strip_prefix('~')) {
        let name = name.trim();
        // Teams.import: the teambuilder's `Hidden Power [Fire]` is the move `Hidden Power Fire`,
        // and Frustration without a Happiness line (read so far) means happiness 0.
        let name = match name
            .strip_prefix("Hidden Power [")
            .and_then(|t| t.strip_suffix(']'))
        {
            Some(kind) => format!("Hidden Power {kind}"),
            None => name.to_string(),
        };
        if name == "Frustration" && extra.happiness.is_none() {
            extra.happiness = Some(0);
        }
        set.moves.push(name);
    } else {
        return parse_line(line, set);
    }
    Ok(())
}

/// `2 HP / 32 Atk / 32 Spe`; stats not named get `default`.
fn parse_stats(text: &str, default: u8) -> Result<Stats<u8>, String> {
    let mut values = [default; 6];
    for part in text.split('/') {
        let part = part.trim();
        let parsed = part.split_once(' ').and_then(|(value, stat)| {
            let index = stat_index(stat.trim())?;
            Some((index, value.trim().parse::<u8>().ok()?))
        });
        let Some((index, value)) = parsed else {
            return Err(format!("bad stat {part:?}"));
        };
        values[index] = value;
    }
    Ok(Stats::from_array(values))
}

/// The stat names Showdown's `Dex.stats.getID` accepts.
fn stat_index(name: &str) -> Option<usize> {
    let index = match name.to_ascii_lowercase().as_str() {
        "hp" => 0,
        "atk" | "attack" => 1,
        "def" | "defense" => 2,
        "spa" | "satk" | "spatk" | "spc" | "special" => 3,
        "spd" | "sdef" | "spdef" => 4,
        "spe" | "speed" => 5,
        _ => return None,
    };
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_pokepaste_team() {
        // As pokepast.es serves it: CRLF line ends and two trailing spaces.
        let text = "Excadrill @ Focus Sash  \r\nAbility: Sand Rush  \r\nEVs: 2 HP / 32 Atk / 32 Spe  \r\n\
                    Jolly Nature  \r\n- Iron Head  \r\n- Protect  \r\n\r\n\
                    Salamence-Mega @ Salamencite  \r\nAbility: Intimidate  \r\nLevel: 50  \r\n\
                    Shiny: Yes  \r\nEVs: 5 HP / 15 SpA / 14 SpD / 32 Spe  \r\nTimid Nature  \r\n\
                    - Hyper Voice  \r\n\r\n\r\n";
        let team = parse_team(text).unwrap();
        assert_eq!(
            team[0],
            PokemonSet {
                species: "Excadrill".into(),
                item: Some("Focus Sash".into()),
                ability: "Sand Rush".into(),
                moves: vec!["Iron Head".into(), "Protect".into()],
                nature: "Jolly".into(),
                stat_points: Stats::from_array([2, 32, 0, 0, 0, 32]),
                level: 50,
                gender: None,
                extra: Default::default(),
            }
        );
        // Names stay as written: turning a Mega forme into its base is the validator's job.
        assert_eq!(team[1].species, "Salamence-Mega");
        assert_eq!(
            team[1].stat_points,
            Stats::from_array([5, 0, 0, 15, 14, 32])
        );
        assert_eq!(team.len(), 2);
    }

    #[test]
    fn reads_nicknames_genders_and_missing_parts() {
        let set = parse_set("Indeedee-F (F)\nAbility: Psychic Surge\n- Follow Me").unwrap();
        assert_eq!(set.species, "Indeedee-F");
        assert_eq!(set.gender.as_deref(), Some("F"));
        assert_eq!(set.item, None);
        assert_eq!(set.nature, "");
        assert_eq!(set.level, 50);

        let set = parse_set("Big Cat (Incineroar) (M) @ Sitrus Berry\n- Fake Out").unwrap();
        assert_eq!(set.species, "Incineroar");
        assert_eq!(set.gender.as_deref(), Some("M"));
        assert_eq!(set.item.as_deref(), Some("Sitrus Berry"));

        let set = parse_set("Vivillon-High Plains @ No Item\nLevel: 51\n- Hurricane").unwrap();
        assert_eq!(set.species, "Vivillon-High Plains");
        assert_eq!(set.item, None);
        assert_eq!(set.level, 51);
    }

    #[test]
    fn refuses_what_it_cannot_represent() {
        let err = parse_set("Torkoal\nIVs: 0 Spe\n- Eruption").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        assert!(parse_set("Torkoal\nIVs: 31 Spe\n- Eruption").is_ok());
        assert!(parse_set("Torkoal\nEVs: lots\n- Eruption").is_err());
        assert!(parse_set("Torkoal\nFavourite colour: red").is_err());
        assert!(parse_set("A\n\nB").is_err());
    }

    #[test]
    fn reads_a_gen_2_paste_with_dvs_as_ivs() {
        // As Showdown's teambuilder exports a GSC set: no nature or ability, IVs twice the DVs
        // (Hidden Power Ice: Atk DV 13, Def DV 13; HP DV 15 from the others' low bits), level 100
        // left out.
        let text = "Snorlax @ Leftovers\n\
                    IVs: 26 Atk / 26 Def\n\
                    - Body Slam\n\
                    - Hidden Power [Ice]\n\
                    - Frustration\n\
                    - Rest\n\n\
                    Zapdos @ Leftovers\n\
                    Level: 88\n\
                    EVs: 252 HP / 0 Atk / 252 Def / 252 SpA / 252 SpD / 252 Spe\n\
                    IVs: 0 Atk\n\
                    - Thunderbolt\n";
        let team = parse_team_any(text).unwrap();
        let snorlax = &team[0];
        assert_eq!(snorlax.level, 100);
        assert_eq!(snorlax.ability, "");
        assert_eq!(snorlax.nature, "");
        assert_eq!(snorlax.stat_points, Stats::default());
        assert_eq!(snorlax.extra.evs, None);
        assert_eq!(
            snorlax.extra.ivs,
            Some(Stats::from_array([31, 26, 26, 31, 31, 31]))
        );
        assert_eq!(snorlax.moves[1], "Hidden Power Ice");
        assert_eq!(
            snorlax.extra.happiness,
            Some(0),
            "Frustration with no happiness"
        );
        let zapdos = &team[1];
        assert_eq!(zapdos.level, 88);
        assert_eq!(
            zapdos.extra.evs,
            Some(Stats::from_array([252, 0, 252, 252, 252, 252]))
        );
        assert_eq!(
            zapdos.extra.ivs,
            Some(Stats::from_array([31, 0, 31, 31, 31, 31]))
        );
        assert_eq!(zapdos.extra.happiness, None);
        // The Champions reader refuses the same paste: IVs below 31.
        assert!(parse_team(text).is_err());
    }

    #[test]
    fn reads_a_gen_9_paste_with_tera_type_and_the_rest() {
        let text = "Gholdengo @ Choice Specs  \n\
                    Ability: Good as Gold  \n\
                    Tera Type: Fairy  \n\
                    Happiness: 160  \n\
                    Shiny: Yes  \n\
                    EVs: 4 HP / 252 SpA / 252 Spe  \n\
                    Timid Nature  \n\
                    IVs: 0 Atk  \n\
                    - Make It Rain  \n\
                    - Shadow Ball  \n\
                    - Frustration  \n";
        let set = parse_set_any(text).unwrap();
        assert_eq!(set.level, 100);
        assert_eq!(set.nature, "Timid");
        assert_eq!(set.extra.tera_type.as_deref(), Some("Fairy"));
        assert_eq!(set.extra.happiness, Some(160), "given before Frustration");
        assert_eq!(
            set.extra.evs,
            Some(Stats::from_array([4, 0, 0, 252, 0, 252]))
        );
        assert_eq!(
            set.extra.ivs,
            Some(Stats::from_array([31, 0, 31, 31, 31, 31]))
        );
        assert_eq!(set.stat_points, Stats::default());

        let set = parse_set_any(
            "Urshifu-Rapid-Strike @ Life Orb\nGigantamax: Yes\nDynamax Level: 4\n\
             Hidden Power: Fire\nLevel: 50\n- Surging Strikes",
        )
        .unwrap();
        assert!(set.extra.gigantamax);
        assert_eq!(set.extra.dynamax_level, Some(4));
        assert_eq!(set.extra.hidden_power_type.as_deref(), Some("Fire"));
        assert_eq!(set.level, 50);
        assert!(parse_set_any("Mew\nDynamax Level: lots\n- Psychic").is_err());
        assert!(parse_set_any("Mew\nEVs: 256 HP\n- Psychic").is_err());
        assert!(parse_set_any("Mew\nFavourite colour: pink\n- Psychic").is_err());
    }
}

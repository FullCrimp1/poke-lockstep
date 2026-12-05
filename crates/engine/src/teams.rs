//! Teams as a battle receives them, and the sample teams in [`teams_dir`].
//!
//! Showdown's validator changes a submitted set before the battle sees it; [`validated`] makes the
//! same changes, so a team read from a paste starts the battle Showdown would start. The oracle
//! test `teams_vs_showdown` checks this on every sample team.

use poke_lockstep_api::PokemonSet;
use poke_lockstep_api::paste::parse_team;

use crate::dex::Dex;

/// The set as Showdown's validator leaves it for a Champions format (Flat Rules):
/// - a battle-only forme (a Mega forme) becomes the forme it starts as, which Mega Evolves in
///   battle if it holds the stone (`Floette-Mega` becomes `Floette-Eternal`);
/// - a level above 50 becomes 50 (Adjust Level Down = 50);
/// - a missing nature becomes Serious;
/// - a species with only one gender gets it (the battle gives it that gender anyway);
/// - names the dex knows take its spelling. Unknown names stay, for `Battle::new` to refuse.
///
/// It does not check legality: that is the validator's job.
/// Each species with a Mega forme to its commonest legal ability on tournament teams
/// (data/teams/common-abilities.txt), for [`validated`].
fn common_abilities() -> &'static std::collections::HashMap<&'static str, &'static str> {
    static TABLE: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        include_str!("../data/teams/common-abilities.txt")
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                l.split_once('\t').unwrap_or_else(|| {
                    panic!("common-abilities.txt: {l} is not <species>\\t<ability>")
                })
            })
            .collect()
    })
}

pub fn validated(set: &PokemonSet) -> PokemonSet {
    let dex = Dex::get();
    let mut set = set.clone();
    if let Some(id) = dex.species_id(&set.species) {
        let species = dex.species(id);
        let starts_as = match &species.battle_only {
            Some(name) => dex.species(dex.species_id(name).expect("formes are in the dex")),
            None => species,
        };
        set.species = starts_as.name.clone();
        if set.gender.is_none() {
            set.gender = starts_as.gender.map(|g| g.letter().to_string());
        }
        // A paste naming a Mega forme may give the Mega's ability (a paste's
        // "Charizard-Mega-Y" with Drought). The battle starts as the base forme, so an ability
        // the base forme cannot have is replaced (a Drought before the Mega Evolution would set
        // the sun on the switch-in): by the species' commonest legal ability on tournament teams
        // (data/teams/common-abilities.txt), else its first one, as Showdown's import picks.
        if species.battle_only.is_some() {
            let legal = |name: &str| {
                let id = dex.ability_id(name);
                starts_as
                    .abilities
                    .values()
                    .any(|a| id.is_some() && dex.ability_id(a) == id)
            };
            if !legal(&set.ability)
                && let Some(fallback) = common_abilities()
                    .get(starts_as.name.as_str())
                    .map(|a| a.to_string())
                    .or_else(|| starts_as.abilities.get("0").cloned())
            {
                set.ability = fallback;
            }
        }
    }
    if let Some(id) = set.item.as_deref().and_then(|i| dex.item_id(i)) {
        set.item = Some(dex.item(id).name.clone());
    }
    if let Some(id) = dex.ability_id(&set.ability) {
        set.ability = dex.ability(id).name.clone();
    }
    for name in &mut set.moves {
        if let Some(id) = dex.move_id(name) {
            name.clone_from(&dex.move_data(id).name);
        }
    }
    set.nature = match dex.nature_id(&set.nature) {
        Some(id) => dex.nature(id).name.clone(),
        None if set.nature.is_empty() => "Serious".to_string(),
        None => set.nature,
    };
    set.level = set.level.min(50);
    set
}

/// A team in Showdown's export format, as the battle receives it.
pub fn read_team(text: &str) -> Result<Vec<PokemonSet>, String> {
    Ok(parse_team(text)?.iter().map(validated).collect())
}

/// One of the sample teams: a team paste saved under `pastes/<id>.txt` in [`teams_dir`].
#[derive(Debug, Clone)]
pub struct SampleTeam {
    /// The paste's file name, without `.txt`.
    pub id: String,
    pub sets: Vec<PokemonSet>,
    /// Its weight when teams are drawn, relative to the others (1 for every sample team).
    pub weight: f64,
}

/// Which sample teams: `Dev` and `Holdout` are disjoint halves (fit on one, check on the
/// other); `All` is both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamSplit {
    Dev,
    Holdout,
    All,
}

impl TeamSplit {
    pub fn from_name(name: &str) -> Option<TeamSplit> {
        match name {
            "dev" => Some(TeamSplit::Dev),
            "holdout" => Some(TeamSplit::Holdout),
            "all" => Some(TeamSplit::All),
            _ => None,
        }
    }
}

/// A nature's class for the stat-point guess: `bulky` raises Defense or Special
/// Defense, else `fast` raises Speed, `slow` lowers it, `other` neither.
pub fn nature_class(plus: Option<usize>, minus: Option<usize>) -> &'static str {
    use crate::dex::stat::{DEF, SPD, SPE};
    match (plus, minus) {
        (Some(DEF | SPD), _) => "bulky",
        (Some(SPE), _) => "fast",
        (_, Some(SPE)) => "slow",
        _ => "other",
    }
}

/// The standard spreads of high-usage Pokémon whose usual tournament spreads the rules miss
/// (data/teams/standard-spreads.txt, fitted on tournament sets): an explicit exception
/// for each very high-usage Pokémon whose standard spread goes against the rules (Basculegion,
/// Rillaboom), by forme (a Mega's own name) and nature class, `*` any class.
fn standard_spreads() -> &'static std::collections::HashMap<(String, String), [u8; 6]> {
    static TABLE: std::sync::OnceLock<std::collections::HashMap<(String, String), [u8; 6]>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let text = include_str!("../data/teams/standard-spreads.txt");
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let parts: Vec<&str> = l.split_whitespace().collect();
                let [forme, class, points] = parts[..] else {
                    panic!("standard-spreads.txt: {l} is not <forme> <class> <points>")
                };
                let points: Vec<u8> = points
                    .split('/')
                    .map(|p| {
                        p.parse()
                            .unwrap_or_else(|_| panic!("standard-spreads.txt: {l}"))
                    })
                    .collect();
                let points: [u8; 6] = points
                    .try_into()
                    .unwrap_or_else(|_| panic!("standard-spreads.txt: {l}: six stats"));
                assert!(
                    points.iter().map(|&p| u32::from(p)).sum::<u32>() <= 66
                        && points.iter().all(|&p| p <= 32),
                    "standard-spreads.txt: {l}: not a legal spread"
                );
                ((forme.to_string(), class.to_string()), points)
            })
            .collect()
    })
}

/// Gives a set without stat points (an open team sheet's) a guess, by its forme (a Mega's,
/// holding the stone) and the nature the sheet shows: the forme's standard spread for the
/// nature's class ([`nature_class`]) if the table has one; else for a nature raising Defense or
/// Special Defense 32 HP / 17 Def / 17 SpD (tournament sets with such
/// natures put almost nothing in attack or Speed); else the forme's standard
/// spread for any class; else the plain guess ([`crate::turn::plain_spread`]), the nature
/// deciding fast or slow by its effect on Speed. A set with stat points, or one the dex cannot
/// read (for `Battle::new` to refuse), is left as it is.
pub fn fill_stat_points(set: &mut PokemonSet) {
    fill_stat_points_with(set, true);
}

/// [`fill_stat_points`], without the standard spreads when `standard` is false (what the
/// rules alone guess, to measure how often they miss).
pub fn fill_stat_points_with(set: &mut PokemonSet, standard: bool) {
    if set.stat_points.to_array() != [0; 6] {
        return;
    }
    let dex = Dex::get();
    let (Some(species), Some(nature)) = (dex.species_id(&set.species), dex.nature_id(&set.nature))
    else {
        return;
    };
    let forme = set
        .item
        .as_deref()
        .and_then(|item| dex.item_id(item))
        .and_then(|item| dex.item(item).mega_stone.get(&dex.species(species).name))
        .and_then(|mega| dex.species_id(mega))
        .unwrap_or(species);
    let Some(moves) = set
        .moves
        .iter()
        .map(|m| dex.move_id(m))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let nature = dex.nature(nature);
    let class = nature_class(nature.plus, nature.minus);
    let name = dex.species(forme).name.clone();
    let table = standard.then(standard_spreads);
    let lookup =
        |class: &str| table.and_then(|t| t.get(&(name.clone(), class.to_string())).copied());
    let points = lookup(class)
        .or_else(|| (class == "bulky").then_some([32, 0, 17, 0, 17, 0]))
        .or_else(|| lookup("*"))
        .unwrap_or_else(|| {
            let spe = crate::dex::stat::SPE;
            let effect = i8::from(nature.plus == Some(spe)) - i8::from(nature.minus == Some(spe));
            crate::turn::plain_spread(&dex.species(forme).base_stats, &moves, Some(effect)).1
        });
    set.stat_points = poke_lockstep_api::Stats::from_array(points);
}

/// The sample teams' folder, `data/teams/`.
pub fn teams_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/teams")
}

/// The sample teams of a split, in the order its list gives (sorted by id). Panics if the
/// committed files are missing or a paste does not parse.
pub fn sample_teams(split: TeamSplit) -> Vec<SampleTeam> {
    let dir = teams_dir();
    let lists: &[&str] = match split {
        TeamSplit::Dev => &["dev"],
        TeamSplit::Holdout => &["holdout"],
        TeamSplit::All => &["dev", "holdout"],
    };
    let mut ids: Vec<(String, &str, f64)> = Vec::new();
    for list in lists {
        let path = dir.join(format!("{list}.txt"));
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        ids.extend(text.lines().filter_map(|l| list_entry(split, l)));
    }
    ids.sort_by(|a, b| a.0.cmp(&b.0));
    ids.into_iter()
        .map(|(id, folder, weight)| {
            let path = dir.join(folder).join(format!("{id}.txt"));
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut sets = read_team(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if folder != "pastes" {
                sets.iter_mut().for_each(fill_stat_points);
            }
            SampleTeam { id, sets, weight }
        })
        .collect()
}

/// A list line's team: its id, the folder under [`teams_dir`] holding its paste, and its weight.
/// A line is a paste's id, alone.
#[allow(unused_variables)]
fn list_entry(split: TeamSplit, line: &str) -> Option<(String, &'static str, f64)> {
    let id = line.split_whitespace().next()?.to_string();
    Some((id, "pastes", 1.0))
}

#[cfg(test)]
mod tests {

    /// An open sheet's Careful Incineroar gets 32 HP / 17 Def / 17 SpD (not the old
    /// rule's 32 HP / 32 Atk for Fake Out and Flare Blitz); an Adamant Rillaboom its standard
    /// template (data/teams/standard-spreads.txt); a set with stat points is left alone; and the
    /// table off gives the rules alone.
    #[test]
    fn open_sheets_get_bulky_natures_and_standard_spreads() {
        let mut sets = read_team(
            "Incineroar @ Sitrus Berry\nAbility: Intimidate\nCareful Nature\n- Fake Out\n\
             - Flare Blitz\n- Parting Shot\n- Protect\n\n\
             Rillaboom @ Miracle Seed\nAbility: Grassy Surge\nAdamant Nature\n- Fake Out\n\
             - Grassy Glide\n- Wood Hammer\n- Protect\n\n\
             Garchomp\nAbility: Rough Skin\nEVs: 4 HP / 32 Atk / 30 Spe\nJolly Nature\n\
             - Earthquake\n- Protect",
        )
        .unwrap();
        let plain = sets.clone();
        sets.iter_mut().for_each(fill_stat_points);
        assert_eq!(sets[0].stat_points.to_array(), [32, 0, 17, 0, 17, 0]);
        let rilla = standard_spreads()
            .get(&("Rillaboom".to_string(), "other".to_string()))
            .copied()
            .expect("Rillaboom has a standard spread");
        assert_eq!(sets[1].stat_points.to_array(), rilla);
        assert_eq!(sets[2].stat_points.to_array(), [4, 32, 0, 0, 0, 30]);
        let mut rules = plain;
        rules
            .iter_mut()
            .for_each(|s| fill_stat_points_with(s, false));
        assert_eq!(rules[0].stat_points.to_array(), [32, 0, 17, 0, 17, 0]);
        assert_ne!(rules[1].stat_points.to_array(), rilla);
    }

    /// A by-hand entry: a Modest Mega Blastoise runs 20 HP / 32 SpA / 14 Spe, so at +2 it
    /// outspeeds a Scarf Garchomp with 15 Speed points; a Quiet one keeps the rule's
    /// 32 HP / 2 Def / 32 SpA; a teammate's written spread (a bulky Delphox) is left as it is.
    #[test]
    fn modest_mega_blastoise_runs_some_speed() {
        let mut sets = read_team(
            "Blastoise @ Blastoisinite\nAbility: Rain Dish\nModest Nature\n- Protect\n- Water Spout\n\
             - Dark Pulse\n- Shell Smash\n\n\
             Blastoise @ Blastoisinite\nAbility: Rain Dish\nQuiet Nature\n- Protect\n- Water Spout\n\
             - Dark Pulse\n- Shell Smash\n\n\
             Delphox @ Delphoxite\nAbility: Blaze\nEVs: 13 HP / 23 Def / 30 Spe\nTimid Nature\n\
             - Protect\n- Heat Wave\n- Psychic\n- Nasty Plot",
        )
        .unwrap();
        sets.iter_mut().for_each(fill_stat_points);
        assert_eq!(sets[0].stat_points.to_array(), [20, 0, 0, 32, 0, 14]);
        assert_eq!(sets[1].stat_points.to_array(), [32, 0, 2, 32, 0, 0]);
        assert_eq!(sets[2].stat_points.to_array(), [13, 0, 23, 0, 0, 30]);
    }

    /// A paste naming a Mega forme with the Mega's ability: the base forme starts with the
    /// species' commonest ability (Garchomp: Rough Skin, not the first listed Sand Veil).
    #[test]
    fn a_mega_forme_written_with_its_mega_ability_starts_with_the_commonest() {
        let team = read_team(
            "Charizard-Mega-Y @ Charizardite Y\nAbility: Drought\nModest Nature\n- Heat Wave\n\n\
             Garchomp-Mega-Z @ Garchompite Z\nAbility: Sand Force\nJolly Nature\n- Earthquake",
        )
        .unwrap();
        assert_eq!(
            (team[0].species.as_str(), team[0].ability.as_str()),
            ("Charizard", "Blaze")
        );
        assert_eq!(team[1].species, "Garchomp");
        assert_ne!(team[1].ability, "Sand Veil");
        assert_eq!(
            team[1].ability,
            *common_abilities().get("Garchomp").unwrap()
        );
    }

    #[test]
    fn nature_classes() {
        use crate::dex::stat::{ATK, DEF, SPA, SPD, SPE};
        assert_eq!(nature_class(Some(SPD), Some(SPA)), "bulky");
        assert_eq!(nature_class(Some(DEF), Some(SPE)), "bulky");
        assert_eq!(nature_class(Some(SPE), Some(ATK)), "fast");
        assert_eq!(nature_class(Some(ATK), Some(SPE)), "slow");
        assert_eq!(nature_class(Some(ATK), Some(SPA)), "other");
        assert_eq!(nature_class(None, None), "other");
    }
    use super::*;
    use crate::battle::Battle;
    use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode};

    #[test]
    fn validated_does_what_showdowns_validator_does() {
        let team = read_team(
            "Floette-Mega (F) @ Floettite\nAbility: Flower Veil\nLevel: 51\n- moonblast\n\n\
             meowstic-f-mega @ meowsticite\nAbility: competitive\nCalm Nature\n- Psychic",
        )
        .unwrap();
        assert_eq!(team[0].species, "Floette-Eternal");
        assert_eq!(team[0].level, 50);
        assert_eq!(team[0].nature, "Serious");
        assert_eq!(team[0].moves, ["Moonblast"]);
        assert_eq!(team[1].species, "Meowstic-F");
        assert_eq!(team[1].item.as_deref(), Some("Meowsticite"));
        assert_eq!(team[1].ability, "Competitive");
        assert_eq!(team[1].gender.as_deref(), Some("F"));
    }

    #[test]
    fn an_open_team_sheet_gets_the_plain_guess_by_its_nature() {
        // Garchomp (base Speed 102) is fast unless its nature lowers Speed; Kingambit
        // (50) slow unless its nature raises it. Points already there stay.
        let mut team = read_team(
            "Garchomp\nAbility: Rough Skin\nBrave Nature\n- Earthquake\n- Dragon Claw\n\n\
             Kingambit\nAbility: Defiant\nJolly Nature\n- Kowtow Cleave\n- Sucker Punch\n\n\
             Garchomp\nAbility: Rough Skin\nHardy Nature\n- Earthquake\n- Dragon Claw\n\n\
             Kingambit\nAbility: Defiant\nEVs: 2 HP\nAdamant Nature\n- Kowtow Cleave",
        )
        .unwrap();
        team.iter_mut().for_each(fill_stat_points);
        let points: Vec<[u8; 6]> = team.iter().map(|s| s.stat_points.to_array()).collect();
        assert_eq!(
            points,
            [
                [32, 32, 2, 0, 0, 0],
                [2, 32, 0, 0, 0, 32],
                [2, 32, 0, 0, 0, 32],
                [2, 0, 0, 0, 0, 0],
            ]
        );
    }

    #[test]
    fn the_engine_accepts_every_sample_team() {
        let teams: Vec<SampleTeam> = [TeamSplit::All]
            .into_iter()
            .flat_map(sample_teams)
            .collect();
        let mut refused = Vec::new();
        for team in &teams {
            assert_eq!(team.sets.len(), 6, "{}", team.id);
            let setup = BattleSetup {
                format: crate::FORMAT.into(),
                chance: ChanceMode::Seeded { seed: 1 },
                teams: [team.sets.clone(), team.sets.clone()],
            };
            if let Err(e) = Battle::new(&setup) {
                refused.push(format!("{}: {e:?}", team.id));
            }
        }
        assert!(refused.is_empty(), "refused:\n{}", refused.join("\n"));
    }
}

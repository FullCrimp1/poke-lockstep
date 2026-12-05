//! Stored stats against Showdown's: tests/stats_vs_showdown.json holds random sets of every gen
//! (levels 1 to 100, any EVs, IVs and nature) with the stats the pinned Showdown gave them in a
//! battle (`node tools/datagen/stats.js` rewrites it), and each must come out the same from a set
//! as the Showdown driver would send it, through the format's rules.

use poke_lockstep::battle::Rules;
use poke_lockstep::calc::{Spread, StatFormula, stored_stats};
use poke_lockstep_api::{PokemonSet, SetExtras, Stats};

type Case = (String, String, u8, String, [u8; 6], [u8; 6], [u16; 6]);

#[test]
fn stats_match_showdown_in_every_gen() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("stats_vs_showdown.json")).unwrap();
    let mut per_mod = std::collections::BTreeMap::<&str, usize>::new();
    for (module, species, level, nature, evs, ivs, expected) in &cases {
        let format = match module.as_str() {
            "champions" => "gen9championsvgc2026regmc".to_string(),
            "championsrandom" => "gen9championsrandombattle".to_string(),
            module => format!("{module}ou"),
        };
        let rules = Rules::for_format(&format).unwrap();
        let dex = rules.dex.0;
        let set = PokemonSet {
            species: species.clone(),
            item: None,
            ability: String::new(),
            moves: vec!["Tackle".into()],
            nature: nature.clone(),
            stat_points: Stats::default(),
            level: *level,
            gender: None,
            extra: SetExtras {
                evs: Some(Stats::from_array(*evs)),
                ivs: Some(Stats::from_array(*ivs)),
                ..Default::default()
            },
        };
        let stats = stored_stats(
            rules.stat_formula(),
            dex.species(dex.species_id(species).unwrap()),
            Spread::of_set(&set, rules.generation),
            set.level,
            dex.nature(dex.nature_id(nature).unwrap()),
        );
        assert_eq!(
            &stats, expected,
            "{module} {species} L{level} {nature} EVs {evs:?} IVs {ivs:?}"
        );
        *per_mod.entry(module).or_default() += 1;
    }
    // Every mod is there, with the gens whose formulas differ well covered.
    assert_eq!(per_mod.len(), 11, "{per_mod:?}");
    for module in ["gen1", "gen2", "gen3", "gen9"] {
        assert!(per_mod[module] >= 100, "{module}: {per_mod:?}");
    }
    assert!(cases.iter().any(|c| c.1 == "Shedinja" && c.6[0] == 1));
}

#[test]
fn champions_formats_keep_the_stat_point_formula() {
    let rules = Rules::for_format("gen9championsvgc2026regmc").unwrap();
    assert_eq!(rules.stat_formula(), StatFormula::Champions);
    let randoms = Rules::for_format("gen9championsrandombattle").unwrap();
    assert_eq!(randoms.stat_formula(), StatFormula::ChampionsLevel);
    let gen9 = Rules::for_format("gen9ou").unwrap();
    assert_eq!(gen9.stat_formula(), StatFormula::Standard);
}

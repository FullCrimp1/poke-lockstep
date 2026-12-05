//! Shared helpers for the engine's integration tests.
#![allow(dead_code)]

use poke_lockstep::battle::Ability;
use poke_lockstep::battle::Battle;
use poke_lockstep::dex::{Dex, Item, MoveData, Species, ZCrystal};
use poke_lockstep::support::{is_supported_ability_in, is_supported_in, is_supported_item};
use poke_lockstep::teams::{TeamSplit, sample_teams};
use poke_lockstep_api::dump::first_difference;
use poke_lockstep_api::{Battle as _, BattleSetup, ChanceMode, PokemonSet, Stats};
use std::sync::OnceLock;

pub const VGC: &str = "gen9championsvgc2026regmc";
pub const BSS: &str = "gen9championsbssregmc";

/// A small deterministic generator, independent of the engine's own.
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// A random team of `min_size` to 6 distinct legal species, each with 1 to 4 supported moves,
/// a supported item three times in four (half of those its own Mega Stone, if it has one; one in
/// eight a Z-Crystal for one of its moves, in a dex with Z-Crystals), a supported ability, a
/// random nature and random legal stat points.
pub fn random_team(rng: &mut SplitMix64, min_size: usize) -> Vec<PokemonSet> {
    random_team_in(Dex::champions(), rng, min_size)
}

/// [`random_team`] from any mod's whole dex: what that mod has and engine-all supports. Outside
/// Champions each set then also gets random EVs (at most 252 each and 510 in all), IVs (31 half
/// the time) and a level (100, 50, or any from 1), drawn after the rest so Champions teams stay
/// as they were. Champions sets (the Reg M-C pool or the mod's whole dex) keep stat points.
pub fn random_team_in(dex: &'static Dex, rng: &mut SplitMix64, min_size: usize) -> Vec<PokemonSet> {
    let champions = dex.champions;
    // Ogerpon and Terapagos stay out (left out before their Tera formes were supported; the
    // scenarios cover them).
    let legal: Vec<&Species> = dex
        .species
        .iter()
        .filter(|s| s.legal && !["Ogerpon", "Terapagos"].contains(&s.base_species.as_str()))
        .collect();
    // Hidden Power's typed placeholders are Hidden Power: picked once, as it (its type from
    // the IVs).
    let plain: Vec<&MoveData> = dex
        .moves
        .iter()
        .filter(|m| is_supported_in(dex, m) && !m.extra.contains_key("placeholderFor"))
        .collect();
    let abilities: Vec<&str> = dex
        .abilities
        .iter()
        .filter(|a| Ability::from_id(&a.id).is_some_and(|a| is_supported_ability_in(dex, a)))
        .map(|a| a.name.as_str())
        .collect();
    let items: Vec<&Item> = dex
        .items
        .iter()
        .filter(|i| is_supported_item(dex, i))
        .collect();
    let z_crystals: Vec<&Item> = items
        .iter()
        .copied()
        .filter(|i| i.z_crystal.is_some())
        .collect();
    let size = min_size + rng.below(7 - min_size);
    let mut team: Vec<PokemonSet> = Vec::new();
    while team.len() < size {
        let species = legal[rng.below(legal.len())];
        if team.iter().any(|s| s.species == species.name) {
            continue;
        }
        let mut moves: Vec<String> = Vec::new();
        for _ in 0..1 + rng.below(4) {
            let m = &plain[rng.below(plain.len())].name;
            if !moves.contains(m) {
                moves.push(m.clone());
            }
        }
        let mut sp = [0u8; 6];
        for _ in 0..rng.below(67) {
            let i = rng.below(6);
            sp[i] = (sp[i] + 1).min(32);
        }
        let mut item = (rng.below(4) > 0).then(|| items[rng.below(items.len())].name.clone());
        // In a dex with Z-Crystals (gen 7 on), one time in eight it holds an item, a Z-Crystal for
        // one of its moves (its species' own, else its type's), so random battles reach Z-Moves.
        if item.is_some() && !z_crystals.is_empty() && rng.below(8) == 0 {
            let id = dex
                .move_id(&moves[rng.below(moves.len())])
                .expect("a dex move");
            let data = dex.move_data(id);
            let fits = |i: &&&Item, signature: bool| match &i.z_crystal {
                Some(ZCrystal::Signature { from, users, .. }) => {
                    signature && *from == data.id && users.contains(&species.name)
                }
                Some(ZCrystal::Type(t)) => !signature && *t == data.move_type,
                None => false,
            };
            if let Some(crystal) = z_crystals
                .iter()
                .find(|i| fits(i, true))
                .or_else(|| z_crystals.iter().find(|i| fits(i, false)))
            {
                item = Some(crystal.name.clone());
            }
        }
        // A species that can Mega Evolve holds its own Mega Stone (if supported) half the times it
        // holds an item, so random battles reach Mega Evolution.
        if let Some(stone) = items
            .iter()
            .find(|i| i.mega_stone.contains_key(&species.name))
            && item.is_some()
            && rng.below(2) == 0
        {
            item = Some(stone.name.clone());
        }
        // Half the time any supported ability, otherwise one of the species' own if supported.
        let own: Vec<&str> = species
            .abilities
            .values()
            .map(String::as_str)
            .filter(|a| abilities.contains(a))
            .collect();
        let ability = if rng.below(2) == 0 {
            abilities[rng.below(abilities.len())].to_string()
        } else if own.is_empty() {
            "No Ability".to_string()
        } else {
            own[rng.below(own.len())].to_string()
        };
        team.push(PokemonSet {
            species: species.name.clone(),
            item,
            ability,
            moves,
            nature: dex.natures[rng.below(dex.natures.len())].name.clone(),
            stat_points: Stats::from_array(sp),
            level: 50,
            gender: None,
            extra: Default::default(),
        });
        if !champions {
            let set = team.last_mut().unwrap();
            set.stat_points = Stats::default();
            let mut evs = [0u8; 6];
            let mut left = 510u32;
            for _ in 0..rng.below(8) {
                let i = rng.below(6);
                let add = (rng.below(253) as u32)
                    .min(left)
                    .min(252 - u32::from(evs[i])) as u8;
                evs[i] += add;
                left -= u32::from(add);
            }
            set.extra.evs = Some(Stats::from_array(evs));
            if rng.below(2) == 0 {
                set.extra.ivs = Some(Stats::from_array(std::array::from_fn(|_| {
                    rng.below(32) as u8
                })));
            }
            set.level = match rng.below(4) {
                0 | 1 => 100,
                2 => 50,
                _ => 1 + rng.below(100) as u8,
            };
            // Gen 9: a random Tera type (Stellar among them) half the time, else the species'
            // first type, Showdown's default.
            if dex.meta.format_id.starts_with("gen9") && rng.below(2) == 0 {
                let types = [
                    "Bug", "Dark", "Dragon", "Electric", "Fairy", "Fighting", "Fire", "Flying",
                    "Ghost", "Grass", "Ground", "Ice", "Normal", "Poison", "Psychic", "Rock",
                    "Steel", "Water", "Stellar",
                ];
                set.extra.tera_type = Some(types[rng.below(types.len())].to_string());
            }
            // Gen 8: a random Dynamax Level half the time (else Showdown's 10), and a Gigantamax
            // set half the time for a species with a G-Max move the engine supports.
            if dex.meta.format_id.starts_with("gen8") {
                if rng.below(2) == 0 {
                    set.extra.dynamax_level = Some(rng.below(11) as u8);
                }
                let gmax = species
                    .can_gigantamax
                    .as_deref()
                    .and_then(|m| dex.move_id(m));
                if gmax.is_some_and(|m| is_supported_in(dex, dex.move_data(m))) && rng.below(2) == 0
                {
                    set.extra.gigantamax = true;
                }
            }
        }
    }
    team
}

/// The Champions formats that allow more than Reg M-C: the Custom Games anything, the
/// NatDex Draft Past and Unobtainable entries. Their test teams come from the mod's whole dex.
pub const CHAMPIONS_BEYOND_REG_MC: [&str; 3] = [
    "gen9championscustomgame",
    "gen9championsdoublescustomgame",
    "gen9championsnatdexdraft",
];

/// A random setup in `format` (any in-scope format: random teams from its mod's dex, or for
/// Champions formats whose legal pool lies within Reg M-C, from that pool); doubles teams have at
/// least two Pokémon. In a Champions Custom Game the levels also vary (100, 50, or any from 1:
/// the stats ignore them, damage does not).
pub fn random_setup(rng: &mut SplitMix64, format: &str, chance: ChanceMode) -> BattleSetup {
    let entry = poke_lockstep::formats::get(format).expect("an in-scope format");
    let dex = if entry.module == "champions" && !CHAMPIONS_BEYOND_REG_MC.contains(&format) {
        Dex::champions()
    } else {
        Dex::for_mod(&entry.module).expect("a mod with data")
    };
    let min_size = if entry.game_type == "doubles" { 2 } else { 1 };
    let mut teams = [
        random_team_in(dex, rng, min_size),
        random_team_in(dex, rng, min_size),
    ];
    if dex.champions && entry.battle_rules.has("mathtrunc") {
        for set in teams.iter_mut().flatten() {
            set.level = match rng.below(4) {
                0 | 1 => 100,
                2 => 50,
                _ => 1 + rng.below(100) as u8,
            };
        }
    }
    BattleSetup {
        format: format.into(),
        chance,
        teams,
    }
}

/// Two different sample teams, picked at random, in the VGC format.
pub fn sample_setup(rng: &mut SplitMix64, chance: ChanceMode) -> BattleSetup {
    static TEAMS: OnceLock<Vec<Vec<PokemonSet>>> = OnceLock::new();
    let teams = TEAMS.get_or_init(|| {
        sample_teams(TeamSplit::All)
            .into_iter()
            .map(|t| t.sets)
            .collect()
    });
    let first = rng.below(teams.len());
    let second = (first + 1 + rng.below(teams.len() - 1)) % teams.len();
    BattleSetup {
        format: VGC.into(),
        chance,
        teams: [teams[first].clone(), teams[second].clone()],
    }
}

/// The first step where the engine's state dump or decision differs from Showdown's, described
/// for a test failure, or `None` if they agree throughout. Every step Showdown reached is
/// compared, so a rejected choice is reported only when the states agreed up to it (otherwise the
/// first state difference is the real cause).
pub fn first_mismatch(
    label: &str,
    job: &poke_lockstep_oracle::Job,
    states: &[Battle],
    run: &poke_lockstep_oracle::OracleRun,
) -> Option<String> {
    for (step, state) in states.iter().enumerate() {
        let Some(theirs) = run.dumps.get(step) else {
            return Some(match &run.error {
                Some(error) => format!("{label} step {step}: Showdown rejected a choice: {error}"),
                None => format!("{label}: Showdown has no step {step}"),
            });
        };
        let diff = first_difference(&state.dump(), theirs, &[]);
        let decision_differs = state.decision() != run.decisions[step];
        if diff.is_some() || decision_differs {
            let last_choices = step.checked_sub(1).map(|s| &job.choices[s]);
            return Some(format!(
                "{label} step {step}: {} (engine decision {:?}, Showdown {:?}; choices {:?})",
                diff.map_or("dumps equal".to_string(), |d| d.to_string()),
                state.decision(),
                run.decisions[step],
                last_choices,
            ));
        }
    }
    None
}

/// With `ODD_TEAMS` set, alters a random battle's teams the way an unusual user
/// might, past what the format's validator allows but within what Showdown's simulator plays:
/// levels 1 to 255 (all one level, or mixed), teams cut to the fewest Pokémon the game type
/// allows (or one more), every stat point or EV at zero or the most, IVs at zero. Unset, nothing
/// changes, so the usual sweeps play the same battles.
pub fn odd_teams_if_asked(setup: &mut BattleSetup, doubles: bool, seed: u64) {
    if std::env::var_os("ODD_TEAMS").is_none() {
        return;
    }
    let rng = &mut SplitMix64(seed ^ 0x0dd7_ea35);
    const LEVELS: [u8; 8] = [1, 2, 5, 13, 50, 99, 100, 255];
    let level = LEVELS[rng.below(LEVELS.len())];
    let mixed = rng.below(2) == 0;
    for team in &mut setup.teams {
        if rng.below(3) == 0 {
            let fewest = if doubles { 2 } else { 1 };
            team.truncate(fewest + rng.below(2));
        }
        for set in team.iter_mut() {
            set.level = if mixed {
                LEVELS[rng.below(LEVELS.len())]
            } else {
                level
            };
            match rng.below(4) {
                0 => set.stat_points = Stats::from_array([0; 6]),
                1 => set.stat_points = Stats::from_array([32; 6]),
                _ => {}
            }
            if set.extra.evs.is_some() {
                match rng.below(3) {
                    0 => set.extra.evs = Some(Stats::from_array([0; 6])),
                    1 => set.extra.evs = Some(Stats::from_array([255; 6])),
                    _ => {}
                }
            }
            if rng.below(4) == 0 {
                set.extra.ivs = Some(Stats::from_array([0; 6]));
            }
        }
    }
}

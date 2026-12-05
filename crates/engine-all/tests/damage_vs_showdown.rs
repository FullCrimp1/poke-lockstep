//! Differential test: the engine's stat, PP and damage arithmetic against the pinned Showdown.
//!
//! Random singles matchups from the legal pool, each using one plain damaging move, with no
//! ability or item. Each battle runs one turn in Showdown under both forced chance modes, and the
//! resulting HP, max HP and PP must match the engine's prediction exactly. Matchups where either
//! attack would knock out are skipped, since then move order decides whether the second attack
//! happens at all.

use poke_lockstep::calc::{self, CRIT_DENOMINATORS, DamageInput};
use poke_lockstep::dex::{Category, Dex, MoveData, Species, StatArray, stat};
use poke_lockstep::support::is_plain_damaging;
use poke_lockstep_api::choice::Gimmick;
use poke_lockstep_api::{BattleSetup, ChanceMode, Choice, PokemonSet, SlotAction, Stats};

const CASES: usize = 300;

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One side of a matchup, with everything needed to predict its numbers.
#[derive(Clone)]
struct Mon {
    set: PokemonSet,
    species: &'static Species,
    stats: StatArray,
    attack: &'static MoveData,
}

fn random_mon(rng: &mut SplitMix64) -> Mon {
    let dex = Dex::champions();
    let legal: Vec<&Species> = dex.species.iter().filter(|s| s.legal).collect();
    let plain: Vec<&MoveData> = dex.moves.iter().filter(|m| is_plain_damaging(m)).collect();
    let species = legal[rng.below(legal.len())];
    let attack = plain[rng.below(plain.len())];
    let nature = &dex.natures[rng.below(dex.natures.len())];

    // Random Champions stat points: at most 32 per stat and 66 in total.
    let mut sp = [0u8; 6];
    for _ in 0..rng.below(67) {
        let i = rng.below(6);
        if sp[i] < 32 {
            sp[i] += 1;
        }
    }

    Mon {
        set: PokemonSet {
            species: species.name.clone(),
            item: None,
            ability: "No Ability".into(),
            moves: vec![attack.name.clone()],
            nature: nature.name.clone(),
            stat_points: Stats::from_array(sp),
            level: 50,
            gender: None,
            extra: Default::default(),
        },
        species,
        stats: calc::champions_stats(species.base_stats, sp, nature),
        attack,
    }
}

/// Damage `attacker` deals to `defender` in a forced chance mode; 0 for a miss or an immunity.
fn predicted_damage(attacker: &Mon, defender: &Mon, mode: ChanceMode) -> u32 {
    let chart = &Dex::champions().type_chart;
    let m = attacker.attack;
    if chart.immune(m.move_type, &defender.species.types) {
        return 0;
    }
    let crit_odds = CRIT_DENOMINATORS[usize::from(m.crit_ratio.min(4))];
    let (hits, crit, roll) = match mode {
        // Every draw is its lowest value: chance(n, d) = draw(d) < n always holds.
        ChanceMode::Min => (true, crit_odds > 0, 0),
        // Every draw is its highest: chance(n, d) holds only when n == d.
        ChanceMode::Max => (m.accuracy.is_none_or(|a| a >= 100), crit_odds == 1, 15),
        ChanceMode::Seeded { .. } => unreachable!("only forced modes are predictable"),
    };
    if !hits {
        return 0;
    }
    let (atk, def) = if m.category == Category::Physical {
        (stat::ATK, stat::DEF)
    } else {
        (stat::SPA, stat::SPD)
    };
    calc::damage(&DamageInput {
        level: 50,
        base_power: u32::from(m.base_power),
        attack: calc::boosted_stat(u32::from(attacker.stats[atk]), 0),
        defense: calc::boosted_stat(u32::from(defender.stats[def]), 0),
        spread: false,
        parental_bond_hit: None,
        protect_pierced: false,
        weather: calc::MOD_1,
        crit,
        crit_double: false,
        min_one: false,
        roll,
        stab: if attacker.species.types.contains(&m.move_type) {
            calc::MOD_1_5
        } else {
            calc::MOD_1
        },
        effectiveness: chart.effectiveness(m.move_type, &defender.species.types),
        burned_physical: false,
        screen: calc::MOD_1,
        wraps: true,
        gen4: None,
    })
}

fn job(p1: &Mon, p2: &Mon, mode: ChanceMode) -> poke_lockstep_oracle::Job {
    let lead = Choice::team(&[0]);
    let attack = Choice::Slots([
        SlotAction::Move {
            index: 0,
            target: 0,
            gimmick: Gimmick::None,
        },
        SlotAction::Pass,
    ]);
    poke_lockstep_oracle::Job {
        setup: BattleSetup {
            format: "gen9championsbssregmc".into(),
            chance: mode,
            teams: [vec![p1.set.clone()], vec![p2.set.clone()]],
        },
        choices: vec![[Some(lead), Some(lead)], [Some(attack), Some(attack)]],
    }
}

#[test]
fn single_hits_match_showdown_in_both_forced_modes() {
    let mut rng = SplitMix64(0x5eed);
    let pairs: Vec<(Mon, Mon)> = (0..CASES)
        .map(|_| (random_mon(&mut rng), random_mon(&mut rng)))
        .collect();

    let mut checked = 0;
    let mut failures = Vec::new();
    for mode in [ChanceMode::Min, ChanceMode::Max] {
        let jobs: Vec<poke_lockstep_oracle::Job> =
            pairs.iter().map(|(a, b)| job(a, b, mode)).collect();
        let runs = poke_lockstep_oracle::run_batch_cached(&jobs).expect("Showdown runs");

        for ((p1, p2), run) in pairs.iter().zip(&runs) {
            let mons = [p1, p2];
            let damage = [
                predicted_damage(p2, p1, mode),
                predicted_damage(p1, p2, mode),
            ];
            if (0..2).any(|i| damage[i] >= u32::from(mons[i].stats[stat::HP])) {
                continue; // A knockout makes the outcome depend on move order.
            }
            checked += 1;
            if let Some(error) = &run.error {
                failures.push(format!(
                    "{mode:?} {} vs {}: Showdown error {error}",
                    p1.set.species, p2.set.species
                ));
                continue;
            }
            let after = &run.dumps[2];
            for side in 0..2 {
                let mon = mons[side];
                let dump = &after.sides[side].pokemon[&0];
                let max_hp = mon.stats[stat::HP];
                let hp = (u32::from(max_hp) - damage[side]) as u16;
                let pp = calc::champions_max_pp(mon.attack.pp, mon.attack.no_pp_boosts) - 1;
                if (dump.max_hp, dump.hp, dump.pp[0]) != (max_hp, hp, i16::from(pp)) {
                    failures.push(format!(
                        "{mode:?} side {side}: {} ({}) hit by {}'s {}: showdown max/hp/pp {}/{}/{}, engine {}/{}/{}",
                        mon.set.species,
                        mon.set.nature,
                        mons[1 - side].set.species,
                        mons[1 - side].attack.name,
                        dump.max_hp,
                        dump.hp,
                        dump.pp[0],
                        max_hp,
                        hp,
                        pp
                    ));
                }
            }
        }
    }

    eprintln!("checked {checked} battles against Showdown");
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        checked >= CASES,
        "only {checked} battles were checked; too many knockouts were skipped"
    );
}

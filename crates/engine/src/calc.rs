//! Showdown's battle arithmetic, reproduced exactly.
//!
//! Showdown does its maths in JavaScript doubles and truncates with `>>> 0`, so every helper here
//! uses wide integers and truncates at the same points. Each function names the Showdown code it
//! mirrors.

use crate::dex::{Nature, StatArray, stat};

/// Showdown's `trunc(x)`: truncation to an unsigned 32-bit integer.
pub fn trunc(x: u64) -> u32 {
    x as u32
}

/// A damage or stat modifier, in Showdown's 4096ths.
pub type Modifier = u32;

pub const MOD_1: Modifier = 4096;
pub const MOD_0_5: Modifier = 2048;
pub const MOD_0_75: Modifier = 3072;
pub const MOD_1_5: Modifier = 6144;

/// Showdown's `battle.modify(value, modifier)`: multiply, then round to nearest with halves down.
/// `chainModify`: combine two modifiers, rounding to the nearest 4096th (halves up).
pub fn chain_modify(previous: Modifier, next: Modifier) -> Modifier {
    ((previous * next + 2048) >> 12) as Modifier
}

pub fn modify(value: u32, modifier: Modifier) -> u32 {
    trunc((u64::from(trunc(u64::from(value) * u64::from(modifier))) + 2048 - 1) / 4096)
}

/// A stat at level 50 under Champions rules (`statModify` in the Champions mod): stat points add
/// directly, IVs are always 31, and natures apply with 16-bit truncation.
pub fn champions_stats(base: StatArray, stat_points: [u8; 6], nature: &Nature) -> StatArray {
    let mut out = [0u16; 6];
    for (i, value) in out.iter_mut().enumerate() {
        let sp = u32::from(stat_points[i]);
        let base = u32::from(base[i]);
        if i == stat::HP {
            *value = (base + sp + 75) as u16;
            continue;
        }
        let mut stat = base + sp + 20;
        if nature.plus == Some(i) {
            stat = trunc(u64::from(trunc(u64::from(stat) * 110) % 65536) / 100);
        } else if nature.minus == Some(i) {
            stat = trunc(u64::from(trunc(u64::from(stat) * 90) % 65536) / 100);
        }
        *value = stat as u16;
    }
    out
}

/// Max PP under Champions rules (`calculatePP` in the Champions mod).
pub fn champions_max_pp(base_pp: u8, no_pp_boosts: bool) -> u8 {
    if no_pp_boosts {
        base_pp
    } else {
        debug_assert!(
            base_pp.is_multiple_of(5),
            "PP boosts assume a multiple of 5"
        );
        (base_pp / 5 + 1) * 4
    }
}

/// A stat after its stage (`calculateStat` without events): x1.5 per positive stage up to x4,
/// divided the same way for negative stages.
pub fn boosted_stat(stat: u32, stage: i8) -> u32 {
    let stage = stage.clamp(-6, 6);
    let steps = u32::from(stage.unsigned_abs());
    if stage >= 0 {
        stat * (2 + steps) / 2
    } else {
        stat * 2 / (2 + steps)
    }
}

/// `getConfusionDamage`: a typeless hit with the user's own Attack and Defense after their stages.
/// No critical hit, STAB, effectiveness or burn; 16-bit damage before the random roll; at least 1.
pub fn confusion_damage(level: u8, attack: u32, defense: u32, base_power: u32, roll: u32) -> u32 {
    let level_factor = u64::from(trunc(u64::from(2 * u32::from(level) / 5 + 2)));
    let base = trunc(
        u64::from(trunc(
            u64::from(trunc(
                level_factor * u64::from(base_power) * u64::from(attack),
            )) / u64::from(defense),
        )) / 50,
    ) + 2;
    let base = base & 0xffff;
    let damage = trunc(u64::from(trunc(u64::from(base) * u64::from(100 - roll))) / 100);
    damage.max(1)
}

/// Critical-hit odds as `1 / CRIT_DENOMINATORS[ratio]` for ratios 1 to 4 (Gen 7+).
pub const CRIT_DENOMINATORS: [u32; 5] = [0, 24, 8, 2, 1];

/// The inputs to one hit's damage, after stats and boosts are settled.
#[derive(Debug, Clone, Copy)]
pub struct DamageInput {
    pub level: u8,
    pub base_power: u32,
    /// The attacking stat after stages and modifiers.
    pub attack: u32,
    /// The defending stat after stages and modifiers.
    pub defense: u32,
    /// The move hit more than one target.
    pub spread: bool,
    /// The second hit of a Parental Bond move: a quarter.
    pub parental_bond_hit: bool,
    /// The move pierced the target's protection (Piercing Drill, Unseen Fist): a quarter, after
    /// the other final modifiers.
    pub protect_pierced: bool,
    /// Rain or sun's modifier for the move's type.
    pub weather: Modifier,
    pub crit: bool,
    /// The damage-roll draw, 0 to 15 (0 is the top roll).
    pub roll: u32,
    /// STAB's modifier (`ModifySTAB`: 1.5, 2 with Adaptability), MOD_1 without STAB.
    pub stab: Modifier,
    /// Summed type effectiveness, +1 per weakness and -1 per resistance.
    pub effectiveness: i8,
    /// The attacker is burned and the move is physical.
    pub burned_physical: bool,
    /// Reflect, Light Screen or Aurora Veil's modifier (`ModifyDamage`), MOD_1 when none.
    pub screen: Modifier,
}

/// Damage for one hit: the end of `getDamage` followed by `modifyDamage` (Champions mod), with no
/// abilities or items.
pub fn damage(input: &DamageInput) -> u32 {
    let level_factor = u64::from(trunc(u64::from(2 * u32::from(input.level) / 5 + 2)));
    let mut d = trunc(
        u64::from(trunc(
            u64::from(trunc(
                level_factor * u64::from(input.base_power) * u64::from(input.attack),
            )) / u64::from(input.defense),
        )) / 50,
    );

    d += 2;
    if input.spread {
        d = modify(d, MOD_0_75);
    } else if input.parental_bond_hit {
        d = modify(d, 1024);
    }
    if input.weather != MOD_1 {
        d = modify(d, input.weather);
    }
    if input.crit {
        d = trunc(u64::from(d) * 3 / 2);
    }
    d = trunc(u64::from(trunc(u64::from(d) * u64::from(100 - input.roll))) / 100);
    if input.stab != MOD_1 {
        d = modify(d, input.stab);
    }
    let effectiveness = input.effectiveness.clamp(-6, 6);
    for _ in 0..effectiveness.max(0) {
        d *= 2;
    }
    for _ in 0..(-effectiveness).max(0) {
        d /= 2;
    }
    if input.burned_physical {
        d = modify(d, MOD_0_5);
    }
    if input.screen != MOD_1 {
        d = modify(d, input.screen);
    }
    if input.protect_pierced {
        d = modify(d, 1024);
    }
    if d == 0 {
        return 1;
    }
    d % 65536
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dex::Dex;

    #[test]
    fn modify_rounds_to_nearest_with_halves_down_like_showdown() {
        // Expected values taken from Showdown's battle.modify at the pinned commit.
        assert_eq!(modify(3, MOD_1_5), 4); // 4.5 -> 4
        assert_eq!(modify(5, MOD_1_5), 7); // 7.5 -> 7
        assert_eq!(modify(100, MOD_0_75), 75);
        assert_eq!(modify(101, MOD_0_75), 76); // 75.75 -> 76
        assert_eq!(modify(7, MOD_1), 7);
    }

    #[test]
    fn champions_stats_match_known_values() {
        // Garchomp, Jolly, 32 Atk / 32 Spe / 2 HP: the standard 252/252 spread in Champions.
        let dex = Dex::get();
        let garchomp = dex.species(dex.species_id("Garchomp").unwrap());
        let jolly = dex.nature(dex.nature_id("Jolly").unwrap());
        let stats = champions_stats(garchomp.base_stats, [2, 32, 0, 0, 0, 32], jolly);
        // HP 108 + 2 + 75; Atk 130 + 32 + 20; Def 95 + 20; SpA (80 + 20) * 0.9; SpD 85 + 20;
        // Spe (102 + 32 + 20) * 1.1 = 169.4.
        assert_eq!(stats, [185, 182, 115, 90, 105, 169]);
    }

    #[test]
    fn champions_pp_formula() {
        assert_eq!(champions_max_pp(15, false), 16);
        assert_eq!(champions_max_pp(10, false), 12);
        assert_eq!(champions_max_pp(5, false), 8);
        assert_eq!(champions_max_pp(20, false), 20);
        assert_eq!(champions_max_pp(1, true), 1);
    }

    #[test]
    fn stat_stages() {
        assert_eq!(boosted_stat(100, 1), 150);
        assert_eq!(boosted_stat(100, 6), 400);
        assert_eq!(boosted_stat(100, -1), 66);
        assert_eq!(boosted_stat(100, -6), 25);
        assert_eq!(boosted_stat(101, 1), 151);
    }
}

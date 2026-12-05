//! Showdown's battle arithmetic, reproduced exactly.
//!
//! Showdown does its maths in JavaScript doubles and truncates with `>>> 0`, so every helper here
//! uses wide integers and truncates at the same points. Each function names the Showdown code it
//! mirrors.

use poke_lockstep_api::PokemonSet;

use crate::dex::{Nature, Species, StatArray, stat};

/// Showdown's `trunc(x)`: truncation to an unsigned 32-bit integer.
pub fn trunc(x: u64) -> u32 {
    x as u32
}

/// `tr(x / defense)` in the damage formulas. A Defense or Special Defense of 0 (a +Def or +SpD
/// Eternatus-Eternamax at exactly 596 before its nature: the nature's 16-bit truncation leaves
/// 0) makes the quotient Infinity, which `>>> 0` turns into 0. Custom Games, whose `trunc` would
/// keep Infinity, never wrap a nature, so never see a 0.
fn over_defense(x: u64, defense: u32) -> u64 {
    x.checked_div(u64::from(defense)).unwrap_or(0)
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
        *value = natured(base + sp + 20, i, nature, true) as u16;
    }
    out
}

/// A stat under Champions' Level Clause Mod (`statModify` in the Champions mod, Champions Random
/// Battles): the mainline formula at the set's level, IVs always 31, where the first stat point
/// counts 1 and each further one 2 (`max(2 * points - 1, 0)`), then the nature as usual.
pub fn champions_level_stats(
    base: StatArray,
    stat_points: [u8; 6],
    level: u8,
    nature: &Nature,
) -> StatArray {
    let level = u32::from(level);
    let mut out = [0u16; 6];
    for (i, value) in out.iter_mut().enumerate() {
        let points = (2 * u32::from(stat_points[i])).saturating_sub(1);
        let core = (2 * u32::from(base[i]) + 31 + points) * level / 100;
        *value = if i == stat::HP {
            core + level + 10
        } else {
            natured(core + 5, i, nature, true)
        } as u16;
    }
    out
}

/// The nature's 10% on stat `i`, with Showdown's 16-bit truncation (`tr(tr(stat * 110, 16) /
/// 100)`) when `wraps` (a stat over 595: a +Def Eternatus-Eternamax with 252 EVs gets 3). A
/// Custom Game's `trunc` is Math.trunc, which ignores the bits.
fn natured(stat: u32, i: usize, nature: &Nature, wraps: bool) -> u32 {
    let cut = |product: u32| if wraps { product % 65536 } else { product };
    if nature.plus == Some(i) {
        trunc(u64::from(cut(trunc(u64::from(stat) * 110))) / 100)
    } else if nature.minus == Some(i) {
        trunc(u64::from(cut(trunc(u64::from(stat) * 90))) / 100)
    } else {
        stat
    }
}

/// A stat at any level from EVs and IVs (`statModify` in sim/battle.ts, every mod but Champions):
/// HP is `(2 * base + IV + EV / 4 + 100) * level / 100 + 10`, the others
/// `(2 * base + IV + EV / 4) * level / 100 + 5` and then the nature, each step truncated.
///
/// Gens 1-2 have no override: their DVs are IVs of twice the DV ([`Spread::of_set`] rounds odd
/// IVs down) and stat experience is EVs, so the same formula gives their stats (Showdown's
/// approximation: 255 EVs count 63, where the cartridge's 65535 stat experience counts 64). Special
/// is SpA and SpD with equal base stats; the validator, not the battle, makes their DVs and EVs
/// equal and derives the HP DV from the others. A nature still applies there if the set has one:
/// the validator would have made it Serious. `wraps`: the nature's 16-bit truncation applies
/// (not in Custom Games: [`StatFormula::CustomGame`]).
pub fn standard_stats(
    base: StatArray,
    spread: Spread,
    level: u8,
    nature: &Nature,
    wraps: bool,
) -> StatArray {
    let level = u32::from(level);
    let mut out = [0u16; 6];
    for (i, value) in out.iter_mut().enumerate() {
        let core = 2 * u32::from(base[i]) + u32::from(spread.ivs[i]) + u32::from(spread.evs[i]) / 4;
        *value = if i == stat::HP {
            (core + 100) * level / 100 + 10
        } else {
            natured(core * level / 100 + 5, i, nature, wraps)
        } as u16;
    }
    out
}

/// A set's EVs and IVs as the battle reads them (`set.evs`, `set.ivs` once the Pokemon
/// constructor has clamped them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Spread {
    /// EVs, or Champions' stat points (Showdown keeps both in `set.evs`).
    pub evs: [u8; 6],
    pub ivs: [u8; 6],
}

impl Spread {
    /// Champions' stat points with the only IVs Champions has.
    pub fn stat_points(points: [u8; 6]) -> Spread {
        Spread {
            evs: points,
            ivs: [31; 6],
        }
    }

    /// The set's EVs (else its stat points, as the Showdown driver sends them) and IVs (else 31
    /// each), as the Pokemon constructor leaves them in `generation`: IVs at most 31 (EVs fit the
    /// 255 cap already), and in gens 1-2 even, since DVs are stored as IVs (`ivs[stat] &= 30`).
    pub fn of_set(set: &PokemonSet, generation: u8) -> Spread {
        let evs = set.extra.evs.unwrap_or(set.stat_points).to_array();
        let mut ivs = set
            .extra
            .ivs
            .map_or([31; 6], |ivs| ivs.to_array().map(|iv| iv.min(31)));
        if generation <= 2 {
            ivs = ivs.map(|iv| iv & 30);
        }
        Spread { evs, ivs }
    }
}

/// Which `statModify` a battle's mod uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatFormula {
    /// The champions mod's override: [`champions_stats`].
    Champions,
    /// The champions mod's override under Level Clause Mod (its Random Battles):
    /// [`champions_level_stats`].
    ChampionsLevel,
    /// sim/battle.ts: [`standard_stats`].
    Standard,
    /// sim/battle.ts in a Custom Game, whose `battle.trunc` (Math.trunc) ignores bit widths:
    /// [`standard_stats`] without the nature's 16-bit truncation.
    CustomGame,
}

/// A Pokémon's stored stats as `setSpecies` sets them (`spreadModify`, then the species' fixed
/// max HP, Shedinja's 1); `stats[HP]` is its max HP.
pub fn stored_stats(
    formula: StatFormula,
    species: &Species,
    spread: Spread,
    level: u8,
    nature: &Nature,
) -> StatArray {
    let mut stats = match formula {
        StatFormula::Champions => champions_stats(species.base_stats, spread.evs, nature),
        StatFormula::ChampionsLevel => {
            champions_level_stats(species.base_stats, spread.evs, level, nature)
        }
        StatFormula::Standard => standard_stats(species.base_stats, spread, level, nature, true),
        StatFormula::CustomGame => standard_stats(species.base_stats, spread, level, nature, false),
    };
    if let Some(hp) = species.max_hp {
        stats[stat::HP] = hp;
    }
    stats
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

/// Max PP in the base game (`calculatePP` in sim/battle.ts): every Pokémon has 3 PP Ups on each
/// move but Trump Card (and moves with `noPPBoosts`, which keep their PP), so `pp * 8 / 5`; in
/// gens 1-2 a 40 PP move gets 61, not 64.
pub fn max_pp(generation: u8, base_pp: u8, no_pp_boosts: bool, id: &str) -> u8 {
    let ups = if id == "trumpcard" { 0 } else { 3 };
    calculate_pp(generation, base_pp, no_pp_boosts, ups)
}

/// `Battle.calculatePP(move, ppUps)`: a move's max PP with `ups` PP Ups.
pub fn calculate_pp(generation: u8, base_pp: u8, no_pp_boosts: bool, ups: u32) -> u8 {
    if no_pp_boosts {
        return base_pp;
    }
    let pp = u32::from(base_pp) * (5 + ups) / 5;
    let pp = if generation <= 2 && base_pp == 40 {
        pp - ups
    } else {
        pp
    };
    pp as u8
}

/// `Dex.getHiddenPower(ivs).type`: from gen 3 the IVs' lowest bits (in the order HP, Attack,
/// Defense, Speed, Special Attack, Special Defense) pick one of 16 types; in gens 1-2 the
/// Attack and Defense DVs (the IVs halved) do. `ivs` are in stat order.
/// Hidden Power's power before gen 6 (`getHiddenPower`): from the IVs' second bits,
/// `trunc(x * 40 / 63) + 30` (gens 3 to 5; gens 6 on: 60).
pub fn hidden_power_power(ivs: [u8; 6], generation: u8) -> u8 {
    // Gens 1-2 (dex getHiddenPower): from the DVs' high bits and the Special DV's low two.
    if generation <= 2 {
        let dv = |s: usize| u32::from(ivs[s] / 2);
        let (atk, def, spe, spc) = (dv(stat::ATK), dv(stat::DEF), dv(stat::SPE), dv(stat::SPA));
        let high = (spc >> 3) + 2 * (spe >> 3) + 4 * (def >> 3) + 8 * (atk >> 3);
        return ((5 * high + spc % 4) / 2 + 31) as u8;
    }
    let order = [
        stat::HP,
        stat::ATK,
        stat::DEF,
        stat::SPE,
        stat::SPA,
        stat::SPD,
    ];
    let x: u32 = order
        .iter()
        .enumerate()
        .map(|(i, &s)| u32::from((ivs[s] / 2) % 2) << i)
        .sum();
    (x * 40 / 63 + 30) as u8
}

pub fn hidden_power_type(ivs: [u8; 6], generation: u8) -> crate::types::Type {
    use crate::types::Type::*;
    const TYPES: [crate::types::Type; 16] = [
        Fighting, Flying, Poison, Ground, Rock, Bug, Ghost, Steel, Fire, Water, Grass, Electric,
        Psychic, Ice, Dragon, Dark,
    ];
    if generation <= 2 {
        let (atk, def) = (ivs[stat::ATK] / 2, ivs[stat::DEF] / 2);
        return TYPES[usize::from(4 * (atk % 4) + def % 4)];
    }
    let order = [
        stat::HP,
        stat::ATK,
        stat::DEF,
        stat::SPE,
        stat::SPA,
        stat::SPD,
    ];
    let x: u32 = order
        .iter()
        .enumerate()
        .map(|(i, &s)| u32::from(ivs[s] % 2) << i)
        .sum();
    TYPES[(x * 15 / 63) as usize]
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
/// No critical hit, STAB, effectiveness or burn; 16-bit damage before the random roll (`wraps`:
/// not in Custom Games, whose `trunc` is Math.trunc); at least 1.
pub fn confusion_damage(
    level: u8,
    attack: u32,
    defense: u32,
    base_power: u32,
    roll: u32,
    wraps: bool,
) -> u32 {
    let level_factor = u64::from(trunc(u64::from(2 * u32::from(level) / 5 + 2)));
    let base = trunc(
        u64::from(trunc(over_defense(
            u64::from(trunc(
                level_factor * u64::from(base_power) * u64::from(attack),
            )),
            defense,
        ))) / 50,
    ) + 2;
    let base = if wraps { base & 0xffff } else { base };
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
    /// The second hit of a Parental Bond move: its modifier (a quarter; a half in gen 6).
    pub parental_bond_hit: Option<Modifier>,
    /// The move pierced the target's protection (Piercing Drill, Unseen Fist): a quarter, after
    /// the other final modifiers.
    pub protect_pierced: bool,
    /// Rain or sun's modifier for the move's type.
    pub weather: Modifier,
    pub crit: bool,
    /// A critical hit doubles the damage (gens 5 and before) instead of 1.5.
    pub crit_double: bool,
    /// Gen 5 sets a damage of 0 to 1 before the final modifiers (screens), not after them.
    pub min_one: bool,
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
    /// modifyDamage's last `tr(baseDamage, 16)` cuts the damage to 16 bits (not in Custom Games,
    /// whose `trunc` is Math.trunc).
    pub wraps: bool,
    /// Gen 4's modifyDamage (data/mods/gen4/scripts.ts), in DPP's stages; `screen` is then its
    /// final ModifyDamage modifier.
    pub gen4: Option<Gen4Stages>,
}

/// The modifiers of gen 4's damage stages besides weather, crit, STAB and type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gen4Stages {
    /// ModifyDamagePhase1 (the screens, Flash Fire), chained: MOD_1 when none.
    pub phase1: Modifier,
    /// ModifyDamagePhase2's handlers (Life Orb 1.3, the Metronome item, Me First 1.5), each
    /// multiplying the damage as a float in handler order, floored once after: 1.0 when unused.
    pub phase2: [f64; 3],
    /// Gen 3's modifyDamage (data/mods/gen3/scripts.ts): the spread modifier is 0.5 (the caller
    /// sets `spread` only for an allAdjacentFoes move), a physical move's damage is at least 1
    /// before the +2, and the roll comes last, after ModifyDamage.
    pub gen3: bool,
    /// The move is physical (gen 3's at-least-1 after the weather).
    pub physical: bool,
}

/// Damage for one hit: the end of `getDamage` followed by `modifyDamage` (Champions mod), with no
/// abilities or items.
pub fn damage(input: &DamageInput) -> u32 {
    if let Some(stages) = input.gen4 {
        return damage_gen4(input, stages);
    }
    let level_factor = u64::from(trunc(u64::from(2 * u32::from(input.level) / 5 + 2)));
    let mut d = trunc(
        u64::from(trunc(over_defense(
            u64::from(trunc(
                level_factor * u64::from(input.base_power) * u64::from(input.attack),
            )),
            input.defense,
        ))) / 50,
    );

    d += 2;
    if input.spread {
        d = modify(d, MOD_0_75);
    } else if let Some(bond) = input.parental_bond_hit {
        d = modify(d, bond);
    }
    if input.weather != MOD_1 {
        d = modify(d, input.weather);
    }
    if input.crit {
        d = if input.crit_double {
            trunc(u64::from(d) * 2)
        } else {
            trunc(u64::from(d) * 3 / 2)
        };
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
    if input.min_one && d == 0 {
        d = 1;
    }
    if input.screen != MOD_1 {
        d = modify(d, input.screen);
    }
    if input.protect_pierced {
        d = modify(d, 1024);
    }
    // (`gen !== 5`: gen 5's 1 came before the final modifiers, which may take it to 0.)
    if d == 0 && !input.min_one {
        return 1;
    }
    if input.wraps { d % 65536 } else { d }
}

/// Gen 4's damage: getDamage's base (no +2 yet), then burn, ModifyDamagePhase1, the spread
/// modifier, weather, +2, a critical hit's double, ModifyDamagePhase2 (floored), the roll,
/// STAB, type (doubling, or halving and flooring, step by step), ModifyDamage, at least 1.
/// Gen 3's ([`Gen4Stages::gen3`]) differs in the spread modifier, a physical move's 1 before
/// the +2, and the roll after ModifyDamage.
fn damage_gen4(input: &DamageInput, stages: Gen4Stages) -> u32 {
    let level_factor = u64::from(trunc(u64::from(2 * u32::from(input.level) / 5 + 2)));
    let mut d = trunc(
        u64::from(trunc(
            u64::from(trunc(
                level_factor * u64::from(input.base_power) * u64::from(input.attack),
            )) / u64::from(input.defense),
        )) / 50,
    );
    if input.burned_physical {
        d = modify(d, MOD_0_5);
    }
    if stages.phase1 != MOD_1 {
        d = modify(d, stages.phase1);
    }
    if input.spread {
        d = modify(d, if stages.gen3 { MOD_0_5 } else { MOD_0_75 });
    }
    if input.weather != MOD_1 {
        d = modify(d, input.weather);
    }
    if stages.gen3 && stages.physical && d == 0 {
        d = 1;
    }
    d += 2;
    if input.crit {
        d = modify(d, 2 * MOD_1);
    }
    if stages.phase2 != [1.0; 3] {
        let mut f = f64::from(d);
        for factor in stages.phase2 {
            if factor != 1.0 {
                f *= factor;
            }
        }
        d = f.floor() as u32;
    }
    let roll = |d: u32| trunc(u64::from(trunc(u64::from(d) * u64::from(100 - input.roll))) / 100);
    if !stages.gen3 {
        d = roll(d);
    }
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
    if input.screen != MOD_1 {
        d = modify(d, input.screen);
    }
    if stages.gen3 {
        d = roll(d);
    }
    d.max(1)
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
        let dex = Dex::champions();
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
        assert_eq!(max_pp(9, 15, false, "flamethrower"), 24);
        assert_eq!(max_pp(9, 5, false, "trumpcard"), 5);
        assert_eq!(max_pp(9, 1, true, "struggle"), 1);
        assert_eq!(max_pp(9, 40, false, "growl"), 64);
        assert_eq!(max_pp(2, 40, false, "growl"), 61);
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

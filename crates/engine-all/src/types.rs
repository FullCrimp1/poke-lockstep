//! Pokémon types and the type chart.

/// The 18 types, in Showdown's (alphabetical) order, then `???` ([`Type::Unknown`]: Bide's
/// type in gen 1 and Curse's in gens 2 to 4; no chart entries, neutral both ways) and Stellar
/// (a Tera type only, and Tera Blast's type from a Stellar Pokémon; no chart entries).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Type {
    Bug,
    Dark,
    Dragon,
    Electric,
    Fairy,
    Fighting,
    Fire,
    Flying,
    Ghost,
    Grass,
    Ground,
    Ice,
    Normal,
    Poison,
    Psychic,
    Rock,
    Steel,
    Water,
    Unknown,
    Stellar,
}

impl Type {
    pub const COUNT: usize = 20;

    pub const ALL: [Type; Type::COUNT] = [
        Type::Bug,
        Type::Dark,
        Type::Dragon,
        Type::Electric,
        Type::Fairy,
        Type::Fighting,
        Type::Fire,
        Type::Flying,
        Type::Ghost,
        Type::Grass,
        Type::Ground,
        Type::Ice,
        Type::Normal,
        Type::Poison,
        Type::Psychic,
        Type::Rock,
        Type::Steel,
        Type::Water,
        Type::Unknown,
        Type::Stellar,
    ];

    pub fn name(self) -> &'static str {
        const NAMES: [&str; Type::COUNT] = [
            "Bug", "Dark", "Dragon", "Electric", "Fairy", "Fighting", "Fire", "Flying", "Ghost",
            "Grass", "Ground", "Ice", "Normal", "Poison", "Psychic", "Rock", "Steel", "Water",
            "???", "Stellar",
        ];
        NAMES[self as usize]
    }

    pub fn from_name(name: &str) -> Option<Type> {
        Type::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// How one attacking type interacts with one defending type, using Showdown's codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Matchup {
    Neutral = 0,
    Weak = 1,
    Resists = 2,
    Immune = 3,
}

/// `chart[defending][attacking]`, plus each type's immunities to effects that are not types
/// (`powder`, `par`, `brn`, `psn`, `tox`, `frz`, weather damage, ...).
#[derive(Debug, Clone)]
pub struct TypeChart(
    pub [[Matchup; Type::COUNT]; Type::COUNT],
    pub [Vec<String>; Type::COUNT],
    /// The types the mod has, in its order (`types.names()`: no Fairy before gen 6; a mod's
    /// overridden types come first).
    pub Vec<Type>,
);

impl TypeChart {
    /// The mod's types, in `types.names()` order.
    pub fn names(&self) -> &[Type] {
        &self.2
    }

    /// Showdown's `getImmunity(effect, types)` for non-type effects: immune if any type is.
    pub fn immune_to_effect(&self, effect: &str, defending: &[Type]) -> bool {
        defending
            .iter()
            .any(|&t| self.1[t as usize].iter().any(|e| e == effect))
    }

    pub fn matchup(&self, attacking: Type, defending: Type) -> Matchup {
        self.0[defending as usize][attacking as usize]
    }

    /// Showdown's `getEffectiveness` summed over the defender's types: +1 per weakness, -1 per
    /// resistance. Immunity is separate; see [`TypeChart::immune`].
    pub fn effectiveness(&self, attacking: Type, defending: &[Type]) -> i8 {
        defending
            .iter()
            .map(|&d| match self.matchup(attacking, d) {
                Matchup::Weak => 1,
                Matchup::Resists => -1,
                Matchup::Neutral | Matchup::Immune => 0,
            })
            .sum()
    }

    pub fn immune(&self, attacking: Type, defending: &[Type]) -> bool {
        defending
            .iter()
            .any(|&d| self.matchup(attacking, d) == Matchup::Immune)
    }
}

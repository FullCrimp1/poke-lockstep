//! Game data for the legal pool, loaded once from the JSON exported from Showdown.
//!
//! Entities are referred to by small integer ids ([`SpeciesId`], [`MoveId`], ...) so battle state
//! stays compact and copyable. Fields the engine does not interpret yet are kept in `extra`, so
//! support checks can see exactly which features an entity uses.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

use crate::types::{Matchup, Type, TypeChart};

// engine-all's copy of the Reg M-C pool, from its own Showdown pin (vendor/showdown-all).
const DATA: &str = include_str!("../data/all/gen9championsvgc2026regmc.json");

// Ids store their index plus one, so an `Option` of an id (an empty move slot) costs no space.
macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(std::num::NonZeroU16);

        impl $name {
            pub fn new(index: u16) -> $name {
                $name(std::num::NonZeroU16::new(index + 1).expect("fewer than 65535 entries"))
            }

            pub fn index(self) -> usize {
                usize::from(self.0.get() - 1)
            }
        }
    };
}

id_type!(SpeciesId);
id_type!(MoveId);
id_type!(AbilityId);
id_type!(ItemId);
id_type!(NatureId);

/// The data for one format's legal pool.
pub struct Dex {
    pub meta: Meta,
    /// The champions mod's data (the Reg M-C pool's file or the mod's whole dex): the battle runs
    /// Champions' mechanics (`Battle::champions`).
    pub champions: bool,
    pub species: Vec<Species>,
    pub moves: Vec<MoveData>,
    /// Struggle, used when a Pokémon has no PP left; not part of the legal pool.
    pub struggle: MoveData,
    /// The turn a Pokémon spends recharging after Hyper Beam. Showdown runs it as a move that
    /// does not exist, so it has no target type and always picks a random foe; `RandomNormal`
    /// reproduces that. `mustrecharge` cancels it before it does anything.
    pub recharge: MoveData,
    /// Curse as a Pokémon that is not a Ghost type uses it: Champions makes it target the user,
    /// in the request and from the moment the action is queued.
    pub self_curse: Option<MoveData>,
    /// Bide's unleashed hit: its onBeforeMove's `moveData` (Physical, Normal, contact and
    /// `protect` alone, no `target`, no `ignoreImmunity`), with the damage its `bide` volatile
    /// stored. `None` in a dex without Bide.
    pub bide_hit: Option<MoveData>,
    /// Gen 1's `nomove` (data/mods/gen1/scripts.ts useMove): a thawed Pokémon whose side has
    /// selected no move yet uses Fissure as a 102-power typeless Special move, not a one-hit KO,
    /// with no flags and accuracy 100 * 81 / 256 (80 of 255 in gen 1's terms).
    pub gen1_nomove: Option<MoveData>,
    /// Gen 4's confusion self-hit: getDamage's move for a number (`basePower` 40, `???`,
    /// Physical, `willCrit: false`, no flags), used typeless. `None` in an empty dex.
    pub confusion_hit: Option<MoveData>,
    /// The moves the Metronome move draws from (`metronome` flag, standard or Unobtainable), in
    /// Showdown's order (by number); empty for a legal pool's file, which has no list.
    pub metronome: Vec<MoveId>,
    pub abilities: Vec<Ability>,
    /// The abilities this mod flags `notransform` (ignoringAbility: off on a transformed
    /// Pokémon): gen9predlc adds Commander, Hadron Engine and Orichalcum Pulse to the usual ones.
    pub notransform: Vec<String>,
    pub items: Vec<Item>,
    pub natures: Vec<Nature>,
    pub type_chart: TypeChart,
    species_ids: HashMap<String, SpeciesId>,
    move_ids: HashMap<String, MoveId>,
    ability_ids: HashMap<String, AbilityId>,
    item_ids: HashMap<String, ItemId>,
    nature_ids: HashMap<String, NatureId>,
    /// The Max Moves as Dynamaxed Pokémon use them ([`Dex::max_move`]), made on first use.
    max_moves: std::sync::Mutex<HashMap<(MoveId, MoveId), &'static MoveData>>,
    /// The Z-Moves as Pokémon use them ([`Dex::z_move`]), made on first use.
    /// Keyed by the Z-Move, the move, and whether the move is a variant of the dex's entry
    /// (Curse as a non-Ghost type uses it).
    z_moves: std::sync::Mutex<HashMap<(MoveId, MoveId, bool), &'static MoveData>>,
    /// Whether each move is supported in this dex ([`crate::support::is_supported_id_in`]),
    /// worked out on first use.
    pub(crate) supported_moves: OnceLock<Vec<bool>>,
}

/// `MAX_MOVES` (sim/battle-actions.ts): each type's Max Move, and Max Guard for Status moves.
pub const MAX_MOVES: [(Type, &str); 18] = [
    (Type::Flying, "maxairstream"),
    (Type::Dark, "maxdarkness"),
    (Type::Fire, "maxflare"),
    (Type::Bug, "maxflutterby"),
    (Type::Water, "maxgeyser"),
    (Type::Ice, "maxhailstorm"),
    (Type::Fighting, "maxknuckle"),
    (Type::Electric, "maxlightning"),
    (Type::Psychic, "maxmindstorm"),
    (Type::Poison, "maxooze"),
    (Type::Grass, "maxovergrowth"),
    (Type::Ghost, "maxphantasm"),
    (Type::Ground, "maxquake"),
    (Type::Rock, "maxrockfall"),
    (Type::Fairy, "maxstarfall"),
    (Type::Steel, "maxsteelspike"),
    (Type::Normal, "maxstrike"),
    (Type::Dragon, "maxwyrmwind"),
];

#[derive(Debug, Clone, Deserialize)]
pub struct Meta {
    pub format: String,
    pub format_id: String,
    pub game_type: String,
    pub showdown_commit: String,
    /// The mod's generation (a whole mod's file has it; the Champions pool's file is gen 9).
    #[serde(rename = "gen", default = "Meta::gen9")]
    pub generation: u8,
    /// The mod (a whole mod's file has it; the Champions pool's file does not).
    #[serde(rename = "mod", default)]
    pub module: Option<String>,
}

impl Meta {
    fn gen9() -> u8 {
        9
    }
}

/// Stats in Showdown's order: hp, atk, def, spa, spd, spe.
pub type StatArray = [u16; 6];

/// Indices into a [`StatArray`].
pub mod stat {
    pub const HP: usize = 0;
    pub const ATK: usize = 1;
    pub const DEF: usize = 2;
    pub const SPA: usize = 3;
    pub const SPD: usize = 4;
    pub const SPE: usize = 5;
    pub const NAMES: [&str; 6] = ["hp", "atk", "def", "spa", "spd", "spe"];

    pub fn from_name(name: &str) -> Option<usize> {
        NAMES.iter().position(|n| *n == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    Male,
    Female,
    Genderless,
}

impl Gender {
    /// Showdown's gender letter: `M`, `F`, or `N` for genderless.
    pub fn from_letter(letter: &str) -> Option<Gender> {
        match letter {
            "M" => Some(Gender::Male),
            "F" => Some(Gender::Female),
            "N" => Some(Gender::Genderless),
            _ => None,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Gender::Male => "M",
            Gender::Female => "F",
            Gender::Genderless => "N",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Species {
    pub id: String,
    pub name: String,
    pub types: Vec<Type>,
    pub base_stats: StatArray,
    /// A fixed max HP whatever the set (`species.maxHP`: Shedinja's 1).
    pub max_hp: Option<u16>,
    /// The species' only possible gender, if it has just one.
    pub gender: Option<Gender>,
    /// Ability names by slot (`0`, `1`, `H`).
    pub abilities: BTreeMap<String, String>,
    /// Weight in hectograms, as Showdown stores it.
    pub weight_hg: u32,
    /// False for battle-only formes such as Megas.
    pub legal: bool,
    pub is_mega: bool,
    /// A Primal Reversion forme (`isPrimal`) or Ultra Necrozma (`forme` Ultra): with Megas, the
    /// formes National Dex keeps from Terastallizing.
    pub primal_or_ultra: bool,
    pub base_species: String,
    pub required_item: Option<String>,
    /// The move a Mega forme needs instead of a stone (Rayquaza-Mega: Dragon Ascent).
    pub required_move: Option<String>,
    /// For a battle-only forme, the forme it starts the battle as (`Floette-Eternal` for
    /// `Floette-Mega`): Showdown's validator rewrites a submitted set to it. Ultra Necrozma
    /// starts as either of two: empty for a forme that is not battle-only.
    pub battle_only: Vec<String>,
    /// It can still evolve (`nfe`, for Eviolite).
    pub nfe: bool,
    /// The G-Max move a Gigantamax set of the species uses (`canGigantamax`, gen 8's data only).
    pub can_gigantamax: Option<String>,
    /// The species cannot Dynamax (`cannotDynamax`: Zacian, Zamazenta, Eternatus).
    pub cannot_dynamax: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Physical,
    Special,
    Status,
}

/// Showdown's move target kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveTarget {
    Normal,
    Any,
    AdjacentAlly,
    AdjacentAllyOrSelf,
    AdjacentFoe,
    AllAdjacent,
    AllAdjacentFoes,
    Allies,
    AllySide,
    AllyTeam,
    All,
    FoeSide,
    RandomNormal,
    Scripted,
    SelfTarget,
}

impl MoveTarget {
    fn from_name(name: &str) -> Option<MoveTarget> {
        Some(match name {
            "normal" => MoveTarget::Normal,
            "any" => MoveTarget::Any,
            "adjacentAlly" => MoveTarget::AdjacentAlly,
            "adjacentAllyOrSelf" => MoveTarget::AdjacentAllyOrSelf,
            "adjacentFoe" => MoveTarget::AdjacentFoe,
            "allAdjacent" => MoveTarget::AllAdjacent,
            "allAdjacentFoes" => MoveTarget::AllAdjacentFoes,
            "allies" => MoveTarget::Allies,
            "allySide" => MoveTarget::AllySide,
            "allyTeam" => MoveTarget::AllyTeam,
            "all" => MoveTarget::All,
            "foeSide" => MoveTarget::FoeSide,
            "randomNormal" => MoveTarget::RandomNormal,
            "scripted" => MoveTarget::Scripted,
            "self" => MoveTarget::SelfTarget,
            _ => return None,
        })
    }

    /// Does a choice for this move have to name a target?
    pub fn needs_choice(self) -> bool {
        matches!(
            self,
            MoveTarget::Normal
                | MoveTarget::Any
                | MoveTarget::AdjacentAlly
                | MoveTarget::AdjacentAllyOrSelf
                | MoveTarget::AdjacentFoe
        )
    }
}

/// Move flags as a bit set. Unknown flag names fail loading, so new Showdown flags are noticed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MoveFlags(u64);

impl MoveFlags {
    pub const NAMES: [&str; 38] = [
        "allyanim",
        "bite",
        "bullet",
        "bypasssub",
        "cantusetwice",
        "charge",
        "contact",
        "dance",
        "defrost",
        "distance",
        "failcopycat",
        "failencore",
        "failinstruct",
        "failmefirst",
        "failmimic",
        "futuremove",
        "gravity",
        "heal",
        "metronome",
        "minimize",
        "mirror",
        "mustpressure",
        "noassist",
        "nonsky",
        "noparentalbond",
        "nosketch",
        "nosleeptalk",
        "powder",
        "protect",
        "pulse",
        "punch",
        "recharge",
        "reflectable",
        "slicing",
        "snatch",
        "sound",
        "wind",
        // Out of order, after the flags Champions has (the Pledges, gen 5 on).
        "pledgecombo",
    ];

    fn from_names<'a>(names: impl IntoIterator<Item = &'a String>) -> Result<Self, String> {
        let mut bits = 0;
        for name in names {
            let index = MoveFlags::NAMES
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("unknown move flag {name}"))?;
            bits |= 1 << index;
        }
        Ok(MoveFlags(bits))
    }

    /// Whether the move has flag `name`. Always inlined and a `match` (in [`MoveFlags::NAMES`]
    /// order, which a test checks), so with a literal name the lookup folds away at compile time:
    /// a search calls this in its hottest code.
    #[inline(always)]
    pub fn has(self, name: &str) -> bool {
        let index = match name {
            "allyanim" => 0,
            "bite" => 1,
            "bullet" => 2,
            "bypasssub" => 3,
            "cantusetwice" => 4,
            "charge" => 5,
            "contact" => 6,
            "dance" => 7,
            "defrost" => 8,
            "distance" => 9,
            "failcopycat" => 10,
            "failencore" => 11,
            "failinstruct" => 12,
            "failmefirst" => 13,
            "failmimic" => 14,
            "futuremove" => 15,
            "gravity" => 16,
            "heal" => 17,
            "metronome" => 18,
            "minimize" => 19,
            "mirror" => 20,
            "mustpressure" => 21,
            "noassist" => 22,
            "nonsky" => 23,
            "noparentalbond" => 24,
            "nosketch" => 25,
            "nosleeptalk" => 26,
            "powder" => 27,
            "protect" => 28,
            "pulse" => 29,
            "punch" => 30,
            "recharge" => 31,
            "reflectable" => 32,
            "slicing" => 33,
            "snatch" => 34,
            "sound" => 35,
            "wind" => 36,
            "pledgecombo" => 37,
            _ => panic!("unknown move flag {name}"),
        };
        self.0 & (1 << index) != 0
    }
}

#[derive(Debug, Clone)]
pub struct MoveData {
    pub id: String,
    /// The move's id in the dex (`Dex::move_id` of `id`, kept so hot code need not look it
    /// up); `None` for Struggle and the recharge turn, which are not in the move list.
    pub move_id: Option<MoveId>,
    pub name: String,
    pub move_type: Type,
    pub category: Category,
    pub base_power: u16,
    /// `None` means the move never misses.
    pub accuracy: Option<u8>,
    /// Base PP after the Champions cap, before the Champions PP formula.
    pub pp: u8,
    pub no_pp_boosts: bool,
    pub priority: i8,
    pub target: MoveTarget,
    pub flags: MoveFlags,
    pub crit_ratio: u8,
    /// Has Showdown handlers (custom code) on the move, its condition, or its secondary and
    /// self effects.
    pub scripted: bool,
    /// The engine's port of that custom code, if it has one.
    pub script: Script,
    pub handlers: Vec<String>,
    /// The data-driven effects the engine understands, parsed from `extra`.
    pub effects: MoveEffects,
    /// Every other data field, keyed by Showdown name.
    pub extra: BTreeMap<String, Value>,
    /// `maxMove.basePower`: the power of the Max Move the move becomes when Dynamaxed (gen 8's
    /// data only; 0 for a Status move, which becomes Max Guard).
    pub max_power: u8,
    /// A Max Move or a G-Max move (`isMax`).
    pub is_max: bool,
    /// For a Max Move as a Dynamaxed Pokémon uses it ([`Dex::max_move`]): the move it came from
    /// (`baseMove`). `None` for the dex's own entries.
    pub base_move: Option<MoveId>,
    /// `zMove`: what the move does as a Z-Move (gen 7 on; empty before).
    pub z_move: ZMove,
    /// `isZ`: a Z-Move by its data (Breakneck Blitz, Catastropika), or a move used as one (a
    /// status move's Z version, from [`Dex::z_move`]).
    pub is_z: bool,
    /// `isZOrMaxPowered` of a Z-Move: the move as a Pokémon uses it through its Z-Crystal
    /// ([`Dex::z_move`]). A Z-Move known as a move and used as such is `is_z` alone.
    pub z_powered: bool,
}

impl MoveData {
    /// `isZOrMaxPowered`: used as a Max Move (from Dynamax) or as a Z-Move (from a Z-Crystal).
    pub fn z_or_max_powered(&self) -> bool {
        self.base_move.is_some() || self.z_powered
    }
}

/// A move's `zMove` data: a damaging move's Z-Move power, or what a status move's Z version
/// does first (`runZPower`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZMove {
    /// `zMove.basePower`: the power of the type's Z-Move used in its place (0 for a status
    /// move, a Z-Move, a Max Move and Struggle, which have none).
    pub power: u8,
    /// `zMove.boost`: the user's stat changes.
    pub boosts: Option<Boosts>,
    /// `zMove.effect`.
    pub effect: ZEffect,
}

/// A status move's `zMove.effect` (`runZPower`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ZEffect {
    #[default]
    None,
    /// `heal`: the user heals to full.
    Heal,
    /// `healreplacement`: the Pokémon that next switches into the user's position heals to full.
    HealReplacement,
    /// `clearnegativeboost`: the user's lowered stats return to 0.
    ClearNegativeBoost,
    /// `redirect`: Follow Me's volatile for the user.
    Redirect,
    /// `crit2`: Focus Energy's volatile for the user.
    Crit2,
    /// `curse`: a Ghost type heals to full, any other gets +1 Attack.
    Curse,
}

impl ZMove {
    fn parse(value: Option<&Value>) -> Result<ZMove, String> {
        let Some(value) = value else {
            return Ok(ZMove::default());
        };
        let effect = match value.get("effect").and_then(Value::as_str) {
            None => ZEffect::None,
            Some("heal") => ZEffect::Heal,
            Some("healreplacement") => ZEffect::HealReplacement,
            Some("clearnegativeboost") => ZEffect::ClearNegativeBoost,
            Some("redirect") => ZEffect::Redirect,
            Some("crit2") => ZEffect::Crit2,
            Some("curse") => ZEffect::Curse,
            Some(other) => return Err(format!("unknown Z effect {other}")),
        };
        Ok(ZMove {
            power: value
                .get("basePower")
                .and_then(Value::as_u64)
                .map_or(0, |p| p as u8),
            boosts: parse_boosts(value.get("boost")),
            effect,
        })
    }
}

/// `Z_MOVES` (sim/battle-actions.ts): the Z-Move each type's damaging moves become.
pub const Z_MOVES: [(Type, &str); 18] = [
    (Type::Poison, "aciddownpour"),
    (Type::Fighting, "alloutpummeling"),
    (Type::Dark, "blackholeeclipse"),
    (Type::Grass, "bloomdoom"),
    (Type::Normal, "breakneckblitz"),
    (Type::Rock, "continentalcrush"),
    (Type::Steel, "corkscrewcrash"),
    (Type::Dragon, "devastatingdrake"),
    (Type::Electric, "gigavolthavoc"),
    (Type::Water, "hydrovortex"),
    (Type::Fire, "infernooverdrive"),
    (Type::Ghost, "neverendingnightmare"),
    (Type::Bug, "savagespinout"),
    (Type::Psychic, "shatteredpsyche"),
    (Type::Ice, "subzeroslammer"),
    (Type::Flying, "supersonicskystrike"),
    (Type::Ground, "tectonicrage"),
    (Type::Fairy, "twinkletackle"),
];

/// Stat stage changes in [`BOOST_NAMES`] order.
pub type Boosts = [i8; 7];

/// Showdown's boost ids, in the order of [`Boosts`].
pub const BOOST_NAMES: [&str; 7] = ["atk", "def", "spa", "spd", "spe", "accuracy", "evasion"];

/// A move's data-driven effects. Fields with shapes the engine does not handle are left out here
/// and refused by [`crate::support`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveEffects {
    /// Stat changes applied to each target (`boosts`).
    pub boosts: Option<Boosts>,
    /// Stat changes applied to the user once per move (`self.boosts`), with an optional chance.
    pub self_boosts: Option<(Option<u8>, Boosts)>,
    /// Chance-based extra effects on each target (`secondaries`).
    pub secondaries: Vec<Secondary>,
    /// Stat changes to the user after a successful hit (`selfBoost.boosts`, Clanging Scales).
    pub self_boost: Option<Boosts>,
    /// Fraction of damage dealt taken back as recoil.
    pub recoil: Option<(u32, u32)>,
    /// Fraction of damage dealt restored to the user.
    pub drain: Option<(u32, u32)>,
    /// Fraction of the target's max HP restored.
    pub heal: Option<(u32, u32)>,
    /// The move ignores type immunity (`ignoreImmunity: true`, set on every status move).
    pub ignore_immunity: bool,
    /// Non-volatile status inflicted on each target (`status`, Showdown id).
    pub status: Option<String>,
    /// Volatile condition added to each target (`volatileStatus`, Showdown id).
    pub volatile_status: Option<String>,
    /// Volatile condition added to the user for each target hit (`self.volatileStatus`).
    pub self_volatile: Option<String>,
    /// The user switches out after hitting (`selfSwitch: true`, U-turn).
    pub self_switch: bool,
    /// The target is dragged out for a random replacement (`forceSwitch`, Roar, Dragon Tail).
    pub force_switch: bool,
    /// Thaws a frozen target it hits (`thawsTarget`, Scald and others).
    pub thaws_target: bool,
    /// Number of hits, as an inclusive range (`multihit`; a fixed count has equal ends).
    pub multihit: Option<(u8, u8)>,
    /// Accuracy is checked again for each hit after the first (`multiaccuracy`).
    pub multiaccuracy: bool,
    /// Always a critical hit, with no roll (`willCrit`).
    pub will_crit: bool,
    /// Ignores the target's defensive stat stages (`ignoreDefensive`).
    pub ignore_defensive: bool,
    /// Ignores the target's evasion stage when checking accuracy (`ignoreEvasion`).
    pub ignore_evasion: bool,
    /// Uses the target's attacking stat and stages (`overrideOffensivePokemon: 'target'`).
    pub offense_from_target: bool,
    /// The stat used to attack or defend instead of the category's (`overrideOffensiveStat`,
    /// `overrideDefensiveStat`), as a [`stat`] index.
    pub offensive_stat: Option<usize>,
    pub defensive_stat: Option<usize>,
    /// Fixed damage (`damage`): the user's level, or a number of HP.
    pub fixed_damage: Option<FixedDamage>,
    /// One-hit KO (`ohko`), with the type that is immune when it names one (Sheer Cold).
    pub ohko: Option<Option<Type>>,
    /// The user faints (`selfdestruct`).
    pub selfdestruct: Option<SelfDestruct>,
    /// Weather the move starts (`weather`).
    pub weather: Option<Weather>,
    /// Terrain the move starts (`terrain`).
    pub terrain: Option<Terrain>,
    /// Removes the target's protection after hitting it (`breaksProtect`, Feint).
    pub breaks_protect: bool,
    /// Ignores the other Pokémon's breakable abilities, as Mold Breaker's moves do
    /// (`ignoreAbility`: Sunsteel Strike, Moongeist Beam, Photon Geyser).
    pub ignore_ability: bool,
    /// Costs half the user's max HP (rounded) as recoil after dealing damage
    /// (`chloroblastRecoil`: Chloroblast).
    pub chloroblast_recoil: bool,
}

/// The terrains moves can start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Terrain {
    #[default]
    None,
    Electric,
    Grassy,
    Misty,
    Psychic,
}

impl Terrain {
    pub fn from_showdown(id: &str) -> Option<Terrain> {
        Some(match id {
            "electricterrain" => Terrain::Electric,
            "grassyterrain" => Terrain::Grassy,
            "mistyterrain" => Terrain::Misty,
            "psychicterrain" => Terrain::Psychic,
            _ => return None,
        })
    }

    pub fn showdown_id(self) -> Option<&'static str> {
        match self {
            Terrain::None => None,
            Terrain::Electric => Some("electricterrain"),
            Terrain::Grassy => Some("grassyterrain"),
            Terrain::Misty => Some("mistyterrain"),
            Terrain::Psychic => Some("psychicterrain"),
        }
    }
}

/// The weathers moves and abilities can start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Weather {
    #[default]
    None,
    Rain,
    Sun,
    Sand,
    Snow,
    /// Hail (Past in gen 9, which only the move Hail starts): 1/16 of max HP each turn to all
    /// but Ice types, and what snow does for Blizzard, Aurora Veil and the weather abilities,
    /// without snow's Defense for Ice types.
    Hail,
    /// Primordial Sea's heavy rain, Desolate Land's extremely harsh sunlight and Delta Stream's
    /// strong winds: started only by their abilities, with no duration.
    HeavyRain,
    HarshSun,
    StrongWinds,
}

impl Weather {
    /// From a move's `weather` field, which Showdown spells in mixed case.
    pub fn from_showdown(name: &str) -> Option<Weather> {
        Some(match name.to_ascii_lowercase().as_str() {
            "raindance" => Weather::Rain,
            "sunnyday" => Weather::Sun,
            "sandstorm" => Weather::Sand,
            "snowscape" => Weather::Snow,
            "hail" => Weather::Hail,
            "primordialsea" => Weather::HeavyRain,
            "desolateland" => Weather::HarshSun,
            "deltastream" => Weather::StrongWinds,
            _ => return None,
        })
    }

    pub fn showdown_id(self) -> Option<&'static str> {
        match self {
            Weather::None => None,
            Weather::Rain => Some("raindance"),
            Weather::Sun => Some("sunnyday"),
            Weather::Sand => Some("sandstorm"),
            Weather::Snow => Some("snowscape"),
            Weather::Hail => Some("hail"),
            Weather::HeavyRain => Some("primordialsea"),
            Weather::HarshSun => Some("desolateland"),
            Weather::StrongWinds => Some("deltastream"),
        }
    }

    /// The weather as `['raindance', 'primordialsea']` and `['sunnyday', 'desolateland']`
    /// checks see it: heavy rain as rain, harsh sun as sun.
    pub fn base(self) -> Weather {
        match self {
            Weather::HeavyRain => Weather::Rain,
            Weather::HarshSun => Weather::Sun,
            weather => weather,
        }
    }

    /// Snow or hail, as `isWeather(['hail', 'snowscape'])` checks see them.
    pub fn icy(self) -> bool {
        matches!(self, Weather::Snow | Weather::Hail)
    }

    /// One of the strong weathers, which only another strong weather replaces while the
    /// ability that started it stays.
    pub fn strong(self) -> bool {
        matches!(
            self,
            Weather::HeavyRain | Weather::HarshSun | Weather::StrongWinds
        )
    }
}

/// Moves whose Showdown custom code the engine implements, by behaviour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Script {
    #[default]
    None,
    /// Moves whose gen 1 versions have handlers turn/gen1.rs carries out by id (Recover and
    /// Soft-Boiled: the 255/511 glitch; Pay Day: a message): no behaviour of their own here.
    Gen1Only,
    /// Moves whose gen 2 versions have handlers turn/gen2.rs and its gen 2 branches carry out
    /// (Swagger's and Roar's and Whirlwind's onTryHit, the rampages' onMoveFail): no behaviour of
    /// their own in other gens.
    Gen2Only,
    /// Protect, Detect, Endure, Spiky Shield, King's Shield, Baneful Bunker, Burning Bulwark,
    /// Silk Trap and Obstruct: a stall check before use, then the move's volatile and `stall`.
    Protect,
    /// Fake Out and First Impression: fail after the user's first action since switching in,
    /// and (in Champions) cannot even be chosen then.
    FirstTurnOnly,
    /// Tailwind: a side condition doubling the side's speed for 4 turns.
    Tailwind,
    /// Trick Room: a field condition for 5 turns reversing speed order; using it again ends it.
    TrickRoom,
    /// Follow Me and Rage Powder: fail in singles, else draw foes' single-target moves this turn.
    Redirect,
    /// Triple Axel: base power 20 times the hit number (`basePowerCallback`).
    TripleAxel,
    /// Helping Hand: the ally's moves this turn get 1.5 times the base power; fails if the ally
    /// will not move and did not just switch in.
    HelpingHand,
    /// Wide Guard: a one-turn side condition blocking spread moves. Fails if nothing else will
    /// act; never rolls the stall counter but raises it.
    WideGuard,
    /// Quick Guard: as Wide Guard, but blocking moves with raised priority.
    QuickGuard,
    /// Crafty Shield: a one-turn side condition blocking status moves (not those aimed at their
    /// user or the field); fails if nothing else will act. No stall counter.
    CraftyShield,
    /// Mat Block: as Crafty Shield, but blocking damaging moves that Protect would, and only on
    /// the user's first turn out.
    MatBlock,
    /// Sucker Punch: fails unless the target is about to use a damaging move.
    SuckerPunch,
    /// Upper Hand: fails unless the target is about to use a damaging move with raised priority.
    UpperHand,
    /// Reflect, Light Screen, Aurora Veil (only in snow), Safeguard and Mist: 5-turn side
    /// conditions.
    Screen,
    /// Brick Break and Psychic Fangs: remove the target side's screens before hitting.
    BreakScreens,
    /// Raging Bull: breaks screens too, and takes the type of a Paldean Tauros user.
    RagingBull,
    /// Terrain moves: a 5-turn field terrain.
    Terrain,
    /// Grassy Glide: +1 priority in Grassy Terrain for a grounded user.
    GrassyGlide,
    /// Expanding Force: 1.5x power and hits all foes in Psychic Terrain for a grounded user.
    ExpandingForce,
    /// Rising Voltage: double power against a grounded target in Electric Terrain.
    RisingVoltage,
    /// Terrain Pulse: the terrain's type and double power for a grounded user.
    TerrainPulse,
    /// Misty Explosion: 1.5x power in Misty Terrain for a grounded user.
    MistyExplosion,
    /// Steel Roller: fails without terrain; removes it on hitting.
    SteelRoller,
    /// Ice Spinner: removes the terrain after hitting.
    IceSpinner,
    /// Taunt: status moves become unusable for 3 turns (one more if the target has already moved
    /// this turn).
    Taunt,
    /// Encore: locks the target into its last move for 3 turns, changing its queued move.
    Encore,
    /// Disable: blocks the target's last move for 5 turns.
    Disable,
    /// Torment: the target cannot use the same move twice in a row.
    Torment,
    /// Imprison: foes cannot use moves the user knows.
    Imprison,
    /// Throat Chop: its hit stops the target using sound moves for 2 turns.
    ThroatChop,
    /// Weather Ball: the weather's type and double power in any weather.
    WeatherBall,
    /// Thunder and Hurricane: never miss in rain, 50% accuracy in sun.
    RainAccuracy,
    /// Blizzard: never misses in snow.
    SnowAccuracy,
    /// Moonlight, Synthesis and Morning Sun: heal 1/2, 2/3 in sun, 1/4 in other weather.
    WeatherHeal,
    /// Growth: +1 Attack and Special Attack, +2 in sun.
    Growth,
    /// Ally Switch: swaps the user with its ally, with a stall-style counter on repeated use.
    AllySwitch,
    /// After You: the target moves next.
    AfterYou,
    /// Quash: the target moves after every other move.
    Quash,
    /// Instruct: the target uses its last move again, next.
    Instruct,
    /// Pollen Puff: heals an ally by half its max HP instead of damaging it.
    PollenPuff,
    /// Heal Pulse: heals the target by half its max HP, rounded up.
    HealPulse,
    /// Facade: double power with a status other than sleep, and no burn penalty.
    Facade,
    /// Venoshock and Barb Barrage: double power against a poisoned target.
    Venoshock,
    /// Hex and Infernal Parade: double power against a target with any status.
    Hex,
    /// Stored Power and Power Trip: 20 more power per positive stat stage of the user.
    StoredPower,
    /// Reversal and Flail: more power the lower the user's HP.
    Reversal,
    /// Eruption and Water Spout: power in proportion to the user's HP.
    Eruption,
    /// Hard Press: power in proportion to the target's HP.
    HardPress,
    /// Gyro Ball: more power the faster the target is than the user.
    GyroBall,
    /// Electro Ball: more power the faster the user is than the target.
    ElectroBall,
    /// Low Kick and Grass Knot: more power the heavier the target.
    LowKick,
    /// Heavy Slam and Heat Crash: more power the heavier the user is than the target.
    HeavySlam,
    /// Acrobatics: double power without an item.
    Acrobatics,
    /// Burning Jealousy: burns a target whose stats rose this turn.
    BurningJealousy,
    /// Alluring Voice: confuses a target whose stats rose this turn.
    AlluringVoice,
    /// Payback: double power unless the target has just switched in or will still move.
    Payback,
    /// Bolt Beak and Fishious Rend: double power against a target that has just switched in or
    /// will still move.
    BoltBeak,
    /// Assurance: double power against a target hurt this turn.
    Assurance,
    /// Avalanche and Revenge: double power against a target that damaged the user this turn.
    Avalanche,
    /// Lash Out: double power if the user's stats fell this turn.
    LashOut,
    /// Stomping Tantrum and Temper Flare: double power if the user's last move failed.
    StompingTantrum,
    /// Rage Fist: 50 more power per hit the user has taken, up to 350.
    RageFist,
    /// Last Respects: 50 more power per fainted teammate.
    LastRespects,
    /// Round: an ally's Round moves up to follow it, at double power.
    Round,
    /// Fickle Beam: double power 3 times in 10.
    FickleBeam,
    /// Super Fang, Ruination and Nature's Madness: damage equal to half the target's HP.
    SuperFang,
    /// Endeavor: cuts the target's HP down to the user's; fails unless the target has more.
    Endeavor,
    /// Final Gambit: damage equal to the user's HP, and the user faints.
    FinalGambit,
    /// Counter and Mirror Coat: double the damage of the last physical (Counter) or special
    /// (Mirror Coat) hit taken from a foe this turn, back at that foe's position.
    Counter,
    /// Metal Burst and Comeuppance: 1.5 times the damage of the last hit taken from a foe this
    /// turn, back at that foe's position.
    MetalBurst,
    /// Freeze-Dry: super effective against Water.
    FreezeDry,
    /// Flying Press: Flying's effectiveness added to Fighting's.
    FlyingPress,
    /// Double Shock and Burn Up: only an Electric (Fire) user can use it, and it loses that type.
    LoseType,
    /// Tri Attack and Dire Claw: the secondary inflicts one of three statuses at random.
    RandomStatus,
    /// Shell Side Arm: physical if that would deal more damage (a coin flip on a tie).
    ShellSideArm,
    /// Tera Blast: from a Terastallized user, its Tera type, physical if its Attack (boosted,
    /// unmodified) beats its Special Attack; a Stellar user's is Stellar, 100 power, and lowers
    /// its Attack and Special Attack.
    TeraBlast,
    /// Tera Starstorm: changes only for Terapagos-Stellar (Stellar, spread).
    TeraStarstorm,
    /// Sparkling Aria: cures the burns of the Pokémon it hits.
    SparklingAria,
    /// Eerie Spell: the secondary cuts 3 PP from the target's last move.
    EerieSpell,
    /// Spite: cuts 4 PP from the target's last move.
    Spite,
    /// Snipe Shot: keeps to its chosen target, past redirection (`tracksTarget`).
    SnipeShot,
    /// Dragon Darts: in doubles, its two hits go one to each foe (`smartTarget`).
    DragonDarts,
    /// Water Shuriken: its `basePowerCallback` only changes Ash-Greninja's power.
    WaterShuriken,
    /// Beat Up: one hit per healthy party member, each powered by that member's base Attack.
    BeatUp,
    /// Feint: as any move breaking Protect, but gen 4's onTry fails unless its target has
    /// `protect` (data/mods/gen4/moves.ts).
    Feint,
    /// High Jump Kick, Axe Kick and Supercell Slam: the user takes half its max HP if the move
    /// fails (misses, is blocked or hits an immune target).
    Crash,
    /// Steel Beam and Mind Blown: cost half the user's max HP, rounded, whether they hit or fail.
    SteelBeam,
    /// Glaive Rush: until its next move, the user is always hit and takes double damage.
    GlaiveRush,
    /// Belly Drum: half the user's max HP for +6 Attack; fails at half HP or less.
    BellyDrum,
    /// Clangorous Soul: a third of the user's max HP for +1 to every stat. Fillet Away: half of
    /// it for +2 Attack, Special Attack and Speed.
    ClangorousSoul,
    /// No Retreat: +1 to every stat, and the user can no longer switch out.
    NoRetreat,
    /// Roost: heals half the user's max HP, and it loses its Flying type until the turn ends.
    Roost,
    /// Rest: the user falls asleep for exactly two turns and heals fully.
    Rest,
    /// Pain Split: the user and target share their HP equally.
    PainSplit,
    /// Strength Sap: heals the user by the target's Attack, then lowers it.
    StrengthSap,
    /// Heal Bell and Aromatherapy: cure the status of every Pokémon on the user's team.
    HealBell,
    /// Wish: at the end of the next turn, the Pokémon in the user's position heals half the
    /// user's max HP.
    Wish,
    /// Healing Wish: the user faints, and the next Pokémon in its position that is hurt or has a
    /// status is fully healed. Lunar Dance: likewise, also restoring its PP (and for one that
    /// only misses PP).
    HealingWish,
    /// Revival Blessing: revives a fainted teammate the player picks, at half HP.
    RevivalBlessing,
    /// Aqua Ring, Ingrain, Salt Cure and Syrup Bomb: their volatile acts at the end of every
    /// turn (see [`crate::battle::Lingering`]).
    Lingering,
    /// Leech Seed: Grass types are immune; the seeded Pokémon feeds the seeder's position.
    LeechSeed,
    /// Curse: from a Ghost type, half its max HP to curse the target; otherwise a self-targeted
    /// -1 Speed, +1 Attack and +1 Defense.
    Curse,
    /// Yawn: the target, if it has no status, falls asleep at the end of the next turn.
    Yawn,
    /// Perish Song: every active Pokémon without it faints at the end of the third turn after.
    PerishSong,
    /// Destiny Bond: until the user's next move, a foe's move that knocks it out knocks out that
    /// foe too. Fails when used twice in a row.
    DestinyBond,
    /// Mean Look and Block: the target cannot switch out while the user is on the field.
    MeanLook,
    /// Spirit Shackle and Anchor Shot: their hit traps the target like Mean Look.
    SpiritShackle,
    /// Jaw Lock: its hit traps both the target and the user while both are on the field.
    JawLock,
    /// Octolock: traps the target and lowers its Defense and Special Defense each turn.
    Octolock,
    /// Fairy Lock: no Pokémon can switch out during the next turn.
    FairyLock,
    /// Haze: every active Pokémon's stat stages return to 0.
    Haze,
    /// Clear Smog: its hit resets the target's stat stages.
    ClearSmog,
    /// Power Swap (Attack and Special Attack), Guard Swap (Defense and Special Defense) and
    /// Heart Swap (every stage): the user and target swap those stat stages.
    StageSwap,
    /// Speed Swap: the user and target swap their Speed stats.
    SpeedSwap,
    /// Power Split (Attack and Special Attack) and Guard Split (Defense and Special Defense):
    /// the user and target both take the average of those stats.
    StatSplit,
    /// Power Trick: the user swaps its Attack and Defense stats (again to swap them back).
    PowerTrick,
    /// Topsy-Turvy: inverts the target's stat stages; fails if all are 0.
    TopsyTurvy,
    /// Acupressure: +2 to a random stat stage of the target below +6.
    Acupressure,
    /// Fell Stinger: +3 Attack if its target faints.
    FellStinger,
    /// Psych Up: the user copies the target's stat stages and critical-hit volatiles.
    PsychUp,
    /// Focus Energy (+2) and Dragon Cheer (an ally's +1, +2 for a Dragon type): critical-hit
    /// stages; each fails alongside the other.
    CritBoost,
    /// Charge: the user's next Electric move has double power.
    Charge,
    /// Stockpile: up to 3 layers, each +1 Defense and Special Defense.
    Stockpile,
    /// Spit Up: 100 power per Stockpile layer, then the layers go.
    SpitUp,
    /// Swallow: heals by Stockpile layers (1/4, 1/2, all), then the layers go.
    Swallow,
    /// Minimize: moves that stomp on small targets hit it for double damage, never missing.
    Minimize,
    /// Lock-On and Mind Reader: the user's moves at the target never miss until the end of the
    /// next turn.
    LockOn,
    /// Magnet Rise: the user is not grounded for 5 turns (fails if rooted by Ingrain).
    MagnetRise,
    /// Electrify: the target's move this turn becomes Electric.
    Electrify,
    /// Attract: a target of the opposite gender is immobilized by love half the time.
    Attract,
    /// Tidy Up: +1 Attack and Speed (it would also clear hazards and Substitutes).
    TidyUp,
    /// Baton Pass: the user switches out, passing its stat stages and most volatiles on.
    BatonPass,
    /// Parting Shot: -1 Attack and Special Attack to the target, then the user switches out if
    /// either fell.
    PartingShot,
    /// Chilly Reception: snow, then the user switches out.
    ChillyReception,
    /// Substitute: a quarter of the user's max HP for a substitute that takes others' moves.
    Substitute,
    /// Shed Tail: half the user's max HP (rounded up) for a substitute, which the user's
    /// replacement takes over as it switches out.
    ShedTail,
    /// Two-turn moves: a charge turn, then the attack (Solar Beam and Solar Blade at once in
    /// sun, Electro Shot in rain; Electro Shot, Meteor Beam and Skull Bash raise a stat as they
    /// charge; Geomancy's second turn raises the user's). Fly, Bounce, Dig, Dive, Phantom Force and Shadow Force leave
    /// the user semi-invulnerable while charging.
    TwoTurn,
    /// Focus Punch: focuses before the turn's moves (priority -3), and fails if a damaging move
    /// hit the user first.
    FocusPunch,
    /// Beak Blast: heats up before the turn's moves (priority -3), burning Pokémon that make
    /// contact with the user until it moves.
    BeakBlast,
    /// Future Sight and Doom Desire: hit the target's position at the end of the turn after
    /// next.
    FutureSight,
    /// Uproar: wakes the Pokémon on the field, and its `uproar` locks the user in for 3 turns
    /// while no one can fall asleep.
    Uproar,
    /// Stealth Rock, Spikes, Toxic Spikes, Sticky Web: an entry hazard on the foes' side.
    Hazard,
    /// Rapid Spin, Mortal Spin: after hitting, the user's side loses its hazards, and the user its
    /// Leech Seed and binding.
    RapidSpin,
    /// Ceaseless Edge (Spikes), Stone Axe (Stealth Rock): after hitting, a hazard on the foes'
    /// side.
    HazardHit,
    /// Defog: the target's evasion falls; screens and hazards on its side and hazards on the
    /// user's side go, as does the terrain.
    Defog,
    /// Court Change: the two sides swap their side conditions.
    CourtChange,
    /// Sleep Talk: usable asleep, it uses one of the user's other moves at random.
    SleepTalk,
    /// Snore: usable only asleep.
    Snore,
    /// Gravity: 5 turns of grounding everyone, better accuracy and no `gravity` moves.
    Gravity,
    /// Wonder Room (Defense and Special Defense swap) and Magic Room (no items): 5 turns, ended
    /// early by using the move again.
    Room,
    /// Smack Down: grounds its target (`smackdown`).
    SmackDown,
    /// Grav Apple: 1.5x power in Gravity.
    GravApple,
    /// Bug Bite, Pluck: a user with HP takes the target's berry and eats it.
    ItemNoop,
    /// Knock Off: 1.5x power against a target with an item, which it then knocks off.
    KnockOff,
    /// Thief, Covet: an itemless user takes the target's item after hitting.
    Steal,
    /// Corrosive Gas: the targets lose their items.
    CorrosiveGas,
    /// Fling: throws the user's item (power and effect from the item's `fling`), using it up.
    Fling,
    /// Poltergeist: fails at Try unless the target holds an item.
    Poltergeist,
    /// Belch (user ate a berry) and Stuff Cheeks (user holds a berry; Champions lets both be
    /// chosen anyway): fail at Try without.
    NeedsItem,
    /// Trick, Switcheroo: the user and the target swap items; fails if neither has one.
    ItemSwap,
    /// Recycle: the user gets back the item it last used up, if it holds none.
    Recycle,
    /// Teatime: every active Pokémon holding a berry eats it (with none, it does not fail).
    Teatime,
    /// Soak (Water) and Magic Powder (Psychic): the target becomes that type.
    SetType,
    /// Forest's Curse (Grass) and Trick-or-Treat (Ghost): the target gains that type.
    AddType,
    /// Reflect Type: the user takes the target's types.
    ReflectType,
    /// Skill Swap, Role Play, Entrainment, Simple Beam, Worry Seed: the abilities change.
    AbilityChange,
    /// Gastro Acid: the target's ability is suppressed (`gastroacid`).
    GastroAcid,
    /// Last Resort: fails until the user has used each of its other moves.
    LastResort,
    /// Magnetic Flux (Defense and Special Defense) and Gear Up (Attack and Special Attack): +1 to
    /// the user's side's Pokémon with Plus or Minus; fails if none rises.
    MagneticFlux,
    /// Aura Wheel: only Morpeko can use it.
    AuraWheel,
    /// Copycat: uses the last move used in the battle.
    Copycat,
    /// Transform: the user copies the target (species, types, stats, moves with 5 PP, stages).
    Transform,
    /// Brine: double power against a target at half its max HP or less.
    Brine,
    /// Collision Course and Electro Drift: 5461/4096 power against a target the move is super
    /// effective on.
    SuperEffectiveBoost,
    /// Psyblade: 1.5x power in Electric Terrain.
    Psyblade,
    /// Crush Grip: more power the more HP the target has (up to 120).
    CrushGrip,
    /// Judgment, Multi-Attack and Techno Blast: the type of the user's Plate (`onPlate`),
    /// Memory (`onMemory`) or Drive (`onDrive`).
    Judgment,
    /// Revelation Dance: the user's first type. (Its Tera type once Terastallized.)
    RevelationDance,
    /// Photon Geyser: physical when the user's Attack is higher than its Special Attack.
    PhotonGeyser,
    /// Bleakwind Storm, Wildbolt Storm and Sandsear Storm: never miss in rain.
    StormAccuracy,
    /// False Swipe and Hold Back: leave their target at least 1 HP.
    FalseSwipe,
    /// Dream Eater: only hits a sleeping target.
    DreamEater,
    /// Hyperspace Fury (Hoopa-Unbound) and Dark Void (Darkrai): fail for any other species.
    SpeciesOnly,
    /// Present: a random power of 40, 80 or 120, or a heal of a quarter of the target's max HP.
    Present,
    /// Incinerate: burns up the berries and Gems of the Pokémon it hits.
    Incinerate,
    /// Relic Song: Meloetta switches between its Aria and Pirouette formes after using it.
    RelicSong,
    /// Order Up: its onAfterMoveSecondarySelf boosts a commanded Dondozo by its Tatsugiri.
    OrderUp,
    /// Echoed Voice: 40 more power for each turn in a row someone used it, up to 200.
    EchoedVoice,
    /// Fury Cutter: doubles its power each time in a row it hits, up to 160.
    FuryCutter,
    /// Rollout: locks its user in for 5 turns, doubling its power with each hit (and again
    /// after Defense Curl).
    Rollout,
    /// Defense Curl: +1 Defense, and its volatile doubles Rollout's power.
    DefenseCurl,
    /// Fusion Bolt and Fusion Flare: double power right after the other worked this turn.
    Fusion,
    /// Retaliate: double power if a teammate fainted last turn.
    Retaliate,
    /// Splash, Celebrate and Happy Hour: nothing but a message. (Splash's onTry stops it under
    /// Gravity, which already stopped it at BeforeMove or, called, at ModifyMove.)
    Nothing,
    /// Teleport: fails without a Pokémon to switch in; then the user switches out.
    Teleport,
    /// Shore Up: heals half the user's max HP, 2/3 in a sandstorm.
    ShoreUp,
    /// Lunar Blessing and Jungle Healing: the user and its ally heal a quarter of their max HP
    /// and are cured of their status.
    AllyHeal,
    /// Floral Healing: heals the target half its max HP (rounded up), 2/3 in Grassy Terrain.
    FloralHealing,
    /// Take Heart: +1 Special Attack and Special Defense, and the user's status is cured.
    TakeHeart,
    /// Tar Shot: -1 Speed, and `tarshot` makes Fire moves more effective on the target.
    TarShot,
    /// Conversion: the user takes the type of its first move.
    Conversion,
    /// Conversion 2: the user takes a random type resisting the target's last move used.
    Conversion2,
    /// Sketch (for good) and Mimic (until the user switches out): the target's last move takes
    /// the place of the user's Sketch or Mimic, with its own PP.
    CopyMove,
    /// Doodle: the user and its ally take the target's ability.
    Doodle,
    /// Metronome: uses a move drawn from the mod's pool ([`Dex::metronome`]).
    Metronome,
    /// Fire, Grass and Water Pledge: an ally's other pledge still to come this turn goes right
    /// after instead (this one fails), and combines: 150 power, STAB, and Fire with a sea of
    /// fire (Fire and Grass), Grass with a swamp (Grass and Water) on the target's side, or Water
    /// with a rainbow on the user's (Water and Fire).
    Pledge,
    /// Ivy Cudgel: Water, Fire or Rock from Ogerpon's Wellspring, Hearthflame and Cornerstone
    /// formes.
    IvyCudgel,
    /// Laser Focus: `laserfocus` makes the user's moves land critical hits until the end of the
    /// next turn.
    LaserFocus,
    /// Psycho Shift: fails unless the user has a status, which it gives the target, then loses.
    PsychoShift,
    /// Purify: cures the target's status and heals the user half its max HP; NOT_FAIL with no
    /// status to cure.
    Purify,
    /// Venom Drench: -1 Attack, Special Attack and Speed to poisoned targets only.
    VenomDrench,
    /// Flower Shield: +1 Defense to every active Grass type.
    FlowerShield,
    /// Autotomize: +2 Speed (failing at +6) and 100 kg lighter while the user stays in.
    Autotomize,
    /// Gen 5's Chatter (data/mods/gen5): its confusion has no chance unless Chatot uses it.
    Chatter,
    /// Core Enforcer: suppresses the ability (`gastroacid`) of a target that has already moved
    /// this turn, through a Substitute too.
    CoreEnforcer,
    /// Thousand Arrows: Ground moves' immunity ignored (hitting Flying types and Levitate, neutral
    /// on an ungrounded Flying type), then `smackdown`.
    ThousandArrows,
    /// Thousand Waves: its hit traps the target while the user stays in.
    ThousandWaves,
    /// Spectral Thief: before its hit, the user takes the target's raised stat stages.
    SpectralThief,
    /// Nature Power: uses the terrain's move (Tri Attack without one) at the target.
    NaturePower,
    /// Ion Deluge (and Plasma Fists, for a target it hits): `iondeluge` makes Normal moves
    /// Electric for the rest of the turn.
    IonDeluge,
    /// Grudge: `grudge` until the user's next move; a move that knocks it out loses its PP.
    Grudge,
    /// Magic Coat: `magiccoat` sends this turn's reflectable moves back at their users.
    MagicCoat,
    /// Shell Trap: sets its trap before the turn's moves (priority -3); a foe's physical move
    /// hitting the user springs it, moving the attack up; otherwise it does nothing.
    ShellTrap,
    /// Refresh: cures the user's poison, paralysis or burn; fails otherwise.
    Refresh,
    /// Punishment: 60 power, 20 more per raised stage of the target, up to 200.
    Punishment,
    /// Smelling Salts (paralysis) and Wake-Up Slap (sleep, or Comatose): double power against a
    /// target with that status, which its hit then cures.
    WakeUp,
    /// Synchronoise: only hits targets sharing a type with the user.
    Synchronoise,
    /// Magnitude: a random power, from 10 to 150, drawn at its ModifyMove.
    Magnitude,
    /// Hidden Power (and its typed placeholders, `Hidden Power Fire`...): the user's Hidden Power
    /// type (`hpType`: the set's, else from its IVs).
    HiddenPower,
    /// Return and Frustration: power from the user's happiness.
    Happiness,
    /// Trump Card: more power the less PP the move slot that paid for it has left.
    TrumpCard,
    /// Flame Burst: its hit (or its hit on a Substitute) takes 1/16 of max HP from each of the
    /// target's adjacent allies.
    FlameBurst,
    /// Toxic: gen 7's onPrepareHit gives a Poison-type user `toxic` (gens 8 on: a sure hit
    /// built into the hit steps).
    Toxic,
    /// Captivate: only a target of the other gender is affected.
    Captivate,
    /// Mud Sport and Water Sport: a pseudo-weather weakening Electric (Fire) moves for 5 turns.
    Sport,
    /// Rototiller: +1 Attack and Special Attack to every grounded Grass type.
    Rototiller,
    /// Camouflage: the user becomes the terrain's type (Normal without one).
    Camouflage,
    /// Secret Power: its secondary effect follows the terrain.
    SecretPower,
    /// Natural Gift: the user's berry's type and power (`naturalGift`); the berry is used up.
    NaturalGift,
    /// Lucky Chant: `luckychant` keeps critical hits off the user's side for 5 turns.
    LuckyChant,
    /// Foresight and Odor Sleuth (`foresight`), Miracle Eye (`miracleeye`): the target's type
    /// immunity to Normal and Fighting (Psychic) moves and its raised evasion stop counting;
    /// each fails on a target with the other.
    Identify,
    /// Embargo: `embargo`, 5 turns of the target's item doing nothing.
    Embargo,
    /// Heal Block (the move): `healblock` on both foes for 5 turns.
    HealBlock,
    /// Nightmare: `nightmare` on a sleeping target, a quarter of its max HP each turn.
    Nightmare,
    /// Telekinesis: `telekinesis` lifts the target for 3 turns; every move but a one-hit KO hits
    /// it.
    Telekinesis,
    /// Powder: `powder`, for the turn: a Fire move the target uses fails and costs it a quarter
    /// of its max HP.
    Powder,
    /// Rage: its user's `rage` raises its Attack for each damaging hit until its next move.
    Rage,
    /// Spotlight: `spotlight` makes the target draw its foes' single-target moves this turn;
    /// it fails in singles.
    Spotlight,
    /// Snatch: `snatch` takes the next snatchable move used this turn for the user.
    Snatch,
    /// Pursuit: its user's `pursuit` (from its beforeTurnCallback) uses it first, at double
    /// power and never missing, on an adjacent foe about to switch out.
    Pursuit,
    /// Mirror Move: uses the target's last move (one with the `mirror` flag) at it.
    MirrorMove,
    /// Me First: uses the target's queued damaging move first, at 1.5x power (`mefirst`).
    MeFirst,
    /// Assist: uses a random move of another Pokémon on the user's team.
    Assist,
    /// Bestow: gives the user's item to a target holding none.
    Bestow,
    /// The 18 Max Moves: from a Dynamaxed user, their `self.onHit` sets the weather or terrain
    /// of their type, or raises a stat of the user's side or lowers one of its foes'.
    MaxMove,
    /// The G-Max moves implemented so far: their `self` effect (statuses, volatiles, stat
    /// changes, side and field conditions; see `gmax_effect`), G-Max Snooze's onHit, or none.
    GMax,
    /// Genesis Supernova: its secondary's `self.onHit` sets Psychic Terrain.
    GenesisSupernova,
    /// Guardian of Alola: its damageCallback deals 3/4 of the target's HP (a quarter of that
    /// through Protect).
    GuardianOfAlola,
    /// Splintered Stormshards: its onHit and onAfterSubDamage end the terrain.
    SplinteredStormshards,
    /// Psywave: its damageCallback deals `random(50, 151) * level / 100`, unfloored (a
    /// Substitute keeps the fraction).
    Psywave,
    /// Bide: its `bide` volatile stores the damage the user takes for two turns, then deals
    /// twice that to the last Pokémon that hurt it.
    Bide,
    /// Sky Drop: a two-turn move that lifts its target into the air with the user (`skydrop`),
    /// then drops it.
    SkyDrop,
    /// Bide's unleashed hit ([`Dex::bide_hit`]): twice the damage its `bide` volatile stored.
    BideHit,
}

impl Script {
    pub fn for_move(id: &str) -> Script {
        match id {
            "protect" | "detect" | "endure" | "spikyshield" | "kingsshield" | "banefulbunker"
            | "burningbulwark" | "silktrap" | "obstruct" | "maxguard" => Script::Protect,
            "maxairstream" | "maxdarkness" | "maxflare" | "maxflutterby" | "maxgeyser"
            | "maxhailstorm" | "maxknuckle" | "maxlightning" | "maxmindstorm" | "maxooze"
            | "maxovergrowth" | "maxphantasm" | "maxquake" | "maxrockfall" | "maxstarfall"
            | "maxsteelspike" | "maxstrike" | "maxwyrmwind" => Script::MaxMove,
            "gmaxbefuddle" | "gmaxcentiferno" | "gmaxcuddle" | "gmaxdepletion" | "gmaxdrumsolo"
            | "gmaxfinale" | "gmaxfireball" | "gmaxfoamburst" | "gmaxgoldrush" | "gmaxgravitas"
            | "gmaxhydrosnipe" | "gmaxmalodor" | "gmaxoneblow" | "gmaxrapidflow"
            | "gmaxreplenish" | "gmaxresonance" | "gmaxsandblast" | "gmaxsmite" | "gmaxsnooze"
            | "gmaxstonesurge" | "gmaxstunshock" | "gmaxsweetness" | "gmaxtartness"
            | "gmaxterror" | "gmaxvoltcrash" | "gmaxwindrage" | "gmaxsteelsurge"
            | "gmaxcannonade" | "gmaxvinelash" | "gmaxwildfire" | "gmaxvolcalith"
            | "gmaxchistrike" | "gmaxmeltdown" => Script::GMax,
            "fakeout" | "firstimpression" => Script::FirstTurnOnly,
            "tailwind" => Script::Tailwind,
            "trickroom" => Script::TrickRoom,
            "followme" | "ragepowder" => Script::Redirect,
            "tripleaxel" | "triplekick" => Script::TripleAxel,
            "helpinghand" => Script::HelpingHand,
            "wideguard" => Script::WideGuard,
            "quickguard" => Script::QuickGuard,
            "craftyshield" => Script::CraftyShield,
            "matblock" => Script::MatBlock,
            "suckerpunch" | "thunderclap" => Script::SuckerPunch,
            "upperhand" => Script::UpperHand,
            "reflect" | "lightscreen" | "auroraveil" | "safeguard" | "mist" => Script::Screen,
            "brickbreak" | "psychicfangs" => Script::BreakScreens,
            "ragingbull" => Script::RagingBull,
            "electricterrain" | "grassyterrain" | "mistyterrain" | "psychicterrain" => {
                Script::Terrain
            }
            "grassyglide" => Script::GrassyGlide,
            "expandingforce" => Script::ExpandingForce,
            "risingvoltage" => Script::RisingVoltage,
            "terrainpulse" => Script::TerrainPulse,
            "mistyexplosion" => Script::MistyExplosion,
            "steelroller" => Script::SteelRoller,
            "icespinner" => Script::IceSpinner,
            "taunt" => Script::Taunt,
            "encore" => Script::Encore,
            "disable" => Script::Disable,
            "torment" => Script::Torment,
            "imprison" => Script::Imprison,
            "throatchop" => Script::ThroatChop,
            "weatherball" => Script::WeatherBall,
            "thunder" | "hurricane" => Script::RainAccuracy,
            "blizzard" => Script::SnowAccuracy,
            "moonlight" | "synthesis" | "morningsun" => Script::WeatherHeal,
            "growth" => Script::Growth,
            "allyswitch" => Script::AllySwitch,
            "afteryou" => Script::AfterYou,
            "quash" => Script::Quash,
            "instruct" => Script::Instruct,
            "pollenpuff" => Script::PollenPuff,
            "healpulse" => Script::HealPulse,
            "facade" => Script::Facade,
            "venoshock" | "barbbarrage" => Script::Venoshock,
            "hex" | "infernalparade" => Script::Hex,
            "storedpower" | "powertrip" => Script::StoredPower,
            "reversal" | "flail" => Script::Reversal,
            "eruption" | "waterspout" | "dragonenergy" => Script::Eruption,
            "hardpress" => Script::HardPress,
            "gyroball" => Script::GyroBall,
            "electroball" => Script::ElectroBall,
            "lowkick" | "grassknot" => Script::LowKick,
            "heavyslam" | "heatcrash" => Script::HeavySlam,
            "acrobatics" => Script::Acrobatics,
            "burningjealousy" => Script::BurningJealousy,
            "alluringvoice" => Script::AlluringVoice,
            "payback" => Script::Payback,
            "boltbeak" | "fishiousrend" => Script::BoltBeak,
            "assurance" => Script::Assurance,
            "avalanche" | "revenge" => Script::Avalanche,
            "lashout" => Script::LashOut,
            "stompingtantrum" | "temperflare" => Script::StompingTantrum,
            "ragefist" => Script::RageFist,
            "lastrespects" => Script::LastRespects,
            "round" => Script::Round,
            "ficklebeam" => Script::FickleBeam,
            "superfang" | "ruination" | "naturesmadness" => Script::SuperFang,
            "endeavor" => Script::Endeavor,
            "finalgambit" => Script::FinalGambit,
            "counter" | "mirrorcoat" => Script::Counter,
            "metalburst" | "comeuppance" => Script::MetalBurst,
            "psywave" => Script::Psywave,
            "bide" => Script::Bide,
            "skydrop" => Script::SkyDrop,
            "freezedry" => Script::FreezeDry,
            "flyingpress" => Script::FlyingPress,
            "doubleshock" | "burnup" => Script::LoseType,
            "triattack" | "direclaw" => Script::RandomStatus,
            "shellsidearm" => Script::ShellSideArm,
            "terablast" => Script::TeraBlast,
            "terastarstorm" => Script::TeraStarstorm,
            "sparklingaria" => Script::SparklingAria,
            "eeriespell" => Script::EerieSpell,
            "spite" => Script::Spite,
            "snipeshot" => Script::SnipeShot,
            "dragondarts" => Script::DragonDarts,
            "watershuriken" => Script::WaterShuriken,
            "beatup" => Script::BeatUp,
            "feint" => Script::Feint,
            "highjumpkick" | "axekick" | "supercellslam" | "jumpkick" => Script::Crash,
            "steelbeam" | "mindblown" => Script::SteelBeam,
            "glaiverush" => Script::GlaiveRush,
            "bellydrum" => Script::BellyDrum,
            "clangoroussoul" | "filletaway" => Script::ClangorousSoul,
            "noretreat" => Script::NoRetreat,
            "roost" => Script::Roost,
            "rest" => Script::Rest,
            "recover" | "softboiled" | "payday" | "wrap" | "bind" | "clamp" | "firespin" => {
                Script::Gen1Only
            }
            "swagger" | "roar" | "whirlwind" | "thrash" | "petaldance" | "outrage" => {
                Script::Gen2Only
            }
            "painsplit" => Script::PainSplit,
            "strengthsap" => Script::StrengthSap,
            "healbell" | "aromatherapy" => Script::HealBell,
            "wish" => Script::Wish,
            "healingwish" | "lunardance" => Script::HealingWish,
            "revivalblessing" => Script::RevivalBlessing,
            "aquaring" | "ingrain" | "saltcure" | "syrupbomb" => Script::Lingering,
            "leechseed" => Script::LeechSeed,
            "curse" => Script::Curse,
            "yawn" => Script::Yawn,
            "perishsong" => Script::PerishSong,
            "destinybond" => Script::DestinyBond,
            "meanlook" | "block" | "spiderweb" => Script::MeanLook,
            "spiritshackle" | "anchorshot" => Script::SpiritShackle,
            "jawlock" => Script::JawLock,
            "octolock" => Script::Octolock,
            "fairylock" => Script::FairyLock,
            "haze" => Script::Haze,
            "clearsmog" => Script::ClearSmog,
            "powerswap" | "guardswap" | "heartswap" => Script::StageSwap,
            "speedswap" => Script::SpeedSwap,
            "powersplit" | "guardsplit" => Script::StatSplit,
            "powertrick" | "powershift" => Script::PowerTrick,
            "topsyturvy" => Script::TopsyTurvy,
            "acupressure" => Script::Acupressure,
            "fellstinger" => Script::FellStinger,
            "psychup" => Script::PsychUp,
            "focusenergy" | "dragoncheer" => Script::CritBoost,
            "charge" => Script::Charge,
            "stockpile" => Script::Stockpile,
            "spitup" => Script::SpitUp,
            "swallow" => Script::Swallow,
            "minimize" => Script::Minimize,
            "lockon" | "mindreader" => Script::LockOn,
            "magnetrise" => Script::MagnetRise,
            "electrify" => Script::Electrify,
            "attract" => Script::Attract,
            "tidyup" => Script::TidyUp,
            "batonpass" => Script::BatonPass,
            "partingshot" => Script::PartingShot,
            "chillyreception" => Script::ChillyReception,
            "substitute" => Script::Substitute,
            "shedtail" => Script::ShedTail,
            "solarbeam" | "solarblade" | "electroshot" | "meteorbeam" | "skyattack" | "dig"
            | "fly" | "dive" | "bounce" | "phantomforce" | "shadowforce" | "freezeshock"
            | "iceburn" | "skullbash" | "geomancy" | "razorwind" => Script::TwoTurn,
            "focuspunch" => Script::FocusPunch,
            "beakblast" => Script::BeakBlast,
            "futuresight" | "doomdesire" => Script::FutureSight,
            "uproar" => Script::Uproar,
            "stealthrock" | "spikes" | "toxicspikes" | "stickyweb" => Script::Hazard,
            "rapidspin" | "mortalspin" => Script::RapidSpin,
            "ceaselessedge" | "stoneaxe" => Script::HazardHit,
            "defog" => Script::Defog,
            "courtchange" => Script::CourtChange,
            "sleeptalk" => Script::SleepTalk,
            "snore" => Script::Snore,
            "gravity" => Script::Gravity,
            "wonderroom" | "magicroom" => Script::Room,
            "smackdown" => Script::SmackDown,
            "gravapple" => Script::GravApple,
            "bugbite" | "pluck" => Script::ItemNoop,
            "knockoff" => Script::KnockOff,
            "thief" | "covet" => Script::Steal,
            "corrosivegas" => Script::CorrosiveGas,
            "fling" => Script::Fling,
            "poltergeist" => Script::Poltergeist,
            "belch" | "stuffcheeks" => Script::NeedsItem,
            "trick" | "switcheroo" => Script::ItemSwap,
            "recycle" => Script::Recycle,
            "teatime" => Script::Teatime,
            "soak" | "magicpowder" => Script::SetType,
            "forestscurse" | "trickortreat" => Script::AddType,
            "reflecttype" => Script::ReflectType,
            "skillswap" | "roleplay" | "entrainment" | "simplebeam" | "worryseed" => {
                Script::AbilityChange
            }
            "gastroacid" => Script::GastroAcid,
            "lastresort" => Script::LastResort,
            "magneticflux" | "gearup" => Script::MagneticFlux,
            "aurawheel" => Script::AuraWheel,
            "copycat" => Script::Copycat,
            "transform" => Script::Transform,
            "brine" => Script::Brine,
            "collisioncourse" | "electrodrift" => Script::SuperEffectiveBoost,
            "psyblade" => Script::Psyblade,
            "crushgrip" | "wringout" => Script::CrushGrip,
            "judgment" | "multiattack" | "technoblast" => Script::Judgment,
            "revelationdance" => Script::RevelationDance,
            "photongeyser" => Script::PhotonGeyser,
            "bleakwindstorm" | "wildboltstorm" | "sandsearstorm" => Script::StormAccuracy,
            "falseswipe" | "holdback" => Script::FalseSwipe,
            "dreameater" => Script::DreamEater,
            "hyperspacefury" | "darkvoid" => Script::SpeciesOnly,
            "present" => Script::Present,
            "incinerate" => Script::Incinerate,
            "relicsong" => Script::RelicSong,
            "orderup" => Script::OrderUp,
            "echoedvoice" => Script::EchoedVoice,
            "furycutter" => Script::FuryCutter,
            // Ice Ball is Rollout with a volatile of its own (`iceball`).
            "rollout" | "iceball" => Script::Rollout,
            "defensecurl" => Script::DefenseCurl,
            "fusionbolt" | "fusionflare" => Script::Fusion,
            "retaliate" => Script::Retaliate,
            "splash" | "celebrate" | "happyhour" => Script::Nothing,
            "teleport" => Script::Teleport,
            "shoreup" => Script::ShoreUp,
            "lunarblessing" | "junglehealing" => Script::AllyHeal,
            "floralhealing" => Script::FloralHealing,
            "takeheart" => Script::TakeHeart,
            "tarshot" => Script::TarShot,
            "ivycudgel" => Script::IvyCudgel,
            "conversion" => Script::Conversion,
            "conversion2" => Script::Conversion2,
            "sketch" | "mimic" => Script::CopyMove,
            "doodle" => Script::Doodle,
            "metronome" => Script::Metronome,
            "firepledge" | "grasspledge" | "waterpledge" => Script::Pledge,
            "laserfocus" => Script::LaserFocus,
            "psychoshift" => Script::PsychoShift,
            "purify" => Script::Purify,
            "venomdrench" => Script::VenomDrench,
            "flowershield" => Script::FlowerShield,
            "autotomize" => Script::Autotomize,
            "chatter" => Script::Chatter,
            "coreenforcer" => Script::CoreEnforcer,
            "thousandarrows" => Script::ThousandArrows,
            "thousandwaves" => Script::ThousandWaves,
            "spectralthief" => Script::SpectralThief,
            "naturepower" => Script::NaturePower,
            "iondeluge" | "plasmafists" => Script::IonDeluge,
            "grudge" => Script::Grudge,
            "magiccoat" => Script::MagicCoat,
            "shelltrap" => Script::ShellTrap,
            "refresh" => Script::Refresh,
            "punishment" => Script::Punishment,
            "smellingsalts" | "wakeupslap" => Script::WakeUp,
            "synchronoise" => Script::Synchronoise,
            "magnitude" => Script::Magnitude,
            "hiddenpower" => Script::HiddenPower,
            "return" | "frustration" => Script::Happiness,
            "trumpcard" => Script::TrumpCard,
            "flameburst" => Script::FlameBurst,
            "captivate" => Script::Captivate,
            "mudsport" | "watersport" => Script::Sport,
            "rototiller" => Script::Rototiller,
            "camouflage" => Script::Camouflage,
            "secretpower" => Script::SecretPower,
            "naturalgift" => Script::NaturalGift,
            "toxic" => Script::Toxic,
            "luckychant" => Script::LuckyChant,
            "foresight" | "odorsleuth" | "miracleeye" => Script::Identify,
            "embargo" => Script::Embargo,
            "healblock" => Script::HealBlock,
            "nightmare" => Script::Nightmare,
            "telekinesis" => Script::Telekinesis,
            "powder" => Script::Powder,
            "rage" => Script::Rage,
            "spotlight" => Script::Spotlight,
            "snatch" => Script::Snatch,
            "pursuit" => Script::Pursuit,
            "mirrormove" => Script::MirrorMove,
            "mefirst" => Script::MeFirst,
            "assist" => Script::Assist,
            "bestow" => Script::Bestow,
            "genesissupernova" => Script::GenesisSupernova,
            "guardianofalola" => Script::GuardianOfAlola,
            "splinteredstormshards" => Script::SplinteredStormshards,
            // Photon Geyser's onModifyMove.
            "lightthatburnsthesky" => Script::PhotonGeyser,
            _ => Script::None,
        }
    }

    /// Data fields the script implements itself (its condition, its volatile).
    /// `callsMove`: the move uses another (Protean and the Metronome item leave it alone).
    pub fn calls_move(self) -> bool {
        matches!(
            self,
            Script::SleepTalk
                | Script::Copycat
                | Script::Metronome
                | Script::NaturePower
                | Script::Assist
                | Script::MirrorMove
                | Script::MeFirst
        )
    }

    pub fn owns_field(self, key: &str) -> bool {
        match self {
            Script::None => false,
            Script::Gen1Only | Script::Gen2Only => key == "handlers",

            Script::Protect => [
                "condition",
                "condition_handlers",
                "nested_handlers",
                "stallingMove",
                "volatileStatus",
            ]
            .contains(&key),
            Script::FirstTurnOnly
            | Script::TripleAxel
            | Script::SuckerPunch
            | Script::UpperHand
            | Script::BreakScreens
            | Script::RagingBull
            | Script::GrassyGlide
            | Script::ExpandingForce
            | Script::RisingVoltage
            | Script::TerrainPulse
            | Script::MistyExplosion
            | Script::SteelRoller
            | Script::IceSpinner
            | Script::WeatherBall
            | Script::RainAccuracy
            | Script::SnowAccuracy
            | Script::WeatherHeal
            | Script::Growth
            | Script::AfterYou
            | Script::Quash
            | Script::Instruct
            | Script::PollenPuff
            | Script::HealPulse
            | Script::Facade
            | Script::Venoshock
            | Script::Hex
            | Script::StoredPower
            | Script::Reversal
            | Script::Eruption
            | Script::HardPress
            | Script::GyroBall
            | Script::ElectroBall
            | Script::LowKick
            | Script::HeavySlam
            | Script::Acrobatics
            | Script::Payback
            | Script::BoltBeak
            | Script::Assurance
            | Script::Avalanche
            | Script::LashOut
            | Script::StompingTantrum
            | Script::RageFist
            | Script::LastRespects
            | Script::Round
            | Script::FickleBeam
            | Script::SuperFang
            | Script::Endeavor
            | Script::FinalGambit
            | Script::MetalBurst
            | Script::Psywave
            | Script::BideHit
            | Script::FreezeDry
            | Script::FlyingPress => false,
            Script::Bide => [
                "condition",
                "condition_handlers",
                "handlers",
                "volatileStatus",
            ]
            .contains(&key),
            Script::SkyDrop => [
                "condition",
                "condition_handlers",
                "handlers",
                "tracksTarget",
            ]
            .contains(&key),
            Script::LoseType => ["self", "nested_handlers"].contains(&key),
            Script::RandomStatus | Script::EerieSpell => key == "nested_handlers",
            Script::ShellSideArm | Script::Spite => key == "handlers",
            Script::TeraBlast | Script::TeraStarstorm => key == "handlers",
            Script::SnipeShot => key == "tracksTarget",
            Script::DragonDarts => key == "smartTarget",
            Script::WaterShuriken => false,
            // (Gens 3-4's add a volatile: data/mods/gen4/moves.ts, data/mods/gen3/moves.ts.)
            Script::BeatUp => ["handlers", "condition", "condition_handlers"].contains(&key),
            // Gen 4's onTry: only at a Pokémon with `protect`.
            Script::Feint => key == "handlers",
            Script::Crash => ["handlers", "hasCrashDamage"].contains(&key),
            Script::SteelBeam => ["handlers", "mindBlownRecoil"].contains(&key),
            Script::GlaiveRush => ["self", "condition", "condition_handlers"].contains(&key),
            Script::Toxic => ["handlers", "condition", "condition_handlers"].contains(&key),
            Script::BellyDrum | Script::ClangorousSoul => key == "handlers",
            Script::Roost => ["self", "condition", "condition_handlers"].contains(&key),
            Script::Rest | Script::PainSplit | Script::StrengthSap | Script::HealBell => {
                key == "handlers"
            }
            Script::Wish | Script::HealingWish | Script::RevivalBlessing => [
                "handlers",
                "slotCondition",
                "condition",
                "condition_handlers",
                "selfSwitch",
            ]
            .contains(&key),
            Script::NoRetreat => [
                "handlers",
                "volatileStatus",
                "condition",
                "condition_handlers",
            ]
            .contains(&key),
            // The `sparklingaria` volatile only marks the targets to cure after the move.
            Script::SparklingAria => ["handlers", "secondaries", "secondary"].contains(&key),
            Script::Counter | Script::Lingering => {
                ["condition", "condition_handlers"].contains(&key)
            }
            Script::MeanLook
            | Script::JawLock
            | Script::Haze
            | Script::ClearSmog
            | Script::StageSwap
            | Script::SpeedSwap
            | Script::StatSplit
            | Script::TopsyTurvy
            | Script::Acupressure
            | Script::FellStinger
            | Script::PsychUp
            | Script::SpitUp
            | Script::Swallow
            | Script::TidyUp => key == "handlers",
            Script::BatonPass => {
                ["handlers", "nested_handlers", "self", "selfSwitch"].contains(&key)
            }
            Script::PartingShot | Script::FutureSight => key == "handlers",
            // Its `self` volatile is read as any other's (`self_volatile`).
            Script::Uproar => ["condition", "condition_handlers", "handlers"].contains(&key),
            Script::Hazard => ["sideCondition", "condition", "condition_handlers"].contains(&key),
            // (Gens 3-4's Rapid Spin also has a `self.onHit`: see spread_move_hit.)
            Script::RapidSpin => ["handlers", "self", "nested_handlers"].contains(&key),
            Script::HazardHit | Script::Defog | Script::CourtChange => key == "handlers",
            Script::SleepTalk => ["handlers", "sleepUsable", "callsMove"].contains(&key),
            Script::Snore => ["handlers", "sleepUsable"].contains(&key),
            Script::Gravity | Script::Room => {
                ["pseudoWeather", "condition", "condition_handlers"].contains(&key)
            }
            Script::SmackDown => {
                ["volatileStatus", "condition", "condition_handlers"].contains(&key)
            }
            Script::GravApple => key == "handlers",
            Script::ItemNoop
            | Script::KnockOff
            | Script::CorrosiveGas
            | Script::Fling
            | Script::Poltergeist
            | Script::NeedsItem
            | Script::ItemSwap
            | Script::Recycle
            | Script::Teatime => ["handlers", "condition", "condition_handlers"].contains(&key),
            // (Gen 2's Thief steals as its secondary's onHit: data/mods/gen2/moves.ts.)
            Script::Steal => [
                "handlers",
                "condition",
                "condition_handlers",
                "nested_handlers",
            ]
            .contains(&key),
            Script::SetType
            | Script::AddType
            | Script::ReflectType
            | Script::AbilityChange
            | Script::LastResort
            | Script::MagneticFlux
            | Script::AuraWheel => key == "handlers",
            Script::Copycat | Script::Metronome => ["handlers", "callsMove"].contains(&key),
            Script::Transform => key == "handlers",
            Script::FalseSwipe => ["handlers", "onDamagePriority"].contains(&key),
            Script::Brine
            | Script::SuperEffectiveBoost
            | Script::Psyblade
            | Script::CrushGrip
            | Script::Judgment
            | Script::RevelationDance
            | Script::PhotonGeyser
            | Script::StormAccuracy
            | Script::DreamEater
            | Script::SpeciesOnly
            | Script::Present
            | Script::Incinerate
            | Script::RelicSong
            | Script::OrderUp
            | Script::Fusion
            | Script::Retaliate
            | Script::IvyCudgel
            | Script::Conversion
            | Script::Conversion2
            | Script::CopyMove
            | Script::Doodle
            | Script::Nothing
            | Script::Teleport
            | Script::ShoreUp
            | Script::AllyHeal
            | Script::FloralHealing
            | Script::TakeHeart => key == "handlers",
            Script::EchoedVoice | Script::FuryCutter | Script::Rollout | Script::Pledge => {
                ["handlers", "condition", "condition_handlers"].contains(&key)
            }
            Script::DefenseCurl | Script::TarShot => [
                "handlers",
                "volatileStatus",
                "condition",
                "condition_handlers",
            ]
            .contains(&key),
            // Gen 5's is a volatile (data/mods/gen5).
            Script::Autotomize => [
                "handlers",
                "volatileStatus",
                "condition",
                "condition_handlers",
            ]
            .contains(&key),
            Script::LaserFocus => {
                ["condition", "condition_handlers", "volatileStatus"].contains(&key)
            }
            Script::PsychoShift => ["handlers", "nested_handlers", "self"].contains(&key),
            Script::Purify
            | Script::VenomDrench
            | Script::FlowerShield
            | Script::CoreEnforcer
            | Script::Chatter
            | Script::ThousandWaves => key == "handlers",
            Script::ThousandArrows => {
                ["handlers", "ignoreImmunity", "volatileStatus"].contains(&key)
            }
            Script::SpectralThief => key == "stealsBoosts",
            Script::NaturePower => ["handlers", "callsMove"].contains(&key),
            Script::Grudge | Script::MagicCoat => {
                ["condition", "condition_handlers", "volatileStatus"].contains(&key)
            }
            Script::ShellTrap => ["condition", "condition_handlers", "handlers"].contains(&key),
            Script::Refresh
            | Script::Punishment
            | Script::WakeUp
            | Script::Synchronoise
            | Script::Magnitude
            | Script::Happiness
            | Script::TrumpCard
            | Script::FlameBurst
            | Script::Captivate
            | Script::Rototiller
            | Script::Camouflage
            | Script::SecretPower
            | Script::NaturalGift => key == "handlers",
            Script::HiddenPower => ["handlers", "placeholderFor"].contains(&key),
            // Gen 5's is a volatile on the user's side's first Pokémon (data/mods/gen5).
            Script::Sport => [
                "condition",
                "condition_handlers",
                "pseudoWeather",
                "volatileStatus",
            ]
            .contains(&key),
            Script::LuckyChant => {
                ["condition", "condition_handlers", "sideCondition"].contains(&key)
            }
            Script::Identify
            | Script::Embargo
            | Script::HealBlock
            | Script::Nightmare
            | Script::Telekinesis
            | Script::Powder
            | Script::Spotlight
            | Script::Snatch => [
                "condition",
                "condition_handlers",
                "handlers",
                "volatileStatus",
            ]
            .contains(&key),
            Script::Rage => ["condition", "condition_handlers", "self"].contains(&key),
            Script::Pursuit => ["condition", "condition_handlers", "handlers"].contains(&key),
            Script::MirrorMove | Script::Assist => ["handlers", "callsMove"].contains(&key),
            Script::MeFirst => {
                ["condition", "condition_handlers", "handlers", "callsMove"].contains(&key)
            }
            Script::Bestow => key == "handlers",
            Script::IonDeluge => {
                ["condition", "condition_handlers", "pseudoWeather"].contains(&key)
            }
            Script::MaxMove => ["nested_handlers", "self"].contains(&key),
            Script::GMax => [
                "nested_handlers",
                "self",
                "handlers",
                "condition",
                "condition_handlers",
            ]
            .contains(&key),
            Script::GastroAcid => [
                "handlers",
                "volatileStatus",
                "condition",
                "condition_handlers",
            ]
            .contains(&key),
            Script::TwoTurn | Script::FocusPunch | Script::BeakBlast => {
                ["condition", "condition_handlers", "handlers"].contains(&key)
            }
            Script::Substitute => [
                "condition",
                "condition_handlers",
                "handlers",
                "volatileStatus",
            ]
            .contains(&key),
            Script::ShedTail => [
                "handlers",
                "nested_handlers",
                "self",
                "selfSwitch",
                "volatileStatus",
            ]
            .contains(&key),
            Script::ChillyReception => {
                ["condition", "condition_handlers", "handlers"].contains(&key)
            }
            Script::CritBoost
            | Script::Charge
            | Script::Stockpile
            | Script::Minimize
            | Script::LockOn
            | Script::MagnetRise
            | Script::Electrify
            | Script::Attract => [
                "condition",
                "condition_handlers",
                "handlers",
                "volatileStatus",
            ]
            .contains(&key),
            Script::PowerTrick => {
                ["condition", "condition_handlers", "volatileStatus"].contains(&key)
            }
            Script::SpiritShackle => ["nested_handlers", "secondaries", "secondary"].contains(&key),
            Script::GenesisSupernova => key == "nested_handlers",
            Script::GuardianOfAlola | Script::SplinteredStormshards => key == "handlers",
            Script::FairyLock => {
                ["condition", "condition_handlers", "pseudoWeather"].contains(&key)
            }
            Script::Curse => [
                "condition",
                "condition_handlers",
                "handlers",
                "volatileStatus",
            ]
            .contains(&key),
            Script::LeechSeed
            | Script::Octolock
            | Script::Yawn
            | Script::PerishSong
            | Script::DestinyBond => ["condition", "condition_handlers", "handlers"].contains(&key),
            Script::BurningJealousy | Script::AlluringVoice => key == "nested_handlers",
            Script::AllySwitch => ["condition", "condition_handlers"].contains(&key),
            Script::Terrain => ["condition", "condition_handlers"].contains(&key),
            Script::Screen => ["condition", "condition_handlers", "sideCondition"].contains(&key),
            Script::Taunt
            | Script::Encore
            | Script::Disable
            | Script::Torment
            | Script::Imprison => [
                "condition",
                "condition_handlers",
                "handlers",
                "nested_handlers",
                "volatileStatus",
            ]
            .contains(&key),
            Script::ThroatChop => {
                ["condition", "condition_handlers", "nested_handlers"].contains(&key)
            }
            Script::CraftyShield | Script::MatBlock => [
                "condition",
                "condition_handlers",
                "handlers",
                "sideCondition",
                "stallingMove",
            ]
            .contains(&key),
            // (Gen 3's Follow Me is a slot condition: data/mods/gen3/moves.ts.)
            Script::Redirect | Script::HelpingHand => [
                "condition",
                "condition_handlers",
                "volatileStatus",
                "slotCondition",
            ]
            .contains(&key),
            Script::WideGuard | Script::QuickGuard => [
                "condition",
                "condition_handlers",
                "sideCondition",
                "stallingMove",
            ]
            .contains(&key),
            Script::Tailwind | Script::TrickRoom => [
                "condition",
                "condition_handlers",
                "sideCondition",
                "pseudoWeather",
            ]
            .contains(&key),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedDamage {
    Level,
    Amount(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfDestruct {
    /// Faints on use, before the move can fail for lack of targets (Explosion).
    Always,
    /// Faints for each target the move hits (Memento).
    IfHit,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Secondary {
    /// Percent chance; `None` means always.
    pub chance: Option<u8>,
    pub boosts: Option<Boosts>,
    pub self_boosts: Option<Boosts>,
    /// Non-volatile status inflicted (Showdown id).
    pub status: Option<String>,
    /// Volatile condition added (Showdown id).
    pub volatile_status: Option<String>,
}

fn parse_boosts(value: Option<&Value>) -> Option<Boosts> {
    let object = value?.as_object()?;
    let mut boosts = [0i8; 7];
    for (name, amount) in object {
        let index = BOOST_NAMES.iter().position(|b| b == name)?;
        boosts[index] = amount.as_i64()? as i8;
    }
    Some(boosts)
}

fn parse_fraction(value: Option<&Value>) -> Option<(u32, u32)> {
    let array = value?.as_array()?;
    match array.as_slice() {
        [n, d] => Some((n.as_u64()? as u32, d.as_u64()? as u32)),
        _ => None,
    }
}

impl MoveEffects {
    fn parse(extra: &BTreeMap<String, Value>) -> MoveEffects {
        let self_effect = extra.get("self");
        let secondaries = extra
            .get("secondaries")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|s| Secondary {
                        chance: s.get("chance").and_then(Value::as_u64).map(|c| c as u8),
                        boosts: parse_boosts(s.get("boosts")),
                        self_boosts: parse_boosts(s.get("self").and_then(|e| e.get("boosts"))),
                        status: s.get("status").and_then(Value::as_str).map(String::from),
                        volatile_status: s
                            .get("volatileStatus")
                            .and_then(Value::as_str)
                            .map(String::from),
                    })
                    .collect()
            })
            .unwrap_or_default();
        MoveEffects {
            boosts: parse_boosts(extra.get("boosts")),
            self_boosts: parse_boosts(self_effect.and_then(|e| e.get("boosts"))).map(|b| {
                let chance = self_effect
                    .and_then(|e| e.get("chance"))
                    .and_then(Value::as_u64);
                (chance.map(|c| c as u8), b)
            }),
            secondaries,
            self_boost: parse_boosts(extra.get("selfBoost").and_then(|e| e.get("boosts"))),
            recoil: parse_fraction(extra.get("recoil")),
            drain: parse_fraction(extra.get("drain")),
            heal: parse_fraction(extra.get("heal")),
            ignore_immunity: extra.get("ignoreImmunity") == Some(&Value::Bool(true)),
            status: extra
                .get("status")
                .and_then(Value::as_str)
                .map(String::from),
            volatile_status: extra
                .get("volatileStatus")
                .and_then(Value::as_str)
                .map(String::from),
            self_volatile: self_effect
                .and_then(|e| e.get("volatileStatus"))
                .and_then(Value::as_str)
                .map(String::from),
            thaws_target: extra.get("thawsTarget") == Some(&Value::Bool(true)),
            self_switch: extra.get("selfSwitch") == Some(&Value::Bool(true)),
            force_switch: extra.get("forceSwitch") == Some(&Value::Bool(true)),
            multihit: extra.get("multihit").and_then(|v| match v {
                Value::Number(n) => n.as_u64().map(|n| (n as u8, n as u8)),
                _ => parse_fraction(Some(v)).map(|(a, b)| (a as u8, b as u8)),
            }),
            multiaccuracy: extra.get("multiaccuracy") == Some(&Value::Bool(true)),
            will_crit: extra.get("willCrit") == Some(&Value::Bool(true)),
            ignore_defensive: extra.get("ignoreDefensive") == Some(&Value::Bool(true)),
            ignore_evasion: extra.get("ignoreEvasion") == Some(&Value::Bool(true)),
            offense_from_target: extra.get("overrideOffensivePokemon")
                == Some(&Value::from("target")),
            offensive_stat: extra
                .get("overrideOffensiveStat")
                .and_then(Value::as_str)
                .and_then(stat::from_name),
            defensive_stat: extra
                .get("overrideDefensiveStat")
                .and_then(Value::as_str)
                .and_then(stat::from_name),
            fixed_damage: match extra.get("damage") {
                Some(Value::String(s)) if s == "level" => Some(FixedDamage::Level),
                Some(Value::Number(n)) => n.as_u64().map(|n| FixedDamage::Amount(n as u16)),
                _ => None,
            },
            ohko: match extra.get("ohko") {
                Some(Value::Bool(true)) => Some(None),
                Some(Value::String(t)) => Type::from_name(t).map(Some),
                _ => None,
            },
            selfdestruct: match extra.get("selfdestruct").and_then(Value::as_str) {
                Some("always") => Some(SelfDestruct::Always),
                Some("ifHit") => Some(SelfDestruct::IfHit),
                _ => None,
            },
            breaks_protect: extra.get("breaksProtect") == Some(&Value::Bool(true)),
            ignore_ability: extra.get("ignoreAbility") == Some(&Value::Bool(true)),
            chloroblast_recoil: extra.get("chloroblastRecoil") == Some(&Value::Bool(true)),
            terrain: extra
                .get("terrain")
                .and_then(Value::as_str)
                .and_then(Terrain::from_showdown),
            weather: extra
                .get("weather")
                .and_then(Value::as_str)
                .and_then(Weather::from_showdown),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Ability {
    pub id: String,
    pub name: String,
    pub scripted: bool,
    pub handlers: Vec<String>,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub scripted: bool,
    pub handlers: Vec<String>,
    /// For Mega Stones: base species name to Mega forme name.
    pub mega_stone: BTreeMap<String, String>,
    pub extra: BTreeMap<String, Value>,
    /// What the engine does with it, by id.
    pub effect: ItemEffect,
    /// What Fling does with it (`fling`); `None` if it cannot be flung.
    pub fling: Option<Fling>,
    /// `item.boosts`: what `useItem` raises or lowers before the item goes (Weakness Policy,
    /// the seeds, Room Service).
    pub boosts: Option<Boosts>,
    /// A Z-Crystal's data (`zMove`, `zMoveType`, `zMoveFrom`, `itemUser`).
    pub z_crystal: Option<ZCrystal>,
}

/// What a Z-Crystal turns into a Z-Move (`getZMove`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZCrystal {
    /// A type's crystal (`zMove: true`, `zMoveType`): any move of the type, a damaging one as
    /// the type's Z-Move ([`Z_MOVES`]), a status one as itself.
    Type(Type),
    /// A species' crystal: the move `from` (`zMoveFrom`, by id) becomes the Z-Move `z`, for the
    /// species named in `users` (`itemUser`) only.
    Signature {
        from: String,
        z: String,
        users: Vec<String>,
    },
}

impl Item {
    /// A species item's or Mega Stone's onTakeItem (also run for a Pokémon that would receive
    /// it): whether it stays with a Pokémon whose `baseSpecies` is `base`. Most stones keep to
    /// every forme of a species in their `megaStone` (`baseSpecies.baseSpecies`); Floettite and
    /// Meowsticite keep to the exact formes, before and after Mega Evolution.
    /// The species items' onTakeItem against the Pokémon taking it (`source`): a Plate, an
    /// Origin forme item or a Rusted Sword (Shield) is not taken by its own species either (the
    /// masks, Mega Stones and Booster Energy only check the holder).
    pub fn kept_from(&self, base: &Species) -> bool {
        let masks = ["cornerstonemask", "hearthflamemask", "wellspringmask"];
        !matches!(
            self.effect,
            ItemEffect::MegaStone | ItemEffect::BoosterEnergy
        ) && !masks.contains(&self.id.as_str())
            && self.stays_with(base)
    }

    pub fn stays_with(&self, base: &Species) -> bool {
        // A Z-Crystal's `onTakeItem: false`: no one takes it.
        if self.effect == ItemEffect::ZCrystal {
            return true;
        }
        // Booster Energy's onTakeItem: a Paradox Pokémon (by the `Paradox` tag, which the
        // exported data leaves out) keeps it.
        if self.effect == ItemEffect::BoosterEnergy {
            return PARADOX_SPECIES.contains(&base.name.as_str());
        }
        // The species items' onTakeItem: a Plate stays with Arceus, a Memory with Silvally, a
        // Drive with Genesect, an Origin forme item with its legendary, a Rusted Sword (Shield)
        // with Zacian (Zamazenta), a mask with Ogerpon (`baseSpecies.num`, so every forme).
        let species = match self.id.as_str() {
            _ if self.effect != ItemEffect::Other && self.extra.contains_key("onPlate") => {
                Some("Arceus")
            }
            _ if self.effect == ItemEffect::Memory => Some("Silvally"),
            _ if self.effect == ItemEffect::Drive => Some("Genesect"),
            "adamantcrystal" => Some("Dialga"),
            "lustrousglobe" => Some("Palkia"),
            "griseouscore" => Some("Giratina"),
            // Gen 8's Griseous Orb has one too (data/mods/gen8/items.ts).
            "griseousorb" if self.handlers.iter().any(|h| h == "onTakeItem") => Some("Giratina"),
            "rustedsword" => Some("Zacian"),
            "rustedshield" => Some("Zamazenta"),
            "blueorb" => Some("Kyogre"),
            "redorb" => Some("Groudon"),
            "cornerstonemask" | "hearthflamemask" | "wellspringmask" => Some("Ogerpon"),
            _ => None,
        };
        if let Some(species) = species {
            return base.base_species == species;
        }
        if self.effect != ItemEffect::MegaStone {
            return false;
        }
        if matches!(self.id.as_str(), "floettite" | "meowsticite") {
            self.mega_stone.contains_key(&base.name)
                || self.mega_stone.values().any(|m| *m == base.name)
        } else {
            self.mega_stone.contains_key(&base.base_species)
        }
    }
}

/// The species tagged `Paradox` (at the pin: gen 9's past and future Pokémon from Scarlet and
/// Violet's base game and Teal Mask).
const PARADOX_SPECIES: [&str; 16] = [
    "Great Tusk",
    "Scream Tail",
    "Brute Bonnet",
    "Flutter Mane",
    "Slither Wing",
    "Sandy Shocks",
    "Iron Treads",
    "Iron Bundle",
    "Iron Hands",
    "Iron Jugulis",
    "Iron Moth",
    "Iron Thorns",
    "Roaring Moon",
    "Iron Valiant",
    "Walking Wake",
    "Iron Leaves",
];

/// The species an [`ItemEffect::SpeciesBoost`] item is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeciesItem {
    Dialga,
    Palkia,
    Giratina,
    /// Latios and Latias.
    Lati,
    /// The masks: every move of their Ogerpon forme (Tera forme too).
    Mask(&'static str),
}

impl SpeciesItem {
    /// Whether a Pokémon whose `baseSpecies` is `base` gets the boost for a move of type `t`:
    /// the orbs and Soul Dew by `baseSpecies.num` for two types, a mask by the forme's name.
    pub fn boosts(self, base: &Species, t: Option<Type>) -> bool {
        let (species, types): (&[&str], [Type; 2]) = match self {
            SpeciesItem::Mask(forme) => return base.name.starts_with(forme),
            SpeciesItem::Dialga => (&["Dialga"], [Type::Steel, Type::Dragon]),
            SpeciesItem::Palkia => (&["Palkia"], [Type::Water, Type::Dragon]),
            SpeciesItem::Giratina => (&["Giratina"], [Type::Ghost, Type::Dragon]),
            SpeciesItem::Lati => (&["Latios", "Latias"], [Type::Psychic, Type::Dragon]),
        };
        species.contains(&base.base_species.as_str()) && t.is_some_and(|t| types.contains(&t))
    }
}

/// An item's `fling` data: Fling's power, and the status or volatile it inflicts.
#[derive(Debug, Clone)]
pub struct Fling {
    pub base_power: u8,
    pub status: Option<String>,
    pub volatile_status: Option<String>,
}

/// The engine's implementation of an item, chosen by id like [`Script`] for moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemEffect {
    /// Not implemented (or does nothing the engine models).
    Other,
    /// No battle effect at all (Poké Balls, evolution items, fossils, Sweets, TRs): only
    /// held, so Knock Off, Trick, Thief and Fling can act on it.
    Inert,
    /// Choice Scarf: 1.5x Speed, locks the holder into its move.
    ChoiceScarf,
    /// Choice Band: 1.5x Attack (ModifyAtk 1), the same lock.
    ChoiceBand,
    /// Choice Specs: 1.5x Special Attack (ModifySpA 1), the same lock.
    ChoiceSpecs,
    /// Assault Vest: 1.5x Special Defense (ModifySpD 1); status moves but Me First disabled.
    AssaultVest,
    /// Eviolite: 1.5x Defense and Special Defense (2) for a species that can still evolve.
    Eviolite,
    /// Black Sludge: at the end of each turn heals a Poison type 1/16, hurts others 1/8.
    BlackSludge,
    /// Flame Orb: burns its holder at the end of each turn.
    FlameOrb,
    /// Toxic Orb: badly poisons its holder at the end of each turn.
    ToxicOrb,
    /// Razor Claw: +1 critical-hit stage.
    RazorClaw,
    /// Razor Fang: a 10% flinch on damaging moves, as King's Rock.
    RazorFang,
    /// Float Stone: halves its holder's weight (after Heavy Metal and Light Metal).
    FloatStone,
    /// The Power items and Macho Brace: halve Speed; `ignoreKlutz`, so Klutz leaves them on.
    PowerItem,
    /// Heavy-Duty Boots: entry hazards do nothing to the holder (moves.ts's hazards).
    HeavyDutyBoots,
    /// Protective Pads: the holder's contact sets off nothing (checkMoveMakesContact).
    ProtectivePads,
    /// Punching Glove: punching moves 4506/4096 (BasePower 23) and without contact.
    PunchingGlove,
    /// Covert Cloak: other Pokémon's moves' secondary effects (not `self` ones) skip the holder.
    CovertCloak,
    /// Safety Goggles: immune to powder moves and sandstorm damage.
    SafetyGoggles,
    /// Loaded Dice: a 2-5 hit move hits 4 or 5 times, a 10-hit move 4 to 10, with no
    /// accuracy check after the first.
    LoadedDice,
    /// Clear Amulet: other Pokémon cannot lower the holder's stats.
    ClearAmulet,
    /// The legendaries' orbs (Adamant, Lustrous, Griseous; and their Origin forme items) and
    /// Soul Dew: 4915/4096 power (BasePower 15) to the moves of the species' two types.
    SpeciesBoost(SpeciesItem),
    /// Rusted Sword and Rusted Shield: no effect but staying with Zacian (Zamazenta), which
    /// they turn into its Crowned forme at the start.
    SpeciesLocked,
    /// Ring Target: moves ignore the holder's type immunities.
    RingTarget,
    /// Grip Claw: the holder's binding moves last 8 turns.
    GripClaw,
    /// Utility Umbrella: sun and rain do not affect the holder (`effectiveWeather`).
    UtilityUmbrella,
    /// Ability Shield (`ignoreKlutz`): the holder's ability cannot be changed, suppressed by
    /// Gastro Acid or ignored by Mold Breaker.
    AbilityShield,
    /// Blunder Policy: used up when the holder's move misses (not a one-hit KO) for +2 Speed.
    BlunderPolicy,
    /// Weakness Policy: used up by a super-effective hit (not fixed damage), +2 Attack and
    /// Special Attack (`boosts`).
    WeaknessPolicy,
    /// Throat Spray: used up after the holder's sound move, +1 Special Attack.
    ThroatSpray,
    /// Eject Pack: once the holder's stats fall, used up at the next AfterMove, switch-in,
    /// Mega Evolution or end of turn to switch it out.
    EjectPack,
    /// Room Service: used up under Trick Room, -1 Speed.
    RoomService,
    /// Mirror Herb: copies the foes' raises once they are done (as Opportunist).
    MirrorHerb,
    /// Power Herb: used up to skip a two-turn move's charging turn.
    PowerHerb,
    /// Absorb Bulb, Cell Battery, Luminous Moss and Snowball: used up when a damaging move of
    /// their type hits the holder, for their `boosts`.
    TypeHitBoost(Type),
    /// Adrenaline Orb: used up for +1 Speed when Intimidate acts on the holder.
    AdrenalineOrb,
    /// Sticky Barb: 1/8 of max HP lost each turn; moves to an item-less attacker that makes
    /// contact.
    StickyBarb,
    /// Lagging Tail and Full Incense: the holder's moves act last among their priority
    /// (fractional priority -0.1).
    LaggingTail,
    /// Destiny Knot: a holder that becomes infatuated infatuates the Pokémon responsible.
    DestinyKnot,
    /// Life Orb: 5324/4096 damage, 1/10 max HP recoil after the move.
    LifeOrb,
    /// Expert Belt: 4915/4096 damage on a super-effective hit.
    ExpertBelt,
    /// Muscle Band (Physical) and Wise Glasses (Special): 4505/4096 power.
    CategoryBoost(Category),
    /// The type-boosting items: 4915/4096 power for moves of their type.
    TypeBoost(Type),
    /// Light Ball: doubles Pikachu's Attack and Special Attack.
    LightBall,
    /// Thick Club: doubles a Cubone's or Marowak's Attack (ModifyAtk 1).
    ThickClub,
    /// Deep Sea Tooth: doubles a Clamperl's Special Attack (ModifySpA 1).
    DeepSeaTooth,
    /// Deep Sea Scale: doubles a Clamperl's Special Defense (ModifySpD 2).
    DeepSeaScale,
    /// Metal Powder: doubles an untransformed Ditto's Defense (ModifyDef 2).
    MetalPowder,
    /// Quick Powder: doubles an untransformed Ditto's Speed.
    QuickPowder,
    /// Berry Juice: used up at half HP or less to heal 20 HP (not a berry: no eating).
    BerryJuice,
    /// A Memory (`onMemory`): Silvally's type with RKS System and Multi-Attack's; it stays with
    /// Silvally.
    Memory,
    /// A Drive (`onDrive`): Techno Blast's type; it stays with Genesect.
    Drive,
    /// A Z-Crystal (`zMove`, read from [`Item::z_crystal`]): its holder's one Z-Move. No one
    /// takes it (`onTakeItem: false`).
    ZCrystal,
    /// Leek: +2 critical-hit stages for Farfetch'd and Sirfetch'd.
    Leek,
    /// Scope Lens: +1 critical-hit stage.
    ScopeLens,
    /// Wide Lens: 4505/4096 accuracy for the holder's moves.
    WideLens,
    /// Zoom Lens: 4915/4096 accuracy against a target that has already moved.
    ZoomLens,
    /// Bright Powder: 3686/4096 accuracy for moves against the holder.
    BrightPowder,
    /// Iron Ball: grounds the holder and halves its Speed.
    IronBall,
    /// Metronome: up to 2x damage for using the same move again and again (`metronome`).
    Metronome,
    /// The Gems (Normal Gem; the others Past in gen 9): used up to give a damaging move of their
    /// type (not a pledge) 1.3x power (`gem`).
    Gem(Type),
    /// Lucky Punch: +2 critical-hit stages for Chansey (`baseSpecies.name`).
    LuckyPunch,
    /// Stick: +2 critical-hit stages for Farfetch'd (`baseSpecies.baseSpecies`), not Sirfetch'd.
    Stick,
    /// Berserk Gene: used up at the first Update for +2 Attack (`boosts`), then confusion.
    BerserkGene,
    /// Pink Bow and Polkadot Bow: Normal moves get `basePower * 1.1`, a plain product rather
    /// than a chained modifier (gen 2's: data/mods/gen2/items.ts makes it a damage modifier).
    Bow,
    /// Mail: only Knock Off, Thief and Covet take it (onTakeItem).
    Mail,
    /// Blue Orb and Red Orb (`isPrimalOrb`): Kyogre (Groudon) holding it Primal Reverts as it
    /// switches in; it stays with its species, and nothing makes its holder ignore it.
    PrimalOrb,
    /// King's Rock: a 10% flinch chance for damaging moves that have none.
    KingsRock,
    /// Leftovers: heals 1/16 of max HP at the end of each turn.
    Leftovers,
    /// Shell Bell: heals 1/8 of the damage the holder's move dealt.
    ShellBell,
    /// Big Root: 5324/4096 healing from draining moves, Leech Seed, Ingrain, Aqua Ring and
    /// Strength Sap.
    BigRoot,
    /// Binding Band: the holder's binding moves take 1/6 of max HP instead of 1/8.
    BindingBand,
    /// Focus Sash: from full HP, used up to survive a move's knockout blow with 1 HP.
    FocusSash,
    /// Focus Band: a 1 in 10 chance to survive a move's knockout blow with 1 HP.
    FocusBand,
    /// Rocky Helmet: a move making contact with its holder costs the attacker 1/6 of max HP.
    RockyHelmet,
    /// Air Balloon: its holder is not grounded until a move hits it, which pops the balloon.
    AirBalloon,
    /// Shed Shell: its holder can always switch out.
    ShedShell,
    /// Quick Claw: a 1 in 5 chance to act first among actions of its priority (0 or lower).
    QuickClaw,
    /// Eject Button: used up to switch its holder out after a damaging move hits it.
    EjectButton,
    /// Red Card: used up to drag out the attacker after a damaging move hits its holder.
    RedCard,
    /// Mental Herb: used up to end Attract, Taunt, Encore, Torment, Disable and Heal Block.
    MentalHerb,
    /// White Herb: used up to reset its holder's lowered stat stages.
    WhiteHerb,
    /// Damp Rock, Heat Rock, Smooth Rock, Icy Rock: weather its holder sets lasts 8 turns.
    WeatherRock(Weather),
    /// Light Clay: Reflect, Light Screen and Aurora Veil its holder sets last 8 turns.
    LightClay,
    /// Terrain Extender: terrain its holder sets lasts 8 turns.
    TerrainExtender,
    /// Electric, Grassy, Misty and Psychic Seed: used up in their terrain for +1 Defense
    /// (Electric, Grassy) or Special Defense (Misty, Psychic).
    Seed(Terrain),
    /// A berry, eaten at an Update once its condition holds (or by Bug Bite, Fling, Teatime,
    /// Stuff Cheeks).
    Berry(Berry),
    /// A Mega Stone: the species in its `megaStone` can Mega Evolve holding it, and cannot lose
    /// it (see [`Item::stays_with`]).
    MegaStone,
    /// Booster Energy: used up to start a Protosynthesis or Quark Drive holder's boost without
    /// sun or Electric Terrain; a Paradox Pokémon cannot lose it.
    BoosterEnergy,
}

/// The berries the engine models (see `turn/items.rs`, `berry_condition` and `berry_eaten`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Berry {
    /// Heals 1/4 of max HP at half HP or less.
    Sitrus,
    /// Heals 10 HP at half HP or less.
    Oran,
    /// Cures any status and confusion.
    Lum,
    /// Gen 2's Miracle Berry: Lum's, eaten at an Update only (no onAfterSetStatus).
    Miracle,
    /// Cure freezing, paralysis, sleep, poison and burns.
    Aspear,
    Cheri,
    Chesto,
    Pecha,
    Rawst,
    /// Cures confusion.
    Persim,
    /// Restores 10 PP to a move with none left.
    Leppa,
    /// Gen 2's Mystery Berry: 5 PP back to the last move used once it has none left (eaten at
    /// an Update); eaten otherwise (Bug Bite, Fling), to the move with the least PP.
    Mystery,
    /// Gen 2's Berry (10 HP) and Gold Berry (30 HP): eaten at the end of the turn (onResidual,
    /// order 10) below half HP; TryHeal must allow it.
    Gen2Heal(u8),
    /// The damage-reducing berries: eaten to halve a super-effective hit of their type (Chilan
    /// Berry: any Normal hit) as the damage is modified. Eating one does nothing else.
    Resist(Type),
    /// A berry with no effect when eaten (Pomeg and the other EV berries, Razz, Bluk...): only
    /// a berry for Bug Bite, Pluck, Cud Chew, Belch and Natural Gift.
    Inert,
    /// Figy, Iapapa, Wiki, Aguav and Mago: in a pinch, heal 1/3 of max HP, and confuse a
    /// holder whose nature lowers this stat ([`stat`] index).
    PinchHeal(u8),
    /// Liechi, Ganlon, Petaya, Apicot and Salac: in a pinch, +1 to this stat ([`stat`] index).
    PinchBoost(u8),
    /// In a pinch: Lansat gives `focusenergy`, Starf +2 to a random stat below +6.
    Lansat,
    Starf,
    /// Micle: eaten in a pinch at the end of a turn; the holder's next move is more accurate.
    Micle,
    /// Jaboca and Rowap: eaten when a physical (special) move hits, costing the attacker 1/8 of
    /// its max HP.
    Jaboca,
    Rowap,
    /// Kee and Maranga: eaten after a physical (special) move hits, +1 Defense (Special
    /// Defense).
    Kee,
    Maranga,
    /// Enigma: eaten when a super-effective move hits, healing 1/4 of max HP.
    Enigma,
    /// Custap: eaten in a pinch as a move action is resolved, moving it first in its priority.
    Custap,
}

impl ItemEffect {
    /// A Choice item (`isChoice`): it locks its holder into the first move it uses.
    pub fn is_choice(self) -> bool {
        matches!(
            self,
            ItemEffect::ChoiceScarf | ItemEffect::ChoiceBand | ItemEffect::ChoiceSpecs
        )
    }

    pub fn for_item(id: &str) -> ItemEffect {
        let boost = |t: &str| ItemEffect::TypeBoost(Type::from_name(t).expect("a type"));
        let resist =
            |t: &str| ItemEffect::Berry(Berry::Resist(Type::from_name(t).expect("a type")));
        match id {
            "choicescarf" => ItemEffect::ChoiceScarf,
            "choiceband" => ItemEffect::ChoiceBand,
            "choicespecs" => ItemEffect::ChoiceSpecs,
            "assaultvest" => ItemEffect::AssaultVest,
            "eviolite" => ItemEffect::Eviolite,
            "blacksludge" => ItemEffect::BlackSludge,
            "flameorb" => ItemEffect::FlameOrb,
            "toxicorb" => ItemEffect::ToxicOrb,
            "razorclaw" => ItemEffect::RazorClaw,
            "razorfang" => ItemEffect::RazorFang,
            "floatstone" => ItemEffect::FloatStone,
            "heavydutyboots" => ItemEffect::HeavyDutyBoots,
            "protectivepads" => ItemEffect::ProtectivePads,
            "punchingglove" => ItemEffect::PunchingGlove,
            "covertcloak" => ItemEffect::CovertCloak,
            "safetygoggles" => ItemEffect::SafetyGoggles,
            "loadeddice" => ItemEffect::LoadedDice,
            "clearamulet" => ItemEffect::ClearAmulet,
            "adamantorb" | "adamantcrystal" => ItemEffect::SpeciesBoost(SpeciesItem::Dialga),
            "lustrousorb" | "lustrousglobe" => ItemEffect::SpeciesBoost(SpeciesItem::Palkia),
            "griseousorb" | "griseouscore" => ItemEffect::SpeciesBoost(SpeciesItem::Giratina),
            "souldew" => ItemEffect::SpeciesBoost(SpeciesItem::Lati),
            "cornerstonemask" => ItemEffect::SpeciesBoost(SpeciesItem::Mask("Ogerpon-Cornerstone")),
            "hearthflamemask" => ItemEffect::SpeciesBoost(SpeciesItem::Mask("Ogerpon-Hearthflame")),
            "wellspringmask" => ItemEffect::SpeciesBoost(SpeciesItem::Mask("Ogerpon-Wellspring")),
            "rustedsword" | "rustedshield" => ItemEffect::SpeciesLocked,
            "ringtarget" => ItemEffect::RingTarget,
            "gripclaw" => ItemEffect::GripClaw,
            "utilityumbrella" => ItemEffect::UtilityUmbrella,
            "abilityshield" => ItemEffect::AbilityShield,
            "blunderpolicy" => ItemEffect::BlunderPolicy,
            "weaknesspolicy" => ItemEffect::WeaknessPolicy,
            "throatspray" => ItemEffect::ThroatSpray,
            "ejectpack" => ItemEffect::EjectPack,
            "roomservice" => ItemEffect::RoomService,
            "mirrorherb" => ItemEffect::MirrorHerb,
            "powerherb" => ItemEffect::PowerHerb,
            "absorbbulb" | "luminousmoss" => ItemEffect::TypeHitBoost(Type::Water),
            "cellbattery" => ItemEffect::TypeHitBoost(Type::Electric),
            "snowball" => ItemEffect::TypeHitBoost(Type::Ice),
            "adrenalineorb" => ItemEffect::AdrenalineOrb,
            "stickybarb" => ItemEffect::StickyBarb,
            "laggingtail" | "fullincense" => ItemEffect::LaggingTail,
            "destinyknot" => ItemEffect::DestinyKnot,
            "poweranklet" | "powerband" | "powerbelt" | "powerbracer" | "powerlens"
            | "powerweight" | "machobrace" => ItemEffect::PowerItem,
            "lifeorb" => ItemEffect::LifeOrb,
            "expertbelt" => ItemEffect::ExpertBelt,
            "muscleband" => ItemEffect::CategoryBoost(Category::Physical),
            "wiseglasses" => ItemEffect::CategoryBoost(Category::Special),
            "blackbelt" => boost("Fighting"),
            "blackglasses" => boost("Dark"),
            "charcoal" => boost("Fire"),
            "dragonfang" => boost("Dragon"),
            "fairyfeather" => boost("Fairy"),
            "hardstone" => boost("Rock"),
            "magnet" => boost("Electric"),
            "metalcoat" => boost("Steel"),
            "miracleseed" => boost("Grass"),
            "mysticwater" => boost("Water"),
            "nevermeltice" => boost("Ice"),
            "poisonbarb" => boost("Poison"),
            "sharpbeak" => boost("Flying"),
            "silkscarf" => boost("Normal"),
            "silverpowder" => boost("Bug"),
            "softsand" => boost("Ground"),
            "spelltag" => boost("Ghost"),
            "twistedspoon" | "oddincense" => boost("Psychic"),
            "rockincense" => boost("Rock"),
            "roseincense" => boost("Grass"),
            "seaincense" | "waveincense" => boost("Water"),
            "lightball" => ItemEffect::LightBall,
            "leek" => ItemEffect::Leek,
            "scopelens" => ItemEffect::ScopeLens,
            "widelens" => ItemEffect::WideLens,
            "zoomlens" => ItemEffect::ZoomLens,
            "brightpowder" | "laxincense" => ItemEffect::BrightPowder,
            "thickclub" => ItemEffect::ThickClub,
            "deepseatooth" => ItemEffect::DeepSeaTooth,
            "deepseascale" => ItemEffect::DeepSeaScale,
            "metalpowder" => ItemEffect::MetalPowder,
            "quickpowder" => ItemEffect::QuickPowder,
            "berryjuice" => ItemEffect::BerryJuice,
            "ironball" => ItemEffect::IronBall,
            "metronome" => ItemEffect::Metronome,
            "normalgem" => ItemEffect::Gem(Type::Normal),
            "luckypunch" => ItemEffect::LuckyPunch,
            "stick" => ItemEffect::Stick,
            "berserkgene" => ItemEffect::BerserkGene,
            "pinkbow" | "polkadotbow" => ItemEffect::Bow,
            "mail" => ItemEffect::Mail,
            "blueorb" | "redorb" => ItemEffect::PrimalOrb,
            // Gen 2's Berry and Gold Berry: eaten at the end of the turn below half HP.
            "berry" => ItemEffect::Berry(Berry::Gen2Heal(10)),
            "goldberry" => ItemEffect::Berry(Berry::Gen2Heal(30)),
            "mysteryberry" => ItemEffect::Berry(Berry::Mystery),
            "kingsrock" => ItemEffect::KingsRock,
            "leftovers" => ItemEffect::Leftovers,
            "shellbell" => ItemEffect::ShellBell,
            "bigroot" => ItemEffect::BigRoot,
            "bindingband" => ItemEffect::BindingBand,
            "focussash" => ItemEffect::FocusSash,
            "focusband" => ItemEffect::FocusBand,
            "rockyhelmet" => ItemEffect::RockyHelmet,
            "airballoon" => ItemEffect::AirBalloon,
            "shedshell" => ItemEffect::ShedShell,
            "quickclaw" => ItemEffect::QuickClaw,
            "ejectbutton" => ItemEffect::EjectButton,
            "redcard" => ItemEffect::RedCard,
            "mentalherb" => ItemEffect::MentalHerb,
            "whiteherb" => ItemEffect::WhiteHerb,
            "damprock" => ItemEffect::WeatherRock(Weather::Rain),
            "heatrock" => ItemEffect::WeatherRock(Weather::Sun),
            "smoothrock" => ItemEffect::WeatherRock(Weather::Sand),
            "icyrock" => ItemEffect::WeatherRock(Weather::Snow),
            "lightclay" => ItemEffect::LightClay,
            "terrainextender" => ItemEffect::TerrainExtender,
            "electricseed" => ItemEffect::Seed(Terrain::Electric),
            "grassyseed" => ItemEffect::Seed(Terrain::Grassy),
            "mistyseed" => ItemEffect::Seed(Terrain::Misty),
            "psychicseed" => ItemEffect::Seed(Terrain::Psychic),
            "boosterenergy" => ItemEffect::BoosterEnergy,
            "sitrusberry" => ItemEffect::Berry(Berry::Sitrus),
            "oranberry" => ItemEffect::Berry(Berry::Oran),
            "lumberry" => ItemEffect::Berry(Berry::Lum),
            // Gen 2's berries (Past) are their gen 3 twins', but Miracle Berry, Lum's without its
            // onAfterSetStatus.
            "miracleberry" => ItemEffect::Berry(Berry::Miracle),
            "aspearberry" | "burntberry" => ItemEffect::Berry(Berry::Aspear),
            "cheriberry" | "przcureberry" => ItemEffect::Berry(Berry::Cheri),
            "chestoberry" | "mintberry" => ItemEffect::Berry(Berry::Chesto),
            "pechaberry" | "psncureberry" => ItemEffect::Berry(Berry::Pecha),
            "rawstberry" | "iceberry" => ItemEffect::Berry(Berry::Rawst),
            "persimberry" | "bitterberry" => ItemEffect::Berry(Berry::Persim),
            "leppaberry" => ItemEffect::Berry(Berry::Leppa),
            "figyberry" => ItemEffect::Berry(Berry::PinchHeal(stat::ATK as u8)),
            "iapapaberry" => ItemEffect::Berry(Berry::PinchHeal(stat::DEF as u8)),
            "wikiberry" => ItemEffect::Berry(Berry::PinchHeal(stat::SPA as u8)),
            "aguavberry" => ItemEffect::Berry(Berry::PinchHeal(stat::SPD as u8)),
            "magoberry" => ItemEffect::Berry(Berry::PinchHeal(stat::SPE as u8)),
            "liechiberry" => ItemEffect::Berry(Berry::PinchBoost(stat::ATK as u8)),
            "ganlonberry" => ItemEffect::Berry(Berry::PinchBoost(stat::DEF as u8)),
            "petayaberry" => ItemEffect::Berry(Berry::PinchBoost(stat::SPA as u8)),
            "apicotberry" => ItemEffect::Berry(Berry::PinchBoost(stat::SPD as u8)),
            "salacberry" => ItemEffect::Berry(Berry::PinchBoost(stat::SPE as u8)),
            "lansatberry" => ItemEffect::Berry(Berry::Lansat),
            "starfberry" => ItemEffect::Berry(Berry::Starf),
            "micleberry" => ItemEffect::Berry(Berry::Micle),
            "jabocaberry" => ItemEffect::Berry(Berry::Jaboca),
            "rowapberry" => ItemEffect::Berry(Berry::Rowap),
            "keeberry" => ItemEffect::Berry(Berry::Kee),
            "marangaberry" => ItemEffect::Berry(Berry::Maranga),
            "enigmaberry" => ItemEffect::Berry(Berry::Enigma),
            "custapberry" => ItemEffect::Berry(Berry::Custap),
            "babiriberry" => resist("Steel"),
            "chartiberry" => resist("Rock"),
            "chilanberry" => resist("Normal"),
            "chopleberry" => resist("Fighting"),
            "cobaberry" => resist("Flying"),
            "colburberry" => resist("Dark"),
            "habanberry" => resist("Dragon"),
            "kasibberry" => resist("Ghost"),
            "kebiaberry" => resist("Poison"),
            "occaberry" => resist("Fire"),
            "passhoberry" => resist("Water"),
            "payapaberry" => resist("Psychic"),
            "rindoberry" => resist("Grass"),
            "roseliberry" => resist("Fairy"),
            "shucaberry" => resist("Ground"),
            "tangaberry" => resist("Bug"),
            "wacanberry" => resist("Electric"),
            "yacheberry" => resist("Ice"),
            _ => ItemEffect::Other,
        }
    }
}

/// Whether an item does nothing in battle: no handlers, no Z-Move, Plate, Drive or Memory, no
/// fractional priority (Lagging Tail) or `onNegateImmunity` (Ring Target), and no behaviour the
/// sim, a move or an ability codes by its id (Heavy-Duty Boots, Protective Pads, Grip Claw,
/// Blunder Policy and the rest of `grep hasItem` at the pin).
fn inert_item(item: &raw::Item) -> bool {
    const CHECKED_BY_ID: [&str; 29] = [
        "abilityshield",
        "assaultvest",
        "bindingband",
        "blueorb",
        "blunderpolicy",
        "covertcloak",
        "damprock",
        "gripclaw",
        "griseousorb",
        "heatrock",
        "heavydutyboots",
        "icyrock",
        "ironball",
        "leppaberry",
        "lifeorb",
        "lightclay",
        "loadeddice",
        "metronome",
        "protectivepads",
        "redorb",
        "rustedshield",
        "rustedsword",
        "smoothrock",
        "stickybarb",
        "terrainextender",
        "ultranecroziumz",
        "utilityumbrella",
        "zygardite",
        "ringtarget",
    ];
    let fields = [
        "zMove",
        "onPlate",
        "onDrive",
        "onMemory",
        "onFractionalPriority",
        "onNegateImmunity",
        "forcedForme",
        "isGem",
        "isChoice",
        "boosts",
        "itemUser",
    ];
    !item.scripted
        && !CHECKED_BY_ID.contains(&item.id.as_str())
        && !fields.iter().any(|k| {
            item.extra
                .get(*k)
                .is_some_and(|v| !v.is_null() && v != false)
        })
}

#[derive(Debug, Clone)]
pub struct Nature {
    pub id: String,
    pub name: String,
    /// Stat index raised by 10%, if any.
    pub plus: Option<usize>,
    /// Stat index lowered by 10%, if any.
    pub minus: Option<usize>,
}

/// Lowercases and strips everything but letters and digits, like Showdown's `toID`.
pub fn to_id(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `f` of [`to_id`]'s id for `name`, built on the stack when it fits (setup's lookups by name
/// allocate nothing). Byte-wise filtering gives the same id: a non-ASCII character's UTF-8
/// bytes are never ASCII letters or digits.
pub fn with_id<R>(name: &str, f: impl FnOnce(&str) -> R) -> R {
    let mut buf = [0u8; 64];
    let mut len = 0;
    for b in name.bytes().filter(u8::is_ascii_alphanumeric) {
        if len == buf.len() {
            return f(&to_id(name));
        }
        buf[len] = b.to_ascii_lowercase();
        len += 1;
    }
    f(std::str::from_utf8(&buf[..len]).expect("ASCII letters and digits"))
}

/// A file in data/all/, or in the folder ENGINE_ALL_DATA names.
pub(crate) fn data_path(file: &str) -> String {
    let folder = std::env::var("ENGINE_ALL_DATA")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/data/all").into());
    format!("{folder}/{file}")
}

/// The mods with a whole dex in data/all/ (tools/datagen/export.js MODS). The champions mod's
/// is for the Champions formats beyond Reg M-C; Reg M-C keeps [`Dex::champions`].
pub const MODS: [&str; 18] = [
    "gen1",
    "gen2",
    "gen3",
    "gen4",
    "gen5",
    "gen6",
    "gen7",
    "gen8",
    "gen9",
    "gen9predlc",
    "gen8dlc1",
    "gen7sm",
    "gen6xy",
    "gen5bw1",
    "gen4pt",
    "gen3rs",
    "gen3frlg",
    "champions",
];

impl Dex {
    /// The Reg M-C dex (the Champions legal pool, as the sleek engine has it), parsed on first use.
    pub fn champions() -> &'static Dex {
        static DEX: OnceLock<Dex> = OnceLock::new();
        DEX.get_or_init(|| Dex::parse(DATA).expect("committed data is valid"))
    }

    /// A mod's whole dex, read from `data/all/<mod>.json` on first use (ENGINE_ALL_DATA names
    /// another folder). `None` for a mod not in [`MODS`].
    pub fn for_mod(module: &str) -> Option<&'static Dex> {
        static DEXES: [OnceLock<Dex>; MODS.len()] = [const { OnceLock::new() }; MODS.len()];
        let index = MODS.iter().position(|m| *m == module)?;
        Some(DEXES[index].get_or_init(|| {
            let path = data_path(&format!("{module}.json"));
            let json = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
            Dex::parse(&json).unwrap_or_else(|e| panic!("{path}: {e}"))
        }))
    }

    pub fn parse(json: &str) -> Result<Dex, String> {
        let raw: raw::Data = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let ty = |name: &str| Type::from_name(name).ok_or_else(|| format!("unknown type {name}"));

        // A type the mod does not have (Dark, Steel and Fairy before their gens) has no row and
        // no column: neutral both ways.
        let present = |t: Type| raw.damage_taken.contains_key(t.name());
        let mut chart = [[Matchup::Neutral; Type::COUNT]; Type::COUNT];
        for defending in Type::ALL.into_iter().filter(|&t| present(t)) {
            let row = &raw.damage_taken[defending.name()];
            for attacking in Type::ALL.into_iter().filter(|&t| present(t)) {
                chart[defending as usize][attacking as usize] = match row.get(attacking.name()) {
                    Some(0) => Matchup::Neutral,
                    Some(1) => Matchup::Weak,
                    Some(2) => Matchup::Resists,
                    Some(3) => Matchup::Immune,
                    other => return Err(format!("bad type chart entry {other:?}")),
                };
            }
        }

        let mut cosmetic: Vec<(usize, String)> = Vec::new();
        let mut species = raw
            .species
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                cosmetic.extend(s.cosmetic_formes.iter().map(|name| (i, name.clone())));
                Ok(Species {
                    types: s.types.iter().map(|t| ty(t)).collect::<Result<_, _>>()?,
                    base_stats: [
                        s.base_stats.hp,
                        s.base_stats.atk,
                        s.base_stats.def,
                        s.base_stats.spa,
                        s.base_stats.spd,
                        s.base_stats.spe,
                    ],
                    max_hp: s.max_hp,
                    gender: Gender::from_letter(&s.gender),
                    abilities: s.abilities,
                    weight_hg: (s.weightkg * 10.0).round() as u32,
                    legal: s.legal,
                    is_mega: s.is_mega.unwrap_or(false),
                    primal_or_ultra: s.is_primal || s.forme == "Ultra",
                    base_species: s.base_species,
                    required_item: s.required_item,
                    required_move: s.required_move,
                    battle_only: s.battle_only,
                    nfe: s.nfe,
                    can_gigantamax: s.can_gigantamax,
                    cannot_dynamax: s.cannot_dynamax,
                    id: s.id,
                    name: s.name,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        // A cosmetic forme is its species under its own name and id (`species.get` makes one,
        // and the dumps name it); its id folds the accents (Flabébé-Orange: flabebeorange).
        for (i, name) in cosmetic {
            let mut forme = species[i].clone();
            forme.id = to_id(&name.replace(['é', 'É'], "e"));
            forme.name = name;
            species.push(forme);
        }

        let mut moves = raw
            .moves
            .into_iter()
            .map(convert_move)
            .collect::<Result<Vec<_>, String>>()?;
        for (i, m) in moves.iter_mut().enumerate() {
            m.move_id = Some(MoveId::new(i as u16));
        }
        let struggle = convert_move(raw.struggle)?;
        // Struggle as a move a set can hold too (Challenge Cup gives one to Smeargle): its slot
        // spends PP like any other.
        moves.push(MoveData {
            move_id: Some(MoveId::new(moves.len() as u16)),
            ..struggle.clone()
        });
        let recharge = MoveData {
            id: "recharge".into(),
            name: "Recharge".into(),
            category: Category::Status,
            base_power: 0,
            accuracy: None,
            priority: 0,
            target: MoveTarget::RandomNormal,
            flags: MoveFlags::default(),
            crit_ratio: 0,
            scripted: false,
            script: Script::None,
            handlers: Vec::new(),
            effects: MoveEffects::default(),
            extra: BTreeMap::new(),
            ..struggle.clone()
        };
        let self_curse = moves.iter().find(|m| m.id == "curse").map(|m| MoveData {
            target: MoveTarget::SelfTarget,
            ..m.clone()
        });
        // Gen 3's (data/mods/gen3/moves.ts): accuracy 100 (gen 3's tryMoveHit rolls it) and
        // priority 0.
        let gen3 = raw.meta.generation <= 3;
        let gen1_nomove = moves.iter().find(|m| m.id == "fissure").map(|m| MoveData {
            base_power: 102,
            move_type: Type::Unknown,
            category: Category::Special,
            flags: MoveFlags::default(),
            effects: MoveEffects::default(),
            ..m.clone()
        });
        let bide_hit = moves.iter().find(|m| m.id == "bide").map(|m| MoveData {
            move_type: Type::Normal,
            category: Category::Physical,
            base_power: 0,
            accuracy: gen3.then_some(100),
            priority: if gen3 { 0 } else { 1 },
            target: MoveTarget::Normal,
            flags: MoveFlags::from_names(&["contact".to_string(), "protect".to_string()])
                .expect("known flags"),
            script: Script::BideHit,
            handlers: Vec::new(),
            effects: MoveEffects::default(),
            extra: BTreeMap::new(),
            ..m.clone()
        });

        let confusion_hit = moves.first().map(|m| MoveData {
            id: String::new(),
            move_id: None,
            move_type: Type::Normal,
            category: Category::Physical,
            base_power: 40,
            accuracy: None,
            priority: 0,
            target: MoveTarget::Normal,
            flags: MoveFlags::default(),
            script: Script::None,
            handlers: Vec::new(),
            effects: MoveEffects::default(),
            extra: BTreeMap::new(),
            ..m.clone()
        });

        let abilities: Vec<Ability> = raw
            .abilities
            .into_iter()
            .map(|a| Ability {
                id: a.id,
                name: a.name,
                scripted: a.scripted,
                handlers: a.handlers,
                extra: a.extra,
            })
            .collect();
        let notransform: Vec<String> = abilities
            .iter()
            .filter(|a| {
                a.extra
                    .get("flags")
                    .and_then(|f| f.get("notransform"))
                    .is_some_and(|v| v.as_i64().unwrap_or(0) != 0)
            })
            .map(|a| a.id.clone())
            .collect();
        let items: Vec<Item> = raw
            .items
            .into_iter()
            .map(|i| {
                let fling = i.extra.get("fling").and_then(|f| {
                    let text = |key: &str| f.get(key).and_then(Value::as_str).map(String::from);
                    Some(Fling {
                        base_power: u8::try_from(f.get("basePower")?.as_u64()?).ok()?,
                        status: text("status"),
                        volatile_status: text("volatileStatus"),
                    })
                });
                let effect = if i.mega_stone.as_ref().is_some_and(|m| !m.is_empty()) {
                    ItemEffect::MegaStone
                } else {
                    match ItemEffect::for_item(&i.id) {
                        // A Plate: Charcoal's boost for its `onPlate` type (Z-Crystals have
                        // one too).
                        ItemEffect::Other
                            if !i.extra.contains_key("zMove")
                                && let Some(t) = i
                                    .extra
                                    .get("onPlate")
                                    .and_then(Value::as_str)
                                    .and_then(Type::from_name) =>
                        {
                            ItemEffect::TypeBoost(t)
                        }
                        ItemEffect::Other if i.extra.contains_key("onMemory") => ItemEffect::Memory,
                        // A Gem (`isGem`): its type is in its name.
                        ItemEffect::Other
                            if i.extra.get("isGem") == Some(&Value::Bool(true))
                                && let Some(t) =
                                    i.name.strip_suffix(" Gem").and_then(Type::from_name) =>
                        {
                            ItemEffect::Gem(t)
                        }
                        ItemEffect::Other if i.extra.contains_key("onDrive") => ItemEffect::Drive,
                        // Gen 2's Dragon Scale: the Dragon type item (data/mods/gen2/items.ts;
                        // inert in later gens).
                        ItemEffect::Other
                            if i.id == "dragonscale"
                                && i.handlers.iter().any(|h| h == "onModifyDamage") =>
                        {
                            ItemEffect::TypeBoost(Type::Dragon)
                        }
                        ItemEffect::Other if inert_item(&i) => {
                            if i.extra.get("isBerry").is_some_and(|v| v == true) {
                                ItemEffect::Berry(Berry::Inert)
                            } else {
                                ItemEffect::Inert
                            }
                        }
                        effect => effect,
                    }
                };
                let boosts = parse_boosts(i.extra.get("boosts"));
                let z_crystal = match i.extra.get("zMove") {
                    Some(Value::Bool(true)) => i
                        .extra
                        .get("zMoveType")
                        .and_then(Value::as_str)
                        .and_then(Type::from_name)
                        .map(ZCrystal::Type),
                    Some(Value::String(z)) => Some(ZCrystal::Signature {
                        from: to_id(
                            i.extra
                                .get("zMoveFrom")
                                .and_then(Value::as_str)
                                .unwrap_or(""),
                        ),
                        z: to_id(z),
                        users: i
                            .extra
                            .get("itemUser")
                            .and_then(Value::as_array)
                            .map(|users| {
                                users
                                    .iter()
                                    .filter_map(|u| u.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    }),
                    _ => None,
                };
                let effect = if z_crystal.is_some() {
                    ItemEffect::ZCrystal
                } else {
                    effect
                };
                Item {
                    boosts,
                    z_crystal,
                    name: i.name,
                    scripted: i.scripted,
                    handlers: i.handlers,
                    effect,
                    mega_stone: i.mega_stone.unwrap_or_default(),
                    extra: i.extra,
                    fling,
                    id: i.id,
                }
            })
            .collect();
        let natures = raw
            .natures
            .into_iter()
            .map(|n| {
                let stat = |s: &Option<String>| match s {
                    None => Ok(None),
                    Some(name) => stat::from_name(name)
                        .map(Some)
                        .ok_or_else(|| format!("bad nature stat {name}")),
                };
                Ok(Nature {
                    plus: stat(&n.plus)?,
                    minus: stat(&n.minus)?,
                    id: n.id,
                    name: n.name,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;

        fn index<T, I>(
            entries: &[T],
            id: impl Fn(&T) -> &str,
            make: impl Fn(u16) -> I,
        ) -> HashMap<String, I> {
            entries
                .iter()
                .enumerate()
                .map(|(i, e)| (id(e).to_string(), make(i as u16)))
                .collect()
        }
        // Hidden Power's typed placeholders (`Hidden Power Fire`...) share its id: the id is the
        // base move's, and each placeholder's name finds it too (`Pokemon` replaces the move
        // with `hiddenpower`, keeping the type as `hpType`).
        let mut move_ids: HashMap<String, MoveId> = HashMap::new();
        for (i, m) in moves.iter().enumerate() {
            move_ids
                .entry(m.id.clone())
                .or_insert(MoveId::new(i as u16));
        }
        for m in &moves {
            if m.extra.contains_key("placeholderFor") {
                let base = move_ids[&m.id];
                move_ids.insert(to_id(&m.name), base);
            }
        }
        let metronome = raw
            .metronome
            .iter()
            .map(|id| {
                move_ids
                    .get(id)
                    .copied()
                    .ok_or(format!("Metronome's {id}: not in the dex"))
            })
            .collect::<Result<Vec<MoveId>, String>>()?;
        Ok(Dex {
            champions: raw.meta.module.as_deref() == Some("champions")
                || raw.meta.format_id.starts_with("gen9champions"),
            species_ids: index(&species, |s| &s.id, SpeciesId::new),
            move_ids,
            ability_ids: index(&abilities, |a| &a.id, AbilityId::new),
            item_ids: index(&items, |i| &i.id, ItemId::new),
            nature_ids: index(&natures, |n| &n.id, NatureId::new),
            z_moves: Default::default(),
            meta: raw.meta,
            species,
            moves,
            struggle,
            recharge,
            self_curse,
            bide_hit,
            gen1_nomove,
            confusion_hit,
            metronome,
            abilities,
            notransform,
            items,
            natures,
            type_chart: TypeChart(
                chart,
                Type::ALL.map(|t| {
                    raw.effect_immunities
                        .get(t.name())
                        .cloned()
                        .unwrap_or_default()
                }),
                if raw.types.is_empty() {
                    Type::ALL.into_iter().filter(|&t| present(t)).collect()
                } else {
                    raw.types
                        .iter()
                        .map(|name| ty(name))
                        .collect::<Result<_, _>>()?
                },
            ),
            max_moves: Default::default(),
            supported_moves: OnceLock::new(),
        })
    }

    /// `getMaxMove`'s choice for a move of `move_type` (after ModifyType): a Gigantamax
    /// Pokémon's G-Max move (`gigantamax`) for a damaging move of its type, else the type's
    /// Max Move, or Max Guard for a Status move. `None` for a type with none (`???`, Stellar)
    /// and Struggle, which stays itself.
    pub fn max_move_id(
        &self,
        base: &MoveData,
        move_type: Type,
        gigantamax: Option<MoveId>,
    ) -> Option<MoveId> {
        if base.id == "struggle" {
            return None;
        }
        if base.category != Category::Status
            && let Some(gmax) = gigantamax.filter(|&g| self.move_data(g).move_type == move_type)
        {
            return Some(gmax);
        }
        let id = if base.category == Category::Status {
            "maxguard"
        } else {
            MAX_MOVES.iter().find(|(t, _)| *t == move_type)?.1
        };
        self.move_id(id)
    }

    /// `getActiveMaxMove`: the Max Move `max` as used in place of `base`, with `base`'s Max Move
    /// power (`maxMove.basePower`; G-Max Drum Solo, Fireball and Hydrosnipe keep their 160) and
    /// category for a damaging move, and `baseMove`. Made once per pair and kept for the dex's
    /// life, like the dex itself.
    pub fn max_move(&'static self, max: MoveId, base: &MoveData) -> &'static MoveData {
        let base_id = base.move_id.expect("a move from the dex");
        let mut made = self.max_moves.lock().unwrap_or_else(|e| e.into_inner());
        made.entry((max, base_id)).or_insert_with(|| {
            let mut data = self.move_data(max).clone();
            if base.category != Category::Status {
                if !["gmaxdrumsolo", "gmaxfireball", "gmaxhydrosnipe"].contains(&data.id.as_str()) {
                    data.base_power = u16::from(base.max_power);
                }
                data.category = base.category;
            }
            data.base_move = Some(base_id);
            Box::leak(Box::new(data))
        })
    }

    /// Looks up by Showdown id or display name (`"Charizard-Mega-Y"` and `"charizardmegay"` both work).
    pub fn species_id(&self, name: &str) -> Option<SpeciesId> {
        with_id(name, |id| self.species_ids.get(id).copied())
    }

    pub fn move_id(&self, name: &str) -> Option<MoveId> {
        with_id(name, |id| self.move_ids.get(id).copied())
    }

    pub fn ability_id(&self, name: &str) -> Option<AbilityId> {
        with_id(name, |id| self.ability_ids.get(id).copied())
    }

    pub fn item_id(&self, name: &str) -> Option<ItemId> {
        with_id(name, |id| self.item_ids.get(id).copied())
    }

    pub fn nature_id(&self, name: &str) -> Option<NatureId> {
        with_id(name, |id| self.nature_ids.get(id).copied())
    }

    pub fn species(&self, id: SpeciesId) -> &Species {
        &self.species[id.index()]
    }

    pub fn move_data(&self, id: MoveId) -> &MoveData {
        &self.moves[id.index()]
    }

    pub fn ability(&self, id: AbilityId) -> &Ability {
        &self.abilities[id.index()]
    }

    pub fn item(&self, id: ItemId) -> &Item {
        &self.items[id.index()]
    }

    pub fn nature(&self, id: NatureId) -> &Nature {
        &self.natures[id.index()]
    }

    /// `getZMove(move, pokemon, true)`: the Z-Move `crystal` makes of `base` (a status move's is
    /// the move itself), if any. The holder's species is not checked here (`itemUser`).
    pub fn z_move_id(&self, crystal: &ZCrystal, base: &MoveData) -> Option<MoveId> {
        match crystal {
            ZCrystal::Signature { from, z, .. } => {
                (base.id == *from).then(|| self.move_id(z)).flatten()
            }
            ZCrystal::Type(t) if base.move_type != *t => None,
            ZCrystal::Type(_) if base.category == Category::Status => base.move_id,
            ZCrystal::Type(t) if base.z_move.power > 0 => self.z_move_of_type(*t),
            ZCrystal::Type(_) => None,
        }
    }

    /// The Z-Move a damaging move of `move_type` becomes ([`Z_MOVES`]).
    pub fn z_move_of_type(&self, move_type: Type) -> Option<MoveId> {
        let id = Z_MOVES.iter().find(|(t, _)| *t == move_type)?.1;
        self.move_id(id)
    }

    /// `getActiveZMove`: `base` as used through `crystal`. A species' crystal makes its move
    /// its Z-Move; a status move is itself, as a Z-Move (`isZ`); a damaging move of type
    /// `move_type` (its type after Weather Ball's ModifyType) becomes the type's Z-Move with
    /// `base`'s Z-Move power, category and priority. `None` for a type with none (`???`).
    /// Made once per pair and kept for the dex's life, like the dex itself.
    pub fn z_move(
        &'static self,
        crystal: Option<&ZCrystal>,
        base: &MoveData,
        move_type: Type,
    ) -> Option<&'static MoveData> {
        let base_id = base.move_id?;
        let signature = match crystal {
            Some(ZCrystal::Signature { from, z, .. }) if base.id == *from => self.move_id(z),
            _ => None,
        };
        let z = match signature {
            Some(z) => z,
            None if base.category == Category::Status => base_id,
            None => self.z_move_of_type(move_type)?,
        };
        let variant = !std::ptr::eq(base, self.move_data(base_id));
        let mut made = self.z_moves.lock().unwrap_or_else(|e| e.into_inner());
        Some(*made.entry((z, base_id, variant)).or_insert_with(|| {
            let data = if signature.is_some() {
                self.move_data(z).clone()
            } else if base.category == Category::Status {
                MoveData {
                    is_z: true,
                    ..base.clone()
                }
            } else {
                MoveData {
                    base_power: u16::from(base.z_move.power),
                    category: base.category,
                    // Copied for Quick Guard.
                    priority: base.priority,
                    ..self.move_data(z).clone()
                }
            };
            Box::leak(Box::new(MoveData {
                z_powered: true,
                ..data
            }))
        }))
    }
}

fn convert_move(mut m: raw::Move) -> Result<MoveData, String> {
    let ty = |name: &str| Type::from_name(name).ok_or_else(|| format!("unknown type {name}"));
    // Dynamax's fields are the engine's own, not effects for support to check.
    let max_power = m
        .extra
        .remove("maxMove")
        .and_then(|v| v.get("basePower")?.as_u64())
        .map_or(0, |p| p as u8);
    let is_max = m.extra.remove("isMax").is_some_and(|v| v != false);
    // Z-Moves' fields are the engine's own, not effects for support to check.
    let z_move =
        ZMove::parse(m.extra.remove("zMove").as_ref()).map_err(|e| format!("{}: {e}", m.id))?;
    let is_z = m.extra.remove("isZ").is_some_and(|v| v != false);
    let accuracy = match &m.accuracy {
        Value::Bool(true) => None,
        Value::Number(n) => Some(n.as_u64().ok_or("bad accuracy")? as u8),
        other => return Err(format!("{}: bad accuracy {other}", m.id)),
    };
    Ok(MoveData {
        move_id: None,
        move_type: ty(&m.move_type)?,
        category: match m.category.as_str() {
            "Physical" => Category::Physical,
            "Special" => Category::Special,
            "Status" => Category::Status,
            other => return Err(format!("{}: bad category {other}", m.id)),
        },
        base_power: m.base_power,
        accuracy,
        pp: m.pp,
        no_pp_boosts: m.no_pp_boosts,
        priority: m.priority,
        target: MoveTarget::from_name(&m.target)
            .ok_or_else(|| format!("{}: bad target {}", m.id, m.target))?,
        flags: MoveFlags::from_names(m.flags.keys())?,
        crit_ratio: m.crit_ratio,
        scripted: m.scripted,
        script: Script::for_move(&m.id),
        handlers: m.handlers,
        effects: MoveEffects::parse(&m.extra),
        extra: m.extra,
        id: m.id,
        name: m.name,
        max_power,
        is_max,
        base_move: None,
        z_move,
        is_z,
        z_powered: false,
    })
}

/// The JSON shapes written by tools/datagen.
mod raw {
    use super::*;

    #[derive(Deserialize)]
    pub struct Data {
        pub meta: Meta,
        pub species: Vec<Species>,
        pub moves: Vec<Move>,
        pub struggle: Move,
        #[serde(default)]
        pub metronome: Vec<String>,
        pub abilities: Vec<Ability>,
        pub items: Vec<Item>,
        pub natures: Vec<Nature>,
        pub damage_taken: BTreeMap<String, BTreeMap<String, u8>>,
        pub effect_immunities: BTreeMap<String, Vec<String>>,
        /// `types.names()`, in the mod's order.
        #[serde(default)]
        pub types: Vec<String>,
    }

    #[derive(Deserialize)]
    pub struct Stats {
        pub hp: u16,
        pub atk: u16,
        pub def: u16,
        pub spa: u16,
        pub spd: u16,
        pub spe: u16,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Species {
        pub id: String,
        pub name: String,
        pub types: Vec<String>,
        pub base_stats: Stats,
        #[serde(default, rename = "maxHP")]
        pub max_hp: Option<u16>,
        #[serde(default)]
        pub gender: String,
        pub abilities: BTreeMap<String, String>,
        pub weightkg: f64,
        pub legal: bool,
        pub is_mega: Option<bool>,
        #[serde(default)]
        pub is_primal: bool,
        #[serde(default)]
        pub forme: String,
        pub base_species: String,
        pub required_item: Option<String>,
        #[serde(default)]
        pub required_move: Option<String>,
        #[serde(default, deserialize_with = "one_or_many")]
        pub battle_only: Vec<String>,
        /// Not fully evolved (Eviolite); only in the whole dexes.
        #[serde(default)]
        pub nfe: bool,
        /// The cosmetic formes (Sawsbuck-Winter): the species under another name.
        #[serde(default, rename = "cosmeticFormes")]
        pub cosmetic_formes: Vec<String>,
        /// Gen 8's Dynamax data (tools/datagen/export.js).
        #[serde(default)]
        pub can_gigantamax: Option<String>,
        #[serde(default)]
        pub cannot_dynamax: bool,
    }

    /// A string, or a list of them (Showdown's `battleOnly` is a list for Ultra Necrozma).
    fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        Ok(match Option::<OneOrMany>::deserialize(d)? {
            None => Vec::new(),
            Some(OneOrMany::One(name)) => vec![name],
            Some(OneOrMany::Many(names)) => names,
        })
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Move {
        pub id: String,
        pub name: String,
        #[serde(rename = "type")]
        pub move_type: String,
        pub category: String,
        pub base_power: u16,
        pub accuracy: Value,
        pub pp: u8,
        #[serde(default, rename = "noPPBoosts")]
        pub no_pp_boosts: bool,
        pub priority: i8,
        pub target: String,
        pub flags: BTreeMap<String, u8>,
        pub crit_ratio: u8,
        pub scripted: bool,
        pub handlers: Vec<String>,
        #[serde(flatten)]
        pub extra: BTreeMap<String, Value>,
    }

    #[derive(Deserialize)]
    pub struct Ability {
        pub id: String,
        pub name: String,
        pub scripted: bool,
        pub handlers: Vec<String>,
        #[serde(flatten)]
        pub extra: BTreeMap<String, Value>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Item {
        pub id: String,
        pub name: String,
        pub scripted: bool,
        pub handlers: Vec<String>,
        pub mega_stone: Option<BTreeMap<String, String>>,
        #[serde(flatten)]
        pub extra: BTreeMap<String, Value>,
    }

    #[derive(Deserialize)]
    pub struct Nature {
        pub id: String,
        pub name: String,
        pub plus: Option<String>,
        pub minus: Option<String>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_whole_legal_pool() {
        let dex = Dex::champions();
        assert_eq!(dex.meta.format_id, "gen9championsvgc2026regmc");
        assert_eq!(dex.meta.game_type, "doubles");
        // 293 species and 38 cosmetic formes (Vivillon's patterns and the like).
        assert_eq!(dex.species.iter().filter(|s| s.legal).count(), 293 + 38);
        // The pool's 510 and Struggle.
        assert_eq!(dex.moves.len(), 511);
        // (Aura Guard joined the pool at 035c1a1f3.)
        assert_eq!(dex.abilities.len(), 216);
        // At 7aa073fb2 Showdown's Reg M-C runs on the M-D champions mod: its pool lists M-D's 12
        // new items (Choice Band and Specs, Assault Vest, the orbs, four Mega Stones, ...).
        assert_eq!(dex.items.len(), 178);
        assert_eq!(dex.natures.len(), 25);
    }

    #[test]
    fn loads_every_mod() {
        for module in MODS {
            let dex = Dex::for_mod(module).unwrap();
            assert_eq!(dex.meta.format_id, module);
            assert_eq!(dex.natures.len(), 25, "{module}");
        }
        // Counts at the pin (035c1a1f3): tools/datagen/export.js --mod all prints them (Struggle
        // aside, which the dex adds to the moves).
        let gen1 = Dex::for_mod("gen1").unwrap();
        assert_eq!((gen1.species.len(), gen1.moves.len()), (151, 165));
        let gen9 = Dex::for_mod("gen9").unwrap();
        let counts = (gen9.species.len(), gen9.moves.len(), gen9.abilities.len());
        // 1,365 species and 89 cosmetic formes; Struggle joins the moves.
        assert_eq!((counts, gen9.items.len()), ((1365 + 89, 937, 311), 536));
        // The champions mod's whole dex: gen 9's with Champions' changes and new Megas (1,409
        // species and 89 cosmetic formes; 577 items: at 7aa073fb2 Heatranite and Tatsugirinite
        // are back, with Heatran-Mega and the three Tatsugiri Megas).
        let champions = Dex::for_mod("champions").unwrap();
        let counts = (champions.species.len(), champions.moves.len());
        assert_eq!((counts, champions.items.len()), ((1409 + 89, 937), 577));
        assert!(champions.champions && Dex::champions().champions && !gen9.champions);
    }

    #[test]
    fn items_with_no_battle_effect_are_inert() {
        let dex = Dex::for_mod("gen9").unwrap();
        let effect = |name: &str| dex.item(dex.item_id(name).unwrap()).effect;
        for name in [
            "Poke Ball",
            "Fire Stone",
            "Strawberry Sweet",
            "TR00",
            "Bottle Cap",
        ] {
            assert_eq!(effect(name), ItemEffect::Inert, "{name}");
        }
        assert_eq!(effect("Pomeg Berry"), ItemEffect::Berry(Berry::Inert));
        // A Plate boosts its type; a Z-Crystal (which has an `onPlate` too) is a Z-Crystal.
        assert_eq!(effect("Flame Plate"), ItemEffect::TypeBoost(Type::Fire));
        assert_eq!(effect("Darkinium Z"), ItemEffect::ZCrystal);
        // Not inert (an effect of their own, or none modelled yet): coded by id elsewhere,
        // Z-Crystals, Plates' kin, fractional priority, onNegateImmunity.
        for name in [
            "Heavy-Duty Boots",
            "Protective Pads",
            "Grip Claw",
            "Blunder Policy",
            "Ring Target",
            "Aloraichium Z",
            "Buginium Z",
            "Lagging Tail",
            "Rusted Sword",
        ] {
            assert_ne!(effect(name), ItemEffect::Inert, "{name}");
        }
    }

    #[test]
    fn looks_up_by_name_or_id() {
        let dex = Dex::champions();
        let garchomp = dex.species(dex.species_id("Garchomp").unwrap());
        assert_eq!(garchomp.types, vec![Type::Dragon, Type::Ground]);
        assert_eq!(garchomp.base_stats, [108, 130, 95, 80, 85, 102]);
        assert_eq!(
            dex.species_id("Charizard-Mega-Y"),
            dex.species_id("charizardmegay")
        );
        let mega = dex.species(dex.species_id("Charizard-Mega-Y").unwrap());
        assert!(mega.is_mega && !mega.legal);
        assert_eq!(mega.required_item.as_deref(), Some("Charizardite Y"));
        assert_eq!(mega.battle_only, ["Charizard"]);
        // Not always the base species: Floette-Mega starts the battle as Floette-Eternal.
        let floette = dex.species(dex.species_id("Floette-Mega").unwrap());
        assert_eq!(floette.battle_only, ["Floette-Eternal"]);
        assert!(garchomp.battle_only.is_empty());
    }

    #[test]
    fn flag_lookup_follows_the_names() {
        for (i, name) in MoveFlags::NAMES.iter().enumerate() {
            assert!(MoveFlags(1 << i).has(name), "{name}");
            assert!(!MoveFlags(!(1 << i)).has(name), "{name}");
        }
    }

    #[test]
    fn reads_move_data() {
        let dex = Dex::champions();
        let eq = dex.move_data(dex.move_id("Earthquake").unwrap());
        assert_eq!(
            (eq.move_type, eq.category, eq.base_power, eq.accuracy, eq.pp),
            (Type::Ground, Category::Physical, 100, Some(100), 10)
        );
        assert_eq!(eq.target, MoveTarget::AllAdjacent);
        assert!(!eq.scripted);
        assert!(eq.flags.has("protect") && !eq.flags.has("contact"));

        let protect = dex.move_data(dex.move_id("Protect").unwrap());
        assert_eq!(
            (protect.accuracy, protect.priority, protect.target),
            (None, 4, MoveTarget::SelfTarget)
        );
        assert!(protect.scripted);

        let air_cutter = dex.move_data(dex.move_id("Air Cutter").unwrap());
        assert_eq!(air_cutter.crit_ratio, 2);
    }

    #[test]
    fn struggle_is_loaded_separately() {
        let dex = Dex::champions();
        assert_eq!(dex.struggle.id, "struggle");
        assert_eq!(
            (
                dex.struggle.base_power,
                dex.struggle.accuracy,
                dex.struggle.target
            ),
            (50, None, MoveTarget::RandomNormal)
        );
        // A set can hold it too, as a move of its own.
        let held = dex.move_id("Struggle").expect("Struggle is a move");
        assert_eq!(dex.move_data(held).id, "struggle");
    }

    #[test]
    fn parses_move_effects() {
        let dex = Dex::champions();
        let effects = |name: &str| dex.move_data(dex.move_id(name).unwrap()).effects.clone();
        assert_eq!(effects("Swords Dance").boosts, Some([2, 0, 0, 0, 0, 0, 0]));
        assert!(effects("Swords Dance").ignore_immunity);
        assert_eq!(
            effects("Close Combat").self_boosts,
            Some((None, [0, -1, 0, -1, 0, 0, 0]))
        );
        let crunch = effects("Crunch");
        assert_eq!(
            crunch.secondaries,
            vec![Secondary {
                chance: Some(20),
                boosts: Some([0, -1, 0, 0, 0, 0, 0]),
                self_boosts: None,
                status: None,
                volatile_status: None,
            }]
        );
        assert_eq!(effects("Thunder Wave").status.as_deref(), Some("par"));
        assert_eq!(
            effects("Flamethrower").secondaries[0].status.as_deref(),
            Some("brn")
        );
        assert!(effects("Scald").thaws_target);
        assert_eq!(effects("Bullet Seed").multihit, Some((2, 5)));
        assert_eq!(effects("Double Hit").multihit, Some((2, 2)));
        assert!(effects("Population Bomb").multiaccuracy);
        assert!(effects("U-turn").self_switch);
        assert!(effects("Dragon Tail").force_switch);
        assert_eq!(
            effects("Hyper Beam").self_volatile.as_deref(),
            Some("mustrecharge")
        );
        assert!(effects("Frost Breath").will_crit);
        assert!(effects("Sacred Sword").ignore_defensive);
        assert!(effects("Sacred Sword").ignore_evasion);
        assert!(effects("Foul Play").offense_from_target);
        assert_eq!(effects("Body Press").offensive_stat, Some(stat::DEF));
        assert_eq!(effects("Psyshock").defensive_stat, Some(stat::DEF));
        assert_eq!(
            effects("Seismic Toss").fixed_damage,
            Some(FixedDamage::Level)
        );
        assert_eq!(effects("Fissure").ohko, Some(None));
        assert_eq!(effects("Sheer Cold").ohko, Some(Some(Type::Ice)));
        assert_eq!(
            effects("Explosion").selfdestruct,
            Some(SelfDestruct::Always)
        );
        assert_eq!(effects("Memento").selfdestruct, Some(SelfDestruct::IfHit));
        assert_eq!(
            effects("Rock Slide").secondaries[0]
                .volatile_status
                .as_deref(),
            Some("flinch")
        );
        assert_eq!(
            effects("Confuse Ray").volatile_status.as_deref(),
            Some("confusion")
        );
        // Fire Fang rolls burn and flinch separately.
        let fang = effects("Fire Fang").secondaries;
        assert_eq!(fang.len(), 2);
        assert_eq!(fang[0].status.as_deref(), Some("brn"));
        assert_eq!(fang[1].volatile_status.as_deref(), Some("flinch"));
        assert_eq!(
            effects("Flame Charge").secondaries[0].self_boosts,
            Some([0, 0, 0, 0, 1, 0, 0])
        );
        assert_eq!(
            effects("Clanging Scales").self_boost,
            Some([0, -1, 0, 0, 0, 0, 0])
        );
        assert_eq!(effects("Brave Bird").recoil, Some((33, 100)));
        assert_eq!(effects("Giga Drain").drain, Some((1, 2)));
        assert_eq!(effects("Dragon Claw"), MoveEffects::default());
    }

    #[test]
    fn type_chart_matches_known_matchups() {
        let chart = &Dex::champions().type_chart;
        assert_eq!(chart.matchup(Type::Fire, Type::Grass), Matchup::Weak);
        assert!(chart.immune(Type::Ground, &[Type::Fire, Type::Flying]));
        assert!(chart.immune(Type::Dragon, &[Type::Fairy]));
        assert!(chart.immune(Type::Normal, &[Type::Ghost]));
        assert_eq!(
            chart.effectiveness(Type::Ice, &[Type::Dragon, Type::Ground]),
            2
        );
        assert_eq!(
            chart.effectiveness(Type::Fire, &[Type::Water, Type::Rock]),
            -2
        );
    }

    #[test]
    fn type_chart_carries_non_type_immunities() {
        let chart = &Dex::champions().type_chart;
        assert!(chart.immune_to_effect("powder", &[Type::Bug, Type::Grass]));
        assert!(!chart.immune_to_effect("powder", &[Type::Bug]));
        assert!(chart.immune_to_effect("par", &[Type::Electric]));
        assert!(chart.immune_to_effect("brn", &[Type::Fire]));
        assert!(chart.immune_to_effect("frz", &[Type::Ice]));
        assert!(chart.immune_to_effect("psn", &[Type::Steel, Type::Flying]));
        assert!(chart.immune_to_effect("psn", &[Type::Poison]));
        // Ghost's trapping immunity left the chart at Showdown fa76963dc (runTrappingImmunity,
        // gens 6+ only, Battle::trapping_immune).
        assert!(!chart.immune_to_effect("trapped", &[Type::Ghost]));
        assert!(chart.immune_to_effect("prankster", &[Type::Dark, Type::Fairy]));
        assert!(!chart.immune_to_effect("prankster", &[Type::Fairy]));
    }

    #[test]
    fn natures_raise_and_lower_stats() {
        let dex = Dex::champions();
        let adamant = dex.nature(dex.nature_id("Adamant").unwrap());
        assert_eq!(
            (adamant.plus, adamant.minus),
            (Some(stat::ATK), Some(stat::SPA))
        );
        let hardy = dex.nature(dex.nature_id("Hardy").unwrap());
        assert_eq!((hardy.plus, hardy.minus), (None, None));
    }

    #[test]
    fn to_id_matches_showdown() {
        assert_eq!(to_id("Charizard-Mega-Y"), "charizardmegay");
        assert_eq!(to_id("King's Rock"), "kingsrock");
        assert_eq!(to_id("U-turn"), "uturn");
    }
}

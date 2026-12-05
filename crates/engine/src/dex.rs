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

// The pool `crate::POOL_PATH` names (data/regulation.json picks it).
const DATA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/",
    env!("ENGINE_FORMAT"),
    ".json"
));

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
    pub abilities: Vec<Ability>,
    pub items: Vec<Item>,
    pub natures: Vec<Nature>,
    pub type_chart: TypeChart,
    species_ids: HashMap<String, SpeciesId>,
    move_ids: HashMap<String, MoveId>,
    ability_ids: HashMap<String, AbilityId>,
    item_ids: HashMap<String, ItemId>,
    nature_ids: HashMap<String, NatureId>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Meta {
    pub format: String,
    pub format_id: String,
    pub game_type: String,
    pub showdown_commit: String,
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
    /// The species' only possible gender, if it has just one.
    pub gender: Option<Gender>,
    /// Ability names by slot (`0`, `1`, `H`).
    pub abilities: BTreeMap<String, String>,
    /// Weight in hectograms, as Showdown stores it.
    pub weight_hg: u32,
    /// False for battle-only formes such as Megas.
    pub legal: bool,
    pub is_mega: bool,
    pub base_species: String,
    pub required_item: Option<String>,
    /// For a battle-only forme, the forme it starts the battle as (`Floette-Eternal` for
    /// `Floette-Mega`): Showdown's validator rewrites a submitted set to it.
    pub battle_only: Option<String>,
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
    pub const NAMES: [&str; 37] = [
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
}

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

/// The weathers moves can start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Weather {
    #[default]
    None,
    Rain,
    Sun,
    Sand,
    Snow,
}

impl Weather {
    /// From a move's `weather` field, which Showdown spells in mixed case.
    pub fn from_showdown(name: &str) -> Option<Weather> {
        Some(match name.to_ascii_lowercase().as_str() {
            "raindance" => Weather::Rain,
            "sunnyday" => Weather::Sun,
            "sandstorm" => Weather::Sand,
            "snowscape" => Weather::Snow,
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
        }
    }
}

/// Moves whose Showdown custom code the engine implements, by behaviour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Script {
    #[default]
    None,
    /// Protect, Detect, Endure, Spiky Shield, King's Shield and Baneful Bunker: a stall check
    /// before use, then the move's volatile and `stall`.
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
    /// Sucker Punch: fails unless the target is about to use a damaging move.
    SuckerPunch,
    /// Upper Hand: fails unless the target is about to use a damaging move with raised priority.
    UpperHand,
    /// Reflect, Light Screen, Aurora Veil (only in snow) and Safeguard: 5-turn side conditions.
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
    /// Crush Grip: power in proportion to the target's HP, from 120.
    CrushGrip,
    /// Conversion: the user takes the type of its first move.
    Conversion,
    /// Conversion 2: the user takes a random type resisting the target's last move used.
    Conversion2,
    /// Doodle: the user and its ally take the target's ability.
    Doodle,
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
    /// Assurance: double power against a target hurt this turn.
    Assurance,
    /// Avalanche: double power against a target that damaged the user this turn.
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
    /// Super Fang: damage equal to half the target's HP.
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
    /// High Jump Kick, Axe Kick and Supercell Slam: the user takes half its max HP if the move
    /// fails (misses, is blocked or hits an immune target).
    Crash,
    /// Steel Beam: costs half the user's max HP, rounded, whether it hits or fails.
    SteelBeam,
    /// Glaive Rush: until its next move, the user is always hit and takes double damage.
    GlaiveRush,
    /// Belly Drum: half the user's max HP for +6 Attack; fails at half HP or less.
    BellyDrum,
    /// Clangorous Soul: a third of the user's max HP for +1 to every stat.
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
    /// Heal Bell: cures the status of every Pokémon on the user's team.
    HealBell,
    /// Wish: at the end of the next turn, the Pokémon in the user's position heals half the
    /// user's max HP.
    Wish,
    /// Healing Wish: the user faints, and the next Pokémon in its position that is hurt or has a
    /// status is fully healed.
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
    /// Spirit Shackle: its hit traps the target like Mean Look.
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
    /// Power Swap (Attack and Special Attack) and Guard Swap (Defense and Special Defense): the
    /// user and target swap those stat stages.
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
    /// Order Up: its onAfterMoveSecondarySelf boosts a commanded Dondozo by its Tatsugiri.
    OrderUp,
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
    /// Lock-On: the user's moves at the target never miss until the end of the next turn.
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
    /// sun, Electro Shot in rain). Fly, Bounce, Dig, Dive and Phantom Force leave the user
    /// semi-invulnerable while charging.
    TwoTurn,
    /// Focus Punch: focuses before the turn's moves (priority -3), and fails if a damaging move
    /// hit the user first.
    FocusPunch,
    /// Beak Blast: heats up before the turn's moves (priority -3), burning Pokémon that make
    /// contact with the user until it moves.
    BeakBlast,
    /// Future Sight: hits the target's position at the end of the turn after next.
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
    /// Magnetic Flux: boosts allies with Plus or Minus, so with no abilities it fails.
    MagneticFlux,
    /// Aura Wheel: only Morpeko can use it.
    AuraWheel,
    /// Copycat: uses the last move used in the battle.
    Copycat,
    /// Transform: the user copies the target (species, types, stats, moves with 5 PP, stages).
    Transform,
}

impl Script {
    pub fn for_move(id: &str) -> Script {
        match id {
            "protect" | "detect" | "endure" | "spikyshield" | "kingsshield" | "banefulbunker" => {
                Script::Protect
            }
            "fakeout" | "firstimpression" => Script::FirstTurnOnly,
            "tailwind" => Script::Tailwind,
            "trickroom" => Script::TrickRoom,
            "followme" | "ragepowder" => Script::Redirect,
            "tripleaxel" => Script::TripleAxel,
            "helpinghand" => Script::HelpingHand,
            "wideguard" => Script::WideGuard,
            "quickguard" => Script::QuickGuard,
            "suckerpunch" => Script::SuckerPunch,
            "upperhand" => Script::UpperHand,
            "reflect" | "lightscreen" | "auroraveil" | "safeguard" => Script::Screen,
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
            "crushgrip" => Script::CrushGrip,
            "conversion" => Script::Conversion,
            "conversion2" => Script::Conversion2,
            "doodle" => Script::Doodle,
            "gyroball" => Script::GyroBall,
            "electroball" => Script::ElectroBall,
            "lowkick" | "grassknot" => Script::LowKick,
            "heavyslam" | "heatcrash" => Script::HeavySlam,
            "acrobatics" => Script::Acrobatics,
            "burningjealousy" => Script::BurningJealousy,
            "alluringvoice" => Script::AlluringVoice,
            "payback" => Script::Payback,
            "assurance" => Script::Assurance,
            "avalanche" => Script::Avalanche,
            "lashout" => Script::LashOut,
            "stompingtantrum" | "temperflare" => Script::StompingTantrum,
            "ragefist" => Script::RageFist,
            "lastrespects" => Script::LastRespects,
            "round" => Script::Round,
            "ficklebeam" => Script::FickleBeam,
            "superfang" => Script::SuperFang,
            "endeavor" => Script::Endeavor,
            "finalgambit" => Script::FinalGambit,
            "counter" | "mirrorcoat" => Script::Counter,
            "metalburst" | "comeuppance" => Script::MetalBurst,
            "freezedry" => Script::FreezeDry,
            "flyingpress" => Script::FlyingPress,
            "doubleshock" | "burnup" => Script::LoseType,
            "triattack" | "direclaw" => Script::RandomStatus,
            "shellsidearm" => Script::ShellSideArm,
            "sparklingaria" => Script::SparklingAria,
            "eeriespell" => Script::EerieSpell,
            "spite" => Script::Spite,
            "snipeshot" => Script::SnipeShot,
            "dragondarts" => Script::DragonDarts,
            "watershuriken" => Script::WaterShuriken,
            "beatup" => Script::BeatUp,
            "highjumpkick" | "axekick" | "supercellslam" => Script::Crash,
            "steelbeam" => Script::SteelBeam,
            "glaiverush" => Script::GlaiveRush,
            "bellydrum" => Script::BellyDrum,
            "clangoroussoul" => Script::ClangorousSoul,
            "noretreat" => Script::NoRetreat,
            "roost" => Script::Roost,
            "rest" => Script::Rest,
            "painsplit" => Script::PainSplit,
            "strengthsap" => Script::StrengthSap,
            "healbell" => Script::HealBell,
            "wish" => Script::Wish,
            "healingwish" => Script::HealingWish,
            "revivalblessing" => Script::RevivalBlessing,
            "aquaring" | "ingrain" | "saltcure" | "syrupbomb" => Script::Lingering,
            "leechseed" => Script::LeechSeed,
            "curse" => Script::Curse,
            "yawn" => Script::Yawn,
            "perishsong" => Script::PerishSong,
            "destinybond" => Script::DestinyBond,
            "meanlook" | "block" => Script::MeanLook,
            "spiritshackle" => Script::SpiritShackle,
            "jawlock" => Script::JawLock,
            "octolock" => Script::Octolock,
            "fairylock" => Script::FairyLock,
            "haze" => Script::Haze,
            "clearsmog" => Script::ClearSmog,
            "powerswap" | "guardswap" => Script::StageSwap,
            "speedswap" => Script::SpeedSwap,
            "powersplit" | "guardsplit" => Script::StatSplit,
            "powertrick" => Script::PowerTrick,
            "topsyturvy" => Script::TopsyTurvy,
            "acupressure" => Script::Acupressure,
            "fellstinger" => Script::FellStinger,
            "orderup" => Script::OrderUp,
            "psychup" => Script::PsychUp,
            "focusenergy" | "dragoncheer" => Script::CritBoost,
            "charge" => Script::Charge,
            "stockpile" => Script::Stockpile,
            "spitup" => Script::SpitUp,
            "swallow" => Script::Swallow,
            "minimize" => Script::Minimize,
            "lockon" => Script::LockOn,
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
            | "fly" | "dive" | "bounce" | "phantomforce" => Script::TwoTurn,
            "focuspunch" => Script::FocusPunch,
            "beakblast" => Script::BeakBlast,
            "futuresight" => Script::FutureSight,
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
            "magneticflux" => Script::MagneticFlux,
            "aurawheel" => Script::AuraWheel,
            "copycat" => Script::Copycat,
            "transform" => Script::Transform,
            _ => Script::None,
        }
    }

    /// Data fields the script implements itself (its condition, its volatile).
    pub fn owns_field(self, key: &str) -> bool {
        match self {
            Script::None => false,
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
            | Script::CrushGrip
            | Script::Conversion
            | Script::Conversion2
            | Script::Doodle
            | Script::GyroBall
            | Script::ElectroBall
            | Script::LowKick
            | Script::HeavySlam
            | Script::Acrobatics
            | Script::Payback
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
            | Script::FreezeDry
            | Script::FlyingPress => false,
            Script::LoseType => ["self", "nested_handlers"].contains(&key),
            Script::RandomStatus | Script::EerieSpell => key == "nested_handlers",
            Script::ShellSideArm | Script::Spite => key == "handlers",
            Script::SnipeShot => key == "tracksTarget",
            Script::DragonDarts => key == "smartTarget",
            Script::WaterShuriken => false,
            Script::BeatUp => key == "handlers",
            Script::Crash => ["handlers", "hasCrashDamage"].contains(&key),
            Script::SteelBeam => ["handlers", "mindBlownRecoil"].contains(&key),
            Script::GlaiveRush => ["self", "condition", "condition_handlers"].contains(&key),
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
            | Script::OrderUp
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
            Script::RapidSpin | Script::HazardHit | Script::Defog | Script::CourtChange => {
                key == "handlers"
            }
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
            | Script::Steal
            | Script::CorrosiveGas
            | Script::Fling
            | Script::Poltergeist
            | Script::NeedsItem
            | Script::ItemSwap
            | Script::Recycle
            | Script::Teatime => ["handlers", "condition", "condition_handlers"].contains(&key),
            Script::SetType
            | Script::AddType
            | Script::ReflectType
            | Script::AbilityChange
            | Script::LastResort
            | Script::MagneticFlux
            | Script::AuraWheel => key == "handlers",
            Script::Copycat => ["handlers", "callsMove"].contains(&key),
            Script::Transform => key == "handlers",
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
            Script::FairyLock => {
                ["condition", "condition_handlers", "pseudoWeather"].contains(&key)
            }
            Script::LeechSeed
            | Script::Octolock
            | Script::Curse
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
            Script::Redirect | Script::HelpingHand => {
                ["condition", "condition_handlers", "volatileStatus"].contains(&key)
            }
            Script::WideGuard | Script::QuickGuard => {
                ["condition", "condition_handlers", "sideCondition"].contains(&key)
            }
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
}

impl Item {
    /// A Mega Stone's onTakeItem (also run for a Pokémon that would receive it): whether it
    /// stays with a Pokémon whose `baseSpecies` is `base`. Most stones keep to every forme of a
    /// species in their `megaStone` (`baseSpecies.baseSpecies`); Floettite and Meowsticite keep
    /// to the exact formes, before and after Mega Evolution.
    pub fn stays_with(&self, base: &Species) -> bool {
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
    /// Choice Scarf: 1.5x Speed, locks the holder into its move.
    ChoiceScarf,
    /// Choice Band (1.5x Attack) and Choice Specs (1.5x Special Attack): lock like the Scarf.
    ChoiceBand,
    ChoiceSpecs,
    /// Assault Vest: 1.5x Special Defense, and its holder cannot choose status moves.
    AssaultVest,
    /// Flame Orb and Toxic Orb: burn (badly poison) their holder at the end of the turn.
    FlameOrb,
    ToxicOrb,
    /// Weakness Policy: used up by a super-effective hit, for +2 Attack and Special Attack.
    WeaknessPolicy,
    /// Adrenaline Orb: used up when Intimidate lowers its holder's Attack, for +1 Speed.
    AdrenalineOrb,
    /// Mirror Herb: used up to copy the raises a foe made (see `Battle::mirror_herb`).
    MirrorHerb,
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
    /// Normal Gem: used up to give a Normal move 1.3x power (`gem`).
    NormalGem,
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
    /// The damage-reducing berries: eaten to halve a super-effective hit of their type (Chilan
    /// Berry: any Normal hit) as the damage is modified. Eating one does nothing else.
    Resist(Type),
}

impl ItemEffect {
    /// The Choice items, which lock their holder into its first move.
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
            "assaultvest" => ItemEffect::AssaultVest,
            "flameorb" => ItemEffect::FlameOrb,
            "toxicorb" => ItemEffect::ToxicOrb,
            "weaknesspolicy" => ItemEffect::WeaknessPolicy,
            "adrenalineorb" => ItemEffect::AdrenalineOrb,
            "mirrorherb" => ItemEffect::MirrorHerb,
            "choiceband" => ItemEffect::ChoiceBand,
            "choicespecs" => ItemEffect::ChoiceSpecs,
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
            "twistedspoon" => boost("Psychic"),
            "lightball" => ItemEffect::LightBall,
            "leek" => ItemEffect::Leek,
            "scopelens" => ItemEffect::ScopeLens,
            "widelens" => ItemEffect::WideLens,
            "zoomlens" => ItemEffect::ZoomLens,
            "brightpowder" => ItemEffect::BrightPowder,
            "ironball" => ItemEffect::IronBall,
            "metronome" => ItemEffect::Metronome,
            "normalgem" => ItemEffect::NormalGem,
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
            "sitrusberry" => ItemEffect::Berry(Berry::Sitrus),
            "oranberry" => ItemEffect::Berry(Berry::Oran),
            "lumberry" => ItemEffect::Berry(Berry::Lum),
            "aspearberry" => ItemEffect::Berry(Berry::Aspear),
            "cheriberry" => ItemEffect::Berry(Berry::Cheri),
            "chestoberry" => ItemEffect::Berry(Berry::Chesto),
            "pechaberry" => ItemEffect::Berry(Berry::Pecha),
            "rawstberry" => ItemEffect::Berry(Berry::Rawst),
            "persimberry" => ItemEffect::Berry(Berry::Persim),
            "leppaberry" => ItemEffect::Berry(Berry::Leppa),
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

impl Dex {
    /// The regulation's dex, parsed on first use.
    pub fn get() -> &'static Dex {
        static DEX: OnceLock<Dex> = OnceLock::new();
        DEX.get_or_init(|| Dex::parse(DATA).expect("committed data is valid"))
    }

    pub fn parse(json: &str) -> Result<Dex, String> {
        let raw: raw::Data = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let ty = |name: &str| Type::from_name(name).ok_or_else(|| format!("unknown type {name}"));

        let mut chart = [[Matchup::Neutral; Type::COUNT]; Type::COUNT];
        for defending in Type::ALL {
            let row = raw
                .damage_taken
                .get(defending.name())
                .ok_or_else(|| format!("type chart has no row for {}", defending.name()))?;
            for attacking in Type::ALL {
                chart[defending as usize][attacking as usize] = match row.get(attacking.name()) {
                    Some(0) => Matchup::Neutral,
                    Some(1) => Matchup::Weak,
                    Some(2) => Matchup::Resists,
                    Some(3) => Matchup::Immune,
                    other => return Err(format!("bad type chart entry {other:?}")),
                };
            }
        }

        let species = raw
            .species
            .into_iter()
            .map(|s| {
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
                    gender: Gender::from_letter(&s.gender),
                    abilities: s.abilities,
                    weight_hg: (s.weightkg * 10.0).round() as u32,
                    legal: s.legal,
                    is_mega: s.is_mega.unwrap_or(false),
                    base_species: s.base_species,
                    required_item: s.required_item,
                    battle_only: s.battle_only,
                    id: s.id,
                    name: s.name,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;

        let mut moves = raw
            .moves
            .into_iter()
            .map(convert_move)
            .collect::<Result<Vec<_>, String>>()?;
        for (i, m) in moves.iter_mut().enumerate() {
            m.move_id = Some(MoveId::new(i as u16));
        }
        let struggle = convert_move(raw.struggle)?;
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
                Item {
                    name: i.name,
                    scripted: i.scripted,
                    handlers: i.handlers,
                    effect: if i.mega_stone.as_ref().is_some_and(|m| !m.is_empty()) {
                        ItemEffect::MegaStone
                    } else {
                        ItemEffect::for_item(&i.id)
                    },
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
        Ok(Dex {
            species_ids: index(&species, |s| &s.id, SpeciesId::new),
            move_ids: index(&moves, |m| &m.id, MoveId::new),
            ability_ids: index(&abilities, |a| &a.id, AbilityId::new),
            item_ids: index(&items, |i| &i.id, ItemId::new),
            nature_ids: index(&natures, |n| &n.id, NatureId::new),
            meta: raw.meta,
            species,
            moves,
            struggle,
            recharge,
            self_curse,
            abilities,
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
            ),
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
}

fn convert_move(m: raw::Move) -> Result<MoveData, String> {
    let ty = |name: &str| Type::from_name(name).ok_or_else(|| format!("unknown type {name}"));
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
        pub abilities: Vec<Ability>,
        pub items: Vec<Item>,
        pub natures: Vec<Nature>,
        pub damage_taken: BTreeMap<String, BTreeMap<String, u8>>,
        pub effect_immunities: BTreeMap<String, Vec<String>>,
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
        #[serde(default)]
        pub gender: String,
        pub abilities: BTreeMap<String, String>,
        pub weightkg: f64,
        pub legal: bool,
        pub is_mega: Option<bool>,
        pub base_species: String,
        pub required_item: Option<String>,
        pub battle_only: Option<String>,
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
        let dex = Dex::get();
        assert_eq!(dex.meta.format_id, crate::FORMAT);
        assert_eq!(dex.meta.game_type, "doubles");
        assert_eq!(dex.species.iter().filter(|s| s.legal).count(), 319);
        assert_eq!(dex.moves.len(), 520);
        assert_eq!(dex.abilities.len(), 227);
        assert_eq!(dex.items.len(), 178);
        assert_eq!(dex.natures.len(), 25);
    }

    #[test]
    fn looks_up_by_name_or_id() {
        let dex = Dex::get();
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
        assert_eq!(mega.battle_only.as_deref(), Some("Charizard"));
        // Not always the base species: Floette-Mega starts the battle as Floette-Eternal.
        let floette = dex.species(dex.species_id("Floette-Mega").unwrap());
        assert_eq!(floette.battle_only.as_deref(), Some("Floette-Eternal"));
        assert_eq!(garchomp.battle_only, None);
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
        let dex = Dex::get();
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
        let dex = Dex::get();
        assert_eq!(dex.struggle.id, "struggle");
        assert_eq!(
            (
                dex.struggle.base_power,
                dex.struggle.accuracy,
                dex.struggle.target
            ),
            (50, None, MoveTarget::RandomNormal)
        );
        assert_eq!(dex.move_id("Struggle"), None);
    }

    #[test]
    fn parses_move_effects() {
        let dex = Dex::get();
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
        let chart = &Dex::get().type_chart;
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
        let chart = &Dex::get().type_chart;
        assert!(chart.immune_to_effect("powder", &[Type::Bug, Type::Grass]));
        assert!(!chart.immune_to_effect("powder", &[Type::Bug]));
        assert!(chart.immune_to_effect("par", &[Type::Electric]));
        assert!(chart.immune_to_effect("brn", &[Type::Fire]));
        assert!(chart.immune_to_effect("frz", &[Type::Ice]));
        assert!(chart.immune_to_effect("psn", &[Type::Steel, Type::Flying]));
        assert!(chart.immune_to_effect("psn", &[Type::Poison]));
        // Ghost's trapping immunity left the chart at Showdown fa76963dc (runTrappingImmunity).
        assert!(!chart.immune_to_effect("trapped", &[Type::Ghost]));
        assert!(chart.immune_to_effect("prankster", &[Type::Dark, Type::Fairy]));
        assert!(!chart.immune_to_effect("prankster", &[Type::Fairy]));
    }

    #[test]
    fn natures_raise_and_lower_stats() {
        let dex = Dex::get();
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

//! Which moves, abilities and items the engine implements so far.
//!
//! Battles using anything unsupported are refused at setup, never simulated approximately. A move
//! is supported when it has no custom code and every data field it uses is one the engine
//! implements, in a shape the engine handles.

use serde_json::Value;

use crate::dex::{
    BOOST_NAMES, Category, Item, ItemEffect, MoveData, MoveTarget, Script, Terrain, Weather,
};

/// Data fields that carry no behaviour on their own.
const INERT_KEYS: [&str; 2] = ["baseMoveType", "hasSheerForceBoost"];

/// Move flags that change how a move behaves even without custom code: Gigaton Hammer cannot be
/// used twice in a row, charge moves take two turns, future moves land later. (The `recharge`
/// flag only labels moves; their `self.volatileStatus` does the work.)
const BEHAVIOUR_FLAGS: [&str; 3] = ["cantusetwice", "charge", "futuremove"];

/// Target kinds the turn loop resolves. Side, team, field and scripted targets only come with
/// scripts.
const SUPPORTED_TARGETS: [MoveTarget; 15] = [
    MoveTarget::AllySide,
    MoveTarget::FoeSide,
    MoveTarget::All,
    MoveTarget::Normal,
    MoveTarget::Any,
    MoveTarget::AdjacentFoe,
    MoveTarget::AdjacentAlly,
    MoveTarget::AdjacentAllyOrSelf,
    MoveTarget::AllAdjacent,
    MoveTarget::AllAdjacentFoes,
    MoveTarget::SelfTarget,
    MoveTarget::Allies,
    MoveTarget::RandomNormal,
    MoveTarget::Scripted,
    MoveTarget::AllyTeam,
];

fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Number(_) => false,
    }
}

fn is_boosts(value: &Value) -> bool {
    value.as_object().is_some_and(|o| {
        !o.is_empty()
            && o.iter()
                .all(|(k, v)| BOOST_NAMES.contains(&k.as_str()) && v.is_i64())
    })
}

fn is_fraction(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|a| a.len() == 2 && a.iter().all(|x| x.as_u64().is_some_and(|n| n > 0)))
}

/// A field name and the check its value must pass.
type FieldCheck<'a> = (&'a str, fn(&Value) -> bool);

/// An object whose keys are all in `allowed`, each passing its check.
fn has_only(value: &Value, allowed: &[FieldCheck]) -> bool {
    value.as_object().is_some_and(|o| {
        o.iter()
            .all(|(k, v)| allowed.iter().any(|(name, check)| name == k && check(v)))
    })
}

fn is_chance(value: &Value) -> bool {
    value.as_u64().is_some_and(|c| c <= 100)
}

fn is_self_effect(value: &Value) -> bool {
    has_only(
        value,
        &[
            ("boosts", is_boosts),
            ("chance", is_chance),
            ("volatileStatus", |v| {
                // (Gen 1's binding moves lock their user: partialtrappinglock; Rage: rage.)
                v == "mustrecharge"
                    || v == "lockedmove"
                    || v == "uproar"
                    || v == "partialtrappinglock"
                    || v == "rage"
            }),
        ],
    )
}

/// Non-volatile statuses the engine implements.
fn is_status(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| ["brn", "par", "slp", "frz", "psn", "tox"].contains(&s))
}

/// Volatile conditions the engine implements.
fn is_volatile(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        [
            // (Gen 1's Reflect, Light Screen and Mist are volatiles: data/mods/gen1/moves.ts.)
            "reflect",
            "lightscreen",
            "mist",
            "flinch",
            "confusion",
            "healblock",
            "leechseed",
            "saltcure",
            "syrupbomb",
            "aquaring",
            "ingrain",
            "yawn",
            "destinybond",
            "partiallytrapped",
            "octolock",
        ]
        .contains(&s)
    })
}

fn is_secondary(value: &Value) -> bool {
    has_only(
        value,
        &[
            ("chance", is_chance),
            ("boosts", is_boosts),
            ("status", is_status),
            ("volatileStatus", is_volatile),
            ("self", |v| has_only(v, &[("boosts", is_boosts)])),
        ],
    )
}

/// Why the engine cannot simulate a move yet, or `None` if it can.
pub fn unsupported_reason(m: &MoveData) -> Option<String> {
    // Struggle is built in (typeless, its recoil), held in a slot too.
    if m.id == "struggle" {
        return None;
    }
    if m.scripted && m.script == Script::None {
        return Some("needs custom code".into());
    }
    // Max Moves and G-Max moves come with Dynamax, one script at a time.
    if m.is_max && !matches!(m.script, Script::MaxMove | Script::GMax | Script::Protect) {
        return Some("this Max Move is not implemented yet".into());
    }
    // Two-turn moves (and Sky Drop) implement their `charge` flag.
    let implemented = |f: &&str| {
        *f == "charge" && matches!(m.script, Script::TwoTurn | Script::SkyDrop)
            || *f == "futuremove" && m.script == Script::FutureSight
            || *f == "cantusetwice"
    };
    if let Some(flag) = BEHAVIOUR_FLAGS
        .iter()
        .find(|f| m.flags.has(f) && !implemented(f))
    {
        return Some(format!("flag {flag} is not implemented"));
    }
    if !SUPPORTED_TARGETS.contains(&m.target) {
        return Some(format!("target {:?} is not implemented", m.target));
    }
    for (key, value) in &m.extra {
        let ok = INERT_KEYS.contains(&key.as_str())
            || m.script.owns_field(key)
            || is_falsy(value)
            || match key.as_str() {
                "boosts" => is_boosts(value),
                "self" => is_self_effect(value),
                "secondaries" => value
                    .as_array()
                    .is_some_and(|list| list.iter().all(is_secondary)),
                // `secondary` repeats `secondaries[0]`; the engine reads `secondaries`.
                "secondary" => is_secondary(value),
                "selfBoost" => has_only(value, &[("boosts", is_boosts)]),
                "recoil" | "drain" | "heal" => is_fraction(value),
                "ignoreImmunity" => value == &Value::Bool(true),
                "status" => is_status(value),
                "volatileStatus" => is_volatile(value),
                "thawsTarget" | "selfSwitch" | "forceSwitch" | "breaksProtect" => {
                    value == &Value::Bool(true)
                }
                // (Gen 2's Triple Kick hits 1 to 3 times.)
                "multihit" => {
                    value.as_u64().is_some_and(|n| (2..=10).contains(&n))
                        || value == &serde_json::json!([2, 5])
                        || value == &serde_json::json!([1, 3]) && m.script == Script::TripleAxel
                }
                // Gen 2's Flail and Reversal (gen2_formula).
                "noDamageVariance" => value == &Value::Bool(true) && m.script == Script::Reversal,
                "multiaccuracy" => value == &Value::Bool(true),
                "willCrit" | "ignoreDefensive" | "ignoreEvasion" | "ignoreAbility"
                | "chloroblastRecoil" => value == &Value::Bool(true),
                "overrideOffensivePokemon" => value == "target",
                "overrideOffensiveStat" | "overrideDefensiveStat" => value
                    .as_str()
                    .is_some_and(|s| ["atk", "def", "spa", "spd"].contains(&s)),
                "damage" => value == "level" || value.as_u64().is_some(),
                "ohko" => {
                    value == &Value::Bool(true)
                        || value
                            .as_str()
                            .is_some_and(|t| crate::types::Type::from_name(t).is_some())
                }
                "selfdestruct" => value == "always" || value == "ifHit",
                "terrain" => value
                    .as_str()
                    .is_some_and(|t| Terrain::from_showdown(t).is_some()),
                "weather" => value
                    .as_str()
                    .is_some_and(|w| Weather::from_showdown(w).is_some()),
                _ => false,
            };
        if !ok {
            return Some(format!("field {key} = {value} is not implemented"));
        }
    }
    None
}

pub fn is_supported(m: &MoveData) -> bool {
    unsupported_reason(m).is_none()
}

/// What a mod's gen leaves out of a move [`unsupported_reason`] accepts.
fn gen_reason(dex: &crate::dex::Dex, m: &MoveData) -> Option<String> {
    // Max Moves held as moves play the same in gen 9 (Past or Gmax there, a Custom Game's) as in
    // gen 8: the sim reads `isMax` alike in every gen. Older dexes have none.
    if m.is_max && dex.meta.generation < 8 {
        return Some("Max Moves are gens 8 and 9's".into());
    }
    // Gen 4's Sky Drop (a hacked move there) is not implemented yet.
    if m.script == Script::SkyDrop && dex.meta.generation <= 4 {
        return Some("gen 4's Sky Drop is not implemented yet".into());
    }
    None
}

/// [`unsupported_reason`] in a mod's dex: Metronome also needs every move it can call (gen 9's
/// pool is all supported; gen 8's has moves gen 9 dropped).
pub fn unsupported_reason_in(dex: &crate::dex::Dex, m: &MoveData) -> Option<String> {
    if let Some(reason) = gen_reason(dex, m) {
        return Some(reason);
    }
    unsupported_reason(m).or_else(|| {
        // (The calls must be supported in this gen too.)
        let callable = |&id: &crate::dex::MoveId| {
            let called = dex.move_data(id);
            is_supported(called) && gen_reason(dex, called).is_none()
        };
        (m.script == Script::Metronome && !dex.metronome.iter().all(callable))
            .then(|| "it calls moves not implemented yet".into())
    })
}

pub fn is_supported_in(dex: &crate::dex::Dex, m: &MoveData) -> bool {
    unsupported_reason_in(dex, m).is_none()
}

/// [`is_supported_in`] for one of the dex's own moves by id, worked out once for the whole dex
/// (a battle's setup checks every move it is given; the check walks the move's data, and
/// Metronome's every callable move).
pub fn is_supported_id_in(dex: &crate::dex::Dex, id: crate::dex::MoveId) -> bool {
    dex.supported_moves
        .get_or_init(|| dex.moves.iter().map(|m| is_supported_in(dex, m)).collect())[id.index()]
}

/// [`is_supported_ability`] in a mod's dex (every mod supports the same ones so far; gen 8's
/// Snow Warning sets hail).
pub fn is_supported_ability_in(_dex: &crate::dex::Dex, ability: crate::battle::Ability) -> bool {
    is_supported_ability(ability)
}

/// Whether a Pokémon may have an ability: the engine implements everything it does.
pub fn is_supported_ability(ability: crate::battle::Ability) -> bool {
    use crate::battle::Ability::*;
    matches!(
        ability,
        NoAbility
            | Simple
            | Insomnia
            | Intimidate
            | Drizzle
            | Drought
            | SandStream
            | SnowWarning
            | ElectricSurge
            | GrassySurge
            | PsychicSurge
            | Pressure
            | Unnerve
            | Frisk
            | Forewarn
            | Anticipation
            | Illusion
            | ScreenCleaner
            | Hospitality
            | SupersweetSyrup
            | CloudNine
            | Trace
            | Imposter
            | MoldBreaker
            | Adaptability
            | Technician
            | ToughClaws
            | IronFist
            | StrongJaw
            | MegaLauncher
            | Sharpness
            | Reckless
            | HugePower
            | PurePower
            | Guts
            | Hustle
            | SandForce
            | SolarPower
            | Blaze
            | Overgrow
            | Torrent
            | Swarm
            | Analytic
            | SteelySpirit
            | Rivalry
            | Stakeout
            | Sniper
            | SuperLuck
            | SupremeOverlord
            | FairyAura
            | RockHead
            | FireMane
            | Aerilate
            | Pixilate
            | Refrigerate
            | Dragonize
            | LiquidVoice
            | CompoundEyes
            | NoGuard
            | Scrappy
            | Infiltrator
            | LongReach
            | SkillLink
            | ToxicDebris
            | ParentalBond
            | SheerForce
            | UnseenFist
            | PiercingDrill
            | Eelevate
            | Multiscale
            | Filter
            | SolidRock
            | FurCoat
            | Fluffy
            | AuraGuard
            | EmergencyExit
            | Regenerator
            | NaturalCure
            | ShedSkin
            | Hydration
            | RainDish
            | IceBody
            | PoisonHeal
            | Healer
            | CuriousMedicine
            | LiquidOoze
            | EarlyBird
            | Klutz
            | Harvest
            | CheekPouch
            | CudChew
            | Gluttony
            | IntrepidSword
            | DauntlessShield
            | EmbodyAspectTeal
            | EmbodyAspectWellspring
            | EmbodyAspectHearthflame
            | EmbodyAspectCornerstone
            | TeraShift
            | TeraShell
            | TeraformZero
            | Multitype
            | RksSystem
            | ZenMode
            | Schooling
            | ShieldsDown
            | PowerConstruct
            | IceFace
            | GulpMissile
            | Ripen
            | Pickup
            | Symbiosis
            | Receiver
            | Forecast
            | Mimicry
            | Protean
            | Libero
            | StanceChange
            | BattleBond
            | ZeroToHero
            | HungerSwitch
            | Plus
            | Minus
            | Mummy
            | WanderingSpirit
            | Pickpocket
            | Magician
            | Synchronize
            | Corrosion
            | Merciless
            | Stench
            | ShadowTag
            | RunAway
            | Static
            | FlameBody
            | PoisonPoint
            | EffectSpore
            | RoughSkin
            | Gooey
            | CuteCharm
            | CursedBody
            | Aftermath
            | InnardsOut
            | SeedSower
            | SandSpit
            | SpicySpray
            | PoisonTouch
            | Competitive
            | Defiant
            | Contrary
            | Moxie
            | Justified
            | Rattled
            | WeakArmor
            | Stamina
            | AngerPoint
            | Berserk
            | Steadfast
            | Electromorphosis
            | Opportunist
            | Moody
            | MegaSol
            | ThickFat
            | Heatproof
            | PunkRock
            | FriendGuard
            | PurifyingSalt
            | WaterBubble
            | DrySkin
            | MarvelScale
            | GrassPelt
            | Unaware
            | BattleArmor
            | ShellArmor
            | HeavyMetal
            | LightMetal
            | Sturdy
            | Disguise
            | ThermalExchange
            | Stalwart
            | Chlorophyll
            | SwiftSwim
            | SandRush
            | SlushRush
            | SurgeSurfer
            | QuickFeet
            | Unburden
            | SpeedBoost
            | Prankster
            | GaleWings
            | QuickDraw
            | Stall
            | Levitate
            | VoltAbsorb
            | WaterAbsorb
            | FlashFire
            | MotorDrive
            | SapSipper
            | EarthEater
            | Bulletproof
            | Soundproof
            | Overcoat
            | GoodAsGold
            | QueenlyMajesty
            | Dazzling
            | ArmorTail
            | Telepathy
            | Damp
            | Oblivious
            | OwnTempo
            | InnerFocus
            | Limber
            | VitalSpirit
            | Immunity
            | LeafGuard
            | FlowerVeil
            | SweetVeil
            | AromaVeil
            | MagmaArmor
            | ShieldDust
            | ClearBody
            | WhiteSmoke
            | BeadsOfRuin
            | SwordOfRuin
            | TabletsOfRuin
            | VesselOfRuin
            | Battery
            | PowerSpot
            | Steelworker
            | Transistor
            | DragonsMaw
            | RockyPayload
            | Galvanize
            | Normalize
            | TintedLens
            | Neuroforce
            | PrismArmor
            | ShadowShield
            | FullMetalBody
            | IceScales
            | GorillaTactics
            | OrichalcumPulse
            | HadronEngine
            | Teravolt
            | Turboblaze
            | AuraBreak
            | DarkAura
            | MindsEye
            | Triage
            | VictoryStar
            | SereneGrace
            | ToxicBoost
            | FlareBoost
            | Defeatist
            | WonderSkin
            | PropellerTail
            | AirLock
            | MistySurge
            | PrimordialSea
            | DesolateLand
            | DeltaStream
            | StormDrain
            | Protosynthesis
            | QuarkDrive
            | FlowerGift
            | Download
            | SpecialOrder
            | BallFetch
            | HoneyGather
            | WaterVeil
            | PastelVeil
            | Truant
            | SlowStart
            | Comatose
            | BadDreams
            | ArenaTrap
            | MagnetPull
            | Costar
            | PowerOfAlchemy
            | NeutralizingGas
            | Dancer
            | Commander
            | HyperCutter
            | BigPecks
            | KeenEye
            | Illuminate
            | MirrorArmor
            | GuardDog
            | SuctionCups
            | StickyHold
            | SnowCloak
            | SandVeil
            | TangledFeet
            | MagicGuard
            | LightningRod
            | MagicBounce
            | IronBarbs
            | TanglingHair
            | CottonDown
            | PerishBody
            | LingeringAroma
            | ToxicChain
            | PoisonPuppeteer
            | ColorChange
            | AngerShell
            | WimpOut
            | WaterCompaction
            | SteamEngine
            | WindPower
            | WindRider
            | WellBakedBody
            | WonderGuard
            | BeastBoost
            | SoulHeart
            | ChillingNeigh
            | GrimNeigh
            | AsOneGlastrier
            | AsOneSpectrier
            | MyceliumMight
    )
}

/// Whether teams may hold an item (`item` from `dex`): the engine implements everything it does.
pub fn is_supported_item(dex: &crate::dex::Dex, item: &Item) -> bool {
    match item.effect {
        ItemEffect::Other => false,
        // A Mega Stone also needs its Mega formes' abilities.
        ItemEffect::MegaStone => item.mega_stone.values().all(|mega| {
            dex.species_id(mega).is_some_and(|id| {
                dex.species(id).abilities.values().all(|a| {
                    crate::dex::with_id(a, crate::battle::Ability::from_id)
                        .is_some_and(|a| is_supported_ability_in(dex, a))
                })
            })
        }),
        _ => true,
    }
}

/// A damaging move with no effect beyond its damage. Used by tests that check damage alone.
pub fn is_plain_damaging(m: &MoveData) -> bool {
    is_supported(m)
        && m.script == Script::None
        && m.category != Category::Status
        && !BEHAVIOUR_FLAGS.iter().any(|f| m.flags.has(f))
        && m.extra
            .iter()
            .all(|(key, value)| INERT_KEYS.contains(&key.as_str()) || is_falsy(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dex::Dex;

    fn ids(filter: fn(&MoveData) -> bool) -> Vec<&'static str> {
        Dex::champions()
            .moves
            .iter()
            .filter(|m| filter(m))
            .map(|m| m.id.as_str())
            .collect()
    }

    #[test]
    fn plain_damaging_moves_are_the_expected_set() {
        let plain = ids(is_plain_damaging);
        assert_eq!(plain.len(), 46, "{plain:?}");
        for id in [
            "dragonclaw",
            "earthquake",
            "hypervoice",
            "quickattack",
            "aircutter",
            "hydropump",
        ] {
            assert!(plain.contains(&id), "{id} should be plain");
        }
        for id in [
            "gigatonhammer",
            "protect",
            "flareblitz",
            "knockoff",
            "fakeout",
            "rockslide",
            "drainpunch",
        ] {
            assert!(!plain.contains(&id), "{id} should not be plain");
        }
    }

    #[test]
    fn supported_moves_cover_stat_changes_recoil_drain_and_healing() {
        let supported = ids(is_supported);
        for id in [
            "swordsdance",
            "calmmind",
            "charm",
            "closecombat",
            "dracometeor",
            "crunch",
            "icywind",
            "flamecharge",
            "clangingscales",
            "bravebird",
            "gigadrain",
            "makeitrain",
            "thunderwave",
            "willowisp",
            "flamethrower",
            "scald",
            "rockslide",
            "firefang",
            "confuseray",
            "swagger",
            "teeterdance",
            "dynamicpunch",
            "uturn",
            "dragontail",
            "roar",
            "protect",
            "detect",
            "fakeout",
            "helpinghand",
            "endure",
            "suckerpunch",
            "spikyshield",
            "kingsshield",
            "banefulbunker",
            "feint",
            "reflect",
            "lightscreen",
            "auroraveil",
            "safeguard",
            "brickbreak",
            "psychicfangs",
            "ragingbull",
            "electricterrain",
            "grassyterrain",
            "mistyterrain",
            "psychicterrain",
            "grassyglide",
            "expandingforce",
            "risingvoltage",
            "terrainpulse",
            "mistyexplosion",
            "steelroller",
            "icespinner",
            "upperhand",
            "taunt",
            "encore",
            "disable",
            "torment",
            "imprison",
            "throatchop",
            "weatherball",
            "thunder",
            "hurricane",
            "blizzard",
            "moonlight",
            "synthesis",
            "morningsun",
            "growth",
            "allyswitch",
            "afteryou",
            "quash",
            "instruct",
            "pollenpuff",
            "healpulse",
            "milkdrink",
            "facade",
            "hex",
            "venoshock",
            "barbbarrage",
            "infernalparade",
            "storedpower",
            "powertrip",
            "reversal",
            "flail",
            "eruption",
            "waterspout",
            "hardpress",
            "gyroball",
            "electroball",
            "lowkick",
            "grassknot",
            "heavyslam",
            "heatcrash",
            "acrobatics",
            "burningjealousy",
            "alluringvoice",
            "payback",
            "assurance",
            "avalanche",
            "lashout",
            "temperflare",
            "stompingtantrum",
            "ragefist",
            "lastrespects",
            "round",
            "ficklebeam",
            "superfang",
            "endeavor",
            "finalgambit",
            "counter",
            "mirrorcoat",
            "metalburst",
            "comeuppance",
            "freezedry",
            "flyingpress",
            "doubleshock",
            "burnup",
            "triattack",
            "direclaw",
            "shellsidearm",
            "sparklingaria",
            "eeriespell",
            "spite",
            "snipeshot",
            "dragondarts",
            "watershuriken",
            "beatup",
            "highjumpkick",
            "axekick",
            "supercellslam",
            "steelbeam",
            "glaiverush",
            "bellydrum",
            "clangoroussoul",
            "noretreat",
            "roost",
            "rest",
            "painsplit",
            "strengthsap",
            "healbell",
            "wish",
            "healingwish",
            "revivalblessing",
            "psychicnoise",
            "raindance",
            "sunnyday",
            "sandstorm",
            "snowscape",
            "wideguard",
            "quickguard",
            "leechseed",
            "saltcure",
            "syrupbomb",
            "aquaring",
            "ingrain",
            "curse",
            "yawn",
            "perishsong",
            "destinybond",
            "meanlook",
            "block",
            "spiritshackle",
            "jawlock",
            "octolock",
            "fairylock",
            "whirlpool",
            "firespin",
            "sandtomb",
            "wrap",
            "infestation",
            "bind",
            "snaptrap",
            "haze",
            "clearsmog",
            "powerswap",
            "guardswap",
            "speedswap",
            "powersplit",
            "guardsplit",
            "powertrick",
            "topsyturvy",
            "acupressure",
            "fellstinger",
            "psychup",
            "focusenergy",
            "dragoncheer",
            "charge",
            "stockpile",
            "spitup",
            "swallow",
            "minimize",
            "lockon",
            "magnetrise",
            "electrify",
            "attract",
            "tidyup",
            "batonpass",
            "partingshot",
            "chillyreception",
            "substitute",
            "shedtail",
            "solarbeam",
            "solarblade",
            "electroshot",
            "meteorbeam",
            "skyattack",
            "dig",
            "fly",
            "dive",
            "bounce",
            "phantomforce",
            "focuspunch",
            "beakblast",
            "futuresight",
            "outrage",
            "thrash",
            "petaldance",
            "ragingfury",
            "uproar",
            "gigatonhammer",
            "stealthrock",
            "spikes",
            "toxicspikes",
            "stickyweb",
            "rapidspin",
            "mortalspin",
            "ceaselessedge",
            "stoneaxe",
            "defog",
            "courtchange",
            "sleeptalk",
            "snore",
            "gravity",
            "wonderroom",
            "magicroom",
            "smackdown",
            "gravapple",
            "knockoff",
            "thief",
            "covet",
            "fling",
            "trick",
            "switcheroo",
            "recycle",
            "poltergeist",
            "bugbite",
            "pluck",
            "belch",
            "stuffcheeks",
            "teatime",
            "corrosivegas",
            "soak",
            "magicpowder",
            "forestscurse",
            "trickortreat",
            "reflecttype",
            "skillswap",
            "roleplay",
            "entrainment",
            "simplebeam",
            "worryseed",
            "gastroacid",
            "lastresort",
            "magneticflux",
            "aurawheel",
            "copycat",
            "transform",
        ] {
            assert!(supported.contains(&id), "{id} should be supported");
        }
    }

    #[test]
    fn supported_items_are_the_implemented_ones() {
        let dex = Dex::champions();
        let supported: Vec<&str> = dex
            .items
            .iter()
            .filter(|i| is_supported_item(dex, i))
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(
            supported,
            [
                "abomasite",
                "absolite",
                "absolitez",
                "adrenalineorb",
                "aerodactylite",
                "aggronite",
                "airballoon",
                "alakazite",
                "altarianite",
                "ampharosite",
                "aspearberry",
                "assaultvest",
                "audinite",
                "babiriberry",
                "banettite",
                "barbaracite",
                "baxcalibrite",
                "beedrillite",
                "bigroot",
                "bindingband",
                "blackbelt",
                "blackglasses",
                "blastoisinite",
                "blazikenite",
                "brightpowder",
                "cameruptite",
                "chandelurite",
                "charcoal",
                "charizarditex",
                "charizarditey",
                "chartiberry",
                "cheriberry",
                "chesnaughtite",
                "chestoberry",
                "chilanberry",
                "chimechite",
                "choiceband",
                "choicescarf",
                "choicespecs",
                "chopleberry",
                "clefablite",
                "cobaberry",
                "colburberry",
                "crabominite",
                "damprock",
                "delphoxite",
                "dragalgite",
                "dragonfang",
                "dragoninite",
                "drampanite",
                "eelektrossite",
                "ejectbutton",
                "electricseed",
                "emboarite",
                "excadrite",
                "expertbelt",
                "fairyfeather",
                "falinksite",
                "feraligite",
                "flameorb",
                "floettite",
                "focusband",
                "focussash",
                "froslassite",
                "galladite",
                "garchompite",
                "garchompitez",
                "gardevoirite",
                "gengarite",
                "glalitite",
                "glimmoranite",
                "golisopite",
                "golurkite",
                "grassyseed",
                "greninjite",
                "gyaradosite",
                "habanberry",
                "hardstone",
                "hawluchanite",
                "heatrock",
                "heracronite",
                "houndoominite",
                "icyrock",
                "ironball",
                "kangaskhanite",
                "kasibberry",
                "kebiaberry",
                "kingsrock",
                "leek",
                "leftovers",
                "leppaberry",
                "lifeorb",
                "lightball",
                "lightclay",
                "lopunnite",
                "lucarionite",
                "lucarionitez",
                "lumberry",
                "magnet",
                "malamarite",
                "manectite",
                "mawilite",
                "medichamite",
                "meganiumite",
                "mentalherb",
                "meowsticite",
                "metagrossite",
                "metalcoat",
                "metronome",
                "miracleseed",
                "mirrorherb",
                "mistyseed",
                "muscleband",
                "mysticwater",
                "nevermeltice",
                "normalgem",
                "occaberry",
                "oranberry",
                "passhoberry",
                "payapaberry",
                "pechaberry",
                "persimberry",
                "pidgeotite",
                "pinsirite",
                "poisonbarb",
                "psychicseed",
                "pyroarite",
                "quickclaw",
                "raichunitex",
                "raichunitey",
                "rawstberry",
                "redcard",
                "rindoberry",
                "rockyhelmet",
                "roseliberry",
                "sablenite",
                "salamencite",
                "sceptilite",
                "scizorite",
                "scolipite",
                "scopelens",
                "scovillainite",
                "scraftinite",
                "sharpbeak",
                "sharpedonite",
                "shedshell",
                "shellbell",
                "shucaberry",
                "silkscarf",
                "silverpowder",
                "sitrusberry",
                "skarmorite",
                "slowbronite",
                "smoothrock",
                "softsand",
                "spelltag",
                "staraptite",
                "starminite",
                "steelixite",
                "swampertite",
                "tangaberry",
                "terrainextender",
                "toxicorb",
                "twistedspoon",
                "tyranitarite",
                "venusaurite",
                "victreebelite",
                "wacanberry",
                "weaknesspolicy",
                "whiteherb",
                "widelens",
                "wiseglasses",
                "yacheberry",
                "zoomlens",
            ]
        );
    }

    #[test]
    fn gen9_scripted_moves_are_supported() {
        let dex = Dex::for_mod("gen9").expect("gen 9 data");
        let supported = |id: &str| {
            let m = dex.move_data(dex.move_id(id).expect("in the gen 9 dex"));
            unsupported_reason(m)
        };
        for id in [
            "sunsteelstrike",
            "moongeistbeam",
            "photongeyser",
            "chloroblast",
            "brine",
            "collisioncourse",
            "electrodrift",
            "crushgrip",
            "dragonenergy",
            "echoedvoice",
            "furycutter",
            "fusionbolt",
            "fusionflare",
            "psyblade",
            "retaliate",
            "triplekick",
            "rollout",
            "defensecurl",
            "judgment",
            "revelationdance",
            "bleakwindstorm",
            "wildboltstorm",
            "sandsearstorm",
            "present",
            "ruination",
            "falseswipe",
            "dreameater",
            "freezeshock",
            "iceburn",
            "shadowforce",
            "incinerate",
            "doomdesire",
            "thunderclap",
            "relicsong",
            "hyperspacefury",
            "darkvoid",
        ] {
            assert_eq!(supported(id), None, "{id}");
        }
        // Commander's move (Order Up).
        assert_eq!(supported("orderup"), None);
    }

    #[test]
    fn gen9_remaining_moves_are_supported() {
        let dex = Dex::for_mod("gen9").expect("gen 9 data");
        for id in [
            "splash",
            "celebrate",
            "happyhour",
            "teleport",
            "shoreup",
            "lunarblessing",
            "junglehealing",
            "floralhealing",
            "takeheart",
            "filletaway",
            "heartswap",
            "holdback",
            "burningbulwark",
            "silktrap",
            "mist",
            "tarshot",
            "lunardance",
            "curse",
            "ivycudgel",
            "conversion",
            "conversion2",
            "sketch",
            "mimic",
            "doodle",
            "metronome",
        ] {
            let m = dex.move_data(dex.move_id(id).expect("in the gen 9 dex"));
            assert_eq!(unsupported_reason(m), None, "{id}");
        }
    }

    #[test]
    fn metronome_can_call_every_move_in_its_gen_9_pool() {
        let dex = Dex::for_mod("gen9").expect("gen 9 data");
        assert_eq!(dex.metronome.len(), 581);
        let unsupported: Vec<&str> = dex
            .metronome
            .iter()
            .map(|&id| dex.move_data(id))
            .filter(|m| !is_supported(m))
            .map(|m| m.id.as_str())
            .collect();
        assert!(unsupported.is_empty(), "{unsupported:?}");
    }

    #[test]
    fn reasons_name_the_missing_feature() {
        // Every move in the pool is supported; a scripted move without its script is not.
        let dex = Dex::champions();
        let mut transform = dex.move_data(dex.move_id("Transform").unwrap()).clone();
        transform.script = Script::None;
        assert!(
            unsupported_reason(&transform)
                .unwrap()
                .contains("custom code")
        );
    }
}

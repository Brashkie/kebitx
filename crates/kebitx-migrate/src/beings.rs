//! Entities, from Bedrock to Java: villagers, animals, monsters, items on the ground.
//!
//! Which Java entity a Bedrock one is rests on each game's texts: the same identifier and the
//! same English name prove it. Bedrock keeps two entities named "Villager", the old `villager`
//! and the `villager_v2` worlds save today, and nothing the game ships says which is current:
//! the one that does not have Java's identifier is paired on its name and on its identifier
//! holding Java's, and that rests on less.
//!
//! An entity takes along its place, its turn, its name, and what is proven of it: an item on the
//! ground, what a chest minecart holds, a villager's profession (a name in both games). What is
//! a number in Bedrock (a villager's level, a cat's colour) is left out, and Java's default
//! stands; such an entity is counted as written with part of what it was.

use crate::held::{Held, HeldReport};
use crate::java::JavaJar;
use crate::states::BlockState;
use crate::terrain::Quality;
use kebitx_core::json::{self, Json};
use kebitx_core::nbt::Nbt;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A Bedrock entity's fields that are carried over, or say nothing Java keeps.
const UNDERSTOOD: &[&str] = &[
    "identifier",
    "Pos",
    "Rotation",
    "Motion",
    "UniqueID",
    "Persistent",
    "CustomName",
    "CustomNameVisible",
    "OnGround",
    "definitions",
    "internalComponents",
    "Item",
    "Items",
    "ChestItems",
    "LootTable",
    "LootTableSeed",
    "PreferredProfession",
    "FallingBlock",
    "Time",
];

fn bare(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn text<'a>(nbt: &'a Nbt, key: &str) -> Option<&'a str> {
    match nbt.get(key)? {
        Nbt::String(s) => Some(s),
        _ => None,
    }
}

fn words(id: &str) -> BTreeSet<&str> {
    id.split('_').filter(|w| !w.is_empty()).collect()
}

/// Which Java entity a Bedrock one is.
#[derive(Debug, Default, Clone)]
pub struct EntityTable {
    /// Java's entities and their English names.
    java: BTreeMap<String, String>,
    /// A villager's professions in Java.
    professions: BTreeSet<String>,
    /// Bedrock's entities and their English names.
    bedrock: BTreeMap<String, String>,
}

impl EntityTable {
    /// Java's entities are the game's own list of types (`EntityTypeIds`): its texts keep
    /// names of some that are gone (`entity.minecraft.boat`). Names come from each game's texts.
    pub fn new(jar: &JavaJar, bedrock_lang: &HashMap<String, String>) -> Self {
        let types: BTreeSet<String> = jar
            .read("net/minecraft/world/entity/EntityTypeIds.class")
            .and_then(|bytes| kebitx_java::class::parse(&bytes).ok())
            .map(|class| {
                class
                    .strings
                    .into_iter()
                    .filter(|s| {
                        !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut java = BTreeMap::new();
        let mut professions = BTreeSet::new();
        let lang = jar
            .read("assets/minecraft/lang/en_us.json")
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok());
        for (key, value) in lang
            .as_ref()
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
        {
            let Some(rest) = key.strip_prefix("entity.minecraft.") else {
                continue;
            };
            match rest.split_once('.') {
                None => {
                    if let (Some(name), true) = (value.as_str(), types.contains(rest)) {
                        java.insert(rest.to_string(), name.to_string());
                    }
                }
                Some(("villager", profession)) => {
                    professions.insert(profession.to_string());
                }
                Some(_) => {}
            }
        }
        let bedrock = bedrock_lang
            .iter()
            .filter_map(|(k, v)| {
                let id = k.strip_prefix("entity.")?.strip_suffix(".name")?;
                (!id.contains('.')).then(|| (id.to_string(), v.clone()))
            })
            .collect();
        EntityTable {
            java,
            professions,
            bedrock,
        }
    }

    /// Of given entities and their names.
    #[cfg(test)]
    pub(crate) fn with(java: &[(&str, &str)], bedrock: &HashMap<String, String>) -> Self {
        EntityTable {
            java: java
                .iter()
                .map(|(id, name)| (id.to_string(), name.to_string()))
                .collect(),
            professions: BTreeSet::new(),
            bedrock: bedrock.clone().into_iter().collect(),
        }
    }

    /// Java's entity for a Bedrock one, and what that rests on.
    pub fn to_java(&self, bedrock: &str) -> Option<(String, Quality)> {
        let id = bare(bedrock);
        let name = self.bedrock.get(id);
        let same_name = |j: &str| matches!((self.java.get(j), name), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
        if self.java.contains_key(id) {
            let quality = if same_name(id) {
                Quality::Proven
            } else {
                Quality::Likely
            };
            return Some((id.to_string(), quality));
        }
        let name = name?;
        let by_name: Vec<&String> = self
            .java
            .iter()
            .filter(|(_, n)| n.eq_ignore_ascii_case(name))
            .map(|(j, _)| j)
            .collect();
        let [java] = by_name.as_slice() else {
            return None;
        };
        let bedrock_with_name = self
            .bedrock
            .values()
            .filter(|n| n.eq_ignore_ascii_case(name))
            .count();
        // a name two Bedrock entities share says which only with the identifier's words
        let tells = bedrock_with_name == 1 || words(java).is_subset(&words(id));
        tells.then(|| ((*java).clone(), Quality::Likely))
    }

    /// Bedrock's entity for a Java one, and what that rests on. Two of Bedrock's can be the same
    /// in Java (`villager` and `villager_v2`): the one worlds save (`seen`), or if none is, one
    /// the game still defines.
    pub fn to_bedrock(
        &self,
        java: &str,
        seen: impl Fn(&str) -> bool,
        defined: impl Fn(&str) -> bool,
    ) -> Option<(String, Quality)> {
        let java = bare(java);
        let all: Vec<(&String, Quality)> = self
            .bedrock
            .keys()
            .filter_map(|id| Some((id, self.to_java(id)?)))
            .filter(|(_, (j, _))| j == java)
            .map(|(id, (_, quality))| (id, quality))
            .collect();
        let pick = |of: &dyn Fn(&str) -> bool| {
            let some: Vec<_> = all.iter().filter(|(id, _)| of(id)).collect();
            some.iter()
                .find(|(id, _)| *id == java)
                .or(if some.len() == 1 { some.first() } else { None })
                .map(|(id, quality)| ((*id).clone(), *quality))
        };
        pick(&seen).or_else(|| pick(&defined))
    }

    fn has_profession(&self, profession: &str) -> bool {
        self.professions.contains(profession)
    }
}

/// What the entities of a conversion became.
#[derive(Debug, Default, Clone)]
pub struct BeingsReport {
    /// Java's entity -> how many written.
    pub written: BTreeMap<String, u64>,
    /// Written on a pair that rests on less.
    pub likely: u64,
    /// Bedrock's entity -> written with part of what it was left out.
    pub partial: BTreeMap<String, u64>,
    /// Bedrock's entity -> how many lost: no pair, or no place.
    pub lost: BTreeMap<String, u64>,
}

impl BeingsReport {
    /// With another's counts: of what was converted on another core.
    pub fn add(&mut self, other: BeingsReport) {
        let BeingsReport {
            written,
            likely,
            partial,
            lost,
        } = other;
        add_counts(&mut self.written, written);
        add_counts(&mut self.partial, partial);
        add_counts(&mut self.lost, lost);
        self.likely += likely;
    }

    pub fn lost_anything(&self) -> bool {
        self.likely > 0 || !self.partial.is_empty() || !self.lost.is_empty()
    }
}

/// Each count of `more`, on what `counts` has of the same.
pub(crate) fn add_counts(counts: &mut BTreeMap<String, u64>, more: BTreeMap<String, u64>) {
    for (what, n) in more {
        *counts.entry(what).or_default() += n;
    }
}

fn floats(nbt: Option<&Nbt>) -> Option<Vec<f64>> {
    let Some(Nbt::List(list)) = nbt else {
        return None;
    };
    list.iter()
        .map(|v| match v {
            Nbt::Float(f) => Some(f64::from(*f)),
            Nbt::Double(d) => Some(*d),
            _ => None,
        })
        .collect()
}

fn compound(fields: Vec<(&str, Nbt)>) -> Nbt {
    Nbt::Compound(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// A Bedrock entity as Java's, and where it is. `None` if it cannot be.
pub fn convert(
    table: &EntityTable,
    held: &Held,
    block: &dyn Fn(&str) -> Option<(BlockState, Quality)>,
    entity: &Nbt,
    report: &mut BeingsReport,
    held_report: &mut HeldReport,
) -> Option<(Nbt, [f64; 3])> {
    let bedrock_id = text(entity, "identifier").unwrap_or("?").to_string();
    let lose = |report: &mut BeingsReport| {
        *report.lost.entry(bedrock_id.clone()).or_default() += 1;
    };
    let pos = floats(entity.get("Pos")).filter(|p| p.len() == 3);
    let pair = table
        .to_java(&bedrock_id)
        .filter(|(_, q)| !held.only_proven || *q == Quality::Proven);
    let (Some(pos), Some((java_id, quality))) = (pos, pair) else {
        lose(report);
        return None;
    };
    // a falling block is nothing without the block it carries: Java would drop it
    let mut quality = quality;
    let mut carried = None;
    if java_id == "falling_block" {
        let state = entity.get("FallingBlock").and_then(|b| {
            let name = text(b, "name")?;
            block(&kebitx_world::bedrock::counted_state(name, b.get("states")))
        });
        let Some((state, block_quality)) = state else {
            lose(report);
            return None;
        };
        quality = quality.max(block_quality);
        carried = Some(crate::terrain::java_palette_entry(&state).0);
    }
    let rotation = floats(entity.get("Rotation")).filter(|r| r.len() == 2);
    let motion = floats(entity.get("Motion")).filter(|m| m.len() == 3);
    // the same identity on each conversion: Bedrock's number, and kebitx's mark
    let unique = entity.get("UniqueID").and_then(Nbt::as_i64).unwrap_or(0);
    let mut out = vec![
        ("id", Nbt::String(format!("minecraft:{java_id}"))),
        (
            "Pos",
            Nbt::List(pos.iter().map(|v| Nbt::Double(*v)).collect()),
        ),
        (
            "Motion",
            Nbt::List(
                motion
                    .unwrap_or_else(|| vec![0.0; 3])
                    .into_iter()
                    .map(Nbt::Double)
                    .collect(),
            ),
        ),
        (
            "Rotation",
            Nbt::List(
                rotation
                    .unwrap_or_else(|| vec![0.0; 2])
                    .into_iter()
                    .map(|v| Nbt::Float(v as f32))
                    .collect(),
            ),
        ),
        (
            "UUID",
            Nbt::IntArray(vec![
                (unique >> 32) as i32,
                unique as i32,
                0x6b65_6269,
                0x7478_0000,
            ]),
        ),
    ];
    let mut partial = false;
    if let Some(carried) = carried {
        out.push(("BlockState", carried));
        let time = entity.get("Time").and_then(Nbt::as_i64).unwrap_or(0);
        out.push(("Time", Nbt::Int(time as i32)));
    }
    if entity.get("Persistent").and_then(Nbt::as_i64).unwrap_or(0) != 0 {
        out.push(("PersistenceRequired", Nbt::Byte(1)));
    }
    if let Some(name) = text(entity, "CustomName").filter(|n| !n.is_empty()) {
        out.push(("CustomName", Nbt::String(name.to_string())));
    }
    // an item on the ground
    if let Some(item) = entity.get("Item") {
        match held.item_stack(item, held_report) {
            Some(stack) => out.push(("Item", stack)),
            None => {
                lose(report);
                return None;
            }
        }
    }
    // what a minecart or a boat holds
    for key in ["Items", "ChestItems"] {
        if let Some(Nbt::List(items)) = entity.get(key) {
            let converted = held.items(items, held_report, &mut partial);
            out.push(("Items", Nbt::List(converted)));
        }
    }
    out.extend(held.loot_fields(entity, held_report, &mut partial));
    // a villager's profession: a name in both games
    if java_id == "villager" || java_id == "zombie_villager" {
        let profession = text(entity, "PreferredProfession").unwrap_or("none");
        let java_profession = if table.has_profession(profession) {
            profession
        } else {
            "none"
        };
        out.push((
            "VillagerData",
            compound(vec![
                (
                    "profession",
                    Nbt::String(format!("minecraft:{java_profession}")),
                ),
                ("level", Nbt::Int(1)),
                ("type", Nbt::String("minecraft:plains".to_string())),
            ]),
        ));
        // its level and its kind are numbers in Bedrock
        partial = true;
    }
    if let Nbt::Compound(fields) = entity {
        let empty_tags = matches!(fields.get("Tags"), Some(Nbt::List(l)) if l.is_empty());
        if fields
            .keys()
            .any(|k| !UNDERSTOOD.contains(&k.as_str()) && !(k == "Tags" && empty_tags))
        {
            partial = true;
        }
    }
    if partial {
        *report.partial.entry(bedrock_id).or_default() += 1;
    }
    if quality != Quality::Proven {
        report.likely += 1;
    }
    *report.written.entry(java_id).or_default() += 1;
    Some((compound(out), [pos[0], pos[1], pos[2]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> EntityTable {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        EntityTable {
            java: map(&[
                ("villager", "Villager"),
                ("cow", "Cow"),
                ("zombified_piglin", "Zombified Piglin"),
                ("experience_orb", "Experience Orb"),
            ]),
            professions: ["fletcher".to_string()].into(),
            bedrock: map(&[
                ("villager", "Villager"),
                ("villager_v2", "Villager"),
                ("cow", "Cow"),
                ("zombie_pigman", "Zombified Piglin"),
                ("xp_orb", "Experience Orb"),
                ("twin_a", "Twin"),
            ]),
        }
    }

    /// On the real game: a name its texts keep for an entity that is gone is no pair.
    #[test]
    fn the_installed_games() {
        let Some(install) = kebitx_core::vanilla::install_dir() else {
            return;
        };
        let Some(jar) = crate::JavaAssets::discover().and_then(|j| j.jar_in(None)) else {
            return;
        };
        let lang = crate::lang::BedrockLang::from_install(&install);
        let t = EntityTable::new(&jar, &lang.en);
        assert!(t.java.len() > 100);
        assert_ne!(
            t.to_java("minecraft:boat").map(|p| p.0),
            Some("boat".to_string())
        );
        assert_eq!(
            t.to_java("minecraft:cow").map(|p| p.0),
            Some("cow".to_string())
        );
        assert_eq!(
            t.to_java("minecraft:xp_orb").map(|p| p.0),
            Some("experience_orb".to_string())
        );
    }

    #[test]
    fn an_entity_rests_on_its_evidence() {
        let t = table();
        assert_eq!(
            t.to_java("minecraft:cow"),
            Some(("cow".to_string(), Quality::Proven))
        );
        assert_eq!(
            t.to_java("minecraft:villager"),
            Some(("villager".to_string(), Quality::Proven))
        );
        // a name Bedrock gives two entities: the identifier's words say which, on less
        assert_eq!(
            t.to_java("minecraft:villager_v2"),
            Some(("villager".to_string(), Quality::Likely))
        );
        // another identifier, the same name, the only one with it
        assert_eq!(
            t.to_java("minecraft:zombie_pigman"),
            Some(("zombified_piglin".to_string(), Quality::Likely))
        );
        assert_eq!(t.to_java("minecraft:twin_a"), None);
        assert_eq!(t.to_java("minecraft:nothing"), None);
    }

    #[test]
    fn a_villager_keeps_its_place_and_profession_and_says_what_it_lost() {
        let t = table();
        let blocks = crate::blocks::BlockTable::default();
        let items = crate::held::ItemTable::default();
        let types = crate::held::BlockEntityTypes::default();
        let loot = BTreeSet::new();
        let held = Held {
            blocks: &blocks,
            items: &items,
            types: &types,
            loot: &loot,
            only_proven: false,
        };
        let villager = compound(vec![
            (
                "identifier",
                Nbt::String("minecraft:villager_v2".to_string()),
            ),
            (
                "Pos",
                Nbt::List(vec![Nbt::Float(1.5), Nbt::Float(64.0), Nbt::Float(-3.5)]),
            ),
            (
                "Rotation",
                Nbt::List(vec![Nbt::Float(90.0), Nbt::Float(0.0)]),
            ),
            ("UniqueID", Nbt::Long(-150_323_851_598)),
            ("PreferredProfession", Nbt::String("fletcher".to_string())),
            ("TradeTier", Nbt::Int(4)),
            ("Persistent", Nbt::Byte(1)),
        ]);
        let (mut r, mut h) = (BeingsReport::default(), HeldReport::default());
        let (java, pos) = convert(&t, &held, &|_| None, &villager, &mut r, &mut h).unwrap();
        assert_eq!(pos, [1.5, 64.0, -3.5]);
        assert_eq!(
            java.get("id"),
            Some(&Nbt::String("minecraft:villager".to_string()))
        );
        let data = java.get("VillagerData").unwrap();
        assert_eq!(
            data.get("profession"),
            Some(&Nbt::String("minecraft:fletcher".to_string()))
        );
        assert_eq!(java.get("PersistenceRequired"), Some(&Nbt::Byte(1)));
        assert_eq!(r.likely, 1);
        assert_eq!(r.partial["minecraft:villager_v2"], 1);
        // the same identity every time
        let (again, _) = convert(&t, &held, &|_| None, &villager, &mut r, &mut h).unwrap();
        assert_eq!(again.get("UUID"), java.get("UUID"));
        // with no place, or no pair, nothing is written, and it is said
        let lost = compound(vec![(
            "identifier",
            Nbt::String("minecraft:twin_a".to_string()),
        )]);
        assert!(convert(&t, &held, &|_| None, &lost, &mut r, &mut h).is_none());
        assert_eq!(r.lost["minecraft:twin_a"], 1);
        let falling = compound(vec![
            (
                "identifier",
                Nbt::String("minecraft:falling_block".to_string()),
            ),
            ("Pos", Nbt::List(vec![Nbt::Float(0.0); 3])),
        ]);
        let mut with_falling = t.clone();
        with_falling
            .java
            .insert("falling_block".to_string(), "Falling Block".to_string());
        with_falling
            .bedrock
            .insert("falling_block".to_string(), "Falling Block".to_string());
        assert!(convert(&with_falling, &held, &|_| None, &falling, &mut r, &mut h).is_none());
        assert_eq!(r.lost["minecraft:falling_block"], 1);
        // with its block, and a block that converts, it is written with it
        let gravel = compound(vec![
            (
                "identifier",
                Nbt::String("minecraft:falling_block".to_string()),
            ),
            ("Pos", Nbt::List(vec![Nbt::Float(0.0); 3])),
            (
                "FallingBlock",
                compound(vec![("name", Nbt::String("minecraft:gravel".to_string()))]),
            ),
        ]);
        let gravel_block = |text: &str| -> Option<(BlockState, Quality)> {
            (text == "minecraft:gravel|").then(|| (BlockState::from_counted(text), Quality::Proven))
        };
        let (java, _) =
            convert(&with_falling, &held, &gravel_block, &gravel, &mut r, &mut h).unwrap();
        assert_eq!(
            java.get("BlockState"),
            Some(&Nbt::String("minecraft:gravel".to_string()))
        );
    }
}

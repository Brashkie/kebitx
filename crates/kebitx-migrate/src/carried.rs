//! What blocks hold and entities, from Java to Bedrock: the other way of `held` and `beings`.
//!
//! The evidence is the same, read backwards, and what Bedrock worlds showed of how the game saves
//! these things (`kept`): which block entity a block carries, the fields it always has, and the
//! parts of its definition each entity has on. A field Java says nothing of takes the value
//! worlds have there; one that needs something nothing here can tell (a vault's configuration)
//! leaves the whole block entity out, counted, because half of one is not what the game saves.
//!
//! An entity's variant is written when the game's own definition of that entity has a property
//! with Java's very word among its values (`temperate`, `moody`), and only one has it.

use crate::beings::{BeingsReport, EntityTable};
use crate::held::{BlockEntityTypes, HeldReport, ItemTable};
use crate::kept::{being_key, default_of, Being, Holder};
use crate::loot::LootRefs;
use crate::states::BlockState;
use crate::terrain::Quality;
use crate::to_bedrock::BedrockTarget;
use kebitx_core::json::{self, Json};
use kebitx_core::nbt::Nbt;
use kebitx_core::vanilla::files::{map_files_in, PackKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// The colour Bedrock writes a sign in until it is dyed: Java's black.
const SIGN_DEFAULT_COLOR: i32 = -16_777_216;
/// A stack is saved in one byte.
const MOST_IN_A_STACK: i64 = 127;
/// Java's fields of a block entity that are carried over, or say nothing of what it holds.
const HELD_UNDERSTOOD: &[&str] = &[
    "id",
    "x",
    "y",
    "z",
    "keepPacked",
    "components",
    "Items",
    "LootTable",
    "LootTableSeed",
    "CustomName",
    "front_text",
    "back_text",
    "is_waxed",
];
/// Java's fields of an entity that are carried over, or that the game works out again: what it
/// was doing, and the numbers its kind gives it.
const BEING_UNDERSTOOD: &[&str] = &[
    "id",
    "UUID",
    "Pos",
    "Rotation",
    "Motion",
    "OnGround",
    "PersistenceRequired",
    "CustomName",
    "Age",
    "IsBaby",
    "AgeLocked",
    "ForcedAge",
    "Air",
    "Health",
    "Brain",
    "attributes",
    "CanPickUpLoot",
    "fall_distance",
    "HasTicked",
    "PickupDelay",
    "Item",
    "Items",
    "LootTable",
    "LootTableSeed",
    "BlockState",
    "Time",
    "DropItem",
    "FallHurtMax",
    "variant",
    "sound_variant",
    "equipment",
    "VillagerData",
];
/// Lists every entity of a kind that has them is saved with, empty or not.
const EMPTY_LISTS: [&str; 2] = ["Tags", "ChestItems"];
/// Helmet to boots, and what an animal wears.
const ARMOR_SLOTS: usize = 5;

fn bare(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn text<'a>(nbt: &'a Nbt, key: &str) -> Option<&'a str> {
    match nbt.get(key)? {
        Nbt::String(s) => Some(s),
        _ => None,
    }
}

fn number(nbt: &Nbt, key: &str) -> i64 {
    nbt.get(key).and_then(Nbt::as_i64).unwrap_or(0)
}

fn compound(fields: Vec<(&str, Nbt)>) -> Nbt {
    Nbt::Compound(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// Whether a field says nothing: zero, empty, or Java's `-1` for "not happening".
fn says_nothing(nbt: &Nbt) -> bool {
    match nbt {
        Nbt::String(s) => s.is_empty(),
        Nbt::List(l) => l.is_empty(),
        Nbt::Compound(m) => m.is_empty(),
        Nbt::Float(v) => *v == 0.0,
        Nbt::Double(v) => *v == 0.0,
        other => other.as_i64().is_some_and(|v| v == 0 || v == -1),
    }
}

/// A name or a line of text Java keeps, if it is plain: a string, or a component with only text.
fn plain_text(nbt: &Nbt) -> Option<String> {
    match nbt {
        Nbt::String(s) => Some(s.clone()),
        Nbt::Compound(m) if m.is_empty() => Some(String::new()),
        Nbt::Compound(m) if m.len() == 1 => match m.get("text")? {
            Nbt::String(s) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn floats(nbt: Option<&Nbt>, many: usize) -> Option<Vec<f64>> {
    let Some(Nbt::List(list)) = nbt else {
        return None;
    };
    let out: Option<Vec<f64>> = list
        .iter()
        .map(|v| match v {
            Nbt::Float(f) => Some(f64::from(*f)),
            Nbt::Double(d) => Some(*d),
            _ => None,
        })
        .collect();
    out.filter(|o| o.len() == many && o.iter().all(|v| v.is_finite()))
}

fn float_list(values: &[f64]) -> Nbt {
    Nbt::List(values.iter().map(|v| Nbt::Float(*v as f32)).collect())
}

/// An empty slot, as the game saves one that is there.
fn no_item() -> Nbt {
    compound(vec![
        ("Count", Nbt::Byte(0)),
        ("Damage", Nbt::Short(0)),
        ("Name", Nbt::String(String::new())),
        ("WasPickedUp", Nbt::Byte(0)),
    ])
}

/// What the game defines of one entity: the values of each of its properties that has a list of
/// them, and the parts that can be on.
#[derive(Debug, Default, Clone)]
struct Definition {
    properties: BTreeMap<String, BTreeSet<String>>,
    parts: BTreeSet<String>,
}

/// What the game defines of its entities.
#[derive(Debug, Default, Clone)]
pub struct Definitions {
    entities: BTreeMap<String, Definition>,
}

impl Definitions {
    pub fn from_install(install: &Path) -> Self {
        let files = map_files_in(
            install,
            PackKind::Behavior,
            |p| p.starts_with("entities/"),
            |_, bytes| json::parse(&String::from_utf8_lossy(bytes)).ok(),
        );
        Self::from_files(files.into_values())
    }

    fn from_files(files: impl Iterator<Item = Json>) -> Self {
        let mut entities = BTreeMap::new();
        for file in files {
            let Some(entity) = file.get("minecraft:entity") else {
                continue;
            };
            let Some(description) = entity.get("description") else {
                continue;
            };
            let Some(id) = description.get("identifier").and_then(Json::as_str) else {
                continue;
            };
            let mut definition = Definition::default();
            let parts = entity.get("component_groups").and_then(Json::as_object);
            definition.parts = parts.into_iter().flat_map(|p| p.keys()).cloned().collect();
            for (name, property) in description
                .get("properties")
                .and_then(Json::as_object)
                .into_iter()
                .flat_map(|p| p.iter())
            {
                if let Some(values) = property.get("values").and_then(Json::as_array) {
                    let values = values.iter().filter_map(Json::as_str);
                    let values = values.map(str::to_string).collect();
                    definition.properties.insert(name.clone(), values);
                }
            }
            entities.insert(bare(id).to_string(), definition);
        }
        Definitions { entities }
    }

    fn knows(&self, entity: &str) -> bool {
        self.entities.contains_key(entity)
    }

    /// The parts of a grown one, as its young has them: in place of each that says it is an
    /// adult, the one the game defines for a baby, if it does.
    fn young(&self, entity: &str, parts: Vec<String>) -> Vec<String> {
        let defined = self.entities.get(entity).map(|d| &d.parts);
        parts
            .into_iter()
            .filter_map(|part| {
                if !part.contains("adult") {
                    return Some(part);
                }
                let baby = part.replace("adult", "baby");
                defined?.contains(&baby).then_some(baby)
            })
            .collect()
    }

    /// The one property of an entity that can have this value and whose name ends in Java's:
    /// `sound_variant` ends in `variant` too, and is not one.
    fn property(&self, entity: &str, java_field: &str, value: &str) -> Option<&str> {
        let sound = |name: &str| name.contains("sound");
        let mut found = self
            .entities
            .get(entity)?
            .properties
            .iter()
            .filter(|(name, values)| name.ends_with(java_field) && values.contains(value))
            .filter(|(name, _)| sound(java_field) == sound(name));
        match (found.next(), found.next()) {
            (Some((name, _)), None) => Some(name),
            _ => None,
        }
    }
}

/// A chest that is half of a double one: where its other half is (x, z), and which it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Half {
    pub other: (i32, i32),
    pub left: bool,
}

/// Everything needed to carry what blocks hold and entities to Bedrock.
pub struct Carrier<'a> {
    pub target: &'a BedrockTarget<'a>,
    pub items: &'a ItemTable,
    pub loot: &'a LootRefs,
    pub entities: &'a EntityTable,
    pub definitions: &'a Definitions,
    /// Which half of a double chest is which.
    pub types: &'a BlockEntityTypes,
    /// Java's block entity -> Bedrock's, by the blocks that carry each.
    by_type: HashMap<String, Holder>,
    /// What every creature worlds have is saved with, the same in all: for one never seen.
    any_creature: Being,
}

impl<'a> Carrier<'a> {
    pub fn new(
        target: &'a BedrockTarget<'a>,
        items: &'a ItemTable,
        loot: &'a LootRefs,
        entities: &'a EntityTable,
        definitions: &'a Definitions,
        types: &'a BlockEntityTypes,
    ) -> Self {
        let mut by_type: HashMap<String, Option<Holder>> = HashMap::new();
        for (block, holder) in &target.learned.holders {
            let Some((java, _)) = target
                .blocks
                .for_bedrock(block)
                .and_then(|pair| types.for_block(&pair.java))
            else {
                continue;
            };
            let known = by_type.entry(java).or_insert_with(|| Some(holder.clone()));
            match known {
                // two answers for one type: none of them
                Some(k) if k.id != holder.id => *known = None,
                Some(k) if k.seen < holder.seen => *known = Some(holder.clone()),
                _ => {}
            }
        }
        // a creature is what can hold something
        let mut creatures = target
            .learned
            .beings
            .iter()
            .filter(|(key, b)| !key.contains('|') && b.fields.contains_key("Mainhand"))
            .map(|(_, b)| &b.fields);
        let mut fields = creatures.next().cloned().unwrap_or_default();
        for other in creatures {
            fields.retain(|key, value| other.get(key) == Some(value));
        }
        let any_creature = Being {
            fields,
            ..Default::default()
        };
        Carrier {
            any_creature,
            target,
            items,
            loot,
            entities,
            definitions,
            types,
            by_type: by_type
                .into_iter()
                .filter_map(|(java, h)| Some((java, h?)))
                .collect(),
        }
    }

    /// Bedrock's item for a Java one, its block if it is saved with one, and what that rests on.
    fn item(&self, java: &str) -> Option<(String, Option<BlockState>, Quality)> {
        let id = bare(java);
        let block = self
            .target
            .blocks
            .for_java(id)
            .map(|_| self.target.translate(&format!("minecraft:{id}|")))
            .filter(|t| !matches!(t.quality, Quality::NoPair | Quality::Air));
        let full = format!("minecraft:{id}");
        let (name, quality) = if let Some(name) = self.loot.names.get(&full) {
            (bare(name).to_string(), Quality::Proven)
        } else if self.items.same_in_bedrock(id) {
            (id.to_string(), Quality::Proven)
        } else if self.loot.known.contains(&full) {
            (id.to_string(), Quality::Likely)
        } else {
            let t = block.as_ref()?;
            let quality = if t.quality == Quality::Proven {
                Quality::Proven
            } else {
                Quality::Likely
            };
            (t.state.block.clone(), quality)
        };
        let block = block
            .map(|t| t.state)
            .filter(|s| s.block == name && self.items.saved_with_block(&name))
            .filter(|_| !self.target.learned.bare_items.contains(&name));
        Some((name, block, quality))
    }

    /// One Java stack as Bedrock's, with no slot. `None` if it is lost, which is counted.
    fn stack(&self, stack: &Nbt, version: i32, report: &mut HeldReport) -> Option<Nbt> {
        let java = text(stack, "id").unwrap_or("");
        let count = stack.get("count").and_then(Nbt::as_i64).unwrap_or(1);
        if java.is_empty() || count <= 0 {
            return None;
        }
        let Some((name, block, quality)) = self.item(java) else {
            *report.items_lost.entry(java.to_string()).or_default() += 1;
            return None;
        };
        let more = matches!(stack.get("components"), Some(Nbt::Compound(c)) if !c.is_empty());
        if more || count > MOST_IN_A_STACK {
            report.item_data_lost += 1;
        }
        if quality != Quality::Proven {
            report.items_likely += 1;
        }
        report.items_written += 1;
        let mut out = vec![
            ("Name", Nbt::String(format!("minecraft:{name}"))),
            ("Count", Nbt::Byte(count.min(MOST_IN_A_STACK) as i8)),
            ("Damage", Nbt::Short(0)),
            ("WasPickedUp", Nbt::Byte(0)),
        ];
        if let Some(block) = block {
            out.push(("Block", self.target.palette_entry(&block, version)));
        }
        Some(compound(out))
    }

    /// A container's stacks, in their slots.
    fn stacks(
        &self,
        items: &[Nbt],
        version: i32,
        report: &mut HeldReport,
        partial: &mut bool,
    ) -> Nbt {
        let mut out = Vec::new();
        for item in items {
            let before = report.item_data_lost;
            let Some(Nbt::Compound(mut stack)) = self.stack(item, version, report) else {
                *partial = true;
                continue;
            };
            *partial |= report.item_data_lost > before;
            stack.insert("Slot".to_string(), Nbt::Byte(number(item, "Slot") as i8));
            out.push(Nbt::Compound(stack));
        }
        Nbt::List(out)
    }

    /// The loot table of something never opened, if Bedrock has one of that name.
    fn loot_fields(
        &self,
        holder: &Nbt,
        report: &mut HeldReport,
        partial: &mut bool,
    ) -> Vec<(&'static str, Nbt)> {
        let Some(table) = text(holder, "LootTable") else {
            return Vec::new();
        };
        let path = format!("{}.json", bare(table));
        if !self.loot.bedrock.contains_key(&path) {
            *report.loot_lost.entry(table.to_string()).or_default() += 1;
            *partial = true;
            return Vec::new();
        }
        // Java's seed is twice as long: its lower half, and each game rolls its own dice with it
        let seed = number(holder, "LootTableSeed") as i32;
        vec![
            ("LootTable", Nbt::String(format!("loot_tables/{path}"))),
            ("LootTableSeed", Nbt::Int(seed)),
        ]
    }

    /// A Java block entity as Bedrock's, on the block that was written there. `None` if it
    /// cannot be, which is counted.
    pub fn block_entity(
        &self,
        be: &Nbt,
        bedrock_block: &str,
        half: Option<Half>,
        version: i32,
        report: &mut HeldReport,
    ) -> Option<Nbt> {
        let java = bare(text(be, "id").unwrap_or("?")).to_string();
        let lose = |report: &mut HeldReport| {
            *report.lost.entry(java.clone()).or_default() += 1;
        };
        let place: Option<Vec<i32>> = ["x", "y", "z"]
            .iter()
            .map(|k| i32::try_from(be.get(k)?.as_i64()?).ok())
            .collect();
        let on_block = self.target.learned.holders.get(bedrock_block);
        let holder = on_block.or_else(|| self.by_type.get(&java));
        let (Some(place), Some(holder), true) = (place, holder, bedrock_block != "air") else {
            lose(report);
            return None;
        };
        // what Java says, in Bedrock's fields
        let mut partial = false;
        let mut out: BTreeMap<String, Nbt> = BTreeMap::new();
        let mut understood: Vec<&str> = HELD_UNDERSTOOD.to_vec();
        if let Some(Nbt::List(items)) = be.get("Items") {
            let stacks = self.stacks(items, version, report, &mut partial);
            out.insert("Items".to_string(), stacks);
        }
        for (key, value) in self.loot_fields(be, report, &mut partial) {
            out.insert(key.to_string(), value);
        }
        if let Some(name) = be.get("CustomName") {
            match plain_text(name) {
                Some(name) if !name.is_empty() => {
                    out.insert("CustomName".to_string(), Nbt::String(name));
                }
                Some(_) => {}
                None => partial = true,
            }
        }
        if holder.fields.contains_key("FrontText") {
            for (java_side, side) in [("front_text", "FrontText"), ("back_text", "BackText")] {
                let converted = sign_side(be.get(java_side), report, &mut partial);
                out.insert(side.to_string(), converted);
            }
            let waxed = number(be, "is_waxed") != 0;
            out.insert("IsWaxed".to_string(), Nbt::Byte(i8::from(waxed)));
        }
        if holder.fields.contains_key("EntityIdentifier") {
            understood.push("SpawnData");
            let spawned = be.get("SpawnData").and_then(|d| d.get("entity"));
            let entity = spawned
                .and_then(|e| text(e, "id"))
                .and_then(|id| self.entity(id));
            if let Some((entity, _)) = entity {
                let id = Nbt::String(format!("minecraft:{entity}"));
                out.insert("EntityIdentifier".to_string(), id);
            }
            // more than which entity it is: what it wears, where it can be
            partial |= matches!(spawned, Some(Nbt::Compound(e)) if e.len() > 1);
        }
        if holder.fields.contains_key("item") {
            understood.push("item");
            let item = match be.get("item") {
                Some(item) => self.stack(item, version, report).unwrap_or_else(|| {
                    partial = true;
                    no_item()
                }),
                None => no_item(),
            };
            out.insert("item".to_string(), item);
        }
        // then every field the game always saves there
        for (key, (kind, value)) in &holder.fields {
            if out.contains_key(key) {
                continue;
            }
            // the same name and the same type in both games: the same field
            let same = be.get(key).filter(|v| *kind <= 5 && kind_of(v) == *kind);
            if same.is_some() {
                understood.push(key);
            }
            let Some(field) = same.cloned().or_else(|| default_of(*kind, value)) else {
                lose(report);
                return None;
            };
            out.insert(key.clone(), field);
        }
        if let Nbt::Compound(fields) = be {
            partial |= fields
                .iter()
                .any(|(k, v)| !understood.contains(&k.as_str()) && !says_nothing(v));
        }
        if let Some(half) = half {
            out.insert("pairx".to_string(), Nbt::Int(half.other.0));
            out.insert("pairz".to_string(), Nbt::Int(half.other.1));
            // one of the two leads: in worlds it is either
            out.insert("pairlead".to_string(), Nbt::Byte(i8::from(half.left)));
            report.chests_joined += 1;
        }
        out.insert("id".to_string(), Nbt::String(holder.id.clone()));
        for (key, value) in ["x", "y", "z"].iter().zip(place) {
            out.insert((*key).to_string(), Nbt::Int(value));
        }
        if partial {
            *report.partial.entry(java).or_default() += 1;
        }
        if on_block.is_none() {
            report.inferred_type += 1;
        }
        *report.written.entry(holder.id.clone()).or_default() += 1;
        Some(Nbt::Compound(out))
    }

    /// Bedrock's entity for a Java one: the one worlds save, if any of those it could be is.
    pub fn entity(&self, java: &str) -> Option<(String, Quality)> {
        self.entities.to_bedrock(
            java,
            |id| self.target.learned.beings.contains_key(id),
            |id| self.definitions.knows(id),
        )
    }

    /// What an item on the ground or a falling block is: without it, it is nothing. `None` if
    /// that has no pair.
    fn substance(
        &self,
        java: &str,
        entity: &Nbt,
        version: i32,
        out: &mut BTreeMap<String, Nbt>,
        report: &mut HeldReport,
    ) -> Option<Quality> {
        match java {
            "item" => {
                let stack = self.stack(entity.get("Item")?, version, report)?;
                out.insert("Item".to_string(), stack);
                for key in ["Age", "Health"] {
                    let value = Nbt::Short(number(entity, key) as i16);
                    out.insert(key.to_string(), value);
                }
                Some(Quality::Proven)
            }
            "falling_block" => {
                let (name, props) = kebitx_world::java::palette_entry(entity.get("BlockState")?)?;
                let state = kebitx_world::bedrock::counted_state(name, props);
                let t = self.target.translate(&state);
                if matches!(t.quality, Quality::NoPair | Quality::Air) {
                    return None;
                }
                let block = self.target.palette_entry(&t.state, version);
                out.insert("FallingBlock".to_string(), block);
                let time = number(entity, "Time").clamp(0, i64::from(i8::MAX));
                out.insert("Time".to_string(), Nbt::Byte(time as i8));
                Some(t.quality)
            }
            _ => Some(Quality::Proven),
        }
    }

    /// Which parts of its definition an entity has on, and what else tells its young and its
    /// trade. `false` if something of that is left out.
    fn nature(&self, id: &str, entity: &Nbt, out: &mut BTreeMap<String, Nbt>) -> bool {
        let age = entity.get("Age").filter(|a| matches!(a, Nbt::Int(_)));
        let young = age.and_then(Nbt::as_i64).is_some_and(|a| a < 0);
        let baby = young || number(entity, "IsBaby") > 0;
        let villager = entity.get("VillagerData");
        let profession = villager
            .and_then(|d| text(d, "profession"))
            .map_or("none", bare);
        let beings = &self.target.learned.beings;
        let variant = being_key(id, baby, profession);
        // worlds may not have shown a young one, or this trade
        let mut whole = variant == id || beings.contains_key(&variant);
        let parts = match (beings.get(&variant), beings.get(id)) {
            (Some(being), _) => being.definitions(id),
            (None, Some(grown)) if baby => self.definitions.young(id, grown.definitions(id)),
            (None, Some(being)) => being.definitions(id),
            // never seen: the part of its own name, which nearly all of those seen have
            (None, None) => vec![format!("minecraft:{id}")],
        };
        let parts = parts.iter().map(|p| Nbt::String(format!("+{p}"))).collect();
        out.insert("definitions".to_string(), Nbt::List(parts));
        if baby {
            out.insert("IsBaby".to_string(), Nbt::Byte(1));
            if let Some(age) = age {
                out.insert("Age".to_string(), age.clone());
            }
        }
        if villager.is_some() {
            if profession != "none" {
                let profession = Nbt::String(profession.to_string());
                out.insert("PreferredProfession".to_string(), profession);
            }
            whole = false; // its level and its trades
        }
        // its variants, where the game's definition has Java's word
        let mut properties: BTreeMap<String, Nbt> = BTreeMap::new();
        for field in ["variant", "sound_variant"] {
            let Some(value) = entity.get(field).filter(|v| !says_nothing(v)) else {
                continue;
            };
            let word = match value {
                Nbt::String(s) => bare(s),
                _ => "",
            };
            match self.definitions.property(id, field, word) {
                Some(name) => {
                    properties.insert(name.to_string(), Nbt::String(word.to_string()));
                }
                None => whole = false,
            }
        }
        if !properties.is_empty() {
            out.insert("properties".to_string(), Nbt::Compound(properties));
        }
        whole
    }

    /// What an entity has in its hands and carries. `false` if something is left out.
    fn belongings(
        &self,
        kind: &Being,
        entity: &Nbt,
        version: i32,
        out: &mut BTreeMap<String, Nbt>,
        report: &mut HeldReport,
    ) -> bool {
        let mut partial = false;
        let has = |key: &str| kind.fields.contains_key(key);
        let equipment = entity.get("equipment");
        for (java_slot, slot) in [("mainhand", "Mainhand"), ("offhand", "Offhand")] {
            let held = equipment.and_then(|e| e.get(java_slot));
            if !has(slot) {
                partial |= held.is_some();
                continue;
            }
            let stack = held.and_then(|s| self.stack(s, version, report));
            partial |= held.is_some() && stack.is_none();
            let hand = vec![stack.unwrap_or_else(|| compound(vec![]))];
            out.insert(slot.to_string(), Nbt::List(hand));
        }
        if has("Armor") {
            let bare = Nbt::List(vec![compound(vec![]); ARMOR_SLOTS]);
            out.insert("Armor".to_string(), bare);
        }
        if let Some(Nbt::Compound(worn)) = equipment {
            // nothing the game showed says which place of the list each piece is in
            partial |= worn.keys().any(|k| k != "mainhand" && k != "offhand");
        }
        for key in EMPTY_LISTS {
            if has(key) {
                out.insert(key.to_string(), Nbt::List(Vec::new()));
            }
        }
        if let Some(Nbt::List(items)) = entity.get("Items") {
            let stacks = self.stacks(items, version, report, &mut partial);
            out.insert("ChestItems".to_string(), stacks);
        }
        for (key, value) in self.loot_fields(entity, report, &mut partial) {
            out.insert(key.to_string(), value);
        }
        !partial
    }

    /// A Java entity as Bedrock's, with the number that tells it apart. `None` if it cannot be,
    /// which is counted.
    pub fn being(
        &self,
        entity: &Nbt,
        serial: u32,
        version: i32,
        report: &mut BeingsReport,
        held_report: &mut HeldReport,
    ) -> Option<Nbt> {
        let java = bare(text(entity, "id").unwrap_or("?")).to_string();
        let mut out: BTreeMap<String, Nbt> = BTreeMap::new();
        let data_lost = held_report.item_data_lost;
        let found = floats(entity.get("Pos"), 3)
            .zip(self.entity(&java))
            .and_then(|(place, (id, quality))| {
                let of = self.substance(&java, entity, version, &mut out, held_report)?;
                Some((place, id, quality.max(of)))
            });
        let Some((place, id, mut quality)) = found else {
            *report.lost.entry(java).or_default() += 1;
            return None;
        };
        let seen = self.target.learned.beings.get(&id);
        if seen.is_none() {
            quality = quality.max(Quality::Likely);
        }
        let kind = seen.unwrap_or(&self.any_creature);
        let mut whole = self.nature(&id, entity, &mut out);
        whole &= self.belongings(kind, entity, version, &mut out, held_report);
        whole &= held_report.item_data_lost == data_lost;
        match entity.get("CustomName").map(plain_text) {
            Some(Some(name)) if !name.is_empty() => {
                out.insert("CustomName".to_string(), Nbt::String(name));
            }
            Some(None) => whole = false,
            _ => {}
        }
        let mut put = |key: &str, value: Nbt| {
            out.insert(key.to_string(), value);
        };
        let stays = kind.persistent * 2 > kind.seen;
        if stays || number(entity, "PersistenceRequired") != 0 {
            put("Persistent", Nbt::Byte(1));
        }
        let on_ground = number(entity, "OnGround") != 0;
        put("OnGround", Nbt::Byte(i8::from(on_ground)));
        put("Pos", float_list(&place));
        // Java turns on past a whole turn; Bedrock saves between minus and plus half of one
        let turn = floats(entity.get("Rotation"), 2).unwrap_or_else(|| vec![0.0; 2]);
        let yaw = (turn[0] + 180.0).rem_euclid(360.0) - 180.0;
        put("Rotation", float_list(&[yaw, turn[1]]));
        if seen.is_none() || kind.fields.contains_key("Motion") {
            let motion = floats(entity.get("Motion"), 3).unwrap_or_else(|| vec![0.0; 3]);
            put("Motion", float_list(&motion));
        }
        put("identifier", Nbt::String(format!("minecraft:{id}")));
        for (field, value) in numbered(serial) {
            put(field, value);
        }
        // and what all of its kind are saved with; a falling block's `Variant` is the number of
        // the block those seen carried
        for (key, (tag, value)) in &kind.fields {
            if *tag <= 5 && key != "Variant" && !out.contains_key(key) {
                if let Some(field) = default_of(*tag, value) {
                    out.insert(key.clone(), field);
                }
            }
        }
        if let Nbt::Compound(fields) = entity {
            whole &= fields
                .iter()
                .all(|(k, v)| BEING_UNDERSTOOD.contains(&k.as_str()) || says_nothing(v));
        }
        if !whole {
            *report.partial.entry(java).or_default() += 1;
        }
        if quality != Quality::Proven {
            report.likely += 1;
        }
        *report.written.entry(id).or_default() += 1;
        Some(Nbt::Compound(out))
    }
}

fn kind_of(nbt: &Nbt) -> u8 {
    match nbt {
        Nbt::Byte(_) => 1,
        Nbt::Short(_) => 2,
        Nbt::Int(_) => 3,
        Nbt::Long(_) => 4,
        Nbt::Float(_) => 5,
        _ => 0,
    }
}

/// How many entities can be told apart: their key is also saved as text, so each of its bytes
/// stays one a text can have.
pub const MOST_ENTITIES: u32 = 1 << 28;

/// An entity's turn, seven bits in each byte.
fn turn_of(serial: u32) -> u32 {
    (0..4).fold(0, |turn, i| turn | ((serial >> (7 * i)) & 0x7f) << (8 * i))
}

/// The key an entity is saved under: the session that made it, and its turn in it. All here are
/// of the first, which the template has behind it: the game will not give it again.
pub fn storage_key(serial: u32) -> [u8; 8] {
    let turn = turn_of(serial).to_be_bytes();
    [0, 0, 0, 1, turn[0], turn[1], turn[2], turn[3]]
}

/// The number in the entity itself: its turn, less one whole word for each session.
pub fn unique_id(serial: u32) -> i64 {
    i64::from(turn_of(serial)) - (1i64 << 32)
}

/// One side of a sign, as Bedrock writes it.
fn sign_side(side: Option<&Nbt>, report: &mut HeldReport, partial: &mut bool) -> Nbt {
    let mut lines = Vec::new();
    if let Some(Nbt::List(messages)) = side.and_then(|s| s.get("messages")) {
        for message in messages {
            let line = plain_text(message);
            *partial |= line.is_none();
            lines.push(line.unwrap_or_default());
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let color = side.and_then(|s| text(s, "color")).unwrap_or("black");
    let glows = side.is_some_and(|s| number(s, "has_glowing_text") != 0);
    if color != "black" || glows {
        report.sign_style_lost += 1;
        *partial = true;
    }
    compound(vec![
        ("Text", Nbt::String(lines.join("\n"))),
        ("FilteredText", Nbt::String(String::new())),
        ("TextOwner", Nbt::String(String::new())),
        ("SignTextColor", Nbt::Int(SIGN_DEFAULT_COLOR)),
        ("IgnoreLighting", Nbt::Byte(0)),
        ("HideGlowOutline", Nbt::Byte(0)),
        ("PersistFormatting", Nbt::Byte(1)),
    ])
}

/// What of an entity says which one it is.
fn numbered(serial: u32) -> [(&'static str, Nbt); 2] {
    let key: String = storage_key(serial).iter().map(|b| *b as char).collect();
    let component = compound(vec![("StorageKey", Nbt::String(key))]);
    [
        ("UniqueID", Nbt::Long(unique_id(serial))),
        (
            "internalComponents",
            compound(vec![("EntityStorageKeyComponent", component)]),
        ),
    ]
}

/// An entity [`Carrier::being`] made, as another one: made on any core, and numbered in order.
pub fn renumber(being: &mut Nbt, serial: u32) {
    if let Nbt::Compound(fields) = being {
        for (field, value) in numbered(serial) {
            fields.insert(field.to_string(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::BlockTable;
    use crate::kept::{read_fields, read_groups};
    use crate::learned::Learned;
    use crate::states::StateTable;
    use crate::terrain::tests::{stairs, table_with};

    fn s(text: &str) -> Nbt {
        Nbt::String(text.to_string())
    }
    fn doubles(values: &[f64]) -> Nbt {
        Nbt::List(values.iter().map(|v| Nbt::Double(*v)).collect())
    }
    fn lang(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    struct World {
        blocks: BlockTable,
        states: StateTable,
        learned: Learned,
        drops: BTreeMap<String, String>,
        items: ItemTable,
        loot: LootRefs,
        entities: EntityTable,
        definitions: Definitions,
        types: BlockEntityTypes,
    }

    fn world() -> World {
        let mut learned = Learned::default();
        for (block, id, fields) in [
            ("chest", "Chest", "Findable=1=0,Items=9="),
            (
                "spawner",
                "MobSpawner",
                "Delay=2=20,EntityIdentifier=8=*,Scale=5=1",
            ),
            ("sign", "Sign", "BackText=10=,FrontText=10=,IsWaxed=1=0"),
            ("vault", "Vault", "config=10="),
        ] {
            let holder = Holder {
                id: id.to_string(),
                seen: 10,
                fields: read_fields(fields).unwrap(),
            };
            learned.holders.insert(block.to_string(), holder);
        }
        for (key, persistent, groups, fields) in [
            (
                "cow",
                9,
                "minecraft:cow=10,minecraft:cow_adult=10",
                "Air=2=300,Armor=9=,Mainhand=9=,Offhand=9=,OwnerNew=4=-1,Tags=9=",
            ),
            (
                "villager_v2",
                10,
                "minecraft:villager_v2=10,unskilled=9",
                "Armor=9=,Mainhand=9=,Offhand=9=,OwnerNew=4=-1,Tags=9=",
            ),
            (
                "villager_v2|farmer",
                10,
                "farmer=10,minecraft:villager_v2=10",
                "",
            ),
            ("item", 0, "", "Motion=9=,OwnerNew=4=-1,Tags=9="),
        ] {
            let being = Being {
                seen: 10,
                persistent,
                groups: read_groups(groups).unwrap(),
                fields: read_fields(fields).unwrap(),
            };
            learned.beings.insert(key.to_string(), being);
        }
        let file = r#"{"minecraft:entity":{"description":{"identifier":"minecraft:cow",
            "properties":{"minecraft:climate_variant":{"type":"enum","values":["temperate","cold"]},
            "minecraft:sound_variant":{"type":"enum","values":["default","moody"]}}},
            "component_groups":{"minecraft:cow_baby":{},"minecraft:cow_adult":{}}}}"#;
        let bat = r#"{"minecraft:entity":{"description":{"identifier":"minecraft:bat"}}}"#;
        let files = [file, bat].map(|f| json::parse(f).unwrap());
        let mut loot = LootRefs::default();
        loot.known.insert("minecraft:bone".to_string());
        let table = crate::loot::parse_bedrock(&json::parse(r#"{"pools":[]}"#).unwrap());
        loot.bedrock
            .insert("chests/simple_dungeon.json".to_string(), table.unwrap());
        World {
            blocks: table_with(&[("chest", "chest"), ("oak_stairs", "oak_stairs")]),
            states: stairs(),
            learned,
            drops: BTreeMap::new(),
            items: ItemTable::default(),
            loot,
            entities: EntityTable::with(
                &[
                    ("cow", "Cow"),
                    ("villager", "Villager"),
                    ("item", "Item"),
                    ("bat", "Bat"),
                    ("fairy", "Fairy"),
                ],
                &lang(&[
                    ("cow", "Cow"),
                    ("villager", "Villager"),
                    ("villager_v2", "Villager"),
                    ("item", "Item"),
                    ("bat", "Bat"),
                    ("fairy", "Fairy"),
                ]),
            ),
            definitions: Definitions::from_files(files.into_iter()),
            types: BlockEntityTypes::default(),
        }
    }

    fn with<T>(w: &World, each: impl FnOnce(&Carrier) -> T) -> T {
        let target = BedrockTarget {
            blocks: &w.blocks,
            states: &w.states,
            learned: &w.learned,
            drops: &w.drops,
        };
        each(&Carrier::new(
            &target,
            &w.items,
            &w.loot,
            &w.entities,
            &w.definitions,
            &w.types,
        ))
    }

    fn held(
        block: &str,
        half: Option<Half>,
        fields: Vec<(&str, Nbt)>,
    ) -> (Option<Nbt>, HeldReport) {
        let mut all = vec![("x", Nbt::Int(1)), ("y", Nbt::Int(2)), ("z", Nbt::Int(3))];
        all.extend(fields);
        let mut report = HeldReport::default();
        let w = world();
        let be = with(&w, |c| {
            c.block_entity(&compound(all), block, half, 7, &mut report)
        });
        (be, report)
    }

    #[test]
    fn a_chest_keeps_its_items_its_slots_and_its_other_half() {
        let stack = |slot: i8, id: &str, count: i32| {
            compound(vec![
                ("Slot", Nbt::Byte(slot)),
                ("id", s(id)),
                ("count", Nbt::Int(count)),
            ])
        };
        let items = Nbt::List(vec![
            stack(4, "minecraft:bone", 12),
            stack(5, "minecraft:unheard_of", 1),
        ]);
        let half = Half {
            other: (2, 3),
            left: true,
        };
        let (be, report) = held(
            "chest",
            Some(half),
            vec![("id", s("minecraft:chest")), ("Items", items)],
        );
        let be = be.unwrap();
        assert_eq!(be.get("id"), Some(&s("Chest")));
        assert_eq!(be.get("Findable"), Some(&Nbt::Byte(0)));
        let Some(Nbt::List(items)) = be.get("Items") else {
            panic!("items")
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].get("Name"), Some(&s("minecraft:bone")));
        assert_eq!(items[0].get("Count"), Some(&Nbt::Byte(12)));
        assert_eq!(items[0].get("Slot"), Some(&Nbt::Byte(4)));
        assert_eq!(be.get("pairx"), Some(&Nbt::Int(2)));
        assert_eq!(be.get("pairz"), Some(&Nbt::Int(3)));
        assert_eq!(be.get("pairlead"), Some(&Nbt::Byte(1)));
        // what is lost is said
        assert_eq!(report.items_lost["minecraft:unheard_of"], 1);
        assert_eq!(report.partial["chest"], 1);
        assert_eq!(report.items_written, 1);
    }

    #[test]
    fn a_loot_table_goes_only_if_bedrock_has_it() {
        let chest = |table: &str| {
            held(
                "chest",
                None,
                vec![
                    ("id", s("minecraft:chest")),
                    ("LootTable", s(table)),
                    ("LootTableSeed", Nbt::Long(-8_187_127_326_921_939_853)),
                ],
            )
        };
        let (be, report) = chest("minecraft:chests/simple_dungeon");
        let be = be.unwrap();
        let path = s("loot_tables/chests/simple_dungeon.json");
        assert_eq!(be.get("LootTable"), Some(&path));
        assert!(matches!(be.get("LootTableSeed"), Some(Nbt::Int(_))));
        assert!(report.partial.is_empty());
        let (be, report) = chest("minecraft:chests/other");
        assert_eq!(be.unwrap().get("LootTable"), None);
        assert_eq!(report.loot_lost["minecraft:chests/other"], 1);
    }

    #[test]
    fn a_spawner_says_what_it_spawns_and_half_of_a_vault_is_not_written() {
        let data = |id: &str| compound(vec![("entity", compound(vec![("id", s(id))]))]);
        let spawner = |id: &str| {
            held(
                "spawner",
                None,
                vec![
                    ("id", s("minecraft:mob_spawner")),
                    ("Delay", Nbt::Short(55)),
                    ("SpawnData", data(id)),
                ],
            )
        };
        let (be, report) = spawner("minecraft:cow");
        let be = be.unwrap();
        assert_eq!(be.get("EntityIdentifier"), Some(&s("minecraft:cow")));
        // the same name and type in both: the same; the rest, as worlds have it
        assert_eq!(be.get("Delay"), Some(&Nbt::Short(55)));
        assert_eq!(be.get("Scale"), Some(&Nbt::Float(1.0)));
        assert!(report.partial.is_empty());
        assert!(spawner("minecraft:unheard_of").0.is_none());
        let (vault, report) = held("vault", None, vec![("id", s("minecraft:vault"))]);
        assert!(vault.is_none());
        assert_eq!(report.lost["vault"], 1);
        // and nothing is held by air
        let (none, _) = held("air", None, vec![("id", s("minecraft:chest"))]);
        assert!(none.is_none());
    }

    #[test]
    fn a_sign_keeps_its_lines() {
        let line = |t: &str| compound(vec![("text", s(t))]);
        let side = |color: &str, lines: Vec<Nbt>| {
            compound(vec![("messages", Nbt::List(lines)), ("color", s(color))])
        };
        let front = side("black", vec![line("año"), line(""), s("dos"), line("")]);
        let (be, report) = held(
            "sign",
            None,
            vec![
                ("id", s("minecraft:sign")),
                ("front_text", front),
                ("back_text", side("red", vec![line("x")])),
                ("is_waxed", Nbt::Byte(1)),
            ],
        );
        let be = be.unwrap();
        let text_of = |side: &str| be.get(side).and_then(|s| s.get("Text")).cloned();
        assert_eq!(text_of("FrontText"), Some(s("año\n\ndos")));
        assert_eq!(text_of("BackText"), Some(s("x")));
        assert_eq!(be.get("IsWaxed"), Some(&Nbt::Byte(1)));
        assert_eq!(report.sign_style_lost, 1);
    }

    fn being(fields: Vec<(&str, Nbt)>) -> (Option<Nbt>, BeingsReport) {
        let mut all = vec![
            ("Pos", doubles(&[1.5, 64.0, -2.5])),
            (
                "Rotation",
                Nbt::List(vec![Nbt::Float(350.0), Nbt::Float(0.0)]),
            ),
        ];
        all.extend(fields);
        let mut report = BeingsReport::default();
        let mut held = HeldReport::default();
        let w = world();
        let out = with(&w, |c| {
            c.being(&compound(all), 300, 7, &mut report, &mut held)
        });
        (out, report)
    }
    fn parts(being: &Nbt) -> Vec<String> {
        let Some(Nbt::List(list)) = being.get("definitions") else {
            panic!("definitions")
        };
        list.iter().filter_map(Nbt::as_text).collect()
    }

    #[test]
    fn a_cow_is_saved_as_worlds_save_cows() {
        let (cow, report) = being(vec![
            ("id", s("minecraft:cow")),
            ("Age", Nbt::Int(0)),
            ("variant", s("minecraft:cold")),
            ("sound_variant", s("minecraft:moody")),
            ("Health", Nbt::Float(10.0)),
        ]);
        let cow = cow.unwrap();
        assert_eq!(parts(&cow), ["+minecraft:cow", "+minecraft:cow_adult"]);
        assert_eq!(cow.get("Persistent"), Some(&Nbt::Byte(1)));
        assert_eq!(cow.get("Air"), Some(&Nbt::Short(300)));
        assert_eq!(cow.get("OwnerNew"), Some(&Nbt::Long(-1)));
        assert_eq!(cow.get("Rotation"), Some(&float_list(&[-10.0, 0.0])));
        let properties = cow.get("properties").unwrap();
        assert_eq!(
            properties.get("minecraft:climate_variant"),
            Some(&s("cold"))
        );
        assert_eq!(properties.get("minecraft:sound_variant"), Some(&s("moody")));
        assert!(report.partial.is_empty() && report.likely == 0);
        // a word the game does not have is not written, and is said
        let (cow, report) = being(vec![
            ("id", s("minecraft:cow")),
            ("sound_variant", s("minecraft:classic")),
        ]);
        assert_eq!(cow.unwrap().get("properties"), None);
        assert_eq!(report.partial["cow"], 1);
    }

    #[test]
    fn a_young_one_never_seen_takes_the_part_the_game_defines() {
        let (calf, report) = being(vec![("id", s("minecraft:cow")), ("Age", Nbt::Int(-24000))]);
        let calf = calf.unwrap();
        assert_eq!(parts(&calf), ["+minecraft:cow", "+minecraft:cow_baby"]);
        assert_eq!(calf.get("IsBaby"), Some(&Nbt::Byte(1)));
        assert_eq!(calf.get("Age"), Some(&Nbt::Int(-24000)));
        assert_eq!(report.partial["cow"], 1);
    }

    #[test]
    fn a_villager_is_the_one_worlds_save_and_keeps_its_trade() {
        let data = compound(vec![("profession", s("minecraft:farmer"))]);
        let (villager, report) = being(vec![
            ("id", s("minecraft:villager")),
            ("VillagerData", data),
        ]);
        let villager = villager.unwrap();
        assert_eq!(
            villager.get("identifier"),
            Some(&s("minecraft:villager_v2"))
        );
        assert_eq!(villager.get("PreferredProfession"), Some(&s("farmer")));
        assert_eq!(parts(&villager), ["+minecraft:villager_v2", "+farmer"]);
        // its level and trades are numbers: it is not all it was
        assert_eq!(report.partial["villager"], 1);
    }

    #[test]
    fn one_never_seen_takes_what_all_share_and_one_bedrock_has_not_is_lost() {
        let (bat, report) = being(vec![("id", s("minecraft:bat"))]);
        let bat = bat.unwrap();
        assert_eq!(parts(&bat), ["+minecraft:bat"]);
        assert_eq!(bat.get("OwnerNew"), Some(&Nbt::Long(-1)));
        // not all of them have it
        assert_eq!(bat.get("Air"), None);
        assert_eq!(report.likely, 1);
        // in the texts, and neither in worlds nor defined
        let (fairy, report) = being(vec![("id", s("minecraft:fairy"))]);
        assert!(fairy.is_none());
        assert_eq!(report.lost["fairy"], 1);
        // an item is nothing without what it is
        let (item, report) = being(vec![("id", s("minecraft:item"))]);
        assert!(item.is_none());
        assert_eq!(report.lost["item"], 1);
    }

    #[test]
    fn each_entity_has_a_key_of_its_own_that_can_be_text() {
        let mut seen = BTreeSet::new();
        for serial in (1..70_000).chain([MOST_ENTITIES - 1]) {
            let key = storage_key(serial);
            assert!(key.iter().all(u8::is_ascii), "{serial}");
            // as the game has them: the key's halves are the number's, the first one negated
            let id = unique_id(serial);
            let session = (-(id >> 32)) as u32;
            assert_eq!(key[..4], session.to_be_bytes());
            assert_eq!(key[4..], (id as u32).to_be_bytes());
            assert!(seen.insert(key));
        }
    }

    /// Set `KEBITX_TEST_WORLD` to a Bedrock world: which of its items are saved with their block
    /// is what the game's texts say.
    #[test]
    fn a_real_world_saves_the_block_in_the_items_expected() {
        let Some(dir) = std::env::var_os("KEBITX_TEST_WORLD") else {
            return;
        };
        let install = kebitx_core::vanilla::install_dir().expect("the game");
        let jar = crate::JavaAssets::discover()
            .and_then(|j| j.jar_in(None))
            .expect("Java");
        let lang = crate::lang::BedrockLang::from_install(&install);
        let items = ItemTable::new(&jar, &lang.en);
        let kept = Learned::embedded();
        let mut wrong: BTreeSet<String> = BTreeSet::new();
        let mut checked = 0;
        kebitx_world::bedrock::for_each_block_entity(Path::new(&dir), &mut |_, be| {
            let Some(Nbt::List(list)) = be.get("Items") else {
                return;
            };
            for item in list {
                let name = bare(text(item, "Name").unwrap_or(""));
                // an item whose block has another name (`reeds`) never takes it
                if kept.bedrock_default.contains_key(name) {
                    checked += 1;
                    let with = items.saved_with_block(name) && !kept.bare_items.contains(name);
                    if with != item.get("Block").is_some() {
                        wrong.insert(name.to_string());
                    }
                }
            }
        })
        .unwrap();
        println!("{checked} items of blocks, unlike: {wrong:?}");
        assert!(checked > 0);
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}

//! What blocks hold, from Bedrock to Java: the items in containers, the loot tables of those
//! never opened, and the text of signs.
//!
//! Nothing here is typed by hand. Which Java item a Bedrock one is comes the way blocks do: the
//! same identifier and the same English name, or the block table for a block's item. Which
//! block entity a Java block carries comes from the game's own structures, where blocks and
//! their block entities are saved together; for a block none of them has, from the game's own
//! list of block entity types (`BlockEntityTypeIds`), and then it only rests on its name.
//!
//! What has no proof is not guessed: a numbered colour (beds, banners, a sign's dye), an
//! item's numbered variant, what a furnace was cooking. It is counted, by what it was.

use crate::blocks::{BlockTable, Verdict};
use crate::java::JavaJar;
use crate::terrain::Quality;
use kebitx_core::codec::inflate::gunzip;
use kebitx_core::json::{self, Json};
use kebitx_core::nbt::{read_compound_big, Nbt};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const MAX_STRUCTURE_BYTES: usize = 64 << 20;
/// What a sign holds, as Java writes it: four lines on each side.
const SIGN_LINES: usize = 4;
/// The colour every Bedrock sign is written in until it is dyed: what Java calls black.
const SIGN_DEFAULT_COLOR: i64 = -16_777_216;
/// A Bedrock block entity's fields that are carried over, or that say nothing Java keeps.
const UNDERSTOOD: &[&str] = &[
    "id",
    "x",
    "y",
    "z",
    "Items",
    "LootTable",
    "LootTableSeed",
    "Findable",
    "BlockEntityVersion",
    "isMovable",
    "CustomName",
    "FrontText",
    "BackText",
    "IsWaxed",
    // a double chest's other half: what the conversion joins, or counts as left single
    "pairlead",
    "pairx",
    "pairz",
];
/// The four directions, clockwise.
const COMPASS: [&str; 4] = ["north", "east", "south", "west"];

/// The direction of one step (`dx`, `dz`), if it is one.
fn direction_of(dx: i64, dz: i64) -> Option<usize> {
    match (dx, dz) {
        (0, -1) => Some(0),
        (1, 0) => Some(1),
        (0, 1) => Some(2),
        (-1, 0) => Some(3),
        _ => None,
    }
}
/// Fields of a sign's side that say nothing Java keeps, or are carried over.
const SIGN_SIDE_UNDERSTOOD: &[&str] = &[
    "Text",
    "TextOwner",
    "FilteredText",
    "PersistFormatting",
    "HideGlowOutline",
    "SignTextColor",
    "IgnoreLighting",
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

/// Which Java item a Bedrock item is.
#[derive(Debug, Default, Clone)]
pub struct ItemTable {
    java: BTreeSet<String>,
    java_names: HashMap<String, String>,
    bedrock_names: HashMap<String, String>,
    /// Bedrock's items with a text of their own as items, and not only as blocks.
    bedrock_own: BTreeSet<String>,
}

impl ItemTable {
    /// Java's items are the files that draw them; English names come from each game's texts.
    pub fn new(jar: &JavaJar, bedrock_lang: &HashMap<String, String>) -> Self {
        let java: BTreeSet<String> = jar
            .zip
            .names()
            .filter_map(|n| n.strip_prefix("assets/minecraft/items/"))
            .filter_map(|n| n.strip_suffix(".json"))
            .map(str::to_string)
            .collect();
        let lang = jar
            .read("assets/minecraft/lang/en_us.json")
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok());
        let java_names = java
            .iter()
            .filter_map(|id| {
                let lang = lang.as_ref()?;
                let name = [
                    format!("item.minecraft.{id}"),
                    format!("block.minecraft.{id}"),
                ]
                .iter()
                .find_map(|k| lang.get(k).and_then(Json::as_str))?;
                Some((id.clone(), name.to_string()))
            })
            .collect();
        // what is said of an item counts over what is said of a block of the same name
        let mut bedrock_names = HashMap::new();
        for kind in ["tile.", "item."] {
            for (key, name) in bedrock_lang {
                let id = key.strip_prefix(kind).and_then(|k| k.strip_suffix(".name"));
                if let Some(id) = id.filter(|id| !id.contains('.')) {
                    bedrock_names.insert(id.to_string(), name.clone());
                }
            }
        }
        let bedrock_own = bedrock_lang
            .keys()
            .filter_map(|k| k.strip_prefix("item.")?.strip_suffix(".name"))
            .map(str::to_string)
            .collect();
        ItemTable {
            java,
            java_names,
            bedrock_names,
            bedrock_own,
        }
    }

    /// Whether Bedrock has an item of Java's very identifier and English name.
    pub fn same_in_bedrock(&self, java: &str) -> bool {
        matches!(
            (self.java_names.get(java), self.bedrock_names.get(java)),
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b)
        )
    }

    /// Whether Bedrock saves the block inside the item of a block: not if the item is one of
    /// its own, as a hopper's.
    pub fn saved_with_block(&self, bedrock: &str) -> bool {
        !self.bedrock_own.contains(bedrock)
    }

    /// Java's item for a Bedrock one, and what that rests on. `None` if nothing says.
    pub fn to_java(&self, blocks: &BlockTable, bedrock: &str) -> Option<(String, Quality)> {
        let id = bare(bedrock);
        if self.java.contains(id) {
            let same_name = matches!(
                (self.java_names.get(id), self.bedrock_names.get(id)),
                (Some(a), Some(b)) if a.eq_ignore_ascii_case(b)
            );
            let quality = if same_name {
                Quality::Proven
            } else {
                Quality::Likely
            };
            return Some((id.to_string(), quality));
        }
        // the item of a block that has another name in Java
        let pair = blocks
            .for_bedrock(bedrock)
            .filter(|p| p.verdict != Verdict::Doubtful)?;
        self.java.contains(&pair.java).then(|| {
            let quality = if pair.verdict == Verdict::Proven {
                Quality::Proven
            } else {
                Quality::Likely
            };
            (pair.java.clone(), quality)
        })
    }
}

/// Which block entity a Java block carries.
#[derive(Debug, Default, Clone)]
pub struct BlockEntityTypes {
    /// Java block -> its block entity, as the game's structures save them together.
    proven: HashMap<String, String>,
    /// Every block entity type the game has.
    ids: BTreeSet<String>,
    /// Where a double chest's `right` half is, seen from its `left` one: quarter turns
    /// clockwise from the way it faces, as every double chest of the game's structures has it.
    /// `None` if they show none, or do not agree.
    pub right_half_turns: Option<usize>,
}

impl BlockEntityTypes {
    pub fn from_jar(jar: &JavaJar) -> Self {
        let names: Vec<String> = jar
            .zip
            .names()
            .filter(|n| n.starts_with("data/minecraft/structure/") && n.ends_with(".nbt"))
            .cloned()
            .collect();
        // one structure's: its blocks with the entity each has, and how its double chests turn
        type Shown = (Vec<(String, String)>, BTreeSet<usize>);
        let each = kebitx_core::par::par_map(&names, |name| -> Option<Shown> {
            let mut proven = Vec::new();
            let mut turns: BTreeSet<usize> = BTreeSet::new();
            let root = jar
                .read(name)
                .and_then(|gz| gunzip(&gz, MAX_STRUCTURE_BYTES).ok())
                .and_then(|raw| read_compound_big(&raw).ok().map(|r| r.0))?;
            let palette: &[Nbt] = match (root.get("palette"), root.get("palettes")) {
                (Some(Nbt::List(p)), _) => p,
                (_, Some(Nbt::List(all))) => match all.first() {
                    Some(Nbt::List(p)) => p,
                    _ => &[],
                },
                _ => &[],
            };
            let Some(Nbt::List(blocks)) = root.get("blocks") else {
                return None;
            };
            // the halves of double chests, by their place
            let mut halves: HashMap<(i64, i64, i64), (bool, usize)> = HashMap::new();
            for block in blocks {
                let state = block
                    .get("state")
                    .and_then(Nbt::as_i64)
                    .and_then(|i| palette.get(usize::try_from(i).ok()?));
                let Some((_, Some(props))) = state.and_then(kebitx_world::java::palette_entry)
                else {
                    continue;
                };
                let left = match text(props, "type") {
                    Some("left") => true,
                    Some("right") => false,
                    _ => continue,
                };
                let facing =
                    text(props, "facing").and_then(|f| COMPASS.iter().position(|c| *c == f));
                let pos: Option<Vec<i64>> = match block.get("pos") {
                    Some(Nbt::List(p)) => p.iter().map(Nbt::as_i64).collect(),
                    _ => None,
                };
                if let (Some(facing), Some([x, y, z])) = (facing, pos.as_deref()) {
                    halves.insert((*x, *y, *z), (left, facing));
                }
            }
            for ((x, y, z), (left, facing)) in &halves {
                if !left {
                    continue;
                }
                for (step, (dx, dz)) in [(0, -1), (1, 0), (0, 1), (-1, 0)].into_iter().enumerate() {
                    if halves.get(&(x + dx, *y, z + dz)) == Some(&(false, *facing)) {
                        turns.insert((step + 4 - facing) % 4);
                    }
                }
            }
            for block in blocks {
                let (Some(tag), Some(state)) = (
                    block.get("nbt"),
                    block
                        .get("state")
                        .and_then(Nbt::as_i64)
                        .and_then(|i| palette.get(usize::try_from(i).ok()?)),
                ) else {
                    continue;
                };
                let (Some(entity), Some((block_name, _))) =
                    (text(tag, "id"), kebitx_world::java::palette_entry(state))
                else {
                    continue;
                };
                proven.push((bare(block_name).to_string(), bare(entity).to_string()));
            }
            Some((proven, turns))
        });
        let mut proven = HashMap::new();
        let mut turns: BTreeSet<usize> = BTreeSet::new();
        for (blocks, turned) in each.into_iter().flatten() {
            proven.extend(blocks);
            turns.extend(turned);
        }
        let ids = jar
            .read("net/minecraft/world/level/block/entity/BlockEntityTypeIds.class")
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
        let right_half_turns = match turns.into_iter().collect::<Vec<_>>().as_slice() {
            [one] => Some(*one),
            _ => None,
        };
        BlockEntityTypes {
            proven,
            ids,
            right_half_turns,
        }
    }

    /// Which half of a double chest a chest facing `facing` is, with its other half one step
    /// (`dx`, `dz`) away: `left`, `right`, or `None` if nothing the game showed says.
    pub fn chest_half(&self, facing: &str, dx: i64, dz: i64) -> Option<&'static str> {
        let turns = self.right_half_turns?;
        let facing = COMPASS.iter().position(|c| *c == facing)?;
        let toward = (direction_of(dx, dz)? + 4 - facing) % 4;
        if toward == turns {
            Some("left")
        } else if toward == (turns + 2) % 4 {
            Some("right")
        } else {
            None
        }
    }

    /// The block entity of a Java block, and what that rests on.
    pub fn for_block(&self, block: &str) -> Option<(String, Quality)> {
        if let Some(entity) = self.proven.get(block) {
            return Some((entity.clone(), Quality::Proven));
        }
        // the longest of the game's types that ends the block's name: `oak_hanging_sign` is a
        // `hanging_sign`, and not a `sign`
        self.ids
            .iter()
            .filter(|id| block == id.as_str() || block.ends_with(&format!("_{id}")))
            .max_by_key(|id| id.len())
            .map(|id| (id.clone(), Quality::Likely))
    }
}

/// What the block entities of a conversion became, counted by Bedrock's names.
#[derive(Debug, Default, Clone)]
pub struct HeldReport {
    /// Java's block entity -> how many written.
    pub written: BTreeMap<String, u64>,
    /// Bedrock's block entity -> how many written with some of what they held left out.
    pub partial: BTreeMap<String, u64>,
    /// Bedrock's block entity -> how many lost, because the block or its type has no pair.
    pub lost: BTreeMap<String, u64>,
    /// Written on a type that rests on its name only.
    pub inferred_type: u64,
    pub items_written: u64,
    /// Bedrock's item -> how many lost: no pair, or a numbered variant.
    pub items_lost: BTreeMap<String, u64>,
    /// Items written without what they carried (enchantments, a name, wear).
    pub item_data_lost: u64,
    /// Items whose pair rests on less than two kinds of evidence.
    pub items_likely: u64,
    /// Bedrock's loot table -> how many with no Java table of that name.
    pub loot_lost: BTreeMap<String, u64>,
    /// Signs whose colour or glow is not the default, which is not converted.
    pub sign_style_lost: u64,
    /// Signs with more lines than Java holds.
    pub sign_lines_lost: u64,
    /// Halves of double chests joined, and halves left single: their other half was not one
    /// step away beside them, or nothing the game showed says which half they are.
    pub chests_joined: u64,
    pub chests_left_single: u64,
}

impl HeldReport {
    /// With another's counts: of what was converted on another core.
    pub fn add(&mut self, other: HeldReport) {
        let HeldReport {
            written,
            partial,
            lost,
            inferred_type,
            items_written,
            items_lost,
            item_data_lost,
            items_likely,
            loot_lost,
            sign_style_lost,
            sign_lines_lost,
            chests_joined,
            chests_left_single,
        } = other;
        for (mine, more) in [
            (&mut self.written, written),
            (&mut self.partial, partial),
            (&mut self.lost, lost),
            (&mut self.items_lost, items_lost),
            (&mut self.loot_lost, loot_lost),
        ] {
            crate::beings::add_counts(mine, more);
        }
        self.inferred_type += inferred_type;
        self.items_written += items_written;
        self.item_data_lost += item_data_lost;
        self.items_likely += items_likely;
        self.sign_style_lost += sign_style_lost;
        self.sign_lines_lost += sign_lines_lost;
        self.chests_joined += chests_joined;
        self.chests_left_single += chests_left_single;
    }

    /// Is anything not there, or not as it was?
    pub fn lost_anything(&self) -> bool {
        !self.partial.is_empty()
            || !self.lost.is_empty()
            || !self.items_lost.is_empty()
            || self.item_data_lost > 0
            || !self.loot_lost.is_empty()
            || self.sign_style_lost > 0
            || self.sign_lines_lost > 0
            || self.chests_left_single > 0
    }
}

/// Everything needed to convert block entities.
pub struct Held<'a> {
    pub blocks: &'a BlockTable,
    pub items: &'a ItemTable,
    pub types: &'a BlockEntityTypes,
    /// Java's chest loot tables: `chests/simple_dungeon`.
    pub loot: &'a BTreeSet<String>,
    /// What rests on less is left out, as if it had no pair.
    pub only_proven: bool,
}

/// Java's loot tables, as `chests/simple_dungeon`.
pub fn java_loot_tables(jar: &JavaJar) -> BTreeSet<String> {
    jar.zip
        .names()
        .filter_map(|n| n.strip_prefix("data/minecraft/loot_table/"))
        .filter_map(|n| n.strip_suffix(".json"))
        .map(str::to_string)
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

impl Held<'_> {
    /// A Bedrock block entity on a Java block, as Java's. `None` if it cannot be.
    pub fn convert(&self, be: &Nbt, java_block: &str, report: &mut HeldReport) -> Option<Nbt> {
        let bedrock_id = text(be, "id").unwrap_or("?").to_string();
        let lose = |report: &mut HeldReport| {
            *report.lost.entry(bedrock_id.clone()).or_default() += 1;
        };
        let position: Option<Vec<i32>> = ["x", "y", "z"]
            .iter()
            .map(|k| {
                be.get(k)
                    .and_then(Nbt::as_i64)
                    .and_then(|v| i32::try_from(v).ok())
            })
            .collect();
        let (Some(position), true) = (position, java_block != "air") else {
            lose(report);
            return None;
        };
        let found = self
            .types
            .for_block(java_block)
            .filter(|(_, q)| !self.only_proven || *q == Quality::Proven);
        let Some((java_id, type_quality)) = found else {
            lose(report);
            return None;
        };
        let mut out = vec![
            ("id", Nbt::String(format!("minecraft:{java_id}"))),
            ("x", Nbt::Int(position[0])),
            ("y", Nbt::Int(position[1])),
            ("z", Nbt::Int(position[2])),
        ];
        let mut partial = false;
        if let Some(name) = text(be, "CustomName").filter(|n| !n.is_empty()) {
            out.push(("CustomName", Nbt::String(name.to_string())));
        }
        if let Some(Nbt::List(items)) = be.get("Items") {
            let converted = self.items(items, report, &mut partial);
            out.push(("Items", Nbt::List(converted)));
        }
        out.extend(self.loot_fields(be, report, &mut partial));
        if matches!(java_id.as_str(), "sign" | "hanging_sign") {
            for (bedrock_side, java_side) in
                [("FrontText", "front_text"), ("BackText", "back_text")]
            {
                let side = be.get(bedrock_side);
                out.push((java_side, sign_side(side, report, &mut partial)));
            }
            let waxed = be.get("IsWaxed").and_then(Nbt::as_i64).unwrap_or(0) != 0;
            out.push(("is_waxed", Nbt::Byte(i8::from(waxed))));
        }
        // anything else it held is not converted
        if let Nbt::Compound(fields) = be {
            if fields.keys().any(|k| !UNDERSTOOD.contains(&k.as_str())) {
                partial = true;
            }
        }
        if partial {
            *report.partial.entry(bedrock_id.clone()).or_default() += 1;
        }
        if type_quality != Quality::Proven {
            report.inferred_type += 1;
        }
        *report.written.entry(java_id).or_default() += 1;
        Some(compound(out))
    }

    /// A container's loot table, if Java has one of that name.
    pub(crate) fn loot_fields(
        &self,
        be: &Nbt,
        report: &mut HeldReport,
        partial: &mut bool,
    ) -> Vec<(&'static str, Nbt)> {
        let Some(table) = text(be, "LootTable") else {
            return Vec::new();
        };
        let name = table
            .strip_prefix("loot_tables/")
            .unwrap_or(table)
            .strip_suffix(".json")
            .unwrap_or(table);
        if !self.loot.contains(name) {
            *report.loot_lost.entry(table.to_string()).or_default() += 1;
            *partial = true;
            return Vec::new();
        }
        let mut out = vec![("LootTable", Nbt::String(format!("minecraft:{name}")))];
        if let Some(seed) = be.get("LootTableSeed").and_then(Nbt::as_i64) {
            out.push(("LootTableSeed", Nbt::Long(seed)));
        }
        out
    }

    /// One Bedrock item as Java's, with no slot. `None` if it is lost, which is counted.
    pub(crate) fn item_stack(&self, item: &Nbt, report: &mut HeldReport) -> Option<Nbt> {
        let name = text(item, "Name").unwrap_or("");
        let count = item.get("Count").and_then(Nbt::as_i64).unwrap_or(0);
        if name.is_empty() || count <= 0 {
            return None;
        }
        let damage = item.get("Damage").and_then(Nbt::as_i64).unwrap_or(0);
        let java = self
            .items
            .to_java(self.blocks, name)
            .filter(|_| damage == 0);
        let unproven = java
            .as_ref()
            .is_some_and(|(_, q)| self.only_proven && *q != Quality::Proven);
        let Some((java_id, quality)) = java.filter(|_| !unproven) else {
            let key = if damage != 0 {
                format!("{name} (variant {damage})")
            } else if unproven {
                format!("{name} (rests on less)")
            } else {
                name.to_string()
            };
            *report.items_lost.entry(key).or_default() += 1;
            return None;
        };
        if matches!(item.get("tag"), Some(Nbt::Compound(m)) if !m.is_empty()) {
            report.item_data_lost += 1;
        }
        if quality != Quality::Proven {
            report.items_likely += 1;
        }
        report.items_written += 1;
        Some(compound(vec![
            ("id", Nbt::String(format!("minecraft:{java_id}"))),
            ("count", Nbt::Int(count as i32)),
        ]))
    }

    /// A container's items as Java's, in their slots.
    pub(crate) fn items(
        &self,
        items: &[Nbt],
        report: &mut HeldReport,
        partial: &mut bool,
    ) -> Vec<Nbt> {
        let mut out = Vec::new();
        for item in items {
            let name = text(item, "Name").unwrap_or("");
            let count = item.get("Count").and_then(Nbt::as_i64).unwrap_or(0);
            if name.is_empty() || count <= 0 {
                continue; // an empty slot
            }
            let data_before = report.item_data_lost;
            let Some(Nbt::Compound(mut stack)) = self.item_stack(item, report) else {
                *partial = true;
                continue;
            };
            if report.item_data_lost > data_before {
                *partial = true;
            }
            let slot = item.get("Slot").and_then(Nbt::as_i64).unwrap_or(0);
            stack.insert("Slot".to_string(), Nbt::Byte(slot as i8));
            out.push(Nbt::Compound(stack));
        }
        out
    }
}

/// One side of a sign, as Java writes it.
fn sign_side(side: Option<&Nbt>, report: &mut HeldReport, partial: &mut bool) -> Nbt {
    let raw = side.and_then(|s| text(s, "Text")).unwrap_or("");
    let mut lines: Vec<&str> = raw.split('\n').collect();
    if lines.len() > SIGN_LINES {
        report.sign_lines_lost += 1;
        *partial = true;
        lines.truncate(SIGN_LINES);
    }
    lines.resize(SIGN_LINES, "");
    if let Some(side) = side {
        let color = side.get("SignTextColor").and_then(Nbt::as_i64);
        let glow = side
            .get("IgnoreLighting")
            .and_then(Nbt::as_i64)
            .unwrap_or(0);
        if color.is_some_and(|c| c != SIGN_DEFAULT_COLOR) || glow != 0 {
            report.sign_style_lost += 1;
            *partial = true;
        }
        if let Nbt::Compound(fields) = side {
            if fields
                .keys()
                .any(|k| !SIGN_SIDE_UNDERSTOOD.contains(&k.as_str()))
            {
                *partial = true;
            }
        }
    }
    let messages = lines
        .iter()
        .map(|line| compound(vec![("text", Nbt::String(line.to_string()))]))
        .collect();
    compound(vec![
        ("messages", Nbt::List(messages)),
        ("color", Nbt::String("black".to_string())),
        ("has_glowing_text", Nbt::Byte(0)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{build, Side};

    fn blocks() -> BlockTable {
        let side = |ids: &[&str]| {
            let mut s = Side::default();
            for id in ids {
                s.ids.insert(id.to_string());
                s.names.insert(id.to_string(), format!("name {id}"));
                s.pictures.insert(id.to_string(), [1].into());
            }
            s
        };
        build(&side(&["chest", "oak_sign"]), &side(&["chest", "oak_sign"]))
    }
    fn items() -> ItemTable {
        ItemTable {
            bedrock_own: BTreeSet::new(),
            java: ["stick", "chest", "diamond_sword"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            java_names: [("stick", "Stick"), ("diamond_sword", "Diamond Sword")]
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            bedrock_names: [("stick", "Stick"), ("diamond_sword", "Sword of Diamond")]
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        }
    }
    fn types() -> BlockEntityTypes {
        BlockEntityTypes {
            proven: [("chest", "chest"), ("oak_wall_sign", "sign")]
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            ids: ["chest", "sign", "hanging_sign", "banner"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            right_half_turns: Some(1),
        }
    }
    fn nbt(fields: Vec<(&str, Nbt)>) -> Nbt {
        compound(fields)
    }
    fn item(name: &str, count: i8, damage: i16, slot: i8) -> Nbt {
        nbt(vec![
            ("Name", Nbt::String(name.to_string())),
            ("Count", Nbt::Byte(count)),
            ("Damage", Nbt::Short(damage)),
            ("Slot", Nbt::Byte(slot)),
        ])
    }

    #[test]
    fn a_block_entity_type_is_proven_or_rests_on_its_name() {
        let t = types();
        assert_eq!(
            t.for_block("chest"),
            Some(("chest".to_string(), Quality::Proven))
        );
        assert_eq!(
            t.for_block("oak_wall_sign"),
            Some(("sign".to_string(), Quality::Proven))
        );
        // the longest that ends its name
        assert_eq!(
            t.for_block("oak_hanging_sign"),
            Some(("hanging_sign".to_string(), Quality::Likely))
        );
        assert_eq!(
            t.for_block("white_banner"),
            Some(("banner".to_string(), Quality::Likely))
        );
        assert_eq!(t.for_block("stone"), None);
    }

    #[test]
    fn which_half_of_a_double_chest() {
        let t = types();
        // facing north, the right half is clockwise: east
        assert_eq!(t.chest_half("north", 1, 0), Some("left"));
        assert_eq!(t.chest_half("north", -1, 0), Some("right"));
        assert_eq!(t.chest_half("east", 0, 1), Some("left"));
        assert_eq!(t.chest_half("west", 0, 1), Some("right"));
        // in front or behind, or not beside it: nothing says
        assert_eq!(t.chest_half("north", 0, -1), None);
        assert_eq!(t.chest_half("north", 2, 0), None);
        let unknown = BlockEntityTypes::default();
        assert_eq!(unknown.chest_half("north", 1, 0), None);
    }

    #[test]
    fn items_rest_on_their_evidence() {
        let (b, i) = (blocks(), items());
        assert_eq!(
            i.to_java(&b, "minecraft:stick"),
            Some(("stick".to_string(), Quality::Proven))
        );
        // the same identifier, and another English name
        assert_eq!(
            i.to_java(&b, "minecraft:diamond_sword").map(|x| x.1),
            Some(Quality::Likely)
        );
        assert_eq!(i.to_java(&b, "minecraft:nothing"), None);
    }

    #[test]
    fn a_chest_keeps_what_has_a_pair_and_says_what_it_lost() {
        let (b, i, t) = (blocks(), items(), types());
        let loot: BTreeSet<String> = ["chests/simple_dungeon".to_string()].into();
        let held = Held {
            blocks: &b,
            items: &i,
            types: &t,
            loot: &loot,
            only_proven: false,
        };
        let chest = nbt(vec![
            ("id", Nbt::String("Chest".to_string())),
            ("x", Nbt::Int(1)),
            ("y", Nbt::Int(2)),
            ("z", Nbt::Int(3)),
            (
                "Items",
                Nbt::List(vec![
                    item("minecraft:stick", 5, 0, 0),
                    item("", 0, 0, 1),
                    item("minecraft:wool", 1, 14, 2),
                    item("minecraft:nothing", 1, 0, 3),
                ]),
            ),
            (
                "LootTable",
                Nbt::String("loot_tables/chests/simple_dungeon.json".to_string()),
            ),
            ("LootTableSeed", Nbt::Int(7)),
        ]);
        let mut r = HeldReport::default();
        let java = held.convert(&chest, "chest", &mut r).unwrap();
        assert_eq!(
            java.get("id"),
            Some(&Nbt::String("minecraft:chest".to_string()))
        );
        assert_eq!(java.get("x"), Some(&Nbt::Int(1)));
        let Some(Nbt::List(items)) = java.get("Items") else {
            panic!("items")
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].get("count"), Some(&Nbt::Int(5)));
        assert_eq!(
            java.get("LootTable"),
            Some(&Nbt::String("minecraft:chests/simple_dungeon".to_string()))
        );
        assert_eq!(java.get("LootTableSeed"), Some(&Nbt::Long(7)));
        assert_eq!(r.items_written, 1);
        assert_eq!(r.items_lost["minecraft:wool (variant 14)"], 1);
        assert_eq!(r.items_lost["minecraft:nothing"], 1);
        assert_eq!(r.partial["Chest"], 1);
        assert!(r.lost_anything());
    }

    #[test]
    fn only_what_is_proven_when_asked() {
        let (b, i, t) = (blocks(), items(), types());
        let loot = BTreeSet::new();
        let held = Held {
            blocks: &b,
            items: &i,
            types: &t,
            loot: &loot,
            only_proven: true,
        };
        let mut r = HeldReport::default();
        // an item that rests on less is lost, and said why
        assert!(held
            .item_stack(&item("minecraft:diamond_sword", 1, 0, 0), &mut r)
            .is_none());
        assert_eq!(r.items_lost["minecraft:diamond_sword (rests on less)"], 1);
        assert!(held
            .item_stack(&item("minecraft:stick", 1, 0, 0), &mut r)
            .is_some());
        // a block entity type resting on its name only is no type
        let banner = nbt(vec![
            ("id", Nbt::String("Banner".to_string())),
            ("x", Nbt::Int(0)),
            ("y", Nbt::Int(0)),
            ("z", Nbt::Int(0)),
        ]);
        assert!(held.convert(&banner, "white_banner", &mut r).is_none());
        assert_eq!(r.lost["Banner"], 1);
    }

    #[test]
    fn a_sign_keeps_its_text_and_says_what_style_it_lost() {
        let (b, i, t) = (blocks(), items(), types());
        let loot = BTreeSet::new();
        let held = Held {
            blocks: &b,
            items: &i,
            types: &t,
            loot: &loot,
            only_proven: false,
        };
        let side = |text: &str, color: i32| {
            nbt(vec![
                ("Text", Nbt::String(text.to_string())),
                ("SignTextColor", Nbt::Int(color)),
                ("IgnoreLighting", Nbt::Byte(0)),
            ])
        };
        let sign = nbt(vec![
            ("id", Nbt::String("Sign".to_string())),
            ("x", Nbt::Int(0)),
            ("y", Nbt::Int(0)),
            ("z", Nbt::Int(0)),
            ("FrontText", side("hola\nmundo", -16_777_216)),
            ("BackText", side("", -65_536)),
            ("IsWaxed", Nbt::Byte(1)),
        ]);
        let mut r = HeldReport::default();
        let java = held.convert(&sign, "oak_wall_sign", &mut r).unwrap();
        let messages = java
            .get("front_text")
            .and_then(|f| f.get("messages"))
            .cloned();
        let Some(Nbt::List(lines)) = messages else {
            panic!("messages")
        };
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[1].get("text"),
            Some(&Nbt::String("mundo".to_string()))
        );
        assert_eq!(java.get("is_waxed"), Some(&Nbt::Byte(1)));
        assert_eq!(r.sign_style_lost, 1, "the back was dyed");
        // on a block that is air, nothing is written, and it is said
        assert!(held.convert(&sign, "air", &mut r).is_none());
        assert_eq!(r.lost["Sign"], 1);
    }
}

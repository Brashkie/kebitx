//! A Bedrock world's terrain, written as a new Java world, block by block.
//!
//! The source is only read, and the result goes to a folder that must not exist yet: a world
//! is never written over. Each block goes through the block table and the states learned
//! ([`crate::states`]), and says what that rests on. What has no pair is not guessed: it is
//! left as air and counted. What was written is read back with the world reader, which shares
//! no code with this, and compared with what should be there.
//!
//! What is written follows a world saved by the game itself: its chunks, its palettes in their
//! three forms, its `level.dat` and `world_gen_settings.dat`. What blocks hold goes through
//! [`crate::held`]: items, loot tables and signs; entities through [`crate::beings`]. Water inside a Bedrock block is
//! Java's `waterlogged=true` where the Java block has it; if the game's own structures have not
//! proven that, the block says it rests on less. This is terrain only: chests lose what they hold, and entities, biomes and
//! what is inside a block (the water of a waterlogged one) are not converted.

use crate::beings::{BeingsReport, EntityTable};
use crate::blocks::{BlockTable, Verdict};
use crate::held::{Held, HeldReport};
use crate::states::{BlockState, Kind, StateTable};
use crate::whole::{Go, Stage};
use kebitx_core::codec::{crc32, deflate, zlib_compress};
use kebitx_core::nbt::{write_compound_big, Nbt};
use kebitx_core::par::par_map;
use kebitx_world::bedrock::{scan_parts, Layer};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

const SECTION_BLOCKS: usize = 4096;
const SECTOR: usize = 4096;
/// A chunk in a region file can take at most this many sectors; beyond, it has a file of its own.
const MAX_SECTORS: usize = 255;
/// What marks a chunk as kept in a file of its own, next to how it is compressed.
const EXTERNAL: u8 = 0x80;
const ZLIB: u8 = 2;
const AIR: &str = "minecraft:air";
/// What `level.dat` calls `version`, in a world the game saved.
const ANVIL_VERSION: i32 = 19133;
/// The packs a new world of 26.3 leaves off.
const DISABLED_PACKS: &[&str] = &[
    "minecart_improvements",
    "redstone_experiments",
    "trade_rebalance",
];

/// How much a block's conversion can be trusted, the least first being the worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quality {
    /// The block and every state, proven.
    Proven,
    /// All said, with something resting on one kind of evidence.
    Likely,
    /// The right block, with a state nothing translates: Java gets its default.
    Partial,
    /// No pair: left as air.
    NoPair,
    /// Air, which is air.
    Air,
}

/// A Bedrock block and its states, as Java's. Pure.
pub fn to_java(
    table: &BlockTable,
    states: &StateTable,
    text: &str,
) -> (BlockState, Quality, Vec<String>) {
    let air = || BlockState {
        block: "air".to_string(),
        props: BTreeMap::new(),
    };
    let state = BlockState::from_counted(text);
    if matches!(state.block.as_str(), "air" | "cave_air" | "void_air") {
        return (air(), Quality::Air, Vec::new());
    }
    let id = text.split('|').next().unwrap_or(text);
    let pair = table.for_bedrock(id);
    let (block, mut quality, mut props) = match pair {
        Some(pair) if pair.verdict == Verdict::Proven => {
            (pair.java.clone(), Quality::Proven, BTreeMap::new())
        }
        Some(pair) if pair.verdict == Verdict::Likely => {
            (pair.java.clone(), Quality::Likely, BTreeMap::new())
        }
        other => {
            let found = match other {
                Some(doubtful) => same_signal(states, &doubtful.java, &state),
                None => one_of_two(table, states, &state.block),
            };
            match found {
                Some((block, prop, value)) => {
                    (block, Quality::Likely, BTreeMap::from([(prop, value)]))
                }
                None => return (air(), Quality::NoPair, Vec::new()),
            }
        }
    };
    if let Some(java) = states.exact_java(&state) {
        return (java.clone(), quality, Vec::new());
    }
    let settled = !props.is_empty();
    // a block Java has in one form only
    let plain = states.java.get(&block).is_some_and(BTreeMap::is_empty);
    let mut dropped = Vec::new();
    for (s, v) in &state.props {
        // a switch that is off, on a block that in Java has none: nothing of it is lost
        if plain && v == "0" && s.ends_with("_bit") {
            continue;
        }
        // a double slab is in both halves: which one it says means nothing
        if props.get("type").is_some_and(|t| t == "double")
            && matches!(s.as_str(), "minecraft:vertical_half" | "top_slot_bit")
        {
            continue;
        }
        // what the identifier said already, or the signal
        if settled && props.values().any(|there| there == v) {
            continue;
        }
        match states.translate(&block, s, v) {
            // the identifier decides over a state
            Some((p, ..)) if settled && props.contains_key(&p) => {}
            Some((p, value, kind)) => {
                props.insert(p, value);
                if kind != Kind::Game {
                    quality = quality.max(Quality::Likely);
                }
            }
            None => dropped.push(s.clone()),
        }
    }
    if !dropped.is_empty() {
        quality = Quality::Partial;
    }
    (BlockState { block, props }, quality, dropped)
}

/// Bedrock has two blocks where Java has one with a property, and says which in their names:
/// `lit_redstone_lamp`, `unpowered_repeater`, `oak_double_slab`. The Java block, its property and
/// the value, if Java's block does have them.
fn one_of_two(
    table: &BlockTable,
    states: &StateTable,
    bedrock: &str,
) -> Option<(String, String, String)> {
    let before = [
        ("unlit_", "lit", "false"),
        ("lit_", "lit", "true"),
        ("unpowered_", "powered", "false"),
        ("powered_", "powered", "true"),
    ];
    let (base, prop, value) = before
        .into_iter()
        .find_map(|(prefix, prop, value)| {
            Some((bedrock.strip_prefix(prefix)?.to_string(), prop, value))
        })
        .or_else(|| {
            let slab = bedrock.strip_suffix("_double_slab")?;
            Some((format!("{slab}_slab"), "type", "double"))
        })?;
    let java = match table.for_bedrock(&format!("minecraft:{base}")) {
        Some(pair) if pair.verdict != Verdict::Doubtful => pair.java.clone(),
        Some(_) => return None,
        None => base,
    };
    let values = states.java.get(&java)?.get(prop)?;
    values
        .contains(value)
        .then(|| (java, prop.to_string(), value.to_string()))
}

/// The same identifier with another name and another picture may be two blocks. It is one if both
/// carry a signal: one state on Bedrock's side, with a number, and one property on Java's with
/// the sixteen a signal has.
fn same_signal(
    states: &StateTable,
    java: &str,
    bedrock: &BlockState,
) -> Option<(String, String, String)> {
    let (_, value) = bedrock
        .props
        .iter()
        .next()
        .filter(|_| bedrock.block == java && bedrock.props.len() == 1)?;
    let mut signals = states.java.get(java)?.iter().filter(|(_, values)| {
        values.len() == 16 && (0..16).all(|n| values.contains(&n.to_string()))
    });
    let (prop, values) = signals.next()?;
    (signals.next().is_none() && values.contains(value))
        .then(|| (java.to_string(), prop.clone(), value.clone()))
}

/// The same block with water inside it: `waterlogged=true` if Java's block is known to have it.
/// `None` if that is not known here.
pub fn with_water(
    states: &StateTable,
    dry: &BlockState,
    quality: Quality,
    proven: bool,
) -> Option<(BlockState, Quality)> {
    let props = states.java.get(&dry.block)?;
    if !props.get("waterlogged")?.contains("true") {
        return None;
    }
    let mut wet = dry.clone();
    wet.props
        .insert("waterlogged".to_string(), "true".to_string());
    let quality = if proven || quality != Quality::Proven {
        quality
    } else {
        Quality::Likely
    };
    Some((wet, quality))
}

/// Java's form of a state, and the text the world reader gives for it. With no properties it is
/// its name alone; [`section_nbt`] wraps it when a palette needs that.
pub(crate) fn java_palette_entry(state: &BlockState) -> (Nbt, String) {
    let id = format!("minecraft:{}", state.block);
    let list: Vec<String> = state
        .props
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    let text = format!("{id}|{}", list.join(","));
    if state.props.is_empty() {
        return (Nbt::String(id), text);
    }
    let props = state
        .props
        .iter()
        .map(|(k, v)| (k.clone(), Nbt::String(v.clone())))
        .collect();
    let entry = BTreeMap::from([
        ("id".to_string(), Nbt::String(id)),
        ("properties".to_string(), Nbt::Compound(props)),
    ]);
    (Nbt::Compound(entry), text)
}

/// One part of a chunk, ready to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Numbers in the conversion's list of Java states.
    palette: Vec<u32>,
    /// Packed as Java packs them; none if the palette has only one entry.
    data: Vec<i64>,
}

/// Java's way: never fewer than 4 bits an index, and none crossing from one long to the next.
fn bits_for(palette: usize) -> usize {
    ((usize::BITS - palette.saturating_sub(1).leading_zeros()) as usize).max(4)
}

impl Section {
    /// `blocks` in Java's order: `y * 256 + z * 16 + x`. Holds at most 4096 different.
    pub fn pack(blocks: &[u32]) -> Section {
        let mut palette: Vec<u32> = Vec::new();
        let mut numbers: HashMap<u32, u16> = HashMap::new();
        let indices: Vec<u16> = blocks
            .iter()
            .map(|block| {
                *numbers.entry(*block).or_insert_with(|| {
                    palette.push(*block);
                    (palette.len() - 1) as u16
                })
            })
            .collect();
        Section {
            data: Self::packed(palette.len(), &indices),
            palette,
        }
    }

    /// The places in a list of `count` things, which are still to be said.
    fn from_indices(count: usize, indices: &[u16]) -> Section {
        Section {
            palette: (0..count as u32).collect(),
            data: Self::packed(count, indices),
        }
    }

    fn packed(count: usize, indices: &[u16]) -> Vec<i64> {
        if count <= 1 {
            return Vec::new();
        }
        let bits = bits_for(count);
        indices
            .chunks(64 / bits)
            .map(|chunk| {
                let word = chunk
                    .iter()
                    .rev()
                    .fold(0u64, |word, index| (word << bits) | u64::from(*index));
                word as i64
            })
            .collect()
    }

    /// The same blocks with what each thing of the list is. Two may be the same one now: then the
    /// list is made again, still in the order its things first come.
    fn renumbered(self, numbers: &[u32]) -> Section {
        let mut palette: Vec<u32> = Vec::with_capacity(numbers.len());
        let places: Vec<u16> = numbers
            .iter()
            .map(|number| {
                let there = palette.iter().position(|n| n == number);
                there.unwrap_or_else(|| {
                    palette.push(*number);
                    palette.len() - 1
                }) as u16
            })
            .collect();
        if palette.len() == numbers.len() {
            return Section {
                palette,
                data: self.data,
            };
        }
        let indices: Vec<u16> = self.each(|place| places[place]);
        Section {
            data: Self::packed(palette.len(), &indices),
            palette,
        }
    }

    /// Something for every block in Java's order, from its place in the list.
    fn each<T: Copy>(&self, what: impl Fn(usize) -> T) -> Vec<T> {
        if self.data.is_empty() {
            return vec![what(0); SECTION_BLOCKS];
        }
        let bits = bits_for(self.palette.len());
        let mask = (1u64 << bits) - 1;
        let mut out = Vec::with_capacity(SECTION_BLOCKS + 64);
        for word in &self.data {
            let mut word = *word as u64;
            for _ in 0..64 / bits {
                // past the last block the word has nothing, which is the list's first
                out.push(what((word & mask) as usize));
                word >>= bits;
            }
        }
        out.truncate(SECTION_BLOCKS);
        out
    }

    /// Every number, in Java's order.
    fn unpacked(&self) -> Vec<u32> {
        self.each(|place| self.palette[place])
    }

    /// The number at a place in Java's order.
    fn at(&self, i: usize) -> u32 {
        if self.data.is_empty() {
            return self.palette[0];
        }
        let bits = bits_for(self.palette.len());
        let per_long = 64 / bits;
        let word = self.data[i / per_long] as u64;
        let index = (word >> ((i % per_long) * bits)) & ((1u64 << bits) - 1);
        self.palette[index as usize]
    }
}

/// Bedrock keeps a part's blocks by `x * 256 + z * 16 + y`, and Java by `y * 256 + z * 16 + x`.
pub fn java_index(bedrock_index: usize) -> usize {
    let (x, z, y) = (
        bedrock_index >> 8,
        (bedrock_index >> 4) & 15,
        bedrock_index & 15,
    );
    y * 256 + z * 16 + x
}

fn section_nbt(y: i8, section: &Section, entries: &[(Nbt, String)]) -> Nbt {
    let palette: Vec<Nbt> = section
        .palette
        .iter()
        .map(|n| entries[*n as usize].0.clone())
        .collect();
    // a list holds one type of thing: beside one with properties, a name goes wrapped
    let mixed = palette.iter().any(|e| matches!(e, Nbt::Compound(_)));
    let palette = palette
        .into_iter()
        .map(|e| match e {
            Nbt::String(_) if mixed => Nbt::Compound(BTreeMap::from([(String::new(), e)])),
            other => other,
        })
        .collect();
    let mut states = BTreeMap::from([("palette".to_string(), Nbt::List(palette))]);
    if !section.data.is_empty() {
        states.insert("data".to_string(), Nbt::LongArray(section.data.clone()));
    }
    let biomes = BTreeMap::from([(
        "palette".to_string(),
        Nbt::List(vec![Nbt::String("minecraft:plains".to_string())]),
    )]);
    Nbt::Compound(BTreeMap::from([
        ("Y".to_string(), Nbt::Byte(y)),
        ("block_states".to_string(), Nbt::Compound(states)),
        ("biomes".to_string(), Nbt::Compound(biomes)),
    ]))
}

/// A part with nothing in it: a chunk the game saves has them all.
fn empty_section_nbt(y: i8) -> Nbt {
    let one = |name: &str| {
        Nbt::Compound(BTreeMap::from([(
            "palette".to_string(),
            Nbt::List(vec![Nbt::String(name.to_string())]),
        )]))
    };
    Nbt::Compound(BTreeMap::from([
        ("Y".to_string(), Nbt::Byte(y)),
        ("block_states".to_string(), one(AIR)),
        ("biomes".to_string(), one("minecraft:plains")),
    ]))
}

fn chunk_nbt(
    (x, z): (i32, i32),
    (min_section, section_count): (i32, i32),
    data_version: i32,
    sections: &[(i8, Section)],
    entries: &[(Nbt, String)],
    held: &[Nbt],
) -> Nbt {
    let empty = || Nbt::List(Vec::new());
    // from the lowest up, with any that are not there as empty ones
    let mut list = Vec::new();
    for y in min_section..min_section + section_count {
        let y = y as i8;
        list.push(match sections.iter().find(|(sy, _)| *sy == y) {
            Some((_, section)) => section_nbt(y, section, entries),
            None => empty_section_nbt(y),
        });
    }
    // what Bedrock has outside that height, in its place, for the report to count
    for (y, section) in sections {
        let y32 = i32::from(*y);
        if y32 < min_section || y32 >= min_section + section_count {
            list.push(section_nbt(*y, section, entries));
        }
    }
    Nbt::Compound(BTreeMap::from([
        ("DataVersion".to_string(), Nbt::Int(data_version)),
        ("xPos".to_string(), Nbt::Int(x)),
        ("zPos".to_string(), Nbt::Int(z)),
        ("yPos".to_string(), Nbt::Int(min_section)),
        (
            "Status".to_string(),
            Nbt::String("minecraft:full".to_string()),
        ),
        ("LastUpdate".to_string(), Nbt::Long(0)),
        ("InhabitedTime".to_string(), Nbt::Long(0)),
        // the game works out the light of what it did not light itself
        ("isLightOn".to_string(), Nbt::Byte(0)),
        ("sections".to_string(), Nbt::List(list)),
        ("block_entities".to_string(), Nbt::List(held.to_vec())),
        ("block_ticks".to_string(), empty()),
        ("fluid_ticks".to_string(), empty()),
        ("PostProcessing".to_string(), empty()),
        ("Heightmaps".to_string(), Nbt::Compound(BTreeMap::new())),
        (
            "structures".to_string(),
            Nbt::Compound(BTreeMap::from([
                ("References".to_string(), Nbt::Compound(BTreeMap::new())),
                ("starts".to_string(), Nbt::Compound(BTreeMap::new())),
            ])),
        ),
    ]))
}

/// A dimension and a place in it, or of a part.
type Place4 = (i32, i32, i32, i32);

/// Region -> chunk -> the block entities written in it.
type HeldByRegion = BTreeMap<(i32, i32), BTreeMap<(i32, i32), Vec<Nbt>>>;

type RegionChunks = BTreeMap<(i32, i32), Vec<(i8, Section)>>;

/// A whole region file, and the chunks too large for it, each with its own name.
#[allow(clippy::type_complexity)]
fn region_bytes(
    chunks: &RegionChunks,
    height: (i32, i32),
    data_version: i32,
    entries: &[(Nbt, String)],
    held: &BTreeMap<(i32, i32), Vec<Nbt>>,
) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let built = chunks.iter().map(|((x, z), sections)| {
        let here = held.get(&(*x, *z)).map(Vec::as_slice).unwrap_or(&[]);
        let nbt = chunk_nbt((*x, *z), height, data_version, sections, entries, here);
        ((*x, *z), nbt)
    });
    pack_region(built)
}

/// Chunks already built, as one region file and the chunks too large for it.
fn pack_region(
    chunks: impl Iterator<Item = ((i32, i32), Nbt)>,
) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let mut table = vec![0u8; SECTOR * 2];
    let mut body: Vec<u8> = Vec::new();
    let mut outside = Vec::new();
    for ((x, z), nbt) in chunks {
        let compressed = zlib_compress(&write_compound_big(&nbt));
        let offset = 2 + body.len() / SECTOR;
        let needed = (compressed.len() + 5).div_ceil(SECTOR);
        let sectors = if needed > MAX_SECTORS {
            body.extend_from_slice(&1u32.to_be_bytes());
            body.push(ZLIB | EXTERNAL);
            outside.push((format!("c.{x}.{z}.mcc"), compressed));
            1
        } else {
            body.extend_from_slice(&(compressed.len() as u32 + 1).to_be_bytes());
            body.push(ZLIB);
            body.extend_from_slice(&compressed);
            needed
        };
        body.resize(body.len().div_ceil(SECTOR) * SECTOR, 0);
        let index = (x.rem_euclid(32) + z.rem_euclid(32) * 32) as usize * 4;
        let entry = ((offset as u32) << 8) | sectors as u32;
        table[index..index + 4].copy_from_slice(&entry.to_be_bytes());
    }
    table.extend_from_slice(&body);
    (table, outside)
}

fn gzip(raw: &[u8]) -> Vec<u8> {
    let mut gz = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    gz.extend(deflate(raw));
    gz.extend(crc32(raw).to_le_bytes());
    gz.extend((raw.len() as u32).to_le_bytes());
    gz
}

fn compound(fields: Vec<(&str, Nbt)>) -> Nbt {
    Nbt::Compound(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn text_list(items: &[&str]) -> Nbt {
    Nbt::List(items.iter().map(|s| Nbt::String(s.to_string())).collect())
}

/// What the new world says of itself.
#[derive(Debug, Clone)]
pub struct WorldInfo {
    pub name: String,
    pub data_version: i32,
    pub version: String,
    pub seed: i64,
    /// Where a new player appears.
    pub spawn: [i32; 3],
}

/// The same fields as a `level.dat` the game saved, but for what is that player's or that
/// session's. Creative, with commands: this is a world to look at.
fn level_dat(info: &WorldInfo) -> Vec<u8> {
    let data = compound(vec![
        (
            "DataPacks",
            compound(vec![
                ("Disabled", text_list(DISABLED_PACKS)),
                ("Enabled", text_list(&["vanilla"])),
            ]),
        ),
        ("DataVersion", Nbt::Int(info.data_version)),
        ("GameType", Nbt::Int(1)),
        ("LastPlayed", Nbt::Long(0)),
        ("LevelName", Nbt::String(info.name.clone())),
        ("ServerBrands", text_list(&["vanilla"])),
        ("Time", Nbt::Long(0)),
        (
            "Version",
            compound(vec![
                ("Id", Nbt::Int(info.data_version)),
                ("Name", Nbt::String(info.version.clone())),
                ("Series", Nbt::String("main".to_string())),
                ("Snapshot", Nbt::Byte(0)),
            ]),
        ),
        ("WasModded", Nbt::Byte(0)),
        ("allowCommands", Nbt::Byte(1)),
        (
            "difficulty_settings",
            compound(vec![
                ("difficulty", Nbt::String("normal".to_string())),
                ("hardcore", Nbt::Byte(0)),
                ("locked", Nbt::Byte(0)),
            ]),
        ),
        ("initialized", Nbt::Byte(1)),
        (
            "spawn",
            compound(vec![
                ("dimension", Nbt::String("minecraft:overworld".to_string())),
                ("pitch", Nbt::Float(0.0)),
                ("pos", Nbt::IntArray(info.spawn.to_vec())),
                ("yaw", Nbt::Float(0.0)),
            ]),
        ),
        ("version", Nbt::Int(ANVIL_VERSION)),
        (
            "version_history",
            Nbt::List(vec![Nbt::Int(info.data_version)]),
        ),
    ]);
    gzip(&write_compound_big(&compound(vec![("Data", data)])))
}

/// How it would generate what is beyond the converted chunks: as any new world of the game.
fn world_gen_settings(info: &WorldInfo) -> Vec<u8> {
    let dimension = |kind: &str, settings: &str, source: Nbt| {
        compound(vec![
            (
                "generator",
                compound(vec![
                    ("biome_source", source),
                    ("settings", Nbt::String(settings.to_string())),
                    ("type", Nbt::String("minecraft:noise".to_string())),
                ]),
            ),
            ("type", Nbt::String(kind.to_string())),
        ])
    };
    let noise = |preset: &str| {
        compound(vec![
            ("preset", Nbt::String(preset.to_string())),
            ("type", Nbt::String("minecraft:multi_noise".to_string())),
        ])
    };
    let dimensions = compound(vec![
        (
            "minecraft:overworld",
            dimension(
                "minecraft:overworld",
                "minecraft:overworld",
                noise("minecraft:overworld"),
            ),
        ),
        (
            "minecraft:the_end",
            dimension(
                "minecraft:the_end",
                "minecraft:end",
                compound(vec![("type", Nbt::String("minecraft:the_end".to_string()))]),
            ),
        ),
        (
            "minecraft:the_nether",
            dimension(
                "minecraft:the_nether",
                "minecraft:nether",
                noise("minecraft:nether"),
            ),
        ),
    ]);
    let data = compound(vec![
        ("bonus_chest", Nbt::Byte(0)),
        ("dimensions", dimensions),
        ("generate_structures", Nbt::Byte(1)),
        ("seed", Nbt::Long(info.seed)),
    ]);
    gzip(&write_compound_big(&compound(vec![
        ("DataVersion", Nbt::Int(info.data_version)),
        ("data", data),
    ])))
}

/// Where a dimension goes, its lowest part and how many. Others are not known to exist in Java.
fn dimension_of(dim: i32) -> Option<(&'static str, (i32, i32))> {
    match dim {
        0 => Some(("overworld", (-4, 24))),
        1 => Some(("the_nether", (0, 16))),
        2 => Some(("the_end", (0, 16))),
        _ => None,
    }
}

/// What a conversion did, counted by the block.
#[derive(Debug, Default)]
pub struct Converted {
    pub proven: u64,
    pub likely: u64,
    pub partial: u64,
    pub no_pair: u64,
    pub air: u64,
    /// Bedrock's state -> how many blocks lost it.
    pub dropped: BTreeMap<String, u64>,
    /// Bedrock's block -> how many were left as air.
    pub missing: BTreeMap<String, u64>,
    pub chunks: u64,
    pub sections: u64,
    pub regions: u64,
    /// Blocks with water inside, written as `waterlogged=true`.
    pub waterlogged: u64,
    /// Java's block that had water inside it in Bedrock, for which no `waterlogged` is known here
    /// (not that Java has none: what is known of its properties comes from what draws them and
    /// from its structures), and how many.
    pub water_not_held: BTreeMap<String, u64>,
    /// What else was inside a block, which Java has no place for, and how many.
    pub inside_lost: BTreeMap<String, u64>,
    /// What blocks held: items, loot tables, signs.
    pub held: HeldReport,
    /// Block entities written, and as many read back with the world reader.
    pub held_read_back: u64,
    /// What the entities became.
    pub beings: BeingsReport,
    /// Entities written, and as many read back.
    pub beings_read_back: u64,
    /// Blocks with water inside that were left dry: the game's structures have not proven
    /// that water, and only what is proven was asked for.
    pub water_left_unproven: u64,
    /// What blocks hold, and entities, not converted because that was asked for.
    pub held_skipped: u64,
    pub beings_skipped: u64,
    /// Parts in a dimension Java does not have.
    pub other_dimensions: u64,
    /// Blocks read back and compared.
    pub verified: u64,
    /// Blocks that are not what they should be, and parts that should be there and are not.
    pub wrong: u64,
    pub missing_sections: u64,
    pub bytes: u64,
}

impl Converted {
    /// Whether what was written is what is read: every block, block entity and entity.
    pub fn reads_back(&self) -> bool {
        self.wrong == 0
            && self.missing_sections == 0
            && self.held_read_back == self.held.written.values().sum::<u64>()
            && self.beings_read_back == self.beings.written.values().sum::<u64>()
    }

    /// Whether anything is not there, not as it was, or rests on less than proof.
    pub fn lost_anything(&self) -> bool {
        self.likely + self.partial + self.no_pair > 0
            || !self.dropped.is_empty()
            || !self.water_not_held.is_empty()
            || !self.inside_lost.is_empty()
            || self.held.lost_anything()
            || self.held.inferred_type + self.held.items_likely > 0
            || self.beings.lost_anything()
    }
}

/// Why a conversion did not happen, or did not finish.
#[derive(Debug)]
pub enum ConvertError {
    /// The new folder exists: a conversion only writes to a new one.
    Exists(PathBuf),
    /// The new folder would be inside the world, or the world inside it.
    Nested,
    /// The source has no Bedrock database.
    NotBedrock(PathBuf),
    /// The world could not be read.
    Read(String),
    /// A file or folder could not be written.
    Write {
        path: PathBuf,
        error: String,
    },
    /// What was written could not be read back.
    ReadBack(String),
    /// One of the games is not on this computer, or not where it is looked for.
    NoBedrockGame,
    NoJavaGame,
    /// The Java game does not say the number its worlds have.
    NoVersion(String),
    /// From Java, a world made by Bedrock is needed.
    NoTemplate,
    /// No pack.mcmeta and no mod metadata.
    NotJavaPack(PathBuf),
    /// It was told to stop.
    Cancelled,
}

impl ConvertError {
    pub(crate) fn write(path: &Path, error: &std::io::Error) -> Self {
        ConvertError::Write {
            path: path.to_path_buf(),
            error: error.to_string(),
        }
    }
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ConvertError::Exists(p) => write!(
                f,
                "{} exists: a conversion only writes to a new folder",
                p.display()
            ),
            ConvertError::Nested => {
                write!(
                    f,
                    "the new folder cannot be inside the world, nor the world inside it"
                )
            }
            ConvertError::NotBedrock(p) => write!(f, "{}: not a Bedrock world", p.display()),
            ConvertError::Read(why) => write!(f, "reading the world: {why}"),
            ConvertError::Write { path, error } => write!(f, "{}: {error}", path.display()),
            ConvertError::ReadBack(why) => write!(f, "reading it back: {why}"),
            ConvertError::NoBedrockGame => write!(
                f,
                "Bedrock's own files are needed: the game is not installed, or set KEBITX_BEDROCK_DIR"
            ),
            ConvertError::NoJavaGame => write!(
                f,
                "Java's own files are needed: the game is not installed, or set KEBITX_JAVA_DIR"
            ),
            ConvertError::NoVersion(id) => write!(f, "{id}: it does not say its world version"),
            ConvertError::NoTemplate => write!(
                f,
                "from Java, a template is needed: a new world made by Bedrock itself"
            ),
            ConvertError::NotJavaPack(p) => write!(f, "{}: not a Java pack or mod", p.display()),
            ConvertError::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for ConvertError {}

/// What a person chose: on the command line, or in a file of settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConvertOptions {
    /// Any loss is a failure.
    pub strict: bool,
    /// What rests on less than two kinds of evidence is left out, as if it had no pair.
    pub only_proven: bool,
    /// Convert entities.
    pub entities: bool,
    /// Convert what blocks hold.
    pub block_entities: bool,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        ConvertOptions {
            strict: false,
            only_proven: false,
            entities: true,
            block_entities: true,
        }
    }
}

/// A line of a settings file that is not understood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionsError {
    pub line: usize,
    pub why: String,
}

impl std::fmt::Display for OptionsError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.why)
    }
}

impl std::error::Error for OptionsError {}

impl ConvertOptions {
    /// `name = value` lines, `#` for a comment. A name or value not known is an error, never
    /// skipped: a setting that does nothing would be worse than none.
    pub fn parse(text: &str) -> Result<Self, OptionsError> {
        let mut out = ConvertOptions::default();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let fail = |why: String| OptionsError { line: i + 1, why };
            let (name, value) = line
                .split_once('=')
                .ok_or_else(|| fail(format!("`{line}` is not `name = value`")))?;
            let value = match value.trim() {
                "true" => true,
                "false" => false,
                other => return Err(fail(format!("`{other}` is neither true nor false"))),
            };
            match name.trim() {
                "strict" => out.strict = value,
                "only_proven" => out.only_proven = value,
                "entities" => out.entities = value,
                "block_entities" => out.block_entities = value,
                other => return Err(fail(format!("`{other}` is no setting"))),
            }
        }
        Ok(out)
    }
}

/// The Java state written at a place, if a part was written there.
fn java_state_at(
    by_dimension: &BTreeMap<i32, BTreeMap<(i32, i32), RegionChunks>>,
    entries: &[(Nbt, String)],
    dim: i32,
    x: i32,
    y: i32,
    z: i32,
) -> Option<BlockState> {
    let (_, section) = by_dimension
        .get(&dim)?
        .get(&(x >> 9, z >> 9))?
        .get(&(x >> 4, z >> 4))?
        .iter()
        .find(|(sy, _)| i32::from(*sy) == y >> 4)?;
    let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
    Some(BlockState::from_counted(&entries[section.at(i) as usize].1))
}

/// Refuses what could touch anything that exists.
pub fn check_paths(source: &Path, to: &Path) -> Result<(), ConvertError> {
    if to.exists() {
        return Err(ConvertError::Exists(to.to_path_buf()));
    }
    let absolute = |p: &Path| -> PathBuf {
        if let Ok(whole) = std::fs::canonicalize(p) {
            return whole;
        }
        // what does not exist yet: as far up as it does
        let parent = p.parent().filter(|d| !d.as_os_str().is_empty());
        let base = parent
            .and_then(|d| std::fs::canonicalize(d).ok())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        base.join(p.file_name().unwrap_or_default())
    };
    let (from, into) = (absolute(source), absolute(to));
    if into.starts_with(&from) || from.starts_with(&into) {
        return Err(ConvertError::Nested);
    }
    if !source.join("db").join("CURRENT").is_file() {
        return Err(ConvertError::NotBedrock(source.to_path_buf()));
    }
    Ok(())
}

/// What a conversion knows of both games: blocks, their states, what blocks hold, entities.
pub struct Tables<'a> {
    pub blocks: &'a BlockTable,
    pub states: &'a StateTable,
    /// Have the game's own structures proven that water inside a block is `waterlogged`?
    pub water_proven: bool,
    pub held: Held<'a>,
    pub entities: &'a EntityTable,
}

/// What was read back of a world written, from one file of it.
#[derive(Default)]
struct Tally {
    seen: u64,
    verified: u64,
    wrong: u64,
    held: u64,
    beings: u64,
}

/// Every Java state of a conversion, each with its number: a world's list is short.
#[derive(Default)]
struct JavaWords {
    entries: Vec<(Nbt, String)>,
    numbers: HashMap<String, u32>,
}

impl JavaWords {
    fn number(&mut self, state: &BlockState) -> u32 {
        let (entry, text) = java_palette_entry(state);
        if let Some(number) = self.numbers.get(&text) {
            return *number;
        }
        let number = self.entries.len() as u32;
        self.numbers.insert(text.clone(), number);
        self.entries.push((entry, text));
        number
    }
    fn text(&self, number: u32) -> &str {
        &self.entries[number as usize].1
    }
}

/// A Bedrock block and its states, as they go to Java: dry, and with water in it if it can.
struct Known {
    /// Its place in the conversion's tally.
    index: usize,
    text: Arc<str>,
    number: u32,
    quality: Quality,
    dropped: Vec<String>,
    state: BlockState,
    wet: Option<(u32, Quality)>,
}

/// A kind of block of a part: an entry of its palette, and of the palette of what is inside.
#[derive(Clone, Copy)]
struct PartKind {
    block: u16,
    inside: Option<u16>,
}

/// A part read on any core, in Java's order, with nothing decided about its blocks yet.
struct Cooked {
    /// Each block and its states, as the part's palette has them.
    texts: Vec<Arc<str>>,
    inside: Vec<Option<String>>,
    kinds: Vec<PartKind>,
    counts: Vec<u32>,
    /// The blocks, by their place in `kinds`.
    section: Section,
}

impl Cooked {
    fn from_layer(layer: &Layer) -> Option<Cooked> {
        let indices = layer.indices().filter(|i| !i.is_empty())?;
        let texts: Vec<Arc<str>> = (0..layer.palette_len())
            .map(|p| layer.state_text(p))
            .collect::<Option<_>>()?;
        // what is inside each block, if this part says
        let within = layer.inside().and_then(|inner| {
            let indices = inner.indices().filter(|i| !i.is_empty())?;
            let names: Vec<Option<String>> = (0..inner.palette_len())
                .map(|p| inner.name(p).map(str::to_string))
                .collect();
            Some((indices, names))
        });
        let (inside_at, inside) = match within {
            Some((at, names)) => (Some(at), names),
            None => (None, Vec::new()),
        };
        // a number for each pair that is there, by the order Java's list would have
        const NONE: u16 = u16::MAX;
        let wide = inside.len() + 1;
        let mut number_of = vec![NONE; texts.len() * wide];
        let (mut kinds, mut counts) = (Vec::new(), Vec::new());
        let mut blocks = vec![0u16; SECTION_BLOCKS];
        for (i, block) in blocks.iter_mut().enumerate() {
            // the same turn undoes itself
            let from = java_index(i);
            let there = *indices.get(from)?;
            let within = inside_at.as_ref().and_then(|at| at.get(from).copied());
            let slot = usize::from(there) * wide + within.map_or(0, |w| usize::from(w) + 1);
            let number = number_of.get_mut(slot)?;
            if *number == NONE {
                *number = kinds.len() as u16;
                kinds.push(PartKind {
                    block: there,
                    inside: within,
                });
                counts.push(0);
            }
            *block = *number;
            counts[usize::from(*number)] += 1;
        }
        Some(Cooked {
            texts,
            inside,
            section: Section::from_indices(kinds.len(), &blocks),
            kinds,
            counts,
        })
    }
}

/// Bedrock world to a new Java world. Nothing is changed in `source`.
pub fn convert(
    source: &Path,
    to: &Path,
    info: &WorldInfo,
    tables: &Tables,
    options: &ConvertOptions,
    go: Go,
) -> Result<Converted, ConvertError> {
    let (table, states, water_proven) = (tables.blocks, tables.states, tables.water_proven);
    let (held, beings) = (&tables.held, tables.entities);
    check_paths(source, to)?;
    let mut out = Converted::default();

    // ---- every part, in Java's words; a world's list of states is short
    let mut words = JavaWords::default();
    let mut known: HashMap<Arc<str>, Rc<Known>> = HashMap::new();
    // and by where the text is: each thread has its own, and gives the same one every time. It is
    // kept, so that no other can come to be in its place
    let mut there: HashMap<*const u8, (Arc<str>, Rc<Known>)> = HashMap::new();
    // how many blocks of each, dry and with water: what that means is worked out once, at the end
    let mut tally: Vec<[u64; 2]> = Vec::new();
    let mut by_dimension: BTreeMap<i32, BTreeMap<(i32, i32), RegionChunks>> = BTreeMap::new();
    // what blocks hold and entities are few: kept until every block is known
    let mut block_entities: Vec<(i32, Nbt)> = Vec::new();
    let mut actors: Vec<(i32, Nbt)> = Vec::new();
    let empty = format!("{AIR}|");
    let whole = scan_parts(
        source,
        &mut |done, total| go(Stage::Reading, done, total),
        &|dim, x, y, z, layer: &Layer| {
            let part = dimension_of(dim).map(|_| Cooked::from_layer(layer));
            (dim, x, y, z, part)
        },
        &mut |(dim, x, y, z, part): (i32, i32, i8, i32, Option<Option<Cooked>>)| {
            let Some(part) = part else {
                out.other_dimensions += 1;
                return;
            };
            let Some(part) = part else {
                return;
            };
            let palette: Vec<Rc<Known>> = part
                .texts
                .iter()
                .map(|text| {
                    if let Some((_, known)) = there.get(&text.as_ptr()) {
                        return known.clone();
                    }
                    if let Some(known) = known.get(text) {
                        there.insert(text.as_ptr(), (text.clone(), known.clone()));
                        return known.clone();
                    }
                    let (mut state, mut quality, dropped) = to_java(table, states, text);
                    // what rests on less is left out, if only what is proven was asked for
                    if options.only_proven && quality == Quality::Likely {
                        state = BlockState {
                            block: "air".to_string(),
                            props: BTreeMap::new(),
                        };
                        quality = Quality::NoPair;
                    }
                    let wet = with_water(states, &state, quality, water_proven)
                        .map(|(wet, quality)| (words.number(&wet), quality));
                    tally.push([0; 2]);
                    let new = Rc::new(Known {
                        index: tally.len() - 1,
                        text: text.clone(),
                        number: words.number(&state),
                        quality,
                        dropped,
                        state,
                        wet,
                    });
                    known.insert(text.clone(), new.clone());
                    there.insert(text.as_ptr(), (text.clone(), new.clone()));
                    new
                })
                .collect();
            // each kind of block of the part is decided once, and counts for all there are
            let mut here = Vec::with_capacity(part.kinds.len());
            for (kind, count) in part.kinds.iter().zip(&part.counts) {
                let block = &palette[usize::from(kind.block)];
                let count = u64::from(*count);
                let held = kind
                    .inside
                    .and_then(|i| part.inside.get(usize::from(i))?.as_deref());
                let wet = matches!(held, Some("minecraft:water" | "minecraft:flowing_water"));
                if let (false, Some(other)) = (wet, held.filter(|h| *h != "minecraft:air")) {
                    *out.inside_lost.entry(other.to_string()).or_default() += count;
                }
                tally[block.index][usize::from(wet)] += count;
                here.push(match block.wet {
                    Some((n, q)) if wet && (!options.only_proven || q == Quality::Proven) => n,
                    _ => block.number,
                });
            }
            let section = part.section.renumbered(&here);
            // nothing but air is what a chunk has anyway
            if section.palette.len() == 1 && words.text(section.palette[0]) == empty {
                return;
            }
            out.sections += 1;
            by_dimension
                .entry(dim)
                .or_default()
                .entry((x >> 5, z >> 5))
                .or_default()
                .entry((x, z))
                .or_default()
                .push((y, section));
        },
        &mut |dim, be| block_entities.push((dim, be.clone())),
        &mut |dim, entity| actors.push((dim, entity.clone())),
    )
    .map_err(ConvertError::Read)?;
    if !whole {
        return Err(ConvertError::Cancelled);
    }
    for block in known.values() {
        let [dry, wet] = tally[block.index];
        let mut add = |quality: Quality, count: u64| {
            match quality {
                Quality::Proven => out.proven += count,
                Quality::Likely => out.likely += count,
                Quality::Partial => out.partial += count,
                Quality::NoPair => out.no_pair += count,
                Quality::Air => out.air += count,
            }
            if quality == Quality::NoPair && count > 0 {
                let id = block.text.split('|').next().unwrap_or(&block.text);
                *out.missing.entry(id.to_string()).or_default() += count;
            }
        };
        add(block.quality, dry);
        if wet > 0 {
            match block.wet {
                Some((_, q)) if options.only_proven && q != Quality::Proven => {
                    out.water_left_unproven += wet;
                    add(block.quality, wet);
                }
                Some((_, q)) => {
                    out.waterlogged += wet;
                    add(q, wet);
                }
                None => {
                    let name = block.state.block.clone();
                    *out.water_not_held.entry(name).or_default() += wet;
                    add(block.quality, wet);
                }
            }
        }
        for state in block.dropped.iter().filter(|_| dry + wet > 0) {
            *out.dropped.entry(state.clone()).or_default() += dry + wet;
        }
    }

    // ---- what the blocks hold, on the Java block written in their place
    let mut held_by: BTreeMap<i32, HeldByRegion> = BTreeMap::new();
    let mut chest_halves: BTreeMap<(i32, i32, i32, i32), BlockState> = BTreeMap::new();
    if !options.block_entities {
        out.held_skipped = block_entities.len() as u64;
        block_entities.clear();
    }
    for (dim, be) in &block_entities {
        let dim = *dim;
        let at = |k: &str| {
            be.get(k)
                .and_then(Nbt::as_i64)
                .and_then(|v| i32::try_from(v).ok())
        };
        let (Some(x), Some(y), Some(z)) = (at("x"), at("y"), at("z")) else {
            continue;
        };
        let java_state = java_state_at(&by_dimension, &words.entries, dim, x, y, z);
        let java_block = java_state
            .as_ref()
            .map_or_else(|| "air".to_string(), |s| s.block.clone());
        // a double chest: each half, as Java names it, from where its other half is
        if let (Some(px), Some(pz), Some(state)) = (at("pairx"), at("pairz"), &java_state) {
            let half = state.props.get("facing").and_then(|facing| {
                held.types
                    .chest_half(facing, i64::from(px - x), i64::from(pz - z))
                    .filter(|_| state.props.contains_key("type"))
            });
            match half {
                Some(half) => {
                    let mut joined = state.clone();
                    joined.props.insert("type".to_string(), half.to_string());
                    chest_halves.insert((dim, x, y, z), joined);
                    out.held.chests_joined += 1;
                }
                None => out.held.chests_left_single += 1,
            }
        }
        if let Some(java) = held.convert(be, &java_block, &mut out.held) {
            held_by
                .entry(dim)
                .or_default()
                .entry((x >> 9, z >> 9))
                .or_default()
                .entry((x >> 4, z >> 4))
                .or_default()
                .push(java);
        }
    }

    // a half is joined only with the other: alone, Java would draw half a chest
    let partner_of = |(dim, x, y, z): (i32, i32, i32, i32), state: &BlockState| {
        let facing = state.props.get("facing")?;
        let half = state.props.get("type")?;
        [(0, -1), (1, 0), (0, 1), (-1, 0)]
            .into_iter()
            .find(|(dx, dz)| held.types.chest_half(facing, *dx, *dz) == Some(half.as_str()))
            .map(|(dx, dz)| (dim, x + dx as i32, y, z + dz as i32))
    };
    let alone: Vec<(i32, i32, i32, i32)> = chest_halves
        .iter()
        .filter(|(at, state)| {
            let other = partner_of(**at, state).and_then(|p| chest_halves.get(&p));
            !other.is_some_and(|o| {
                o.block == state.block
                    && o.props.get("facing") == state.props.get("facing")
                    && o.props.get("type") != state.props.get("type")
            })
        })
        .map(|(at, _)| *at)
        .collect();
    for at in alone {
        chest_halves.remove(&at);
        out.held.chests_joined -= 1;
        out.held.chests_left_single += 1;
    }
    // the joined halves, written into their parts
    let mut by_part: BTreeMap<Place4, Vec<(usize, BlockState)>> = BTreeMap::new();
    for ((dim, x, y, z), state) in chest_halves {
        let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
        by_part
            .entry((dim, x >> 4, y >> 4, z >> 4))
            .or_default()
            .push((i, state));
    }
    for ((dim, cx, sy, cz), changes) in by_part {
        let section = by_dimension
            .get_mut(&dim)
            .and_then(|r| r.get_mut(&(cx >> 5, cz >> 5)))
            .and_then(|c| c.get_mut(&(cx, cz)))
            .and_then(|s| s.iter_mut().find(|(y, _)| i32::from(*y) == sy));
        let Some((_, section)) = section else {
            continue;
        };
        let mut blocks = section.unpacked();
        for (i, state) in changes {
            blocks[i] = words.number(&state);
        }
        *section = Section::pack(&blocks);
    }

    // ---- entities, in the chunk where they stand
    let mut beings_by: BTreeMap<i32, HeldByRegion> = BTreeMap::new();
    if !options.entities {
        out.beings_skipped = actors.len() as u64;
        actors.clear();
    }
    for (dim, entity) in &actors {
        let dim = *dim;
        if dimension_of(dim).is_none() {
            continue;
        }
        // what a falling block carries, through the same table as any block
        let block = |text: &str| -> Option<(BlockState, Quality)> {
            let (state, quality, _) = to_java(table, states, text);
            match quality {
                Quality::Air | Quality::NoPair => None,
                Quality::Likely if options.only_proven => None,
                _ => Some((state, quality)),
            }
        };
        let converted =
            crate::beings::convert(beings, held, &block, entity, &mut out.beings, &mut out.held);
        if let Some((java, [x, _, z])) = converted {
            let (cx, cz) = ((x.floor() as i32) >> 4, (z.floor() as i32) >> 4);
            beings_by
                .entry(dim)
                .or_default()
                .entry((cx >> 5, cz >> 5))
                .or_default()
                .entry((cx, cz))
                .or_default()
                .push(java);
        }
    }

    // ---- the files
    if !go(Stage::Writing, 0, by_dimension.len()) {
        return Err(ConvertError::Cancelled);
    }
    std::fs::create_dir_all(to).map_err(|e| ConvertError::write(to, &e))?;
    let level = to.join("level.dat");
    std::fs::write(&level, level_dat(info)).map_err(|e| ConvertError::write(&level, &e))?;
    let shared = to.join("data").join("minecraft");
    std::fs::create_dir_all(&shared).map_err(|e| ConvertError::write(&shared, &e))?;
    let settings = shared.join("world_gen_settings.dat");
    std::fs::write(&settings, world_gen_settings(info))
        .map_err(|e| ConvertError::write(&settings, &e))?;
    let dimensions = by_dimension.len();
    for (done, (dim, regions)) in by_dimension.iter_mut().enumerate() {
        if !go(Stage::Writing, done, dimensions) {
            return Err(ConvertError::Cancelled);
        }
        let Some((folder, height)) = dimension_of(*dim) else {
            continue;
        };
        let dir = to
            .join("dimensions")
            .join("minecraft")
            .join(folder)
            .join("region");
        std::fs::create_dir_all(&dir).map_err(|e| ConvertError::write(&dir, &e))?;
        for chunks in regions.values_mut() {
            out.chunks += chunks.len() as u64;
            for sections in chunks.values_mut() {
                sections.sort_by_key(|(y, _)| *y);
            }
        }
        let no_held = BTreeMap::new();
        let held_here = held_by.get(dim);
        let list: Vec<(&(i32, i32), &RegionChunks)> = regions.iter().collect();
        // the entities, in files of their own
        if let Some(regions) = beings_by.get(dim) {
            let dir = to
                .join("dimensions")
                .join("minecraft")
                .join(folder)
                .join("entities");
            std::fs::create_dir_all(&dir).map_err(|e| ConvertError::write(&dir, &e))?;
            for ((rx, rz), chunks) in regions {
                let built = chunks.iter().map(|((x, z), list)| {
                    let nbt = compound(vec![
                        ("DataVersion", Nbt::Int(info.data_version)),
                        ("Position", Nbt::IntArray(vec![*x, *z])),
                        ("Entities", Nbt::List(list.clone())),
                    ]);
                    ((*x, *z), nbt)
                });
                let (bytes, outside) = pack_region(built);
                let path = dir.join(format!("r.{rx}.{rz}.mca"));
                std::fs::write(&path, &bytes).map_err(|e| ConvertError::write(&path, &e))?;
                for (name, bytes) in &outside {
                    {
                        let path = dir.join(name);
                        std::fs::write(&path, bytes).map_err(|e| ConvertError::write(&path, &e))?
                    };
                }
                out.bytes += bytes.len() as u64;
            }
        }
        let written = par_map(&list, |((rx, rz), chunks)| -> Result<u64, ConvertError> {
            let held = held_here
                .and_then(|h| h.get(&(*rx, *rz)))
                .unwrap_or(&no_held);
            let (bytes, outside) =
                region_bytes(chunks, height, info.data_version, &words.entries, held);
            let path = dir.join(format!("r.{rx}.{rz}.mca"));
            std::fs::write(&path, &bytes).map_err(|e| ConvertError::write(&path, &e))?;
            let mut size = bytes.len() as u64;
            for (name, bytes) in &outside {
                {
                    let path = dir.join(name);
                    std::fs::write(&path, bytes).map_err(|e| ConvertError::write(&path, &e))?
                };
                size += bytes.len() as u64;
            }
            Ok(size)
        });
        for size in written {
            out.bytes += size?;
            out.regions += 1;
        }
    }

    // ---- read back with the reader, and compare block by block
    // in numbers: two texts are the same one when their numbers are
    let compare = |tally: &mut Tally,
                   dim: i32,
                   x: i32,
                   y: i32,
                   z: i32,
                   palette: &[String],
                   indices: &[u16]| {
        let expected = by_dimension
            .get(&dim)
            .and_then(|r| r.get(&(x >> 5, z >> 5)))
            .and_then(|c| c.get(&(x, z)))
            .and_then(|s| s.iter().find(|(sy, _)| i32::from(*sy) == y));
        let Some((_, section)) = expected else {
            // the empty parts every chunk has
            if !(palette.len() == 1 && palette[0] == empty) {
                tally.wrong += indices.len() as u64;
            }
            return;
        };
        tally.seen += 1;
        let read: Vec<Option<u32>> = palette
            .iter()
            .map(|text| words.numbers.get(text).copied())
            .collect();
        let right = section
            .unpacked()
            .iter()
            .zip(indices)
            .filter(|(should, index)| read.get(usize::from(**index)) == Some(&Some(**should)))
            .count() as u64;
        tally.verified += right;
        tally.wrong += indices.len() as u64 - right;
    };
    let tallies = kebitx_world::java::scan_files(
        to,
        &mut |done, total| go(Stage::Checking, done, total),
        &compare,
        &|tally: &mut Tally, _, _, _| tally.held += 1,
        &|tally: &mut Tally, _, _| tally.beings += 1,
    )
    .map_err(ConvertError::ReadBack)?
    .ok_or(ConvertError::Cancelled)?;
    let mut seen = 0;
    for tally in tallies {
        seen += tally.seen;
        out.verified += tally.verified;
        out.wrong += tally.wrong;
        out.held_read_back += tally.held;
        out.beings_read_back += tally.beings;
    }
    out.missing_sections = out.sections.saturating_sub(seen);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::blocks::{build, Side};
    use crate::states::{proofs_from, BedrockPiece, GameProofs, JavaPiece, JavaProps, Key};
    use kebitx_world::java::for_each_section;

    pub(crate) fn table_with(ids: &[(&str, &str)]) -> BlockTable {
        let side = |list: Vec<&str>| {
            let mut s = Side::default();
            for id in list {
                s.ids.insert(id.to_string());
                s.names.insert(id.to_string(), format!("name {id}"));
                s.pictures.insert(id.to_string(), [1].into());
            }
            s
        };
        let mut java = side(ids.iter().map(|p| p.0).collect());
        let mut bedrock = side(ids.iter().map(|p| p.1).collect());
        for (i, (j, b)) in ids.iter().enumerate() {
            java.names.insert(j.to_string(), format!("same {i}"));
            bedrock.names.insert(b.to_string(), format!("same {i}"));
        }
        build(&java, &bedrock)
    }

    pub(crate) fn stairs() -> StateTable {
        let key = |name: &str| Key {
            name: name.to_string(),
            pool: "p".to_string(),
            target: "t".to_string(),
            size: [1, 1, 1],
            pos: [0, 0, 0],
        };
        let piece = |name: &str, block: &str, facing: &str, number: &str| {
            (
                JavaPiece {
                    key: key(name),
                    orientation: "up".to_string(),
                    final_state: BlockState::from_java_text(&format!(
                        "minecraft:{block}[facing={facing}]"
                    )),
                },
                BedrockPiece {
                    key: key(name),
                    jigsaw: BlockState::from_counted("jigsaw|f=1"),
                    final_state: BlockState::from_counted(&format!(
                        "minecraft:{block}|weirdo_direction={number}"
                    )),
                },
            )
        };
        let pieces = [
            piece("a", "oak_stairs", "north", "3"),
            piece("b", "oak_stairs", "east", "0"),
            piece("c", "spruce_stairs", "north", "3"),
            piece("d", "spruce_stairs", "east", "0"),
        ];
        let java: Vec<_> = pieces.iter().map(|p| p.0.clone()).collect();
        let bedrock: Vec<_> = pieces.iter().map(|p| p.1.clone()).collect();
        let proofs: GameProofs = proofs_from(&[java], &[bedrock]);
        let props: JavaProps = ["oak_stairs", "spruce_stairs", "fresh"]
            .iter()
            .map(|id| {
                (
                    id.to_string(),
                    BTreeMap::from([(
                        "facing".to_string(),
                        ["north".to_string(), "east".to_string()].into(),
                    )]),
                )
            })
            .collect();
        StateTable::new(proofs, props)
    }

    fn test_info() -> WorldInfo {
        WorldInfo {
            name: "t".to_string(),
            data_version: 5023,
            version: "26.3".to_string(),
            seed: 1,
            spawn: [0, 64, 0],
        }
    }

    #[test]
    fn two_blocks_that_are_one_with_a_property_in_java() {
        let table = table_with(&[("redstone_lamp", "redstone_lamp"), ("oak_slab", "oak_slab")]);
        let set = |values: &[&str]| values.iter().map(|v| v.to_string()).collect();
        let props = |list: Vec<(&str, std::collections::BTreeSet<String>)>| {
            list.into_iter().map(|(p, v)| (p.to_string(), v)).collect()
        };
        let sixteen: std::collections::BTreeSet<String> =
            (0..16).map(|n: i32| n.to_string()).collect();
        let java: JavaProps = BTreeMap::from([
            (
                "redstone_lamp",
                props(vec![("lit", set(&["true", "false"]))]),
            ),
            (
                "oak_slab",
                props(vec![("type", set(&["top", "bottom", "double"]))]),
            ),
            (
                "repeater",
                props(vec![("powered", set(&["true", "false"]))]),
            ),
            ("netherrack", props(vec![])),
            ("redstone_wire", props(vec![("power", sixteen)])),
        ])
        .into_iter()
        .map(|(id, p)| (id.to_string(), p))
        .collect();
        let states = StateTable::new(GameProofs::default(), java);
        let convert = |text: &str| {
            let (state, quality, dropped) = to_java(&table, &states, text);
            (java_palette_entry(&state).1, quality, dropped.len())
        };
        let likely = |text: &str| (text.to_string(), Quality::Likely, 0);
        assert_eq!(
            convert("minecraft:lit_redstone_lamp|"),
            likely("minecraft:redstone_lamp|lit=true")
        );
        assert_eq!(
            convert("minecraft:unpowered_repeater|"),
            likely("minecraft:repeater|powered=false")
        );
        assert_eq!(
            convert("minecraft:oak_double_slab|minecraft:vertical_half=top"),
            likely("minecraft:oak_slab|type=double")
        );
        // Java has no such block, or it has no such property
        assert_eq!(convert("minecraft:lit_stone|").1, Quality::NoPair);
        assert_eq!(convert("minecraft:powered_oak_slab|").1, Quality::NoPair);
        let wire = BlockState::from_counted("minecraft:redstone_wire|redstone_signal=7");
        let signal = same_signal(&states, "redstone_wire", &wire).unwrap();
        assert_eq!(signal.2, "7");
    }

    #[test]
    fn a_palette_is_written_in_the_form_the_game_writes() {
        let plain = java_palette_entry(&BlockState::from_java_text("minecraft:stone"));
        assert_eq!(plain.0, Nbt::String("minecraft:stone".to_string()));
        let with = java_palette_entry(&BlockState::from_java_text("minecraft:log[axis=y]"));
        assert_eq!(with.1, "minecraft:log|axis=y");
        let palette_of = |section: Nbt| match section
            .get("block_states")
            .and_then(|s| s.get("palette"))
            .cloned()
        {
            Some(Nbt::List(list)) => list,
            _ => panic!("no palette"),
        };
        // names alone, when all are
        let entries = [plain.clone(), plain.clone()];
        let alone = Section::pack(&[0; SECTION_BLOCKS]);
        assert_eq!(
            palette_of(section_nbt(0, &alone, &entries)),
            [Nbt::String("minecraft:stone".to_string())]
        );
        // wrapped under an empty key beside one with properties, as a list holds one type
        let entries = [plain, with];
        let mut blocks = vec![0; SECTION_BLOCKS];
        blocks[1] = 1;
        let list = palette_of(section_nbt(0, &Section::pack(&blocks), &entries));
        assert_eq!(
            list[0],
            Nbt::Compound(BTreeMap::from([(
                String::new(),
                Nbt::String("minecraft:stone".to_string())
            )]))
        );
        assert!(list[1].get("properties").is_some());
    }

    #[test]
    fn a_new_worlds_files_read_as_the_games_do() {
        use kebitx_core::codec::inflate::gunzip;
        use kebitx_core::nbt::read_compound_big;
        let read = |gz: Vec<u8>| read_compound_big(&gunzip(&gz, 1 << 20).unwrap()).unwrap().0;
        let level = read(level_dat(&test_info()));
        let data = level.get("Data").unwrap();
        assert_eq!(data.get("initialized"), Some(&Nbt::Byte(1)));
        assert_eq!(data.get("DataVersion"), Some(&Nbt::Int(5023)));
        assert_eq!(data.get("version"), Some(&Nbt::Int(ANVIL_VERSION)));
        assert_eq!(
            data.get("spawn").and_then(|s| s.get("pos")),
            Some(&Nbt::IntArray(vec![0, 64, 0]))
        );
        let gen = read(world_gen_settings(&test_info()));
        let settings = gen.get("data").unwrap();
        assert_eq!(settings.get("seed"), Some(&Nbt::Long(1)));
        for dimension in [
            "minecraft:overworld",
            "minecraft:the_nether",
            "minecraft:the_end",
        ] {
            assert!(settings.get("dimensions").unwrap().get(dimension).is_some());
        }
    }

    #[test]
    fn each_block_says_what_it_rests_on() {
        let t = table_with(&[
            ("oak_stairs", "oak_stairs"),
            ("spruce_stairs", "spruce_stairs"),
            ("fresh", "fresh"),
            ("stone", "stone"),
        ]);
        let s = stairs();
        let (java, q, dropped) = to_java(&t, &s, "minecraft:stone|");
        assert_eq!((java.block.as_str(), q), ("stone", Quality::Proven));
        assert!(dropped.is_empty());
        // exact, as the game converted it
        let (java, q, _) = to_java(&t, &s, "minecraft:oak_stairs|weirdo_direction=3");
        assert_eq!(java.props["facing"], "north");
        assert_eq!(q, Quality::Proven);
        // by a rule seen on other blocks
        let (java, q, _) = to_java(&t, &s, "minecraft:fresh|weirdo_direction=0");
        assert_eq!(java.props["facing"], "east");
        assert_eq!(q, Quality::Likely);
        // a state nothing translates: the block, and its state lost, and said
        let (java, q, dropped) = to_java(&t, &s, "minecraft:stone|odd=1");
        assert_eq!((java.block.as_str(), q), ("stone", Quality::Partial));
        assert!(java.props.is_empty());
        assert_eq!(dropped, ["odd"]);
        // no pair: air, never a guess
        let (java, q, _) = to_java(&t, &s, "minecraft:nowhere|");
        assert_eq!((java.block.as_str(), q), ("air", Quality::NoPair));
        let (_, q, _) = to_java(&t, &s, "minecraft:air|");
        assert_eq!(q, Quality::Air);
    }

    #[test]
    fn water_inside_goes_where_java_can_hold_it() {
        let mut props = crate::states::JavaProps::new();
        props.insert(
            "oak_stairs".to_string(),
            BTreeMap::from([(
                "waterlogged".to_string(),
                ["true".to_string(), "false".to_string()].into(),
            )]),
        );
        props.insert("kelp".to_string(), BTreeMap::new());
        let s = StateTable::new(GameProofs::default(), props);
        let stairs =
            BlockState::from_java_text("minecraft:oak_stairs[facing=north,waterlogged=false]");
        let (wet, q) = with_water(&s, &stairs, Quality::Proven, true).unwrap();
        assert_eq!(wet.props["waterlogged"], "true");
        assert_eq!(wet.props["facing"], "north");
        assert_eq!(q, Quality::Proven);
        // what the game has not proven rests on less
        assert_eq!(
            with_water(&s, &stairs, Quality::Proven, false).unwrap().1,
            Quality::Likely
        );
        // a block with no waterlogged keeps no water
        let kelp = BlockState::from_java_text("minecraft:kelp");
        assert!(with_water(&s, &kelp, Quality::Proven, true).is_none());
    }

    #[test]
    fn a_section_is_packed_as_java_packs_it() {
        // one kind: no data
        let one = Section::pack(&[7; SECTION_BLOCKS]);
        assert_eq!(one.palette, [7]);
        assert!(one.data.is_empty());
        assert_eq!(one.at(4095), 7);
        // two kinds: 4 bits, 16 to a long, 256 longs
        let mut blocks = vec![1u32; SECTION_BLOCKS];
        blocks[17] = 9;
        let two = Section::pack(&blocks);
        assert_eq!(two.data.len(), 256);
        assert_eq!(two.at(17), 9);
        assert_eq!(two.at(16), 1);
        // 17 kinds: 5 bits, 12 to a long and none crossing
        let many: Vec<u32> = (0..SECTION_BLOCKS as u32).map(|i| i % 17).collect();
        let packed = Section::pack(&many);
        assert_eq!(packed.data.len(), SECTION_BLOCKS.div_ceil(12));
        for (i, block) in many.iter().enumerate() {
            assert_eq!(packed.at(i), *block);
        }
        // as many as there can be: 12 bits, and the top bit of a long is used
        let all: Vec<u32> = (0..SECTION_BLOCKS as u32).collect();
        let packed = Section::pack(&all);
        for (i, block) in all.iter().enumerate() {
            assert_eq!(packed.at(i), *block);
        }
    }

    #[test]
    fn the_order_of_a_parts_blocks() {
        // x=1, z=2, y=3
        assert_eq!(java_index(256 + 2 * 16 + 3), 3 * 256 + 2 * 16 + 1);
        assert_eq!(java_index(0), 0);
        assert_eq!(java_index(4095), 4095);
        let mut seen = vec![false; 4096];
        for i in 0..4096 {
            seen[java_index(i)] = true;
        }
        assert!(seen.iter().all(|s| *s));
    }

    #[test]
    fn what_is_written_is_read_back_the_same() {
        let dir = std::env::temp_dir().join(format!("kebitx-terrain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let region = dir.join("dimensions/minecraft/overworld/region");
        std::fs::create_dir_all(&region).unwrap();
        std::fs::write(dir.join("level.dat"), level_dat(&test_info())).unwrap();
        let state = |text: &str| java_palette_entry(&BlockState::from_java_text(text));
        let entries = vec![
            state("minecraft:air"),
            state("minecraft:stone"),
            state("minecraft:oak_stairs[facing=north,half=top]"),
        ];
        let mut blocks = vec![0u32; SECTION_BLOCKS];
        blocks[0] = 1;
        blocks[java_index(4095)] = 2;
        let section = Section::pack(&blocks);
        // a chunk at a negative place, in the region file it belongs to
        let chunks: RegionChunks = [((-1, -33), vec![(-4, section.clone())])].into();
        let (bytes, outside) = region_bytes(&chunks, (-4, 24), 5023, &entries, &BTreeMap::new());
        assert!(outside.is_empty());
        assert_eq!(bytes.len() % SECTOR, 0);
        std::fs::write(region.join("r.-1.-2.mca"), bytes).unwrap();

        let mut found = Vec::new();
        let mut sections_read = 0;
        for_each_section(&dir, &mut |dim, x, y, z, palette, indices| {
            sections_read += 1;
            if palette.len() == 1 {
                return; // the empty ones every chunk has
            }
            found.push((dim, x, y, z));
            for (i, index) in indices.iter().enumerate() {
                assert_eq!(
                    palette[usize::from(*index)],
                    entries[section.at(i) as usize].1
                );
            }
        })
        .unwrap();
        // and the reader everyone uses sees the same world
        let world = kebitx_world::inspect(&dir, &mut |_, _| true)
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [(0, -1, -4, -33)]);
        assert_eq!(
            sections_read, 24,
            "a chunk has them all, as the game saves it"
        );
        assert_eq!(world.name, "t");
        assert_eq!(world.blocks["minecraft:stone"], 1);
        assert_eq!(world.blocks["minecraft:oak_stairs"], 1);
        assert_eq!(world.blocks["minecraft:air"], 4094 + 23 * 4096);
        assert_eq!(
            world.block_states["minecraft:oak_stairs|facing=north,half=top"],
            1
        );
        assert_eq!(world.unreadable, 0);
    }

    #[test]
    fn a_chunk_too_large_for_its_region_goes_in_a_file_of_its_own() {
        let dir = std::env::temp_dir().join(format!("kebitx-mcc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let region = dir.join("dimensions/minecraft/overworld/region");
        std::fs::create_dir_all(&region).unwrap();
        std::fs::write(dir.join("level.dat"), level_dat(&test_info())).unwrap();
        // many long names that do not compress: only a pile of them passes a megabyte
        let mut seed = 1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            format!("{seed:08x}")
        };
        let entries: Vec<(Nbt, String)> = (0..SECTION_BLOCKS)
            .map(|_| {
                let name: String = (0..64).map(|_| next()).collect();
                java_palette_entry(&BlockState::from_java_text(&format!("minecraft:{name}")))
            })
            .collect();
        let all: Vec<u32> = (0..SECTION_BLOCKS as u32).collect();
        let chunks: RegionChunks = [((0, 0), vec![(0, Section::pack(&all))])].into();
        let (bytes, outside) = region_bytes(&chunks, (0, 1), 5023, &entries, &BTreeMap::new());
        assert_eq!(outside.len(), 1);
        std::fs::write(region.join("r.0.0.mca"), bytes).unwrap();
        std::fs::write(region.join(&outside[0].0), &outside[0].1).unwrap();
        let mut found = 0;
        for_each_section(&dir, &mut |_, _, _, _, palette, _| found = palette.len()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, SECTION_BLOCKS);
    }

    #[test]
    fn settings_are_read_strictly() {
        let o = ConvertOptions::parse(
            "# mine\nstrict = true\nonly_proven=true  # all\n\nentities = false\n",
        )
        .unwrap();
        assert!(o.strict && o.only_proven && !o.entities && o.block_entities);
        assert_eq!(
            ConvertOptions::parse("").unwrap(),
            ConvertOptions::default()
        );
        for (text, line) in [
            ("strict = yes", 1),
            ("\nstrikt = true", 2),
            ("strict", 1),
            ("strict = true\nentities = 1", 2),
        ] {
            assert_eq!(
                ConvertOptions::parse(text).unwrap_err().line,
                line,
                "{text}"
            );
        }
    }

    #[test]
    fn nothing_that_exists_is_written_over() {
        let base = std::env::temp_dir().join(format!("kebitx-safe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let world = base.join("world");
        std::fs::create_dir_all(world.join("db")).unwrap();
        std::fs::write(world.join("db/CURRENT"), "MANIFEST-1\n").unwrap();
        let taken = base.join("taken");
        std::fs::create_dir_all(&taken).unwrap();
        assert!(matches!(
            check_paths(&world, &taken),
            Err(ConvertError::Exists(_))
        ));
        assert!(matches!(
            check_paths(&world, &world),
            Err(ConvertError::Exists(_))
        ));
        assert!(matches!(
            check_paths(&world, &world.join("inside")),
            Err(ConvertError::Nested)
        ));
        assert!(matches!(
            check_paths(&taken, &base.join("new")),
            Err(ConvertError::NotBedrock(_))
        ));
        // and each says why, in words
        let why = check_paths(&world, &taken).unwrap_err().to_string();
        assert!(why.contains("exists"), "{why}");
        assert!(check_paths(&world, &base.join("new")).is_ok());
        std::fs::remove_dir_all(&base).unwrap();
    }
}

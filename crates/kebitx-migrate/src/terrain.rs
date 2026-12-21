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
//! proven that, the block says it rests on less. This is terrain only: chests lose what they hold, and entities, and
//! what is inside a block (the water of a waterlogged one) are not converted.

use crate::beings::{BeingsReport, EntityTable};
use crate::blocks::{BlockTable, Verdict};
use crate::held::{Held, HeldReport};
use crate::learned::Biome;
use crate::states::{BlockState, Kind, StateTable};
use crate::whole::{Go, Stage};
use kebitx_core::codec::{crc32, deflate, zlib_into, Effort};
use kebitx_core::nbt::{write_compound_big, Nbt};
use kebitx_core::nbt_raw::{Writer, COMPOUND, STRING};
use kebitx_core::par::par_map;
use kebitx_world::bedrock::{band_of, scan_band, Layer, BANDS};
use kebitx_world::biomes::{write_java, Biomes};
use kebitx_world::leveldb::Db;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::ScopedJoinHandle;

const SECTION_BLOCKS: usize = 4096;
const SECTOR: usize = 4096;
/// A chunk in a region file can take at most this many sectors; beyond, it has a file of its own.
const MAX_SECTORS: usize = 255;
/// What marks a chunk as kept in a file of its own, next to how it is compressed.
const EXTERNAL: u8 = 0x80;
const ZLIB: u8 = 2;
const AIR: &str = "minecraft:air";
/// The same, as the world reader says a block.
const EMPTY: &str = "minecraft:air|";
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
    let exact = states.exact_java(&state);
    // in Java it is another block, by what one of its states says
    let twin = states.meant.twin(&state).filter(|_| exact.is_none());
    let (block, mut quality, mut props) = match pair {
        _ if twin.is_some_and(|t| states.java.contains_key(&t.java.block)) => {
            let java = twin.map(|t| t.java.clone()).unwrap_or_default();
            (java.block, Quality::Likely, java.props)
        }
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
    if let Some(java) = exact {
        return (java.clone(), quality, Vec::new());
    }
    let settled = twin.is_none() && !props.is_empty();
    // a block Java has in one form only
    let plain = states.java.get(&block).is_some_and(BTreeMap::is_empty);
    let mut dropped = Vec::new();
    for (s, v) in &state.props {
        // what made it that other block, and what says nothing of the block
        let said = twin.is_some_and(|t| t.bedrock.props.contains_key(s));
        if said || states.meant.own.contains(s) {
            continue;
        }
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
        match states.properties_of(&block, &state.block, s, v) {
            Some((all, kind)) => {
                for (p, value) in all {
                    // the identifier decides over a state
                    if (settled || twin.is_some()) && props.contains_key(&p) {
                        continue;
                    }
                    props.insert(p, value);
                    if kind != Kind::Game {
                        quality = quality.max(Quality::Likely);
                    }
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
    /// Packed in as few bits as the list needs, which takes half the memory of Java's way; none if
    /// it has only one.
    data: Vec<u64>,
}

/// How many bits a place in a list of so many takes.
fn own_bits(palette: usize) -> usize {
    (usize::BITS - palette.saturating_sub(1).leading_zeros()) as usize
}

/// Sixteen numbers of `OWN` bits, one, two or three, each in four: they are moved apart by halves,
/// eight and eight, four and four, until each has its place.
fn in_fours<const OWN: u32>(mut x: u64) -> u64 {
    for (numbers, room) in [(8, 32), (4, 16), (2, 8), (1, 4)] {
        let bits = numbers * OWN;
        // of each two halves the first, which stays; the second goes to the middle
        let first = (u64::MAX / (u64::MAX >> (64 - room * 2))) * ((1 << bits) - 1);
        x = (x & first) | (x & first << bits) << (room - bits);
    }
    x
}

/// Words of `OWN` bits a number, as words of four.
fn to_fours<const OWN: u32>(data: &[u64], out: &mut Vec<u64>) {
    let (per, sixteen) = (64 / OWN * OWN, 16 * OWN);
    let (mut held, mut count) = (0u128, 0);
    for word in data {
        held |= u128::from(*word) << count;
        count += per;
        while count >= sixteen && out.len() < SECTION_BLOCKS / 16 {
            out.push(in_fours::<OWN>(held as u64));
            held >>= sixteen;
            count -= sixteen;
        }
    }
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
            data: Self::packed(own_bits(palette.len()), &indices),
            palette,
        }
    }

    /// The places in a list of `count` things, which are still to be said.
    fn from_indices(count: usize, indices: &[u16]) -> Section {
        Section {
            palette: (0..count as u32).collect(),
            data: Self::packed(own_bits(count), indices),
        }
    }

    /// In as many bits as are asked for, none from one word to the next.
    fn packed(bits: usize, indices: &[u16]) -> Vec<u64> {
        if bits == 0 {
            return Vec::new();
        }
        let word = |some: &[u16]| {
            let each = some.iter().rev();
            each.fold(0u64, |word, index| (word << bits) | u64::from(*index))
        };
        indices.chunks(64 / bits).map(word).collect()
    }

    /// The numbers as Java has them, which are never of less than four bits; none when all of it is
    /// one block.
    fn java_longs(&self, out: &mut Vec<u64>) {
        out.clear();
        let own = own_bits(self.palette.len());
        match own {
            0 => {}
            // sixteen at once, out of the words of one, two or three bits
            1 => to_fours::<1>(&self.data, out),
            2 => to_fours::<2>(&self.data, out),
            3 => to_fours::<3>(&self.data, out),
            _ => out.extend_from_slice(&self.data),
        }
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
            data: Self::packed(own_bits(palette.len()), &indices),
            palette,
        }
    }

    /// Something for every block in Java's order, from its place in the list.
    fn each<T: Copy>(&self, what: impl Fn(usize) -> T) -> Vec<T> {
        if self.data.is_empty() {
            return vec![what(0); SECTION_BLOCKS];
        }
        let bits = own_bits(self.palette.len());
        let mask = (1u64 << bits) - 1;
        let mut out = Vec::with_capacity(SECTION_BLOCKS + 64);
        for word in &self.data {
            let mut word = *word;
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
        let bits = own_bits(self.palette.len());
        let per_long = 64 / bits;
        let word = self.data[i / per_long];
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

/// A thing of a palette as it is written, in both ways: by itself, and where another has properties.
struct Written {
    /// Its name alone; `None` if it has properties.
    name: Option<Vec<u8>>,
    whole: Vec<u8>,
}

impl Written {
    fn all(entries: &[(Nbt, String)]) -> Vec<Written> {
        let each = |(entry, _): &(Nbt, String)| {
            let bytes = |v: &Nbt| {
                let mut w = Writer::default();
                w.value(v);
                w.out
            };
            match entry {
                // a list holds one type of thing: beside one with properties, a name goes wrapped
                Nbt::String(_) => Written {
                    name: Some(bytes(entry)),
                    whole: bytes(&compound(vec![("", entry.clone())])),
                },
                _ => Written {
                    name: None,
                    whole: bytes(entry),
                },
            }
        };
        entries.iter().map(each).collect()
    }
}

/// One of a chunk's sections, field by field in the order of their names.
fn write_section(
    w: &mut Writer,
    y: i8,
    section: Option<&Section>,
    entries: &[Written],
    (climate, biomes): (&Climate, &Biomes<u32>),
    longs: &mut Vec<u64>,
) {
    w.byte("Y", y);
    write_java(biomes, |b| climate.name(b), w);
    w.open("block_states");
    match section {
        Some(section) => {
            section.java_longs(longs);
            if !longs.is_empty() {
                w.longs("data", longs.iter().copied());
            }
            let each = || section.palette.iter().map(|n| &entries[*n as usize]);
            let names = each().all(|e| e.name.is_some());
            let tag = if names { STRING } else { COMPOUND };
            w.list("palette", tag, section.palette.len());
            for entry in each() {
                let name = entry.name.as_ref().filter(|_| names);
                w.out.extend_from_slice(name.unwrap_or(&entry.whole));
            }
        }
        // with nothing in it: a chunk the game saves has them all
        None => {
            w.list("palette", STRING, 1);
            w.text_value(AIR);
        }
    }
    w.close();
    w.close();
}

/// A chunk as the game saves it, its fields in the order of their names.
fn write_chunk(
    w: &mut Writer,
    (x, z): (i32, i32),
    (min_section, section_count): (i32, i32),
    data_version: i32,
    (sections, entries): (&[(i8, Section)], &[Written]),
    held: &[Nbt],
    climate: &Climate,
) {
    w.begin();
    w.int("DataVersion", data_version);
    w.open("Heightmaps");
    w.close();
    w.long("InhabitedTime", 0);
    w.long("LastUpdate", 0);
    w.list("PostProcessing", 0, 0);
    w.text("Status", "minecraft:full");
    w.list(
        "block_entities",
        if held.is_empty() { 0 } else { COMPOUND },
        held.len(),
    );
    held.iter().for_each(|be| w.value(be));
    w.list("block_ticks", 0, 0);
    w.list("fluid_ticks", 0, 0);
    // the game works out the light of what it did not light itself
    w.byte("isLightOn", 0);
    // from the lowest up, with any that are not there as empty ones; and what Bedrock has outside
    // that height, in its place, for the report to count
    let inside = |y: i32| y >= min_section && y < min_section + section_count;
    let outside = || sections.iter().filter(|(y, _)| !inside(i32::from(*y)));
    w.list(
        "sections",
        COMPOUND,
        section_count as usize + outside().count(),
    );
    let mut longs = Vec::new();
    for y in min_section..min_section + section_count {
        let there = sections.iter().find(|(sy, _)| i32::from(*sy) == y);
        let biomes = (climate, climate.at((x, z), y));
        write_section(
            w,
            y as i8,
            there.map(|(_, s)| s),
            entries,
            biomes,
            &mut longs,
        );
    }
    for (y, section) in outside() {
        let biomes = (climate, climate.at((x, z), i32::from(*y)));
        write_section(w, *y, Some(section), entries, biomes, &mut longs);
    }
    w.open("structures");
    w.open("References");
    w.close();
    w.open("starts");
    w.close();
    w.close();
    w.int("xPos", x);
    w.int("yPos", min_section);
    w.int("zPos", z);
    w.close();
}

/// The biomes of a dimension, by Bedrock's numbers; those nobody knows are already another.
struct Climate<'a> {
    /// Each chunk's, part by part from `lowest`.
    chunks: HashMap<(i32, i32), Vec<Biomes<u32>>>,
    lowest: i32,
    /// Where nothing says.
    other: Biomes<u32>,
    names: &'a Names,
}

/// Java's names of them, as a chunk has them.
type Names = HashMap<u32, String>;

/// One that no number is: what a dimension has where nothing says.
fn nothing_says(dim: i32) -> (u32, &'static str) {
    match dim {
        1 => (u32::MAX - 1, "minecraft:nether_wastes"),
        2 => (u32::MAX - 2, "minecraft:the_end"),
        _ => (u32::MAX, "minecraft:plains"),
    }
}

/// The name of each number that is known.
fn biome_names(known: &BTreeMap<u32, Biome>) -> Names {
    let each = known
        .iter()
        .map(|(n, b)| (*n, format!("minecraft:{}", b.java)));
    let others = [0, 1, 2].map(|dim| {
        let (number, name) = nothing_says(dim);
        (number, name.to_string())
    });
    each.chain(others).collect()
}

impl<'a> Climate<'a> {
    fn of(dim: i32, names: &'a Names) -> Climate<'a> {
        Climate {
            chunks: HashMap::new(),
            lowest: if dim == 0 { -4 } else { 0 },
            other: Biomes::one(nothing_says(dim).0),
            names,
        }
    }

    /// A part's; above the highest Bedrock has, the highest's.
    fn at(&self, chunk: (i32, i32), y: i32) -> &Biomes<u32> {
        let parts = self.chunks.get(&chunk).map(Vec::as_slice).unwrap_or(&[]);
        let i = usize::try_from(y - self.lowest).unwrap_or(0);
        parts.get(i).or(parts.last()).unwrap_or(&self.other)
    }

    fn name(&self, biome: &u32) -> &str {
        self.names.get(biome).map_or("", String::as_str)
    }

    /// Is what was read what was meant?
    fn is(&self, chunk: (i32, i32), y: i32, read: &Biomes<String>) -> bool {
        let meant = self.at(chunk, y);
        // the same list and the same places; or, with two numbers of one name, the same cubes
        let same = |i: usize| meant.of(i).map(|b| self.name(b)) == read.of(i).map(String::as_str);
        (meant.cells == read.cells
            && meant.palette.len() == read.palette.len()
            && (meant.palette.iter())
                .zip(&read.palette)
                .all(|(a, b)| self.name(a) == b))
            || (0..kebitx_world::biomes::CELLS).all(same)
    }
}

type RegionChunks = BTreeMap<(i32, i32), Vec<(i8, Section)>>;

/// A region file being made, and the chunks too large for it, each with its own name.
struct Region {
    table: Vec<u8>,
    outside: Vec<(String, Vec<u8>)>,
}

/// Chunks made on one core, one after another, compressed.
#[derive(Default)]
struct Packer {
    /// A chunk before it is compressed.
    raw: Writer,
    packed: Vec<u8>,
}

impl Packer {
    /// What `write` writes, compressed.
    fn pack(&mut self, write: impl FnOnce(&mut Writer)) -> &[u8] {
        self.raw.out.clear();
        self.packed.clear();
        write(&mut self.raw);
        zlib_into(&self.raw.out, Effort::FAST, &mut self.packed);
        &self.packed
    }
}

impl Region {
    fn new(expected: usize) -> Region {
        let mut table = Vec::with_capacity(SECTOR * (2 + expected * 2));
        table.resize(SECTOR * 2, 0);
        Region {
            table,
            outside: Vec::new(),
        }
    }

    /// Puts a compressed chunk in its place.
    fn add(&mut self, (x, z): (i32, i32), chunk: &[u8]) {
        let start = self.table.len();
        let mut sectors = (chunk.len() + 5).div_ceil(SECTOR);
        let (kind, inside) = if sectors > MAX_SECTORS {
            self.outside
                .push((format!("c.{x}.{z}.mcc"), chunk.to_vec()));
            sectors = 1;
            (ZLIB | EXTERNAL, &chunk[..0])
        } else {
            (ZLIB, chunk)
        };
        self.table
            .extend_from_slice(&(inside.len() as u32 + 1).to_be_bytes());
        self.table.push(kind);
        self.table.extend_from_slice(inside);
        self.table.resize(start + sectors * SECTOR, 0);
        let index = (x.rem_euclid(32) + z.rem_euclid(32) * 32) as usize * 4;
        let entry = (((start / SECTOR) as u32) << 8) | sectors as u32;
        self.table[index..index + 4].copy_from_slice(&entry.to_be_bytes());
    }

    /// Writes it in a folder, and reads it again. Returns how many bytes it is in all, and whether
    /// the files have them.
    fn save(&self, dir: &Path, (rx, rz): (i32, i32)) -> Result<(u64, bool), ConvertError> {
        let name = format!("r.{rx}.{rz}.mca");
        let outside = self.outside.iter().map(|(name, bytes)| (name, bytes));
        let (mut size, mut right) = (0, true);
        for (name, bytes) in std::iter::once((&name, &self.table)).chain(outside) {
            let path = dir.join(name);
            std::fs::write(&path, bytes).map_err(|e| ConvertError::write(&path, &e))?;
            right &= std::fs::read(&path).is_ok_and(|there| there == *bytes);
            size += bytes.len() as u64;
        }
        Ok((size, right))
    }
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
    /// Those of them that were there when it was read back.
    sections_seen: u64,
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
    /// Doors whose two halves were made to agree, and halves of beds given their colour.
    pub doors_joined: u64,
    pub beds_coloured: u64,
    /// Chunks with the biomes they had, and those of them read back as another.
    pub biomes: u64,
    pub biomes_wrong: u64,
    /// Bedrock's numbers of biomes nothing says the name of, and in how many chunks.
    pub biomes_unknown: BTreeMap<u32, u64>,
    /// Parts in a dimension Java does not have.
    pub other_dimensions: u64,
    /// Blocks read back and compared.
    pub verified: u64,
    /// Blocks that are not what they should be, and parts that should be there and are not.
    pub wrong: u64,
    pub missing_sections: u64,
    pub bytes: u64,
}

/// What the thread that wrote a band came to. A panic in it is a bug: it goes on here.
fn written_by(
    band: ScopedJoinHandle<Result<Converted, ConvertError>>,
) -> Result<Converted, ConvertError> {
    band.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}

impl Converted {
    /// With what [`Batch::write`] counted of a band.
    fn add_written(&mut self, band: Converted) {
        self.chunks += band.chunks;
        self.biomes += band.biomes;
        self.sections_seen += band.sections_seen;
        self.verified += band.verified;
        self.wrong += band.wrong;
        self.biomes_wrong += band.biomes_wrong;
        self.held_read_back += band.held_read_back;
        self.bytes += band.bytes;
        self.regions += band.regions;
    }

    /// Whether what was written is what is read: every block, block entity and entity.
    pub fn reads_back(&self) -> bool {
        self.wrong == 0
            && self.biomes_wrong == 0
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
    /// Which of Java's biomes each of Bedrock's numbers is.
    pub biomes: &'a BTreeMap<u32, Biome>,
}

/// What was read back of a world written, from one file of it.
#[derive(Default)]
struct Tally {
    seen: u64,
    verified: u64,
    wrong: u64,
    biomes_wrong: u64,
    /// Written over by each section.
    longs: Vec<u64>,
    indices: Vec<u16>,
    held: u64,
}

/// Every Java state of a conversion, each with its number: a world's list is short.
#[derive(Default, Clone)]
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

/// A part with its blocks in Java's words, and what there is to count of it.
struct Decided {
    /// `None`: nothing but air, which a chunk has anyway.
    section: Option<Section>,
    /// Which block, by its place in the tally; with water inside or not; and how many.
    counts: Vec<(u32, bool, u32)>,
    /// What else was inside some.
    lost: Vec<(String, u64)>,
}

/// Each of Bedrock's states, and what it is.
type Translated = HashMap<Arc<str>, Arc<Known>>;

/// What the blocks of a world are in Java, worked out the first time one is seen, on any core.
struct Dictionary<'a> {
    tables: &'a Tables<'a>,
    options: &'a ConvertOptions,
    /// No other conversion of this process has it: what a thread remembers is of this one.
    id: u64,
    inner: Mutex<(JavaWords, Translated)>,
    /// Java's air.
    air: u32,
}

/// By where a text is, which each thread has in a place of its own and gives every time; the text is
/// kept, so that no other can come to be there.
type Nearby = HashMap<*const u8, (Arc<str>, Arc<Known>)>;

thread_local! {
    static NEARBY: RefCell<(u64, Nearby)> = RefCell::default();
}

impl<'a> Dictionary<'a> {
    fn new(tables: &'a Tables<'a>, options: &'a ConvertOptions) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut words = JavaWords::default();
        let air = words.number(&BlockState {
            block: "air".to_string(),
            props: BTreeMap::new(),
        });
        Dictionary {
            tables,
            options,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            inner: Mutex::new((words, HashMap::new())),
            air,
        }
    }

    fn known(&self, text: &Arc<str>) -> Arc<Known> {
        let here = |(id, near): &(u64, Nearby)| {
            let known = near.get(&text.as_ptr()).filter(|_| *id == self.id);
            known.map(|(_, known)| known.clone())
        };
        if let Some(known) = NEARBY.with_borrow(here) {
            return known;
        }
        let known = self.look_up(text);
        NEARBY.with_borrow_mut(|(id, near)| {
            if *id != self.id {
                *id = self.id;
                near.clear();
            }
            near.insert(text.as_ptr(), (text.clone(), known.clone()));
        });
        known
    }

    fn look_up(&self, text: &Arc<str>) -> Arc<Known> {
        let inner = || self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = inner().1.get(text) {
            return known.clone();
        }
        let (states, options) = (self.tables.states, self.options);
        let (mut state, mut quality, dropped) = to_java(self.tables.blocks, states, text);
        // what rests on less is left out, if only what is proven was asked for
        if options.only_proven && quality == Quality::Likely {
            state = BlockState {
                block: "air".to_string(),
                props: BTreeMap::new(),
            };
            quality = Quality::NoPair;
        }
        let wet = with_water(states, &state, quality, self.tables.water_proven);
        let mut inner = inner();
        let (words, known) = &mut *inner;
        // another thread may have been faster
        if let Some(known) = known.get(text) {
            return known.clone();
        }
        let new = Arc::new(Known {
            index: known.len(),
            text: text.clone(),
            number: words.number(&state),
            quality,
            dropped,
            state,
            wet: wet.map(|(wet, quality)| (words.number(&wet), quality)),
        });
        known.insert(text.clone(), new.clone());
        new
    }

    fn decide(&self, part: Cooked) -> Decided {
        let palette: Vec<Arc<Known>> = part.texts.iter().map(|t| self.known(t)).collect();
        let mut out = Decided {
            section: None,
            counts: Vec::with_capacity(part.kinds.len()),
            lost: Vec::new(),
        };
        // each kind of block of the part is decided once, and counts for all there are
        let mut here = Vec::with_capacity(part.kinds.len());
        for (kind, count) in part.kinds.iter().zip(&part.counts) {
            let block = &palette[usize::from(kind.block)];
            let held = kind
                .inside
                .and_then(|i| part.inside.get(usize::from(i))?.as_deref());
            let wet = matches!(held, Some("minecraft:water" | "minecraft:flowing_water"));
            if let (false, Some(other)) = (wet, held.filter(|h| *h != "minecraft:air")) {
                out.lost.push((other.to_string(), u64::from(*count)));
            }
            out.counts.push((block.index as u32, wet, *count));
            here.push(match block.wet {
                Some((n, q)) if wet && (!self.options.only_proven || q == Quality::Proven) => n,
                _ => block.number,
            });
        }
        let section = part.section.renumbered(&here);
        out.section = (section.palette != [self.air]).then_some(section);
        out
    }
}

/// Dimension, x, y, z.
type Place4 = (i32, i32, i32, i32);
/// What goes in each chunk of each region, already in Java's words.
type HeldByRegion = BTreeMap<(i32, i32), BTreeMap<(i32, i32), Vec<Nbt>>>;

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
        // each pair of a block and what is inside it is a number: how many there are of each says
        // which are there, with no look at them one by one
        let wide = inside.len() + 1;
        let mut pairs = indices;
        if let Some(at) = &inside_at {
            for (pair, within) in pairs.iter_mut().zip(at) {
                *pair = u16::try_from(usize::from(*pair) * wide + usize::from(*within) + 1).ok()?;
            }
        }
        let wide = if inside_at.is_some() { wide } else { 1 };
        let mut there = vec![0u32; texts.len() * wide];
        for pair in &pairs {
            *there.get_mut(usize::from(*pair))? += 1;
        }
        let (mut kinds, mut counts) = (Vec::new(), Vec::new());
        let mut number_of = vec![0u16; there.len()];
        for (pair, count) in there.iter().enumerate().filter(|(_, n)| **n > 0) {
            number_of[pair] = kinds.len() as u16;
            kinds.push(PartKind {
                block: (pair / wide) as u16,
                inside: (pair % wide).checked_sub(1).map(|i| i as u16),
            });
            counts.push(*count);
        }
        // turned: Bedrock goes up first, and Java east
        let pairs: &[u16; SECTION_BLOCKS] = pairs.as_slice().try_into().ok()?;
        let mut blocks = vec![0u16; SECTION_BLOCKS];
        if kinds.len() > 1 {
            for (row, some) in blocks.as_chunks_mut::<16>().0.iter_mut().enumerate() {
                // y and z change places
                let from = row >> 4 | (row & 15) << 4;
                for (x, block) in some.iter_mut().enumerate() {
                    *block = number_of[usize::from(pairs[(x << 8 | from) & (SECTION_BLOCKS - 1)])];
                }
            }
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

fn is_lower(door: &BlockState) -> bool {
    door.props.get("half").is_some_and(|h| h == "lower")
}

/// Every half of a door there is, and where.
fn door_halves(
    by_dimension: &BTreeMap<i32, BTreeMap<(i32, i32), RegionChunks>>,
    entries: &[(Nbt, String)],
) -> BTreeMap<Place4, BlockState> {
    let halves: Vec<Option<BlockState>> = entries
        .iter()
        .map(|(_, text)| BlockState::from_counted(text))
        .map(|s| (s.block.ends_with("_door") && s.props.contains_key("half")).then_some(s))
        .collect();
    let half = |n: u32| halves.get(n as usize).and_then(Option::as_ref);
    let mut out = BTreeMap::new();
    for (dim, regions) in by_dimension {
        for ((cx, cz), sections) in regions.values().flatten() {
            for (sy, section) in sections {
                if !section.palette.iter().any(|n| half(*n).is_some()) {
                    continue;
                }
                for (i, number) in section.unpacked().into_iter().enumerate() {
                    let Some(state) = half(number) else { continue };
                    let i = i as i32;
                    let at = (
                        cx * 16 + (i & 15),
                        i32::from(*sy) * 16 + (i >> 8),
                        cz * 16 + (i >> 4 & 15),
                    );
                    out.insert((*dim, at.0, at.1, at.2), state.clone());
                }
            }
        }
    }
    out
}

/// Dimension -> region -> chunk -> its parts.
type Blocks = BTreeMap<i32, BTreeMap<(i32, i32), RegionChunks>>;

/// Whole regions of the new world, from what is read to what is checked.
#[derive(Default)]
struct Batch<'a> {
    blocks: Blocks,
    climates: BTreeMap<i32, Climate<'a>>,
    held: BTreeMap<i32, HeldByRegion>,
}

impl<'a> Batch<'a> {
    /// Puts other blocks where some were.
    fn rewrite(&mut self, words: &mut JavaWords, rewritten: BTreeMap<Place4, BlockState>) {
        let mut by_part: BTreeMap<Place4, Vec<(usize, BlockState)>> = BTreeMap::new();
        for ((dim, x, y, z), state) in rewritten {
            let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
            by_part
                .entry((dim, x >> 4, y >> 4, z >> 4))
                .or_default()
                .push((i, state));
        }
        for ((dim, cx, sy, cz), changes) in by_part {
            let section = self
                .blocks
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
    }

    /// Takes a region out, whole, to be ended later.
    fn take(&mut self, dim: i32, region: (i32, i32), names: &'a Names, to: &mut Batch<'a>) {
        if let Some(chunks) = self.blocks.get_mut(&dim).and_then(|r| r.remove(&region)) {
            if let Some(from) = self.climates.get_mut(&dim) {
                let there = to
                    .climates
                    .entry(dim)
                    .or_insert_with(|| Climate::of(dim, names));
                for at in chunks.keys() {
                    if let Some(parts) = from.chunks.remove(at) {
                        there.chunks.insert(*at, parts);
                    }
                }
            }
            to.blocks.entry(dim).or_default().insert(region, chunks);
        }
        if let Some(held) = self.held.get_mut(&dim).and_then(|h| h.remove(&region)) {
            to.held.entry(dim).or_default().insert(region, held);
        }
    }

    /// Writes each region's file. Its chunks are made and compressed on whichever core is free, a few at
    /// a time: a region has from one to a thousand. On the same core each is uncompressed again and
    /// read with the reader, and compared with what was meant, block by block; and the files, with
    /// what was to be in them.
    fn write(
        &mut self,
        to: &Path,
        info: &WorldInfo,
        words: &JavaWords,
        names: &'a Names,
        out: &mut Converted,
    ) -> Result<(), ConvertError> {
        let entries = Written::all(&words.entries);
        for (dim, regions) in &mut self.blocks {
            let Some((folder, height)) = dimension_of(*dim) else {
                continue;
            };
            let dir = folder_of(to, folder, "region");
            std::fs::create_dir_all(&dir).map_err(|e| ConvertError::write(&dir, &e))?;
            for sections in regions.values_mut().flat_map(|c| c.values_mut()) {
                sections.sort_by_key(|(y, _)| *y);
            }
            let climate = self
                .climates
                .entry(*dim)
                .or_insert_with(|| Climate::of(*dim, names));
            let climate = &*climate;
            let held_here = self.held.get(dim);
            type Sections = Vec<(i8, Section)>;
            type Place = (i32, i32);
            let chunks: Vec<(&Place, &Place, &Sections)> = regions
                .iter()
                .flat_map(|(region, chunks)| chunks.iter().map(move |(at, s)| (region, at, s)))
                .collect();
            let few: Vec<&[_]> = chunks.chunks(16).collect();
            let packed = par_map(&few, |some| {
                let (mut packer, mut tally) = (Packer::default(), Tally::default());
                let each = some.iter().map(|(region, at, sections)| {
                    let held = held_here.and_then(|h| h.get(*region)?.get(*at));
                    let held = held.map(Vec::as_slice).unwrap_or(&[]);
                    let chunk = packer.pack(|w| {
                        let version = info.data_version;
                        let blocks = (sections.as_slice(), entries.as_slice());
                        write_chunk(w, **at, height, version, blocks, held, climate);
                    });
                    tally.check((*dim, **at), chunk, sections, words, climate);
                    chunk.to_vec()
                });
                let made: Vec<Vec<u8>> = each.collect();
                (made, tally)
            });
            out.chunks += chunks.len() as u64;
            out.biomes += chunks
                .iter()
                .filter(|(_, at, _)| climate.chunks.contains_key(*at))
                .count() as u64;
            for (_, tally) in &packed {
                out.sections_seen += tally.seen;
                out.verified += tally.verified;
                out.wrong += tally.wrong;
                out.biomes_wrong += tally.biomes_wrong;
                out.held_read_back += tally.held;
            }
            // together again, region by region
            let mut made = packed.iter().flat_map(|(made, _)| made);
            type Chunks<'a> = Vec<(&'a Place, &'a Vec<u8>)>;
            let files: Vec<(&Place, Chunks)> = regions
                .iter()
                .map(|(region, chunks)| (region, chunks.keys().zip(made.by_ref()).collect()))
                .collect();
            let written = par_map(&files, |(at, chunks)| {
                let mut region = Region::new(chunks.len());
                for (at, chunk) in chunks {
                    region.add(**at, chunk);
                }
                region.save(&dir, **at)
            });
            for file in written {
                let (size, right) = file?;
                out.bytes += size;
                out.regions += 1;
                out.wrong += u64::from(!right) * SECTION_BLOCKS as u64;
            }
        }
        Ok(())
    }
}

impl Tally {
    /// Reads a chunk as it was written with the reader, and compares it with what was meant, in
    /// numbers: two texts are the same one when their numbers are.
    fn check(
        &mut self,
        (dim, at): (i32, (i32, i32)),
        chunk: &[u8],
        sections: &[(i8, Section)],
        words: &JavaWords,
        climate: &Climate,
    ) {
        let compare = |tally: &mut Tally,
                       _: i32,
                       x: i32,
                       y: i32,
                       z: i32,
                       read: &kebitx_world::java::Section| {
            let expected = sections.iter().find(|(sy, _)| i32::from(*sy) == y);
            let Some((_, section)) = expected.filter(|_| (x, z) == at) else {
                // the empty parts every chunk has
                if !(read.palette.len() == 1 && *read.palette[0] == *EMPTY) {
                    tally.wrong += SECTION_BLOCKS as u64;
                }
                return;
            };
            tally.seen += 1;
            let numbers: Vec<Option<u32>> = read
                .palette
                .iter()
                .map(|text| words.numbers.get(&**text).copied())
                .collect();
            // the same list and the same words: the same blocks, sixteen at a time
            section.java_longs(&mut tally.longs);
            let same_list = numbers.len() == section.palette.len()
                && numbers
                    .iter()
                    .zip(&section.palette)
                    .all(|(a, b)| *a == Some(*b));
            let words = read.longs().iter().map(|l| u64::from_be_bytes(*l));
            let right = if same_list && words.eq(tally.longs.iter().copied()) {
                SECTION_BLOCKS as u64
            } else {
                let whole = read.indices(&mut tally.indices);
                let is_it = |(should, index): &(u32, &u16)| {
                    numbers.get(usize::from(**index)) == Some(&Some(*should))
                };
                let each = section.unpacked().into_iter().zip(&tally.indices);
                each.filter(is_it).count() as u64 * u64::from(whole)
            };
            tally.verified += right;
            tally.wrong += SECTION_BLOCKS as u64 - right;
        };
        let biomes = |tally: &mut Tally, _: i32, x: i32, y: i32, z: i32, read: Biomes<String>| {
            tally.biomes_wrong += u64::from(!climate.is((x, z), y, &read));
        };
        let held = |tally: &mut Tally, _: i32, _: &Nbt, _: Option<&str>| tally.held += 1;
        let bad = kebitx_world::java::scan_chunk(dim, chunk, self, &compare, &biomes, &held);
        self.wrong += bad * SECTION_BLOCKS as u64;
    }
}

/// Where a dimension keeps what it has of a kind.
fn folder_of(world: &Path, dimension: &str, what: &str) -> PathBuf {
    let all = world.join("dimensions").join("minecraft");
    all.join(dimension).join(what)
}

/// Where the other half of a double chest is, by what this one says.
fn partner_of(held: &Held, (dim, x, y, z): Place4, state: &BlockState) -> Option<Place4> {
    let facing = state.props.get("facing")?;
    let half = state.props.get("type")?;
    [(0, -1), (1, 0), (0, 1), (-1, 0)]
        .into_iter()
        .find(|(dx, dz)| held.types.chest_half(facing, *dx, *dz) == Some(half.as_str()))
        .map(|(dx, dz)| (dim, x + dx as i32, y, z + dz as i32))
}

/// A half is joined only with the other: alone, Java would draw half a chest.
fn joined(held: &Held, halves: &BTreeMap<Place4, BlockState>, at: &Place4) -> bool {
    let Some(state) = halves.get(at) else {
        return false;
    };
    let other = partner_of(held, *at, state).and_then(|p| halves.get(&p));
    other.is_some_and(|o| {
        o.block == state.block
            && o.props.get("facing") == state.props.get("facing")
            && o.props.get("type") != state.props.get("type")
    })
}

/// Bedrock world to a new Java world. Nothing is changed in `source`.
///
/// It goes by bands of the world, as its database has them ([`scan_band`]): each is read, written,
/// read back and let go before the next, so what a world takes of memory is a part of it and not
/// all. A region with half a double chest whose other half is in another band waits for the end.
pub fn convert(
    source: &Path,
    to: &Path,
    info: &WorldInfo,
    tables: &Tables,
    options: &ConvertOptions,
    go: Go,
) -> Result<Converted, ConvertError> {
    let (table, states) = (tables.blocks, tables.states);
    let (held, beings) = (&tables.held, tables.entities);
    check_paths(source, to)?;
    let mut out = Converted::default();
    let mut db = Db::open(&source.join("db")).map_err(ConvertError::Read)?;
    std::fs::create_dir_all(to).map_err(|e| ConvertError::write(to, &e))?;
    let level = to.join("level.dat");
    std::fs::write(&level, level_dat(info)).map_err(|e| ConvertError::write(&level, &e))?;
    let shared = to.join("data").join("minecraft");
    std::fs::create_dir_all(&shared).map_err(|e| ConvertError::write(&shared, &e))?;
    let settings = shared.join("world_gen_settings.dat");
    std::fs::write(&settings, world_gen_settings(info))
        .map_err(|e| ConvertError::write(&settings, &e))?;

    // a world's list of states is short
    let dictionary = Dictionary::new(tables, options);
    // how many blocks of each, dry and with water: what that means is worked out once, at the end
    let mut tally: Vec<[u64; 2]> = Vec::new();
    let names = biome_names(tables.biomes);
    let mut unknown: BTreeMap<u32, u64> = BTreeMap::new();
    let mut actors: Vec<(i32, Nbt)> = Vec::new();
    // what waits for another band: regions, and the halves of chests in them
    let mut late = Batch::default();
    let mut halves_late: BTreeMap<Place4, BlockState> = BTreeMap::new();
    let bands = usize::from(BANDS);
    let of = (bands + 1) * 2;
    // a band is written, and read back, while the next one is read: neither leaves a core waiting.
    // One at a time, so that no more than two are in memory
    std::thread::scope(|s| {
        let mut writing: Option<ScopedJoinHandle<Result<Converted, ConvertError>>> = None;
        for band in 0..BANDS {
            let done = usize::from(band) * 2;
            let mut batch = Batch::default();
            // what blocks hold is kept until every block of the band is known
            let mut block_entities: Vec<(i32, Nbt)> = Vec::new();
            // ---- every part, in Java's words
            let Batch {
                blocks, climates, ..
            } = &mut batch;
            let mut climate = |dim: i32, x: i32, z: i32, mut parts: Vec<Biomes<u32>>| {
                if dimension_of(dim).is_none() {
                    return;
                }
                let here = climates
                    .entry(dim)
                    .or_insert_with(|| Climate::of(dim, &names));
                let is_known = |number: &u32| tables.biomes.contains_key(number);
                let mut odd: BTreeSet<u32> = BTreeSet::new();
                for part in &mut parts {
                    if !part.palette.iter().all(is_known) {
                        odd.extend(part.palette.iter().filter(|n| !is_known(n)));
                        let other = nothing_says(dim).0;
                        *part = part.map(|n| if is_known(n) { *n } else { other });
                    }
                }
                for number in odd {
                    *unknown.entry(number).or_default() += 1;
                }
                here.chunks.insert((x, z), parts);
            };
            let whole = scan_band(
                &mut db,
                band,
                &mut |_, _| go(Stage::Reading, done, of),
                &|dim, x, y, z, layer: &Layer| {
                    let part = dimension_of(dim)
                        .map(|_| Cooked::from_layer(layer).map(|part| dictionary.decide(part)));
                    (dim, x, y, z, part)
                },
                &mut |(dim, x, y, z, part): (i32, i32, i8, i32, Option<Option<Decided>>)| {
                    let Some(part) = part else {
                        out.other_dimensions += 1;
                        return;
                    };
                    let Some(part) = part else {
                        return;
                    };
                    for (index, wet, count) in part.counts {
                        let index = index as usize;
                        if tally.len() <= index {
                            tally.resize(index + 1, [0; 2]);
                        }
                        tally[index][usize::from(wet)] += u64::from(count);
                    }
                    for (other, count) in part.lost {
                        *out.inside_lost.entry(other).or_default() += count;
                    }
                    let Some(section) = part.section else {
                        return;
                    };
                    out.sections += 1;
                    blocks
                        .entry(dim)
                        .or_default()
                        .entry((x >> 5, z >> 5))
                        .or_default()
                        .entry((x, z))
                        .or_default()
                        .push((y, section));
                },
                Some(&mut climate),
                &mut |dim, be| block_entities.push((dim, be.clone())),
                &mut |dim, entity| actors.push((dim, entity.clone())),
            );
            if !whole {
                return Err(ConvertError::Cancelled);
            }
            let mut inner = dictionary
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let words = &mut inner.0;

            // ---- what the blocks hold, on the Java block written in their place
            let mut halves: BTreeMap<Place4, BlockState> = BTreeMap::new();
            let mut beds: BTreeMap<Place4, BlockState> = BTreeMap::new();
            if !options.block_entities {
                out.held_skipped += block_entities.len() as u64;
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
                let java_state = java_state_at(&batch.blocks, &words.entries, dim, x, y, z);
                let java_block = java_state
                    .as_ref()
                    .map_or_else(|| "air".to_string(), |s| s.block.clone());
                // the colour of a bed is in its block entity, and in Java in its name
                if let Some(state) = java_state.as_ref().filter(|s| s.block.ends_with("_bed")) {
                    let number = be.get("color").and_then(Nbt::as_i64).unwrap_or(0);
                    let color = u32::try_from(number)
                        .ok()
                        .and_then(|n| states.meant.colors.get(&n));
                    let named = color.map(|c| format!("{c}_bed"));
                    if let Some(block) = named.filter(|b| states.java.contains_key(b)) {
                        let props = state.props.clone();
                        beds.insert((dim, x, y, z), BlockState { block, props });
                        out.beds_coloured += 1;
                        continue;
                    }
                }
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
                            halves.insert((dim, x, y, z), joined);
                            out.held.chests_joined += 1;
                        }
                        None => out.held.chests_left_single += 1,
                    }
                }
                if let Some(java) = held.convert(be, &java_block, &mut out.held) {
                    batch
                        .held
                        .entry(dim)
                        .or_default()
                        .entry((x >> 9, z >> 9))
                        .or_default()
                        .entry((x >> 4, z >> 4))
                        .or_default()
                        .push(java);
                }
            }
            drop(block_entities);
            // a chest at the edge of the band, with its other half in another
            let far = |at: &Place4, state: &BlockState| {
                partner_of(held, *at, state).is_some_and(|p| band_of(p.1 >> 4) != band)
            };
            let edge: Vec<Place4> = halves
                .iter()
                .filter(|(at, state)| far(at, state))
                .map(|(at, _)| *at)
                .collect();
            for at in &edge {
                halves_late.extend(halves.remove_entry(at));
            }
            let alone: Vec<Place4> = halves
                .keys()
                .filter(|at| !joined(held, &halves, at))
                .copied()
                .collect();
            for at in alone {
                halves.remove(&at);
                out.held.chests_joined -= 1;
                out.held.chests_left_single += 1;
            }
            // a door's lower half says where it looks and whether it is open, and its upper one the
            // side of its hinges: in Java both halves say it all
            let mut rewritten = halves;
            let doors = door_halves(&batch.blocks, &words.entries);
            for (at, lower) in doors.iter().filter(|(_, s)| is_lower(s)) {
                let above = (at.0, at.1, at.2 + 1, at.3);
                let upper = doors
                    .get(&above)
                    .filter(|u| u.block == lower.block && !is_lower(u));
                let Some(upper) = upper else { continue };
                let (mut low, mut high) = (lower.clone(), upper.clone());
                let take = |from: &BlockState, to: &mut BlockState, prop: &str| {
                    if let Some(value) = from.props.get(prop) {
                        to.props.insert(prop.to_string(), value.clone());
                    }
                };
                take(upper, &mut low, "hinge");
                take(lower, &mut high, "facing");
                take(lower, &mut high, "open");
                out.doors_joined += 1;
                rewritten.insert(*at, low);
                rewritten.insert(above, high);
            }
            rewritten.extend(beds);
            batch.rewrite(words, rewritten);
            for (dim, x, _, z) in edge {
                batch.take(dim, (x >> 9, z >> 9), &names, &mut late);
            }

            // ---- the files, and what they say when they are read
            if !go(Stage::Writing, done + 1, of) {
                return Err(ConvertError::Cancelled);
            }
            if let Some(before) = writing.take() {
                out.add_written(written_by(before)?);
            }
            // the states known by now: more may come, and these stay as they are
            let (words, names) = (words.clone(), &names);
            writing = Some(s.spawn(move || {
                let mut out = Converted::default();
                batch.write(to, info, &words, names, &mut out)?;
                Ok(out)
            }));
        }
        if let Some(last) = writing {
            out.add_written(written_by(last)?);
        }
        Ok(())
    })?;
    drop(db);
    out.biomes_unknown = unknown;
    let (mut words, known) = dictionary
        .inner
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);

    // ---- the regions that waited
    let alone: Vec<Place4> = halves_late
        .keys()
        .filter(|at| !joined(held, &halves_late, at))
        .copied()
        .collect();
    for at in alone {
        halves_late.remove(&at);
        out.held.chests_joined -= 1;
        out.held.chests_left_single += 1;
    }
    late.rewrite(&mut words, halves_late);
    if !go(Stage::Writing, bands * 2, of) {
        return Err(ConvertError::Cancelled);
    }
    late.write(to, info, &words, &names, &mut out)?;
    drop(late);
    out.missing_sections = out.sections.saturating_sub(out.sections_seen);

    // ---- what there was of each block
    for block in known.values() {
        let [dry, wet] = tally.get(block.index).copied().unwrap_or_default();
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

    // ---- entities, in the chunk where they stand and in files of their own
    if !options.entities {
        out.beings_skipped = actors.len() as u64;
        actors.clear();
    }
    let mut beings_by: BTreeMap<i32, HeldByRegion> = BTreeMap::new();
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
    let mut packer = Packer::default();
    for (dim, regions) in &beings_by {
        let Some((folder, _)) = dimension_of(*dim) else {
            continue;
        };
        let dir = folder_of(to, folder, "entities");
        std::fs::create_dir_all(&dir).map_err(|e| ConvertError::write(&dir, &e))?;
        for (at, chunks) in regions {
            let mut region = Region::new(chunks.len());
            for ((x, z), list) in chunks {
                let chunk = packer.pack(|w| {
                    w.begin();
                    w.value(&compound(vec![
                        ("DataVersion", Nbt::Int(info.data_version)),
                        ("Position", Nbt::IntArray(vec![*x, *z])),
                        ("Entities", Nbt::List(list.clone())),
                    ]));
                });
                region.add((*x, *z), chunk);
            }
            out.bytes += region.save(&dir, *at)?.0;
        }
    }
    if !go(Stage::Checking, of - 1, of) {
        return Err(ConvertError::Cancelled);
    }
    out.beings_read_back = kebitx_world::java::count_entities(to);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::blocks::{build, Side};
    use crate::states::{proofs_from, BedrockPiece, GameProofs, JavaPiece, JavaProps, Key};
    use kebitx_world::java::for_each_section;

    /// A region with these chunks, compressed one by one.
    fn region_of(
        chunks: &RegionChunks,
        height: (i32, i32),
        data_version: i32,
        entries: &[Written],
        climate: &Climate,
    ) -> Region {
        let (mut region, mut packer) = (Region::new(chunks.len()), Packer::default());
        for (at, sections) in chunks {
            let chunk = packer.pack(|w| {
                write_chunk(
                    w,
                    *at,
                    height,
                    data_version,
                    (sections, entries),
                    &[],
                    climate,
                )
            });
            region.add(*at, chunk);
        }
        region
    }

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

    #[test]
    fn what_a_world_showed_reaches_java() {
        let learned = crate::learned::Learned::embedded();
        let mut java = kebitx_java_props();
        learned.extend_props(&mut java);
        let states = StateTable::new(GameProofs::default(), java).knowing(&learned);
        let table = table_with(&[
            ("oak_door", "wooden_door"),
            ("vine", "vine"),
            ("water", "water"),
            ("oak_leaves", "oak_leaves"),
        ]);
        let says = |text: &str| {
            let (state, quality, dropped) = to_java(&table, &states, text);
            (state.text(), quality, dropped)
        };
        let likely = |text: &str, java: &str| {
            assert_eq!(
                says(text),
                (java.to_string(), Quality::Likely, Vec::new()),
                "{text}"
            );
        };
        likely("minecraft:water|liquid_depth=9", "water[level=9]");
        likely(
            "minecraft:vine|vine_direction_bits=6",
            "vine[east=false,north=true,south=false,west=true]",
        );
        likely(
            "minecraft:torch|torch_facing_direction=west",
            "wall_torch[facing=east]",
        );
        likely(
            "minecraft:seagrass|sea_grass_type=double_bot",
            "tall_seagrass[half=lower]",
        );
        likely(
            "minecraft:bed|direction=3,head_piece_bit=1,occupied_bit=0",
            "white_bed[facing=east,occupied=false,part=head]",
        );
        likely(
            "minecraft:wooden_door|door_hinge_bit=0,minecraft:cardinal_direction=east,open_bit=1,upper_block_bit=0",
            "oak_door[facing=north,half=lower,hinge=left,open=true]",
        );
        // a number nobody saw is not made up
        assert_eq!(
            says("minecraft:vine|vine_direction_bits=x").1,
            Quality::Partial
        );
    }

    fn kebitx_java_props() -> crate::states::JavaProps {
        ["torch", "wall_torch", "seagrass"]
            .map(|b| (b.to_string(), BTreeMap::new()))
            .into()
    }

    #[test]
    fn a_part_has_its_chunks_biomes_and_where_nothing_says_its_dimensions() {
        let biome = |java: &str| Biome {
            java: java.to_string(),
            how: "seed".to_string(),
            agreed: 1,
            seen: 1,
        };
        let names = biome_names(&[(7, biome("river")), (16, biome("beach"))].into());
        let mut c = Climate::of(0, &names);
        c.chunks
            .insert((3, -1), vec![Biomes::one(7), Biomes::one(16)]);
        let name = |c: &Climate, at, y| c.name(&c.at(at, y).palette[0]).to_string();
        assert_eq!(name(&c, (3, -1), -4), "minecraft:river");
        assert_eq!(name(&c, (3, -1), -3), "minecraft:beach");
        assert_eq!(
            name(&c, (3, -1), 19),
            "minecraft:beach",
            "above what Bedrock says"
        );
        assert_eq!(name(&c, (0, 0), 0), "minecraft:plains");
        let nether = Climate::of(1, &names);
        assert_eq!(name(&nether, (0, 0), 0), "minecraft:nether_wastes");
        let read = |b: &str| Biomes::one(format!("minecraft:{b}"));
        assert!(c.is((3, -1), -4, &read("river")) && !c.is((3, -1), -4, &read("beach")));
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
        use kebitx_core::nbt::read_compound_big;
        let plain = java_palette_entry(&BlockState::from_java_text("minecraft:stone"));
        assert_eq!(plain.0, Nbt::String("minecraft:stone".to_string()));
        let with = java_palette_entry(&BlockState::from_java_text("minecraft:log[axis=y]"));
        assert_eq!(with.1, "minecraft:log|axis=y");
        let palette_of = |section: &Section, entries: &[(Nbt, String)]| match {
            let names = biome_names(&BTreeMap::new());
            let climate = Climate::of(0, &names);
            let (mut w, plains) = (Writer::default(), (&climate, climate.at((0, 0), 0)));
            w.begin();
            write_section(
                &mut w,
                0,
                Some(section),
                &Written::all(entries),
                plains,
                &mut Vec::new(),
            );
            read_compound_big(&w.out).unwrap().0
        }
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
            palette_of(&alone, &entries),
            [Nbt::String("minecraft:stone".to_string())]
        );
        // wrapped under an empty key beside one with properties, as a list holds one type
        let entries = [plain, with];
        let mut blocks = vec![0; SECTION_BLOCKS];
        blocks[1] = 1;
        let list = palette_of(&Section::pack(&blocks), &entries);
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
        let mut longs = Vec::new();
        one.java_longs(&mut longs);
        assert!(longs.is_empty());
        // two kinds: a bit each here, and 4 in Java, 16 to a long, 256 longs
        let mut blocks = vec![1u32; SECTION_BLOCKS];
        blocks[17] = 9;
        let two = Section::pack(&blocks);
        assert_eq!(two.data.len(), 64);
        two.java_longs(&mut longs);
        assert_eq!(longs.len(), 256);
        assert_eq!((longs[0], longs[1]), (0, 0x10));
        // up to eight, every number in its place in both
        for kinds in 2..=8u32 {
            let some: Vec<u32> = (0..SECTION_BLOCKS as u32)
                .map(|i| i * 7 % 31 % kinds)
                .collect();
            let packed = Section::pack(&some);
            packed.java_longs(&mut longs);
            assert_eq!(longs.len(), 256, "{kinds}");
            for (i, block) in some.iter().enumerate() {
                let place = longs[i / 16] >> (i % 16 * 4) & 15;
                assert_eq!(packed.palette[place as usize], *block);
                assert_eq!(packed.at(i), *block);
            }
        }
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
        let made = region_of(
            &chunks,
            (-4, 24),
            5023,
            &Written::all(&entries),
            &Climate::of(0, &biome_names(&BTreeMap::new())),
        );
        let (bytes, outside) = (made.table, made.outside);
        assert!(outside.is_empty());
        assert_eq!(bytes.len() % SECTOR, 0);
        std::fs::write(region.join("r.-1.-2.mca"), bytes).unwrap();

        let mut found = Vec::new();
        let mut sections_read = 0;
        for_each_section(&dir, &mut |dim, x, y, z, read| {
            sections_read += 1;
            if read.palette.len() == 1 {
                return; // the empty ones every chunk has
            }
            found.push((dim, x, y, z));
            let mut indices = Vec::new();
            assert!(read.indices(&mut indices));
            for (i, index) in indices.iter().enumerate() {
                let text = &*read.palette[usize::from(*index)];
                assert_eq!(text, entries[section.at(i) as usize].1);
                assert_eq!(read.at(i).map(|t| &**t), Some(text));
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
        let made = region_of(
            &chunks,
            (0, 1),
            5023,
            &Written::all(&entries),
            &Climate::of(0, &biome_names(&BTreeMap::new())),
        );
        let (bytes, outside) = (made.table, made.outside);
        assert_eq!(outside.len(), 1);
        std::fs::write(region.join("r.0.0.mca"), bytes).unwrap();
        std::fs::write(region.join(&outside[0].0), &outside[0].1).unwrap();
        let mut found = 0;
        for_each_section(&dir, &mut |_, _, _, _, read| found = read.palette.len()).unwrap();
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

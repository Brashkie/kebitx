//! What a Bedrock world has saved: chunks, blocks, entities and block entities.
//!
//! A key says what its value is. Named ones (`~local_player`, `actorprefix...`) are
//! looked at first; the rest of the keys are chunk coordinates: x and z, the dimension
//! unless it is the overworld, a tag, and for a part of a chunk its height.
//!
//! What is not understood is counted as such: a format it does not know is never
//! taken for an empty chunk.

use crate::biomes::{read_bedrock, Biomes};
use crate::kept::Kept;
use crate::leveldb::{Damage, Db};
use kebitx_core::filesystem::read_limited;
use kebitx_core::nbt::{compound_end, parse_level_dat, read_compound, write_compound, Nbt};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

const SUBCHUNK_BLOCKS: usize = 4096;
/// The names of what is not there, in either edition.
pub const AIR: [&str; 4] = [
    "minecraft:air",
    "air",
    "minecraft:cave_air",
    "minecraft:void_air",
];
const TAG_BLOCK_ENTITIES: u8 = 49;
const TAG_ENTITIES: u8 = 50;
const TAG_SUBCHUNK: u8 = 47;
/// A chunk's heights and, after them, its biomes.
const TAG_DATA_3D: u8 = 43;
/// What a chunk's tag can be: anything else with the same shape is not a chunk.
const CHUNK_TAGS: std::ops::RangeInclusive<u8> = 43..=65;
const OLD_VERSION_TAG: u8 = 118;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub min_x: i32,
    pub max_x: i32,
    pub min_z: i32,
    pub max_z: i32,
}

#[derive(Debug, Default)]
pub struct Dimension {
    /// A dimension a mod or a data pack adds has only this, and not a number of its own.
    pub name: Option<String>,
    pub chunks: u64,
    pub subchunks: u64,
    pub bounds: Bounds,
}

/// Bytes each kind of thing takes, uncompressed.
#[derive(Debug, Default)]
pub struct Sizes {
    pub terrain: u64,
    pub entities: u64,
    pub block_entities: u64,
    pub players: u64,
    pub other: u64,
}

#[derive(Debug, Default)]
pub struct World {
    pub java: bool,
    pub name: String,
    pub version: Option<String>,
    pub seed: Option<i64>,
    /// Where a new player appears, as the world says it.
    pub spawn: Option<[i32; 3]>,
    /// By dimension number: 0 overworld, 1 nether, 2 the end, and others past those.
    pub dimensions: BTreeMap<i32, Dimension>,
    /// Block id -> how many, from each chunk part's first layer.
    pub blocks: BTreeMap<String, u64>,
    /// `minecraft:oak_stairs|upside_down_bit=0,weirdo_direction=3` -> how many, from the
    /// same layer: `blocks`, with its states said. For Java, `Properties`.
    pub block_states: BTreeMap<String, u64>,
    /// `minecraft:stone_stairs|weirdo_direction` -> how it is saved: 1 a byte, 3 an int, 8 a
    /// string. Bedrock knows a state by its type too, so whoever writes one needs it.
    pub state_types: BTreeMap<String, u8>,
    /// Block -> how many of it have water inside them, in the second layer of their part.
    pub wet_blocks: BTreeMap<String, u64>,
    pub entities: BTreeMap<String, u64>,
    pub block_entities: BTreeMap<String, u64>,
    pub players: u64,
    pub sizes: Sizes,
    pub disk_bytes: u64,
    /// Chunk parts in an old format, not counted in `blocks`.
    pub old_subchunks: u64,
    /// Values that could not be understood.
    pub unreadable: u64,
    pub damage: Damage,
}

impl World {
    pub fn total_blocks(&self) -> u64 {
        self.blocks.values().sum()
    }

    /// What another part of the same world has, added to this one.
    fn add(&mut self, other: World) {
        let sum = |to: &mut BTreeMap<String, u64>, from: BTreeMap<String, u64>| {
            for (key, n) in from {
                *to.entry(key).or_default() += n;
            }
        };
        sum(&mut self.blocks, other.blocks);
        sum(&mut self.block_states, other.block_states);
        sum(&mut self.wet_blocks, other.wet_blocks);
        sum(&mut self.entities, other.entities);
        sum(&mut self.block_entities, other.block_entities);
        for (key, tag) in other.state_types {
            self.state_types.entry(key).or_insert(tag);
        }
        for (dim, part) in other.dimensions {
            self.dimensions.entry(dim).or_default().subchunks += part.subchunks;
        }
        let (to, from) = (&mut self.sizes, other.sizes);
        to.terrain += from.terrain;
        to.entities += from.entities;
        to.block_entities += from.block_entities;
        to.players += from.players;
        to.other += from.other;
        self.players += other.players;
        self.old_subchunks += other.old_subchunks;
        self.unreadable += other.unreadable;
    }

    /// Every kind of air: on any list it would be first, and it is what is not there.
    pub fn air_blocks(&self) -> u64 {
        AIR.iter().filter_map(|k| self.blocks.get(*k)).sum()
    }
}

/// What the name of a key says it holds.
#[derive(Debug, PartialEq, Eq)]
enum Key {
    Actor,
    Player,
    /// Lists of which actors are in a chunk: no data of their own.
    ActorIndex,
    Named,
    Chunk {
        x: i32,
        z: i32,
        dim: i32,
        tag: u8,
    },
}

fn i32_at(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn classify(key: &[u8]) -> Key {
    if key.starts_with(b"actorprefix") {
        return Key::Actor;
    }
    if key.starts_with(b"digp") {
        return Key::ActorIndex;
    }
    if key.starts_with(b"player") || key == b"~local_player" {
        return Key::Player;
    }
    if key.starts_with(b"map_") || key.starts_with(b"VILLAGE_") || key.starts_with(b"structure") {
        return Key::Named;
    }
    let shape = match key.len() {
        9 | 10 => Some((0, 8)),
        13 | 14 => i32_at(key, 8).map(|dim| (dim, 12)),
        _ => None,
    };
    if let Some((dim, tag_at)) = shape {
        let tag = key[tag_at];
        if CHUNK_TAGS.contains(&tag) || tag == OLD_VERSION_TAG {
            if let (Some(x), Some(z)) = (i32_at(key, 0), i32_at(key, 4)) {
                return Key::Chunk { x, z, dim, tag };
            }
        }
    }
    Key::Named
}

/// Each compound in a row, as the game saves block entities.
fn compounds(mut value: &[u8], mut each: impl FnMut(&Nbt)) -> bool {
    while !value.is_empty() {
        let Ok((nbt, used)) = read_compound(value) else {
            return false;
        };
        each(&nbt);
        value = &value[used..];
    }
    true
}

fn text_of<'a>(nbt: &'a Nbt, key: &str) -> Option<&'a str> {
    match nbt.get(key)? {
        Nbt::String(s) => Some(s),
        _ => None,
    }
}

/// A block and its states as one text, sorted, as `World::block_states` counts them.
pub fn counted_state(name: &str, states: Option<&Nbt>) -> String {
    let mut out = String::with_capacity(name.len() + 16);
    out.push_str(name);
    out.push('|');
    if let Some(Nbt::Compound(states)) = states {
        let mut first = true;
        for (key, value) in states {
            if let Some(value) = value.as_text() {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(key);
                out.push('=');
                out.push_str(&value);
            }
        }
    }
    out
}

/// The first layer of a chunk part: the blocks. A second one, if any, holds what is inside
/// them: the water of a waterlogged block.
pub struct Layer<'a> {
    palette: Vec<Arc<PaletteEntry>>,
    bits: usize,
    words: &'a [u8],
    inside: Option<Box<Layer<'a>>>,
}

/// A block and its states, as a palette has them.
struct PaletteEntry {
    nbt: Nbt,
    name: String,
    /// As `World::block_states` counts them.
    text: Arc<str>,
}

/// More than a world has, and no more than this is kept.
const MOST_KEPT: usize = 1 << 15;

/// The entries read, by their very bytes.
static READ: Kept<Arc<PaletteEntry>> = Kept::new(MOST_KEPT);

/// An entry of a palette at the start of `bytes`, and its size.
fn palette_entry(bytes: &[u8]) -> Result<(Arc<PaletteEntry>, usize), ()> {
    let raw = compound_end(bytes).map(|end| &bytes[..end]);
    let there = raw.and_then(|raw| READ.get(raw));
    if let (Some(entry), Some(raw)) = (there, raw) {
        return Ok((entry, raw.len()));
    }
    let (nbt, used) = read_compound(bytes).map_err(|_| ())?;
    let name = text_of(&nbt, "name").ok_or(())?.to_string();
    let text = counted_state(&name, nbt.get("states")).into();
    let entry = Arc::new(PaletteEntry { nbt, name, text });
    if raw.is_some_and(|raw| raw.len() == used) {
        READ.put(&bytes[..used], entry.clone());
    }
    Ok((entry, used))
}

/// One layer from `at`, and where it ends.
fn layer_at(value: &[u8], mut at: usize) -> Result<(Layer<'_>, usize), ()> {
    let header = *value.get(at).ok_or(())?;
    at += 1;
    if header & 1 != 0 {
        return Err(()); // runtime ids mean nothing outside a running game
    }
    let bits = usize::from(header >> 1);
    if !matches!(bits, 0 | 1 | 2 | 3 | 4 | 5 | 6 | 8 | 16) {
        return Err(());
    }
    let mut words: &[u8] = &[];
    // no bits at all: every block is the palette's only entry, and no words are saved
    if let Some(per_word) = 32usize.checked_div(bits) {
        let start = at;
        at = at
            .checked_add(SUBCHUNK_BLOCKS.div_ceil(per_word) * 4)
            .ok_or(())?;
        words = value.get(start..at).ok_or(())?;
    }
    // a uniform part may or may not say its palette has one entry
    let palette_size = if bits == 0 && value.get(at) == Some(&10) {
        1
    } else {
        let n = i32_at(value, at).ok_or(())?;
        at += 4;
        usize::try_from(n).map_err(|_| ())?
    };
    if palette_size == 0 || palette_size > SUBCHUNK_BLOCKS {
        return Err(());
    }
    let mut palette = Vec::with_capacity(palette_size);
    for _ in 0..palette_size {
        let (entry, used) = palette_entry(value.get(at..).ok_or(())?)?;
        palette.push(entry);
        at += used;
    }
    let layer = Layer {
        palette,
        bits,
        words,
        inside: None,
    };
    Ok((layer, at))
}

/// A chunk part's blocks, if it reads: damage and a format not known here are both `None`.
pub fn part_layer(value: &[u8]) -> Option<Layer<'_>> {
    first_layer(value).ok().flatten()
}

/// A chunk part's blocks, and what is inside them. `Err` is damage; `Ok(None)`, a format not
/// known here. With no layers the palette is empty: nothing but air, and nothing saved.
fn first_layer(value: &[u8]) -> Result<Option<Layer<'_>>, ()> {
    let (&version, _) = value.split_first().ok_or(())?;
    let (at, layers) = match version {
        1 => (1, 1),
        8 => (2, *value.get(1).ok_or(())?),
        9 => (3, *value.get(1).ok_or(())?),
        _ => return Ok(None),
    };
    if layers == 0 {
        return Ok(Some(Layer {
            palette: Vec::new(),
            bits: 0,
            words: &[],
            inside: None,
        }));
    }
    let (mut first, end) = layer_at(value, at)?;
    if layers >= 2 {
        // a second layer that does not read is damage, as the first would be
        let (inside, _) = layer_at(value, end)?;
        first.inside = Some(Box::new(inside));
    }
    Ok(Some(first))
}

impl<'a> Layer<'a> {
    /// What is inside the blocks, if this part saves it.
    pub fn inside(&self) -> Option<&Layer<'a>> {
        self.inside.as_deref()
    }
    pub fn palette_len(&self) -> usize {
        self.palette.len()
    }
    /// The block of an entry of the palette.
    pub fn name(&self, entry: usize) -> Option<&str> {
        Some(&self.palette.get(entry)?.name)
    }
    /// An entry of the palette, as the game saved it.
    pub fn entry(&self, entry: usize) -> Option<&Nbt> {
        Some(&self.palette.get(entry)?.nbt)
    }
    /// The block and its states, as `World::block_states` counts them. The same entry read again
    /// on the same thread gives the same text, not only an equal one.
    pub fn state_text(&self, entry: usize) -> Option<Arc<str>> {
        Some(self.palette.get(entry)?.text.clone())
    }
    /// How many blocks each entry of the palette has. `Err` is damage.
    fn counts(&self) -> Result<Vec<u64>, ()> {
        let mut counts = vec![0u64; self.palette.len()];
        if self.palette.is_empty() {
            return Ok(counts);
        }
        // counted from the words, with no list of where each block is
        let (words, _) = self.words.as_chunks::<4>();
        let mut four = [[0u32; 256]; 4];
        let done = match self.bits {
            0 => 0,
            1 => tally::<1, 32>(words, &mut four),
            2 => tally::<2, 16>(words, &mut four),
            3 => tally::<3, 10>(words, &mut four),
            4 => tally::<4, 8>(words, &mut four),
            5 => tally::<5, 6>(words, &mut four),
            6 => tally::<6, 5>(words, &mut four),
            8 => tally::<8, 4>(words, &mut four),
            _ => {
                for index in self.indices().ok_or(())? {
                    counts[usize::from(index)] += 1;
                }
                return Ok(counts);
            }
        };
        // what no word says is the first entry, as `indices` has it
        four[0][0] += (SUBCHUNK_BLOCKS - done) as u32;
        for entry in 0..256 {
            let n: u32 = four.iter().map(|f| f[entry]).sum();
            match counts.get_mut(entry) {
                Some(count) => *count = u64::from(n),
                // an index past the palette is damage
                None if n > 0 => return Err(()),
                None => {}
            }
        }
        Ok(counts)
    }
    /// The palette entry of each block: position `x * 256 + z * 16 + y` in the part.
    /// `None` is damage. A part with no layers has none.
    pub fn indices(&self) -> Option<Vec<u16>> {
        if self.palette.is_empty() {
            return Some(Vec::new());
        }
        let (words, _) = self.words.as_chunks::<4>();
        let mut out = vec![0u16; SUBCHUNK_BLOCKS];
        match self.bits {
            0 => {}
            1 => unpack::<1, 32>(words, &mut out),
            2 => unpack::<2, 16>(words, &mut out),
            3 => unpack::<3, 10>(words, &mut out),
            4 => unpack::<4, 8>(words, &mut out),
            5 => unpack::<5, 6>(words, &mut out),
            6 => unpack::<6, 5>(words, &mut out),
            8 => unpack::<8, 4>(words, &mut out),
            16 => unpack::<16, 2>(words, &mut out),
            _ => return None,
        }
        let highest = out.iter().fold(0, |most, index| most.max(*index));
        (usize::from(highest) < self.palette.len()).then_some(out)
    }
}

/// How many blocks have each number, of `PER` numbers of `BITS` bits in each word, and how many
/// blocks the words said. Each number in turn goes to one of four counts: the same number twice in a
/// row would otherwise wait for its own count to be written.
fn tally<const BITS: usize, const PER: usize>(
    words: &[[u8; 4]],
    four: &mut [[u32; 256]; 4],
) -> usize {
    let mask = (1u32 << BITS) - 1;
    let whole = (SUBCHUNK_BLOCKS / PER).min(words.len());
    for word in &words[..whole] {
        let word = u32::from_le_bytes(*word);
        for i in 0..PER {
            four[i % 4][(word >> (i * BITS) & mask) as usize] += 1;
        }
    }
    let mut done = whole * PER;
    // the last word of a width that does not divide the part has some to spare
    if let Some(word) = words.get(whole).filter(|_| done < SUBCHUNK_BLOCKS) {
        let word = u32::from_le_bytes(*word);
        for i in 0..SUBCHUNK_BLOCKS - done {
            four[i % 4][(word >> (i * BITS) & mask) as usize] += 1;
        }
        done = SUBCHUNK_BLOCKS;
    }
    done
}

/// `PER` numbers of `BITS` bits from each word, the lowest first. A loop for each width, where the
/// compiler knows both, is three times one that asks at every number: it becomes vectors.
fn unpack<const BITS: usize, const PER: usize>(words: &[[u8; 4]], out: &mut [u16]) {
    let mask = ((1u32 << BITS) - 1) as u16;
    let (whole, rest) = out.as_chunks_mut::<PER>();
    for (to, word) in whole.iter_mut().zip(words) {
        let word = u32::from_le_bytes(*word);
        for (i, to) in to.iter_mut().enumerate() {
            *to = (word >> (i * BITS)) as u16 & mask;
        }
    }
    // the last word of a width that does not divide the part has some to spare
    if let Some(word) = words.get(whole.len()) {
        let word = u32::from_le_bytes(*word);
        for (i, to) in rest.iter_mut().enumerate() {
            *to = (word >> (i * BITS)) as u16 & mask;
        }
    }
}

/// A chunk part as Bedrock saves it today (version 9): its height, one layer of blocks packed
/// in 32-bit words, and its palette, each entry a compound such as `{name, states, version}`.
/// `indices` are in Bedrock's order, `x * 256 + z * 16 + y`; with one entry, none are needed.
pub fn encode_part(y: i8, palette: &[Nbt], indices: &[u16]) -> Vec<u8> {
    encode_layers(y, &[(palette, indices)])
}

/// The same with more layers: the second holds what is inside the blocks of the first, the
/// water of a waterlogged one.
pub fn encode_layers(y: i8, layers: &[(&[Nbt], &[u16])]) -> Vec<u8> {
    let written: Vec<Vec<Vec<u8>>> = layers
        .iter()
        .map(|(palette, _)| palette.iter().map(write_compound).collect())
        .collect();
    let entries: Vec<Vec<&[u8]>> = written
        .iter()
        .map(|palette| palette.iter().map(Vec::as_slice).collect())
        .collect();
    let layers: Vec<(&[&[u8]], &[u16])> = entries
        .iter()
        .zip(layers)
        .map(|(palette, (_, indices))| (palette.as_slice(), *indices))
        .collect();
    encode_written_layers(y, &layers)
}

/// The same, of palettes whose entries are written already, each as [`write_compound`] writes it:
/// what writes many parts of the same states writes each state once.
pub fn encode_written_layers(y: i8, layers: &[(&[&[u8]], &[u16])]) -> Vec<u8> {
    let size = layers.iter().map(|(palette, _)| {
        1 + SUBCHUNK_BLOCKS / 2 * 4 + 4 + palette.iter().map(|e| e.len()).sum::<usize>()
    });
    let mut out = Vec::with_capacity(3 + size.sum::<usize>());
    out.extend_from_slice(&[9, layers.len() as u8, y as u8]);
    for (palette, indices) in layers {
        encode_layer(&mut out, palette, indices);
    }
    out
}

fn encode_layer(out: &mut Vec<u8>, palette: &[&[u8]], indices: &[u16]) {
    let needed = usize::BITS - palette.len().saturating_sub(1).leading_zeros();
    // the sizes the game reads, and nothing between them
    let bits = [0, 1, 2, 3, 4, 5, 6, 8, 16]
        .into_iter()
        .find(|b| *b as u32 >= needed)
        .unwrap_or(16);
    out.push((bits << 1) as u8);
    if let Some(per_word) = 32usize.checked_div(bits) {
        let end = out.len() + SUBCHUNK_BLOCKS.div_ceil(per_word) * 4;
        let indices = &indices[..indices.len().min(SUBCHUNK_BLOCKS)];
        match bits {
            1 => pack::<1, 32>(out, indices),
            2 => pack::<2, 16>(out, indices),
            3 => pack::<3, 10>(out, indices),
            4 => pack::<4, 8>(out, indices),
            5 => pack::<5, 6>(out, indices),
            6 => pack::<6, 5>(out, indices),
            8 => pack::<8, 4>(out, indices),
            _ => pack::<16, 2>(out, indices),
        }
        out.resize(end, 0);
    }
    out.extend_from_slice(&(palette.len() as i32).to_le_bytes());
    for entry in palette {
        out.extend_from_slice(entry);
    }
}

/// Indices of `BITS` each, `PER` to a word and the first lowest, as a loop of its own for each width:
/// the compiler then knows how many go in a word.
fn pack<const BITS: u32, const PER: usize>(out: &mut Vec<u8>, indices: &[u16]) {
    let word = |some: &[u16]| {
        some.iter()
            .rev()
            .fold(0u32, |w, i| w << BITS | u32::from(*i))
    };
    let (whole, rest) = indices.as_chunks::<PER>();
    for some in whole {
        out.extend_from_slice(&word(some).to_le_bytes());
    }
    if !rest.is_empty() {
        out.extend_from_slice(&word(rest).to_le_bytes());
    }
}

/// Counts the blocks of a chunk part. `Err` is damage; `Ok(false)`, a format not
/// known here.
fn count_subchunk(
    value: &[u8],
    blocks: &mut BTreeMap<String, u64>,
    block_states: &mut BTreeMap<String, u64>,
    state_types: &mut BTreeMap<String, u8>,
    wet_blocks: &mut BTreeMap<String, u64>,
) -> Result<bool, ()> {
    let Some(layer) = first_layer(value)? else {
        return Ok(false);
    };
    if let Some(inside) = layer.inside() {
        let (Some(blocks_at), Some(inside_at)) = (layer.indices(), inside.indices()) else {
            return Err(());
        };
        let water: Vec<bool> = (0..inside.palette.len())
            .map(|e| inside.name(e) == Some("minecraft:water"))
            .collect();
        let mut wet = vec![0u64; layer.palette.len()];
        for (b, i) in blocks_at.iter().zip(&inside_at) {
            if water.get(usize::from(*i)) == Some(&true) {
                *wet.get_mut(usize::from(*b)).ok_or(())? += 1;
            }
        }
        for (entry, n) in wet.into_iter().enumerate().filter(|(_, n)| *n > 0) {
            *wet_blocks
                .entry(layer.name(entry).ok_or(())?.to_string())
                .or_default() += n;
        }
    }
    let add = |map: &mut BTreeMap<String, u64>, key: &str, n: u64| match map.get_mut(key) {
        Some(sum) => *sum += n,
        None => {
            map.insert(key.to_string(), n);
        }
    };
    for (entry, count) in layer.palette.iter().zip(layer.counts()?) {
        if count == 0 {
            continue;
        }
        // a state already counted had its types looked at
        let states = entry.nbt.get("states");
        if let (Some(Nbt::Compound(states)), false) =
            (states, block_states.contains_key(&*entry.text))
        {
            for (key, value) in states {
                let tag = match value {
                    Nbt::Byte(_) => 1,
                    Nbt::Short(_) => 2,
                    Nbt::Int(_) => 3,
                    Nbt::Long(_) => 4,
                    Nbt::String(_) => 8,
                    _ => continue,
                };
                let name = &entry.name;
                state_types.entry(format!("{name}|{key}")).or_insert(tag);
            }
        }
        add(blocks, &entry.name, count);
        add(block_states, &entry.text, count);
    }
    Ok(true)
}

/// What [`scan`] tells of a chunk part: its dimension, x, its height in sixteens, z, and its blocks.
pub type PartVisit<'a> = dyn FnMut(i32, i32, i8, i32, &Layer) + 'a;
/// What [`scan`] tells of a block entity or an entity: its dimension, and itself.
pub type RecordVisit<'a> = dyn FnMut(i32, &Nbt) + 'a;

/// One reading of a world, for all it holds: each chunk part that can be read, each block
/// entity (its place is in it: `x`, `y`, `z`), and each entity with its dimension. An entity is
/// saved under its own key, and its dimension is where the game's index of each chunk's
/// entities lists it; older worlds kept them inside the chunk, so entities come last. What
/// cannot be read is passed over: `inspect` counts it. Reads, and never writes.
pub fn scan(
    world_dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
    part: &mut PartVisit,
    block_entity: &mut RecordVisit,
    actor: &mut RecordVisit,
) -> Result<bool, String> {
    let mut db = Db::open(&world_dir.join("db"))?;
    let mut records = Records::default();
    let finished = db.for_each(
        &mut |key, value| match classify(key) {
            Key::Chunk { x, z, dim, tag } if is_part(key, tag) => {
                if let Ok(Some(layer)) = first_layer(value) {
                    part(dim, x, key[key.len() - 1] as i8, z, &layer);
                }
            }
            kind => records.read(key, &kind, value),
        },
        step,
    );
    records.tell(block_entity, actor);
    Ok(finished)
}

/// What [`scan_parts`] makes of a chunk part, on any core: what [`PartVisit`] is told.
pub type PartWork<'a, T> = dyn Fn(i32, i32, i8, i32, &Layer) -> T + Sync + 'a;

/// What [`scan_parts`] tells of a chunk's biomes: its dimension, x, z, and each part's, from the
/// lowest.
pub type BiomesVisit<'a> = dyn FnMut(i32, i32, i32, Vec<Biomes<u32>>) + 'a;

/// [`scan`] on every core: `work` reads each chunk part on one of them, and `part` is given what
/// it made of each, in the order `scan` tells them, on this one. `biomes`, if they are wanted.
pub fn scan_parts<T: Send>(
    world_dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
    work: &PartWork<T>,
    part: &mut dyn FnMut(T),
    biomes: Option<&mut BiomesVisit>,
    block_entity: &mut RecordVisit,
    actor: &mut RecordVisit,
) -> Result<bool, String> {
    let mut db = Db::open(&world_dir.join("db"))?;
    let all = 0..=u8::MAX;
    Ok(scan_some(
        &mut db,
        all,
        step,
        work,
        part,
        biomes,
        block_entity,
        actor,
    ))
}

/// How many parts a world can be gone through in: see [`scan_band`].
pub const BANDS: u8 = 8;

/// The band a chunk is in. A key begins with the lowest byte of its chunk's x, so those of a band are
/// together in the database; and 32 chunks wide, they are whole regions of Java.
pub fn band_of(chunk_x: i32) -> u8 {
    (chunk_x & 255) as u8 / (u8::MAX / BANDS + 1)
}

/// [`scan_parts`] for one of a world's [`BANDS`]: each thing is in one and no other.
#[allow(clippy::too_many_arguments)]
pub fn scan_band<T: Send>(
    db: &mut Db,
    band: u8,
    step: &mut dyn FnMut(usize, usize) -> bool,
    work: &PartWork<T>,
    part: &mut dyn FnMut(T),
    biomes: Option<&mut BiomesVisit>,
    block_entity: &mut RecordVisit,
    actor: &mut RecordVisit,
) -> bool {
    let wide = u8::MAX / BANDS + 1;
    let first = band * wide..=band * wide + (wide - 1);
    scan_some(db, first, step, work, part, biomes, block_entity, actor)
}

#[allow(clippy::too_many_arguments)]
fn scan_some<T: Send>(
    db: &mut Db,
    first: std::ops::RangeInclusive<u8>,
    step: &mut dyn FnMut(usize, usize) -> bool,
    work: &PartWork<T>,
    part: &mut dyn FnMut(T),
    mut biomes: Option<&mut BiomesVisit>,
    block_entity: &mut RecordVisit,
    actor: &mut RecordVisit,
) -> bool {
    let mut records = Records::default();
    let with_biomes = biomes.is_some();
    let finished = db.map_some(
        first,
        &|live| {
            let (mut parts, mut here) = (Vec::new(), Records::default());
            let mut columns = Vec::new();
            for (key, value) in live {
                match classify(key) {
                    Key::Chunk { x, z, dim, tag } if is_part(key, tag) => {
                        if let Ok(Some(layer)) = first_layer(value) {
                            parts.push(work(dim, x, key[key.len() - 1] as i8, z, &layer));
                        }
                    }
                    Key::Chunk { x, z, dim, tag } if tag == TAG_DATA_3D => {
                        if let Some(b) = with_biomes.then(|| read_bedrock(value)).flatten() {
                            columns.push((dim, x, z, b));
                        }
                    }
                    kind => here.read(key, &kind, value),
                }
            }
            (parts, here, columns)
        },
        &mut |(parts, here, columns)| {
            parts.into_iter().for_each(&mut *part);
            if let Some(biomes) = &mut biomes {
                for (dim, x, z, column) in columns {
                    biomes(dim, x, z, column);
                }
            }
            records.add(here);
        },
        step,
    );
    records.tell(block_entity, actor);
    finished
}

/// A part's key has one more byte than a chunk's own.
fn is_part(key: &[u8], tag: u8) -> bool {
    tag == TAG_SUBCHUNK && matches!(key.len(), 10 | 14)
}

/// What a world holds that is not blocks, kept until all of it is read: where an entity is
/// comes apart from it.
#[derive(Default)]
struct Records {
    dims: std::collections::HashMap<Vec<u8>, i32>,
    actors: Vec<(Vec<u8>, Nbt)>,
    block_entities: Vec<(i32, Nbt)>,
    inside: Vec<(i32, Nbt)>,
}

impl Records {
    fn read(&mut self, key: &[u8], kind: &Key, value: &[u8]) {
        match kind {
            Key::ActorIndex => {
                let rest = &key[b"digp".len()..];
                let dim = if rest.len() == 12 {
                    i32_at(rest, 8).unwrap_or(0)
                } else {
                    0
                };
                let (ids, _) = value.as_chunks::<8>();
                for id in ids {
                    self.dims.insert(id.to_vec(), dim);
                }
            }
            Key::Actor => {
                if let Ok((nbt, _)) = read_compound(value) {
                    let id = key[b"actorprefix".len()..].to_vec();
                    self.actors.push((id, nbt));
                }
            }
            Key::Chunk { dim, tag, .. } => match *tag {
                TAG_BLOCK_ENTITIES => {
                    compounds(value, |nbt| self.block_entities.push((*dim, nbt.clone())));
                }
                TAG_ENTITIES => {
                    compounds(value, |nbt| self.inside.push((*dim, nbt.clone())));
                }
                _ => {}
            },
            _ => {}
        }
    }
    fn add(&mut self, other: Records) {
        self.dims.extend(other.dims);
        self.actors.extend(other.actors);
        self.block_entities.extend(other.block_entities);
        self.inside.extend(other.inside);
    }
    fn tell(&self, block_entity: &mut RecordVisit, actor: &mut RecordVisit) {
        for (dim, nbt) in &self.block_entities {
            block_entity(*dim, nbt);
        }
        for (id, nbt) in &self.actors {
            actor(self.dims.get(id).copied().unwrap_or(0), nbt);
        }
        for (dim, nbt) in &self.inside {
            actor(*dim, nbt);
        }
    }
}

/// Every block entity of a world, with its dimension: [`scan`] for those alone.
pub fn for_each_block_entity(world_dir: &Path, each: &mut RecordVisit) -> Result<bool, String> {
    scan(
        world_dir,
        &mut |_, _| true,
        &mut |_, _, _, _, _| {},
        each,
        &mut |_, _| {},
    )
}

/// Every entity of a world, with its dimension: [`scan`] for those alone.
pub fn for_each_actor(world_dir: &Path, each: &mut RecordVisit) -> Result<bool, String> {
    scan(
        world_dir,
        &mut |_, _| true,
        &mut |_, _, _, _, _| {},
        &mut |_, _| {},
        each,
    )
}

/// Every chunk part of a world, with its dimension and place: [`scan`] for those alone.
pub fn for_each_part(
    world_dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
    each: &mut PartVisit,
) -> Result<bool, String> {
    scan(world_dir, step, each, &mut |_, _| {}, &mut |_, _| {})
}

/// What a world's `level.dat` says of it, and nothing of what it holds: its name, seed,
/// version and spawn. It reads one small file, where `inspect` reads the whole world.
pub fn level_info(world_dir: &Path) -> World {
    let mut world = World::default();
    read_level_dat(world_dir, &mut world);
    world
}

fn read_level_dat(world_dir: &Path, world: &mut World) {
    world.name = world_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let Ok(bytes) = read_limited(&world_dir.join("level.dat"), 16 << 20) else {
        return;
    };
    let Ok(root) = parse_level_dat(&bytes) else {
        return;
    };
    if let Some(name) = text_of(&root, "LevelName").filter(|n| !n.trim().is_empty()) {
        world.name = name.to_string();
    }
    world.seed = root.get("RandomSeed").and_then(Nbt::as_i64);
    let spawn = |key: &str| {
        root.get(key)
            .and_then(Nbt::as_i64)
            .and_then(|v| i32::try_from(v).ok())
    };
    if let (Some(x), Some(y), Some(z)) = (spawn("SpawnX"), spawn("SpawnY"), spawn("SpawnZ")) {
        world.spawn = Some([x, y, z]);
    }
    if let Some(Nbt::List(parts)) = root.get("lastOpenedWithVersion") {
        let numbers: Vec<String> = parts
            .iter()
            .filter_map(Nbt::as_i64)
            .map(|n| n.to_string())
            .collect();
        // the game pads it with zeros
        let wanted = numbers.len().min(3);
        if wanted > 0 {
            world.version = Some(numbers[..wanted].join("."));
        }
    }
}

/// Reads a whole world folder. `step` is told how far along it is, and false stops
/// it: then `Ok(None)`. Reads, and never writes.
pub fn inspect(
    world_dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<World>, String> {
    let mut db = Db::open(&world_dir.join("db"))?;
    let mut world = World {
        disk_bytes: db.disk_bytes,
        ..Default::default()
    };
    read_level_dat(world_dir, &mut world);
    let mut chunks: HashSet<(i32, i32, i32)> = HashSet::new();
    let finished = db.map_live(
        &|live| {
            let (mut world, mut chunks) = (World::default(), HashSet::new());
            for (key, value) in live {
                count_record(key, value, &mut world, &mut chunks);
            }
            (world, chunks)
        },
        &mut |(part, here)| {
            world.add(part);
            chunks.extend(here);
        },
        step,
    );
    if !finished {
        return Ok(None);
    }
    for (dim, x, z) in chunks {
        let dimension = world.dimensions.entry(dim).or_default();
        let b = &mut dimension.bounds;
        if dimension.chunks == 0 {
            *b = Bounds {
                min_x: x,
                max_x: x,
                min_z: z,
                max_z: z,
            };
        } else {
            b.min_x = b.min_x.min(x);
            b.max_x = b.max_x.max(x);
            b.min_z = b.min_z.min(z);
            b.max_z = b.max_z.max(z);
        }
        dimension.chunks += 1;
    }
    world.damage = db.damage.clone();
    Ok(Some(world))
}

/// One key of a world and its value, counted.
fn count_record(
    key: &[u8],
    value: &[u8],
    world: &mut World,
    chunks: &mut HashSet<(i32, i32, i32)>,
) {
    let size = value.len() as u64;
    match classify(key) {
        Key::Actor => {
            world.sizes.entities += size;
            match read_compound(value) {
                Ok((nbt, _)) => {
                    let id = text_of(&nbt, "identifier").unwrap_or("?");
                    *world.entities.entry(id.to_string()).or_default() += 1;
                }
                Err(_) => world.unreadable += 1,
            }
        }
        Key::ActorIndex => world.sizes.entities += size,
        Key::Player => {
            world.sizes.players += size;
            world.players += 1;
        }
        Key::Named => world.sizes.other += size,
        Key::Chunk { x, z, dim, tag } => {
            let dimension = world.dimensions.entry(dim).or_default();
            chunks.insert((dim, x, z));
            match tag {
                TAG_SUBCHUNK => {
                    world.sizes.terrain += size;
                    dimension.subchunks += 1;
                    match count_subchunk(
                        value,
                        &mut world.blocks,
                        &mut world.block_states,
                        &mut world.state_types,
                        &mut world.wet_blocks,
                    ) {
                        Ok(true) => {}
                        Ok(false) => world.old_subchunks += 1,
                        Err(()) => world.unreadable += 1,
                    }
                }
                TAG_BLOCK_ENTITIES => {
                    world.sizes.block_entities += size;
                    let map = &mut world.block_entities;
                    let whole = compounds(value, |nbt| {
                        let id = text_of(nbt, "id").unwrap_or("?");
                        *map.entry(id.to_string()).or_default() += 1;
                    });
                    if !whole {
                        world.unreadable += 1;
                    }
                }
                TAG_ENTITIES => {
                    world.sizes.entities += size;
                    let map = &mut world.entities;
                    let whole = compounds(value, |nbt| {
                        let id = text_of(nbt, "identifier").unwrap_or("?");
                        *map.entry(id.to_string()).or_default() += 1;
                    });
                    if !whole {
                        world.unreadable += 1;
                    }
                }
                _ => world.sizes.terrain += size,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leveldb::tests::{batch, db_folder, log_file, table_file};

    /// A compound as the game saves it: strings and an int are all that is needed.
    fn nbt(fields: &[(&str, &str)]) -> Vec<u8> {
        let mut out = vec![10, 0, 0];
        for (key, value) in fields {
            out.push(8);
            out.extend_from_slice(&(key.len() as u16).to_le_bytes());
            out.extend_from_slice(key.as_bytes());
            out.extend_from_slice(&(value.len() as u16).to_le_bytes());
            out.extend_from_slice(value.as_bytes());
        }
        out.push(0);
        out
    }

    fn chunk_key(x: i32, z: i32, dim: i32, tag: u8, y: Option<i8>) -> Vec<u8> {
        let mut key = Vec::new();
        key.extend_from_slice(&x.to_le_bytes());
        key.extend_from_slice(&z.to_le_bytes());
        if dim != 0 {
            key.extend_from_slice(&dim.to_le_bytes());
        }
        key.push(tag);
        if let Some(y) = y {
            key.push(y as u8);
        }
        key
    }

    /// A chunk part with `palette`, whose first `stone` blocks are palette 1.
    fn subchunk(palette: &[&str], stone: usize, version: u8) -> Vec<u8> {
        let mut out = vec![version, 1];
        if version == 9 {
            out.push(4);
        }
        out.push(1 << 1); // one bit per block, saved with names
        for word in 0..128 {
            let mut w = 0u32;
            for bit in 0..32 {
                if word * 32 + bit < stone {
                    w |= 1 << bit;
                }
            }
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.extend_from_slice(&(palette.len() as i32).to_le_bytes());
        for name in palette {
            out.extend(nbt(&[("name", name)]));
        }
        out
    }

    #[test]
    fn counts_what_a_world_has() {
        let part = subchunk(&["minecraft:air", "minecraft:stone"], 100, 9);
        let uniform = {
            let mut out = vec![9, 1, 0, 0];
            out.extend_from_slice(&1i32.to_le_bytes());
            out.extend(nbt(&[("name", "minecraft:dirt")]));
            out
        };
        let uniform_no_count = {
            let mut out = vec![8, 1, 0];
            out.extend(nbt(&[("name", "minecraft:sand")]));
            out
        };
        let mut chests = nbt(&[("id", "Chest")]);
        chests.extend(nbt(&[("id", "Chest")]));
        chests.extend(nbt(&[("id", "Sign")]));
        let actor = nbt(&[("identifier", "minecraft:zombie")]);
        let keys = [
            (chunk_key(1, 2, 0, 47, Some(4)), part.clone()),
            (chunk_key(1, 2, 0, 47, Some(5)), uniform),
            (chunk_key(1, 2, 0, 47, Some(6)), uniform_no_count),
            (chunk_key(1, 2, 0, 44, None), vec![40]),
            (chunk_key(-3, 7, 0, 44, None), vec![40]),
            (chunk_key(9, 9, 1, 47, Some(0)), part),
            (chunk_key(1, 2, 0, 49, None), chests),
            (b"actorprefix\0\0\0\0\0\0\0\x01".to_vec(), actor.clone()),
            (b"actorprefix\0\0\0\0\0\0\0\x02".to_vec(), actor),
            (b"digp\x01\0\0\0\x02\0\0\0".to_vec(), vec![0; 8]),
            (b"~local_player".to_vec(), vec![1, 2, 3]),
            (b"player_server_abc".to_vec(), vec![4]),
            // the shape of a chunk key, and text
            (b"Overworld".to_vec(), vec![5]),
            (b"map_123456".to_vec(), vec![6]),
            // a format not known here is said, not taken for an empty part
            (chunk_key(1, 2, 0, 47, Some(7)), vec![2, 0, 0]),
            // and damage is said too
            (chunk_key(1, 2, 0, 47, Some(8)), vec![9, 1, 4, 3]),
        ];
        let entries: Vec<(&[u8], u64, bool, Vec<u8>)> = keys
            .iter()
            .enumerate()
            .map(|(i, (k, v))| (k.as_slice(), i as u64 + 1, true, v.clone()))
            .collect();
        let dir = db_folder("world", &[(1, 2, table_file(&entries, 4))], None);
        let world_dir = dir.with_extension("world");
        let _ = std::fs::remove_dir_all(&world_dir);
        std::fs::create_dir_all(&world_dir).unwrap();
        std::fs::rename(&dir, world_dir.join("db")).unwrap();

        let w = inspect(&world_dir, &mut |_, _| true).unwrap().unwrap();
        assert_eq!(w.blocks["minecraft:stone"], 200);
        assert_eq!(w.blocks["minecraft:air"], 2 * (4096 - 100));
        assert_eq!(w.blocks["minecraft:dirt"], 4096);
        assert_eq!(w.blocks["minecraft:sand"], 4096);
        // every block of every part understood is counted
        assert_eq!(w.total_blocks(), 4 * 4096);
        assert_eq!(w.old_subchunks, 1);
        assert_eq!(w.unreadable, 1);
        assert_eq!(w.entities["minecraft:zombie"], 2);
        assert_eq!(w.block_entities["Chest"], 2);
        assert_eq!(w.block_entities["Sign"], 1);
        assert_eq!(w.players, 2);
        let over = &w.dimensions[&0];
        assert_eq!(over.chunks, 2);
        assert_eq!(over.subchunks, 5);
        assert_eq!(
            over.bounds,
            Bounds {
                min_x: -3,
                max_x: 1,
                min_z: 2,
                max_z: 7
            }
        );
        assert_eq!(w.dimensions[&1].chunks, 1);
        assert!(w.sizes.other >= 2);
        std::fs::remove_dir_all(&world_dir).unwrap();
    }

    #[test]
    fn what_a_log_rewrote_is_counted_once() {
        let old = subchunk(&["minecraft:air", "minecraft:stone"], 4096, 8);
        let new = subchunk(&["minecraft:air", "minecraft:dirt"], 4096, 8);
        let key = chunk_key(0, 0, 0, 47, Some(0));
        let table = table_file(&[(key.as_slice(), 1, true, old)], 0);
        let log = log_file(&[batch(&[(key.as_slice(), Some(new.as_slice()))])]);
        let dir = db_folder("rewrite", &[(1, 2, table)], Some(log));
        let world_dir = dir.with_extension("world");
        let _ = std::fs::remove_dir_all(&world_dir);
        std::fs::create_dir_all(&world_dir).unwrap();
        std::fs::rename(&dir, world_dir.join("db")).unwrap();
        let w = inspect(&world_dir, &mut |_, _| true).unwrap().unwrap();
        assert_eq!(w.blocks.get("minecraft:stone"), None);
        assert_eq!(w.blocks["minecraft:dirt"], 4096);
        std::fs::remove_dir_all(&world_dir).unwrap();
    }

    #[test]
    fn a_folder_with_no_database_is_an_error_not_an_empty_world() {
        assert!(inspect(Path::new("no/such/world"), &mut |_, _| true).is_err());
    }

    #[test]
    fn any_bytes_in_a_chunk_part_are_only_an_error() {
        let good = subchunk(&["minecraft:air", "minecraft:stone"], 7, 9);
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..4000 {
            let mut changed = good.clone();
            for _ in 0..1 + next() % 6 {
                let at = next() as usize % changed.len();
                changed[at] = next() as u8;
            }
            let cut = next() as usize % (changed.len() + 1);
            let mut blocks = BTreeMap::new();
            let mut states = BTreeMap::new();
            let _ = count_subchunk(
                &changed[..cut],
                &mut blocks,
                &mut states,
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
            );
            let _ = count_subchunk(
                &changed,
                &mut blocks,
                &mut states,
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
            );
            let _ = classify(&changed[..cut.min(20)]);
        }
    }

    /// A real world, when one is named. It never changes what it reads.
    #[test]
    fn a_part_written_reads_back_the_same() {
        let entry = |name: &str| {
            Nbt::Compound(BTreeMap::from([
                ("name".to_string(), Nbt::String(name.to_string())),
                (
                    "states".to_string(),
                    Nbt::Compound(BTreeMap::from([(
                        "pillar_axis".to_string(),
                        Nbt::String("y".to_string()),
                    )])),
                ),
                ("version".to_string(), Nbt::Int(18_168_865)),
            ]))
        };
        // every size of palette the game reads, up to sixteen bits
        for kinds in [1usize, 2, 3, 5, 9, 17, 33, 65, 200, 4096] {
            let palette: Vec<Nbt> = (0..kinds)
                .map(|k| entry(&format!("minecraft:b{k}")))
                .collect();
            let indices: Vec<u16> = (0..SUBCHUNK_BLOCKS)
                .map(|i| (i * 7 % kinds) as u16)
                .collect();
            let bytes = encode_part(-4, &palette, &indices);
            let layer = first_layer(&bytes).unwrap().unwrap();
            assert_eq!(layer.palette_len(), kinds);
            assert_eq!(layer.indices().unwrap(), indices, "{kinds} kinds");
            assert_eq!(
                layer.name(kinds - 1),
                Some(format!("minecraft:b{}", kinds - 1).as_str())
            );
            assert_eq!(&*layer.state_text(0).unwrap(), "minecraft:b0|pillar_axis=y");
            // and counts as any part the game saved
            let (mut blocks, mut states) = (BTreeMap::new(), BTreeMap::new());
            let mut types = BTreeMap::new();
            assert_eq!(
                count_subchunk(
                    &bytes,
                    &mut blocks,
                    &mut states,
                    &mut types,
                    &mut BTreeMap::new()
                ),
                Ok(true)
            );
            assert_eq!(types.get("minecraft:b0|pillar_axis"), Some(&8));
            assert_eq!(blocks.values().sum::<u64>(), SUBCHUNK_BLOCKS as u64);
        }
    }

    #[test]
    fn two_layers_written_read_back_as_blocks_and_what_is_inside() {
        let named = |n: &str| {
            Nbt::Compound(BTreeMap::from([(
                "name".to_string(),
                Nbt::String(n.to_string()),
            )]))
        };
        let blocks = [named("minecraft:air"), named("minecraft:oak_stairs")];
        let inside = [named("minecraft:air"), named("minecraft:water")];
        let first: Vec<u16> = (0..SUBCHUNK_BLOCKS).map(|i| u16::from(i < 10)).collect();
        let second = first.clone();
        let bytes = encode_layers(2, &[(&blocks, &first), (&inside, &second)]);
        let layer = first_layer(&bytes).unwrap().unwrap();
        assert_eq!(layer.indices().unwrap(), first);
        let wet = layer.inside().unwrap();
        assert_eq!(wet.indices().unwrap(), second);
        assert_eq!(wet.name(1), Some("minecraft:water"));
    }

    #[test]
    fn a_second_layer_says_what_is_inside_the_blocks() {
        let mut value = subchunk(&["minecraft:air", "minecraft:oak_stairs"], 10, 9);
        value[1] = 2; // two layers
                      // the second: the first 10 blocks have water in them
        value.push(4 << 1);
        let mut words = vec![0u32; 512];
        for i in 0..10 {
            words[i / 8] |= 1 << ((i % 8) * 4);
        }
        for w in words {
            value.extend_from_slice(&w.to_le_bytes());
        }
        value.extend_from_slice(&2i32.to_le_bytes());
        value.extend(nbt(&[("name", "minecraft:air")]));
        value.extend(nbt(&[("name", "minecraft:water")]));
        let layer = first_layer(&value).unwrap().unwrap();
        let inside = layer.inside().expect("the second layer");
        let wet = inside.indices().unwrap();
        assert_eq!(wet.iter().filter(|i| **i == 1).count(), 10);
        assert_eq!(inside.name(1), Some("minecraft:water"));
        // a second layer cut short is damage, as a first one would be
        assert!(first_layer(&value[..value.len() - 3]).is_err());
    }

    #[test]
    fn a_part_says_where_each_block_is() {
        let world = std::env::temp_dir().join(format!("kebitx-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&world);
        let value = subchunk(&["minecraft:air", "minecraft:stone"], 100, 9);
        let key = chunk_key(3, -2, 1, TAG_SUBCHUNK, Some(-4));
        let dir = db_folder(
            "parts",
            &[],
            Some(log_file(&[batch(&[(
                key.as_slice(),
                Some(value.as_slice()),
            )])])),
        );
        std::fs::create_dir_all(&world).unwrap();
        std::fs::rename(&dir, world.join("db")).unwrap();
        let mut found = Vec::new();
        for_each_part(&world, &mut |_, _| true, &mut |dim, x, y, z, layer| {
            assert!(layer.inside().is_none(), "one layer only");
            let indices = layer.indices().unwrap();
            let stone = indices.iter().filter(|i| **i == 1).count();
            found.push((
                dim,
                x,
                y,
                z,
                indices.len(),
                stone,
                layer.name(1).map(str::to_string),
            ));
        })
        .unwrap();
        std::fs::remove_dir_all(&world).unwrap();
        assert_eq!(
            found,
            [(1, 3, -4, -2, 4096, 100, Some("minecraft:stone".to_string()))]
        );
    }

    #[test]
    fn a_real_world_when_there_is_one() {
        let Some(path) = std::env::var_os("KEBITX_TEST_WORLD") else {
            return;
        };
        let w = inspect(Path::new(&path), &mut |_, _| true)
            .unwrap()
            .unwrap();
        assert_eq!(w.damage, Damage::default());
        assert_eq!(w.unreadable, 0);
        let parts: u64 = w.dimensions.values().map(|d| d.subchunks).sum();
        // every part read has exactly its 4096 blocks
        assert_eq!(w.total_blocks(), (parts - w.old_subchunks) * 4096);
    }
}

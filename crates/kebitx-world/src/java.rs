//! What a Java world has saved: its region files, read with kebitx's own code.
//!
//! A region file (`r.X.Z.mca`) has a table of 1024 chunks, each one compressed NBT.
//! The names read here are the ones in the game's own classes (`SerializableChunkData`,
//! `RegionFileVersion`, `LevelResource`), and these layouts are known:
//!
//! - since 26.1, `dimensions/<namespace>/<key>/{region,entities}` and `players/data`;
//! - before it, `region`, `DIM-1/region`, `DIM1/region` and `playerdata`, with entities
//!   in `entities` since 1.17, or inside each chunk before that.
//!
//! Chunks saved since 1.18 hold `sections`; before, a `Level` compound with `Sections`.
//! Since 1.13 a section has a palette; before, numbers this does not translate, so
//! those are counted as an old format. Nothing here writes.
//!
//! [`for_each_section`] says where each block is, for those saved since 1.18.

use crate::bedrock::{counted_state, Bounds, Dimension, World};
use crate::biomes::{read_java, Biomes};
use crate::kept::Kept;
use kebitx_core::codec::inflate::{gunzip, zlib_decompress};
use kebitx_core::filesystem::{all_files, read_limited};
use kebitx_core::nbt::{read_compound_big, Nbt};
use kebitx_core::nbt_raw::{Raw, LIST, LONGS};
use kebitx_core::par::{par_map, threads};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SECTOR: usize = 4096;
const CHUNKS_IN_REGION: usize = 1024;
const SECTION_BLOCKS: usize = 4096;
/// More than any chunk or region of a real world: past this it is damage.
const MAX_CHUNK: usize = 256 << 20;
const MAX_REGION: u64 = 2 << 30;
/// The first data version whose indices do not cross from one long to the next
/// (20w17a, on the way to 1.16).
const FIRST_UNCROSSED: i64 = 2529;

/// Is this folder a Java world? Its `level.dat` is compressed; Bedrock's is not.
pub fn is_world(dir: &Path) -> bool {
    let Ok(bytes) = read_limited(&dir.join("level.dat"), 64 << 20) else {
        return false;
    };
    bytes.starts_with(&[0x1f, 0x8b]) && !dir.join("db").is_dir()
}

struct DimensionFolder {
    number: i32,
    name: Option<String>,
    root: PathBuf,
}

/// Where each dimension keeps its files, in whichever layout this world has.
fn dimension_folders(world: &Path) -> Vec<DimensionFolder> {
    let mut out = Vec::new();
    let mut custom = 1000;
    if let Ok(namespaces) = std::fs::read_dir(world.join("dimensions")) {
        let mut namespaces: Vec<PathBuf> = namespaces.flatten().map(|e| e.path()).collect();
        namespaces.sort();
        for namespace in namespaces {
            let Ok(keys) = std::fs::read_dir(&namespace) else {
                continue;
            };
            let mut keys: Vec<PathBuf> = keys.flatten().map(|e| e.path()).collect();
            keys.sort();
            for root in keys {
                let text = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string());
                let (Some(ns), Some(key)) = (text(&namespace), text(&root)) else {
                    continue;
                };
                let (number, name) = match (ns.as_str(), key.as_str()) {
                    ("minecraft", "overworld") => (0, None),
                    ("minecraft", "the_nether") => (1, None),
                    ("minecraft", "the_end") => (2, None),
                    _ => {
                        custom += 1;
                        (custom, Some(format!("{ns}:{key}")))
                    }
                };
                out.push(DimensionFolder { number, name, root });
            }
        }
    }
    for (number, sub) in [(0, ""), (1, "DIM-1"), (2, "DIM1")] {
        let root = if sub.is_empty() {
            world.to_path_buf()
        } else {
            world.join(sub)
        };
        if root.join("region").is_dir() && !out.iter().any(|d| d.number == number) {
            out.push(DimensionFolder {
                number,
                name: None,
                root,
            });
        }
    }
    out
}

fn region_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "mca"))
        .collect();
    files.sort();
    files
}

/// `r.-1.2.mca` -> (-1, 2).
fn region_position(path: &Path) -> Option<(i32, i32)> {
    let name = path.file_name()?.to_str()?;
    let mut parts = name.strip_prefix("r.")?.strip_suffix(".mca")?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

// ------------------------------------------------------------------ LZ4

/// One LZ4 block into `out`, with nothing read outside either. `None` on damage.
fn lz4_block(src: &[u8], size: usize, out: &mut Vec<u8>) -> Option<()> {
    let start = out.len();
    let mut at = 0;
    while at < src.len() {
        let token = *src.get(at)?;
        at += 1;
        let extended = |base: usize, at: &mut usize| -> Option<usize> {
            let mut n = base;
            if base == 15 {
                loop {
                    let more = *src.get(*at)?;
                    *at += 1;
                    n = n.checked_add(usize::from(more))?;
                    if more != 255 {
                        break;
                    }
                }
            }
            Some(n)
        };
        let literals = extended(usize::from(token >> 4), &mut at)?;
        let end = at.checked_add(literals)?;
        out.extend_from_slice(src.get(at..end)?);
        at = end;
        if at == src.len() {
            break; // the last sequence has literals only
        }
        let distance = usize::from(u16::from_le_bytes([*src.get(at)?, *src.get(at + 1)?]));
        at += 2;
        let length = extended(usize::from(token & 15), &mut at)?.checked_add(4)?;
        let written = out.len() - start;
        if distance == 0 || distance > written || written.checked_add(length)? > size {
            return None;
        }
        // byte by byte: the copy may run over what it has just written
        let from = out.len() - distance;
        for i in 0..length {
            out.push(out[from + i]);
        }
    }
    (out.len() - start == size).then_some(())
}

/// The block stream of lz4-java, which is what the game writes: not LZ4's own frame
/// format. Its checksums are not verified: NBT that does not parse is reported anyway.
fn lz4_stream(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    const HEADER: usize = 21;
    let mut out = Vec::new();
    let mut at = 0usize;
    loop {
        let header = data.get(at..at.checked_add(HEADER)?)?;
        if &header[..8] != b"LZ4Block" {
            return None;
        }
        let method = header[8] & 0xF0;
        let stored = u32::from_le_bytes(header[9..13].try_into().ok()?) as usize;
        let size = u32::from_le_bytes(header[13..17].try_into().ok()?) as usize;
        at += HEADER;
        if size == 0 && stored == 0 {
            return Some(out);
        }
        if out.len().checked_add(size)? > limit {
            return None;
        }
        let body = data.get(at..at.checked_add(stored)?)?;
        match method {
            0x10 => {
                if stored != size {
                    return None;
                }
                out.extend_from_slice(body);
            }
            0x20 => lz4_block(body, size, &mut out)?,
            _ => return None,
        }
        at += stored;
    }
}

fn decompress(kind: u8, data: &[u8]) -> Option<Vec<u8>> {
    match kind {
        1 => gunzip(data, MAX_CHUNK).ok(),
        2 => zlib_decompress(data, MAX_CHUNK).ok(),
        3 => Some(data.to_vec()),
        4 => lz4_stream(data, MAX_CHUNK),
        _ => None,
    }
}

// ------------------------------------------------------------------ regions

/// Each chunk of a region file, uncompressed: `visit(index, bytes)`. Returns how
/// many could not be read. `index` says x and z within the region.
fn each_chunk(path: &Path, visit: &mut dyn FnMut(usize, &[u8])) -> u64 {
    let Ok(file) = read_limited(path, MAX_REGION) else {
        return 1;
    };
    // an empty region file is what the game leaves when nothing was saved in it
    if file.is_empty() {
        return 0;
    }
    let Some(table) = file.get(..SECTOR) else {
        return 1;
    };
    let position = region_position(path);
    let mut unreadable = 0;
    for index in 0..CHUNKS_IN_REGION {
        let at = index * 4;
        let entry = u32::from_be_bytes([table[at], table[at + 1], table[at + 2], table[at + 3]]);
        let (offset, sectors) = ((entry >> 8) as usize, entry & 255);
        if offset == 0 && sectors == 0 {
            continue;
        }
        let read = (|| -> Option<Vec<u8>> {
            let start = offset.checked_mul(SECTOR)?;
            let length = u32::from_be_bytes(file.get(start..start + 4)?.try_into().ok()?) as usize;
            let kind = *file.get(start + 4)?;
            if kind & 0x80 != 0 {
                // too large for the region: in a file of its own beside it
                let (rx, rz) = position?;
                let x = rx.checked_mul(32)?.checked_add((index % 32) as i32)?;
                let z = rz.checked_mul(32)?.checked_add((index / 32) as i32)?;
                let outside = path.parent()?.join(format!("c.{x}.{z}.mcc"));
                let bytes = read_limited(&outside, MAX_REGION).ok()?;
                return decompress(kind & 0x7F, &bytes);
            }
            let body = file.get(start + 5..start.checked_add(4)?.checked_add(length)?)?;
            decompress(kind, body)
        })();
        match read {
            Some(bytes) => visit(index, &bytes),
            None => unreadable += 1,
        }
    }
    unreadable
}

fn text<'a>(nbt: &'a Nbt, key: &str) -> Option<&'a str> {
    match nbt.get(key)? {
        Nbt::String(s) => Some(s),
        _ => None,
    }
}

fn list<'a>(nbt: &'a Nbt, key: &str) -> &'a [Nbt] {
    match nbt.get(key) {
        Some(Nbt::List(items)) => items,
        _ => &[],
    }
}

/// A block of a palette, and its properties, in every form the game has written:
///
/// - `"minecraft:air"`, since 26, when no block of the palette has properties;
/// - `{"": "minecraft:air"}`, the same in a palette where another block has them, because a
///   list holds one type of thing;
/// - `{id, properties}`, since 26;
/// - `{Name, Properties}`, before it.
pub fn palette_entry(entry: &Nbt) -> Option<(&str, Option<&Nbt>)> {
    if let Nbt::String(name) = entry {
        return Some((name, None));
    }
    if let Some(name) = text(entry, "") {
        return Some((name, None));
    }
    let name = text(entry, "id").or_else(|| text(entry, "Name"))?;
    let props = entry.get("properties").or_else(|| entry.get("Properties"));
    Some((name, props))
}

/// `PER` numbers of `BITS` bits from each long, the lowest first: a loop for each width, which the
/// compiler makes vectors of.
fn unpack<const BITS: usize, const PER: usize>(longs: &[[u8; 8]], out: &mut [u16]) {
    let mask = (1u64 << BITS) - 1;
    let (whole, rest) = out.as_chunks_mut::<PER>();
    for (to, long) in whole.iter_mut().zip(longs) {
        let long = u64::from_be_bytes(*long);
        for (i, to) in to.iter_mut().enumerate() {
            *to = (long >> (i * BITS) & mask) as u16;
        }
    }
    // the last long of a width that does not divide the section has some to spare
    if let Some(long) = longs.get(whole.len()) {
        let long = u64::from_be_bytes(*long);
        for (i, to) in rest.iter_mut().enumerate() {
            *to = (long >> (i * BITS) & mask) as u16;
        }
    }
}

/// One more of `key`; a key already there is not made again.
fn add(map: &mut BTreeMap<String, u64>, key: &str, n: u64) {
    match map.get_mut(key) {
        Some(count) => *count += n,
        None => {
            map.insert(key.to_string(), n);
        }
    }
}

/// The blocks of a section's palette and packed indices, as they lie in the chunk. `Err` is damage.
fn count_section(
    palette: Option<Raw>,
    data: Option<Raw>,
    data_version: i64,
    blocks: &mut BTreeMap<String, u64>,
    block_states: &mut BTreeMap<String, u64>,
) -> Result<(), ()> {
    // each entry as its state, read once for the whole world
    let mut states: Vec<Arc<str>> = Vec::new();
    let mut whole = true;
    if let Some(palette) = palette.filter(|p| p.tag == LIST) {
        palette.items(|entry| match block_text(&entry) {
            Some(text) => states.push(text),
            None => whole = false,
        });
    }
    if !whole || states.is_empty() {
        return Err(());
    }
    let name = |i: usize| states[i].split('|').next().unwrap_or_default();
    let longs: &[[u8; 8]] = match data {
        Some(data) if data.tag == LONGS => data.longs().ok_or(())?,
        // the game itself refuses this: "Missing values for non-zero storage"
        Some(_) => return Err(()),
        None if states.len() == 1 => {
            add(blocks, name(0), SECTION_BLOCKS as u64);
            add(block_states, &states[0], SECTION_BLOCKS as u64);
            return Ok(());
        }
        None => return Err(()),
    };
    let long = |i: usize| u64::from_be_bytes(longs[i]);
    // never fewer than 4 bits an index, whatever the palette
    let bits = (usize::BITS - (states.len() - 1).leading_zeros()).max(4) as usize;
    if bits > 16 {
        return Err(());
    }
    let mask = (1u64 << bits) - 1;
    let mut counts = vec![0u64; states.len()];
    if data_version >= FIRST_UNCROSSED {
        let per_long = 64 / bits;
        if longs.len() != SECTION_BLOCKS.div_ceil(per_long) {
            return Err(());
        }
        let mut left = SECTION_BLOCKS;
        for i in 0..longs.len() {
            let mut word = long(i);
            for _ in 0..per_long.min(left) {
                *counts.get_mut((word & mask) as usize).ok_or(())? += 1;
                word >>= bits;
            }
            left = left.saturating_sub(per_long);
        }
    } else {
        // before 1.16, one index may start in a long and end in the next
        if longs.len() != (SECTION_BLOCKS * bits).div_ceil(64) {
            return Err(());
        }
        for block in 0..SECTION_BLOCKS {
            let bit = block * bits;
            let (word, shift) = (bit / 64, bit % 64);
            let mut value = long(word) >> shift;
            if shift + bits > 64 {
                value |= long(word + 1) << (64 - shift);
            }
            *counts.get_mut((value & mask) as usize).ok_or(())? += 1;
        }
    }
    for (i, count) in counts.into_iter().enumerate() {
        if count > 0 {
            add(blocks, name(i), count);
            add(block_states, &states[i], count);
        }
    }
    Ok(())
}

/// What one region file adds, to fold into the world.
#[derive(Default)]
struct Part {
    number: i32,
    name: Option<String>,
    dimension: Dimension,
    blocks: BTreeMap<String, u64>,
    block_states: BTreeMap<String, u64>,
    entities: BTreeMap<String, u64>,
    block_entities: BTreeMap<String, u64>,
    terrain_bytes: u64,
    entity_bytes: u64,
    old_sections: u64,
    unreadable: u64,
}

/// How many of each `key` the items of a list have.
fn tally(items: Option<Raw>, key: &str, map: &mut BTreeMap<String, u64>) {
    if let Some(items) = items.filter(|i| i.tag == LIST) {
        items.items(|item| add(map, item.get(key).and_then(|v| v.text()).unwrap_or("?"), 1));
    }
}

/// A chunk's root, looked at where it lies; `None` if it is damaged anywhere, as reading it whole
/// would say.
fn whole_root(bytes: &[u8]) -> Option<Raw<'_>> {
    let root = Raw::root(bytes)?;
    root.bytes()?;
    Some(root)
}

fn read_terrain_chunk(part: &mut Part, index: usize, region: Option<(i32, i32)>, bytes: &[u8]) {
    part.terrain_bytes += bytes.len() as u64;
    let Some(root) = whole_root(bytes) else {
        part.unreadable += 1;
        return;
    };
    let data_version = root
        .get("DataVersion")
        .and_then(|v| v.number())
        .unwrap_or(0);
    // before 1.18 everything hangs from `Level`, under other names
    let chunk = root.get("Level").unwrap_or(root);
    let position = |key: &str, from_index: Option<i32>| {
        chunk
            .get(key)
            .and_then(|v| v.number())
            .map(|v| v as i32)
            .or(from_index)
    };
    let derived_x = region.map(|(rx, _)| rx.wrapping_mul(32).wrapping_add((index % 32) as i32));
    let derived_z = region.map(|(_, rz)| rz.wrapping_mul(32).wrapping_add((index / 32) as i32));
    if let (Some(x), Some(z)) = (position("xPos", derived_x), position("zPos", derived_z)) {
        let d = &mut part.dimension;
        if d.chunks == 0 {
            d.bounds = Bounds {
                min_x: x,
                max_x: x,
                min_z: z,
                max_z: z,
            };
        } else {
            d.bounds.min_x = d.bounds.min_x.min(x);
            d.bounds.max_x = d.bounds.max_x.max(x);
            d.bounds.min_z = d.bounds.min_z.min(z);
            d.bounds.max_z = d.bounds.max_z.max(z);
        }
    }
    part.dimension.chunks += 1;
    let modern = chunk.get("sections").is_some();
    let sections = chunk
        .get(if modern { "sections" } else { "Sections" })
        .filter(|s| s.tag == LIST);
    if let Some(sections) = sections {
        sections.items(|section| {
            let (palette, data) = if modern {
                let Some(states) = section.get("block_states") else {
                    return; // only light: no blocks saved here
                };
                (states.get("palette"), states.get("data"))
            } else if section.get("Palette").is_some() {
                (section.get("Palette"), section.get("BlockStates"))
            } else if section.get("Blocks").is_some() {
                part.dimension.subchunks += 1;
                part.old_sections += 1;
                return;
            } else {
                return;
            };
            part.dimension.subchunks += 1;
            let counted = count_section(
                palette,
                data,
                data_version,
                &mut part.blocks,
                &mut part.block_states,
            );
            if counted.is_err() {
                part.unreadable += 1;
            }
        });
    }
    let block_entities = if modern {
        "block_entities"
    } else {
        "TileEntities"
    };
    tally(chunk.get(block_entities), "id", &mut part.block_entities);
    // inside the chunk until 1.17; after that, in their own files
    tally(chunk.get("Entities"), "id", &mut part.entities);
    tally(chunk.get("entities"), "id", &mut part.entities);
}

fn read_entity_chunk(part: &mut Part, bytes: &[u8]) {
    part.entity_bytes += bytes.len() as u64;
    match whole_root(bytes) {
        Some(root) => tally(root.get("Entities"), "id", &mut part.entities),
        None => part.unreadable += 1,
    }
}

fn read_level_dat(world_dir: &Path, world: &mut World) {
    world.name = world_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let Ok(bytes) = read_limited(&world_dir.join("level.dat"), 64 << 20) else {
        return;
    };
    let Some((root, _)) = gunzip(&bytes, 256 << 20)
        .ok()
        .and_then(|raw| read_compound_big(&raw).ok())
    else {
        world.unreadable += 1;
        return;
    };
    let Some(data) = root.get("Data") else {
        return;
    };
    if let Some(name) = text(data, "LevelName").filter(|n| !n.trim().is_empty()) {
        world.name = name.to_string();
    }
    world.version = data
        .get("Version")
        .and_then(|v| text(v, "Name"))
        .map(str::to_string);
    world.seed = data
        .get("WorldGenSettings")
        .and_then(|w| w.get("seed"))
        .and_then(Nbt::as_i64)
        .or_else(|| data.get("RandomSeed").and_then(Nbt::as_i64));
}

fn is_player_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "dat")
}

/// Reads a whole Java world. `step` is told how far along it is, and false stops it:
/// then `Ok(None)`. Reads, and never writes.
pub fn inspect(
    world_dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<World>, String> {
    if !is_world(world_dir) {
        return Err("not a Java world: no compressed level.dat".to_string());
    }
    let mut world = World {
        java: true,
        ..Default::default()
    };
    read_level_dat(world_dir, &mut world);

    struct Job {
        path: PathBuf,
        is_entities: bool,
        number: i32,
        name: Option<String>,
    }
    let mut jobs = Vec::new();
    for d in dimension_folders(world_dir) {
        for path in region_files(&d.root.join("region")) {
            jobs.push(Job {
                path,
                is_entities: false,
                number: d.number,
                name: d.name.clone(),
            });
        }
        for path in region_files(&d.root.join("entities")) {
            jobs.push(Job {
                path,
                is_entities: true,
                number: d.number,
                name: d.name.clone(),
            });
        }
    }
    // many files to a group: a few large ones held the cores back at the end of each
    let batch = (threads() * 8).max(1);
    let total = jobs.chunks(batch).count().max(1);
    for (i, group) in jobs.chunks(batch).enumerate() {
        if !step(i, total) {
            return Ok(None);
        }
        let parts = par_map(group, |job| {
            let mut part = Part {
                number: job.number,
                name: job.name.clone(),
                ..Default::default()
            };
            let region = region_position(&job.path);
            let bad = each_chunk(&job.path, &mut |index, bytes| {
                if job.is_entities {
                    read_entity_chunk(&mut part, bytes);
                } else {
                    read_terrain_chunk(&mut part, index, region, bytes);
                }
            });
            part.unreadable += bad;
            part
        });
        for part in parts {
            fold(&mut world, part);
        }
    }
    for file in all_files(world_dir) {
        let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        world.disk_bytes += size;
    }
    for folder in ["players/data", "playerdata"] {
        let Ok(entries) = std::fs::read_dir(world_dir.join(folder)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_player_file(&path) {
                world.players += 1;
                world.sizes.players += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    Ok(Some(world))
}

/// The palette entry of each block of a section: `y * 256 + z * 16 + x`. `None` is damage.
/// A section as it lies in its chunk's bytes: what each block is, and no more until it is asked.
pub struct Section<'a> {
    /// Its blocks and their states, as `World::block_states` says them.
    pub palette: &'a [Arc<str>],
    data: &'a [[u8; 8]],
    bits: usize,
}

impl<'a> Section<'a> {
    /// `None` if there is not a number for each block.
    fn new(palette: &'a [Arc<str>], data: Option<&'a [[u8; 8]]>) -> Option<Section<'a>> {
        let Some(data) = data else {
            // nothing but one block
            return (palette.len() == 1).then_some(Section {
                palette,
                data: &[],
                bits: 0,
            });
        };
        let bits = (usize::BITS - palette.len().checked_sub(1)?.leading_zeros()).max(4) as usize;
        let right = bits <= 16 && data.len() == SECTION_BLOCKS.div_ceil(64 / bits);
        right.then_some(Section {
            palette,
            data,
            bits,
        })
    }

    /// The packed numbers, as they are written; none when all of it is one block.
    pub fn longs(&self) -> &'a [[u8; 8]] {
        self.data
    }

    /// The place in the palette of each block, by `y * 256 + z * 16 + x`, in `out`. False, if one
    /// is not there.
    pub fn indices(&self, out: &mut Vec<u16>) -> bool {
        out.clear();
        if self.bits == 0 {
            out.resize(SECTION_BLOCKS, 0);
            return true;
        }
        out.resize(SECTION_BLOCKS, 0);
        match self.bits {
            4 => unpack::<4, 16>(self.data, out),
            5 => unpack::<5, 12>(self.data, out),
            6 => unpack::<6, 10>(self.data, out),
            7 => unpack::<7, 9>(self.data, out),
            8 => unpack::<8, 8>(self.data, out),
            _ => {
                let (per_long, mask) = (64 / self.bits, (1u64 << self.bits) - 1);
                for (some, long) in out.chunks_mut(per_long).zip(self.data) {
                    let mut long = u64::from_be_bytes(*long);
                    for to in some {
                        *to = (long & mask) as u16;
                        long >>= self.bits;
                    }
                }
            }
        }
        let highest = out.iter().fold(0, |most, index| most.max(*index));
        usize::from(highest) < self.palette.len()
    }

    /// The block at a place, in the same order.
    pub fn at(&self, i: usize) -> Option<&'a Arc<str>> {
        if self.bits == 0 {
            return self.palette.first();
        }
        let per_long = 64 / self.bits;
        let long = u64::from_be_bytes(*self.data.get(i / per_long)?);
        let index = long >> (i % per_long * self.bits) & ((1 << self.bits) - 1);
        self.palette.get(index as usize)
    }
}

/// More than a world has, and no more than this is kept.
const MOST_KEPT: usize = 1 << 15;

/// The blocks read in palettes, by their very bytes.
static READ: Kept<Arc<str>> = Kept::new(MOST_KEPT);

/// A palette's block and its states, as text: the same one read again on the same thread is the
/// same text, not only an equal one.
fn block_text(entry: &Raw) -> Option<Arc<str>> {
    let bytes = entry.bytes()?;
    if let Some(text) = READ.get(bytes) {
        return Some(text);
    }
    let nbt = entry.value()?;
    let (name, props) = palette_entry(&nbt)?;
    let text: Arc<str> = counted_state(name, props).into();
    READ.put(bytes, text.clone());
    Some(text)
}

/// What [`for_each_section`] tells of each section.
pub type SectionVisit<'a> = dyn FnMut(i32, i32, i32, i32, &Section) + 'a;
/// What [`scan_files`] tells of a block entity: its dimension, itself, and the state of the block it
/// is on, as a palette says it; `None` if that section could not be read.
pub type HeldVisit<'a> = dyn FnMut(i32, &Nbt, Option<&str>) + 'a;
/// What [`scan_files`] tells of an entity: its dimension, and itself.
pub type EntityVisit<'a> = dyn FnMut(i32, &Nbt) + 'a;

/// Each section of a world saved since 1.18 that can be read: its dimension, x, its height in
/// sixteens, z, and itself.
/// Returns how many could not be read. Reads, and never writes.
pub fn for_each_section(world_dir: &Path, each: &mut SectionVisit) -> Result<u64, String> {
    if !is_world(world_dir) {
        return Err("not a Java world: no compressed level.dat".to_string());
    }
    let files = files_of(world_dir, false);
    let read = |f| read_region(f, each, &mut |_, _, _| {}, None);
    Ok(files.iter().map(read).sum())
}

/// A section's biomes: its dimension, x, its height, z, and them.
type BiomesVisit<'a> = dyn FnMut(i32, i32, i32, i32, Biomes<String>) + 'a;

/// A file of a world: chunks, or the entities of some.
struct WorldFile {
    dimension: i32,
    path: PathBuf,
    entities: bool,
}

/// Every region of a world, dimension by dimension; then, if asked, every file of entities.
fn files_of(world_dir: &Path, with_entities: bool) -> Vec<WorldFile> {
    let dimensions = dimension_folders(world_dir);
    let mut out = Vec::new();
    for entities in [false, true] {
        if entities && !with_entities {
            break;
        }
        for d in &dimensions {
            let folder = if entities { "entities" } else { "region" };
            let mut files = region_files(&d.root.join(folder));
            // the largest first: those done at the same time are of a size, and no core waits long
            let size = |path: &PathBuf| std::fs::metadata(path).map_or(0, |m| m.len());
            files.sort_by_cached_key(|path| (std::cmp::Reverse(size(path)), path.clone()));
            for path in files {
                out.push(WorldFile {
                    dimension: d.number,
                    path,
                    entities,
                });
            }
        }
    }
    out
}

/// What [`scan_files`] does with each section: as [`SectionVisit`], with the file's own `S`.
pub type SectionWork<'a, S> = dyn Fn(&mut S, i32, i32, i32, i32, &Section) + Sync + 'a;
/// What [`scan_files`] does with a section's biomes: its dimension, x, its height, z, and them.
pub type BiomesWork<'a, S> = dyn Fn(&mut S, i32, i32, i32, i32, Biomes<String>) + Sync + 'a;
/// As [`HeldVisit`].
pub type HeldWork<'a, S> = dyn Fn(&mut S, i32, &Nbt, Option<&str>) + Sync + 'a;
/// As [`EntityVisit`].
pub type EntityWork<'a, S> = dyn Fn(&mut S, i32, &Nbt) + Sync + 'a;

/// One reading of a world saved since 1.18, each file on any core: its sections, their biomes, what
/// its blocks hold, and the entities, from their own files. Each file has an `S` of its own, and all
/// come back, in the order of the files. `step` is told how many are done and of how many; `None` if
/// it stopped there. Reads, and never writes.
pub fn scan_files<S: Default + Send>(
    world_dir: &Path,
    step: &mut dyn FnMut(usize, usize) -> bool,
    each: &SectionWork<S>,
    biomes: &BiomesWork<S>,
    block_entity: &HeldWork<S>,
    entity: &EntityWork<S>,
) -> Result<Option<Vec<S>>, String> {
    if !is_world(world_dir) {
        return Err("not a Java world: no compressed level.dat".to_string());
    }
    read_files(
        &files_of(world_dir, true),
        step,
        each,
        biomes,
        block_entity,
        entity,
    )
}

fn read_files<S: Default + Send>(
    files: &[WorldFile],
    step: &mut dyn FnMut(usize, usize) -> bool,
    each: &SectionWork<S>,
    biomes: &BiomesWork<S>,
    block_entity: &HeldWork<S>,
    entity: &EntityWork<S>,
) -> Result<Option<Vec<S>>, String> {
    let mut out = Vec::with_capacity(files.len());
    for group in files.chunks((threads() * 2).max(1)) {
        if !step(out.len(), files.len()) {
            return Ok(None);
        }
        out.extend(par_map(group, |file| {
            let mut own = S::default();
            if file.entities {
                read_entities(file, &mut |dim, e| entity(&mut own, dim, e));
            } else {
                let own = std::cell::RefCell::new(&mut own);
                read_region(
                    file,
                    &mut |dim, x, y, z, section| each(&mut own.borrow_mut(), dim, x, y, z, section),
                    &mut |dim, be, state| block_entity(&mut own.borrow_mut(), dim, be, state),
                    Some(&mut |dim, x, y, z, b| biomes(&mut own.borrow_mut(), dim, x, y, z, b)),
                );
            }
            own
        }));
    }
    Ok(Some(out))
}

/// Each section of a region's chunks, and then what its blocks hold. Returns how much of it
/// cannot be read.
fn read_region(
    file: &WorldFile,
    each: &mut SectionVisit,
    block_entity: &mut HeldVisit,
    mut biomes: Option<&mut BiomesVisit>,
) -> u64 {
    let mut bad = 0;
    let mut palettes = Palettes::new();
    let unreadable = each_chunk(&file.path, &mut |_, bytes| {
        let biomes = biomes.as_mut().map(|b| &mut **b as &mut BiomesVisit);
        bad += read_chunk(
            file.dimension,
            bytes,
            &mut palettes,
            each,
            block_entity,
            biomes,
        );
    });
    unreadable + bad
}

/// The palette of each section of a chunk, for what its blocks hold. Those of one are written over by
/// the next.
type Palettes = Vec<(i32, Vec<Arc<str>>)>;

/// One chunk as a region keeps it, compressed with zlib: what [`scan_files`] would tell of it, to
/// one `S`. Returns how much of it cannot be read.
pub fn scan_chunk<S>(
    dimension: i32,
    compressed: &[u8],
    own: &mut S,
    each: &SectionWork<S>,
    biomes: &BiomesWork<S>,
    block_entity: &HeldWork<S>,
) -> u64 {
    let Ok(bytes) = zlib_decompress(compressed, MAX_CHUNK) else {
        return 1;
    };
    let own = RefCell::new(own);
    read_chunk(
        dimension,
        &bytes,
        &mut Palettes::new(),
        &mut |dim, x, y, z, section| each(&mut own.borrow_mut(), dim, x, y, z, section),
        &mut |dim, be, state| block_entity(&mut own.borrow_mut(), dim, be, state),
        Some(&mut |dim, x, y, z, b| biomes(&mut own.borrow_mut(), dim, x, y, z, b)),
    )
}

fn read_chunk(
    dimension: i32,
    bytes: &[u8],
    palettes: &mut Palettes,
    each: &mut SectionVisit,
    block_entity: &mut HeldVisit,
    mut biomes: Option<&mut BiomesVisit>,
) -> u64 {
    let mut bad = 0;
    {
        let Some(root) = Raw::root(bytes) else {
            return 1;
        };
        let (mut x, mut z, mut sections, mut held) = (None, None, None, None);
        let whole = root.fields(|name, value| {
            match name {
                b"xPos" => x = value.number().map(|v| v as i32),
                b"zPos" => z = value.number().map(|v| v as i32),
                b"sections" => sections = Some(value),
                b"block_entities" => held = Some(value),
                _ => {}
            }
            true
        });
        let (Some(x), Some(z), Some(())) = (x, z, whole) else {
            return 1;
        };
        // those of the last chunk are written over
        let mut used = 0;
        let mut places: Vec<Option<&[[u8; 8]]>> = Vec::new();
        let read = sections.map_or(Some(()), |list| {
            list.items(|section| {
                let Some(y) = section.get("Y").and_then(|y| y.number()) else {
                    return;
                };
                let y = y as i32;
                if let Some(biomes) = &mut biomes {
                    if let Some(read) = read_java(&section) {
                        biomes(dimension, x, y, z, read);
                    }
                }
                let Some(states) = section.get("block_states") else {
                    return;
                };
                if palettes.len() == used {
                    palettes.push((y, Vec::new()));
                }
                let (at, palette) = &mut palettes[used];
                *at = y;
                palette.clear();
                let mut each_one = true;
                let list = states.get("palette").and_then(|p| {
                    p.items(|entry| match block_text(&entry) {
                        Some(text) => palette.push(text),
                        None => each_one = false,
                    })
                });
                let data = states.get("data");
                let longs = data.and_then(|d| d.longs());
                let right = list.is_some() && each_one && data.is_some() == longs.is_some();
                match Section::new(palette, longs).filter(|_| right) {
                    Some(read) => {
                        each(dimension, x, y, z, &read);
                        places.push(longs);
                        used += 1;
                    }
                    None => bad += 1,
                }
            })
        });
        bad += u64::from(read.is_none());
        let state_of = |be: &Nbt| {
            let at = |key: &str| be.get(key).and_then(Nbt::as_i64);
            let (x, y, z) = (at("x")?, at("y")?, at("z")?);
            let i = palettes[..used]
                .iter()
                .position(|s| i64::from(s.0) == y >> 4)?;
            let section = Section::new(&palettes[i].1, places[i])?;
            section
                .at(((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize)
                .cloned()
        };
        if let Some(held) = held {
            let all = held.items(|be| match be.value() {
                Some(be) => block_entity(dimension, &be, state_of(&be).as_deref()),
                None => bad += 1,
            });
            bad += u64::from(all.is_none());
        }
    }
    bad
}

/// How many entities a world has in files of their own.
pub fn count_entities(world_dir: &Path) -> u64 {
    let files = files_of(world_dir, true);
    let files: Vec<WorldFile> = files.into_iter().filter(|f| f.entities).collect();
    let each = par_map(&files, |file| {
        let mut n = 0;
        read_entities(file, &mut |_, _| n += 1);
        n
    });
    each.into_iter().sum()
}

fn read_entities(file: &WorldFile, entity: &mut EntityVisit) -> u64 {
    let mut bad = 0;
    let unreadable = each_chunk(&file.path, &mut |_, bytes| match read_compound_big(bytes) {
        Ok((root, _)) => {
            for e in list(&root, "Entities") {
                entity(file.dimension, e);
            }
        }
        Err(_) => bad += 1,
    });
    unreadable + bad
}

fn fold(world: &mut World, part: Part) {
    let d = world.dimensions.entry(part.number).or_default();
    if d.name.is_none() {
        d.name = part.name;
    }
    let (first, b) = (d.chunks == 0, part.dimension.bounds);
    if part.dimension.chunks > 0 {
        if first {
            d.bounds = b;
        } else {
            d.bounds.min_x = d.bounds.min_x.min(b.min_x);
            d.bounds.max_x = d.bounds.max_x.max(b.max_x);
            d.bounds.min_z = d.bounds.min_z.min(b.min_z);
            d.bounds.max_z = d.bounds.max_z.max(b.max_z);
        }
    }
    d.chunks += part.dimension.chunks;
    d.subchunks += part.dimension.subchunks;
    for (name, count) in part.blocks {
        *world.blocks.entry(name).or_default() += count;
    }
    for (state, count) in part.block_states {
        *world.block_states.entry(state).or_default() += count;
    }
    for (name, count) in part.entities {
        *world.entities.entry(name).or_default() += count;
    }
    for (name, count) in part.block_entities {
        *world.block_entities.entry(name).or_default() += count;
    }
    world.sizes.terrain += part.terrain_bytes;
    world.sizes.entities += part.entity_bytes;
    world.old_subchunks += part.old_sections;
    world.unreadable += part.unreadable;
}

#[cfg(test)]
mod tests {
    use super::*;
    use kebitx_core::codec::{crc32, deflate, zlib_compress};
    use kebitx_core::nbt::Nbt;

    /// NBT as Java saves it, big-endian: only the types these worlds need.
    fn write_payload(v: &Nbt, out: &mut Vec<u8>) {
        match v {
            Nbt::Int(n) => out.extend(n.to_be_bytes()),
            Nbt::String(s) => {
                out.extend((s.len() as u16).to_be_bytes());
                out.extend(s.as_bytes());
            }
            Nbt::LongArray(l) => {
                out.extend((l.len() as i32).to_be_bytes());
                for n in l {
                    out.extend(n.to_be_bytes());
                }
            }
            Nbt::List(items) => {
                out.push(items.first().map_or(0, tag_of));
                out.extend((items.len() as i32).to_be_bytes());
                for item in items {
                    write_payload(item, out);
                }
            }
            Nbt::Compound(m) => {
                for (key, value) in m {
                    out.push(tag_of(value));
                    out.extend((key.len() as u16).to_be_bytes());
                    out.extend(key.as_bytes());
                    write_payload(value, out);
                }
                out.push(0);
            }
            _ => unreachable!("not needed here"),
        }
    }
    fn tag_of(v: &Nbt) -> u8 {
        match v {
            Nbt::Int(_) => 3,
            Nbt::String(_) => 8,
            Nbt::List(_) => 9,
            Nbt::Compound(_) => 10,
            Nbt::LongArray(_) => 12,
            _ => unreachable!(),
        }
    }
    fn file_nbt(root: &Nbt) -> Vec<u8> {
        let mut out = vec![10, 0, 0];
        write_payload(root, &mut out);
        out
    }
    fn obj(fields: Vec<(&str, Nbt)>) -> Nbt {
        Nbt::Compound(
            fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }
    fn s(text: &str) -> Nbt {
        Nbt::String(text.to_string())
    }
    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        out.extend(deflate(data));
        out.extend(crc32(data).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out
    }
    fn palette(names: &[&str]) -> Nbt {
        Nbt::List(names.iter().map(|n| obj(vec![("Name", s(n))])).collect())
    }

    /// Indices packed the way a version of the game does, from a function of the block.
    fn packed(names: usize, crossing: bool, index_of: impl Fn(usize) -> u64) -> Nbt {
        let bits = (usize::BITS - (names - 1).leading_zeros()).max(4) as usize;
        let mut longs: Vec<u64>;
        if crossing {
            longs = vec![0; (4096 * bits).div_ceil(64)];
            for block in 0..4096 {
                let bit = block * bits;
                let (word, shift) = (bit / 64, bit % 64);
                longs[word] |= index_of(block) << shift;
                if shift + bits > 64 {
                    longs[word + 1] |= index_of(block) >> (64 - shift);
                }
            }
        } else {
            let per = 64 / bits;
            longs = vec![0; 4096usize.div_ceil(per)];
            for block in 0..4096 {
                longs[block / per] |= index_of(block) << ((block % per) * bits);
            }
        }
        Nbt::LongArray(longs.into_iter().map(|l| l as i64).collect())
    }

    /// A region file with these chunks at these indices, each in the given format.
    fn region(chunks: &[(usize, u8, Vec<u8>)]) -> Vec<u8> {
        let mut file = vec![0u8; SECTOR * 2];
        for (index, kind, body) in chunks {
            let sector = file.len() / SECTOR;
            let mut record = ((body.len() + 1) as u32).to_be_bytes().to_vec();
            record.push(*kind);
            record.extend(body);
            let sectors = record.len().div_ceil(SECTOR);
            record.resize(sectors * SECTOR, 0);
            file.extend(record);
            let entry = ((sector as u32) << 8) | sectors as u32;
            file[index * 4..index * 4 + 4].copy_from_slice(&entry.to_be_bytes());
        }
        file
    }

    fn lz4_literal_stream(data: &[u8]) -> Vec<u8> {
        // a real LZ4 block: one back-reference, then the rest as literals
        let mut body = vec![0x1F, data[0]];
        body.extend(1u16.to_le_bytes());
        // a run of data[0]s after the first: the back-reference with distance 1
        let runs = data.iter().take_while(|b| **b == data[0]).count();
        assert!(runs >= 20, "the test's data starts with a run");
        let mut length = runs - 1 - 4;
        length -= 15;
        while length >= 255 {
            body.push(255);
            length -= 255;
        }
        body.push(length as u8);
        let rest = &data[runs..];
        let mut token_len = rest.len();
        if token_len >= 15 {
            body.push(0xF0);
            token_len -= 15;
            while token_len >= 255 {
                body.push(255);
                token_len -= 255;
            }
            body.push(token_len as u8);
        } else {
            body.push((token_len as u8) << 4);
        }
        body.extend(rest);
        let mut out = b"LZ4Block".to_vec();
        out.push(0x20);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(body);
        out.extend(b"LZ4Block");
        out.push(0x10);
        out.extend([0u8; 12]);
        out
    }

    fn temp_world(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kebitx-java-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let level = obj(vec![(
            "Data",
            obj(vec![
                ("LevelName", s("Prueba")),
                ("Version", obj(vec![("Name", s("26.3"))])),
            ]),
        )]);
        std::fs::write(dir.join("level.dat"), gzip(&file_nbt(&level))).unwrap();
        dir
    }

    fn write(path: PathBuf, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn modern_chunk(x: i32, z: i32) -> Vec<u8> {
        // 5 names need 4 bits (the least); half stone, half dirt
        let five = [
            "minecraft:air",
            "minecraft:stone",
            "minecraft:dirt",
            "a:b",
            "a:c",
        ];
        let chunk = obj(vec![
            ("DataVersion", Nbt::Int(5023)),
            ("xPos", Nbt::Int(x)),
            ("zPos", Nbt::Int(z)),
            (
                "sections",
                Nbt::List(vec![
                    obj(vec![
                        ("Y", Nbt::Int(0)),
                        (
                            "block_states",
                            obj(vec![
                                ("palette", palette(&five)),
                                ("data", packed(5, false, |b| 1 + (b % 2) as u64)),
                            ]),
                        ),
                    ]),
                    // one name, and no data: all of it that block
                    obj(vec![
                        ("Y", Nbt::Int(1)),
                        (
                            "block_states",
                            obj(vec![("palette", palette(&["minecraft:air"]))]),
                        ),
                    ]),
                    // only light
                    obj(vec![("Y", Nbt::Int(2))]),
                ]),
            ),
            (
                "block_entities",
                Nbt::List(vec![
                    obj(vec![("id", s("minecraft:chest"))]),
                    obj(vec![("id", s("minecraft:chest"))]),
                ]),
            ),
        ]);
        file_nbt(&chunk)
    }

    #[test]
    fn reads_a_world_as_26_saves_it() {
        let dir = temp_world("new");
        let root = dir.join("dimensions/minecraft");
        write(
            root.join("overworld/region/r.0.0.mca"),
            &region(&[
                (0, 2, zlib_compress(&modern_chunk(0, 0))),
                (33, 2, zlib_compress(&modern_chunk(1, 1))),
            ]),
        );
        // an empty region file, as the game leaves them
        write(root.join("overworld/region/r.5.5.mca"), &[]);
        let entities = obj(vec![(
            "Entities",
            Nbt::List(vec![
                obj(vec![("id", s("minecraft:zombie"))]),
                obj(vec![("id", s("minecraft:cow"))]),
            ]),
        )]);
        write(
            root.join("overworld/entities/r.0.0.mca"),
            &region(&[(0, 2, zlib_compress(&file_nbt(&entities)))]),
        );
        write(
            root.join("the_nether/region/r.-1.0.mca"),
            &region(&[(31, 1, gzip(&modern_chunk(-1, 0)))]),
        );
        write(
            dir.join("dimensions/mymod/caves/region/r.0.0.mca"),
            &region(&[(0, 3, modern_chunk(7, 7))]),
        );
        write(dir.join("players/data/abc.dat"), b"x");
        write(dir.join("players/data/def.dat"), b"x");
        write(dir.join("players/data/def.dat_old"), b"x");
        assert!(is_world(&dir));

        let w = inspect(&dir, &mut |_, _| true).unwrap().unwrap();
        assert_eq!(w.name, "Prueba");
        assert_eq!(w.version.as_deref(), Some("26.3"));
        assert_eq!(w.unreadable, 0);
        // four chunks with two sections of blocks each
        assert_eq!(w.total_blocks(), 4 * 2 * 4096);
        assert_eq!(w.blocks["minecraft:stone"], 4 * 2048);
        assert_eq!(w.blocks["minecraft:dirt"], 4 * 2048);
        assert_eq!(w.blocks["minecraft:air"], 4 * 4096);
        assert_eq!(w.block_entities["minecraft:chest"], 8);
        assert_eq!(w.entities["minecraft:zombie"], 1);
        assert_eq!(w.players, 2);
        let over = &w.dimensions[&0];
        assert_eq!((over.chunks, over.subchunks), (2, 4));
        assert_eq!(
            over.bounds,
            Bounds {
                min_x: 0,
                max_x: 1,
                min_z: 0,
                max_z: 1
            }
        );
        assert_eq!(w.dimensions[&1].chunks, 1);
        let custom = w.dimensions.values().find(|d| d.name.is_some()).unwrap();
        assert_eq!(custom.name.as_deref(), Some("mymod:caves"));
        assert_eq!(custom.chunks, 1);
        assert!(w.disk_bytes > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every version's way of packing: the same blocks must come out.
    #[test]
    fn indices_crossing_longs_and_not_are_both_read() {
        for names in [2usize, 16, 17, 33, 300, 4096] {
            let all: Vec<String> = (0..names).map(|i| format!("b{i}")).collect();
            let refs: Vec<&str> = all.iter().map(String::as_str).collect();
            let index = |b: usize| (b % names) as u64;
            for (crossing, version) in [(false, 5023), (true, 1976)] {
                let data = packed(names, crossing, index);
                let states = obj(vec![("palette", Nbt::List(list_of(&refs))), ("data", data)]);
                let bytes = kebitx_core::nbt::write_compound_big(&states);
                let states = Raw::root(&bytes).unwrap();
                let mut blocks = BTreeMap::new();
                count_section(
                    states.get("palette"),
                    states.get("data"),
                    version,
                    &mut blocks,
                    &mut BTreeMap::new(),
                )
                .unwrap();
                assert_eq!(blocks.values().sum::<u64>(), 4096, "{names} {crossing}");
                for (i, name) in all.iter().enumerate() {
                    let want = (0..4096).filter(|b| b % names == i).count() as u64;
                    assert_eq!(blocks.get(name).copied().unwrap_or(0), want);
                }
            }
        }
    }
    /// A section of this palette and no data, counted as a chunk's bytes are.
    fn count_palette(
        palette: &[Nbt],
        version: i64,
        blocks: &mut BTreeMap<String, u64>,
        states: &mut BTreeMap<String, u64>,
    ) -> Result<(), ()> {
        let section = obj(vec![("palette", Nbt::List(palette.to_vec()))]);
        let bytes = kebitx_core::nbt::write_compound_big(&section);
        let palette = Raw::root(&bytes).unwrap().get("palette");
        count_section(palette, None, version, blocks, states)
    }

    fn list_of(names: &[&str]) -> Vec<Nbt> {
        names.iter().map(|n| obj(vec![("Name", s(n))])).collect()
    }

    #[test]
    fn older_worlds_and_the_old_format_are_said() {
        let dir = temp_world("old");
        let palette_section = obj(vec![
            ("Palette", palette(&["minecraft:stone", "minecraft:air"])),
            ("BlockStates", packed(2, true, |b| (b % 2) as u64)),
        ]);
        let numeric_section = obj(vec![("Blocks", Nbt::LongArray(vec![]))]);
        let chunk = obj(vec![
            ("DataVersion", Nbt::Int(1976)),
            (
                "Level",
                obj(vec![
                    ("xPos", Nbt::Int(3)),
                    ("zPos", Nbt::Int(4)),
                    ("Sections", Nbt::List(vec![palette_section])),
                    (
                        "TileEntities",
                        Nbt::List(vec![obj(vec![("id", s("minecraft:sign"))])]),
                    ),
                    (
                        "Entities",
                        Nbt::List(vec![obj(vec![("id", s("minecraft:pig"))])]),
                    ),
                ]),
            ),
        ]);
        let ancient = obj(vec![(
            "Level",
            obj(vec![("Sections", Nbt::List(vec![numeric_section]))]),
        )]);
        write(
            dir.join("region/r.0.0.mca"),
            &region(&[
                (0, 2, zlib_compress(&file_nbt(&chunk))),
                (1, 2, zlib_compress(&file_nbt(&ancient))),
            ]),
        );
        write(
            dir.join("DIM1/region/r.0.0.mca"),
            &region(&[(0, 2, zlib_compress(&modern_chunk(0, 0)))]),
        );
        write(dir.join("playerdata/abc.dat"), b"x");

        let w = inspect(&dir, &mut |_, _| true).unwrap().unwrap();
        // half of the old section, and half of the one in the end
        assert_eq!(w.blocks["minecraft:stone"], 2048 + 2048);
        assert_eq!(w.block_entities["minecraft:sign"], 1);
        assert_eq!(w.entities["minecraft:pig"], 1);
        assert_eq!(w.old_subchunks, 1);
        assert_eq!(w.players, 1);
        assert_eq!(w.dimensions[&0].chunks, 2);
        assert_eq!(w.dimensions[&2].chunks, 1, "DIM1 is the end");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_chunk_outside_its_region_and_lz4_are_read() {
        let dir = temp_world("mcc");
        let chunk = modern_chunk(2, 0);
        // the record says it is outside: its bytes are in c.2.0.mcc, by its index
        write(
            dir.join("region/r.0.0.mca"),
            &region(&[(2, 0x82, Vec::new())]),
        );
        write(dir.join("region/c.2.0.mcc"), &zlib_compress(&chunk));
        let mut stream = vec![9u8; 40];
        stream.extend(b"then literals");
        assert_eq!(
            lz4_stream(&lz4_literal_stream(&stream), 1 << 20).unwrap(),
            stream
        );
        let w = inspect(&dir, &mut |_, _| true).unwrap().unwrap();
        assert_eq!(w.unreadable, 0);
        assert_eq!(w.dimensions[&0].chunks, 1);
        assert_eq!(w.total_blocks(), 2 * 4096);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damage_is_counted_never_a_crash() {
        let dir = temp_world("damage");
        let good = zlib_compress(&modern_chunk(0, 0));
        let mut bad = good.clone();
        let middle = bad.len() / 2;
        bad[middle] ^= 0xFF;
        let mut bad_region = region(&[
            (0, 2, good.clone()),
            (1, 2, bad),
            (2, 2, b"not zlib at all".to_vec()),
            (3, 9, good),
        ]);
        // and a table entry past the end of the file
        bad_region[16..20].copy_from_slice(&0xFFFF_FF01u32.to_be_bytes());
        write(dir.join("region/r.0.0.mca"), &bad_region);
        write(dir.join("region/r.0.1.mca"), b"too short for a table");
        let w = inspect(&dir, &mut |_, _| true).unwrap().unwrap();
        assert!(w.unreadable >= 4, "{}", w.unreadable);
        assert_eq!(w.dimensions[&0].chunks, 1);
        std::fs::remove_dir_all(&dir).unwrap();

        let mut seed = 0xBEEF_1234u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let chunk = modern_chunk(0, 0);
        let lz = lz4_literal_stream(&[7u8; 64]);
        for _ in 0..4000 {
            let mut changed = chunk.clone();
            for _ in 0..1 + next() % 8 {
                let at = next() as usize % changed.len();
                changed[at] = next() as u8;
            }
            let mut part = Part::default();
            read_terrain_chunk(&mut part, 0, None, &changed);
            let mut l = lz.clone();
            let at = next() as usize % l.len();
            l[at] = next() as u8;
            let _ = lz4_stream(&l, 1 << 20);
        }
    }

    #[test]
    fn neither_bedrock_nor_nothing_is_taken_for_java() {
        let dir = temp_world("not");
        std::fs::write(dir.join("level.dat"), [10, 0, 0, 0, 1, 2, 3, 4]).unwrap();
        assert!(!is_world(&dir));
        assert!(inspect(&dir, &mut |_, _| true).is_err());
        assert!(!is_world(Path::new("no/such/world")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stop_is_a_stop() {
        let dir = temp_world("stop");
        write(
            dir.join("region/r.0.0.mca"),
            &region(&[(0, 2, zlib_compress(&modern_chunk(0, 0)))]),
        );
        assert!(inspect(&dir, &mut |_, _| false).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_palette_in_either_form_of_the_game() {
        let of = |id: &str, name: &str, prop: &str| {
            Nbt::Compound(BTreeMap::from([
                (id.to_string(), Nbt::String(name.to_string())),
                (
                    prop.to_string(),
                    Nbt::Compound(BTreeMap::from([(
                        "axis".to_string(),
                        Nbt::String("y".to_string()),
                    )])),
                ),
            ]))
        };
        for (id, prop) in [("Name", "Properties"), ("id", "properties")] {
            let (mut blocks, mut states) = (BTreeMap::new(), BTreeMap::new());
            let palette = [of(id, "minecraft:oak_log", prop)];
            count_palette(&palette, 4000, &mut blocks, &mut states).unwrap();
            assert_eq!(blocks["minecraft:oak_log"], 4096);
            assert_eq!(states["minecraft:oak_log|axis=y"], 4096, "{id}");
        }
        // with no properties, as chunks of 26 say it: alone, or wrapped beside one that has them
        let plain = Nbt::String("minecraft:stone".to_string());
        let wrapped = Nbt::Compound(BTreeMap::from([(String::new(), plain.clone())]));
        for palette in [[plain], [wrapped]] {
            let (mut blocks, mut states) = (BTreeMap::new(), BTreeMap::new());
            count_palette(&palette, 5023, &mut blocks, &mut states).unwrap();
            assert_eq!(states["minecraft:stone|"], 4096);
        }
        // anything else is still damage, and not an empty section
        let palette = [of("other", "minecraft:oak_log", "x")];
        let (mut blocks, mut states) = (BTreeMap::new(), BTreeMap::new());
        assert!(count_palette(&palette, 4000, &mut blocks, &mut states).is_err());
    }

    /// The game's own structures: real compressed big-endian NBT, with palettes,
    /// from the game's own hands. Skipped where it is not installed.
    #[test]
    fn the_games_own_nbt_files_are_all_read() {
        use kebitx_core::codec::zip::ZipArchive;
        let Some(base) = std::env::var_os("APPDATA").map(PathBuf::from) else {
            return;
        };
        let versions = base.join(".minecraft/versions");
        let Some(jar) = std::fs::read_dir(&versions).ok().and_then(|dirs| {
            dirs.flatten().find_map(|d| {
                let name = d.file_name().to_string_lossy().to_string();
                let jar = d.path().join(format!("{name}.jar"));
                jar.is_file().then_some(jar)
            })
        }) else {
            return;
        };
        let zip = ZipArchive::open(&jar).unwrap();
        let names: Vec<String> = zip
            .names()
            .filter(|n| n.starts_with("data/minecraft/structure/") && n.ends_with(".nbt"))
            .cloned()
            .collect();
        assert!(names.len() > 100, "{}", names.len());
        let mut palettes = 0;
        for name in &names {
            let bytes = zip.read(name, 64 << 20).unwrap();
            let raw = gunzip(&bytes, 256 << 20).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let (root, used) = read_compound_big(&raw).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(used, raw.len(), "{name}");
            if let Some(Nbt::List(items)) = root.get("palette") {
                assert!(items.iter().all(|i| text(i, "Name").is_some()), "{name}");
                palettes += 1;
            }
        }
        assert!(palettes > 100, "{palettes}");
    }

    /// A real world, when one is named. It never changes what it reads.
    #[test]
    fn a_real_java_world_when_there_is_one() {
        let Some(path) = std::env::var_os("KEBITX_TEST_JAVA_WORLD") else {
            return;
        };
        let w = inspect(Path::new(&path), &mut |_, _| true)
            .unwrap()
            .unwrap();
        assert_eq!(w.unreadable, 0);
        let parts: u64 = w.dimensions.values().map(|d| d.subchunks).sum();
        assert_eq!(w.total_blocks(), (parts - w.old_subchunks) * 4096);
        assert!(w.dimensions.values().any(|d| d.chunks > 0));
    }
}

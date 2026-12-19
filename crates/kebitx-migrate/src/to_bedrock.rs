//! A Java world's terrain, written as a new Bedrock world.
//!
//! The same evidence as the other way, read backwards: a state the game itself converted is
//! taken as it is, then the rules learned from it, then matching words. A Bedrock block needs all
//! its states, of the type the game saves them as: those come from Bedrock worlds the game
//! saved (`learned::Learned::bedrock`), and a state Java has nothing for takes the value those
//! worlds have the block in most. The identifier written is the one worlds save today, not an
//! older key the game's files still use (`grass_block`, not `grass`).
//!
//! What Bedrock keeps in a world beyond its blocks, and that nothing here can work out (its
//! `level.dat`, the dictionary each chunk points to, a chunk's own records), comes from a
//! template: a new world the game itself made. The source and the template are only read; the
//! result goes to a folder that does not exist yet, and is read back block by block.
//!
//! Terrain of the overworld only, for now: what blocks hold, entities, biomes and the other
//! dimensions are counted, not converted.

use crate::beings::BeingsReport;
use crate::blocks::{BlockTable, Verdict};
use crate::carried::{storage_key, unique_id, Carrier, Half, MOST_ENTITIES};
use crate::held::HeldReport;
use crate::learned::Learned;
use crate::states::{BlockState, StateTable};
use crate::terrain::{ConvertError, ConvertOptions, Quality};
use crate::whole::{Go, Stage};
use kebitx_core::nbt::{parse_level_dat, write_compound, Nbt};
use kebitx_world::bedrock::{counted_state, encode_layers, part_layer, scan_parts, Layer};
use kebitx_world::leveldb::Db;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::Hasher;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

const PART_BLOCKS: usize = 4096;
const TAG_DATA_3D: u8 = 43;
const TAG_VERSION: u8 = 44;
const TAG_PART: u8 = 47;
const TAG_BLOCK_ENTITIES: u8 = 49;
const TAG_FINALIZED: u8 = 54;
/// A chunk's own records the game writes and nothing here works out: copied from the template.
const COPIED_TAGS: [u8; 3] = [63, 64, 65];
/// `worldStartCount` of a world opened twice: the third session is the next.
const FIRST_SESSIONS_LEFT: i64 = 0xFFFF_FFFD;
/// "Done": a chunk the game will not generate again over what is there.
const FINALIZED: i32 = 2;
/// A dimension's lowest part and how many parts it has, in Bedrock: the overworld from -64,
/// the nether 128 high, the end 256. A column's height is counted from its lowest block.
fn parts_of(dim: i32) -> Option<(i32, i32)> {
    match dim {
        0 => Some((-4, 24)),
        1 => Some((0, 8)),
        2 => Some((0, 16)),
        _ => None,
    }
}

fn bare(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// A Java block's state, as Bedrock's, and what that rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translated {
    pub state: BlockState,
    pub quality: Quality,
    /// Java's properties with nothing to go to.
    pub dropped: Vec<String>,
    /// Water inside the block: `waterlogged=true`.
    pub wet: bool,
    /// Saved with no properties though the block has some: Java's default state, which is not
    /// known here. Bedrock's most common state stands for it.
    pub java_default: bool,
}

/// What is known to write Bedrock's blocks.
pub struct BedrockTarget<'a> {
    pub blocks: &'a BlockTable,
    pub states: &'a StateTable,
    pub learned: &'a Learned,
    /// Java's block -> the one other block it drops, from Java's own loot tables.
    pub drops: &'a BTreeMap<String, String>,
}

/// Java's blocks that drop exactly one item, which is another block: `kelp_plant` drops `kelp`.
/// Read from the game's own loot tables.
pub fn java_block_drops(jar: &crate::java::JavaJar) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let names: Vec<String> = jar
        .zip
        .names()
        .filter_map(|n| n.strip_prefix("data/minecraft/loot_table/blocks/"))
        .filter_map(|n| n.strip_suffix(".json"))
        .map(str::to_string)
        .collect();
    for block in names {
        let Some(bytes) = jar.read(&format!("data/minecraft/loot_table/blocks/{block}.json"))
        else {
            continue;
        };
        let Ok(json) = kebitx_core::json::parse(&String::from_utf8_lossy(&bytes)) else {
            continue;
        };
        let Some(table) = crate::loot::parse_java(&json) else {
            continue;
        };
        let items = table.items();
        let mut items = items.iter().map(|i| bare(i).to_string());
        if let (Some(item), None) = (items.next(), items.next()) {
            if item != block {
                out.insert(block, item);
            }
        }
    }
    out
}

impl BedrockTarget<'_> {
    /// The identifier worlds save today for a Java block's pair, and what it rests on.
    fn current_id(&self, java_block: &str) -> Option<(String, Quality)> {
        let pair = |id: &str| {
            self.blocks
                .for_java(id)
                .filter(|p| p.verdict != Verdict::Doubtful)
        };
        let (pair, quality) = match pair(java_block) {
            Some(p) if p.verdict == Verdict::Proven => (p, Quality::Proven),
            Some(p) => (p, Quality::Likely),
            // no pair of its own: the block it drops, which has one, on less
            None => (pair(self.drops.get(java_block)?)?, Quality::Likely),
        };
        if self.learned.bedrock_default.contains_key(&pair.bedrock) {
            return Some((pair.bedrock.clone(), quality));
        }
        // a world saves a newer identifier than the game's key: the one the table pairs back
        let newer = self.learned.bedrock_default.keys().find(|id| {
            self.blocks
                .for_bedrock(id)
                .is_some_and(|p| p.java == pair.java)
        });
        match newer {
            Some(id) => Some((id.clone(), quality)),
            // no world showed it: the game's key, on less
            None => Some((pair.bedrock.clone(), Quality::Likely)),
        }
    }

    /// A Java state, as `kebitx_world` counts it (`minecraft:oak_stairs|facing=north`).
    pub fn translate(&self, java_text: &str) -> Translated {
        let mut java = BlockState::from_counted(java_text);
        // Java leaves out the properties of a block in its default state: the game's report
        // says which that is
        let mut java_default = false;
        if java.props.is_empty() {
            match self.learned.java_default.get(&java.block) {
                Some(default) => java = default.clone(),
                None => {
                    java_default = self
                        .states
                        .java
                        .get(&java.block)
                        .is_some_and(|p| !p.is_empty())
                }
            }
        }
        let air = |quality| Translated {
            state: BlockState {
                block: "air".to_string(),
                props: BTreeMap::new(),
            },
            quality,
            dropped: Vec::new(),
            wet: false,
            java_default: false,
        };
        if matches!(java.block.as_str(), "air" | "cave_air" | "void_air") {
            return air(Quality::Air);
        }
        // water inside: Java says so, or the block is one Bedrock keeps water in and Java's
        // has no `waterlogged` to say it
        let java_wet = java.props.get("waterlogged").map(|v| v == "true");
        let Some((id, mut quality)) = self.current_id(&java.block) else {
            return air(Quality::NoPair);
        };
        let vocabulary = self.learned.bedrock.get(&id);
        let mut props: BTreeMap<String, String> = self
            .learned
            .bedrock_default
            .get(&id)
            .map(|d| d.props.clone())
            .unwrap_or_default();
        let mut dropped = Vec::new();
        // a state the game itself converted, as it is; its identifier may be an older one. Java
        // saves the default state with no properties, in its structures as in its worlds
        let short = BlockState {
            block: java.block.clone(),
            props: BTreeMap::new(),
        };
        let is_default = self.learned.java_default.get(&java.block) == Some(&java);
        let proof = self.states.proofs.pairs.get(&java).or_else(|| {
            is_default
                .then(|| self.states.proofs.pairs.get(&short))
                .flatten()
        });
        if let Some((bedrock, _)) = proof {
            for (k, v) in &bedrock.props {
                if vocabulary.is_none_or(|v| v.contains_key(k)) {
                    props.insert(k.clone(), v.clone());
                }
            }
        } else {
            for (p, value) in &java.props {
                if p == "waterlogged" {
                    continue; // a second layer
                }
                if p == "type" && self.keeps_its_half(&id) {
                    continue; // which half of a double chest: its block entity says it
                }
                match self.bedrock_state_for(&java.block, &id, p, value) {
                    Some((s, w, q)) => {
                        props.insert(s, w);
                        quality = quality.max(q);
                    }
                    None => dropped.push(p.clone()),
                }
            }
        }
        if java_default {
            quality = quality.max(Quality::Likely);
        }
        if !dropped.is_empty() {
            quality = Quality::Partial;
        }
        let has_waterlogged = self
            .states
            .java
            .get(&java.block)
            .is_some_and(|p| p.contains_key("waterlogged"));
        let wet = java_wet.unwrap_or(!has_waterlogged && self.learned.always_wet(&id));
        Translated {
            state: BlockState { block: id, props },
            quality,
            dropped,
            wet,
            java_default,
        }
    }

    /// Whether a block's block entity says which other one it is half of.
    fn keeps_its_half(&self, id: &str) -> bool {
        self.learned
            .holders
            .get(id)
            .is_some_and(|h| h.id == "Chest")
    }

    /// Bedrock's state and value for one of Java's properties: by a rule the game showed, then
    /// by words.
    fn bedrock_state_for(
        &self,
        java_block: &str,
        id: &str,
        prop: &str,
        value: &str,
    ) -> Option<(String, String, Quality)> {
        let vocabulary = self.learned.bedrock.get(id);
        let known = |s: &str| vocabulary.is_some_and(|v| v.contains_key(s));
        let usable = |r: &&crate::states::Rule| {
            r.java_prop == prop && known(&r.bedrock_state) && r.values.contains_key(value)
        };
        // what the game showed on this very block
        let here = (java_block.to_string(), value.to_string());
        if let Some(rule) = self
            .states
            .rules
            .iter()
            .filter(usable)
            .find(|r| r.seen.contains(&here))
        {
            let w = rule.values[value].clone();
            return Some((rule.bedrock_state.clone(), w, Quality::Proven));
        }
        // what it showed on others, if they all say the same
        let mut others = self
            .states
            .rules
            .iter()
            .filter(usable)
            .map(|r| (r.bedrock_state.clone(), r.values[value].clone()));
        if let Some(first) = others.next() {
            return others
                .all(|o| o == first)
                .then_some((first.0, first.1, Quality::Likely));
        }
        let words = |t: &str| -> std::collections::BTreeSet<String> {
            t.trim_start_matches("minecraft:")
                .split('_')
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect()
        };
        let mut found = vocabulary?.iter().filter_map(|(s, (_, values))| {
            if !words(prop).is_subset(&words(s)) {
                return None;
            }
            let w = if values.contains(value) {
                value.to_string()
            } else {
                match value {
                    "true" if values.contains("1") => "1".to_string(),
                    "false" if values.contains("0") => "0".to_string(),
                    _ => return None,
                }
            };
            Some((s.clone(), w, Quality::Likely))
        });
        match (found.next(), found.next()) {
            (Some(one), None) => Some(one),
            _ => None,
        }
    }

    /// A Bedrock palette entry, each state of the type the game saves it as.
    pub fn palette_entry(&self, state: &BlockState, version: i32) -> Nbt {
        let types = self.learned.bedrock.get(&state.block);
        let states = state
            .props
            .iter()
            .filter_map(|(k, v)| {
                let kind = types.and_then(|t| t.get(k)).map_or(8, |t| t.0);
                let value = match kind {
                    1 => Nbt::Byte(v.parse().ok()?),
                    2 => Nbt::Short(v.parse().ok()?),
                    3 => Nbt::Int(v.parse().ok()?),
                    4 => Nbt::Long(v.parse().ok()?),
                    _ => Nbt::String(v.clone()),
                };
                Some((k.clone(), value))
            })
            .collect();
        Nbt::Compound(BTreeMap::from([
            (
                "name".to_string(),
                Nbt::String(format!("minecraft:{}", state.block)),
            ),
            ("states".to_string(), Nbt::Compound(states)),
            ("version".to_string(), Nbt::Int(version)),
        ]))
    }
}

/// What a chunk the game finished in one dimension gives each chunk written there.
#[derive(Debug, Default, Clone)]
pub struct ChunkTemplate {
    pub version: Vec<u8>,
    /// A chunk's biomes, after its heights: the template's, as they are.
    pub biomes: Vec<u8>,
    pub copied: Vec<(u8, Vec<u8>)>,
}

/// What a world made by the game gives a conversion.
#[derive(Debug, Default, Clone)]
pub struct Template {
    pub level_dat: Vec<u8>,
    /// Named keys copied as they are: the dictionary chunks point to.
    pub named: Vec<(Vec<u8>, Vec<u8>)>,
    /// Dimension -> what its chunks take. A dimension the template has none of is not written.
    pub chunks: BTreeMap<i32, ChunkTemplate>,
    /// The `version` the game writes in each palette entry.
    pub palette_version: i32,
}

/// Reads what a conversion needs of a new world the game made. Only reads.
pub fn read_template(dir: &Path) -> Result<Template, String> {
    let level_dat = std::fs::read(dir.join("level.dat")).map_err(|e| format!("level.dat: {e}"))?;
    let mut db = Db::open(&dir.join("db"))?;
    let mut out = Template {
        level_dat,
        ..Default::default()
    };
    // dimension, x, z -> a chunk's own records by tag
    let mut chunks: BTreeMap<(i32, i32, i32), BTreeMap<u8, Vec<u8>>> = BTreeMap::new();
    db.for_each(
        &mut |key, value| {
            if key == b"LevelChunkMetaDataDictionary" {
                out.named.push((key.to_vec(), value.to_vec()));
            }
            let Some((dim, x, z, tag, y)) = chunk_key_parts(key) else {
                return;
            };
            if y.is_none() {
                chunks
                    .entry((dim, x, z))
                    .or_default()
                    .insert(tag, value.to_vec());
            } else if tag == TAG_PART && out.palette_version == 0 {
                if let Some(version) = first_palette_version(value) {
                    out.palette_version = version;
                }
            }
        },
        &mut |_, _| true,
    );
    // per dimension, the biomes most of its finished chunks have; then the first such chunk
    let mut biomes: BTreeMap<(i32, Vec<u8>), u32> = BTreeMap::new();
    let finished = |r: &BTreeMap<u8, Vec<u8>>| {
        r.contains_key(&TAG_VERSION)
            && r.get(&TAG_DATA_3D).is_some_and(|d| d.len() > 512)
            && r.get(&TAG_FINALIZED)
                .is_some_and(|f| f[..] == FINALIZED.to_le_bytes())
    };
    for ((dim, _, _), r) in chunks.iter().filter(|(_, r)| finished(r)) {
        *biomes
            .entry((*dim, r[&TAG_DATA_3D][512..].to_vec()))
            .or_default() += 1;
    }
    for dim in [0, 1, 2] {
        let Some(((_, most), _)) = biomes
            .iter()
            .filter(|((d, _), _)| *d == dim)
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        else {
            continue;
        };
        let Some((_, records)) = chunks
            .iter()
            .find(|((d, _, _), r)| *d == dim && finished(r) && r[&TAG_DATA_3D][512..] == most[..])
        else {
            continue;
        };
        out.chunks.insert(
            dim,
            ChunkTemplate {
                version: records[&TAG_VERSION].clone(),
                biomes: most.clone(),
                copied: COPIED_TAGS
                    .iter()
                    .filter_map(|tag| Some((*tag, records.get(tag)?.clone())))
                    .collect(),
            },
        );
    }
    if !out.chunks.contains_key(&0) {
        return Err("the template has no finished chunk to learn from".to_string());
    }
    if out.palette_version == 0 {
        return Err("the template's chunks are not as the game saves them".to_string());
    }
    Ok(out)
}

/// A chunk record's key: dimension, x, z, tag, and the part's height for a part.
fn chunk_key_parts(key: &[u8]) -> Option<(i32, i32, i32, u8, Option<i8>)> {
    let int = |at: usize| Some(i32::from_le_bytes(key.get(at..at + 4)?.try_into().ok()?));
    let (dim, rest) = match key.len() {
        9 | 10 => (0, 8),
        13 | 14 => (int(8)?, 12),
        _ => return None,
    };
    let tag = key[rest];
    if !(40..=66).contains(&tag) {
        return None;
    }
    Some((
        int(0)?,
        int(4)?,
        dim,
        tag,
        key.get(rest + 1).map(|y| *y as i8),
    ))
    .map(|(x, z, d, t, y)| (d, x, z, t, y))
}

/// The `version` of a part's first palette entry.
fn first_palette_version(value: &[u8]) -> Option<i32> {
    let layer = part_layer(value)?;
    let version = layer.entry(0)?.get("version")?.as_i64()?;
    i32::try_from(version).ok()
}

/// What a conversion to Bedrock did, counted by the block.
#[derive(Debug, Default)]
pub struct ToBedrock {
    pub proven: u64,
    pub likely: u64,
    pub partial: u64,
    pub no_pair: u64,
    pub air: u64,
    /// Java's property -> how many blocks lost it.
    pub dropped: BTreeMap<String, u64>,
    /// Java's block -> how many were left as air.
    pub missing: BTreeMap<String, u64>,
    /// Java's state -> how many were written on less than proof.
    pub less: BTreeMap<String, u64>,
    /// Blocks written with water inside.
    pub wet: u64,
    /// Blocks Java saved in their default state, which is not known here.
    pub java_default: u64,
    pub chunks: u64,
    pub parts: u64,
    /// Parts of a dimension Bedrock has not, or the template has no chunk of.
    pub other_dimensions: u64,
    /// Blocks without air above the nether's height in Bedrock, 128: not written.
    pub above_roof: u64,
    pub verified: u64,
    pub wrong: u64,
    pub bytes: u64,
    /// What blocks hold, and how many of those read back as written.
    pub held: HeldReport,
    pub held_read_back: u64,
    /// Entities, and how many of those read back as written.
    pub beings: BeingsReport,
    pub beings_read_back: u64,
    /// What was there and was not asked for.
    pub held_left_out: u64,
    pub beings_left_out: u64,
}

impl ToBedrock {
    /// Adds what another file's blocks came to.
    fn add_blocks(&mut self, o: &ToBedrock) {
        self.proven += o.proven;
        self.likely += o.likely;
        self.partial += o.partial;
        self.no_pair += o.no_pair;
        self.air += o.air;
        self.wet += o.wet;
        self.java_default += o.java_default;
        self.parts += o.parts;
        self.other_dimensions += o.other_dimensions;
        self.above_roof += o.above_roof;
        self.bytes += o.bytes;
        for (mine, theirs) in [
            (&mut self.dropped, &o.dropped),
            (&mut self.missing, &o.missing),
            (&mut self.less, &o.less),
        ] {
            for (what, count) in theirs {
                *mine.entry(what.clone()).or_default() += count;
            }
        }
    }

    /// Whether what was written is what is read: every block, block entity and entity.
    pub fn reads_back(&self) -> bool {
        self.wrong == 0
            && self.held_read_back == self.held.written.values().sum::<u64>()
            && self.beings_read_back == self.beings.written.values().sum::<u64>()
    }

    /// Whether anything is not there, or not as it was.
    pub fn lost_anything(&self) -> bool {
        self.partial + self.no_pair + self.above_roof + self.other_dimensions > 0
            || self.held.lost_anything()
            || self.beings.lost_anything()
    }
}

fn chunk_key(dim: i32, x: i32, z: i32, tag: u8, y: Option<i8>) -> Vec<u8> {
    let mut key = Vec::with_capacity(14);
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

/// A `level.dat` from the template's, with the new world's name.
fn level_dat(template: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let header = template
        .get(..4)
        .ok_or("the template's level.dat is cut short")?;
    let root = parse_level_dat(template).map_err(|e| format!("the template's level.dat: {e}"))?;
    let Nbt::Compound(mut fields) = root else {
        return Err("the template's level.dat is not a compound".to_string());
    };
    fields.insert("LevelName".to_string(), Nbt::String(name.to_string()));
    // the game counts its sessions down, and gives each entity the session it was made in: those
    // written here are of the first, which has to be behind
    let sessions = fields
        .get("worldStartCount")
        .and_then(Nbt::as_i64)
        .unwrap_or(FIRST_SESSIONS_LEFT)
        .min(FIRST_SESSIONS_LEFT);
    fields.insert("worldStartCount".to_string(), Nbt::Long(sessions));
    let body = write_compound(&Nbt::Compound(fields));
    let mut out = header.to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub(crate) fn check(source: &Path, to: &Path, template: &Path) -> Result<(), ConvertError> {
    if to.exists() {
        return Err(ConvertError::Exists(to.to_path_buf()));
    }
    let absolute = |p: &Path| -> PathBuf {
        std::fs::canonicalize(p).unwrap_or_else(|_| {
            let parent = p.parent().filter(|d| !d.as_os_str().is_empty());
            parent
                .and_then(|d| std::fs::canonicalize(d).ok())
                .unwrap_or_default()
                .join(p.file_name().unwrap_or_default())
        })
    };
    let into = absolute(to);
    for other in [source, template] {
        let from = absolute(other);
        if into.starts_with(&from) || from.starts_with(&into) {
            return Err(ConvertError::Nested);
        }
    }
    if !template.join("db").join("CURRENT").is_file() {
        return Err(ConvertError::NotBedrock(template.to_path_buf()));
    }
    if !kebitx_world::java::is_world(source) {
        return Err(ConvertError::Read(format!(
            "{}: not a Java world",
            source.display()
        )));
    }
    Ok(())
}

/// The palette of a conversion: each Bedrock state once, with its number.
struct Palette {
    entries: Vec<Nbt>,
    numbers: HashMap<String, u32>,
    version: i32,
}

impl Palette {
    fn number(&mut self, entry: Nbt) -> u32 {
        let text = entry_text(&entry);
        if let Some(n) = self.numbers.get(&text) {
            return *n;
        }
        let n = self.entries.len() as u32;
        self.entries.push(entry);
        self.numbers.insert(text, n);
        n
    }
}

/// A Java state, and the Bedrock one it is written as.
struct Known {
    number: u32,
    entry: Nbt,
    to: Translated,
}

/// The Java states met so far, each translated once, whichever core met it first.
struct Dictionary<'a> {
    target: &'a BedrockTarget<'a>,
    inner: Mutex<(Palette, HashMap<String, Arc<Known>>)>,
}

impl Dictionary<'_> {
    fn known(&self, text: &str) -> Arc<Known> {
        let lock = || self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = lock().1.get(text) {
            return known.clone();
        }
        // outside the lock: another core may work out the same one, and it is the same
        let to = self.target.translate(text);
        let version = lock().0.version;
        let entry = self.target.palette_entry(&to.state, version);
        let mut inner = lock();
        let number = inner.0.number(entry.clone());
        let known = Arc::new(Known { number, entry, to });
        let kept = inner.1.entry(text.to_string()).or_insert(known);
        kept.clone()
    }
}

/// What each file of a Java world gives, made on any core.
#[derive(Default)]
struct FromFile {
    out: ToBedrock,
    records: Vec<(Vec<u8>, Vec<u8>)>,
    expected: Vec<((i32, i32, i32, i8), u64)>,
    heights: BTreeMap<(i32, i32, i32), Column>,
    held: Vec<(Place4, (Nbt, String))>,
    beings: Vec<(i32, Nbt)>,
    /// The states this file has had, to ask for each once.
    known: HashMap<String, Arc<Known>>,
}

/// The height of each column of a chunk, as Bedrock counts it.
struct Column([i16; 256]);

impl Default for Column {
    fn default() -> Column {
        Column([0; 256])
    }
}

/// An entry as the world reader says it, so what is written and what is read back compare.
fn entry_text(entry: &Nbt) -> String {
    let name = entry.get("name").and_then(Nbt::as_text).unwrap_or_default();
    counted_state(&name, entry.get("states"))
}

/// What a part holds, as one number: the state of each block, in Bedrock's order, and whether
/// it has water inside.
fn fingerprint(states: impl Iterator<Item = (u32, bool)>) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (state, wet) in states {
        hasher.write_u32(state);
        hasher.write_u8(u8::from(wet));
    }
    hasher.finish()
}

/// Dimension, x, y, z.
type Place4 = (i32, i32, i32, i32);

/// Whether a Java state is of a half of a double chest.
fn is_half(state: &str) -> bool {
    let props = state.split_once('|').map_or("", |(_, p)| p);
    props
        .split(',')
        .any(|p| p == "type=left" || p == "type=right")
        && state.contains("facing=")
}

/// Where the other half of a double chest is, and which this one is, as Java's own structures
/// have them (`BlockEntityTypes::right_half_turns`).
fn half_of(carrier: &Carrier, state: &str, (x, z): (i32, i32)) -> Option<Half> {
    if !is_half(state) {
        return None;
    }
    let state = BlockState::from_counted(state);
    let facing = state.props.get("facing")?;
    let which = state.props.get("type")?;
    [(0, -1), (1, 0), (0, 1), (-1, 0)]
        .into_iter()
        .find(|(dx, dz)| {
            let half = carrier
                .types
                .chest_half(facing, i64::from(*dx), i64::from(*dz));
            half == Some(which.as_str())
        })
        .map(|(dx, dz)| Half {
            other: (x + dx, z + dz),
            left: which == "left",
        })
}

/// Java world to a new Bedrock world, on a template the game made. Nothing is changed in
/// `source` nor in `template`.
pub fn convert(
    source: &Path,
    to: &Path,
    template_dir: &Path,
    name: &str,
    carrier: &Carrier,
    options: &ConvertOptions,
    go: Go,
) -> Result<ToBedrock, ConvertError> {
    let target = carrier.target;
    check(source, to, template_dir)?;
    let template = read_template(template_dir).map_err(ConvertError::Read)?;
    let mut out = ToBedrock::default();
    let mut palette = Palette {
        entries: Vec::new(),
        numbers: HashMap::new(),
        version: template.palette_version,
    };
    let air_state = BlockState {
        block: "air".to_string(),
        props: BTreeMap::new(),
    };
    let water_state = BlockState {
        block: "water".to_string(),
        props: [("liquid_depth".to_string(), "0".to_string())].into(),
    };
    let air = palette.number(target.palette_entry(&air_state, template.palette_version));
    let water = palette.number(target.palette_entry(&water_state, template.palette_version));
    let inside_palette = [
        palette.entries[air as usize].clone(),
        palette.entries[water as usize].clone(),
    ];
    let words = Dictionary {
        target,
        inner: Mutex::new((palette, HashMap::new())),
    };
    let mut records: Vec<(Vec<u8>, Vec<u8>)> = template.named.clone();
    let mut expected: HashMap<(i32, i32, i32, i8), u64> = HashMap::new();
    let mut heights: BTreeMap<(i32, i32, i32), Column> = BTreeMap::new();
    let written = |dim: i32, y: i64| {
        parts_of(dim)
            .filter(|_| template.chunks.contains_key(&dim))
            .is_some_and(|(lowest, count)| {
                (i64::from(lowest)..i64::from(lowest + count)).contains(&(y >> 4))
            })
    };
    // what blocks hold, with the state of their block, and entities: written once all is read
    let mut held: BTreeMap<Place4, (Nbt, String)> = BTreeMap::new();
    let mut beings: Vec<(i32, Nbt)> = Vec::new();
    // on any core, with a place of its own for what the file gives
    let sections = |from: &mut FromFile,
                    dim: i32,
                    x: i32,
                    y: i32,
                    z: i32,
                    java_palette: &[String],
                    indices: &[u16]| {
        let FromFile {
            out,
            records,
            expected,
            heights,
            known,
            ..
        } = from;
        let (Some((lowest, count)), true) = (parts_of(dim), template.chunks.contains_key(&dim))
        else {
            out.other_dimensions += 1;
            return;
        };
        let min_y = lowest * 16;
        let above = y < lowest || y >= lowest + count;
        let local: Vec<Arc<Known>> = java_palette
            .iter()
            .map(|text| match known.get(text) {
                Some(k) => k.clone(),
                None => {
                    let k = words.known(text);
                    known.insert(text.clone(), k.clone());
                    k
                }
            })
            .collect();
        let mut per_entry = vec![0u64; local.len()];
        let mut blocks = vec![0u16; PART_BLOCKS];
        let mut wet = vec![false; PART_BLOCKS];
        let column = &mut heights.entry((dim, x, z)).or_default().0;
        for (java_i, index) in indices.iter().enumerate() {
            let entry = usize::from(*index);
            let Some(known) = local.get(entry) else {
                continue;
            };
            per_entry[entry] += 1;
            let (bx, by, bz) = (java_i % 16, java_i / 256, (java_i / 16) % 16);
            let bedrock_i = bx * 256 + bz * 16 + by;
            blocks[bedrock_i] = *index;
            wet[bedrock_i] = known.to.wet;
            if known.number != air && !above {
                let height = (y * 16 + by as i32 + 1 - min_y) as i16;
                let col = &mut column[bz * 16 + bx];
                *col = (*col).max(height);
            }
        }
        for (entry, count) in per_entry.iter().enumerate().filter(|(_, c)| **c > 0) {
            let to = &local[entry].to;
            match to.quality {
                Quality::Proven => out.proven += count,
                Quality::Likely => {
                    out.likely += count;
                    *out.less.entry(java_palette[entry].clone()).or_default() += count;
                }
                Quality::Partial => out.partial += count,
                Quality::NoPair => {
                    out.no_pair += count;
                    let java = &java_palette[entry];
                    let id = java.split('|').next().unwrap_or(java);
                    *out.missing.entry(bare(id).to_string()).or_default() += count;
                }
                Quality::Air => out.air += count,
            }
            if to.wet {
                out.wet += count;
            }
            if to.java_default {
                out.java_default += count;
            }
            for p in &to.dropped {
                *out.dropped.entry(p.clone()).or_default() += count;
            }
        }
        let numbers = blocks.iter().map(|i| local[usize::from(*i)].number);
        if numbers.clone().all(|n| n == air) {
            return; // nothing but air: Bedrock saves no part for it
        }
        if above {
            // Java's nether is 256 high, Bedrock's 128: what is above is not written, and said
            out.above_roof += numbers.filter(|n| *n != air).count() as u64;
            return;
        }
        let Ok(part_y) = i8::try_from(y) else {
            return;
        };
        // the part's own palette: Java's entries, each as its Bedrock state, once
        let mut part_palette: Vec<Nbt> = Vec::new();
        let mut own: HashMap<u32, u16> = HashMap::new();
        let part_indices: Vec<u16> = blocks
            .iter()
            .map(|i| {
                let state = &local[usize::from(*i)];
                *own.entry(state.number).or_insert_with(|| {
                    part_palette.push(state.entry.clone());
                    (part_palette.len() - 1) as u16
                })
            })
            .collect();
        let bytes = if wet.iter().any(|w| *w) {
            let inside: Vec<u16> = wet.iter().map(|w| u16::from(*w)).collect();
            encode_layers(
                part_y,
                &[(&part_palette, &part_indices), (&inside_palette, &inside)],
            )
        } else {
            encode_layers(part_y, &[(&part_palette, &part_indices)])
        };
        expected.push((
            (dim, x, z, part_y),
            fingerprint(numbers.zip(wet.iter().copied())),
        ));
        out.bytes += bytes.len() as u64;
        records.push((chunk_key(dim, x, z, TAG_PART, Some(part_y)), bytes));
        out.parts += 1;
    };
    let mut stopped = false;
    let files = kebitx_world::java::scan_files(
        source,
        &mut |done, total| {
            stopped = !go(Stage::Reading, done, total);
            !stopped
        },
        &sections,
        &|from: &mut FromFile, dim, be, state| {
            let at = |k: &str| be.get(k).and_then(Nbt::as_i64);
            if let (Some(x), Some(y), Some(z)) = (at("x"), at("y"), at("z")) {
                let place = (dim, x as i32, y as i32, z as i32);
                let state = state.unwrap_or("").to_string();
                from.held.push((place, (be.clone(), state)));
            }
        },
        &|from: &mut FromFile, dim, entity| from.beings.push((dim, entity.clone())),
    )
    .map_err(ConvertError::Read)?;
    for file in files.into_iter().flatten() {
        out.add_blocks(&file.out);
        records.extend(file.records);
        expected.extend(file.expected);
        held.extend(file.held);
        beings.extend(file.beings);
        for (chunk, column) in file.heights {
            let kept = heights.entry(chunk).or_default();
            for (mine, theirs) in kept.0.iter_mut().zip(column.0) {
                *mine = (*mine).max(theirs);
            }
        }
    }
    let (palette, translated) = words
        .inner
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    if stopped || !go(Stage::Writing, 0, 1) {
        return Err(ConvertError::Cancelled);
    }

    // ---- what blocks hold
    let version = template.palette_version;
    let mut held_written: BTreeMap<Place4, Nbt> = BTreeMap::new();
    if options.block_entities {
        for (place, (be, state)) in &held {
            let (dim, x, y, z) = *place;
            // a section that is not there, or above what Bedrock has: no block to be on
            let block = match translated.get(state) {
                Some(known) if written(dim, i64::from(y)) => known.to.state.block.as_str(),
                _ => "air",
            };
            let half = half_of(carrier, state, (x, z));
            // both halves or none: the other has to be there, and be the other
            let other = half.filter(|h| {
                held.get(&(dim, h.other.0, y, h.other.1))
                    .and_then(|(_, s)| half_of(carrier, s, h.other))
                    .is_some_and(|o| o.other == (x, z) && o.left != h.left)
            });
            if is_half(state) && other.is_none() {
                out.held.chests_left_single += 1;
            }
            let be = carrier.block_entity(be, block, other, version, &mut out.held);
            if let Some(be) = be {
                held_written.insert(*place, be);
            }
        }
    } else {
        out.held_left_out = held.len() as u64;
    }
    let mut by_chunk: BTreeMap<(i32, i32, i32), Vec<u8>> = BTreeMap::new();
    for ((dim, x, _, z), be) in &held_written {
        by_chunk
            .entry((*dim, x >> 4, z >> 4))
            .or_default()
            .extend_from_slice(&write_compound(be));
    }
    for ((dim, x, z), bytes) in by_chunk {
        records.push((chunk_key(dim, x, z, TAG_BLOCK_ENTITIES, None), bytes));
    }

    // ---- entities: each under its own key, and listed by its chunk
    let mut beings_written: HashMap<i64, (i32, Nbt)> = HashMap::new();
    let mut listed: BTreeMap<(i32, i32, i32), Vec<u8>> = BTreeMap::new();
    if options.entities {
        let mut serial = 0u32;
        for (dim, entity) in &beings {
            let at = |i: usize| match entity.get("Pos") {
                Some(Nbt::List(p)) => match p.get(i) {
                    Some(Nbt::Double(v)) => v.floor() as i64,
                    _ => i64::MAX,
                },
                _ => i64::MAX,
            };
            let chunk = (*dim, (at(0) >> 4) as i32, (at(2) >> 4) as i32);
            // one below the world, or above it, is still in its chunk; the nether's roof is not
            let outside = *dim == 1 && at(1) >= 128;
            let there = heights.contains_key(&chunk) && !outside && serial + 1 < MOST_ENTITIES;
            if !there {
                let id = match entity.get("id") {
                    Some(Nbt::String(id)) => bare(id).to_string(),
                    _ => "?".to_string(),
                };
                *out.beings.lost.entry(id).or_default() += 1;
                continue;
            }
            let next = serial + 1;
            let being = carrier.being(entity, next, version, &mut out.beings, &mut out.held);
            if let Some(being) = being {
                serial = next;
                let key = storage_key(serial);
                listed.entry(chunk).or_default().extend_from_slice(&key);
                let mut full = b"actorprefix".to_vec();
                full.extend_from_slice(&key);
                records.push((full, write_compound(&being)));
                beings_written.insert(unique_id(serial), (*dim, being));
            }
        }
    } else {
        out.beings_left_out = beings.len() as u64;
    }
    drop((held, beings));

    for ((dim, x, z), column) in &heights {
        let chunk = &template.chunks[dim];
        let mut data = Vec::with_capacity(512 + chunk.biomes.len());
        for h in column.0 {
            data.extend_from_slice(&h.to_le_bytes());
        }
        data.extend_from_slice(&chunk.biomes);
        records.push((chunk_key(*dim, *x, *z, TAG_DATA_3D, None), data));
        records.push((
            chunk_key(*dim, *x, *z, TAG_VERSION, None),
            chunk.version.clone(),
        ));
        records.push((
            chunk_key(*dim, *x, *z, TAG_FINALIZED, None),
            FINALIZED.to_le_bytes().to_vec(),
        ));
        for (tag, value) in &chunk.copied {
            records.push((chunk_key(*dim, *x, *z, *tag, None), value.clone()));
        }
        // the list of its entities, which the game saves empty too
        let mut key = b"digp".to_vec();
        key.extend_from_slice(&x.to_le_bytes());
        key.extend_from_slice(&z.to_le_bytes());
        if *dim != 0 {
            key.extend_from_slice(&dim.to_le_bytes());
        }
        records.push((key, listed.remove(&(*dim, *x, *z)).unwrap_or_default()));
        out.chunks += 1;
    }
    let write = |path: &Path, error: std::io::Error| ConvertError::Write {
        path: path.to_path_buf(),
        error: error.to_string(),
    };
    std::fs::create_dir_all(to).map_err(|e| write(to, e))?;
    let db = to.join("db");
    kebitx_world::leveldb_write::write_db(&db, records).map_err(|e| write(&db, e))?;
    let level = to.join("level.dat");
    let bytes = level_dat(&template.level_dat, name).map_err(ConvertError::Read)?;
    std::fs::write(&level, bytes).map_err(|e| write(&level, e))?;
    let named = to.join("levelname.txt");
    std::fs::write(&named, name).map_err(|e| write(&named, e))?;

    // ---- read back with the world reader: every part, as it was meant
    let mut seen = 0usize;
    let (mut held_back, mut beings_back) = (0, 0);
    // each part read back on any core, and told here whether it is as it was meant
    let part_back = |dim: i32, x: i32, y: i8, z: i32, layer: &Layer| {
        let meant = expected.get(&(dim, x, z, y));
        let numbers: Option<Vec<u32>> = (0..layer.palette_len())
            .map(|e| {
                let text = layer.state_text(e)?;
                palette.numbers.get(&*text).copied()
            })
            .collect();
        let inside = match layer.inside() {
            Some(l) => l.indices().map(|i| {
                // each entry of the palette is asked once, not each block
                let wet: Vec<bool> = (0..l.palette_len())
                    .map(|e| {
                        l.state_text(e)
                            .is_some_and(|t| t.starts_with("minecraft:water|"))
                    })
                    .collect();
                i.iter()
                    .map(|e| wet.get(usize::from(*e)).copied().unwrap_or(false))
                    .collect::<Vec<bool>>()
            }),
            None => Some(vec![false; PART_BLOCKS]),
        };
        let got = match (numbers, layer.indices(), inside) {
            (Some(numbers), Some(indices), Some(inside)) => Some(fingerprint(
                indices
                    .iter()
                    .map(|i| numbers.get(usize::from(*i)).copied().unwrap_or(u32::MAX))
                    .zip(inside),
            )),
            _ => None,
        };
        meant.is_some() && got.as_ref() == meant
    };
    let mut told = |right: bool| {
        seen += 1;
        if right {
            out.verified += PART_BLOCKS as u64;
        } else {
            out.wrong += PART_BLOCKS as u64;
        }
    };
    let whole = scan_parts(
        to,
        &mut |done, total| go(Stage::Checking, done, total),
        &part_back,
        &mut told,
        &mut |dim, be| {
            let at = |k: &str| be.get(k).and_then(Nbt::as_i64).unwrap_or(0) as i32;
            let meant = held_written.get(&(dim, at("x"), at("y"), at("z")));
            held_back += u64::from(meant == Some(be));
        },
        &mut |dim, being| {
            let id = being.get("UniqueID").and_then(Nbt::as_i64).unwrap_or(0);
            let meant = beings_written.get(&id);
            beings_back += u64::from(meant.is_some_and(|(d, b)| *d == dim && b == being));
        },
    )
    .map_err(ConvertError::ReadBack)?;
    if !whole {
        return Err(ConvertError::Cancelled);
    }
    out.held_read_back = held_back;
    out.beings_read_back = beings_back;
    // a part written and not read back is wrong as well
    out.wrong += (expected.len().saturating_sub(seen) * PART_BLOCKS) as u64;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::tests::{stairs, table_with};

    fn learned() -> Learned {
        let mut l = Learned::default();
        for block in ["oak_stairs", "fresh"] {
            l.bedrock.insert(
                block.to_string(),
                BTreeMap::from([
                    (
                        "weirdo_direction".to_string(),
                        (3, ["0", "1", "2", "3"].map(String::from).into()),
                    ),
                    (
                        "upside_down_bit".to_string(),
                        (1, ["0", "1"].map(String::from).into()),
                    ),
                ]),
            );
            l.bedrock_default.insert(
                block.to_string(),
                BlockState::from_java_text(&format!(
                    "{block}[upside_down_bit=0,weirdo_direction=1]"
                )),
            );
        }
        l
    }

    fn with<T>(learned: &Learned, each: impl FnOnce(&BedrockTarget) -> T) -> T {
        let blocks = table_with(&[
            ("oak_stairs", "oak_stairs"),
            ("spruce_stairs", "spruce_stairs"),
            ("fresh", "fresh"),
        ]);
        let states = stairs();
        let drops = BTreeMap::from([("oak_stairs_plant".to_string(), "oak_stairs".to_string())]);
        each(&BedrockTarget {
            blocks: &blocks,
            states: &states,
            learned,
            drops: &drops,
        })
    }

    #[test]
    fn what_the_game_showed_on_the_block_is_proven_and_the_rest_comes_from_worlds() {
        let l = learned();
        with(&l, |t| {
            let got = t.translate("minecraft:oak_stairs|facing=east");
            assert_eq!(got.quality, Quality::Proven);
            assert_eq!(
                got.state.text(),
                "oak_stairs[upside_down_bit=0,weirdo_direction=0]"
            );
            // shown on other blocks only: written, on less
            let other = t.translate("minecraft:fresh|facing=north");
            assert_eq!(other.quality, Quality::Likely);
            assert_eq!(other.state.props["weirdo_direction"], "3");
            // a property nothing says anything of is lost, and said
            let lost = t.translate("minecraft:oak_stairs|facing=east,shape=outer_left");
            assert_eq!(lost.quality, Quality::Partial);
            assert_eq!(lost.dropped, ["shape"]);
            // water inside goes to a second layer, and is no state
            let wet = t.translate("minecraft:oak_stairs|facing=east,waterlogged=true");
            assert!(wet.wet && wet.dropped.is_empty());
            assert_eq!(
                t.translate("minecraft:nothing_like_it|").quality,
                Quality::NoPair
            );
            assert_eq!(t.translate("minecraft:cave_air|").quality, Quality::Air);
            // no pair, but it drops a block that has one: that block, on less
            let dropped = t.translate("minecraft:oak_stairs_plant|");
            assert_eq!(dropped.state.block, "oak_stairs");
            assert_eq!(dropped.quality, Quality::Likely);
        });
    }

    #[test]
    fn a_block_saved_in_its_default_state_needs_the_games_report() {
        let mut l = learned();
        with(&l, |t| {
            let got = t.translate("minecraft:oak_stairs|");
            assert!(got.java_default);
            assert_eq!(got.quality, Quality::Likely);
        });
        l.java_default.insert(
            "oak_stairs".to_string(),
            BlockState::from_java_text("oak_stairs[facing=north]"),
        );
        with(&l, |t| {
            let got = t.translate("minecraft:oak_stairs|");
            assert!(!got.java_default);
            assert_eq!(got.quality, Quality::Proven);
            assert_eq!(got.state.props["weirdo_direction"], "3");
        });
    }

    #[test]
    fn each_state_is_written_as_the_type_the_game_saves_it_as() {
        let l = learned();
        with(&l, |t| {
            let state =
                BlockState::from_java_text("oak_stairs[upside_down_bit=1,weirdo_direction=2]");
            let entry = t.palette_entry(&state, 18_100_000);
            let states = entry.get("states").unwrap();
            assert_eq!(states.get("upside_down_bit"), Some(&Nbt::Byte(1)));
            assert_eq!(states.get("weirdo_direction"), Some(&Nbt::Int(2)));
            assert_eq!(entry.get("version"), Some(&Nbt::Int(18_100_000)));
            assert_eq!(
                entry_text(&entry),
                "minecraft:oak_stairs|upside_down_bit=1,weirdo_direction=2"
            );
        });
    }

    #[test]
    fn a_chunk_key_says_its_dimension_only_outside_the_overworld() {
        let overworld = chunk_key(0, 3, -2, TAG_PART, Some(-4));
        assert_eq!(overworld.len(), 10);
        assert_eq!(
            chunk_key_parts(&overworld),
            Some((0, 3, -2, TAG_PART, Some(-4)))
        );
        let nether = chunk_key(1, -7, 5, TAG_DATA_3D, None);
        assert_eq!(nether.len(), 13);
        assert_eq!(
            chunk_key_parts(&nether),
            Some((1, -7, 5, TAG_DATA_3D, None))
        );
        assert_eq!(chunk_key_parts(b"LevelChunkMetaDataDictionary"), None);
        // the nether is 128 high in Bedrock, from 0; the overworld from -64
        assert_eq!(parts_of(0), Some((-4, 24)));
        assert_eq!(parts_of(1), Some((0, 8)));
        assert_eq!(parts_of(2), Some((0, 16)));
        assert_eq!(parts_of(7), None);
    }

    #[test]
    fn a_level_dat_keeps_the_templates_and_takes_the_new_name() {
        let fields = Nbt::Compound(BTreeMap::from([
            ("LevelName".to_string(), Nbt::String("flat".to_string())),
            ("SpawnY".to_string(), Nbt::Int(32767)),
        ]));
        let body = write_compound(&fields);
        let mut template = 10i32.to_le_bytes().to_vec();
        template.extend_from_slice(&(body.len() as u32).to_le_bytes());
        template.extend_from_slice(&body);
        let written = level_dat(&template, "mine (kebitx)").unwrap();
        assert_eq!(written[..4], template[..4]);
        let back = parse_level_dat(&written).unwrap();
        assert_eq!(
            back.get("LevelName"),
            Some(&Nbt::String("mine (kebitx)".to_string()))
        );
        assert_eq!(back.get("SpawnY"), Some(&Nbt::Int(32767)));
        assert!(level_dat(&[1, 2], "x").is_err());
    }

    #[test]
    fn nothing_is_written_over_or_inside_what_is_read() {
        let base = std::env::temp_dir().join(format!("kebitx-tb-{}", std::process::id()));
        let source = base.join("java");
        let template = base.join("template");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&template).unwrap();
        assert!(matches!(
            check(&source, &template, &template),
            Err(ConvertError::Exists(_))
        ));
        assert!(matches!(
            check(&source, &source.join("out"), &template),
            Err(ConvertError::Nested)
        ));
        assert!(matches!(
            check(&source, &template.join("out"), &template),
            Err(ConvertError::Nested)
        ));
        // a template the game did not make
        assert!(matches!(
            check(&source, &base.join("out"), &template),
            Err(ConvertError::NotBedrock(_))
        ));
        assert!(read_template(&template).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Set `KEBITX_TEST_WORLD` to a Bedrock world that has been to the nether and the end.
    #[test]
    fn a_real_template_gives_each_dimension_its_own_chunk() {
        let Some(world) = std::env::var_os("KEBITX_TEST_WORLD") else {
            return;
        };
        let template = read_template(Path::new(&world)).unwrap();
        assert_eq!(
            template.chunks.keys().copied().collect::<Vec<_>>(),
            [0, 1, 2]
        );
        // the biomes of each are saved part by part, and each has its own number of parts
        let sizes: Vec<usize> = template.chunks.values().map(|c| c.biomes.len()).collect();
        assert!(sizes.iter().all(|s| *s > 0));
        assert!(template.palette_version > 0);
    }

    /// Set `KEBITX_TEST_JAVA_WORLD` to a Java world and `KEBITX_TEST_TEMPLATE` to a new world
    /// Bedrock made: the result is written in a temporary folder, read back, and removed.
    #[test]
    fn a_real_java_world_to_bedrock() {
        let (Some(java), Some(template)) = (
            std::env::var_os("KEBITX_TEST_JAVA_WORLD"),
            std::env::var_os("KEBITX_TEST_TEMPLATE"),
        ) else {
            return;
        };
        let install = kebitx_core::vanilla::install_dir().expect("the game");
        let jar = crate::JavaAssets::discover()
            .and_then(|j| j.jar_in(None))
            .expect("Java");
        let lang = crate::lang::BedrockLang::from_install(&install);
        let blocks = crate::blocks::build(
            &crate::blocks::java_side(&jar),
            &crate::blocks::bedrock_side(&install, &lang.en),
        );
        let kept = Learned::embedded();
        let mut proofs = crate::states::game_proofs(&install);
        kept.apply_to(&mut proofs);
        let mut props = crate::states::java_props(&jar);
        kept.extend_props(&mut props);
        let states = StateTable::new(proofs, props);
        let drops = java_block_drops(&jar);
        assert_eq!(drops.get("kelp_plant").map(String::as_str), Some("kelp"));
        let target = BedrockTarget {
            blocks: &blocks,
            states: &states,
            learned: &kept,
            drops: &drops,
        };
        // kelp keeps its water: Bedrock worlds save it wet, and Java's has no waterlogged
        assert!(target.translate("minecraft:kelp_plant|").wet);
        // the game's report knows Java's defaults: a log standing up is proven
        let log = target.translate("minecraft:deepslate|");
        assert_eq!(log.quality, Quality::Proven);
        assert_eq!(log.state.text(), "deepslate[pillar_axis=y]");
        let items = crate::held::ItemTable::new(&jar, &lang.en);
        let loot = crate::loot::LootRefs::build(&install, &jar);
        let entities = crate::beings::EntityTable::new(&jar, &lang.en);
        let definitions = crate::carried::Definitions::from_install(&install);
        let types = crate::held::BlockEntityTypes::from_jar(&jar);
        let carrier = Carrier::new(&target, &items, &loot, &entities, &definitions, &types);
        // the villager worlds save, and not the old one of the same name
        assert_eq!(
            carrier.entity("minecraft:villager").unwrap().0,
            "villager_v2"
        );
        let to = std::env::temp_dir().join(format!("kebitx-tb-real-{}", std::process::id()));
        let done = convert(
            Path::new(&java),
            &to,
            Path::new(&template),
            "test",
            &carrier,
            &ConvertOptions::default(),
            &mut |_, _, _| true,
        );
        let _ = std::fs::remove_dir_all(&to);
        let done = done.unwrap();
        assert!(done.parts > 0 && done.verified > 0);
        assert!(done.reads_back());
        assert!(!done.held.written.is_empty() && !done.beings.written.is_empty());
        assert!(done.proven > done.likely + done.partial + done.no_pair);
    }
}

//! The states of a block in both editions: which way it faces, and so on.
//!
//! The game itself has done part of this. Most of Bedrock's structures come in Java's format, and
//! their jigsaw blocks say what they become (`final_state`, in Java's words). Its
//! `jigsawstructure_metadata_registry.dat` holds the same pieces after conversion, in
//! Bedrock's words. The same structure on both sides (the same size, and the same jigsaws at
//! the same places, with the same `name`, `pool` and `target`) is a conversion made by Mojang,
//! and so the only real proof there is. It covers few blocks, but enough to learn some rules:
//!
//! - [`Kind::Game`]: the game converted this value. A rule needs values that map one to one,
//!   and something that says it is no chance: the same words in its two names, or else three
//!   values or more, or two on two blocks. A lone value also has to read plainly: the
//!   game saves the leaves of its structures with `persistent_bit=0`, and that says nothing
//!   of what `persistent` means.
//! - [`Kind::Inferred`]: a rule the game showed on other blocks of the same state.
//! - [`Kind::Words`]: the names share their words and the values translate plainly
//!   (`open` and `open_bit`, `true` and `1`). That is one kind of evidence, and no more.
//!
//! A real world can prove far more: see [`crate::placed`].
//!
//! - [`Kind::World`]: what a world shows of a number by the blocks around it, or the values
//!   of both sides say: see [`crate::meant`].
//!
//! Anything else is unknown, and said to be. What a number means is never guessed:
//! `facing_direction` and `direction` mean different things on different blocks.
//!
//! This goes from Bedrock to Java for now, and reads only.

use crate::blocks::BlockTable;
use crate::meant::{by_order, by_words, Meant};
use kebitx_core::codec::inflate::gunzip;
use kebitx_core::json::{self, Json};
use kebitx_core::nbt::{read_compound_network, Nbt};
use kebitx_core::nbt_raw::{Raw, LIST};
use kebitx_core::vanilla::files::{every_layer, PackKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

const REGISTRY: &str = "jigsawstructure_metadata_registry.dat";
/// The game's structures are small; this is far above any of them.
const MAX_STRUCTURE_BYTES: usize = 64 << 20;

/// A block and its states, in either game's words, without `minecraft:`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BlockState {
    pub block: String,
    pub props: BTreeMap<String, String>,
}

fn bare(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

impl BlockState {
    /// `minecraft:oak_stairs[facing=north,half=top]`, as Java writes one in text.
    pub fn from_java_text(text: &str) -> Self {
        let (block, rest) = text.split_once('[').unwrap_or((text, ""));
        BlockState {
            block: bare(block).to_string(),
            props: pairs_in(rest.trim_end_matches(']')),
        }
    }
    /// `oak_stairs[facing=north,half=top]`, or `stone` with no states.
    pub fn text(&self) -> String {
        if self.props.is_empty() {
            return self.block.clone();
        }
        let props: Vec<String> = self.props.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{}[{}]", self.block, props.join(","))
    }
    /// `minecraft:stone|a=1,b=x`, as `kebitx_world` counts them.
    pub fn from_counted(text: &str) -> Self {
        let (block, rest) = text.split_once('|').unwrap_or((text, ""));
        BlockState {
            block: bare(block).to_string(),
            props: pairs_in(rest),
        }
    }
}

fn pairs_in(text: &str) -> BTreeMap<String, String> {
    text.split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// What makes a jigsaw the same one on both sides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub name: String,
    pub pool: String,
    pub target: String,
    /// The size of its structure.
    pub size: [i32; 3],
    /// Where it is in there.
    pub pos: [i32; 3],
}

/// A jigsaw block in a structure file: Java's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaPiece {
    pub key: Key,
    pub orientation: String,
    pub final_state: BlockState,
}

/// The same piece, converted by the game: Bedrock's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BedrockPiece {
    pub key: Key,
    pub jigsaw: BlockState,
    pub final_state: BlockState,
}

/// What the game's own conversion proves.
#[derive(Debug, Default, Clone)]
pub struct GameProofs {
    /// Java state -> Bedrock state, and how many pieces say so.
    pub pairs: BTreeMap<BlockState, (BlockState, u32)>,
    /// Java states with two answers, left out.
    pub disputed: usize,
    /// Pieces found on both sides.
    pub pieces: usize,
}

/// Pair the structures of each side, each one a list of its jigsaws. Pure: the tests give
/// it what they want.
pub fn proofs_from(java: &[Vec<JavaPiece>], bedrock: &[Vec<BedrockPiece>]) -> GameProofs {
    // the same jigsaws at the same places: the same structure, whichever versions of it
    type Keys<'a> = BTreeSet<&'a Key>;
    /// Each place: its jigsaw, as each side says it, and what it becomes.
    type Places<'a, J> = BTreeMap<&'a Key, BTreeSet<(J, &'a BlockState)>>;
    let mut java_by: BTreeMap<Keys, Places<&str>> = BTreeMap::new();
    for file in java {
        let keys: Keys = file.iter().map(|p| &p.key).collect();
        let places = java_by.entry(keys).or_default();
        for p in file {
            places
                .entry(&p.key)
                .or_default()
                .insert((&p.orientation, &p.final_state));
        }
    }
    let mut bedrock_by: BTreeMap<Keys, Places<&BlockState>> = BTreeMap::new();
    for structure in bedrock {
        let keys: Keys = structure.iter().map(|p| &p.key).collect();
        let places = bedrock_by.entry(keys).or_default();
        for p in structure {
            places
                .entry(&p.key)
                .or_default()
                .insert((&p.jigsaw, &p.final_state));
        }
    }
    let mut out = GameProofs::default();
    let mut answers: BTreeMap<BlockState, BTreeMap<BlockState, u32>> = BTreeMap::new();
    let mut vote = |j: BlockState, b: &BlockState| {
        *answers.entry(j).or_default().entry(b.clone()).or_default() += 1;
    };
    for (keys, on_java) in &java_by {
        let Some(on_bedrock) = bedrock_by.get(keys) else {
            continue;
        };
        for (key, j) in on_java {
            let Some(b) = on_bedrock.get(key) else {
                continue;
            };
            out.pieces += 1;
            // the same place in two versions of a structure can hold two things
            let j: Vec<_> = j.iter().copied().collect();
            let b: Vec<_> = b.iter().copied().collect();
            let ([(orientation, java_final)], [(jigsaw, bedrock_final)]) =
                (j.as_slice(), b.as_slice())
            else {
                continue;
            };
            vote((*java_final).clone(), bedrock_final);
            let java_jigsaw = BlockState {
                block: "jigsaw".to_string(),
                props: [("orientation".to_string(), orientation.to_string())].into(),
            };
            vote(java_jigsaw, jigsaw);
        }
    }
    for (j, mut found) in answers {
        if found.len() == 1 {
            out.pairs.insert(j, found.pop_first().expect("one"));
        } else {
            out.disputed += 1;
        }
    }
    out
}

fn text<'a>(nbt: &'a Nbt, key: &str) -> Option<&'a str> {
    match nbt.get(key)? {
        Nbt::String(s) => Some(s),
        _ => None,
    }
}

/// A palette's block, in any form of the game's.
pub(crate) fn palette_name(entry: &Nbt) -> Option<&str> {
    kebitx_world::java::palette_entry(entry).map(|e| e.0)
}
pub(crate) fn palette_props(entry: &Nbt) -> Option<&Nbt> {
    kebitx_world::java::palette_entry(entry).and_then(|e| e.1)
}

/// `[x, y, z]`, as Java's structures say a size or a place.
fn three_ints(nbt: Option<&Nbt>) -> Option<[i32; 3]> {
    let Some(Nbt::List(list)) = nbt else {
        return None;
    };
    let [x, y, z] = list.as_slice() else {
        return None;
    };
    Some([
        i32::try_from(x.as_i64()?).ok()?,
        i32::try_from(y.as_i64()?).ok()?,
        i32::try_from(z.as_i64()?).ok()?,
    ])
}

/// The jigsaws of one of the structure files in Java's format. Some of those files are in
/// Bedrock's words already (`grass_path`, with no orientation): those convert nothing, so
/// they prove nothing, and `None` leaves them out.
fn java_pieces(gz: &[u8]) -> Option<Vec<JavaPiece>> {
    let raw = gunzip(gz, MAX_STRUCTURE_BYTES).ok()?;
    let root = structure(&raw)?;
    let blocks = root.get("blocks").filter(|b| b.tag == LIST)?;
    let size = three_ints(root.get("size").and_then(|s| s.value()).as_ref())?;
    // one palette, or several that differ in what they look like: a jigsaw stays one
    let palette = match (root.get("palette"), root.get("palettes")) {
        (Some(p), _) if p.tag == LIST => values(&p),
        (_, Some(all)) if all.tag == LIST => {
            let mut first = None;
            all.items(|p| {
                first.get_or_insert(p);
            });
            first
                .filter(|p| p.tag == LIST)
                .map(|p| values(&p))
                .unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let jigsaw: Vec<bool> = palette
        .iter()
        .map(|e| palette_name(e) == Some("minecraft:jigsaw"))
        .collect();
    let mut out = Vec::new();
    // of the thousands of blocks, only the jigsaws are looked at more closely
    let mut whole = true;
    blocks.items(|block| {
        let entry = block
            .get("state")
            .and_then(|s| s.number())
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| jigsaw.get(*i) == Some(&true));
        let (Some(entry), true) = (entry, whole) else {
            return;
        };
        let Some(tag) = block.get("nbt").and_then(|t| t.value()) else {
            return;
        };
        // older jigsaws have other fields: what the game makes of them is `minecraft:empty`,
        // and of a final state not said, air
        let field = |name: &str| text(&tag, name).unwrap_or("minecraft:empty").to_string();
        let final_state = text(&tag, "final_state").unwrap_or("minecraft:air");
        let orientation = palette_props(&palette[entry]).and_then(|p| text(p, "orientation"));
        let pos = three_ints(block.get("pos").and_then(|p| p.value()).as_ref());
        let (Some(orientation), Some(pos)) = (orientation, pos) else {
            whole = false;
            return;
        };
        out.push(JavaPiece {
            key: Key {
                name: field("name"),
                pool: field("pool"),
                target: field("target"),
                size,
                pos,
            },
            orientation: orientation.to_string(),
            final_state: BlockState::from_java_text(final_state),
        });
    })?;
    whole.then_some(out)
}

/// A structure file's root, looked at where it lies; `None` if it is damaged anywhere, as reading it
/// whole would say. Only what is asked of it becomes a value: its palettes, and not its blocks.
fn structure(raw: &[u8]) -> Option<Raw<'_>> {
    let root = Raw::root(raw)?;
    root.bytes()?;
    Some(root)
}

/// A list's values.
fn values(list: &Raw) -> Vec<Nbt> {
    let mut out = Vec::new();
    list.items(|item| out.extend(item.value()));
    out
}

fn bedrock_state(nbt: &Nbt) -> Option<BlockState> {
    let mut props = BTreeMap::new();
    if let Some(Nbt::Compound(states)) = nbt.get("states") {
        for (k, v) in states {
            props.insert(k.clone(), v.as_text()?);
        }
    }
    Some(BlockState {
        block: bare(text(nbt, "name")?).to_string(),
        props,
    })
}

/// Reads the registry in order; every step refuses what is not there.
struct Registry<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Registry<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn varint(&mut self) -> Option<usize> {
        let (mut value, mut shift) = (0usize, 0u32);
        loop {
            let byte = *self.take(1)?.first()?;
            value |= usize::from(byte & 0x7f).checked_shl(shift)?;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
            if shift >= 35 {
                return None;
            }
        }
    }
    fn string(&mut self) -> Option<&'a str> {
        let n = self.varint()?;
        std::str::from_utf8(self.take(n)?).ok()
    }
    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn three(&mut self) -> Option<[i32; 3]> {
        Some([self.int()?, self.int()?, self.int()?])
    }
    fn state(&mut self) -> Option<BlockState> {
        let n = self.varint()?;
        let (nbt, used) = read_compound_network(self.take(n)?).ok()?;
        if used != n {
            return None;
        }
        bedrock_state(&nbt)
    }
}

/// The registry's pieces. Its format is published nowhere, so it has to prove itself: a
/// version, the structures, each with an 8-byte hash, its size and its jigsaws, and the file
/// must end exactly there. Anything else and nothing of it is used.
fn bedrock_pieces(bytes: &[u8]) -> Option<Vec<Vec<BedrockPiece>>> {
    let mut r = Registry { bytes, at: 0 };
    r.string()?;
    let structures = r.varint()?;
    let mut out = Vec::new();
    for _ in 0..structures {
        r.take(8)?;
        let size = r.three()?;
        let jigsaws = r.varint()?;
        let mut pieces = Vec::new();
        for _ in 0..jigsaws {
            let name = r.string()?.to_string();
            let pool = r.string()?.to_string();
            let target = r.string()?.to_string();
            let jigsaw = r.state()?;
            let final_state = r.state()?;
            r.string()?; // joint
            let pos = r.three()?;
            r.take(8)?; // the two priorities
            pieces.push(BedrockPiece {
                key: Key {
                    name,
                    pool,
                    target,
                    size,
                    pos,
                },
                jigsaw,
                final_state,
            });
        }
        out.push(pieces);
    }
    (r.at == bytes.len()).then_some(out)
}

/// What the installed game's own conversion proves.
pub fn game_proofs(install: &Path) -> GameProofs {
    let java: Vec<Vec<JavaPiece>> = every_layer(
        install,
        PackKind::Behavior,
        |p| p.ends_with(".nbt"),
        |_, b| java_pieces(b),
    );
    let bedrock: Vec<Vec<BedrockPiece>> = every_layer(
        install,
        PackKind::Behavior,
        |p| p.ends_with(REGISTRY),
        |_, b| bedrock_pieces(b),
    )
    .into_iter()
    .flatten()
    .collect();
    proofs_from(&java, &bedrock)
}

// ------------------------------------------------------------------ the rules

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Game,
    World,
    Inferred,
    Words,
}

/// Bedrock's state, as Java's property: only the values seen in a conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub java_prop: String,
    pub bedrock_state: String,
    /// Java's value -> Bedrock's.
    pub values: BTreeMap<String, String>,
    /// Which block each value was seen on.
    pub seen: BTreeSet<(String, String)>,
}

/// `minecraft:cardinal_direction` -> `cardinal`, `direction`.
fn name_words(name: &str) -> BTreeSet<&str> {
    bare(name).split('_').filter(|w| !w.is_empty()).collect()
}

/// Every word of Java's name is in Bedrock's: `open` and `open_bit`, `axis` and `pillar_axis`.
fn words_agree(java: &str, bedrock: &str) -> bool {
    let (j, b) = (name_words(java), name_words(bedrock));
    !j.is_empty() && j.is_subset(&b)
}

pub fn learn_rules(proofs: &GameProofs) -> Vec<Rule> {
    type Seen = BTreeMap<String, BTreeSet<String>>;
    // block by block: `facing_direction` can mean something else on another
    let mut seen: BTreeMap<(&str, &str, &str), Seen> = BTreeMap::new();
    for (java, (bedrock, _)) in &proofs.pairs {
        for (p, v) in &java.props {
            for (s, w) in &bedrock.props {
                seen.entry((&java.block, p, s))
                    .or_default()
                    .entry(v.clone())
                    .or_default()
                    .insert(w.clone());
            }
        }
    }
    let mut rules: Vec<Rule> = Vec::new();
    for ((block, p, s), values) in seen {
        let one_each = values.values().all(|w| w.len() == 1);
        let answers: BTreeSet<&String> = values.values().flatten().collect();
        if !one_each || answers.len() != values.len() {
            continue;
        }
        // a lone value could belong to any state next to it
        let plainly = |(v, w): (&String, &BTreeSet<String>)| {
            w.iter().next().is_some_and(|w| reads_plainly(v, w))
        };
        if values.len() < 2 && !values.iter().all(plainly) {
            continue;
        }
        let values: BTreeMap<String, String> = values
            .into_iter()
            .map(|(v, w)| (v, w.into_iter().next().expect("one")))
            .collect();
        let seen: BTreeSet<(String, String)> = values
            .keys()
            .map(|v| (block.to_string(), v.clone()))
            .collect();
        // blocks that agree are one rule; two that do not, two
        let same = rules.iter_mut().find(|r| {
            r.java_prop == p && r.bedrock_state == s && {
                let mut both = r.values.clone();
                let fits = values.iter().all(|(v, w)| {
                    both.insert(v.clone(), w.clone())
                        .is_none_or(|old| old == *w)
                });
                let distinct: BTreeSet<&String> = both.values().collect();
                fits && distinct.len() == both.len()
            }
        });
        match same {
            Some(rule) => {
                rule.values.extend(values);
                rule.seen.extend(seen);
            }
            None => rules.push(Rule {
                java_prop: p.to_string(),
                bedrock_state: s.to_string(),
                values,
                seen,
            }),
        }
    }
    // with no words in common, two values on one block can be chance: a few pieces where the
    // shape of stairs happened to go with which way up they are
    rules.retain(|r| {
        let blocks: BTreeSet<&String> = r.seen.iter().map(|(b, _)| b).collect();
        words_agree(&r.java_prop, &r.bedrock_state)
            || r.values.len() >= 3
            || (r.values.len() >= 2 && blocks.len() >= 2)
    });
    rules
}

/// The same value in both, or `true` and `1`, `false` and `0`.
fn reads_plainly(java: &str, bedrock: &str) -> bool {
    java == bedrock || matches!((java, bedrock), ("true", "1") | ("false", "0"))
}

/// Java's blocks and their properties, from the files that draw them and from the palettes
/// of its structures. A property neither shows (`level` on most blocks) is not there.
pub type JavaProps = HashMap<String, BTreeMap<String, BTreeSet<String>>>;

fn add_condition(when: &Json, into: &mut BTreeMap<String, BTreeSet<String>>) {
    for (key, value) in when.as_object().into_iter().flatten() {
        if key == "OR" || key == "AND" {
            for part in value.as_array().into_iter().flatten() {
                add_condition(part, into);
            }
        } else if let Some(values) = value.as_str() {
            into.entry(key.clone())
                .or_default()
                .extend(values.split('|').map(str::to_string));
        }
    }
}

/// Every block in a structure's palettes, with the properties it was saved with.
fn add_palettes(gz: &[u8], out: &mut JavaProps) {
    let Ok(raw) = gunzip(gz, MAX_STRUCTURE_BYTES) else {
        return;
    };
    let Some(root) = structure(&raw) else {
        return;
    };
    let mut entries: Vec<Nbt> = Vec::new();
    if let Some(one) = root.get("palette").filter(|p| p.tag == LIST) {
        entries.extend(values(&one));
    }
    if let Some(many) = root.get("palettes").filter(|p| p.tag == LIST) {
        many.items(|p| {
            if p.tag == LIST {
                entries.extend(values(&p));
            }
        });
    }
    for entry in &entries {
        let Some(name) = palette_name(entry) else {
            continue;
        };
        let props = out.entry(bare(name).to_string()).or_default();
        if let Some(Nbt::Compound(saved)) = palette_props(entry) {
            for (k, v) in saved {
                if let Some(v) = v.as_text() {
                    props.entry(k.clone()).or_default().insert(v);
                }
            }
        }
    }
}

pub fn java_props(jar: &crate::java::JavaJar) -> JavaProps {
    let mut out = JavaProps::new();
    let prefix = "assets/minecraft/blockstates/";
    let structures: Vec<String> = jar
        .zip
        .names()
        .filter(|n| n.starts_with("data/minecraft/structure/") && n.ends_with(".nbt"))
        .cloned()
        .collect();
    let shown = kebitx_core::par::par_map(&structures, |name| {
        let mut one = JavaProps::new();
        add_palettes(jar.read(name).as_deref().unwrap_or_default(), &mut one);
        one
    });
    for (block, props) in shown.into_iter().flatten() {
        let all = out.entry(block).or_default();
        for (prop, values) in props {
            all.entry(prop).or_default().extend(values);
        }
    }
    let names: Vec<String> = jar
        .zip
        .names()
        .filter(|n| n.starts_with(prefix) && n.ends_with(".json"))
        .cloned()
        .collect();
    for name in names {
        let id = name[prefix.len()..].trim_end_matches(".json").to_string();
        let props = out.entry(id).or_default();
        let Some(state) = jar
            .read(&name)
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok())
        else {
            continue;
        };
        for (variant, _) in state
            .get("variants")
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
        {
            for (k, v) in pairs_in(variant) {
                props.entry(k).or_default().insert(v);
            }
        }
        for part in state
            .get("multipart")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(when) = part.get("when") {
                add_condition(when, props);
            }
        }
    }
    out
}

/// What the game proves, and what is known of each edition's blocks: enough to translate.
#[derive(Debug, Default, Clone)]
pub struct StateTable {
    pub proofs: GameProofs,
    pub rules: Vec<Rule>,
    pub java: JavaProps,
    /// Bedrock's state -> Java's, the reverse of `proofs.pairs`.
    exact: HashMap<BlockState, BlockState>,
    /// What worlds showed of what numbers mean.
    pub meant: Meant,
    /// Bedrock's block -> its states and the values worlds have them with.
    values: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

impl StateTable {
    pub fn new(mut proofs: GameProofs, java: JavaProps) -> Self {
        // what names no Java block was not said in Java's words
        proofs.pairs.retain(|j, _| java.contains_key(&j.block));
        let rules = learn_rules(&proofs);
        let mut seen: HashMap<BlockState, Vec<BlockState>> = HashMap::new();
        for (j, (b, _)) in &proofs.pairs {
            // what its sides touch comes from its neighbours, in each game its own way: a
            // fence saved with `connection_west=0` where Java said `west=true` is no translation
            let by_neighbours = ["north", "east", "south", "west"]
                .iter()
                .any(|side| j.props.contains_key(*side));
            if !by_neighbours {
                seen.entry(b.clone()).or_default().push(j.clone());
            }
        }
        let exact = seen
            .into_iter()
            .filter(|(_, java)| java.len() == 1)
            .map(|(b, mut java)| (b, java.remove(0)))
            .collect();
        StateTable {
            proofs,
            rules,
            java,
            exact,
            meant: Meant::default(),
            values: BTreeMap::new(),
        }
    }

    /// With what worlds showed of what numbers mean, and the values each state has been seen with.
    pub fn knowing(mut self, learned: &crate::learned::Learned) -> Self {
        self.meant = learned.meant.clone();
        self.values = learned
            .bedrock
            .iter()
            .map(|(block, states)| {
                let each = states
                    .iter()
                    .map(|(s, (_, values))| (s.clone(), values.clone()));
                (block.clone(), each.collect())
            })
            .collect();
        self
    }

    /// Java's properties for one of Bedrock's states on a block, surest first: what the game
    /// converted there, what a world shows, what the game converted on others, what words say.
    pub fn properties_of(
        &self,
        java_block: &str,
        bedrock_block: &str,
        state: &str,
        value: &str,
    ) -> Option<(Vec<(String, String)>, Kind)> {
        let one = |(p, v, kind): (String, String, Kind)| (vec![(p, v)], kind);
        let said = self.translate(java_block, state, value);
        if said.as_ref().is_some_and(|s| s.2 == Kind::Game) {
            return said.map(one);
        }
        let props = self.java.get(java_block)?;
        if let Some(shown) = self.meant.java_of(java_block, props, state, value) {
            return Some((shown, Kind::World));
        }
        said.map(one).or_else(|| {
            let seen = self.values.get(bedrock_block)?.get(state)?;
            let (p, v) =
                by_order(seen, props, value).or_else(|| by_words(state, seen, props, value))?;
            Some((vec![(p, v)], Kind::Words))
        })
    }

    /// The Java state the game itself made of exactly this one, if it did.
    pub fn exact_java(&self, bedrock: &BlockState) -> Option<&BlockState> {
        self.exact.get(bedrock)
    }

    /// The way back of what is worked out from the values alone.
    pub fn back_by_values(
        &self,
        java_block: &str,
        bedrock_block: &str,
        prop: &str,
        value: &str,
    ) -> Option<(String, String)> {
        let props = self.java.get(java_block)?;
        let mut found = self
            .values
            .get(bedrock_block)?
            .iter()
            .filter_map(|(state, seen)| {
                let is_it = |w: &&String| {
                    let java = by_order(seen, props, w).or_else(|| by_words(state, seen, props, w));
                    java.is_some_and(|(p, v)| p == prop && v == value)
                };
                Some((state.clone(), seen.iter().find(is_it)?.clone()))
            });
        match (found.next(), found.next()) {
            (Some(one), None) => Some(one),
            _ => None,
        }
    }

    /// Java's property for one of Bedrock's states on a block; `None` if nothing says.
    pub fn translate(
        &self,
        java_block: &str,
        state: &str,
        value: &str,
    ) -> Option<(String, String, Kind)> {
        let props = self.java.get(java_block)?;
        let usable = |r: &&Rule| {
            r.bedrock_state == state
                && props.contains_key(&r.java_prop)
                && r.values.values().any(|w| w == value)
        };
        // what the game showed on this very block
        for rule in self.rules.iter().filter(usable) {
            if let Some((v, _)) = rule.values.iter().find(|(_, w)| *w == value) {
                let here = rule.seen.contains(&(java_block.to_string(), v.clone()));
                if here && props[&rule.java_prop].contains(v) {
                    return Some((rule.java_prop.clone(), v.clone(), Kind::Game));
                }
            }
        }
        // what it showed on others, if they all say the same
        let mut others = self.rules.iter().filter(usable).filter_map(|rule| {
            let (v, _) = rule.values.iter().find(|(_, w)| *w == value)?;
            props[&rule.java_prop]
                .contains(v)
                .then(|| (rule.java_prop.clone(), v.clone()))
        });
        if let Some(first) = others.next() {
            return others
                .all(|o| o == first)
                .then_some((first.0, first.1, Kind::Inferred));
        }
        let mut found = props.iter().filter_map(|(p, values)| {
            if !words_agree(p, state) {
                return None;
            }
            let plain = values.contains(value).then(|| value.to_string());
            let yes_no = match value {
                "1" if values.contains("true") => Some("true".to_string()),
                "0" if values.contains("false") => Some("false".to_string()),
                _ => None,
            };
            Some((p.clone(), plain.or(yes_no)?, Kind::Words))
        });
        // two properties with the same words: which one it is cannot be told
        match (found.next(), found.next()) {
            (Some(one), None) => Some(one),
            _ => None,
        }
    }
}

/// How many of a Bedrock world's blocks can have their states said in Java's words.
#[derive(Debug, Default)]
pub struct StateCoverage {
    /// Blocks with no states at all, or with a state the game itself converted.
    pub proven: u64,
    /// Blocks where one of the states rests on its words only.
    pub likely: u64,
    /// Blocks with a state nothing here can translate.
    pub unknown: u64,
    /// Blocks with no pair in the block table.
    pub no_block: u64,
    /// Bedrock's state -> how many blocks it stopped, and on which block most.
    pub stopped: BTreeMap<String, (u64, BTreeMap<String, u64>)>,
}

pub fn coverage(
    table: &BlockTable,
    states: &StateTable,
    counted: &BTreeMap<String, u64>,
    air: &[&str],
) -> StateCoverage {
    let mut out = StateCoverage::default();
    for (text, &count) in counted {
        let block_id = text.split('|').next().unwrap_or(text);
        if air.contains(&block_id) {
            continue;
        }
        let Some(pair) = table.for_bedrock(block_id) else {
            out.no_block += count;
            continue;
        };
        let state = BlockState::from_counted(text);
        if state.props.is_empty() || states.exact.contains_key(&state) {
            out.proven += count;
            continue;
        }
        let mut worst = Some(Kind::Game);
        for (s, v) in &state.props {
            let own = states.meant.own.contains(s);
            match states.properties_of(&pair.java, &state.block, s, v) {
                Some((_, kind)) => worst = worst.map(|w| w.max(kind)),
                None if own => {}
                None => {
                    worst = None;
                    let (total, blocks) = out.stopped.entry(s.clone()).or_default();
                    *total += count;
                    *blocks.entry(pair.java.clone()).or_default() += count;
                }
            }
        }
        match worst {
            Some(Kind::Game) => out.proven += count,
            Some(_) => out.likely += count,
            None => out.unknown += count,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn java_text(text: &str) -> BlockState {
        BlockState::from_java_text(text)
    }
    fn bedrock(text: &str) -> BlockState {
        BlockState::from_counted(text)
    }
    fn key(name: &str) -> Key {
        Key {
            name: name.to_string(),
            pool: "p".to_string(),
            target: "t".to_string(),
            size: [1, 2, 3],
            pos: [0, 0, 0],
        }
    }
    fn jp(name: &str, orientation: &str, state: &str) -> JavaPiece {
        JavaPiece {
            key: key(name),
            orientation: orientation.to_string(),
            final_state: java_text(state),
        }
    }
    fn bp(name: &str, jigsaw: &str, state: &str) -> BedrockPiece {
        BedrockPiece {
            key: key(name),
            jigsaw: bedrock(jigsaw),
            final_state: bedrock(state),
        }
    }
    /// One structure on each side.
    fn one(java: &[JavaPiece], bedrock: &[BedrockPiece]) -> GameProofs {
        proofs_from(&[java.to_vec()], &[bedrock.to_vec()])
    }
    fn stairs_proofs() -> GameProofs {
        let east = "minecraft:oak_stairs[facing=east]";
        let north = "minecraft:oak_stairs[facing=north]";
        let other = "minecraft:spruce_stairs[facing=east]";
        let other_north = "minecraft:spruce_stairs[facing=north]";
        one(
            &[
                jp("a", "up", east),
                jp("b", "up", north),
                jp("c", "up", other),
                jp("d", "up", other_north),
            ],
            &[
                bp(
                    "c",
                    "jigsaw|facing=1",
                    "minecraft:spruce_stairs|upside_down_bit=0,weirdo_direction=0",
                ),
                bp(
                    "d",
                    "jigsaw|facing=1",
                    "minecraft:spruce_stairs|upside_down_bit=0,weirdo_direction=3",
                ),
                bp(
                    "a",
                    "jigsaw|facing=1",
                    "minecraft:oak_stairs|upside_down_bit=0,weirdo_direction=0",
                ),
                bp(
                    "b",
                    "jigsaw|facing=1",
                    "minecraft:oak_stairs|upside_down_bit=0,weirdo_direction=3",
                ),
            ],
        )
    }

    #[test]
    fn the_same_piece_on_both_sides_is_a_proof() {
        let p = stairs_proofs();
        assert_eq!(p.pieces, 4);
        let found = &p.pairs[&java_text("minecraft:oak_stairs[facing=north]")];
        assert_eq!(found.0.block, "oak_stairs");
        assert_eq!(found.0.props["weirdo_direction"], "3");
        // the jigsaw's orientation is proven by the way
        let jig = &p.pairs[&java_text("jigsaw[orientation=up]")];
        assert_eq!(jig.0.props["facing"], "1");
    }

    #[test]
    fn a_piece_with_two_answers_proves_nothing_of_either() {
        let j = jp("a", "up", "minecraft:deepslate_tiles");
        let p = one(
            &[j.clone(), jp("b", "up", "minecraft:deepslate_tiles")],
            &[
                bp("a", "jigsaw|f=1", "minecraft:deepslate_tiles"),
                bp("b", "jigsaw|f=1", "minecraft:polished_deepslate"),
            ],
        );
        assert_eq!(p.disputed, 1);
        assert!(!p.pairs.contains_key(&j.final_state));
    }

    #[test]
    fn the_same_name_at_another_place_is_another_piece() {
        let mut j2 = jp("two", "south", "minecraft:b");
        j2.key.pos = [4, 0, 0];
        let mut b2 = bp("two", "jigsaw|f=3", "minecraft:bed_b");
        b2.key.pos = [4, 0, 0];
        let p = one(
            &[jp("two", "north", "minecraft:a"), j2],
            &[bp("two", "jigsaw|f=2", "minecraft:bed_a"), b2],
        );
        assert_eq!(p.pieces, 2);
        assert_eq!(p.pairs[&java_text("minecraft:a")].0.block, "bed_a");
        assert_eq!(p.pairs[&java_text("minecraft:b")].0.block, "bed_b");
        // a structure of another size is another structure
        let mut other = jp("x", "north", "minecraft:c");
        other.key.size = [9, 9, 9];
        let p = one(&[other], &[bp("x", "jigsaw|f=2", "minecraft:d")]);
        assert_eq!(p.pieces, 0);
        assert!(p.pairs.is_empty());
    }

    #[test]
    fn two_versions_of_a_place_prove_nothing() {
        let p = proofs_from(
            &[
                vec![jp("a", "north", "minecraft:x")],
                vec![jp("a", "north", "minecraft:y")],
            ],
            &[vec![bp("a", "jigsaw|f=2", "minecraft:z")]],
        );
        assert_eq!(p.pieces, 1);
        assert!(p.pairs.is_empty());
    }

    #[test]
    fn the_same_place_in_other_structures_is_not_the_same_piece() {
        // `a` is at the same place in both, and only the other jigsaws tell them apart
        let mut extra_j = jp("extra", "north", "minecraft:e");
        extra_j.key.pos = [1, 0, 0];
        let mut extra_b = bp("extra", "jigsaw|f=2", "minecraft:e");
        extra_b.key.pos = [1, 0, 0];
        let p = proofs_from(
            &[
                vec![jp("a", "north", "minecraft:tripwire")],
                vec![jp("a", "north", "minecraft:copper"), extra_j],
            ],
            &[
                vec![bp("a", "jigsaw|f=2", "minecraft:trip_wire")],
                vec![bp("a", "jigsaw|f=2", "minecraft:waxed_copper"), extra_b],
            ],
        );
        assert_eq!(p.disputed, 0);
        assert_eq!(
            p.pairs[&java_text("minecraft:tripwire")].0.block,
            "trip_wire"
        );
        assert_eq!(
            p.pairs[&java_text("minecraft:copper")].0.block,
            "waxed_copper"
        );
    }

    #[test]
    fn a_rule_needs_two_values_or_the_same_words() {
        let rules = learn_rules(&stairs_proofs());
        let weirdo = rules
            .iter()
            .find(|r| r.bedrock_state == "weirdo_direction" && r.java_prop == "facing")
            .expect("facing");
        assert_eq!(weirdo.values["east"], "0");
        assert_eq!(weirdo.values["north"], "3");
        // upside_down_bit was 0 both times: two facings, one value, and no rule
        assert!(!rules.iter().any(|r| r.bedrock_state == "upside_down_bit"));

        let lone = one(
            &[jp("a", "up", "minecraft:b[lit=true,side=x]")],
            &[bp("a", "jigsaw|f=1", "minecraft:b|lit=1,other=7")],
        );
        let rules = learn_rules(&lone);
        assert!(rules
            .iter()
            .any(|r| r.java_prop == "lit" && r.bedrock_state == "lit" && r.values["true"] == "1"));
        assert_eq!(rules.len(), 1, "one lone value says nothing of the others");
    }

    /// A block, and its properties with their values.
    type TestBlock<'a> = (&'a str, &'a [(&'a str, &'a [&'a str])]);

    fn table(rules_from: GameProofs, java: &[TestBlock]) -> StateTable {
        let props: JavaProps = java
            .iter()
            .map(|(id, props)| {
                let props = props
                    .iter()
                    .map(|(p, values)| {
                        (
                            p.to_string(),
                            values.iter().map(|v| v.to_string()).collect(),
                        )
                    })
                    .collect();
                (id.to_string(), props)
            })
            .collect();
        StateTable::new(rules_from, props)
    }

    #[test]
    fn translation_says_what_it_rests_on_and_never_guesses_a_number() {
        let t = table(
            stairs_proofs(),
            &[
                ("oak_stairs", &[("facing", &["east", "north", "west"])]),
                ("spruce_stairs", &[("facing", &["east", "north"])]),
                (
                    "door",
                    &[
                        ("open", &["true", "false"]),
                        ("facing", &["north", "south"]),
                        ("age", &["0", "1"]),
                    ],
                ),
                ("twin", &[("a_b", &["x"]), ("b_a", &["x"])]),
            ],
        );
        assert_eq!(
            t.translate("oak_stairs", "weirdo_direction", "3"),
            Some(("facing".to_string(), "north".to_string(), Kind::Game))
        );
        // a value the game never showed
        assert_eq!(t.translate("oak_stairs", "weirdo_direction", "1"), None);
        // the same words, and a value that translates plainly
        assert_eq!(
            t.translate("door", "open_bit", "1"),
            Some(("open".to_string(), "true".to_string(), Kind::Words))
        );
        assert_eq!(
            t.translate("door", "age", "1"),
            Some(("age".to_string(), "1".to_string(), Kind::Words))
        );
        // the same words, and what this number means is not known
        assert_eq!(t.translate("door", "facing_direction", "2"), None);
        // nor a block that does not have it
        assert_eq!(t.translate("oak_stairs", "open_bit", "1"), None);
        // two properties match: it cannot be told which
        assert_eq!(t.translate("twin", "a_b_c", "x"), None);
    }

    #[test]
    fn what_neighbours_decide_is_no_exact_translation() {
        let p = one(
            &[jp("a", "up", "minecraft:fence[east=false,west=true]")],
            &[bp(
                "a",
                "jigsaw|f=1",
                "minecraft:fence|connection_east=0,connection_west=0",
            )],
        );
        let t = table(
            p,
            &[(
                "fence",
                &[("east", &["true", "false"]), ("west", &["true", "false"])],
            )],
        );
        assert!(t.exact.is_empty());
    }

    #[test]
    fn chance_is_no_rule() {
        // two values, no words in common, one block: stairs that happened to be this way
        let p = one(
            &[
                jp("a", "up", "minecraft:x_stairs[shape=straight]"),
                jp("b", "up", "minecraft:x_stairs[shape=inner_left]"),
            ],
            &[
                bp("a", "jigsaw|f=1", "minecraft:x_stairs|upside_down_bit=1"),
                bp("b", "jigsaw|f=1", "minecraft:x_stairs|upside_down_bit=0"),
            ],
        );
        assert!(learn_rules(&p).is_empty());
        // and the same value on several blocks is one value, whatever the blocks
        let p = one(
            &[
                jp("a", "up", "minecraft:wall_a[west=none]"),
                jp("b", "up", "minecraft:wall_b[west=none]"),
            ],
            &[
                bp("a", "jigsaw|f=1", "minecraft:wall_a|east_type=none"),
                bp("b", "jigsaw|f=1", "minecraft:wall_b|east_type=none"),
            ],
        );
        assert!(learn_rules(&p).is_empty());
        // two plain values over two blocks are a rule: each slab showed one
        let p = one(
            &[
                jp("a", "up", "minecraft:slab_a[type=bottom]"),
                jp("b", "up", "minecraft:slab_b[type=top]"),
            ],
            &[
                bp("a", "jigsaw|f=1", "minecraft:slab_a|vertical_half=bottom"),
                bp("b", "jigsaw|f=1", "minecraft:slab_b|vertical_half=top"),
            ],
        );
        let rules = learn_rules(&p);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].values["top"], "top");
        // a lone value that does not read plainly says nothing of what the name means
        let p = one(
            &[jp("a", "up", "minecraft:leaves[persistent=true]")],
            &[bp("a", "jigsaw|f=1", "minecraft:leaves|persistent_bit=0")],
        );
        assert!(learn_rules(&p).is_empty());
    }

    #[test]
    fn what_was_seen_on_other_blocks_is_only_inferred() {
        let t = table(
            stairs_proofs(),
            &[
                ("oak_stairs", &[("facing", &["east", "north"])]),
                ("spruce_stairs", &[("facing", &["east", "north"])]),
                ("birch_stairs", &[("facing", &["east", "north"])]),
                ("door", &[("open", &["true"])]),
            ],
        );
        assert_eq!(
            t.translate("birch_stairs", "weirdo_direction", "3"),
            Some(("facing".to_string(), "north".to_string(), Kind::Inferred))
        );
        assert_eq!(t.translate("door", "weirdo_direction", "3"), None);
    }

    #[test]
    fn a_block_that_disagrees_has_a_rule_of_its_own() {
        let p = one(
            &[
                jp("a", "up", "minecraft:lever[facing=east]"),
                jp("b", "up", "minecraft:lever[facing=north]"),
                jp("c", "up", "minecraft:barrel[facing=east]"),
                jp("d", "up", "minecraft:barrel[facing=north]"),
            ],
            &[
                bp("a", "jigsaw|f=1", "minecraft:lever|facing_direction=1"),
                bp("b", "jigsaw|f=1", "minecraft:lever|facing_direction=2"),
                bp("c", "jigsaw|f=1", "minecraft:barrel|facing_direction=7"),
                bp("d", "jigsaw|f=1", "minecraft:barrel|facing_direction=8"),
            ],
        );
        let t = table(
            p,
            &[
                ("lever", &[("facing", &["east", "north"])]),
                ("barrel", &[("facing", &["east", "north"])]),
                ("third", &[("facing", &["east", "north"])]),
            ],
        );
        assert_eq!(t.rules.len(), 2);
        assert_eq!(
            t.translate("lever", "facing_direction", "2").unwrap().1,
            "north"
        );
        assert_eq!(
            t.translate("barrel", "facing_direction", "8").unwrap().2,
            Kind::Game
        );
        // on a third block, the two rules do not say the same value and one fits nothing
        assert_eq!(t.translate("third", "facing_direction", "5"), None);
    }

    #[test]
    fn coverage_counts_each_block_by_its_weakest_state() {
        let proofs = stairs_proofs();
        let t = table(
            proofs,
            &[
                ("oak_stairs", &[("facing", &["east", "north"])]),
                ("spruce_stairs", &[("facing", &["east", "north"])]),
                ("door", &[("open", &["true", "false"])]),
                ("stone", &[]),
            ],
        );
        let side = |ids: &[&str]| {
            let mut s = crate::blocks::Side::default();
            s.ids.extend(ids.iter().map(|i| i.to_string()));
            s
        };
        let ids = ["oak_stairs", "door", "stone"];
        let blocks = crate::blocks::build(&side(&ids), &side(&ids));
        let counted: BTreeMap<String, u64> = [
            ("minecraft:air|".to_string(), 1000),
            ("minecraft:stone|".to_string(), 100),
            (
                "minecraft:oak_stairs|upside_down_bit=0,weirdo_direction=3".to_string(),
                10,
            ),
            ("minecraft:oak_stairs|weirdo_direction=3".to_string(), 20),
            ("minecraft:door|open_bit=1".to_string(), 7),
            ("minecraft:door|facing_direction=2".to_string(), 5),
            ("minecraft:nowhere|".to_string(), 3),
        ]
        .into();
        let c = coverage(&blocks, &t, &counted, &["minecraft:air"]);
        assert_eq!(c.proven, 130, "no states, exact, and by rule");
        assert_eq!(c.likely, 7);
        assert_eq!(c.unknown, 5);
        assert_eq!(c.no_block, 3);
        assert_eq!(c.stopped["facing_direction"].0, 5);
    }

    fn registry_file() -> Vec<u8> {
        fn string(out: &mut Vec<u8>, s: &str) {
            out.push(s.len() as u8);
            out.extend(s.as_bytes());
        }
        fn compound(name: &str, state: (&str, u8)) -> Vec<u8> {
            let mut c = vec![0x0a, 0, 8, 4];
            c.extend(b"name");
            string(&mut c, name);
            c.extend([10, 6]);
            c.extend(b"states");
            c.push(3);
            string(&mut c, state.0);
            c.push(state.1 * 2); // zigzag
            c.extend([0, 0]);
            c
        }
        let mut out = Vec::new();
        string(&mut out, "1.21.130");
        out.push(1); // one structure
        out.extend([0xab; 8]);
        for n in [12i32, 7, 8] {
            out.extend(n.to_le_bytes());
        }
        out.push(1); // one jigsaw
        for s in ["m:name", "m:pool", "m:target"] {
            string(&mut out, s);
        }
        for c in [
            compound("minecraft:jigsaw", ("rotation", 2)),
            compound("minecraft:oak_stairs", ("upside_down_bit", 1)),
        ] {
            out.push(c.len() as u8);
            out.extend(c);
        }
        string(&mut out, "rollable");
        for n in [6i32, 0, 4, 0, 0] {
            out.extend(n.to_le_bytes());
        }
        out
    }

    #[test]
    fn the_registry_as_the_game_writes_it() {
        let found = bedrock_pieces(&registry_file()).expect("it reads");
        assert_eq!(found.len(), 1);
        let found = &found[0];
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key.name, "m:name");
        assert_eq!(found[0].key.pool, "m:pool");
        assert_eq!(found[0].key.target, "m:target");
        assert_eq!(found[0].key.size, [12, 7, 8]);
        assert_eq!(found[0].key.pos, [6, 0, 4]);
        assert_eq!(found[0].jigsaw.props["rotation"], "2");
        assert_eq!(found[0].final_state.block, "oak_stairs");
        assert_eq!(found[0].final_state.props["upside_down_bit"], "1");
    }

    #[test]
    fn a_registry_that_does_not_end_where_it_should_is_not_used() {
        let good = registry_file();
        for cut in 0..good.len() {
            assert!(bedrock_pieces(&good[..cut]).is_none(), "cut at {cut}");
        }
        let mut longer = good;
        longer.push(0);
        assert!(bedrock_pieces(&longer).is_none());
        assert!(java_pieces(&[1, 2, 3]).is_none());
    }

    fn as_same_block(blocks: &BlockTable, bedrock: &str, java: &str) -> bool {
        blocks.for_bedrock(bedrock).is_some_and(|p| p.java == java)
    }

    /// On the real game: what was measured on it must hold.
    #[test]
    fn the_installed_game() {
        let Some(install) = kebitx_core::vanilla::install_dir() else {
            return;
        };
        let p = game_proofs(&install);
        if p.pieces == 0 {
            return; // an install with no structures in this form
        }
        assert_eq!(p.disputed, 0, "the game does not contradict itself");
        // the twelve orientations of the jigsaw, as the game converted them
        let f = |o: &str| p.pairs.get(&java_text(&format!("jigsaw[orientation={o}]")));
        for (o, facing, rotation) in [
            ("north_up", "2", "0"),
            ("south_up", "3", "0"),
            ("west_up", "4", "0"),
            ("east_up", "5", "0"),
            ("up_north", "1", "0"),
            ("down_east", "0", "3"),
        ] {
            let Some((b, _)) = f(o) else {
                panic!("{o} has no proof");
            };
            assert_eq!(b.props["facing_direction"], facing, "{o}");
            assert_eq!(b.props["rotation"], rotation, "{o}");
        }
        // what the game converted and the block table said without looking at it
        assert_eq!(
            p.pairs[&java_text("minecraft:waxed_copper_block")].0.block,
            "waxed_copper"
        );
        let Some(jar) = crate::JavaAssets::discover().and_then(|j| j.jar_in(None)) else {
            return;
        };
        let lang = crate::lang::BedrockLang::from_install(&install);
        let blocks = crate::blocks::build(
            &crate::blocks::java_side(&jar),
            &crate::blocks::bedrock_side(&install, &lang.en),
        );
        let table = StateTable::new(p, java_props(&jar));
        assert!(table.java["oak_leaves"].contains_key("persistent"));
        assert!(
            !table.proofs.pairs.keys().any(|j| j.block == "grass_path"),
            "Bedrock's words are no conversion"
        );
        for (j, (b, _)) in &table.proofs.pairs {
            let pair = blocks.for_java(&j.block);
            assert!(
                pair.is_some_and(
                    |p| p.bedrock == b.block || as_same_block(&blocks, &b.block, &j.block)
                ),
                "the table says {pair:?}, and the game made {} of {}",
                b.block,
                j.block
            );
        }
    }
}

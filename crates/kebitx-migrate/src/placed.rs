//! Block states, learned from what the game itself placed in a real world.
//!
//! A world holds the game's structures, generated from the same files it ships. Where one of
//! those files, in Java's format, lines up with the blocks saved in a world, every block
//! matched says one state in both editions' words: a conversion the game made, far more of
//! it than its registry has.
//!
//! A false match would teach false rules, so this is strict:
//!
//! - nearly every block of the structure has to be there (`MIN_MATCH`), compared through the
//!   block table, whatever its states;
//! - only a structure that does not look like itself when turned counts: it could line up
//!   the wrong way and swap every direction;
//! - a turned placement says its states turned too ([`turn_state`]), which is geometry and no
//!   guess, and what the turned ones teach is compared with what the others do
//!   ([`Placed::turned_disagree`]);
//! - an answer that only adds a state to another is the same answer: blocks saved by another
//!   version of the game may lack `minecraft:corner`, which stairs have now;
//! - a state with two answers counts only if one of them has nearly all the blocks
//!   (`MIN_SHARE`), and a state needs more than one block (`MIN_VOTES`): players build, and
//!   things grow.
//!
//! Reads the world, and never writes.

use crate::blocks::BlockTable;
use crate::states::{palette_name, palette_props, BlockState, GameProofs, JavaProps};
use kebitx_core::codec::inflate::gunzip;
use kebitx_core::nbt::{read_compound_big, Nbt};
use kebitx_core::vanilla::files::{map_files_in, PackKind};
use kebitx_world::bedrock::{for_each_part, Layer, World};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Of a structure's blocks, how many must be there: it is the game's, but ruins decay.
const MIN_MATCH: f64 = 0.90;
/// Of the blocks of a state, how many must agree on what it became.
const MIN_SHARE: f64 = 0.95;
/// Does what the game placed prove that water inside a Bedrock block is Java's
/// `waterlogged=true`, and none inside it `false`? Both, on more than one block each, and
/// nearly always: water flows, and players drain it.
pub fn water_proven(water: &BTreeMap<(String, bool), u64>) -> bool {
    let n = |value: &str, wet: bool| water.get(&(value.to_string(), wet)).copied().unwrap_or(0);
    let (wet_true, dry_true) = (n("true", true), n("true", false));
    let (dry_false, wet_false) = (n("false", false), n("false", true));
    let nearly = |good: u64, bad: u64| good >= 2 && good as f64 >= (good + bad) as f64 * MIN_SHARE;
    nearly(wet_true, dry_true) && nearly(dry_false, wet_false)
}

/// One block alone could be a player's: a door someone turned.
const MIN_VOTES: u32 = 2;
/// A structure with fewer blocks than this could line up with anything.
const MIN_CELLS: usize = 24;
/// A structure this like itself when turned could be placed turned and still line up.
const MAX_SELF_MATCH: f64 = 0.60;
/// An anchor block this common says nothing and takes too long.
const MAX_ANCHORS: u64 = 200_000;
/// Chunk parts held in memory at once: about 8 KB each.
const MAX_PARTS: usize = 150_000;
const MAX_STRUCTURE_BYTES: usize = 64 << 20;

const SKIPPED: [&str; 6] = [
    "air",
    "cave_air",
    "void_air",
    "structure_void",
    "structure_block",
    "jigsaw",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub pos: [i32; 3],
    pub state: BlockState,
}

/// One structure file, in Java's words, without what is not placed as itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Structure {
    pub path: String,
    pub size: [i32; 3],
    pub cells: Vec<Cell>,
}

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

/// `None` if it cannot teach anything: not in Java's words, with several palettes, too small.
pub fn read_structure(path: &str, gz: &[u8], java: &JavaProps) -> Option<Structure> {
    let raw = gunzip(gz, MAX_STRUCTURE_BYTES).ok()?;
    let (root, _) = read_compound_big(&raw).ok()?;
    let size = three_ints(root.get("size"))?;
    let (Some(Nbt::List(palette)), Some(Nbt::List(blocks))) =
        (root.get("palette"), root.get("blocks"))
    else {
        return None;
    };
    let mut states = Vec::with_capacity(palette.len());
    for entry in palette {
        let name = palette_name(entry)?;
        let props: BTreeMap<String, String> = match palette_props(entry) {
            Some(Nbt::Compound(saved)) => saved
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_text()?)))
                .collect(),
            _ => BTreeMap::new(),
        };
        let state = BlockState {
            block: name.strip_prefix("minecraft:").unwrap_or(name).to_string(),
            props,
        };
        // Bedrock's words are no conversion: a jigsaw with no orientation, or a block
        // Java does not have
        if state.block == "jigsaw" && !state.props.contains_key("orientation") {
            return None;
        }
        if !java.contains_key(&state.block) && !SKIPPED.contains(&state.block.as_str()) {
            return None;
        }
        states.push(state);
    }
    let mut cells = Vec::new();
    for block in blocks {
        let state = block
            .get("state")
            .and_then(Nbt::as_i64)
            .and_then(|i| states.get(usize::try_from(i).ok()?))?;
        if !SKIPPED.contains(&state.block.as_str()) {
            cells.push(Cell {
                pos: three_ints(block.get("pos"))?,
                state: state.clone(),
            });
        }
    }
    (cells.len() >= MIN_CELLS).then(|| Structure {
        path: path.to_string(),
        size,
        cells,
    })
}

/// A place turned by `quarter` quarter turns around the structure's corner.
fn turned([x, y, z]: [i32; 3], size: [i32; 3], quarter: u8) -> [i32; 3] {
    match quarter {
        1 => [size[2] - 1 - z, y, x],
        2 => [size[0] - 1 - x, y, size[2] - 1 - z],
        3 => [z, y, size[0] - 1 - x],
        _ => [x, y, z],
    }
}

/// Does it look like itself when turned? Then a placement says nothing of its direction.
pub fn looks_the_same_turned(s: &Structure) -> bool {
    let at: HashMap<[i32; 3], &str> = s
        .cells
        .iter()
        .map(|c| (c.pos, c.state.block.as_str()))
        .collect();
    (1..=3).any(|quarter| {
        let same = s
            .cells
            .iter()
            .filter(|c| at.get(&turned(c.pos, s.size, quarter)) == Some(&c.state.block.as_str()))
            .count();
        same as f64 >= s.cells.len() as f64 * MAX_SELF_MATCH
    })
}

const COMPASS: [&str; 4] = ["north", "east", "south", "west"];

fn turn_word(word: &str, quarter: u8) -> Option<&'static str> {
    let at = COMPASS.iter().position(|c| *c == word)?;
    Some(COMPASS[(at + usize::from(quarter)) % 4])
}

/// A rail's `shape`: `north_south`, `ascending_east`, `south_west`; stairs' stay as they are.
fn turn_shape(shape: &str, quarter: u8) -> String {
    if let Some(side) = shape.strip_prefix("ascending_") {
        return match turn_word(side, quarter) {
            Some(turned) => format!("ascending_{turned}"),
            None => shape.to_string(),
        };
    }
    let Some((a, b)) = shape.split_once('_') else {
        return shape.to_string();
    };
    let (Some(a), Some(b)) = (turn_word(a, quarter), turn_word(b, quarter)) else {
        return shape.to_string(); // inner_left, outer_right
    };
    // the game writes them one way only
    match (a, b) {
        ("north" | "south", "north" | "south") => "north_south".to_string(),
        ("east" | "west", "east" | "west") => "east_west".to_string(),
        ("north" | "south", _) => format!("{a}_{b}"),
        _ => format!("{b}_{a}"),
    }
}

/// The state of a block placed `quarter` quarter turns clockwise. `None` if it has what is not
/// known to turn: then it teaches nothing, rather than something wrong.
pub fn turn_state(state: &BlockState, quarter: u8) -> Option<BlockState> {
    let mut props = BTreeMap::new();
    for (key, value) in &state.props {
        let (key, value) = match key.as_str() {
            "orientation" => return None,
            "facing" => match turn_word(value, quarter) {
                Some(turned) => (key.clone(), turned.to_string()),
                None => (key.clone(), value.clone()), // up and down
            },
            "axis" if quarter % 2 == 1 => match value.as_str() {
                "x" => (key.clone(), "z".to_string()),
                "z" => (key.clone(), "x".to_string()),
                _ => (key.clone(), value.clone()),
            },
            "rotation" => {
                let n: u32 = value.parse().ok()?;
                (key.clone(), ((n + 4 * u32::from(quarter)) % 16).to_string())
            }
            "shape" => (key.clone(), turn_shape(value, quarter)),
            // what it does on each side moves to the side it now looks at
            _ => match turn_word(key, quarter) {
                Some(side) => (side.to_string(), value.clone()),
                None => (key.clone(), value.clone()),
            },
        };
        props.insert(key, value);
    }
    Some(BlockState {
        block: state.block.clone(),
        props,
    })
}

/// How many of the cells are there, from `origin`, turned; `None` as soon as it cannot be enough.
fn matched(
    s: &Structure,
    origin: [i32; 3],
    quarter: u8,
    is_there: &dyn Fn([i32; 3], &str) -> bool,
) -> Option<usize> {
    let allowed = s.cells.len() - (s.cells.len() as f64 * MIN_MATCH).ceil() as usize;
    let mut wrong = 0;
    for c in &s.cells {
        let p = turned(c.pos, s.size, quarter);
        let at = [origin[0] + p[0], origin[1] + p[1], origin[2] + p[2]];
        if !is_there(at, &c.state.block) {
            wrong += 1;
            if wrong > allowed {
                return None;
            }
        }
    }
    Some(s.cells.len() - wrong)
}

/// Does `more` say all that `less` says, of the same block?
fn adds_to(more: &BlockState, less: &BlockState) -> bool {
    more.block == less.block && less.props.iter().all(|(k, v)| more.props.get(k) == Some(v))
}

/// The fuller of two answers that are one; `None` if they are two.
pub(crate) fn join_answers(a: &BlockState, b: &BlockState) -> Option<BlockState> {
    if adds_to(a, b) {
        Some(a.clone())
    } else if adds_to(b, a) {
        Some(b.clone())
    } else {
        None
    }
}

/// An answer that another one only adds states to is that one.
fn join_forms(answers: BTreeMap<BlockState, u32>) -> BTreeMap<BlockState, u32> {
    let mut out: BTreeMap<BlockState, u32> = BTreeMap::new();
    let fullest: Vec<&BlockState> = answers
        .keys()
        .filter(|a| !answers.keys().any(|b| b != *a && adds_to(b, a)))
        .collect();
    for (answer, n) in &answers {
        let mut homes = fullest.iter().filter(|f| adds_to(f, answer));
        // adding to two different answers says nothing of which one it is: it stays apart
        let home = match (homes.next(), homes.next()) {
            (Some(one), None) => *one,
            _ => answer,
        };
        *out.entry(home.clone()).or_default() += n;
    }
    out
}

/// Votes -> the states that have one clear answer, and how many have not.
pub fn decide(votes: Votes) -> (BTreeMap<BlockState, (BlockState, u32)>, usize) {
    let mut pairs = BTreeMap::new();
    let mut disputed = 0;
    for (java, answers) in votes {
        let answers = join_forms(answers);
        let total: u64 = answers.values().map(|n| u64::from(*n)).sum();
        let best = answers
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)));
        match best {
            Some((bedrock, n)) if n >= MIN_VOTES && f64::from(n) >= total as f64 * MIN_SHARE => {
                pairs.insert(java, (bedrock, n));
            }
            _ => disputed += 1,
        }
    }
    (pairs, disputed)
}

/// What a world's placed structures taught.
#[derive(Debug, Default, Clone)]
pub struct Placed {
    /// Structure files that could teach something.
    pub structures: usize,
    /// How many of them were found, in how many places.
    pub found: usize,
    pub placements: usize,
    pub cells: u64,
    pub pairs: BTreeMap<BlockState, (BlockState, u32)>,
    pub disputed: usize,
    /// Of the turned placements.
    pub turned_placements: usize,
    /// States both the turned placements and the others answered.
    pub turned_compared: usize,
    /// Of those, the ones with two different answers: if turning were wrong, it would be most.
    pub turned_disagree: Vec<(BlockState, BlockState, BlockState)>,
    /// Java's `waterlogged`, whether Bedrock has water inside that block, and how many.
    pub water: BTreeMap<(String, bool), u64>,
}

type Votes = BTreeMap<BlockState, BTreeMap<BlockState, u32>>;

/// What two lists answer differently, and how many they both answer.
fn compare(a: &Votes, b: &Votes) -> (usize, Vec<(BlockState, BlockState, BlockState)>) {
    let (a, _) = decide(a.clone());
    let (b, _) = decide(b.clone());
    let mut compared = 0;
    let mut differ = Vec::new();
    for (java, (answer, _)) in &a {
        if let Some((other, _)) = b.get(java) {
            compared += 1;
            if !adds_to(answer, other) && !adds_to(other, answer) {
                differ.push((java.clone(), answer.clone(), other.clone()));
            }
        }
    }
    (compared, differ)
}

impl Placed {
    /// Into the game's own proofs; two different answers cancel each other.
    pub fn add_to(&self, proofs: &mut GameProofs) {
        for (java, (bedrock, n)) in &self.pairs {
            match proofs.pairs.get_mut(java) {
                Some((known, count)) => match join_answers(known, bedrock) {
                    Some(fuller) => {
                        *known = fuller;
                        *count += n;
                    }
                    None => {
                        proofs.pairs.remove(java);
                        proofs.disputed += 1;
                    }
                },
                None => {
                    proofs.pairs.insert(java.clone(), (bedrock.clone(), *n));
                }
            }
        }
        proofs.disputed += self.disputed;
    }
}

/// A dimension, and a place in it.
type Place = (i32, [i32; 3]);

/// One chunk part, kept: its palette as numbers, and an index for each of its blocks.
struct Part {
    palette: Vec<u32>,
    indices: Vec<u16>,
    /// What is inside the blocks, the same way.
    inside: Option<(Vec<u32>, Vec<u16>)>,
}

/// What was read of the world: only the parts asked for.
#[derive(Default)]
struct Grid {
    parts: HashMap<(i32, i32, i32, i32), Part>,
    numbers: HashMap<String, u32>,
    /// By number: the state as counted, and Java's block for it.
    states: Vec<(BlockState, Option<String>)>,
}

fn part_of(pos: [i32; 3]) -> (i32, i32, i32) {
    (pos[0] >> 4, pos[1] >> 4, pos[2] >> 4)
}

impl Grid {
    fn at(&self, dim: i32, pos: [i32; 3]) -> Option<&(BlockState, Option<String>)> {
        let (x, y, z) = part_of(pos);
        let part = self.parts.get(&(dim, x, y, z))?;
        let index = ((pos[0] & 15) * 256 + (pos[2] & 15) * 16 + (pos[1] & 15)) as usize;
        let palette = usize::from(*part.indices.get(index)?);
        self.states.get(*part.palette.get(palette)? as usize)
    }
    /// Has the block here water inside it?
    fn water_at(&self, dim: i32, pos: [i32; 3]) -> bool {
        let (x, y, z) = part_of(pos);
        let Some((palette, indices)) = self
            .parts
            .get(&(dim, x, y, z))
            .and_then(|p| p.inside.as_ref())
        else {
            return false;
        };
        let index = ((pos[0] & 15) * 256 + (pos[2] & 15) * 16 + (pos[1] & 15)) as usize;
        indices
            .get(index)
            .and_then(|i| palette.get(usize::from(*i)))
            .and_then(|n| self.states.get(*n as usize))
            .is_some_and(|(state, _)| state.block == "water")
    }
    fn number(&mut self, text: String, table: &BlockTable) -> u32 {
        if let Some(n) = self.numbers.get(&text) {
            return *n;
        }
        let block = text.split('|').next().unwrap_or(&text);
        let java = table.for_bedrock(block).map(|p| p.java.clone());
        let n = self.states.len() as u32;
        self.states.push((BlockState::from_counted(&text), java));
        self.numbers.insert(text, n);
        n
    }
}

fn structures_of(install: &Path, java: &JavaProps) -> Vec<Structure> {
    let mut list: Vec<Structure> = map_files_in(
        install,
        PackKind::Behavior,
        |p| p.ends_with(".nbt"),
        |path, bytes| read_structure(path, bytes, java),
    )
    .into_values()
    .filter(|s| !looks_the_same_turned(s))
    .collect();
    list.sort_by(|a, b| a.path.cmp(&b.path));
    list
}

/// Looks for the game's structures in a Bedrock world that has been inspected already.
pub fn learn(
    install: &Path,
    world_dir: &Path,
    world: &World,
    table: &BlockTable,
    java: &JavaProps,
) -> Result<Placed, String> {
    let structures = structures_of(install, java);
    let mut out = Placed {
        structures: structures.len(),
        ..Default::default()
    };

    // each Java block, with the world's identifiers for it and how many there are
    let mut in_world: HashMap<&str, (u64, Vec<&str>)> = HashMap::new();
    for (id, count) in &world.blocks {
        if let Some(pair) = table.for_bedrock(id) {
            let entry = in_world.entry(pair.java.as_str()).or_default();
            entry.0 += count;
            entry.1.push(id);
        }
    }
    // each structure's rarest block is where to look for it from
    let mut anchors: Vec<(usize, usize)> = Vec::new();
    let mut anchor_ids: HashSet<&str> = HashSet::new();
    for (i, s) in structures.iter().enumerate() {
        let rarest = s
            .cells
            .iter()
            .enumerate()
            .filter_map(|(c, cell)| {
                let (count, _) = in_world.get(cell.state.block.as_str())?;
                Some((*count, cell.state.block.as_str(), c))
            })
            .min();
        if let Some((count, block, cell)) = rarest {
            if count <= MAX_ANCHORS {
                anchors.push((i, cell));
                anchor_ids.extend(in_world[block].1.iter().copied());
            }
        }
    }

    // first pass: where those blocks are
    let mut places: HashMap<String, Vec<Place>> = HashMap::new();
    for_each_part(
        world_dir,
        &mut |_, _| true,
        &mut |dim, x, y, z, layer: &Layer| {
            let wanted: Vec<(usize, &str)> = (0..layer.palette_len())
                .filter_map(|p| layer.name(p).map(|n| (p, n)))
                .filter(|(_, n)| anchor_ids.contains(n))
                .collect();
            if wanted.is_empty() {
                return;
            }
            let Some(indices) = layer.indices() else {
                return;
            };
            for (i, index) in indices.iter().enumerate() {
                if let Some((_, name)) = wanted.iter().find(|(p, _)| *p == usize::from(*index)) {
                    let i = i as i32;
                    let pos = [
                        x * 16 + (i >> 8),
                        i32::from(y) * 16 + (i & 15),
                        z * 16 + ((i >> 4) & 15),
                    ];
                    places
                        .entry((*name).to_string())
                        .or_default()
                        .push((dim, pos));
                }
            }
        },
    )?;

    // where each structure could be, each way it could be turned, the fewest places first
    let mut tries: Vec<(usize, u8, Vec<Place>)> = Vec::new();
    for (i, cell) in &anchors {
        let s = &structures[*i];
        let anchor = &s.cells[*cell];
        for quarter in 0..4u8 {
            let p = turned(anchor.pos, s.size, quarter);
            let mut origins: Vec<Place> = in_world[anchor.state.block.as_str()]
                .1
                .iter()
                .filter_map(|id| places.get(*id))
                .flatten()
                .map(|(dim, at)| (*dim, [at[0] - p[0], at[1] - p[1], at[2] - p[2]]))
                .collect();
            origins.sort_unstable();
            origins.dedup();
            tries.push((*i, quarter, origins));
        }
    }
    tries.sort_by_key(|(i, quarter, origins)| (origins.len(), *i, *quarter));

    // second pass: the parts those could touch, as many as fit
    let mut wanted: HashSet<(i32, i32, i32, i32)> = HashSet::new();
    for (i, quarter, origins) in &mut tries {
        let s = &structures[*i];
        let size = if *quarter % 2 == 1 {
            [s.size[2], s.size[1], s.size[0]]
        } else {
            s.size
        };
        let mut added: HashSet<(i32, i32, i32, i32)> = HashSet::new();
        for (dim, o) in origins.iter() {
            let (x0, y0, z0) = part_of(*o);
            let (x1, y1, z1) =
                part_of([o[0] + size[0] - 1, o[1] + size[1] - 1, o[2] + size[2] - 1]);
            for x in x0..=x1 {
                for y in y0..=y1 {
                    for z in z0..=z1 {
                        added.insert((*dim, x, y, z));
                    }
                }
            }
        }
        if wanted.len() + added.len() > MAX_PARTS {
            origins.clear();
        } else {
            wanted.extend(added);
        }
    }
    let mut grid = Grid::default();
    for_each_part(
        world_dir,
        &mut |_, _| true,
        &mut |dim, x, y, z, layer: &Layer| {
            if !wanted.contains(&(dim, x, i32::from(y), z)) {
                return;
            }
            let Some(indices) = layer.indices() else {
                return;
            };
            let palette = (0..layer.palette_len())
                .filter_map(|p| layer.state_text(p))
                .map(|text| grid.number(text.to_string(), table))
                .collect();
            let inside = layer.inside().and_then(|inner| {
                let indices = inner.indices().filter(|i| !i.is_empty())?;
                let palette = (0..inner.palette_len())
                    .filter_map(|p| inner.state_text(p))
                    .map(|text| grid.number(text.to_string(), table))
                    .collect();
                Some((palette, indices))
            });
            grid.parts.insert(
                (dim, x, i32::from(y), z),
                Part {
                    palette,
                    indices,
                    inside,
                },
            );
        },
    )?;

    // lining them up
    let mut straight: Votes = BTreeMap::new();
    let mut turned_votes: Votes = BTreeMap::new();
    let mut seen_cells: HashSet<Place> = HashSet::new();
    let mut found: BTreeSet<usize> = BTreeSet::new();
    for (i, quarter, origins) in &tries {
        let s = &structures[*i];
        for (dim, origin) in origins {
            let is_there = |pos: [i32; 3], block: &str| {
                grid.at(*dim, pos)
                    .is_some_and(|(_, java)| java.as_deref() == Some(block))
            };
            if matched(s, *origin, *quarter, &is_there).is_none() {
                continue;
            }
            out.placements += 1;
            if *quarter != 0 {
                out.turned_placements += 1;
            }
            found.insert(*i);
            for c in &s.cells {
                let p = turned(c.pos, s.size, *quarter);
                let at = [origin[0] + p[0], origin[1] + p[1], origin[2] + p[2]];
                let Some((bedrock, java_block)) = grid.at(*dim, at) else {
                    continue;
                };
                if java_block.as_deref() != Some(c.state.block.as_str()) {
                    continue;
                }
                let Some(java_state) = turn_state(&c.state, *quarter) else {
                    continue;
                };
                // two structures over the same block count it once
                if seen_cells.insert((*dim, at)) {
                    out.cells += 1;
                    if let Some(value) = c.state.props.get("waterlogged") {
                        let wet = grid.water_at(*dim, at);
                        *out.water.entry((value.clone(), wet)).or_default() += 1;
                    }
                    let votes = if *quarter == 0 {
                        &mut straight
                    } else {
                        &mut turned_votes
                    };
                    *votes
                        .entry(java_state)
                        .or_default()
                        .entry(bedrock.clone())
                        .or_default() += 1;
                }
            }
        }
    }
    let (compared, differ) = compare(&straight, &turned_votes);
    out.turned_compared = compared;
    out.turned_disagree = differ;
    let mut votes = straight;
    for (java, answers) in turned_votes {
        let all = votes.entry(java).or_default();
        for (bedrock, n) in answers {
            *all.entry(bedrock).or_default() += n;
        }
    }
    out.found = found.len();
    let (pairs, disputed) = decide(votes);
    out.pairs = pairs;
    out.disputed = disputed;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(pos: [i32; 3], block: &str) -> Cell {
        Cell {
            pos,
            state: BlockState {
                block: block.to_string(),
                props: BTreeMap::new(),
            },
        }
    }
    fn structure(cells: Vec<Cell>) -> Structure {
        Structure {
            path: "s".to_string(),
            size: [4, 1, 4],
            cells,
        }
    }

    #[test]
    fn a_structure_that_looks_the_same_turned_says_nothing_of_direction() {
        // the four corners: the same whichever way
        let square = structure(vec![
            cell([0, 0, 0], "a"),
            cell([3, 0, 0], "a"),
            cell([0, 0, 3], "a"),
            cell([3, 0, 3], "a"),
        ]);
        assert!(looks_the_same_turned(&square));
        // an L has only one way to be
        let l = structure(vec![
            cell([0, 0, 0], "a"),
            cell([1, 0, 0], "a"),
            cell([2, 0, 0], "a"),
            cell([0, 0, 1], "b"),
        ]);
        assert!(!looks_the_same_turned(&l));
    }

    #[test]
    fn turning_keeps_a_place_inside_the_structure() {
        let size = [4, 2, 6];
        assert_eq!(turned([0, 1, 0], size, 0), [0, 1, 0]);
        assert_eq!(turned([0, 1, 0], size, 2), [3, 1, 5]);
        assert_eq!(turned([0, 1, 0], size, 1), [5, 1, 0]);
        assert_eq!(turned([0, 1, 0], size, 3), [0, 1, 3]);
    }

    fn java(text: &str) -> BlockState {
        BlockState::from_java_text(text)
    }

    #[test]
    fn a_state_turns_with_its_block() {
        for (before, quarter, after) in [
            ("a[facing=north]", 1, "a[facing=east]"),
            ("a[facing=north]", 2, "a[facing=south]"),
            ("a[facing=north]", 3, "a[facing=west]"),
            ("a[facing=up]", 1, "a[facing=up]"),
            ("a[axis=x]", 1, "a[axis=z]"),
            ("a[axis=y]", 1, "a[axis=y]"),
            ("a[axis=x]", 2, "a[axis=x]"),
            ("a[rotation=14]", 1, "a[rotation=2]"),
            // each side moves to the one it now looks at
            ("a[north=true,east=false]", 1, "a[east=true,south=false]"),
            // stairs keep their shape, rails turn it
            ("a[shape=inner_left]", 1, "a[shape=inner_left]"),
            ("a[shape=north_south]", 1, "a[shape=east_west]"),
            ("a[shape=ascending_east]", 1, "a[shape=ascending_south]"),
            ("a[shape=north_east]", 1, "a[shape=south_east]"),
            ("a[shape=south_east]", 1, "a[shape=south_west]"),
            ("a[shape=south_west]", 1, "a[shape=north_west]"),
            ("a[shape=north_west]", 1, "a[shape=north_east]"),
            // what does not turn stays
            (
                "a[half=top,hinge=left,lit=true]",
                3,
                "a[half=top,hinge=left,lit=true]",
            ),
        ] {
            assert_eq!(
                turn_state(&java(before), quarter),
                Some(java(after)),
                "{before}"
            );
        }
        // what is not known to turn teaches nothing
        assert_eq!(turn_state(&java("a[orientation=north_up]"), 1), None);
        // four quarters are the same as none
        let start = java("a[facing=west,north=true,rotation=3,shape=ascending_north,axis=z]");
        let mut state = start.clone();
        for _ in 0..4 {
            state = turn_state(&state, 1).unwrap();
        }
        assert_eq!(state, start);
    }

    #[test]
    fn a_place_and_a_direction_turn_the_same_way() {
        // a block one step north of the middle, turned once, is one step east of it, and that
        // is where something facing north now faces
        let size = [3, 1, 3];
        assert_eq!(turned([1, 0, 0], size, 1), [2, 0, 1]);
        assert_eq!(turn_word("north", 1), Some("east"));
    }

    #[test]
    fn what_turned_placements_teach_is_compared() {
        let votes = |pairs: &[(&str, &str, u32)]| -> Votes {
            let mut all = Votes::new();
            for (j, b, n) in pairs {
                all.entry(java(j))
                    .or_default()
                    .insert(BlockState::from_counted(b), *n);
            }
            all
        };
        let (compared, differ) = compare(
            &votes(&[
                ("s[facing=north]", "s|d=3", 9),
                ("t[a=1]", "t|b=2", 9),
                ("only", "only|", 9),
            ]),
            &votes(&[("s[facing=north]", "s|d=3", 5), ("t[a=1]", "t|b=1", 5)]),
        );
        assert_eq!(compared, 2);
        assert_eq!(differ.len(), 1);
        assert_eq!(differ[0].0, java("t[a=1]"));
        assert_eq!(differ[0].2.props["b"], "1");
    }

    #[test]
    fn an_answer_that_only_adds_a_state_is_the_same_answer() {
        let b = BlockState::from_counted;
        let answers: BTreeMap<BlockState, BTreeMap<BlockState, u32>> = [(
            java("s[facing=north]"),
            [(b("s|d=3"), 40), (b("s|corner=none,d=3"), 60)].into(),
        )]
        .into();
        let (pairs, disputed) = decide(answers);
        assert_eq!(disputed, 0);
        assert_eq!(
            pairs[&java("s[facing=north]")],
            (b("s|corner=none,d=3"), 100)
        );
        // another value is another answer
        let answers: BTreeMap<BlockState, BTreeMap<BlockState, u32>> = [(
            java("s[facing=north]"),
            [(b("s|d=3"), 50), (b("s|d=2"), 50)].into(),
        )]
        .into();
        assert_eq!(decide(answers).1, 1);
        // and what could be either of two stays apart
        let joined = join_forms([(b("s|"), 5), (b("s|a=1"), 5), (b("s|b=1"), 5)].into());
        assert_eq!(joined.len(), 3);
    }

    /// Set `KEBITX_TEST_WORLD` to a Bedrock world with structures in it.
    #[test]
    fn a_real_world_when_there_is_one() {
        let Some(path) = std::env::var_os("KEBITX_TEST_WORLD") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let install = kebitx_core::vanilla::install_dir().expect("the game");
        let jar = crate::JavaAssets::discover()
            .and_then(|j| j.jar_in(None))
            .expect("Java");
        let lang = crate::lang::BedrockLang::from_install(&install);
        let table = crate::blocks::build(
            &crate::blocks::java_side(&jar),
            &crate::blocks::bedrock_side(&install, &lang.en),
        );
        let props = crate::states::java_props(&jar);
        let world = kebitx_world::inspect(&path, &mut |_, _| true)
            .unwrap()
            .unwrap();
        let found = learn(&install, &path, &world, &table, &props).unwrap();
        assert!(found.turned_placements > 0 && found.turned_compared > 0);
        // turned and not, the game says the same: if turning were wrong, it would not
        assert_eq!(found.turned_disagree, []);
        let mut proofs = crate::states::game_proofs(&install);
        found.add_to(&mut proofs);
        let rules = crate::states::learn_rules(&proofs);
        let stairs = rules
            .iter()
            .find(|r| r.java_prop == "facing" && r.bedrock_state == "weirdo_direction")
            .expect("stairs");
        for (facing, number) in [("east", "0"), ("west", "1"), ("south", "2"), ("north", "3")] {
            assert_eq!(stairs.values[facing], number);
        }
    }

    #[test]
    fn a_turned_structure_is_found_where_it_turned_to() {
        let cells: Vec<Cell> = (0..24).map(|x| cell([x, 0, 0], "a")).collect();
        let s = Structure {
            path: "s".to_string(),
            size: [24, 1, 1],
            cells,
        };
        // along z from (10, 64, 0), when turned once
        let is_there = |p: [i32; 3], _: &str| p[0] == 10 && p[1] == 64 && (0..24).contains(&p[2]);
        assert_eq!(matched(&s, [10, 64, 0], 1, &is_there), Some(24));
        assert_eq!(matched(&s, [10, 64, 0], 0, &is_there), None);
    }

    #[test]
    fn nearly_all_of_it_must_be_there() {
        let cells: Vec<Cell> = (0..20).map(|x| cell([x, 0, 0], "a")).collect();
        let s = Structure {
            path: "s".to_string(),
            size: [20, 1, 1],
            cells,
        };
        // 18 of 20 is 90 %, and 17 is not
        for (present, enough) in [(20, true), (18, true), (17, false), (0, false)] {
            let is_there = move |p: [i32; 3], _: &str| p[0] - 100 < present;
            let found = matched(&s, [100, 64, 7], 0, &is_there);
            assert_eq!(found.is_some(), enough, "{present}");
            if enough {
                assert_eq!(found, Some(present as usize));
            }
        }
    }

    #[test]
    fn water_is_proven_only_both_ways() {
        let of = |pairs: &[(&str, bool, u64)]| -> BTreeMap<(String, bool), u64> {
            pairs
                .iter()
                .map(|(v, w, n)| ((v.to_string(), *w), *n))
                .collect()
        };
        assert!(water_proven(&of(
            &[("true", true), ("false", false)].map(|(v, w)| (v, w, 50))
        )));
        // never seen with water: nothing says what water means
        assert!(!water_proven(&of(&[("false", false, 50)])));
        // too often the other way
        assert!(!water_proven(&of(&[
            ("true", true, 50),
            ("true", false, 20),
            ("false", false, 50)
        ])));
        assert!(!water_proven(&BTreeMap::new()));
    }

    #[test]
    fn a_state_needs_one_clear_answer() {
        let state = |b: &str| BlockState {
            block: b.to_string(),
            props: BTreeMap::new(),
        };
        let votes: BTreeMap<BlockState, BTreeMap<BlockState, u32>> = [
            (state("clear"), [(state("x"), 99), (state("y"), 1)].into()),
            (state("split"), [(state("x"), 60), (state("y"), 40)].into()),
            (state("lone"), [(state("x"), 1)].into()),
        ]
        .into();
        let (pairs, disputed) = decide(votes);
        assert_eq!(pairs[&state("clear")], (state("x"), 99));
        assert!(!pairs.contains_key(&state("split")));
        assert!(!pairs.contains_key(&state("lone")));
        assert_eq!(disputed, 2);
    }

    #[test]
    fn two_answers_for_one_state_cancel_each_other() {
        let state = |b: &str| BlockState {
            block: b.to_string(),
            props: BTreeMap::new(),
        };
        let mut proofs = GameProofs::default();
        proofs.pairs.insert(state("same"), (state("x"), 2));
        proofs.pairs.insert(state("other"), (state("x"), 2));
        let placed = Placed {
            pairs: [
                (state("same"), (state("x"), 5)),
                (state("other"), (state("y"), 5)),
                (state("new"), (state("z"), 5)),
            ]
            .into(),
            ..Default::default()
        };
        placed.add_to(&mut proofs);
        assert_eq!(proofs.pairs[&state("same")].1, 7);
        assert!(!proofs.pairs.contains_key(&state("other")));
        assert_eq!(proofs.pairs[&state("new")].0, state("z"));
        assert_eq!(proofs.disputed, 1);
    }

    #[test]
    fn a_file_in_bedrocks_words_teaches_nothing() {
        assert!(read_structure("x", &[1, 2, 3], &JavaProps::new()).is_none());
    }
}

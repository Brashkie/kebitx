//! Block states learned from worlds, kept, so that a table does not need a world at hand.
//!
//! `data/learned_states.txt` comes with kebitx. It is generated, never typed: `kebitx blocks
//! --states --world <folder> --save <file>`. It holds states and how many blocks showed each,
//! and of each world only a hash of its name and seed and the version that last opened it: no
//! place, no name.
//!
//! A Java world adds what its palettes say of Java's blocks: which properties each has, and
//! which values. That is the game's own data, and some of it no file the game ships says:
//! `waterlogged` on dripstone, for one. Only the block, the property and its values are kept.
//!
//! A Bedrock world adds what its blocks are saved with: each block's states, their type and
//! their values, and the state the world has most of each block in. Writing a Bedrock world
//! needs all of a block's states, and of the right type: those Java has nothing for take that
//! state's value, which the game itself wrote.
//!
//! `biome` lines say which of Java's biomes each of Bedrock's numbers is. No file of either game
//! says it, and it was proven by the games themselves. Since 1.18 both make the same biomes of the
//! same seed: Java's own function was asked what there is at 748 040 places of a Bedrock world, and
//! each number was one name (`seed`). The nether is not the same in both: there, each number was
//! the one whose own blocks are in it (`blocks`); and what was left with one number and one name
//! was paired (`rest`). The last two numbers are how many places, or blocks, agreed and how many
//! there were.
//!
//! Each world adds to it. One that answers something else is not believed over the others nor
//! the other way around: the state becomes disputed, and teaches nothing until that is settled.

use crate::kept::{self, Being, Holder, Kept};
use crate::meant::Meant;
use crate::placed::{join_answers, Placed};
use crate::states::{BlockState, GameProofs, JavaProps};
use std::collections::{BTreeMap, BTreeSet};

const HEADER: &str = "# kebitx learned block states 1";
const EMBEDDED: &str = include_str!("../data/learned_states.txt");

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Learned {
    /// Java state -> Bedrock state, and how many blocks showed it.
    pub pairs: BTreeMap<BlockState, (BlockState, u32)>,
    /// Java states worlds disagree on, and what each answered.
    pub disputed: BTreeMap<BlockState, BTreeSet<BlockState>>,
    /// The hash of each world that taught something -> the version that last opened it.
    pub worlds: BTreeMap<String, String>,
    /// Java's `waterlogged`, whether Bedrock had water inside, and how many blocks.
    pub water: BTreeMap<(String, bool), u64>,
    /// Java's block -> its properties and their values, as Java worlds saved them.
    pub props: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    /// Bedrock's block -> its states: the NBT type each is saved as, and the values seen.
    pub bedrock: BTreeMap<String, BTreeMap<String, (u8, BTreeSet<String>)>>,
    /// Bedrock's block -> the state worlds have most of it in.
    pub bedrock_default: BTreeMap<String, BlockState>,
    /// Java's block -> its default state, as the game's own report says: the one Java saves
    /// with no properties at all.
    pub java_default: BTreeMap<String, BlockState>,
    /// Bedrock's block -> how many Bedrock worlds saved with water inside it, and how many in all.
    pub bedrock_wet: BTreeMap<String, (u64, u64)>,
    /// Bedrock's block -> the block entity worlds have on it.
    pub holders: BTreeMap<String, Holder>,
    /// Bedrock's entity -> how worlds save it (`kept::being_key`).
    pub beings: BTreeMap<String, Being>,
    /// What Bedrock's numbers mean: see `crate::meant`.
    pub meant: Meant,
    /// Bedrock's number of a biome -> Java's name of it.
    pub biomes: BTreeMap<u32, Biome>,
    /// Bedrock's blocks whose item worlds save without the block inside it.
    pub bare_items: BTreeSet<String>,
}

/// A Bedrock block the game keeps water inside: wet in all but one in a thousand, of a thousand
/// at least. Fewer could be one structure under water.
pub const ALWAYS_WET_SHARE: f64 = 0.999;
pub const ALWAYS_WET_SEEN: u64 = 1000;

/// Which of Java's biomes a number is, and what proved it: see the top of this file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Biome {
    pub java: String,
    pub how: String,
    pub agreed: u64,
    pub seen: u64,
}

/// What one world added.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// It was in the table already: nothing changed, or its blocks would count twice.
    pub already: bool,
    pub new: usize,
    pub confirmed: usize,
    /// Java state, what the table said, and what this world says.
    pub contradicted: Vec<(BlockState, BlockState, BlockState)>,
}

/// A hash, so that a world is told apart without saying anything about it (FNV-1a).
pub fn fingerprint(name: &str, seed: Option<i64>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let seed = seed.map_or_else(String::new, |s| s.to_string());
    for byte in name.bytes().chain(*b"|").chain(seed.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Only what is written and read back the same. A world's bytes are untrusted, and a state
/// with a tab or a comma in it could say anything in this file.
fn is_plain(state: &BlockState) -> bool {
    let word = |w: &String| {
        !w.is_empty()
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_:.-".contains(c))
    };
    word(&state.block) && state.props.iter().all(|(k, v)| word(k) && word(v))
}

impl Learned {
    /// The table that comes with kebitx.
    pub fn embedded() -> Self {
        Self::parse(EMBEDDED).expect("the table that comes with kebitx is checked by its tests")
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().map(|l| l.trim_end_matches('\r'));
        if lines.next() != Some(HEADER) {
            return Err("not a table of learned block states".to_string());
        }
        let mut out = Learned::default();
        for (i, line) in lines.enumerate() {
            let bad = || format!("line {}: not understood", i + 2);
            let state = |text: &str| {
                let state = BlockState::from_java_text(text);
                is_plain(&state).then_some(state).ok_or_else(bad)
            };
            let state_of = state;
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.as_slice() {
                [""] => {}
                ["world", id, version] => {
                    out.worlds.insert(id.to_string(), version.to_string());
                }
                ["pair", java, bedrock, count] => {
                    let count: u32 = count.parse().map_err(|_| bad())?;
                    out.pairs.insert(state(java)?, (state(bedrock)?, count));
                }
                ["bstate", block, name, kind, values] => {
                    let kind: u8 = kind.parse().map_err(|_| bad())?;
                    let values: BTreeSet<String> = values.split(',').map(str::to_string).collect();
                    let plain = |w: &str| {
                        !w.is_empty()
                            && w.chars()
                                .all(|c| c.is_ascii_alphanumeric() || "_:.-".contains(c))
                    };
                    if !matches!(kind, 1 | 2 | 3 | 4 | 8)
                        || !plain(block)
                        || !plain(name)
                        || !values.iter().all(|v| plain(v))
                    {
                        return Err(bad());
                    }
                    out.bedrock
                        .entry(block.to_string())
                        .or_default()
                        .insert(name.to_string(), (kind, values));
                }
                ["bdefault", block, state] => {
                    let state = state_of(state)?;
                    if state.block != *block {
                        return Err(bad());
                    }
                    out.bedrock_default.insert(block.to_string(), state);
                }
                ["rule" | "bits" | "twin" | "own" | "color", ..] => {
                    out.meant.read(&fields).ok_or_else(bad)?;
                }
                ["biome", number, java, how @ ("seed" | "blocks" | "rest"), agreed, seen]
                    if kept::plain(java) =>
                {
                    let number: u32 = number.parse().map_err(|_| bad())?;
                    let biome = Biome {
                        java: java.to_string(),
                        how: how.to_string(),
                        agreed: agreed.parse().map_err(|_| bad())?,
                        seen: seen.parse().map_err(|_| bad())?,
                    };
                    if biome.agreed > biome.seen || out.biomes.insert(number, biome).is_some() {
                        return Err(bad());
                    }
                }
                ["bitem", item] if kept::plain(item) => {
                    out.bare_items.insert(item.to_string());
                }
                ["bholds", block, id, seen, fields] => {
                    if !kept::plain(block) || !kept::plain(id) {
                        return Err(bad());
                    }
                    let holder = Holder {
                        id: id.to_string(),
                        seen: seen.parse().map_err(|_| bad())?,
                        fields: kept::read_fields(fields).ok_or_else(bad)?,
                    };
                    out.holders.insert(block.to_string(), holder);
                }
                ["being", key, seen, persistent, groups, fields] => {
                    if !key.split('|').all(kept::plain) {
                        return Err(bad());
                    }
                    let being = Being {
                        seen: seen.parse().map_err(|_| bad())?,
                        persistent: persistent.parse().map_err(|_| bad())?,
                        groups: kept::read_groups(groups).ok_or_else(bad)?,
                        fields: kept::read_fields(fields).ok_or_else(bad)?,
                    };
                    out.beings.insert(key.to_string(), being);
                }
                ["bwet", block, wet, all] => {
                    let wet: u64 = wet.parse().map_err(|_| bad())?;
                    let all: u64 = all.parse().map_err(|_| bad())?;
                    if wet > all || block.is_empty() {
                        return Err(bad());
                    }
                    out.bedrock_wet.insert(block.to_string(), (wet, all));
                }
                ["jdefault", block, state] => {
                    let state = state_of(state)?;
                    if state.block != *block || state.props.is_empty() {
                        return Err(bad());
                    }
                    out.java_default.insert(block.to_string(), state);
                }
                ["prop", block, name, values] => {
                    let plain = |w: &str| {
                        !w.is_empty()
                            && w.chars()
                                .all(|c| c.is_ascii_alphanumeric() || "_:.-".contains(c))
                    };
                    let values: BTreeSet<String> = values.split(',').map(str::to_string).collect();
                    if !plain(block) || !plain(name) || !values.iter().all(|v| plain(v)) {
                        return Err(bad());
                    }
                    out.props
                        .entry(block.to_string())
                        .or_default()
                        .insert(name.to_string(), values);
                }
                ["water", value, wet, count] if matches!(*value, "true" | "false") => {
                    let wet = match *wet {
                        "1" => true,
                        "0" => false,
                        _ => return Err(bad()),
                    };
                    let count: u64 = count.parse().map_err(|_| bad())?;
                    out.water.insert((value.to_string(), wet), count);
                }
                ["dispute", java, answers @ ..] if answers.len() >= 2 => {
                    let answers = answers.iter().map(|a| state(a)).collect::<Result<_, _>>()?;
                    out.disputed.insert(state(java)?, answers);
                }
                _ => return Err(bad()),
            }
        }
        Ok(out)
    }

    /// As text: always the same for the same table.
    pub fn write(&self) -> String {
        let mut out = format!("{HEADER}\n");
        for (id, version) in &self.worlds {
            out.push_str(&format!("world\t{id}\t{version}\n"));
        }
        for (java, (bedrock, count)) in &self.pairs {
            out.push_str(&format!(
                "pair\t{}\t{}\t{count}\n",
                java.text(),
                bedrock.text()
            ));
        }
        for (block, props) in &self.props {
            for (name, values) in props {
                let values: Vec<&str> = values.iter().map(String::as_str).collect();
                out.push_str(&format!("prop\t{block}\t{name}\t{}\n", values.join(",")));
            }
        }
        for (block, state) in &self.java_default {
            out.push_str(&format!("jdefault\t{block}\t{}\n", state.text()));
        }
        for (block, states) in &self.bedrock {
            for (name, (kind, values)) in states {
                let values: Vec<&str> = values.iter().map(String::as_str).collect();
                out.push_str(&format!(
                    "bstate\t{block}\t{name}\t{kind}\t{}\n",
                    values.join(",")
                ));
            }
        }
        for (block, state) in &self.bedrock_default {
            out.push_str(&format!("bdefault\t{block}\t{}\n", state.text()));
        }
        for (block, (wet, all)) in &self.bedrock_wet {
            out.push_str(&format!("bwet\t{block}\t{wet}\t{all}\n"));
        }
        self.meant.write(&mut out);
        for (number, b) in &self.biomes {
            out.push_str(&format!(
                "biome\t{number}\t{}\t{}\t{}\t{}\n",
                b.java, b.how, b.agreed, b.seen
            ));
        }
        for item in &self.bare_items {
            out.push_str(&format!("bitem\t{item}\n"));
        }
        for (block, h) in &self.holders {
            let fields = kept::write_fields(&h.fields);
            out.push_str(&format!(
                "bholds\t{block}\t{}\t{}\t{fields}\n",
                h.id, h.seen
            ));
        }
        for (key, b) in &self.beings {
            let groups = kept::write_groups(&b.groups);
            let fields = kept::write_fields(&b.fields);
            out.push_str(&format!(
                "being\t{key}\t{}\t{}\t{groups}\t{fields}\n",
                b.seen, b.persistent
            ));
        }
        for ((value, wet), count) in &self.water {
            out.push_str(&format!("water\t{value}\t{}\t{count}\n", u8::from(*wet)));
        }
        for (java, answers) in &self.disputed {
            out.push_str(&format!("dispute\t{}", java.text()));
            for answer in answers {
                out.push('\t');
                out.push_str(&answer.text());
            }
            out.push('\n');
        }
        out
    }

    /// What Java's own block report says (`blocks.json`, written by the game's data generator:
    /// `--reports`): each block's default state, and every value of its properties. Returns
    /// how many defaults and how many values were not known before; a default that differs from
    /// the one known is taken from the report, and counted as new.
    pub fn add_java_report(&mut self, text: &str) -> Result<(usize, usize), String> {
        let root = kebitx_core::json::parse(text).map_err(|e| format!("not JSON: {e:?}"))?;
        let blocks = root
            .as_object()
            .ok_or("not Java's block report: no object of blocks")?;
        let plain = |w: &str| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_:.-".contains(c))
        };
        let (mut defaults, mut values) = (0, 0);
        for (id, block) in blocks.iter() {
            let Some(name) = id.strip_prefix("minecraft:").filter(|n| plain(n)) else {
                continue;
            };
            let Some(props) = block.get("properties").and_then(|p| p.as_object()) else {
                continue; // no properties: nothing to say
            };
            for (prop, list) in props.iter() {
                let Some(list) = list.as_array() else {
                    return Err(format!("{id}: {prop} has no list of values"));
                };
                let known = self
                    .props
                    .entry(name.to_string())
                    .or_default()
                    .entry(prop.clone())
                    .or_default();
                for value in list.iter().filter_map(|v| v.as_str()) {
                    if plain(value) && known.insert(value.to_string()) {
                        values += 1;
                    }
                }
            }
            let states = block.get("states").and_then(|s| s.as_array());
            let mut marked = states
                .into_iter()
                .flatten()
                .filter(|s| matches!(s.get("default"), Some(kebitx_core::json::Json::Bool(true))));
            let (Some(default), None) = (marked.next(), marked.next()) else {
                return Err(format!("{id}: not one default state"));
            };
            let state = BlockState {
                block: name.to_string(),
                props: default
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .into_iter()
                    .flat_map(|p| p.iter())
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect(),
            };
            if state.props.is_empty() || !is_plain(&state) {
                return Err(format!("{id}: its default state is not plain"));
            }
            if self.java_default.get(name) != Some(&state) {
                self.java_default.insert(name.to_string(), state);
                defaults += 1;
            }
        }
        if defaults == 0 && self.java_default.is_empty() {
            return Err("not Java's block report: no block with a default state".to_string());
        }
        Ok((defaults, values))
    }

    /// How many of each Bedrock block a world saved with water inside, of how many. Add it once
    /// for a world: call it when [`Learned::add_world`] says the world is new.
    pub fn add_bedrock_wet(&mut self, blocks: &BTreeMap<String, u64>, wet: &BTreeMap<String, u64>) {
        for (block, all) in blocks {
            let name = block.strip_prefix("minecraft:").unwrap_or(block);
            let here = wet.get(block).copied().unwrap_or(0);
            if here == 0 && !self.bedrock_wet.contains_key(name) {
                continue; // dry, and never seen wet: nothing to say
            }
            let known = self.bedrock_wet.entry(name.to_string()).or_default();
            known.0 += here;
            known.1 += all;
        }
    }

    /// What a world's blocks carry and how its entities are saved. Once for a world, as
    /// [`Learned::add_bedrock_wet`]. Of what two worlds show, a field stays if both always
    /// have it, with the value of the one that showed more.
    pub fn add_kept(&mut self, world: &Kept) {
        fn join(known: &mut kept::Fields, more: &kept::Fields, seen_more: bool) {
            known.retain(|k, v| more.get(k).is_some_and(|m| m.0 == v.0));
            for (key, value) in known.iter_mut() {
                let other = &more[key];
                if value.0 == 8 && value.1 != other.1 {
                    value.1 = "*".to_string();
                } else if seen_more {
                    value.1.clone_from(&other.1);
                }
            }
        }
        self.bare_items.extend(world.bare_items.iter().cloned());
        for (block, more) in &world.holders {
            match self.holders.get_mut(block) {
                None => {
                    self.holders.insert(block.clone(), more.clone());
                }
                Some(known) if known.id == more.id => {
                    join(&mut known.fields, &more.fields, more.seen > known.seen);
                    known.seen += more.seen;
                }
                // two answers: the one seen more
                Some(known) if more.seen > known.seen => *known = more.clone(),
                Some(_) => {}
            }
        }
        for (key, more) in &world.beings {
            let Some(known) = self.beings.get_mut(key) else {
                self.beings.insert(key.clone(), more.clone());
                continue;
            };
            join(&mut known.fields, &more.fields, more.seen > known.seen);
            known.seen += more.seen;
            known.persistent += more.persistent;
            for (group, n) in &more.groups {
                *known.groups.entry(group.clone()).or_default() += n;
            }
        }
    }

    /// Whether Bedrock worlds keep water inside this block, nearly always and often enough.
    pub fn always_wet(&self, block: &str) -> bool {
        self.bedrock_wet.get(block).is_some_and(|(wet, all)| {
            *all >= ALWAYS_WET_SEEN && *wet as f64 >= *all as f64 * ALWAYS_WET_SHARE
        })
    }

    /// What a world taught. A world already here changes nothing.
    pub fn add_world(&mut self, id: &str, version: &str, placed: &Placed) -> Added {
        let mut added = Added::default();
        if self.worlds.contains_key(id) {
            added.already = true;
            return added;
        }
        self.worlds.insert(id.to_string(), version.to_string());
        for (key, count) in &placed.water {
            *self.water.entry(key.clone()).or_default() += count;
        }
        for (java, (answer, count)) in &placed.pairs {
            if !is_plain(java) || !is_plain(answer) {
                continue;
            }
            if let Some(answers) = self.disputed.get_mut(java) {
                answers.insert(answer.clone());
                continue;
            }
            let Some((known, known_count)) = self.pairs.get(java).cloned() else {
                self.pairs.insert(java.clone(), (answer.clone(), *count));
                added.new += 1;
                continue;
            };
            match join_answers(&known, answer) {
                Some(fuller) => {
                    self.pairs
                        .insert(java.clone(), (fuller, known_count.saturating_add(*count)));
                    added.confirmed += 1;
                }
                None => {
                    self.pairs.remove(java);
                    self.disputed
                        .insert(java.clone(), [known.clone(), answer.clone()].into());
                    added
                        .contradicted
                        .push((java.clone(), known, answer.clone()));
                }
            }
        }
        added
    }

    /// What a Java world's palettes say of Java's blocks: how many values were new. A world
    /// already here changes nothing.
    pub fn add_java_world(
        &mut self,
        id: &str,
        version: &str,
        block_states: &BTreeMap<String, u64>,
    ) -> Added {
        let mut added = Added::default();
        if self.worlds.contains_key(id) {
            added.already = true;
            return added;
        }
        self.worlds.insert(id.to_string(), version.to_string());
        for text in block_states.keys() {
            // another namespace is a mod's, not the game's
            if !text.starts_with("minecraft:") {
                continue;
            }
            let state = BlockState::from_counted(text);
            if !is_plain(&state) || state.props.is_empty() {
                continue;
            }
            let props = self.props.entry(state.block.clone()).or_default();
            for (name, value) in state.props {
                if props.entry(name).or_default().insert(value) {
                    added.new += 1;
                }
            }
        }
        added
    }

    /// What a Bedrock world's blocks are saved with: each state's type and values, and the state
    /// it has most of each block in, for those not known yet. How many values were new.
    pub fn add_bedrock_vocabulary(
        &mut self,
        block_states: &BTreeMap<String, u64>,
        types: &BTreeMap<String, u8>,
    ) -> usize {
        let mut new = 0;
        let mut seen: Vec<(u64, BlockState)> = Vec::new();
        for (text, count) in block_states {
            if !text.starts_with("minecraft:") {
                continue;
            }
            let state = BlockState::from_counted(text);
            if !is_plain(&state) {
                continue;
            }
            if !state.props.is_empty() {
                let block = text.split('|').next().unwrap_or(text);
                let states = self.bedrock.entry(state.block.clone()).or_default();
                for (name, value) in &state.props {
                    let Some(kind) = types.get(&format!("{block}|{name}")) else {
                        continue;
                    };
                    let entry = states
                        .entry(name.clone())
                        .or_insert_with(|| (*kind, BTreeSet::new()));
                    if entry.1.insert(value.clone()) {
                        new += 1;
                    }
                }
            }
            seen.push((*count, state));
        }
        // the state a block is most in, among those saved with every state it has today: older
        // parts of a world lack the states added since (stairs' `minecraft:corner`)
        let mut most: BTreeMap<String, (u64, BlockState)> = BTreeMap::new();
        for (count, state) in seen {
            let all = self.bedrock.get(&state.block).map_or(0, BTreeMap::len);
            if state.props.len() != all {
                continue;
            }
            let best = most
                .entry(state.block.clone())
                .or_insert((0, state.clone()));
            if count > best.0 {
                *best = (count, state);
            }
        }
        for (block, (_, state)) in most {
            self.bedrock_default.entry(block).or_insert(state);
        }
        new
    }

    /// Adds what Java worlds said to what Java's files say.
    pub fn extend_props(&self, java: &mut JavaProps) {
        for (block, props) in &self.props {
            let known = java.entry(block.clone()).or_default();
            for (name, values) in props {
                known
                    .entry(name.clone())
                    .or_default()
                    .extend(values.iter().cloned());
            }
        }
    }

    /// Into the game's own proofs. What is disputed proves nothing, wherever it comes from.
    pub fn apply_to(&self, proofs: &mut GameProofs) {
        let as_placed = Placed {
            pairs: self.pairs.clone(),
            ..Default::default()
        };
        as_placed.add_to(proofs);
        for java in self.disputed.keys() {
            proofs.pairs.remove(java);
            proofs.disputed += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::learn_rules;

    fn java(text: &str) -> BlockState {
        BlockState::from_java_text(text)
    }
    fn placed(pairs: &[(&str, &str, u32)]) -> Placed {
        Placed {
            pairs: pairs
                .iter()
                .map(|(j, b, n)| (java(j), (java(b), *n)))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn it_reads_back_what_it_writes() {
        let mut t = Learned::default();
        t.add_world(
            "abc",
            "1.26.52",
            &placed(&[
                (
                    "s[facing=north,half=top]",
                    "s[minecraft:corner=none,d=3]",
                    5,
                ),
                ("stone", "stone", 9),
            ]),
        );
        t.disputed
            .insert(java("x[a=1]"), [java("x[b=1]"), java("x[b=2]")].into());
        t.water.insert(("true".to_string(), true), 12);
        t.water.insert(("false".to_string(), false), 30);
        let text = t.write();
        let back = Learned::parse(&text).unwrap();
        assert_eq!(back, t);
        assert_eq!(back.write(), text);
        // the line ends a checkout on Windows may give it
        assert_eq!(Learned::parse(&text.replace('\n', "\r\n")).unwrap(), t);
    }

    #[test]
    fn a_table_says_where_it_does_not_understand_and_never_crashes() {
        let header = format!("{HEADER}\n");
        assert!(Learned::parse("").is_err());
        assert!(Learned::parse("anything\n").is_err());
        let bad = [
            "pair\ta",
            "pair\ta\tb\tmany",
            "pair\ta[x=1\ty\tz]\tb\t1",
            "pair\ta b\tb\t1",
            "dispute\ta\tb",
            "other\tthing",
        ];
        for line in bad {
            let e = Learned::parse(&format!("{header}{line}\n")).unwrap_err();
            assert!(e.starts_with("line 2"), "{line}: {e}");
        }
        let good = {
            let mut t = Learned::default();
            t.add_world("w", "1", &placed(&[("a[b=c]", "d[e=f]", 3)]));
            t.write()
        };
        for cut in 0..good.len() {
            let _ = Learned::parse(&good[..cut]);
        }
    }

    #[test]
    fn a_java_world_says_what_its_blocks_have() {
        let mut t = Learned::default();
        let states: BTreeMap<String, u64> = [
            (
                "minecraft:pointed_dripstone|thickness=tip,waterlogged=true",
                3,
            ),
            (
                "minecraft:pointed_dripstone|thickness=base,waterlogged=false",
                9,
            ),
            ("minecraft:stone|", 100),
            ("somemod:thing|odd=1", 4),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
        let added = t.add_java_world("j", "26.3", &states);
        assert_eq!(added.new, 4);
        let props = &t.props["pointed_dripstone"];
        assert_eq!(props["waterlogged"].len(), 2);
        assert!(
            !t.props.contains_key("thing"),
            "a mod's blocks are not the game's"
        );
        assert!(t.add_java_world("j", "26.3", &states).already);
        // it reads back, and adds to what Java's files say
        let back = Learned::parse(&t.write()).unwrap();
        assert_eq!(back, t);
        let mut java = JavaProps::new();
        java.entry("pointed_dripstone".to_string())
            .or_default()
            .insert("vertical_direction".to_string(), ["up".to_string()].into());
        back.extend_props(&mut java);
        assert_eq!(java["pointed_dripstone"].len(), 3);
        assert!(
            !java.contains_key("stone"),
            "a block with no properties says nothing"
        );
    }

    #[test]
    fn a_bedrock_world_says_what_its_blocks_are_saved_with() {
        let mut t = Learned::default();
        let states: BTreeMap<String, u64> = [
            (
                "minecraft:stone_stairs|upside_down_bit=0,weirdo_direction=1",
                9,
            ),
            (
                "minecraft:stone_stairs|upside_down_bit=1,weirdo_direction=3",
                2,
            ),
            // saved before a state was added: many, and not what a block is today
            ("minecraft:stone_stairs|weirdo_direction=2", 50),
            ("minecraft:stone|", 100),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
        let types: BTreeMap<String, u8> = [
            ("minecraft:stone_stairs|upside_down_bit", 1),
            ("minecraft:stone_stairs|weirdo_direction", 3),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
        assert_eq!(t.add_bedrock_vocabulary(&states, &types), 5);
        let stairs = &t.bedrock["stone_stairs"];
        assert_eq!(stairs["upside_down_bit"].0, 1);
        assert_eq!(stairs["weirdo_direction"].1.len(), 3);
        // the one the world has most of
        assert_eq!(
            t.bedrock_default["stone_stairs"].props["weirdo_direction"],
            "1"
        );
        assert!(t.bedrock_default.contains_key("stone"));
        let back = Learned::parse(&t.write()).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn a_world_counts_once() {
        let mut t = Learned::default();
        let p = placed(&[("a", "b", 5)]);
        assert_eq!(t.add_world("w", "1", &p).new, 1);
        let again = t.add_world("w", "1", &p);
        assert!(again.already);
        assert_eq!(t.pairs[&java("a")].1, 5);
    }

    #[test]
    fn another_world_confirms_or_disputes() {
        let mut t = Learned::default();
        t.add_world("one", "1", &placed(&[("same", "x", 5), ("other", "x", 5)]));
        let added = t.add_world(
            "two",
            "1",
            &placed(&[("same", "x", 2), ("other", "y", 9), ("fresh", "z", 1)]),
        );
        assert_eq!(added.confirmed, 1);
        assert_eq!(added.new, 1);
        assert_eq!(added.contradicted, [(java("other"), java("x"), java("y"))]);
        assert_eq!(t.pairs[&java("same")].1, 7);
        assert!(!t.pairs.contains_key(&java("other")));
        // a third world's answer does not settle it
        t.add_world("three", "1", &placed(&[("other", "x", 100)]));
        assert!(!t.pairs.contains_key(&java("other")));
        assert_eq!(t.disputed[&java("other")].len(), 2);
        // and a dispute wins over what the game's own files seemed to prove
        let mut proofs = GameProofs::default();
        proofs.pairs.insert(java("other"), (java("x"), 1));
        t.apply_to(&mut proofs);
        assert!(!proofs.pairs.contains_key(&java("other")));
        assert!(proofs.pairs.contains_key(&java("same")));
    }

    #[test]
    fn an_older_form_of_the_same_answer_is_the_same_answer() {
        let mut t = Learned::default();
        t.add_world("one", "1", &placed(&[("s", "s[d=3]", 5)]));
        let added = t.add_world("two", "1", &placed(&[("s", "s[corner=none,d=3]", 5)]));
        assert_eq!(added.confirmed, 1);
        assert_eq!(t.pairs[&java("s")], (java("s[corner=none,d=3]"), 10));
    }

    #[test]
    fn what_a_world_says_in_odd_words_is_not_kept() {
        let mut t = Learned::default();
        let mut p = Placed::default();
        let odd = BlockState {
            block: "a".to_string(),
            props: [("b".to_string(), "c\td,e=f".to_string())].into(),
        };
        p.pairs.insert(odd, (java("b"), 1));
        assert_eq!(t.add_world("w", "1", &p).new, 0);
        assert!(t.pairs.is_empty());
    }

    #[test]
    fn a_world_is_told_apart_and_not_named() {
        let a = fingerprint("My world", Some(1));
        assert_eq!(a, fingerprint("My world", Some(1)));
        assert_ne!(a, fingerprint("My world", Some(2)));
        assert_ne!(a, fingerprint("Other", Some(1)));
        assert!(!a.contains("world") && a.len() == 16);
    }

    /// The file that comes with kebitx, as it is.
    #[test]
    fn the_table_that_comes_with_kebitx() {
        let t = Learned::embedded();
        assert_eq!(t.write(), EMBEDDED.replace('\r', ""), "regenerate it");
        assert!(!t.worlds.is_empty());
        // what was checked by hand against what is known of the game
        let proofs = GameProofs {
            pairs: t.pairs.clone(),
            ..Default::default()
        };
        let rules = learn_rules(&proofs);
        let stairs = rules
            .iter()
            .find(|r| r.java_prop == "facing" && r.bedrock_state == "weirdo_direction")
            .expect("stairs");
        for (facing, number) in [("east", "0"), ("west", "1"), ("south", "2"), ("north", "3")] {
            assert_eq!(stairs.values[facing], number);
        }
        // every biome is one name, and nearly all that was looked at said so
        let names: BTreeSet<&str> = t.biomes.values().map(|b| b.java.as_str()).collect();
        assert!(t.biomes.len() >= 60 && names.len() == t.biomes.len());
        assert!(t.biomes.values().all(|b| b.agreed * 5 >= b.seen * 4));
        // no place and no name in it: only these kinds of line
        for line in EMBEDDED.lines().skip(1) {
            let kind = line.split('\t').next().unwrap_or("");
            assert!(
                matches!(
                    kind,
                    "world"
                        | "pair"
                        | "prop"
                        | "jdefault"
                        | "bwet"
                        | "bholds"
                        | "bitem"
                        | "being"
                        | "bstate"
                        | "bdefault"
                        | "water"
                        | "dispute"
                        | "rule"
                        | "bits"
                        | "twin"
                        | "own"
                        | "color"
                        | "biome"
                ),
                "{line}"
            );
        }
    }
}

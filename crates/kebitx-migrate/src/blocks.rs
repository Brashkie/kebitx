//! Which block of one edition is which block of the other, from both games' own files:
//! nothing here is typed by hand, because a table typed by hand ages with every update.
//!
//! Three kinds of evidence, each from a different place:
//!
//! - **the same English name** in both games' texts, when it means one block on each side;
//! - **the same identifier** in both games;
//! - **the same picture** among the textures each game draws the block with.
//!
//! A name decides first, because identifiers lie: Bedrock's `snow` is Java's `snow_block`,
//! and Bedrock's `stone_stairs` is Java's `cobblestone_stairs`. Two kinds of evidence that
//! agree are `Proven`, one is `Likely`. The same identifier with another name and another
//! picture is `Doubtful`: it may be two different blocks, so nothing may convert on it.
//! A picture pairs blocks alone only if nothing else in either game has it, and then it is
//! `Likely`; slabs, stairs and walls share their block's, and those it never pairs.
//!
//! What this cannot know:
//!
//! - The states of a block (which way it faces): those have other names in each game, and
//!   come after this.
//! - Blocks one game splits and the other does not (`wool` against `white_wool`, a double
//!   slab against a slab's state): those need states too, so they are listed, not paired.
//! - Which identifier Bedrock writes today. Its `blocks.json` keeps old keys (`grass`,
//!   `seaLantern`) while its worlds save `grass_block` and `sea_lantern`, and no file it
//!   ships lists the new ones: its structures are mostly in Java's names and its features are old.
//!   So an identifier read from a world may be matched through the name, in `for_bedrock`,
//!   but `Pair::bedrock` is the game's key, and is no promise of what to write.

use crate::content;
use crate::java::JavaJar;
use kebitx_core::json::{self, Json};
use kebitx_core::par::par_map;
use kebitx_core::vanilla::files::{every_layer, map_files, PackKind};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// How far a model's parents are followed: the game's own chains are short.
const MAX_MODEL_DEPTH: usize = 16;

/// One game's blocks, as this needs them.
#[derive(Debug, Default, Clone)]
pub struct Side {
    /// Identifier, without `minecraft:`.
    pub ids: BTreeSet<String>,
    /// Identifier -> its own English name.
    pub names: HashMap<String, String>,
    /// Identifier -> names old text keys may give it (`tile.stone.andesite.name`). They can
    /// confirm a name, and never contradict one: `tile.stone_slab.brick.name` is another
    /// block than `stone_brick_slab`, whose words it shares.
    pub hints: HashMap<String, Vec<String>>,
    /// Identifiers that are several blocks, told apart by a state (`wool`, `stone_slab`):
    /// their name does not mean one block, so it cannot find a pair.
    pub families: HashSet<String>,
    /// Identifier -> the hashes of the pictures it is drawn with.
    pub pictures: HashMap<String, HashSet<u64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Proven,
    Likely,
    Doubtful,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub java: String,
    pub bedrock: String,
    pub same_id: bool,
    pub same_name: bool,
    pub same_picture: bool,
    pub verdict: Verdict,
}

#[derive(Debug, Default, Clone)]
pub struct BlockTable {
    pub pairs: Vec<Pair>,
    pub java_only: Vec<String>,
    pub bedrock_only: Vec<String>,
    by_java: HashMap<String, usize>,
    by_bedrock: HashMap<String, usize>,
    /// Identifiers a world may save instead of the game's key: its snake case form, and
    /// its English name as an identifier. Only for reading, never to write.
    newer_bedrock: HashMap<String, usize>,
}

/// `minecraft:stone` -> `stone`; other namespaces are not the game's own.
fn bare(id: &str) -> Option<&str> {
    match id.split_once(':') {
        Some(("minecraft", name)) => Some(name),
        Some(_) => None,
        None => Some(id),
    }
}

/// `seaLantern` -> `sea_lantern`, `Jack o'Lantern` -> `jack_o_lantern`.
fn as_identifier(text: &str) -> String {
    let mut out = String::new();
    let mut lower_before = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && lower_before {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            lower_before = c.is_ascii_lowercase() || c.is_ascii_digit();
        } else {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            lower_before = false;
        }
    }
    out.trim_end_matches('_').to_string()
}

/// English name -> the one block that has it; a name two blocks have finds nothing.
fn unique_names(side: &Side) -> HashMap<String, String> {
    let mut seen: HashMap<String, Vec<&String>> = HashMap::new();
    for (id, name) in &side.names {
        if side.ids.contains(id) && !side.families.contains(id) {
            seen.entry(name.to_ascii_lowercase()).or_default().push(id);
        }
    }
    seen.into_iter()
        .filter(|(_, ids)| ids.len() == 1)
        .map(|(name, ids)| (name, ids[0].clone()))
        .collect()
}

/// Picture -> the blocks drawn with it.
fn picture_owners(side: &Side) -> HashMap<u64, Vec<&String>> {
    let mut owners: HashMap<u64, Vec<&String>> = HashMap::new();
    for (id, pictures) in &side.pictures {
        for h in pictures {
            owners.entry(*h).or_default().push(id);
        }
    }
    owners
}

fn make_pair(java: &Side, bedrock: &Side, j: &str, b: &str) -> Pair {
    let java_name = java.names.get(j);
    let bedrock_name = bedrock.names.get(b);
    let same_id = j == b;
    let same_name = java_name.is_some_and(|n| {
        bedrock_name.is_some_and(|m| m.eq_ignore_ascii_case(n))
            || bedrock
                .hints
                .get(b)
                .is_some_and(|hints| hints.iter().any(|m| m.eq_ignore_ascii_case(n)))
    });
    let drawn = (java.pictures.get(j), bedrock.pictures.get(b));
    let same_picture = matches!(drawn, (Some(a), Some(b)) if !a.is_disjoint(b));
    let both_named = java_name.is_some() && bedrock_name.is_some();
    let verdict = match (same_id, same_name, same_picture) {
        (true, true, _) | (false, true, true) => Verdict::Proven,
        // the same picture is weak against two names that differ: a slab shares its block's
        (true, false, true) if !both_named => Verdict::Proven,
        (true, false, false) if both_named && drawn.0.is_some() && drawn.1.is_some() => {
            Verdict::Doubtful
        }
        _ => Verdict::Likely,
    };
    Pair {
        java: j.to_string(),
        bedrock: b.to_string(),
        same_id,
        same_name,
        same_picture,
        verdict,
    }
}

/// The table, from what each game says. Pure: the tests give it what they want.
pub fn build(java: &Side, bedrock: &Side) -> BlockTable {
    let java_by_name = unique_names(java);
    let bedrock_by_name = unique_names(bedrock);
    let mut table = BlockTable::default();
    let mut taken_java: HashSet<&str> = HashSet::new();
    let mut taken_bedrock: HashSet<&str> = HashSet::new();
    // the name first: it is what tells Bedrock's `snow` from Java's
    for (name, j) in &java_by_name {
        if let Some(b) = bedrock_by_name.get(name) {
            // a block with this identifier and no name of its own says nothing against
            // itself, and old text keys (`tile.glazedTerracottaBlack.name`) are no blocks
            if j != b && bedrock.ids.contains(j) && !bedrock.names.contains_key(j) {
                continue;
            }
            table.pairs.push(make_pair(java, bedrock, j, b));
            taken_java.insert(j);
            taken_bedrock.insert(b);
        }
    }
    let java_owners = picture_owners(java);
    let bedrock_owners = picture_owners(bedrock);
    let only_owner = |owners: &HashMap<u64, Vec<&'_ String>>, h: u64| -> Option<String> {
        match owners.get(&h).map(Vec::as_slice) {
            Some([one]) => Some((*one).clone()),
            _ => None,
        }
    };
    for id in &java.ids {
        if taken_java.contains(id.as_str()) {
            continue;
        }
        if bedrock.ids.contains(id) && !taken_bedrock.contains(id.as_str()) {
            table.pairs.push(make_pair(java, bedrock, id, id));
            taken_bedrock.insert(id);
            taken_java.insert(id);
        }
    }
    // only now: a picture must not take a block from the one with its identifier, as
    // `potted_warped_roots` would from `warped_roots`, which comes after it
    for id in &java.ids {
        if taken_java.contains(id.as_str()) {
            continue;
        }
        // a picture only this block has here, and only one block has there
        let found: BTreeSet<String> = java
            .pictures
            .get(id)
            .into_iter()
            .flatten()
            .filter(|h| only_owner(&java_owners, **h).is_some())
            .filter_map(|h| only_owner(&bedrock_owners, *h))
            .collect();
        let mut found = found.iter();
        match (found.next(), found.next()) {
            (Some(b), None) if !taken_bedrock.contains(b.as_str()) => {
                table.pairs.push(make_pair(java, bedrock, id, b));
                taken_bedrock.insert(bedrock.ids.get(b).map_or(id, |x| x));
            }
            _ => table.java_only.push(id.clone()),
        }
    }
    table.bedrock_only = bedrock
        .ids
        .iter()
        .filter(|b| !taken_bedrock.contains(b.as_str()))
        .cloned()
        .collect();
    table.pairs.sort_by(|a, b| a.java.cmp(&b.java));
    for (i, p) in table.pairs.iter().enumerate() {
        table.by_java.insert(p.java.clone(), i);
        table.by_bedrock.insert(p.bedrock.clone(), i);
        table.newer_bedrock.insert(as_identifier(&p.bedrock), i);
    }
    for (i, p) in table.pairs.iter().enumerate() {
        if let Some(name) = bedrock.names.get(&p.bedrock) {
            table.newer_bedrock.insert(as_identifier(name), i);
        }
    }
    table
}

impl BlockTable {
    pub fn for_java(&self, id: &str) -> Option<&Pair> {
        self.by_java.get(bare(id)?).map(|i| &self.pairs[*i])
    }
    /// The pair of an identifier read from a world: the game's key first, and what a world
    /// saves instead of it after that.
    pub fn for_bedrock(&self, id: &str) -> Option<&Pair> {
        let id = bare(id)?;
        self.by_bedrock
            .get(id)
            .or_else(|| self.newer_bedrock.get(id))
            .map(|i| &self.pairs[*i])
    }
    pub fn count(&self, verdict: Verdict) -> usize {
        self.pairs.iter().filter(|p| p.verdict == verdict).count()
    }
}

/// How much of a world's blocks have a pair, counted by the block, never by the kind.
#[derive(Debug, Default)]
pub struct Coverage {
    pub proven: u64,
    pub likely: u64,
    pub doubtful: u64,
    pub none: u64,
    /// Blocks of a namespace that is not the game's: a mod's or an add-on's own.
    pub other_namespace: u64,
    /// The kinds with no usable pair, most first.
    pub missing: Vec<(String, u64)>,
}

impl Coverage {
    pub fn total(&self) -> u64 {
        self.proven + self.likely + self.doubtful + self.none + self.other_namespace
    }
}

/// `java` says which edition the world's identifiers are in.
pub fn coverage(
    table: &BlockTable,
    blocks: &BTreeMap<String, u64>,
    java: bool,
    air: &[&str],
) -> Coverage {
    let mut out = Coverage::default();
    for (id, &count) in blocks {
        if air.contains(&id.as_str()) {
            continue;
        }
        if bare(id).is_none() {
            out.other_namespace += count;
            out.missing.push((id.clone(), count));
            continue;
        }
        let pair = if java {
            table.for_java(id)
        } else {
            table.for_bedrock(id)
        };
        match pair.map(|p| p.verdict) {
            Some(Verdict::Proven) => out.proven += count,
            Some(Verdict::Likely) => out.likely += count,
            Some(Verdict::Doubtful) => {
                out.doubtful += count;
                out.missing.push((id.clone(), count));
            }
            None => {
                out.none += count;
                out.missing.push((id.clone(), count));
            }
        }
    }
    out.missing
        .sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

// ------------------------------------------------------------------ the Java game

/// The texture names a model and its parents give: `minecraft:block/stone` -> `block/stone`.
fn model_textures(jar: &JavaJar, model: &str, depth: usize, out: &mut BTreeSet<String>) {
    if depth > MAX_MODEL_DEPTH {
        return;
    }
    let name = model.strip_prefix("minecraft:").unwrap_or(model);
    let Some(bytes) = jar.read(&format!("assets/minecraft/models/{name}.json")) else {
        return;
    };
    let Ok(root) = json::parse(&String::from_utf8_lossy(&bytes)) else {
        return;
    };
    if let Some(textures) = root.get("textures").and_then(Json::as_object) {
        for value in textures.values().filter_map(Json::as_str) {
            if !value.starts_with('#') {
                out.insert(
                    value
                        .strip_prefix("minecraft:")
                        .unwrap_or(value)
                        .to_string(),
                );
            }
        }
    }
    if let Some(parent) = root.get("parent").and_then(Json::as_str) {
        model_textures(jar, parent, depth + 1, out);
    }
}

/// The models a blockstate file names: `variants` and `multipart`, one or several.
fn models_in(state: &Json) -> BTreeSet<String> {
    fn model_of(v: &Json, out: &mut BTreeSet<String>) {
        match v {
            Json::Arr(list) => list.iter().for_each(|x| model_of(x, out)),
            _ => {
                if let Some(m) = v.get("model").and_then(Json::as_str) {
                    out.insert(m.to_string());
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    if let Some(variants) = state.get("variants").and_then(Json::as_object) {
        variants.values().for_each(|v| model_of(v, &mut out));
    }
    for part in state
        .get("multipart")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(apply) = part.get("apply") {
            model_of(apply, &mut out);
        }
    }
    out
}

pub fn java_side(jar: &JavaJar) -> Side {
    let mut side = Side::default();
    let lang = jar
        .read("assets/minecraft/lang/en_us.json")
        .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok());
    let mut states: Vec<String> = jar
        .zip
        .names()
        .filter_map(|n| n.strip_prefix("assets/minecraft/blockstates/"))
        .filter_map(|n| n.strip_suffix(".json"))
        .map(str::to_string)
        .collect();
    states.sort();
    let textures = par_map(&states, |id| {
        let mut textures = BTreeSet::new();
        let state = jar
            .read(&format!("assets/minecraft/blockstates/{id}.json"))
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok());
        for model in state.iter().flat_map(models_in) {
            model_textures(jar, &model, 0, &mut textures);
        }
        textures
    });
    for id in &states {
        if let Some(name) = lang
            .as_ref()
            .and_then(|l| l.get(&format!("block.minecraft.{id}")))
            .and_then(Json::as_str)
        {
            side.names.insert(id.clone(), name.to_string());
        }
        side.ids.insert(id.clone());
    }
    let uses: Vec<(String, BTreeSet<String>)> = states.into_iter().zip(textures).collect();
    let every: Vec<String> = uses
        .iter()
        .flat_map(|(_, t)| t.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let hashes: HashMap<String, u64> = every
        .iter()
        .zip(par_map(&every, |texture| {
            let path = format!("assets/minecraft/textures/{texture}.png");
            let image = content::decode(&path, &jar.read(&path)?)?;
            (!content::is_blank(&image)).then(|| content::hash(&image))
        }))
        .filter_map(|(t, h)| h.map(|h| (t.clone(), h)))
        .collect();
    for (id, textures) in uses {
        let pictures: HashSet<u64> = textures
            .iter()
            .filter_map(|t| hashes.get(t).copied())
            .collect();
        if !pictures.is_empty() {
            side.pictures.insert(id, pictures);
        }
    }
    side
}

// ------------------------------------------------------------------ the Bedrock game

/// `textures` in `blocks.json`: one short name, or one per face.
fn block_shortnames(entry: &Json) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    match entry.get("textures") {
        Some(Json::Str(s)) => {
            out.insert(s.clone());
        }
        Some(Json::Obj(faces)) => {
            out.extend(faces.values().filter_map(Json::as_str).map(str::to_string));
        }
        _ => {}
    }
    out
}

/// A short name's entry in `terrain_texture.json`: paths in every shape it has.
fn atlas_paths(v: &Json, out: &mut Vec<String>) {
    match v {
        Json::Str(s) => out.push(s.clone()),
        Json::Arr(list) => list.iter().for_each(|x| atlas_paths(x, out)),
        Json::Obj(_) => {
            for key in ["textures", "path", "variations"] {
                if let Some(inner) = v.get(key) {
                    atlas_paths(inner, out);
                }
            }
        }
        _ => {}
    }
}

/// What the game's texts say of its blocks.
#[derive(Debug, Default)]
struct Texts {
    /// `tile.deepslate.name`: an identifier and its name.
    names: HashMap<String, String>,
    /// `tile.stone.andesite.name`, by the words of what it says.
    hints: HashMap<String, Vec<String>>,
    /// `stone`, from the same key: it holds several blocks.
    families: HashSet<String>,
}

fn words(text: &str) -> BTreeSet<&str> {
    text.split(['.', '_']).filter(|w| !w.is_empty()).collect()
}

fn read_texts(lang: &HashMap<String, String>) -> Texts {
    let mut texts = Texts::default();
    for (key, value) in lang {
        let Some(inner) = key
            .strip_prefix("tile.")
            .and_then(|k| k.strip_suffix(".name"))
        else {
            continue;
        };
        match inner.split_once('.') {
            None => {
                texts.names.insert(inner.to_string(), value.clone());
            }
            Some((family, rest)) => {
                texts.families.insert(family.to_string());
                let last = rest.rsplit('.').next().unwrap_or(rest);
                texts
                    .hints
                    .entry(last.to_string())
                    .or_default()
                    .push(value.clone());
                let mut all: Vec<&str> = words(inner).into_iter().collect();
                all.sort_unstable();
                texts
                    .hints
                    .entry(all.join(" "))
                    .or_default()
                    .push(value.clone());
            }
        }
    }
    texts
}

impl Texts {
    fn hints_of(&self, id: &str) -> Vec<String> {
        let mut all: Vec<&str> = words(id).into_iter().collect();
        all.sort_unstable();
        let mut out = Vec::new();
        for key in [id.to_string(), all.join(" ")] {
            out.extend(self.hints.get(&key).into_iter().flatten().cloned());
        }
        out
    }
}

pub fn bedrock_side(install: &Path, lang: &HashMap<String, String>) -> Side {
    let mut side = Side::default();
    let mut shortnames: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    // layer by layer, older first: every one only adds, or redraws, a few
    let parse = |_: &str, bytes: &[u8]| json::parse(&String::from_utf8_lossy(bytes)).ok();
    for blocks in every_layer(install, PackKind::Resource, |p| p == "blocks.json", parse) {
        for (id, entry) in blocks.as_object().into_iter().flatten() {
            if id != "format_version" {
                side.ids.insert(id.clone());
                let names = block_shortnames(entry);
                if !names.is_empty() {
                    shortnames.insert(id.clone(), names);
                }
            }
        }
    }
    let mut atlas: HashMap<String, Vec<String>> = HashMap::new();
    for terrain in every_layer(
        install,
        PackKind::Resource,
        |p| p == "textures/terrain_texture.json",
        parse,
    ) {
        let data = terrain.get("texture_data").and_then(Json::as_object);
        for (short, entry) in data.into_iter().flatten() {
            let mut paths = Vec::new();
            atlas_paths(entry, &mut paths);
            atlas.insert(
                short.clone(),
                paths.iter().map(|p| p.to_ascii_lowercase()).collect(),
            );
        }
    }
    let wanted: HashSet<String> = shortnames
        .values()
        .flatten()
        .filter_map(|s| atlas.get(s))
        .flatten()
        .cloned()
        .collect();
    let hashes = map_files(
        install,
        |p| {
            p.rsplit_once('.')
                .is_some_and(|(stem, ext)| matches!(ext, "png" | "tga") && wanted.contains(stem))
        },
        |path, bytes| {
            let image = content::decode(path, bytes)?;
            (!content::is_blank(&image)).then(|| content::hash(&image))
        },
    );
    // a texture may be there both as .png and as .tga: both are its pictures, or which one
    // counted would change from one run to the next
    let mut by_stem: HashMap<&str, Vec<u64>> = HashMap::new();
    for (path, hash) in &hashes {
        if let Some((stem, _)) = path.rsplit_once('.') {
            by_stem.entry(stem).or_default().push(*hash);
        }
    }
    for (id, names) in &shortnames {
        let pictures: HashSet<u64> = names
            .iter()
            .filter_map(|s| atlas.get(s))
            .flatten()
            .filter_map(|p| by_stem.get(p.as_str()))
            .flatten()
            .copied()
            .collect();
        if !pictures.is_empty() {
            side.pictures.insert(id.clone(), pictures);
        }
    }
    apply_texts(&mut side, read_texts(lang));
    side
}

/// A block with its own line in the texts is a block, even if `blocks.json` has it under
/// an older key: `tile.iron_chain.name`, where `blocks.json` still says `chain`.
fn apply_texts(side: &mut Side, texts: Texts) {
    // `tile.acaciaFence.name` is an old key: the block is `acacia_fence`
    let current = texts.names.keys().filter(|k| as_identifier(k) == **k);
    side.ids.extend(current.cloned());
    for id in &side.ids {
        let hints = texts.hints_of(id);
        if !hints.is_empty() {
            side.hints.insert(id.clone(), hints);
        }
    }
    side.families = texts.families;
    side.names = texts.names;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(blocks: &[(&str, Option<&str>, &[u64])]) -> Side {
        let mut s = Side::default();
        for (id, name, pictures) in blocks {
            s.ids.insert(id.to_string());
            if let Some(name) = name {
                s.names.insert(id.to_string(), name.to_string());
            }
            if !pictures.is_empty() {
                s.pictures
                    .insert(id.to_string(), pictures.iter().copied().collect());
            }
        }
        s
    }

    fn verdict_of(t: &BlockTable, java: &str) -> Option<(String, Verdict)> {
        t.for_java(java).map(|p| (p.bedrock.clone(), p.verdict))
    }

    #[test]
    fn two_kinds_of_evidence_prove_one_does_not() {
        let java = side(&[
            ("stone", Some("Stone"), &[1]),        // same id, name and picture
            ("oak_log", None, &[2]),               // same id and picture
            ("birch_log", Some("Birch Log"), &[]), // same id and name
            ("slime_block", Some("Slime Block"), &[3]), // another id, same name and picture
            ("cobweb", Some("Cobweb"), &[]),       // another id, same name, no picture
            ("bare", None, &[]),                   // same id, and nothing else known
            ("copper", Some("Copper"), &[8]),      // same id, and everything else differs
            ("wheat", Some("Wheat Crops"), &[11]), // same id and picture, another name
            ("only_java", Some("Only Java"), &[9]),
        ]);
        let bedrock = side(&[
            ("stone", Some("Stone"), &[1]),
            ("oak_log", None, &[2]),
            ("birch_log", Some("Birch Log"), &[]),
            ("slime", Some("Slime Block"), &[3]),
            ("web", Some("Cobweb"), &[]),
            ("bare", None, &[]),
            ("copper", Some("Something Else"), &[80]),
            ("wheat", Some("Crops"), &[11]),
            ("only_bedrock", Some("Only Bedrock"), &[10]),
        ]);
        let t = build(&java, &bedrock);
        for (j, b, v) in [
            ("stone", "stone", Verdict::Proven),
            ("oak_log", "oak_log", Verdict::Proven),
            ("birch_log", "birch_log", Verdict::Proven),
            ("slime_block", "slime", Verdict::Proven),
            ("cobweb", "web", Verdict::Likely),
            ("bare", "bare", Verdict::Likely),
            ("copper", "copper", Verdict::Doubtful),
            ("wheat", "wheat", Verdict::Likely),
        ] {
            assert_eq!(verdict_of(&t, j), Some((b.to_string(), v)), "{j}");
        }
        assert_eq!(t.java_only, ["only_java"]);
        assert_eq!(t.bedrock_only, ["only_bedrock"]);
        assert_eq!(
            t.for_bedrock("minecraft:slime").unwrap().java,
            "slime_block"
        );
        assert!(
            t.for_java("mymod:stone").is_none(),
            "another namespace is not the game's"
        );
    }

    #[test]
    fn a_picture_alone_never_pairs_and_a_name_must_mean_one_block() {
        // the same picture, as slabs and stairs have with their block: it says nothing
        let java = side(&[
            ("oak_planks", Some("Oak Planks"), &[5]),
            ("oak_stairs", None, &[5]),
            ("twin_a", Some("Twin"), &[]),
            ("twin_b", Some("Twin"), &[]),
            ("light_gray_thing", None, &[6]),
        ]);
        let bedrock = side(&[
            ("oak_planks", Some("Oak Planks"), &[5]),
            ("wooden_stairs", None, &[5]),
            ("twin", Some("Twin"), &[]),
            ("silver_thing", None, &[6]),
        ]);
        let t = build(&java, &bedrock);
        assert!(t.for_java("oak_stairs").is_none());
        assert!(t.for_java("twin_a").is_none());
        assert!(t.for_java("twin_b").is_none());
        assert_eq!(t.java_only.len(), 3);
        // and a picture nothing else has, in either game, is one kind of evidence
        assert_eq!(
            verdict_of(&t, "light_gray_thing"),
            Some(("silver_thing".to_string(), Verdict::Likely))
        );
    }

    #[test]
    fn a_name_is_stronger_than_an_identifier() {
        // as in the games: the same identifiers, on the other block, and the same picture
        let java = side(&[
            ("snow", Some("Snow"), &[1]),
            ("snow_block", Some("Snow Block"), &[1]),
            ("stone_stairs", Some("Stone Stairs"), &[2]),
            ("cobblestone_stairs", Some("Cobblestone Stairs"), &[3]),
        ]);
        let bedrock = side(&[
            ("snow", Some("Snow Block"), &[1]),
            ("snow_layer", Some("Snow"), &[1]),
            ("stone_stairs", Some("Cobblestone Stairs"), &[3]),
            ("normal_stone_stairs", Some("Stone Stairs"), &[2]),
        ]);
        let t = build(&java, &bedrock);
        for (j, b) in [
            ("snow", "snow_layer"),
            ("snow_block", "snow"),
            ("stone_stairs", "normal_stone_stairs"),
            ("cobblestone_stairs", "stone_stairs"),
        ] {
            assert_eq!(
                verdict_of(&t, j),
                Some((b.to_string(), Verdict::Proven)),
                "{j}"
            );
        }
    }

    #[test]
    fn a_family_name_finds_nothing_and_an_old_key_only_confirms() {
        let mut java = side(&[
            ("terracotta", Some("Terracotta"), &[]),
            ("stone_brick_slab", Some("Stone Brick Slab"), &[]),
            ("andesite", Some("Andesite"), &[]),
        ]);
        java.hints.clear();
        let lang: HashMap<String, String> = [
            ("tile.hardened_clay.name", "Terracotta"),
            ("tile.stained_hardened_clay.name", "Terracotta"),
            ("tile.stained_hardened_clay.black.name", "Black Terracotta"),
            ("tile.stone.andesite.name", "Andesite"),
            ("tile.stone_slab3.andesite.name", "Andesite Slab"),
            ("tile.stone_slab.brick.name", "Brick Slab"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let mut bedrock = side(&[("stone_brick_slab", None, &[]), ("andesite", None, &[])]);
        apply_texts(&mut bedrock, read_texts(&lang));
        let t = build(&java, &bedrock);
        // the family has the same name, and does not stop the block that is only that
        assert_eq!(t.for_java("terracotta").unwrap().bedrock, "hardened_clay");
        // one of the names an old key gives confirms it
        assert_eq!(
            verdict_of(&t, "andesite"),
            Some(("andesite".to_string(), Verdict::Proven))
        );
        // "Brick Slab" has the same words, and says nothing against it
        assert_eq!(
            verdict_of(&t, "stone_brick_slab"),
            Some(("stone_brick_slab".to_string(), Verdict::Likely))
        );
    }

    #[test]
    fn what_a_world_saves_instead_of_the_key_is_found_but_never_written() {
        let java = side(&[
            ("grass_block", Some("Grass Block"), &[1]),
            ("sea_lantern", Some("Sea Lantern"), &[2]),
        ]);
        let bedrock = side(&[
            ("grass", Some("Grass Block"), &[1]),
            ("seaLantern", Some("Sea Lantern"), &[2]),
        ]);
        let t = build(&java, &bedrock);
        assert_eq!(
            t.for_bedrock("minecraft:grass_block").unwrap().java,
            "grass_block"
        );
        assert_eq!(
            t.for_bedrock("minecraft:sea_lantern").unwrap().java,
            "sea_lantern"
        );
        assert_eq!(t.for_java("grass_block").unwrap().bedrock, "grass");
        assert!(t.for_bedrock("minecraft:nothing").is_none());
    }

    #[test]
    fn a_picture_does_not_take_a_block_from_its_identifier() {
        // the first in order has the only picture its pair shows; the second, its identifier
        let java = side(&[("potted_roots", None, &[7]), ("roots", None, &[])]);
        let bedrock = side(&[("roots", None, &[7])]);
        let t = build(&java, &bedrock);
        assert_eq!(t.for_java("roots").unwrap().bedrock, "roots");
        assert!(t.for_java("potted_roots").is_none());
        assert_eq!(t.java_only, ["potted_roots"]);
    }

    #[test]
    fn identifiers_from_keys_and_names() {
        assert_eq!(as_identifier("seaLantern"), "sea_lantern");
        assert_eq!(as_identifier("Jack o'Lantern"), "jack_o_lantern");
        assert_eq!(as_identifier("Grass Block"), "grass_block");
        assert_eq!(as_identifier("stone_slab2"), "stone_slab2");
    }

    #[test]
    fn coverage_counts_blocks_not_kinds() {
        let java = side(&[("stone", Some("Stone"), &[1]), ("web2", Some("W"), &[])]);
        let bedrock = side(&[("stone", Some("Stone"), &[1]), ("web", Some("W"), &[])]);
        let t = build(&java, &bedrock);
        let blocks: BTreeMap<String, u64> = [
            ("minecraft:stone".to_string(), 100),
            ("minecraft:web".to_string(), 7),
            ("minecraft:air".to_string(), 1000),
            ("minecraft:nowhere".to_string(), 5),
            ("mymod:thing".to_string(), 3),
        ]
        .into();
        let c = coverage(&t, &blocks, false, &["minecraft:air"]);
        assert_eq!(
            (c.proven, c.likely, c.none, c.other_namespace),
            (100, 7, 5, 3)
        );
        assert_eq!(c.total(), 115);
        assert_eq!(c.missing[0], ("minecraft:nowhere".to_string(), 5));
    }

    /// On both real games when they are here; every trap below was found in them.
    #[test]
    fn the_installed_games() {
        let Some(install) = kebitx_core::vanilla::install_dir() else {
            return;
        };
        let Some(jar) = crate::JavaAssets::discover().and_then(|j| j.jar_in(None)) else {
            return;
        };
        let lang = crate::lang::BedrockLang::from_install(&install);
        let (java, bedrock) = (java_side(&jar), bedrock_side(&install, &lang.en));
        let t = build(&java, &bedrock);
        for (j, b) in [
            ("stone", "stone"),
            ("snow", "snow_layer"),
            ("snow_block", "snow"),
            ("stone_stairs", "normal_stone_stairs"),
            ("cobblestone_stairs", "stone_stairs"),
            ("terracotta", "hardened_clay"),
            ("grass_block", "grass"),
            ("iron_chain", "iron_chain"),
            ("black_glazed_terracotta", "black_glazed_terracotta"),
            ("light_gray_glazed_terracotta", "silver_glazed_terracotta"),
            ("warped_roots", "warped_roots"),
        ] {
            let pair = t.for_java(j).unwrap_or_else(|| panic!("{j} has no pair"));
            assert_eq!(pair.bedrock, b, "{j}");
        }
        // and every pair with two kinds of evidence has them for real
        for p in t.pairs.iter().filter(|p| p.verdict == Verdict::Proven) {
            let kinds = [p.same_id, p.same_name, p.same_picture];
            assert!(kinds.iter().filter(|k| **k).count() >= 2, "{p:?}");
        }
        // what worlds save and the game's keys do not say
        for world_id in ["grass_block", "sea_lantern", "iron_chain"] {
            assert!(t.for_bedrock(world_id).is_some(), "{world_id}");
        }
        assert!(t.for_java("potted_warped_roots").is_none());
        // the same answer every time: a texture both as .png and .tga once made it change
        let again = build(&java_side(&jar), &bedrock_side(&install, &lang.en));
        assert_eq!(again.pairs, t.pairs);
    }
}

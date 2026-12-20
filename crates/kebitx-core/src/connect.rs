//! An add-on as one thing: what its behavior pack says, and what its resource pack has for it.
//!
//! An add-on is usually two packs. Each can be right by itself and the two together wrong: an
//! entity that nobody draws, an item whose icon is in no list, a block that shows a texture its
//! partner does not name. Those are found here, by going from each pack to the other.
//!
//! - **Who is together**: the packs given and, when there is only one, those near it that it needs
//!   or that need it, by the `uuid` in their manifests.
//! - **What is judged**: an entity, item or block by what its own file says. A name that the game
//!   has too is right. Something is said to have nobody behind it only in a namespace a pack here
//!   defines things in: in another, whoever defines it may not be here.
//! - **When**: only with both halves at hand. A pack alone is asked for nothing.

use crate::behavior::packs_near;
use crate::filesystem::json_files;
use crate::json::{self, Json};
use crate::manifest::{Dependency, Pack, PackKind};
use crate::par::par_map;
use crate::vanilla::files::read_one;
use crate::vanilla::{install_dir, VanillaCatalog};
use std::collections::{BTreeSet, HashSet};

/// What does not reach from one pack to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Loose {
    /// An entity no resource pack draws.
    EntityNotDrawn,
    /// The same, of one its author says is not to be spawned: it may well be a helper nobody sees.
    HiddenEntity,
    /// An item whose icon no item atlas names.
    Icon,
    /// A block that shows a texture no terrain atlas names.
    BlockTexture,
    /// A block with the shape of a model nobody has.
    BlockModel,
    /// A block that says nothing of how it looks, nor does any `blocks.json`.
    BlockNotDrawn,
    /// Something drawn, for an entity nobody defines.
    EntityNotThere,
    /// The pack it needs is here in an older version.
    OldPartner,
}

impl Loose {
    /// It does nothing, and nothing is seen wrong.
    pub fn is_info(self) -> bool {
        matches!(self, Loose::EntityNotThere | Loose::HiddenEntity)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LooseEnd {
    pub kind: Loose,
    /// The file that says it: its pack and the path in it.
    pub file: String,
    /// The entity, item or block.
    pub owner: String,
    /// What it asks for.
    pub wants: String,
}

#[derive(Debug, Default)]
pub struct Connections {
    /// The packs that were looked at together.
    pub packs: Vec<String>,
    /// How many things went from one to another and were there.
    pub joined: usize,
    /// Packs a manifest asks for that are nowhere near.
    pub away: usize,
    pub loose: Vec<LooseEnd>,
}

impl Connections {
    /// Are both halves here?
    pub fn is_whole(&self) -> bool {
        self.packs.len() > 1
    }
}

fn needs(p: &Pack) -> impl Iterator<Item = &String> {
    p.manifest.dependencies.iter().filter_map(|d| match d {
        Dependency::Pack { uuid } => Some(uuid),
        Dependency::Module { .. } => None,
    })
}

/// These packs and, if it is one alone, those near it that it goes with; and how many it asks for
/// that are not there.
pub fn together(packs: &[Pack]) -> (Vec<Pack>, usize) {
    let mut out = packs.to_vec();
    if let [one] = packs {
        let mut near = packs_near(&one.root);
        // a copy of itself elsewhere is not its partner
        near.retain(|p| p.manifest.uuid != one.manifest.uuid && !p.manifest.uuid.is_empty());
        let mut at = 0;
        while at < out.len() {
            let now = out[at].clone();
            at += 1;
            let goes_with = |p: &Pack| {
                needs(&now).any(|u| *u == p.manifest.uuid)
                    || needs(p).any(|u| *u == now.manifest.uuid)
            };
            let (with, rest): (Vec<Pack>, Vec<Pack>) = near.into_iter().partition(goes_with);
            near = rest;
            for p in with {
                // of two with one id, the first: the game has one of them too
                if !out.iter().any(|o| o.manifest.uuid == p.manifest.uuid) {
                    out.push(p);
                }
            }
        }
    }
    let have: HashSet<&String> = out.iter().map(|p| &p.manifest.uuid).collect();
    let asked: BTreeSet<&String> = out.iter().flat_map(needs).collect();
    let away = asked.iter().filter(|u| !have.contains(**u)).count();
    (out, away)
}

/// A JSON file of a pack, read.
struct Read {
    file: String,
    root: Json,
}

fn read_in(p: &Pack, folder: &str) -> Vec<Read> {
    let files = json_files(&p.root.join(folder));
    par_map(&files, |f| read(p, f))
        .into_iter()
        .flatten()
        .collect()
}

fn read(p: &Pack, f: &std::path::Path) -> Option<Read> {
    let text = crate::snapshot::read_to_string(f).ok()?;
    let rel = f.strip_prefix(&p.root).unwrap_or(f).to_string_lossy();
    Some(Read {
        file: format!("{}/{}", p.folder, rel.replace('\\', "/")),
        root: json::parse(&text).ok()?,
    })
}

fn identifier<'a>(root: &'a Json, top: &str) -> Option<&'a str> {
    let about = root.get(top)?.get("description")?;
    about.get("identifier")?.as_str()
}

/// The names an atlas gives its textures, as the packs and, when it is asked for, the game say them.
struct Atlas {
    rel: &'static str,
    ours: HashSet<String>,
    game: std::sync::OnceLock<Option<HashSet<String>>>,
}

impl Atlas {
    fn of(packs: &[&Pack], rel: &'static str) -> Atlas {
        let all = packs.iter().filter_map(|p| read(p, &p.root.join(rel)));
        Atlas {
            rel,
            ours: all.flat_map(|r| names(&r.root)).collect(),
            game: std::sync::OnceLock::new(),
        }
    }

    /// `None`: the game is not here to ask, and it may well have it.
    fn has(&self, name: &str) -> Option<bool> {
        if self.ours.contains(name) {
            return Some(true);
        }
        let game = self.game.get_or_init(|| {
            let bytes = read_one(&install_dir()?, self.rel)?;
            let root = json::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
            Some(names(&root).into_iter().collect())
        });
        game.as_ref().map(|g| g.contains(name))
    }
}

fn names(atlas: &Json) -> Vec<String> {
    let data = atlas.get("texture_data").and_then(Json::as_object);
    data.into_iter().flat_map(|d| d.keys().cloned()).collect()
}

/// The names of textures in a value: a text, or an object of them.
fn textures_in(v: &Json, out: &mut Vec<String>) {
    match v {
        Json::Str(s) => out.push(s.clone()),
        Json::Obj(m) => m.values().for_each(|v| textures_in(v, out)),
        _ => {}
    }
}

/// An item's icon, in each of the ways there have been to write it.
fn icons(item: &Json) -> Vec<String> {
    let mut out = Vec::new();
    let Some(icon) = item.get("components").and_then(|c| c.get("minecraft:icon")) else {
        return out;
    };
    match icon.get("textures").or_else(|| icon.get("texture")) {
        Some(v) => textures_in(v, &mut out),
        None => out.extend(icon.as_str().map(str::to_string)),
    }
    out
}

/// What a block says of how it looks, permutations included: its models and its textures.
#[derive(Default)]
struct Looks {
    models: Vec<String>,
    textures: Vec<String>,
}

impl Looks {
    fn of(block: &Json) -> Looks {
        let mut out = Looks::default();
        let more = block.get("permutations").and_then(Json::as_array);
        let more = more
            .into_iter()
            .flatten()
            .filter_map(|p| p.get("components"));
        for components in block.get("components").into_iter().chain(more) {
            out.add(components);
            if let Some(held) = components.get("minecraft:item_visual") {
                let of = |key: &str| {
                    held.get(key)
                        .or_else(|| held.get(&format!("minecraft:{key}")))
                };
                out.model(of("geometry"));
                out.materials(of("material_instances"));
            }
        }
        out
    }

    fn add(&mut self, components: &Json) {
        self.model(components.get("minecraft:geometry"));
        self.materials(components.get("minecraft:material_instances"));
    }

    fn model(&mut self, v: Option<&Json>) {
        let id = v.and_then(|v| v.as_str().or_else(|| v.get("identifier")?.as_str()));
        self.models.extend(id.map(str::to_string));
    }

    fn materials(&mut self, v: Option<&Json>) {
        for m in v
            .and_then(Json::as_object)
            .into_iter()
            .flat_map(|m| m.values())
        {
            let texture = m.get("texture").and_then(Json::as_str);
            self.textures.extend(texture.map(str::to_string));
        }
    }
}

/// Goes from each pack to the others.
pub fn check(packs: &[Pack], catalog: &VanillaCatalog) -> Connections {
    let (packs, away) = together(packs);
    let of = |kind: PackKind| -> Vec<&Pack> {
        packs.iter().filter(|p| p.manifest.kind == kind).collect()
    };
    let (bps, rps) = (of(PackKind::Data), of(PackKind::Resources));
    let mut out = Connections {
        packs: packs.iter().map(|p| p.folder.clone()).collect(),
        away,
        ..Connections::default()
    };
    old_partners(&packs, &mut out);
    if bps.is_empty() || rps.is_empty() {
        return out;
    }
    let lists = |packs: &[&Pack], folder: &str| -> Vec<Read> {
        packs.iter().flat_map(|p| read_in(p, folder)).collect()
    };
    let entities = lists(&bps, "entities");
    let items = lists(&bps, "items");
    let blocks = lists(&bps, "blocks");
    let drawn = lists(&rps, "entity");

    let lower = |id: &str| id.to_ascii_lowercase();
    let mut spaces: HashSet<String> = HashSet::new();
    for (list, top) in [
        (&entities, "minecraft:entity"),
        (&items, "minecraft:item"),
        (&blocks, "minecraft:block"),
    ] {
        let ids = list.iter().filter_map(|r| identifier(&r.root, top));
        spaces.extend(ids.filter_map(|id| Some(lower(id.split_once(':')?.0))));
    }
    spaces.remove("minecraft");
    let ours = |id: &str| {
        id.split_once(':')
            .is_some_and(|(s, _)| spaces.contains(&lower(s)))
    };

    // ---- entities, and who draws them
    let client = "minecraft:client_entity";
    let seen: HashSet<String> = drawn
        .iter()
        .filter_map(|r| identifier(&r.root, client).map(lower))
        .collect();
    let there: HashSet<String> = entities
        .iter()
        .filter_map(|r| identifier(&r.root, "minecraft:entity").map(lower))
        .collect();
    for r in &entities {
        let Some(id) = identifier(&r.root, "minecraft:entity").filter(|id| ours(id)) else {
            continue;
        };
        if seen.contains(&lower(id)) {
            out.joined += 1;
        } else {
            let about = r
                .root
                .get("minecraft:entity")
                .and_then(|e| e.get("description"));
            let spawns = about.and_then(|a| a.get("is_spawnable")) != Some(&Json::Bool(false));
            let kind = if spawns {
                Loose::EntityNotDrawn
            } else {
                Loose::HiddenEntity
            };
            out.add(kind, r, id, client);
        }
    }
    for r in &drawn {
        let id = identifier(&r.root, client).filter(|id| ours(id));
        if let Some(id) = id.filter(|id| !there.contains(&lower(id))) {
            out.add(Loose::EntityNotThere, r, id, "minecraft:entity");
        }
    }

    // ---- items and their icons
    let atlas = Atlas::of(&rps, "textures/item_texture.json");
    for r in &items {
        let (Some(id), Some(item)) = (
            identifier(&r.root, "minecraft:item"),
            r.root.get("minecraft:item"),
        ) else {
            continue;
        };
        for icon in icons(item) {
            out.judge(atlas.has(&icon), Loose::Icon, r, id, &icon);
        }
    }

    // ---- blocks, their models and their textures
    let atlas = Atlas::of(&rps, "textures/terrain_texture.json");
    let models: HashSet<String> = lists(&rps, "models")
        .iter()
        .flat_map(|r| crate::parser::model::parse_models(&r.root))
        .map(|m| lower(&m.identifier))
        .collect();
    let mut listed: HashSet<String> = HashSet::new();
    for p in &rps {
        let Some(r) = read(p, &p.root.join("blocks.json")) else {
            continue;
        };
        for (id, block) in r.root.as_object().into_iter().flatten() {
            listed.insert(lower(id));
            let mut names = Vec::new();
            for key in ["textures", "carried_textures"] {
                block
                    .get(key)
                    .into_iter()
                    .for_each(|v| textures_in(v, &mut names));
            }
            for name in names {
                out.judge(atlas.has(&name), Loose::BlockTexture, &r, id, &name);
            }
        }
    }
    for r in &blocks {
        let (Some(id), Some(block)) = (
            identifier(&r.root, "minecraft:block"),
            r.root.get("minecraft:block"),
        ) else {
            continue;
        };
        let looks = Looks::of(block);
        for texture in &looks.textures {
            out.judge(atlas.has(texture), Loose::BlockTexture, r, id, texture);
        }
        for model in &looks.models {
            // the game's own shapes are in no file
            let known = models.contains(&lower(model)) || model.starts_with("minecraft:");
            let known = known || catalog.has_geometry(model);
            let sure = known || !catalog.is_empty();
            out.judge(sure.then_some(known), Loose::BlockModel, r, id, model);
        }
        let name = lower(id);
        let short = name.split_once(':').map_or(name.as_str(), |(_, n)| n);
        let said = !looks.textures.is_empty() || listed.contains(&name) || listed.contains(short);
        if !said && ours(id) {
            out.add(Loose::BlockNotDrawn, r, id, "blocks.json");
        }
    }
    out.loose.sort();
    out.loose.dedup();
    out
}

impl Connections {
    fn add(&mut self, kind: Loose, r: &Read, owner: &str, wants: &str) {
        self.loose.push(LooseEnd {
            kind,
            file: r.file.clone(),
            owner: owner.to_string(),
            wants: wants.to_string(),
        });
    }

    /// `None`: there is no way to know.
    fn judge(&mut self, there: Option<bool>, kind: Loose, r: &Read, owner: &str, wants: &str) {
        match there {
            Some(true) => self.joined += 1,
            Some(false) => self.add(kind, r, owner, wants),
            None => {}
        }
    }
}

/// A pack that asks for a newer version of another than the one here: the game does not accept it.
fn old_partners(packs: &[Pack], out: &mut Connections) {
    let version = |v: Option<&Json>| v.and_then(crate::manifest::version);
    let manifest = |p: &Pack| read(p, &p.root.join("manifest.json"));
    let read: Vec<Option<Read>> = packs.iter().map(manifest).collect();
    for r in read.iter().flatten() {
        let asked = r.root.get("dependencies").and_then(Json::as_array);
        for d in asked.into_iter().flatten() {
            let id = d.get("uuid").and_then(Json::as_str).map(str::trim);
            let partner = packs
                .iter()
                .zip(&read)
                .find(|(p, _)| id.is_some_and(|id| id.eq_ignore_ascii_case(&p.manifest.uuid)));
            let Some((partner, Some(theirs))) = partner else {
                continue;
            };
            let is = version(theirs.root.get("header").and_then(|h| h.get("version")));
            match (version(d.get("version")), is) {
                (Some(asks), Some(is)) if asks > is => {
                    let text = |v: [u32; 3]| v.map(|n| n.to_string()).join(".");
                    let wants = format!("{} {} < {}", partner.folder, text(is), text(asks));
                    let owner = r.file.split('/').next().unwrap_or_default().to_string();
                    out.add(Loose::OldPartner, r, &owner, &wants);
                }
                (Some(_), Some(_)) => out.joined += 1,
                _ => {}
            }
        }
    }
}

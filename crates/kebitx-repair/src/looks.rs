//! Repairs of what is seen: models in 3D and the images they wear.
//!
//! Each one is worked out in memory and checked there before it is offered: the same check that
//! found the defect, over the repaired file, must find it no more. What cannot be repaired with
//! certainty is not offered, and the finding still says what to do by hand.
//!
//! - **Faces that fight**: the smaller goes 0.01 in front, with `inflate`.
//! - **Faces past their image**: they end where it does. Not when half of one or more is outside.
//! - **Stretched**: the model says the size its image has, if every face is inside it.
//! - **Cubes inside out**: the same box, with its size written forwards.
//! - **Flipbooks**: the frames that are not there are taken out.
//! - **Materials nobody has**: the game's own that draws what the image has: nothing seen through,
//!   holes, or glass.
//! - **Images that are not what their name says, and huge icons**: written again as a PNG.

use crate::plan::Change;
use kebitx_core::analyze::{analyze_packs, resource_packs_in};
use kebitx_core::codec::png::{self, Rgba};
use kebitx_core::filesystem::{asset_stem, discover_entities};
use kebitx_core::graphics::{self, canvas_holds, GraphicsIssue};
use kebitx_core::i18n::tf;
use kebitx_core::json::{self, locate, Json, Step};
use kebitx_core::manifest::{pack_at, packs_in, Pack, PackKind};
use kebitx_core::mesh::{side_turns, side_uv, Side, SIDES};
use kebitx_core::optimize::{self, OptIssue, ICON_MAX_SIDE};
use kebitx_core::parser::model::{parse_models, Cube, ModelDef};
use kebitx_core::pixels;
use kebitx_core::report::Issue;
use kebitx_core::vanilla::VanillaCatalog;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How far in front a face is put: enough to be told apart, too little to be seen.
const A_LITTLE: f64 = 0.01;
/// Of faces that fight, how many may be one over another.
const MOST_LAYERS: usize = 12;

/// Something seen that can be repaired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repair {
    /// What it is about, the same each time: see [`key_of`].
    pub key: String,
    /// What is done, in the language in use.
    pub what: String,
    pub files: Vec<PathBuf>,
}

/// The repairs there are, and what the files they touch would hold.
#[derive(Debug, Default)]
pub struct Looks {
    pub repairs: Vec<Repair>,
    pub files: BTreeMap<PathBuf, Vec<u8>>,
}

impl Looks {
    pub fn changes(&self) -> Vec<Change> {
        let reason = |file: &PathBuf| {
            let about = self.repairs.iter().filter(|r| r.files.contains(file));
            about
                .map(|r| r.what.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        };
        let change = |(file, new): (&PathBuf, &Vec<u8>)| {
            Some(Change::Rewrite {
                file: file.clone(),
                old: std::fs::read(file).ok()?,
                new: new.clone(),
                reason: reason(file),
            })
        };
        self.files.iter().filter_map(change).collect()
    }
}

/// What a visual finding is called among the repairs: its kind, its file and what is wrong in it.
pub fn key_of(i: &GraphicsIssue) -> Option<String> {
    let (kind, file, what) = match i {
        GraphicsIssue::FightingFaces { file, geometry, .. } => ("fight", file, geometry),
        GraphicsIssue::UvOutside { file, geometry, .. } => ("outside", file, geometry),
        GraphicsIssue::InvertedCubes { file, geometry, .. } => ("inverted", file, geometry),
        GraphicsIssue::Stretched {
            texture, geometry, ..
        } => ("stretched", texture, geometry),
        GraphicsIssue::FlipbookFrames { texture, .. } => ("frames", texture, texture),
        _ => return None,
    };
    Some(format!("{kind}:{file}:{what}"))
}

/// The same, of what makes a pack heavy or odd.
pub fn key_of_size(i: &OptIssue) -> Option<String> {
    match i {
        OptIssue::BigIcon { pack, .. } => Some(format!("icon:{pack}:")),
        OptIssue::MislabelledImage { pack, path, .. } => Some(format!("image:{pack}/{path}:")),
        _ => None,
    }
}

/// The same, of something that is missing.
pub fn key_of_issue(i: &Issue) -> Option<String> {
    match i {
        Issue::Missing {
            kind: "material",
            reference,
            ..
        } => Some(format!("material::{reference}")),
        _ => None,
    }
}

/// The packs the same way the analysis sees them.
fn packs_of(root: &Path) -> Vec<Pack> {
    let packs = packs_in(root);
    if packs.is_empty() {
        vec![pack_at(root)]
    } else {
        packs
    }
}

/// What can be repaired of what is seen in a pack or a world; with `only`, of those keys.
pub fn looks(root: &Path, catalog: &VanillaCatalog, only: Option<&[String]>) -> Looks {
    let packs = packs_of(root);
    let mut roots = resource_packs_in(root);
    if roots.is_empty() {
        roots.push(root.to_path_buf());
    }
    let missing: Vec<Issue> = analyze_packs(&roots, catalog)
        .into_iter()
        .flat_map(|(_, r)| r.issues)
        .collect();
    let found = Found {
        drawn: &graphics::check(&packs, catalog).issues,
        heavy: &optimize::run(&packs).issues,
        missing: &missing,
    };
    of_findings(root, &packs, catalog, &found, only)
}

/// What the analysis found.
pub struct Found<'a> {
    pub drawn: &'a [GraphicsIssue],
    pub heavy: &'a [OptIssue],
    pub missing: &'a [Issue],
}

/// The same, of findings already at hand.
pub fn of_findings(
    root: &Path,
    packs: &[Pack],
    catalog: &VanillaCatalog,
    found: &Found,
    only: Option<&[String]>,
) -> Looks {
    let mut work = Work {
        root: plain_root(root),
        packs,
        catalog,
        textures: None,
        out: Looks::default(),
    };
    let mut done: HashSet<String> = HashSet::new();
    let mut wanted = |key: Option<String>| {
        key.filter(|k| only.is_none_or(|o| o.contains(k)) && done.insert(k.clone()))
    };
    for i in found.drawn {
        if let Some(key) = wanted(key_of(i)) {
            work.drawn(i, key);
        }
    }
    for i in found.heavy {
        if let Some(key) = wanted(key_of_size(i)) {
            work.heavy(i, key);
        }
    }
    for i in found.missing {
        if let (Issue::Missing { reference, .. }, Some(key)) = (i, wanted(key_of_issue(i))) {
            work.material(reference, key);
        }
    }
    work.out
}

fn plain_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).map_or_else(|_| root.to_path_buf(), crate::apply::plain)
}

/// Every texture each model is drawn with, and the images there are.
type Worn = (HashMap<String, Vec<String>>, HashMap<String, PathBuf>);

struct Work<'a> {
    root: PathBuf,
    packs: &'a [Pack],
    catalog: &'a VanillaCatalog,
    textures: Option<Worn>,
    out: Looks,
}

impl<'a> Work<'a> {
    fn resources(&self) -> Vec<&'a Pack> {
        let is_one = |p: &&Pack| p.manifest.kind == PackKind::Resources;
        self.packs.iter().filter(is_one).collect()
    }

    /// What a file holds by now, as text, and whether it began with a mark of its encoding.
    fn text(&self, file: &Path) -> Option<(bool, String)> {
        let bytes = match self.out.files.get(file) {
            Some(b) => b.clone(),
            None => std::fs::read(file).ok()?,
        };
        let text = String::from_utf8(bytes).ok()?;
        Some(match text.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest.to_string()),
            None => (false, text),
        })
    }

    /// Is this file of what is being repaired? A world may use packs kept elsewhere.
    fn ours(&self, file: &Path) -> bool {
        std::fs::canonicalize(file).is_ok_and(|f| crate::apply::plain(f).starts_with(&self.root))
    }

    fn keep(&mut self, key: &str, what: String, file: &Path, bytes: Vec<u8>) {
        if !self.ours(file) {
            return;
        }
        let file = file.to_path_buf();
        self.out.files.insert(file.clone(), bytes);
        match self.out.repairs.iter_mut().find(|r| r.key == key) {
            Some(r) if !r.files.contains(&file) => r.files.push(file),
            Some(_) => {}
            None => self.out.repairs.push(Repair {
                key: key.to_string(),
                what,
                files: vec![file],
            }),
        }
    }

    fn keep_text(&mut self, key: &str, what: String, file: &Path, mark: bool, text: String) {
        let text = if mark {
            format!("\u{feff}{text}")
        } else {
            text
        };
        self.keep(key, what, file, text.into_bytes());
    }

    /// Changes a model's file and keeps it, if there was a way.
    fn model(
        &mut self,
        (key, what): (&str, String),
        file: &Path,
        geometry: &str,
        by: impl Fn(&Written) -> Option<String>,
    ) {
        let Some((mark, text)) = self.text(file) else {
            return;
        };
        let Some(was) = Written::read(&text, geometry) else {
            return;
        };
        let Some(new) = by(&was).filter(|new| *new != text) else {
            return;
        };
        // it is still the same model, bone by bone and cube by cube
        let shape = |m: &ModelDef| -> Vec<(String, usize)> {
            let bones = m.bones.iter();
            bones.map(|b| (b.name.clone(), b.cubes.len())).collect()
        };
        let is = Written::read(&new, geometry);
        if is.is_some_and(|is| shape(&is.model) == shape(&was.model)) {
            self.keep_text(key, what, file, mark, new);
        }
    }

    fn drawn(&mut self, i: &GraphicsIssue, key: String) {
        match i {
            GraphicsIssue::FightingFaces {
                geometry,
                model,
                picture,
                ..
            } => {
                let Ok(Some(picture)) = pixels::load(picture) else {
                    return;
                };
                let what = tf(
                    "{0}: of the faces that fight, the smaller goes 0.01 in front",
                    &[geometry],
                );
                self.model((&key, what), model, geometry, |w| apart(w, &picture));
            }
            GraphicsIssue::UvOutside {
                geometry,
                model,
                which,
                ..
            } => {
                let what = tf("{0}: its faces end where the image does", &[geometry]);
                self.model((&key, what), model, geometry, |w| inside(w, which));
            }
            GraphicsIssue::InvertedCubes {
                geometry,
                model,
                which,
                ..
            } => {
                let what = tf("{0}: its inverted cubes, the right way round", &[geometry]);
                self.model((&key, what), model, geometry, |w| forwards(w, which));
            }
            GraphicsIssue::Stretched {
                geometry, model, ..
            } => {
                let Some((size, pictures)) = self.pictures_of(geometry) else {
                    return;
                };
                let Some((_, text)) = self.text(model) else {
                    return;
                };
                let canvas =
                    Written::read(&text, geometry).and_then(|w| fitting(&w.model, size, &pictures));
                let Some(canvas) = canvas else { return };
                let what = tf(
                    "{0}: says the size its image has, {1} × {2}",
                    &[geometry, &canvas[0], &canvas[1]],
                );
                self.model((&key, what), model, geometry, |w| w.with_canvas(canvas));
            }
            GraphicsIssue::FlipbookFrames { texture, there, .. } => {
                self.frames(texture, *there, &key)
            }
            _ => {}
        }
    }

    /// The size of every image a model wears, when all have one, and the images.
    fn pictures_of(&mut self, geometry: &str) -> Option<([u32; 2], Vec<Rgba>)> {
        let (packs, catalog, rps) = (self.packs, self.catalog, self.resources());
        let (textures, images) = self.textures.get_or_insert_with(|| {
            (
                graphics::pairs_in(packs, catalog).all_textures(),
                graphics::images_of(&rps),
            )
        });
        let mut out = Vec::new();
        for t in textures.get(&geometry.to_ascii_lowercase())? {
            out.push(pixels::load(images.get(&asset_stem(t))?).ok()??);
        }
        let size = out.first().map(|p| [p.width, p.height])?;
        let alike = out.iter().all(|p| [p.width, p.height] == size);
        alike.then_some((size, out))
    }

    fn frames(&mut self, texture: &str, there: u64, key: &str) {
        for p in self.packs {
            let file = p.root.join("textures/flipbook_textures.json");
            let Some((mark, mut text)) = self.text(&file) else {
                continue;
            };
            let root = json::parse(&text).ok();
            let all = root.as_ref().and_then(Json::as_array);
            let mut changed = false;
            // from the last: what is before it stays where it was
            for (n, entry) in all
                .into_iter()
                .flatten()
                .enumerate()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                if entry.get("flipbook_texture").and_then(Json::as_str) != Some(texture) {
                    continue;
                }
                let is_there =
                    |f: &&Json| matches!(f, Json::Num(n) if *n >= 0.0 && (*n as u64) < there);
                let frames = entry.get("frames").and_then(Json::as_array);
                let good: Vec<String> = frames
                    .into_iter()
                    .flatten()
                    .filter(is_there)
                    .map(json::to_string)
                    .collect();
                let at = locate(&text, &[n.into(), "frames".into()]);
                if let (Some(at), false) = (at, good.is_empty()) {
                    text.replace_range(at, &format!("[{}]", good.join(", ")));
                    changed = true;
                }
            }
            if changed && json::parse(&text).is_ok() {
                let what = tf(
                    "{0}: only the {1} frames its image has",
                    &[&texture, &there],
                );
                self.keep_text(key, what, &file, mark, text);
            }
        }
    }

    fn heavy(&mut self, i: &OptIssue, key: String) {
        let place = |pack: &str, rel: &str| {
            let of = self.packs.iter().find(|p| p.folder == pack);
            of.map(|p| p.root.join(rel))
        };
        let (file, small) = match i {
            OptIssue::BigIcon { pack, .. } => (place(pack, "pack_icon.png"), true),
            OptIssue::MislabelledImage { pack, path, .. }
                if path.to_ascii_lowercase().ends_with(".png") =>
            {
                (place(pack, path), false)
            }
            _ => return,
        };
        let Some(file) = file else { return };
        let bytes = std::fs::read(&file).ok();
        let Some(image) = bytes.and_then(|b| pixels::from_bytes(&b)) else {
            return;
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let (image, what) = if small {
            let Some(less) = shrunk(&image, ICON_MAX_SIDE) else {
                return;
            };
            let what = tf(
                "{0}: {1} × {2}, all the game shows of it",
                &[&name, &less.width, &less.height],
            );
            (less, what)
        } else {
            let what = tf("{0}: the same image, as the PNG its name says", &[&name]);
            (image, what)
        };
        let bytes = png::encode(&image);
        if png::decode(&bytes).is_ok_and(|back| back.pixels == image.pixels) {
            self.keep(&key, what, &file, bytes);
        }
    }

    /// A material neither the packs nor the game have, in every entity that asks for it.
    fn material(&mut self, wanted: &str, key: String) {
        let rps = self.resources();
        let images = graphics::images_of(&rps);
        for file in rps.iter().flat_map(|p| discover_entities(&p.root)) {
            let Some((mark, text)) = self.text(&file) else {
                continue;
            };
            if let Some((new, material)) = with_material(&text, wanted, &images, self.catalog) {
                let what = tf(
                    "{0}: {1} instead, the game's material that suits its image",
                    &[&wanted, &material],
                );
                self.keep_text(&key, what, &file, mark, new);
            }
        }
    }
}

/// An entity's text with a material of the game in place of `wanted`, and which.
fn with_material(
    text: &str,
    wanted: &str,
    images: &HashMap<String, PathBuf>,
    catalog: &VanillaCatalog,
) -> Option<(String, &'static str)> {
    let root = json::parse(text).ok()?;
    let about = root.get("minecraft:client_entity")?.get("description")?;
    let textures = about.get("textures").and_then(Json::as_object)?;
    let mut edits = Vec::new();
    let mut chosen = None;
    for (slot, name) in about.get("materials")?.as_object()? {
        if name.as_str() != Some(wanted) {
            continue;
        }
        // the texture of the same name; or the only one there is
        let only = textures.values().next().filter(|_| textures.len() == 1);
        let texture = textures.get(slot).or(only)?.as_str()?;
        let image = pixels::load(images.get(&asset_stem(texture))?).ok()??;
        let material = drawn_by(&image);
        if !catalog.has_material(material) {
            return None;
        }
        let way: [Step; 4] = [
            "minecraft:client_entity".into(),
            "description".into(),
            "materials".into(),
            Step::Key(slot.clone()),
        ];
        edits.push((locate(text, &way)?, format!("\"{material}\"")));
        chosen = Some(material);
    }
    Some((replaced(text, edits)?, chosen?))
}

/// The game's material for an image: with glass in it, with holes, or with neither.
fn drawn_by(p: &Rgba) -> &'static str {
    let alphas = || p.pixels.iter().skip(3).step_by(4);
    let glass = alphas().filter(|a| (1..255).contains(*a)).count();
    if glass * 50 > alphas().count() {
        "entity_alphablend"
    } else if alphas().any(|a| *a < 255) {
        "entity_alphatest"
    } else {
        "entity"
    }
}

/// An image no larger than `most` a side, each pixel the mean of those it stands for.
fn shrunk(p: &Rgba, most: u32) -> Option<Rgba> {
    let long = p.width.max(p.height);
    if long <= most {
        return None;
    }
    let part = |v: u32, by: u32, of: u32| (u64::from(v) * u64::from(by) / u64::from(of)) as u32;
    let side = |v: u32| part(v, most, long).max(1);
    let mut out = Rgba::new(side(p.width), side(p.height));
    let (w, h) = (out.width, out.height);
    // the pixels one of the new ones stands for
    let range = |i: u32, of: u32, to: u32| {
        let from = part(i, of, to);
        from..part(i + 1, of, to).max(from + 1)
    };
    for (i, to) in out.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let (mut sum, mut n) = ([0u64; 4], 0);
        for v in range(y, p.height, h) {
            for u in range(x, p.width, w) {
                let c = p.pixel(u, v).map(u64::from);
                // what is transparent has no colour to give
                for (s, c) in sum
                    .iter_mut()
                    .zip([c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]])
                {
                    *s += c;
                }
                n += 1;
            }
        }
        let all = sum[3].max(1);
        let mean = |v: u64, of: u64| ((v + of / 2) / of) as u8;
        *to = [
            mean(sum[0], all),
            mean(sum[1], all),
            mean(sum[2], all),
            mean(sum[3], n),
        ];
    }
    Some(out)
}

/// A model and the text it is written in.
struct Written<'a> {
    text: &'a str,
    model: ModelDef,
    /// The way to it, and whether it is in the format of 1.12 and later.
    at: Vec<Step>,
    new: bool,
    /// The way to each of its cubes, in the order they are counted.
    cubes: Vec<Vec<Step>>,
}

impl<'a> Written<'a> {
    /// `None` too when the file has two of that name: which is meant is not known.
    fn read(text: &'a str, geometry: &str) -> Option<Written<'a>> {
        let root = json::parse(text).ok()?;
        let is_it = |id: &str| id.trim().eq_ignore_ascii_case(geometry);
        let mut all = parse_models(&root)
            .into_iter()
            .filter(|m| is_it(&m.identifier));
        let (model, None) = (all.next()?, all.next()) else {
            return None;
        };
        let list = root.get("minecraft:geometry").and_then(Json::as_array);
        let modern = list.into_iter().flatten().enumerate().find(|(_, g)| {
            let id = g.get("description").and_then(|d| d.get("identifier"));
            id.and_then(Json::as_str).is_some_and(is_it)
        });
        let (at, place): (Vec<Step>, &Json) = match modern {
            Some((i, place)) => (vec!["minecraft:geometry".into(), i.into()], place),
            None => {
                let name = |key: &str| key.split(':').next().is_some_and(is_it);
                let (key, place) = root.as_object()?.iter().find(|(k, _)| name(k))?;
                (vec![Step::Key(key.clone())], place)
            }
        };
        // counted as `parse_models` does: what it leaves out has no number
        let each = |v: &'_ Json, key: &str| -> Vec<(usize, Json)> {
            let list = v.get(key).and_then(Json::as_array);
            list.into_iter().flatten().cloned().enumerate().collect()
        };
        let mut cubes = Vec::new();
        for (b, bone) in each(place, "bones") {
            if bone.get("name").and_then(Json::as_str).is_none() {
                continue;
            }
            for (c, cube) in each(&bone, "cubes") {
                let size = cube.get("size").and_then(Json::as_array);
                let is_number = |n: &Json| matches!(n, Json::Num(n) if n.is_finite());
                if size.is_some_and(|s| s.len() == 3 && s.iter().all(is_number)) {
                    let more: [Step; 4] = ["bones".into(), b.into(), "cubes".into(), c.into()];
                    cubes.push([at.as_slice(), &more].concat());
                }
            }
        }
        let counted: usize = model.bones.iter().map(|b| b.cubes.len()).sum();
        (counted == cubes.len()).then_some(Written {
            text,
            model,
            at,
            new: modern.is_some(),
            cubes,
        })
    }

    fn cube(&self, number: usize) -> Option<&Cube> {
        self.model.bones.iter().flat_map(|b| &b.cubes).nth(number)
    }

    /// With those values in those cubes, whether they were written or not.
    fn with(&self, values: &[(usize, &str, String)]) -> Option<String> {
        let mut edits = Vec::new();
        for (number, key, value) in values {
            let way = self.cubes.get(*number)?;
            let to = |key: &str| [way.as_slice(), &[Step::from(key)]].concat();
            edits.push(match locate(self.text, &to(key)) {
                Some(at) => (at, value.clone()),
                None => {
                    let end = locate(self.text, &to("size"))?.end;
                    (end..end, format!(", \"{key}\": {value}"))
                }
            });
        }
        replaced(self.text, edits)
    }

    fn with_canvas(&self, size: [f64; 2]) -> Option<String> {
        let names: [&[&str]; 2] = if self.new {
            [
                &["description", "texture_width"],
                &["description", "texture_height"],
            ]
        } else {
            [&["texturewidth"], &["textureheight"]]
        };
        let mut edits = Vec::new();
        for (name, v) in names.into_iter().zip(size) {
            let mut way = self.at.clone();
            way.extend(name.iter().map(|k| Step::from(*k)));
            edits.push((locate(self.text, &way)?, number(v)));
        }
        replaced(self.text, edits)
    }
}

/// The text with each range replaced. `None` if two of them touch each other.
fn replaced(text: &str, mut edits: Vec<(std::ops::Range<usize>, String)>) -> Option<String> {
    // what is added at one place goes in the order it was asked for
    edits.sort_by_key(|(at, _)| (at.start, at.end));
    let mut out = String::with_capacity(text.len() + 64);
    let mut from = 0;
    for (at, new) in edits {
        out.push_str(text.get(from..at.start)?);
        out.push_str(&new);
        from = at.end;
    }
    out.push_str(text.get(from..)?);
    Some(out)
}

/// As a file has it: no more than five decimals, and none that say nothing.
fn number(v: f64) -> String {
    let text = format!("{v:.5}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_string()
}

/// No two faces of it fight any more.
fn apart(w: &Written, picture: &Rgba) -> Option<String> {
    let mut grown: BTreeMap<usize, f64> = BTreeMap::new();
    let mut text = w.text.to_string();
    for _ in 0..MOST_LAYERS {
        let now = Written::read(&text, &w.model.identifier)?;
        let Some(fight) = pixels::fighting(&now.model, picture) else {
            return Some(text);
        };
        let front: HashSet<usize> = fight.order.iter().map(|(front, _)| *front).collect();
        for n in front {
            *grown.entry(n).or_default() += A_LITTLE;
        }
        let mut values = Vec::new();
        for (n, by) in &grown {
            values.push((*n, "inflate", number(w.cube(*n)?.inflate + by)));
        }
        text = w.with(&values)?;
    }
    None
}

/// The faces of these cubes end at the edge of the canvas.
fn inside(w: &Written, which: &[usize]) -> Option<String> {
    let canvas = w.model.texture_size?;
    // only since 1.12 each face can say its own
    if !w.new {
        return None;
    }
    let mut values = Vec::new();
    for n in which {
        let cube = w.cube(*n)?;
        let mut faces = Vec::new();
        for side in SIDES {
            let Some((a, b)) = side_uv(cube, side) else {
                continue;
            };
            let mut ends = [a, b];
            for i in 0..2 {
                let long = (a[i] - b[i]).abs();
                for end in &mut ends {
                    end[i] = end[i].clamp(0.0, canvas[i]);
                }
                // most of it was outside: what it was meant to show is not known
                if long > 0.0 && (ends[0][i] - ends[1][i]).abs() < long / 2.0 {
                    return None;
                }
            }
            // the two that lie flat are written from their other corner
            if matches!(side, Side::Up | Side::Down) {
                ends.reverse();
            }
            let ([u, v], [u1, v1]) = (ends[0], ends[1]);
            let turned = match side_turns(cube, side) {
                0 => String::new(),
                turns => format!(", \"uv_rotation\": {}", u32::from(turns) * 90),
            };
            let [u, v, wide, tall] = [u, v, u1 - u, v1 - v].map(number);
            faces.push(format!(
                "\"{}\": {{\"uv\": [{u}, {v}], \"uv_size\": [{wide}, {tall}]{turned}}}",
                side.name()
            ));
        }
        values.push((*n, "uv", format!("{{{}}}", faces.join(", "))));
    }
    let text = w.with(&values)?;
    let right = canvas_holds(&Written::read(&text, &w.model.identifier)?.model);
    right.then_some(text)
}

/// These cubes, from their other corner.
fn forwards(w: &Written, which: &[usize]) -> Option<String> {
    let mut values = Vec::new();
    for n in which {
        let cube = w.cube(*n)?;
        let list = |v: [f64; 3]| format!("[{}]", v.map(number).join(", "));
        if cube.size.iter().any(|s| *s < 0.0) {
            let from = [0, 1, 2].map(|i| cube.origin[i] + cube.size[i].min(0.0));
            values.push((*n, "origin", list(from)));
            values.push((*n, "size", list(cube.size.map(f64::abs))));
        }
        let thin = cube.size.iter().map(|s| s.abs()).fold(f64::MAX, f64::min);
        if thin + 2.0 * cube.inflate < 0.0 {
            values.push((*n, "inflate", number(A_LITTLE - thin / 2.0)));
        }
    }
    let text = w.with(&values)?;
    let after = Written::read(&text, &w.model.identifier)?.model;
    let mut cubes = after.bones.iter().flat_map(|b| &b.cubes);
    let right = cubes.all(|c| !c.inside_out());
    right.then_some(text)
}

/// The canvas a model should say for images of that size: one of its two sides was right, every
/// unit is a whole number of pixels, and all its faces are inside. Of two, the one that leaves
/// fewer cubes with nothing painted.
fn fitting(m: &ModelDef, size: [u32; 2], pictures: &[Rgba]) -> Option<[f64; 2]> {
    let declared = m.texture_size?;
    let all: Vec<&Rgba> = pictures.iter().collect();
    let mut found: Vec<(usize, [f64; 2])> = Vec::new();
    for i in 0..2 {
        let scale = f64::from(size[i]) / declared[i];
        let canvas = size.map(|s| f64::from(s) / scale);
        let whole = canvas.iter().all(|c| c.fract() == 0.0) && scale.fract() == 0.0;
        if scale < 1.0 || !whole {
            continue;
        }
        let mut tried = m.clone();
        tried.texture_size = Some(canvas);
        if canvas_holds(&tried) {
            found.push((pixels::unpainted(&tried, &all).len(), canvas));
        }
    }
    found.sort_by_key(|(empty, _)| *empty);
    match found.as_slice() {
        [(_, canvas)] => Some(*canvas),
        [(a, canvas), (b, _)] if a < b => Some(*canvas),
        _ => None,
    }
}

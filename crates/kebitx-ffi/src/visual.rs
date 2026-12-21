//! What is seen: the models and textures of the packs, what looks wrong in them, and each one
//! drawn for the window.

use crate::{cancelled, Lines};
use kebitx_core::connect::{self, Connections, Loose, LooseEnd};
use kebitx_core::explain::{self, Confidence};
use kebitx_core::filesystem::{all_files, asset_stem, discover_models};
use kebitx_core::graphics::{self, GraphicsIssue};
use kebitx_core::i18n::{tf, tr};
use kebitx_core::image::probe;
use kebitx_core::json::{self, Json};
use kebitx_core::manifest::{pack_at, world_packs, Pack, PackKind};
use kebitx_core::optimize::{self, OptIssue};
use kebitx_core::par::par_map;
use kebitx_core::parser::model::{parse_models, ModelDef};
use kebitx_core::report::Issue;
use kebitx_core::vanilla::files::map_files;
use kebitx_core::vanilla::VanillaCatalog;
use kebitx_core::view::{image_key, model_key, moving_key, painted, View};
use kebitx_java::modset::Progress;
use kebitx_repair::looks::{key_of, key_of_size, of_findings, Found, Looks};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Something that looks wrong, or that explains how something looks.
pub(crate) struct Sight {
    /// Information: it may well be so on purpose.
    pub(crate) note: bool,
    pub(crate) what: String,
    /// Each time it was seen, in a line.
    pub(crate) lines: Vec<String>,
    pub(crate) fix: String,
    /// What it is about: files, entities, bones.
    pub(crate) places: Vec<String>,
    /// What to show of it, for `kebitx_view_open`; or nothing.
    pub(crate) view: String,
    /// The repairs there are for it, by key.
    pub(crate) repairs: Vec<String>,
}

/// What was found in some packs, kept to work out its repairs.
pub(crate) struct Findings {
    root: PathBuf,
    packs: Vec<Pack>,
    catalog: Arc<VanillaCatalog>,
    drawn: Vec<GraphicsIssue>,
    images: HashMap<String, PathBuf>,
    heavy: Vec<OptIssue>,
    pub(crate) missing: Vec<Issue>,
    /// What goes from a pack to its partners.
    pub(crate) joined: Connections,
}

/// The last ones: who looks at a finding repaired is looking at that report.
static LAST: Mutex<Option<Findings>> = Mutex::new(None);

impl Findings {
    pub(crate) fn of(
        root: &Path,
        packs: Vec<Pack>,
        catalog: Arc<VanillaCatalog>,
        missing: Vec<Issue>,
    ) -> Findings {
        let (drawn, heavy) = std::thread::scope(|s| {
            let heavy = s.spawn(|| optimize::run(&packs));
            (graphics::check(&packs, &catalog), heavy.join())
        });
        Findings {
            joined: connect::check(&packs, &catalog),
            root: root.to_path_buf(),
            drawn: drawn.issues,
            images: drawn.images,
            heavy: heavy.map(|r| r.issues).unwrap_or_default(),
            packs,
            catalog,
            missing,
        }
    }

    /// Everything a pack or a world has, found now.
    pub(crate) fn now(root: &Path, catalog: Arc<VanillaCatalog>) -> Findings {
        let missing = if kebitx_core::analyze::is_world(root) {
            kebitx_core::analyze::analyze_world_all(root, &catalog)
        } else {
            vec![(
                String::new(),
                kebitx_core::analyze::analyze_with(root, &catalog),
            )]
        };
        let missing = missing.into_iter().flat_map(|(_, r)| r.issues).collect();
        Findings::of(root, packs_of(root), catalog, missing)
    }

    pub(crate) fn repairs(&self, only: Option<&[String]>) -> Looks {
        let found = Found {
            drawn: &self.drawn,
            heavy: &self.heavy,
            missing: &self.missing,
        };
        of_findings(&self.root, &self.packs, &self.catalog, &found, only)
    }

    /// Kept for whoever asks to see one of them repaired.
    pub(crate) fn keep(self) {
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(self);
    }
}

/// A finding's view, as it would be once repaired by those keys. What the repair would write
/// goes to a folder of its own for as long as it takes to open.
pub(crate) fn repaired(root: &Path, keys: &[String], view: &str) -> Option<View> {
    let last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let files = match last.as_ref().filter(|f| f.root == root) {
        Some(found) => found.repairs(Some(keys)).files,
        None => {
            let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
            Findings::now(root, Arc::new(catalog))
                .repairs(Some(keys))
                .files
        }
    };
    drop(last);
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kebitx-seen-{}-{}",
        std::process::id(),
        NUMBER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).ok()?;
    let mut key = view.to_string();
    for (i, (file, bytes)) in files.iter().enumerate() {
        let name = file.file_name()?.to_string_lossy().to_string();
        let to = dir.join(format!("{i}-{name}"));
        if std::fs::write(&to, bytes).is_ok() {
            key = key.replace(&file.display().to_string(), &to.display().to_string());
        }
    }
    let opened = (key != view).then(|| View::open(&key)).flatten();
    let _ = std::fs::remove_dir_all(&dir);
    opened
}

impl Sight {
    /// As the window reads a cause: how many, what, how to fix it, what it touches, what to show, and
    /// the keys of its repairs.
    pub(crate) fn cause(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\n'], " ");
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.lines.len(),
            clean(&self.what),
            clean(&self.fix),
            self.places.join("\n").replace('\t', " "),
            clean(&self.view),
            self.repairs.join("\n")
        )
    }

    fn new(note: bool, what: String, fix: String, places: Vec<String>, view: String) -> Sight {
        let line = match places.first().filter(|p| !what.contains(p.as_str())) {
            Some(place) => format!("{place}: {what} ({fix})"),
            None => format!("{what} ({fix})"),
        };
        Sight {
            note,
            what,
            lines: vec![line],
            fix,
            places,
            view,
            repairs: Vec::new(),
        }
    }

    fn repaired_by(mut self, key: Option<String>, there: &HashSet<String>) -> Sight {
        self.repairs.extend(key.filter(|k| there.contains(k)));
        self
    }
}

/// Everything seen in these packs, the surest first; and what can be repaired of all that was found.
pub(crate) fn sights(f: &Findings) -> (Vec<Sight>, Looks) {
    let repairs = f.repairs(None);
    let there: HashSet<String> = repairs.repairs.iter().map(|r| r.key.clone()).collect();
    let mut out: Vec<(Confidence, Sight)> = f
        .drawn
        .iter()
        .map(|i| {
            let (confidence, s) = of_graphics(i, &f.images);
            (confidence, s.repaired_by(key_of(i), &there))
        })
        .collect();
    out.extend(f.heavy.iter().map(|i| {
        let (confidence, s) = of_size(&f.packs, i);
        (confidence, s.repaired_by(key_of_size(i), &there))
    }));
    out.extend(f.joined.loose.iter().map(of_loose));
    out.sort_by_key(|(confidence, s)| (s.note, *confidence));
    // the same thing seen in many places is one thing to fix
    let mut kept: Vec<Sight> = Vec::new();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    for (_, s) in out {
        let key = (s.what.clone(), s.fix.clone());
        match at.get(&key) {
            Some(i) => {
                for p in s.places {
                    if !kept[*i].places.contains(&p) {
                        kept[*i].places.push(p);
                    }
                }
                kept[*i].lines.extend(s.lines);
                kept[*i].repairs.extend(s.repairs);
            }
            None => {
                at.insert(key, kept.len());
                kept.push(s);
            }
        }
    }
    (kept, repairs)
}

/// The end of a path: the whole of it is among the places.
fn short(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn of_graphics(i: &GraphicsIssue, images: &HashMap<String, PathBuf>) -> (Confidence, Sight) {
    let mut view = String::new();
    let image_of = |geometry: &str| {
        images
            .get(&geometry.to_ascii_lowercase())
            .map(|i| i.display().to_string())
    };
    let show = |model: &Path, geometry: &str, image: Option<&Path>, cubes: &[usize]| {
        let image = image
            .map(|i| i.display().to_string())
            .or_else(|| image_of(geometry));
        model_key(
            &model.display().to_string(),
            geometry,
            image.as_deref(),
            cubes,
        )
    };
    let bone_of = |bone: &String| tf("Bone: {0}", &[bone]);
    let (what, places) = match i {
        GraphicsIssue::UvOutside {
            geometry,
            file,
            cubes,
            bone,
            which,
            model,
            ..
        } => {
            view = show(model, geometry, None, which);
            (
                tf(
                    "{0}: {1} cube(s) show what is outside their image",
                    &[geometry, cubes],
                ),
                vec![file.clone(), bone_of(bone)],
            )
        }
        GraphicsIssue::Stretched {
            geometry,
            texture,
            declared,
            image,
            entities,
            model,
            picture,
        } => {
            view = show(model, geometry, Some(picture), &[]);
            let mut places = vec![texture.clone(), geometry.clone()];
            places.extend(entities.iter().cloned());
            (
                tf(
                    "{0}: stretched, the image is {1} × {2} and the model expects {3} × {4}",
                    &[
                        &short(texture),
                        &image.0,
                        &image.1,
                        &declared[0],
                        &declared[1],
                    ],
                ),
                places,
            )
        }
        GraphicsIssue::AnimationBones {
            entity,
            animation,
            missing,
        } => (
            tf("The animation {0} moves nothing", &[animation]),
            std::iter::once(entity.clone())
                .chain(missing.iter().map(bone_of))
                .collect(),
        ),
        GraphicsIssue::BoneParentMissing {
            geometry,
            file,
            bone,
            parent,
        } => (
            tf(
                "{0}: the bone {1} hangs from {2}, which is not there",
                &[geometry, bone, parent],
            ),
            vec![file.clone()],
        ),
        GraphicsIssue::DuplicateBones {
            geometry,
            file,
            bones,
        } => (
            tf(
                "{0}: more than one bone called {1}",
                &[geometry, &bones.join(", ")],
            ),
            vec![file.clone()],
        ),
        GraphicsIssue::InvertedCubes {
            geometry,
            file,
            cubes,
            bone,
            which,
            model,
        } => {
            view = show(model, geometry, None, which);
            (
                tf("{0}: {1} cube(s) inside out", &[geometry, cubes]),
                vec![file.clone(), bone_of(bone)],
            )
        }
        GraphicsIssue::FightingFaces {
            geometry,
            file,
            texture,
            pairs,
            bone,
            which,
            model,
            picture,
        } => {
            view = show(model, geometry, Some(picture), which);
            (
                tf(
                    "{0}: {1} pair(s) of faces fight for the same place",
                    &[geometry, pairs],
                ),
                vec![file.clone(), texture.clone(), bone_of(bone)],
            )
        }
        GraphicsIssue::UnpaintedCubes {
            geometry,
            file,
            texture,
            of,
            which,
            model,
            picture,
        } => {
            view = show(model, geometry, Some(picture), which);
            (
                tf(
                    "{0}: {1} of {2} cubes have nothing painted",
                    &[geometry, &which.len(), of],
                ),
                vec![file.clone(), texture.clone()],
            )
        }
        GraphicsIssue::DamagedImage { file, .. } => (
            tf("{0}: the image is damaged", &[&short(file)]),
            vec![file.clone()],
        ),
        GraphicsIssue::FlipbookFrames {
            texture,
            there,
            asked,
            image,
        } => {
            view = image_key(&image.display().to_string());
            (
                tf(
                    "{0}: asks for {1} frames, and the image has {2}",
                    &[&short(texture), asked, there],
                ),
                vec![texture.clone()],
            )
        }
        GraphicsIssue::EmptyCubes {
            geometry,
            file,
            cubes,
        } => (
            tf("{0}: {1} cube(s) of size 0", &[geometry, cubes]),
            vec![file.clone()],
        ),
        GraphicsIssue::AnimationScale {
            animation,
            file,
            bone,
            value,
        } => {
            let [x, y, z] = value;
            let size = if x == y && y == z {
                x.to_string()
            } else {
                format!("{x}, {y}, {z}")
            };
            (
                tf(
                    "{0}: the bone {1} is scaled to {2}",
                    &[animation, bone, &size],
                ),
                vec![file.clone()],
            )
        }
        GraphicsIssue::ShaderNeedsModifiedClient { pack, files } => (
            tf("{0}: {1} compiled shader(s)", &[pack, files]),
            vec![pack.clone()],
        ),
        GraphicsIssue::VibrantVisuals { pack, parts } => (
            tf("{0}: Vibrant Visuals ({1})", &[pack, &parts.join(", ")]),
            vec![pack.clone()],
        ),
    };
    let e = explain::graphics(i);
    let sight = Sight::new(i.is_info(), what, e.fix, places, view);
    (e.confidence, sight)
}

/// What is in a pack and does not reach its partner.
fn of_loose(i: &LooseEnd) -> (Confidence, Sight) {
    let what = match i.kind {
        Loose::EntityNotDrawn | Loose::HiddenEntity => {
            tf("{0}: no resource pack draws this entity", &[&i.owner])
        }
        Loose::Icon => tf(
            "{0}: its icon {1} is in no resource pack",
            &[&i.owner, &i.wants],
        ),
        Loose::BlockTexture => tf(
            "{0}: its texture {1} is in no resource pack",
            &[&i.owner, &i.wants],
        ),
        Loose::BlockModel => tf(
            "{0}: its model {1} is in no resource pack",
            &[&i.owner, &i.wants],
        ),
        Loose::BlockNotDrawn => tf("{0}: nothing says how this block looks", &[&i.owner]),
        Loose::EntityNotThere => tf("{0}: drawn, but no behavior pack defines it", &[&i.owner]),
        Loose::OldPartner => tf(
            "{0}: it asks for a newer version of another pack ({1})",
            &[&i.owner, &i.wants],
        ),
    };
    let e = explain::loose(i);
    let places = vec![i.file.clone()];
    let sight = Sight::new(i.kind.is_info(), what, e.fix, places, String::new());
    (e.confidence, sight)
}

fn of_size(packs: &[Pack], i: &OptIssue) -> (Confidence, Sight) {
    let file = |pack: &str, path: &str| {
        packs
            .iter()
            .find(|p| p.folder == pack)
            .map(|p| image_key(&p.root.join(path).display().to_string()))
            .unwrap_or_default()
    };
    let (what, place, view) = match i {
        OptIssue::BigIcon {
            pack,
            width,
            height,
            ..
        } => (
            tf("{0}: the icon is {1} × {2}", &[pack, width, height]),
            format!("{pack}/pack_icon.png"),
            file(pack, "pack_icon.png"),
        ),
        OptIssue::BigTexture {
            pack,
            path,
            width,
            height,
            video_bytes,
        } => (
            tf(
                "{0}: {1} × {2}, {3} MB of video memory",
                &[&short(path), width, height, &(video_bytes >> 20)],
            ),
            format!("{pack}/{path}"),
            file(pack, path),
        ),
        OptIssue::MislabelledImage {
            pack,
            path,
            content,
        } => (
            tf(
                "{0}: the image is really a {1}",
                &[&short(path), &format!("{content:?}").to_uppercase()],
            ),
            format!("{pack}/{path}"),
            file(pack, path),
        ),
        OptIssue::HeavyModel {
            geometry,
            file,
            cubes,
            bones,
        } => (
            tf("{0}: {1} cubes in {2} bones", &[geometry, cubes, bones]),
            file.clone(),
            String::new(),
        ),
    };
    let e = explain::optimize(i);
    let sight = Sight::new(true, what, e.fix, vec![place], view);
    (e.confidence, sight)
}

/// The packs of a pack or a world.
fn packs_of(root: &Path) -> Vec<Pack> {
    if kebitx_core::analyze::is_world(root) {
        world_packs(root)
    } else {
        vec![pack_at(root)]
    }
}

/// Is there any model or texture to look at?
pub(crate) fn has_any(packs: &[Pack]) -> bool {
    packs
        .iter()
        .filter(|p| p.manifest.kind == PackKind::Resources)
        .any(|p| p.root.join("models").is_dir() || p.root.join("textures").is_dir())
}

/// Every model and texture of a pack or a world: a report with a note for each, as
/// `what\tname\tsize\twhere\tview`.
pub(crate) fn gallery(root: &Path, go: Progress) -> Option<String> {
    if kebitx_java::is_java(root) {
        return crate::visual_java::gallery(root, go);
    }
    if !root.is_dir() {
        return None;
    }
    if !go(tr("Looking for models and textures"), 0, 2) {
        return Some(cancelled(root));
    }
    // each part of the gallery goes through the same folders and files: each is read once
    let _kept = kebitx_core::snapshot::Kept::now();
    let packs = packs_of(root);
    let rps: Vec<&Pack> = packs
        .iter()
        .filter(|p| p.manifest.kind == PackKind::Resources)
        .collect();
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    let textures = graphics::pairs_in(&packs, &catalog).all_textures();
    let moves = graphics::moves_in(&packs, &catalog);
    let images = graphics::images_of(&rps);
    // a texture of the game's, when no pack has another in its place
    let of_game = |stem: &str| {
        ["png", "tga"]
            .iter()
            .map(|e| format!("{stem}.{e}"))
            .find(|f| catalog.has_texture(f))
            .map(|f| format!("game!/{f}"))
    };
    let same_name = by_name(&images);
    let place = |p: &Pack, f: &Path| {
        let rel = f.strip_prefix(&p.root).unwrap_or(f).to_string_lossy();
        format!("{}/{}", p.folder, rel.replace('\\', "/"))
    };
    let files: Vec<(&Pack, PathBuf)> = rps
        .iter()
        .flat_map(|p| discover_models(&p.root).into_iter().map(move |f| (*p, f)))
        .collect();
    let found = par_map(&files, |(_, f)| {
        let root = kebitx_core::snapshot::read_to_string(f)
            .ok()
            .and_then(|s| json::parse(&s).ok());
        root.map(|r| parse_models(&r)).unwrap_or_default()
    });
    let line = family(&files, &found, &catalog);
    let each: Vec<(&(&Pack, PathBuf), &Vec<ModelDef>)> = files.iter().zip(&found).collect();
    let models = par_map(&each, |((p, f), found)| {
        let lines: Vec<String> = found
            .iter()
            .map(|m| {
                let place_of = |t: &String| {
                    let stem = asset_stem(t);
                    let own = images.get(&stem).map(|i| i.display().to_string());
                    own.or_else(|| of_game(&stem))
                };
                let all = textures.get(&m.identifier.to_ascii_lowercase());
                let all = all.map(Vec::as_slice).unwrap_or_default();
                // of several, one over the other, the one that paints most
                let texture = if all.len() < 2 {
                    all.first()
                } else {
                    let much = |t: &&String| place_of(t).map_or(0, |p| painted(&p));
                    all.iter().rev().max_by_key(much)
                };
                let mut image = texture.and_then(place_of);
                let cubes: usize = m.bones.iter().map(|b| b.cubes.len()).sum();
                // what it inherits is not counted here
                let size = match (cubes, &m.parent) {
                    (0, Some(_)) => String::new(),
                    _ => cubes_of(cubes),
                };
                let mut about = match texture {
                    Some(t) => t.clone(),
                    None => tr("Its texture is chosen while playing, or by a block").to_string(),
                };
                if image.is_none() {
                    // not proof, and said so: only to see it with colours
                    let name = m.identifier.to_ascii_lowercase();
                    let name = name.rsplit('.').next().unwrap_or(&name);
                    let same = same_name.get(name).copied().flatten();
                    image = same.map(|i| i.display().to_string());
                    if image.is_some() {
                        about = format!(
                            "{about}\x1f{}",
                            tr("Shown with the only texture of the same name")
                        );
                    }
                }
                let file = line(m, &f.display().to_string());
                let mut view = model_key(&file, &m.identifier, image.as_deref(), &[]);
                if let Some(moves) = moves.get(&m.identifier.to_ascii_lowercase()) {
                    view = moving_key(&view, moves);
                }
                note(
                    "Model",
                    &m.identifier,
                    &size,
                    &format!("{}\x1f{about}", place(p, f)),
                    &view,
                )
            })
            .collect();
        lines
    });
    if !go(tr("Looking for models and textures"), 1, 2) {
        return Some(cancelled(root));
    }
    let pictures: Vec<(&Pack, PathBuf)> = rps
        .iter()
        .flat_map(|p| {
            all_files(&p.root.join("textures"))
                .into_iter()
                .map(move |f| (*p, f))
        })
        .collect();
    let pictures = par_map(&pictures, |(p, f)| {
        let info = probe(f)?;
        let name = f
            .strip_prefix(p.root.join("textures"))
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        Some(note(
            "Texture",
            &name,
            &format!("{} × {}", info.width, info.height),
            &place(p, f),
            &image_key(&f.display().to_string()),
        ))
    });
    let mut notes: Vec<String> = models.into_iter().flatten().collect();
    let models = notes.len();
    notes.sort_by_cached_key(|n| n.to_lowercase());
    let mut pictures: Vec<String> = pictures.into_iter().flatten().collect();
    pictures.sort_by_cached_key(|n| n.to_lowercase());
    Some(gallery_lines(models, notes, pictures).json(root))
}

/// The files a model is in: its own and, when it takes bones from the models of others, theirs.
fn family(
    files: &[(&Pack, PathBuf)],
    found: &[Vec<ModelDef>],
    catalog: &VanillaCatalog,
) -> impl Fn(&ModelDef, &str) -> String + Sync {
    let mut known: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut add = |models: &[ModelDef], file: String| {
        for m in models {
            let about = || {
                (
                    file.clone(),
                    m.parent.as_ref().map(|p| p.to_ascii_lowercase()),
                )
            };
            known
                .entry(m.identifier.to_ascii_lowercase())
                .or_insert_with(about);
        }
    };
    for ((_, f), models) in files.iter().zip(found) {
        add(models, f.display().to_string());
    }
    let there: HashSet<String> = found
        .iter()
        .flatten()
        .map(|m| m.identifier.to_ascii_lowercase())
        .collect();
    let of_game = |m: &ModelDef| {
        let parent = m.parent.as_ref();
        parent.is_some_and(|p| !there.contains(&p.to_ascii_lowercase()) && catalog.has_geometry(p))
    };
    if found.iter().flatten().any(of_game) {
        let all = kebitx_core::vanilla::install_dir().map(|install| {
            let is_one = |rel: &str| rel.starts_with("models/");
            map_files(&install, is_one, |_, bytes| {
                let root = json::parse(std::str::from_utf8(bytes).ok()?).ok()?;
                Some(parse_models(&root))
            })
        });
        for (rel, models) in all.into_iter().flatten() {
            add(&models, format!("game!/{rel}"));
        }
    }
    move |m, own| {
        let mut out = vec![own.to_string()];
        let mut parent = m.parent.as_ref().map(|p| p.to_ascii_lowercase());
        for _ in 0..32 {
            let Some((file, next)) = parent.and_then(|p| known.get(&p)) else {
                break;
            };
            if !out.contains(file) {
                out.push(file.clone());
            }
            parent = next.clone();
        }
        out.join("*")
    }
}

/// The report of a gallery: its models, and then its textures.
pub(crate) fn gallery_lines(models: usize, notes: Vec<String>, pictures: Vec<String>) -> Lines {
    Lines {
        kind: tr("Models and textures").to_string(),
        broken: 0,
        summary: vec![
            tf("Models: {0}", &[&models]),
            tf("Textures: {0}", &[&pictures.len()]),
        ],
        problems: Vec::new(),
        notes: notes.into_iter().chain(pictures).collect(),
        extra: vec![
            ("world_view".to_string(), Json::Bool(true)),
            ("gallery".to_string(), Json::Bool(true)),
        ],
    }
}

/// Images by the last part of their name; `None` for a name more than one has.
fn by_name(images: &HashMap<String, PathBuf>) -> HashMap<&str, Option<&PathBuf>> {
    let mut out: HashMap<&str, Option<&PathBuf>> = HashMap::new();
    for (stem, file) in images {
        let name = stem.rsplit('/').next().unwrap_or(stem);
        out.entry(name)
            .and_modify(|f| *f = None)
            .or_insert(Some(file));
    }
    out
}

pub(crate) fn cubes_of(n: usize) -> String {
    if n == 1 {
        tr("1 cube").to_string()
    } else {
        tf("{0} cubes", &[&n])
    }
}

pub(crate) fn note(what: &str, name: &str, size: &str, more: &str, view: &str) -> String {
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    format!(
        "{what}\t{}\t{}\t{}\t{}",
        clean(name),
        clean(size),
        clean(more),
        clean(view)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name)
    }

    #[test]
    fn what_looks_wrong_is_said_and_can_be_seen() {
        let root = fixture("world_graphics");
        let packs = kebitx_core::manifest::packs_in(&root);
        let found = Findings::of(&root, packs, Arc::new(VanillaCatalog::empty()), Vec::new());
        let (all, repairs) = sights(&found);
        found.keep();
        assert!(all.iter().any(|s| !s.note) && all.iter().any(|s| s.note));
        // what may be so on purpose comes last
        assert!(all.windows(2).all(|w| w[0].note <= w[1].note));
        for s in &all {
            assert_eq!(s.cause().matches('\t').count(), 5, "{}", s.cause());
            assert!(!s.fix.is_empty());
        }
        let seen: Vec<&Sight> = all.iter().filter(|s| !s.view.is_empty()).collect();
        assert!(!seen.is_empty());
        for s in seen {
            assert!(View::open(&s.view).is_some(), "{}", s.view);
        }
        // and what can be repaired can be seen repaired, from another file than the pack's
        let some: Vec<&Sight> = all.iter().filter(|s| !s.repairs.is_empty()).collect();
        assert!(!some.is_empty() && some.len() <= repairs.repairs.len());
        for s in some {
            assert!(
                repaired(&root, &s.repairs, &s.view).is_some(),
                "{:?}",
                s.repairs
            );
        }
        assert!(repaired(&root, &["none".into()], &all[0].view).is_none());
    }

    #[test]
    fn the_gallery_lists_every_model_and_opens_them() {
        let text = gallery(&fixture("horse_pack"), &mut |_, _, _| true).unwrap();
        let report = json::parse(&text).unwrap();
        let notes = report.get("notes").and_then(Json::as_array).unwrap();
        assert!(!notes.is_empty());
        for n in notes.iter().filter_map(Json::as_str) {
            let parts: Vec<&str> = n.split('\t').collect();
            assert_eq!(parts.len(), 5, "{n}");
            if parts[0] == "Model" && !parts[2].starts_with("0 ") {
                assert!(View::open(parts[4]).is_some(), "{n}");
            }
        }
        assert!(gallery(&fixture("nowhere"), &mut |_, _, _| true).is_none());
        let stopped = gallery(&fixture("horse_pack"), &mut |_, _, _| false).unwrap();
        assert!(stopped.contains("cancelled"));
    }
}

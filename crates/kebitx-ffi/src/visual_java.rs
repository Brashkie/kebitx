//! What is seen of a Java pack or mod: its block and item models, the models and animations of
//! GeckoLib, which are Bedrock's, and its textures.

use crate::visual::{cubes_of, gallery_lines, note};
use crate::{cancelled, Lines};
use kebitx_core::animation;
use kebitx_core::i18n::tr;
use kebitx_core::image::size_of_bytes;
use kebitx_core::java_model::resolve;
use kebitx_core::json;
use kebitx_core::par::par_map;
use kebitx_core::parser::model::parse_models;
use kebitx_core::view::View;
use kebitx_core::view::{image_key, java_key, model_key, moving_key, Move, Moves};
use kebitx_java::modset::Progress;
use kebitx_java::shape::{self, Shape};
use kebitx_java::JavaJar;
use kebitx_java::Source;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// `assets/<ns>/<rest>`: the namespace and the rest.
fn asset(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("assets/")?.split_once('/')
}

fn is_model(name: &str) -> bool {
    asset(name).is_some_and(|(_, rest)| rest.starts_with("models/") && rest.ends_with(".json"))
}

fn is_texture(name: &str) -> bool {
    asset(name).is_some_and(|(_, rest)| rest.starts_with("textures/") && rest.ends_with(".png"))
}

/// Where GeckoLib keeps its models and its animations, in its versions up to 4 and since 5.
fn is_gecko(name: &str, what: &[&str]) -> bool {
    asset(name).is_some_and(|(_, rest)| {
        rest.ends_with(".json") && what.iter().any(|folder| rest.starts_with(folder))
    })
}

/// The name of a file up to its first dot, in small letters, after its namespace.
fn stem(name: &str) -> Option<(String, String)> {
    let (ns, rest) = asset(name)?;
    let file = rest.rsplit('/').next()?;
    let stem = file.split('.').next()?;
    Some((ns.to_string(), stem.to_ascii_lowercase()))
}

/// Is there any model or texture to look at?
pub(crate) fn has_any(files: &BTreeSet<String>) -> bool {
    files.iter().any(|f| is_model(f) || is_texture(f))
}

/// As `visual::gallery`.
pub(crate) fn gallery(root: &Path, go: Progress) -> Option<String> {
    let src = Source::open(root).ok()?;
    if !go(tr("Looking for models and textures"), 0, 2) {
        return Some(cancelled(root));
    }
    let files = src.files();
    let kind = kebitx_java::analyze::kind_of(&src, &files);
    let game = kebitx_java::JavaAssets::discover();
    let jar = game.and_then(|g| {
        let jar = kebitx_java::analyze::game_for(&g, &kind)?;
        Some((g.jar_path(&jar.id), jar))
    });
    let read = |name: &str| {
        src.read(name)
            .or_else(|| jar.as_ref().and_then(|(_, j)| j.read(name)))
    };
    // a file of it, as a view's key says it
    let place = |name: &str| match &src {
        Source::Dir(root) => root.join(name).display().to_string(),
        Source::Zip(_) => format!("{}!/{name}", root.display()),
    };
    let models: Vec<&String> = files.iter().filter(|f| is_model(f)).collect();
    let mut notes: Vec<String> = par_map(&models, |f| {
        let (ns, rest) = asset(f)?;
        let name = rest
            .strip_prefix("models/")
            .and_then(|n| n.strip_suffix(".json"))?;
        let name = format!("{ns}:{name}");
        let one = |size: &str, about: &str, view: &str| {
            Some(note("Model", &name, size, &format!("{f}\x1f{about}"), view))
        };
        let model = match resolve(f, &read) {
            Ok(m) => m,
            Err(why) => return one("", &why, ""),
        };
        if !model.shows() {
            let why = if model.by_code {
                tr("The game's code draws it: it has no shape of its own")
            } else {
                tr("It has no shape of its own: others take what it says")
            };
            return one("", why, "");
        }
        let size = match &model.elements {
            Some(e) => cubes_of(e.len()),
            None => tr("flat item").to_string(),
        };
        // the picture is not needed to know the names
        let textures = model.faces(&|_| None).1;
        let view = java_key(root, f, jar.as_ref().and_then(|(p, _)| p.as_deref()));
        one(&size, &textures.join(", "), &view)
    })
    .into_iter()
    .flatten()
    .collect();
    notes.extend(gecko(&src, &files, &place));
    notes.extend(creatures(root, &src, &files, jar.as_ref(), &place));
    let models = notes.len();
    if !go(tr("Looking for models and textures"), 1, 2) {
        return Some(cancelled(root));
    }
    notes.sort_by_cached_key(|n| n.to_lowercase());
    let pictures: Vec<&String> = files.iter().filter(|f| is_texture(f)).collect();
    let pictures: Vec<String> = par_map(&pictures, |f| {
        let (ns, rest) = asset(f)?;
        let (w, h) = size_of_bytes(&src.read(f)?, false)?;
        let name = format!("{ns}:{}", rest.strip_prefix("textures/")?);
        let size = format!("{w} × {h}");
        Some(note("Texture", &name, &size, f, &image_key(&place(f))))
    })
    .into_iter()
    .flatten()
    .collect();
    let lines: Lines = gallery_lines(models, notes, pictures);
    Some(lines.json(root))
}

/// Creatures whose shape is in code. A mod's; those of the game itself, when it is what is open; and,
/// for a pack, the game's that it paints.
fn creatures(
    root: &Path,
    src: &Source,
    files: &BTreeSet<String>,
    jar: Option<&(Option<PathBuf>, JavaJar)>,
    place: &dyn Fn(&str) -> String,
) -> Vec<String> {
    let textures: BTreeSet<String> = files.iter().filter(|f| is_texture(f)).cloned().collect();
    let size = |t: &str| size_of_bytes(&src.read(t)?, false);
    let about = |s: &Shape, all: &[Shape]| {
        // what is worn is painted as what it is made of
        let worn = ["#helmet", "#chestplate", "#leggings", "#boots"];
        let found = if worn.iter().any(|w| s.name.ends_with(w)) {
            None
        } else {
            shape::texture_of(s, all, &textures, &size)
        };
        let (image, said) = match found {
            Some((t, true)) => (Some(t), t.clone()),
            Some((t, false)) => {
                let said = tr("Its renderer does not say which texture: this one has its name");
                (Some(t), format!("{t}\x1f{said}"))
            }
            None => {
                let none = tr("Its texture is chosen while playing, or by a block");
                (None, none.to_string())
            }
        };
        (image, said)
    };
    let mut out = Vec::new();
    let mut add = |s: &Shape, all: &[Shape], of: &Path, needed: bool| {
        let (image, said) = about(s, all);
        if needed && image.is_none() {
            return;
        }
        let cubes: usize = s.model.bones.iter().map(|b| b.cubes.len()).sum();
        let image = image.map(|t| place(t)).unwrap_or_default();
        let game = jar.and_then(|(p, _)| p.as_ref());
        let game = game.map(|p| p.display().to_string()).unwrap_or_default();
        let view = format!("mob|{}|{}|{image}|{game}", of.display(), s.name);
        let what = tr("Its shape is in the code of the game or the mod");
        out.push(note(
            "Model",
            &s.name,
            &cubes_of(cubes),
            &format!("{said}\x1f{what}"),
            if cubes > 0 { &view } else { "" },
        ));
    };
    if files.contains(shape::IS_GAME) {
        let all = shapes_in(root, None);
        all.iter().for_each(|s| add(s, &all, root, false));
        return out;
    }
    let path = jar.and_then(|(p, _)| p.as_deref());
    if files.iter().any(|f| f.ends_with(".class")) {
        let all = shapes_in(root, path);
        all.iter().for_each(|s| add(s, &all, root, false));
    }
    if let Some(path) = path.filter(|_| textures.iter().any(|t| t.contains("/textures/entity/"))) {
        let all = shapes_in(path, None);
        all.iter().for_each(|s| add(s, &all, path, true));
    }
    out
}

/// What was read of the code of the last two: the same models are looked at one after another.
type Kept = Vec<(PathBuf, Option<PathBuf>, u64, Arc<Vec<Shape>>)>;
static SHAPES: Mutex<Kept> = Mutex::new(Vec::new());

/// The creatures in the code of a mod or of the game; `game` is the `.jar` a mod's builds on.
fn shapes_in(path: &Path, game: Option<&Path>) -> Arc<Vec<Shape>> {
    let stamp = std::fs::metadata(path).map_or(0, |m| {
        let time = m.modified().ok();
        let time = time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        m.len() ^ time.map_or(0, |t| t.as_nanos() as u64)
    });
    let Ok(mut kept) = SHAPES.lock() else {
        return Arc::default();
    };
    let same = |k: &(PathBuf, Option<PathBuf>, u64, _)| {
        k.0 == path && k.1.as_deref() == game && k.2 == stamp
    };
    if let Some(i) = kept.iter().position(same) {
        return kept[i].3.clone();
    }
    let all = Source::open(path).map(|src| {
        let files = src.files();
        let read = |name: &str| src.read(name);
        if files.contains(shape::IS_GAME) {
            return shape::of_game(files.iter().map(String::as_str), &read);
        }
        let classes: Vec<String> = files
            .into_iter()
            .filter(|f| f.ends_with(".class"))
            .collect();
        let game = game.and_then(|g| Source::open(g).ok());
        shape::of_mod(&classes, &read, &|name| game.as_ref()?.read(name))
    });
    let all = Arc::new(all.unwrap_or_default());
    if kept.len() > 1 {
        kept.remove(0);
    }
    kept.push((
        path.to_path_buf(),
        game.map(Path::to_path_buf),
        stamp,
        all.clone(),
    ));
    all
}

/// Opens what a key of one of them says: `mob|where its code is|name|image|game`.
pub(crate) fn open(key: &str) -> Option<View> {
    let parts: Vec<&str> = key.split('|').collect();
    let part = |i: usize| parts.get(i).copied().filter(|p| !p.is_empty());
    let all = shapes_in(
        Path::new(part(1)?),
        part(4)
            .map(Path::new)
            .filter(|g| Some(*g) != part(1).map(Path::new)),
    );
    let at = all.iter().position(|s| Some(s.name.as_str()) == part(2))?;
    let places: Vec<PathBuf> = [part(1), part(4)]
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .collect();
    let model = all[at].model.clone();
    let later = move || {
        let shape = &all[at];
        let from: Vec<Source> = places.iter().filter_map(|p| Source::open(p).ok()).collect();
        let read = |name: &str| from.iter().find_map(|s| s.read(name));
        let mut moves = shape::moves(shape, &read);
        moves.extend(shape.animations.iter().cloned());
        moves
    };
    View::of_model(model, part(3), Box::new(later))
}

/// The models of GeckoLib. Which texture and which animations each has is said in the mod's code:
/// the only ones of the same name are shown, and said to be so.
fn gecko(src: &Source, files: &BTreeSet<String>, place: &dyn Fn(&str) -> String) -> Vec<String> {
    let mut textures: HashMap<(String, String), Option<&String>> = HashMap::new();
    for f in files.iter().filter(|f| is_texture(f)) {
        if let Some(key) = stem(f) {
            let one = textures.entry(key).or_insert(Some(f));
            if *one != Some(f) {
                *one = None;
            }
        }
    }
    let mut moves: HashMap<(String, String), Moves> = HashMap::new();
    for f in files
        .iter()
        .filter(|f| is_gecko(f, &["animations/", "geckolib/animations/"]))
    {
        let (Some(key), Some(bytes)) = (stem(f), src.read(f)) else {
            continue;
        };
        let all = animation::named(&String::from_utf8_lossy(&bytes));
        let to = moves.entry(key).or_default();
        to.all.extend(all.into_iter().map(|id| Move {
            name: id.clone(),
            id,
            file: place(f),
        }));
    }
    let mut out = Vec::new();
    for f in files
        .iter()
        .filter(|f| is_gecko(f, &["geo/", "geckolib/models/"]))
    {
        let root = src
            .read(f)
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok());
        let (Some(root), Some(key)) = (root, stem(f)) else {
            continue;
        };
        for m in parse_models(&root) {
            let cubes: usize = m.bones.iter().map(|b| b.cubes.len()).sum();
            let image = textures.get(&key).copied().flatten().map(|t| place(t));
            let mut view = model_key(&place(f), &m.identifier, image.as_deref(), &[]);
            if let Some(moves) = moves.get(&key) {
                view = moving_key(&view, moves);
            }
            let about = if image.is_some() {
                tr("Shown with the only texture of the same name")
            } else {
                tr("Its texture is chosen while playing, or by a block")
            };
            out.push(note(
                "Model",
                &format!("{}:{}", key.0, m.identifier),
                &cubes_of(cubes),
                &format!("{f}\x1f{about}"),
                if cubes > 0 { &view } else { "" },
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kebitx_core::codec::png::{encode, Rgba};
    use kebitx_core::json::Json;

    #[test]
    fn a_mod_shows_its_models_and_what_moves_them() {
        let dir = std::env::temp_dir().join(format!("kebitx-jgallery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let picture = encode(&Rgba::new(16, 16));
        let files: [(&str, &[u8]); 9] = [
            ("pack.mcmeta", br#"{"pack": {"pack_format": 99, "description": "x"}}"#),
            ("assets/m/models/block/base.json", br##"{"elements": [{"from": [0, 0, 0], "to": [8, 8, 8],
                "faces": {"up": {"texture": "#a"}}}]}"##),
            ("assets/m/models/block/lamp.json", br#"{"parent": "m:block/base", "textures": {"a": "m:block/lamp"}}"#),
            ("assets/m/models/block/none.json", br#"{"textures": {"particle": "m:block/lamp"}}"#),
            ("assets/m/models/item/lost.json", br#"{"parent": "m:block/gone"}"#),
            ("assets/m/textures/block/lamp.png", &picture),
            ("assets/m/textures/entity/bug.png", &picture),
            ("assets/m/geo/bug.geo.json", br#"{"minecraft:geometry": [{"description": {"identifier": "geometry.bug"},
                "bones": [{"name": "b", "cubes": [{"origin": [0, 0, 0], "size": [1, 1, 1], "uv": [0, 0]}]}]}]}"#),
            ("assets/m/animations/bug.animation.json", br#"{"animations": {"fly": {"loop": true, "animation_length": 2,
                "bones": {"b": {"rotation": {"0": {"vector": [0, 0, 0]}, "1": {"vector": [0, 9, 0], "easing": "easeInSine"}}}}}}}"#),
        ];
        for (name, bytes) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let zip = dir.join("mod.zip");
        let entries: Vec<(String, std::path::PathBuf)> = files
            .iter()
            .map(|(n, _)| (n.to_string(), dir.join(n)))
            .collect();
        kebitx_build::zip::write_zip(&zip, &entries).unwrap();
        // read from a folder, and in place from an archive
        for root in [&dir, &zip] {
            let text = crate::visual::gallery(root, &mut |_, _, _| true).unwrap();
            let report = json::parse(&text).unwrap();
            let notes = report.get("notes").and_then(Json::as_array).unwrap();
            let rows: Vec<Vec<&str>> = notes
                .iter()
                .filter_map(Json::as_str)
                .map(|n| n.split('\t').collect())
                .collect();
            assert_eq!(rows.len(), 5 + 2, "{rows:?}");
            let find = |name: &str| rows.iter().find(|r| r[1] == name).unwrap();
            assert!(View::open(find("m:block/lamp")[4]).unwrap().has_image());
            assert!(View::open(find("m:block/lamp.png")[4]).is_some());
            for name in ["m:block/none", "m:item/lost"] {
                assert_eq!(find(name)[4], "");
            }
            let bug = View::open(find("m:geometry.bug")[4]).unwrap();
            assert!(bug.has_image());
            assert_eq!(bug.animations(), "fly\t2\t1\t0\t");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

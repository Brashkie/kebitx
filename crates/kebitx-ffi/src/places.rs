//! What Minecraft keeps on this computer, so an app can offer it without anyone
//! having to know where the game hides its folders. Reads names and nothing else.

use crate::Lines;
use kebitx_build::mojang;
use kebitx_core::analyze::is_resource_pack;
use kebitx_core::behavior::is_behavior_pack;
use kebitx_core::filesystem::read_limited;
use kebitx_core::manifest::{pack_at, world_packs};
use kebitx_core::view::image_key;
use kebitx_java::{is_java, is_mod_folder, JavaAssets};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Bedrock's folders, the ones people work on first.
const BEDROCK: [(&str, &str); 5] = [
    ("development_behavior_packs", "Dev behavior pack"),
    ("development_resource_packs", "Dev resource pack"),
    ("minecraftWorlds", "World"),
    ("behavior_packs", "Behavior pack"),
    ("resource_packs", "Resource pack"),
];

/// A name is a line of a text file: this much is more than enough.
const NAME_MAX_BYTES: u64 = 4096;

/// Something that can be analysed.
pub struct Place {
    pub what: &'static str,
    pub name: String,
    pub path: PathBuf,
    /// When a world was last saved.
    pub saved: Option<SystemTime>,
}

impl Place {
    fn new(what: &'static str, name: String, path: PathBuf) -> Self {
        let world = what == "World" || what == "Java world";
        let saved = world
            .then(|| fs::metadata(path.join("level.dat")).ok()?.modified().ok())
            .flatten();
        Place {
            what,
            name,
            path,
            saved,
        }
    }
}

/// How long ago that was, as people say it. `None` if it is not in the past.
fn ago(then: SystemTime, now: SystemTime) -> Option<String> {
    use kebitx_core::i18n::{tf, tr};
    let minutes = now.duration_since(then).ok()?.as_secs() / 60;
    let (hours, days) = (minutes / 60, minutes / 60 / 24);
    Some(match (minutes, hours, days) {
        (0..60, ..) => tf(tr("{0} min ago"), &[&minutes]),
        (_, 0..48, _) => tf(tr("{0} h ago"), &[&hours]),
        (.., 0..60) => tf(tr("{0} days ago"), &[&days]),
        _ => tf(tr("{0} months ago"), &[&(days / 30)]),
    })
}

fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// A name as people read it: no colour codes and no tabs. `None` when nothing is
/// left, or it is a translation key and not a name.
fn readable(name: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = name.chars();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            '\t' | '\r' | '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    let out = out.trim();
    (!out.is_empty() && !out.starts_with("pack.")).then(|| out.to_string())
}

pub(crate) fn world_name(world: &Path) -> String {
    read_limited(&world.join("levelname.txt"), NAME_MAX_BYTES)
        .ok()
        .and_then(|bytes| readable(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_else(|| folder_name(world))
}

fn pack_name(pack: &Path) -> String {
    readable(&pack_at(pack).manifest.name).unwrap_or_else(|| folder_name(pack))
}

/// The picture a world or a pack shows in the game, for `kebitx_view_open`.
fn icon_of(path: &Path) -> Option<String> {
    if path.is_file() {
        return Some(image_key(&format!("{}!/pack.png", path.display())));
    }
    let names = ["world_icon.jpeg", "pack_icon.png", "icon.png", "pack.png"];
    let there = names.iter().map(|n| path.join(n)).find(|f| f.is_file());
    there.map(|f| image_key(&f.display().to_string()))
}

/// Everything under these game folders that can be given a verdict or read, so a
/// world only if it uses packs or has saved data: the ones people use most first; within each
/// kind, worlds from the last one played, and packs by name.
pub fn find(bedrock: &[PathBuf], java: &[PathBuf]) -> Vec<Place> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |out: &mut Vec<Place>, mut found: Vec<Place>| {
        found.retain(|p| seen.insert(p.path.clone()));
        found.sort_by_cached_key(|p| (std::cmp::Reverse(p.saved), p.name.to_lowercase()));
        out.append(&mut found);
    };

    let mods = java
        .iter()
        .map(|dir| dir.join("mods"))
        .filter(|mods| is_mod_folder(mods))
        .map(|path| {
            let name = kebitx_core::i18n::tr("Java mods").to_string();
            Place::new("Mods folder", name, path)
        })
        .collect();
    add(&mut out, mods);

    for (folder, what) in BEDROCK {
        let is_world = folder == "minecraftWorlds";
        let found = bedrock
            .iter()
            .flat_map(|root| children(&root.join(folder)))
            .filter(|p| {
                if is_world {
                    p.is_dir()
                        && (!world_packs(p).is_empty() || p.join("db").join("CURRENT").is_file())
                } else {
                    is_resource_pack(p) || is_behavior_pack(p)
                }
            })
            .map(|path| {
                let name = if is_world { world_name } else { pack_name };
                Place::new(what, name(&path), path)
            })
            .collect();
        add(&mut out, found);
    }

    let java_worlds = java
        .iter()
        .flat_map(|dir| children(&dir.join("saves")))
        .filter(|p| kebitx_world::java::is_world(p))
        .map(|path| Place::new("Java world", folder_name(&path), path))
        .collect();
    add(&mut out, java_worlds);

    let packs = java
        .iter()
        .flat_map(|dir| children(&dir.join("resourcepacks")))
        .filter(|p| is_java(p))
        .map(|path| Place::new("Java resource pack", folder_name(&path), path))
        .collect();
    add(&mut out, packs);
    out
}

/// The report of `kebitx_places`: one note per place, as
/// `what\tname\tpath\tmore\tview`: `more` is how long ago a world was played, and `view` its
/// picture, for `kebitx_view_open`; what it does not have is empty, or not there. A
/// `what` of `Shortcut` is a game folder to browse from, and not to analyse.
pub fn places_json() -> String {
    let java = JavaAssets::launcher_dirs();
    let now = SystemTime::now();
    let mut notes: Vec<String> = find(&mojang::all_roots(), &java)
        .into_iter()
        .map(|p| {
            let more = p.saved.and_then(|s| ago(s, now)).unwrap_or_default();
            let view = icon_of(&p.path).unwrap_or_default();
            let note = format!(
                "{}\t{}\t{}\t{more}\t{view}",
                p.what,
                p.name,
                p.path.display()
            );
            note.trim_end_matches('\t').to_string()
        })
        .collect();
    let shortcuts = mojang::com_mojang()
        .into_iter()
        .chain(java.into_iter().find(|dir| dir.is_dir()));
    notes
        .extend(shortcuts.map(|dir| format!("Shortcut\t{}\t{}", folder_name(&dir), dir.display())));
    Lines {
        kind: "Places".to_string(),
        broken: 0,
        summary: Vec::new(),
        problems: Vec::new(),
        notes,
        extra: Vec::new(),
    }
    .json(Path::new(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(path, text).expect("a file");
    }

    fn pack_of(kind: &str, root: &Path, name: &str) {
        write(
            root.join("manifest.json"),
            &format!(
                r#"{{"header":{{"name":"{name}","uuid":"u"}},"modules":[{{"type":"{kind}"}}]}}"#
            ),
        );
    }

    fn pack(root: &Path, name: &str) {
        pack_of("resources", root, name);
    }

    #[test]
    fn finds_what_can_be_analysed_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("kebitx-places-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mojang = dir.join("com.mojang");
        pack(&mojang.join("development_resource_packs/z"), "§aZed");
        pack(&mojang.join("development_resource_packs/a"), "Able");
        pack(&mojang.join("resource_packs/keyed"), "pack.name");
        pack_of("data", &mojang.join("behavior_packs/logic"), "Logic");
        // no manifest: not a pack, whatever its folder says
        fs::create_dir_all(mojang.join("development_resource_packs/empty")).expect("a folder");
        write(mojang.join("minecraftWorlds/Xy12/level.dat"), "");
        write(
            mojang.join("minecraftWorlds/Xy12/levelname.txt"),
            "My world\n",
        );
        pack(
            &mojang.join("minecraftWorlds/Xy12/resource_packs/own"),
            "Own",
        );
        write(mojang.join("minecraftWorlds/nameless/level.dat"), "");
        pack(
            &mojang.join("minecraftWorlds/nameless/resource_packs/own"),
            "Own",
        );
        // one played long before: it comes after
        let old = SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
        fs::File::options()
            .write(true)
            .open(mojang.join("minecraftWorlds/nameless/level.dat"))
            .and_then(|f| f.set_modified(old))
            .expect("a time");
        // a world with no packs in its folder: the same
        write(mojang.join("minecraftWorlds/bare/level.dat"), "");
        // its lists are all it has, and they name an installed pack
        write(
            mojang.join("minecraftWorlds/listed/world_resource_packs.json"),
            r#"[{"pack_id": "u"}]"#,
        );

        let java = dir.join(".minecraft");
        write(java.join("mods/a.jar"), "");
        write(java.join("resourcepacks/faithful.zip"), "");
        write(java.join("resourcepacks/notes.txt"), "");

        // the same root twice stays one list
        let places = find(&[mojang.clone(), mojang], &[java]);
        let got: Vec<(&str, &str)> = places.iter().map(|p| (p.what, p.name.as_str())).collect();
        assert_eq!(
            got,
            [
                ("Mods folder", "Java mods"),
                ("Dev resource pack", "Able"),
                ("Dev resource pack", "Zed"),
                ("World", "My world"),
                ("World", "nameless"),
                ("World", "listed"),
                ("Behavior pack", "Logic"),
                ("Resource pack", "keyed"),
                ("Java resource pack", "faithful.zip"),
            ]
        );
        fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn times_are_said_as_people_do() {
        let now = SystemTime::now();
        let said = |minutes: u64| ago(now - Duration::from_secs(minutes * 60), now).unwrap();
        assert_eq!(said(0), "0 min ago");
        assert_eq!(said(59), "59 min ago");
        assert_eq!(said(60), "1 h ago");
        assert_eq!(said(47 * 60), "47 h ago");
        assert_eq!(said(48 * 60), "2 days ago");
        assert_eq!(said(60 * 24 * 60), "2 months ago");
        assert_eq!(ago(now + Duration::from_secs(60), now), None);
    }

    #[test]
    fn no_game_is_an_empty_list() {
        let missing = std::env::temp_dir().join("kebitx-places-not-there");
        assert!(find(
            std::slice::from_ref(&missing),
            std::slice::from_ref(&missing)
        )
        .is_empty());
    }
}

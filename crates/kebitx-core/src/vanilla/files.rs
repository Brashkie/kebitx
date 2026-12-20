//! The game's own files, by content, as the game stacks them.
//!
//! The catalog answers "does the game have it"; some questions need the
//! bytes (the pixels of a texture, the text of `en_US.lang`). Layers are
//! applied in version order — `vanilla`, then `vanilla_1.14`, ...,
//! `vanilla_1.26.50` — so a file a newer layer patches is the newer one,
//! as in the game. (Sorting the folder names as text would put `1.9` after
//! `1.21`.) A suffix that is not a version (`vanilla_base`) is a base: it goes
//! below everything. An EMPTY file is no content: bundles index some files
//! with zero bytes while the real text is loose (`texts/en_US.lang`).

use super::brarchive::{self, Brarchive};
use crate::par::par_map;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The layer folders of `data/resource_packs`: bases first, then `vanilla`,
/// then by version.
pub fn ordered_layers(install: &Path) -> Vec<PathBuf> {
    ordered_layers_in(install, PackKind::Resource)
}

/// Which of the game's pack stacks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PackKind {
    Resource,
    Behavior,
}

/// The layer folders of one stack, in the order the game applies them.
pub fn ordered_layers_in(install: &Path, kind: PackKind) -> Vec<PathBuf> {
    let folder = match kind {
        PackKind::Resource => "resource_packs",
        PackKind::Behavior => "behavior_packs",
    };
    let mut layers = match (
        super::stack_dir(install, folder),
        super::samples_layer(install, folder),
    ) {
        (Some(dir), _) => super::layers(&dir),
        (None, Some(single)) => vec![single],
        _ => Vec::new(),
    };
    let key = |p: &PathBuf| -> (u8, Vec<u32>) {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match name.strip_prefix("vanilla_") {
            None => (1, Vec::new()),
            Some(v) => match v
                .split('.')
                .map(|x| x.parse::<u32>())
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(version) => (2, version),
                Err(_) => (0, Vec::new()),
            },
        }
    };
    layers.sort_by_key(key);
    layers
}

/// Where files are, and their place in the pack: the file's, or the folder the bundle stands for.
enum Source {
    Loose { file: PathBuf, rel: String },
    Bundle { bundle: PathBuf, folder: String },
}

/// How long a list of the game's files is good for. What is asked of the game is asked in one go,
/// question after question, and going through its folders for each was most of the time.
const LISTED_FOR: std::time::Duration = std::time::Duration::from_secs(2);

type Listed = (Instant, PathBuf, PackKind, Arc<Vec<Source>>);
static LISTED: Mutex<Vec<Listed>> = Mutex::new(Vec::new());

/// Every source of one stack, older layers first.
fn sources(install: &Path, kind: PackKind) -> Arc<Vec<Source>> {
    // held while listing: whoever asks for the same meanwhile waits for it
    let mut listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    listed.retain(|(at, ..)| at.elapsed() < LISTED_FOR);
    if let Some((.., all)) = listed
        .iter()
        .find(|(_, of, what, _)| of == install && *what == kind)
    {
        return Arc::clone(all);
    }
    let all: Vec<Source> = par_map(&ordered_layers_in(install, kind), |layer| {
        let loose = super::catalog::loose_files(layer).into_iter().map(|file| {
            let rel = file
                .strip_prefix(layer)
                .map(|r| r.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
                .unwrap_or_default();
            Source::Loose { file, rel }
        });
        let bundles = brarchive::bundles(layer).into_iter().map(|bundle| {
            let folder = brarchive::folder_of(layer, &bundle);
            Source::Bundle { bundle, folder }
        });
        loose.chain(bundles).collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect();
    let all = Arc::new(all);
    listed.push((
        Instant::now(),
        install.to_path_buf(),
        kind,
        Arc::clone(&all),
    ));
    all
}

/// `f` applied to every game file whose pack-relative, lowercased path
/// `wanted` accepts; for a path several layers have, the top layer's result.
/// Files are read and `f` runs on every core.
pub fn map_files<T: Send>(
    install: &Path,
    wanted: impl Fn(&str) -> bool + Sync,
    f: impl Fn(&str, &[u8]) -> Option<T> + Sync,
) -> HashMap<String, T> {
    map_files_in(install, PackKind::Resource, wanted, f)
}

/// One file of the resource packs, by its path in them in small letters: the newest there is.
pub fn read_one(install: &Path, rel: &str) -> Option<Vec<u8>> {
    let (folder, _) = rel.rsplit_once('/')?;
    if rel.split('/').any(|p| p == "..") {
        return None;
    }
    let full = |b: &Vec<u8>| !b.is_empty();
    ordered_layers(install).iter().rev().find_map(|layer| {
        crate::filesystem::read_limited(&layer.join(rel), crate::filesystem::MAX_ASSET_BYTES)
            .ok()
            .filter(full)
            .or_else(|| {
                // a bundle may stand for this folder, or for one this is in
                folder
                    .match_indices('/')
                    .map(|(i, _)| i)
                    .chain([folder.len()])
                    .find_map(|end| {
                        let bundle = layer
                            .join("__brarchive")
                            .join(format!("{}.brarchive", &folder[..end]));
                        let inner = rel[end + 1..].to_string();
                        let archive = bundle.is_file().then(|| Brarchive::open(&bundle).ok())??;
                        archive
                            .read_matching(|n| n.eq_ignore_ascii_case(&inner))
                            .pop()
                            .map(|(_, b)| b)
                    })
                    .filter(full)
            })
    })
}

/// `map_files` over either stack.
pub fn map_files_in<T: Send>(
    install: &Path,
    kind: PackKind,
    wanted: impl Fn(&str) -> bool + Sync,
    f: impl Fn(&str, &[u8]) -> Option<T> + Sync,
) -> HashMap<String, T> {
    let mut map = HashMap::new();
    for (k, v) in in_order(install, kind, wanted, f) {
        map.insert(k, v); // later sources are higher layers
    }
    map
}

/// `f` on every copy of the wanted files, older layers first: for what the game adds up
/// layer by layer (`blocks.json`), where a newer file holds only what it changes.
pub fn every_layer<T: Send>(
    install: &Path,
    kind: PackKind,
    wanted: impl Fn(&str) -> bool + Sync,
    f: impl Fn(&str, &[u8]) -> Option<T> + Sync,
) -> Vec<T> {
    in_order(install, kind, wanted, f)
        .into_iter()
        .map(|(_, v)| v)
        .collect()
}

fn in_order<T: Send>(
    install: &Path,
    kind: PackKind,
    wanted: impl Fn(&str) -> bool + Sync,
    f: impl Fn(&str, &[u8]) -> Option<T> + Sync,
) -> Vec<(String, T)> {
    let sources = sources(install, kind);
    // 1. the wanted files' bytes, source by source (reading is quick)
    let read = par_map(&sources, |s| {
        let mut out: Vec<(String, Vec<u8>)> = Vec::new();
        match s {
            Source::Loose { file, rel } => {
                if wanted(rel) {
                    if let Ok(bytes) =
                        crate::filesystem::read_limited(file, crate::filesystem::MAX_ASSET_BYTES)
                    {
                        out.push((rel.clone(), bytes));
                    }
                }
            }
            Source::Bundle { bundle, folder } => {
                let Ok(archive) = Brarchive::open(bundle) else {
                    return out;
                };
                let full = |n: &str| format!("{folder}/{n}").to_ascii_lowercase();
                for (name, bytes) in archive.read_matching(|n| wanted(&full(n))) {
                    out.push((full(&name), bytes));
                }
            }
        }
        out
    });
    // 2. `f` file by file on every core: a bundle holds thousands of files,
    //    and running `f` on them inside its source kept one core busy while
    //    the others waited (decoding the game's textures: 1.3 s -> 0.3 s)
    let files: Vec<(String, Vec<u8>)> = read
        .into_iter()
        .flatten()
        .filter(|(_, b)| !b.is_empty())
        .collect();
    let results = par_map(&files, |(rel, bytes)| f(rel, bytes));
    files
        .into_iter()
        .zip(results)
        .filter_map(|((k, _), v)| Some((k, v?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_sort_by_version_not_text() {
        let tmp = std::env::temp_dir().join(format!("kebitx-layers-{}", std::process::id()));
        for l in [
            "vanilla_1.9",
            "vanilla",
            "vanilla_base",
            "vanilla_1.21.0",
            "vanilla_1.14",
        ] {
            std::fs::create_dir_all(tmp.join("data/resource_packs").join(l)).unwrap();
        }
        let names: Vec<String> = ordered_layers(&tmp)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(
            names,
            [
                "vanilla_base",
                "vanilla",
                "vanilla_1.9",
                "vanilla_1.14",
                "vanilla_1.21.0"
            ]
        );
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn a_server_and_mojangs_samples_are_sources_too() {
        let tmp = std::env::temp_dir().join(format!("kebitx-layouts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        // a dedicated server: the stacks at its root
        let server = tmp.join("server");
        for l in ["vanilla", "vanilla_1.21.0"] {
            std::fs::create_dir_all(server.join("resource_packs").join(l)).unwrap();
        }
        // Mojang's samples: one layer per stack
        let samples = tmp.join("samples");
        std::fs::create_dir_all(samples.join("resource_pack")).unwrap();
        std::fs::create_dir_all(samples.join("behavior_pack")).unwrap();
        assert!(super::super::is_source(&server) && super::super::is_source(&samples));
        assert_eq!(ordered_layers(&server).len(), 2);
        assert_eq!(
            ordered_layers(&samples),
            vec![samples.join("resource_pack")]
        );
        assert_eq!(
            ordered_layers_in(&samples, PackKind::Behavior),
            vec![samples.join("behavior_pack")]
        );
        assert!(!super::super::is_source(&tmp));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn a_gdk_install_says_its_version_in_its_config() {
        let tmp = std::env::temp_dir().join(format!("kebitx-gdk-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("Content")).unwrap();
        std::fs::write(
            tmp.join("Content/MicrosoftGame.Config"),
            "<Game configVersion=\"1\">\n  <Identity Name=\"Microsoft.MinecraftUWP\"\n    Publisher=\"CN=Microsoft\"\n    Version=\"1.26.5203.0\" />\n</Game>",
        )
        .unwrap();
        assert_eq!(super::super::game_version(&tmp.join("Content")), "1.26.52");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

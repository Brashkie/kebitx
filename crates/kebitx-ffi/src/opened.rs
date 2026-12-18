//! A file made for the game (`.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate`, or a
//! `.zip` of a pack): read from a copy of what it holds, in kebitx's own cache. The
//! file itself is never written to; a repair goes to the copy, which is then packaged.

use kebitx_core::codec::zip::ZipArchive;
use kebitx_core::vanilla::catalog::cache_dir;
use kebitx_migrate::input::extract;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Copies older than this go away when another file is opened.
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Is it a file that holds packs or a world of Bedrock?
pub fn is_one(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    match extension(path).as_str() {
        "mcpack" | "mcaddon" | "mcworld" | "mctemplate" => true,
        // a Java pack is a .zip too, and is read in place
        "zip" => ZipArchive::open(path).is_ok_and(|zip| {
            let near = |name: &str| {
                let depth = name.matches('/').count();
                depth <= 1 && name.ends_with("manifest.json")
            };
            !zip.contains("pack.mcmeta") && zip.names().any(|n| near(n))
        }),
        _ => false,
    }
}

fn home() -> PathBuf {
    cache_dir().join("opened")
}

/// Is this folder a copy made here?
pub fn is_copy(root: &Path) -> bool {
    root.starts_with(home())
}

/// The folder to read instead of the file: a fresh copy of what it holds.
pub fn open(path: &Path) -> Result<PathBuf, String> {
    let home = home();
    forget_old(&home);
    let key = kebitx_core::codec::crc32(path.to_string_lossy().as_bytes());
    let place = home.join(format!("{key:08x}"));
    if place.exists() {
        std::fs::remove_dir_all(&place).map_err(|e| e.to_string())?;
    }
    let name = path
        .file_stem()
        .map(|n| n.to_string_lossy().trim().to_string())
        .filter(|n| !n.is_empty() && !n.ends_with('.'))
        .unwrap_or_else(|| "pack".to_string());
    let root = place.join(name);
    let done = std::fs::create_dir_all(&root)
        .map_err(|e| e.to_string())
        .and_then(|()| extract(path, &root))
        .and_then(|()| open_inner(&root));
    if let Err(why) = done {
        let _ = std::fs::remove_dir_all(&place);
        return Err(why);
    }
    Ok(inside(root))
}

/// An add-on is often a file with a file for each pack.
fn open_inner(root: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(root).map_err(|e| e.to_string())?;
    let inner: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && matches!(extension(p).as_str(), "mcpack" | "mcworld"))
        .collect();
    for file in inner {
        let into = file.with_extension("");
        std::fs::create_dir_all(&into).map_err(|e| e.to_string())?;
        extract(&file, &into)?;
        std::fs::remove_file(&file).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Where what it holds starts: many have everything in one folder.
fn inside(root: PathBuf) -> PathBuf {
    let here = |p: &Path| p.join("manifest.json").is_file() || p.join("level.dat").is_file();
    if here(&root) {
        return root;
    }
    let entries: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    match entries.as_slice() {
        [only] if here(only) => only.clone(),
        _ => root,
    }
}

fn forget_old(home: &Path) {
    let Ok(entries) = std::fs::read_dir(home) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > KEPT);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kebitx_build::zip::write_zip;

    const MANIFEST: &str = r#"{"format_version":2,"header":{"name":"x","uuid":"9f1c2d3e-0000-4000-8000-000000000001","version":[1,0,0]},"modules":[{"type":"resources","uuid":"9f1c2d3e-0000-4000-8000-000000000002","version":[1,0,0]}]}"#;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kebitx-opened-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn zip(to: &Path, entries: &[(&str, &Path)]) {
        let entries: Vec<(String, PathBuf)> = entries
            .iter()
            .map(|(n, p)| (n.to_string(), p.to_path_buf()))
            .collect();
        write_zip(to, &entries).unwrap();
    }

    #[test]
    fn a_pack_file_is_read_from_a_copy_and_stays_as_it_was() {
        let dir = folder("pack");
        let manifest = dir.join("manifest.json");
        std::fs::write(&manifest, MANIFEST).unwrap();
        // all in one folder, as many are shared
        let file = dir.join("My pack.mcpack");
        zip(&file, &[("inner/manifest.json", &manifest)]);
        let before = std::fs::read(&file).unwrap();
        assert!(is_one(&file) && !is_one(&dir) && !is_one(&manifest));
        let root = open(&file).unwrap();
        assert!(root.join("manifest.json").is_file() && is_copy(&root));
        assert!(!is_copy(&dir));
        assert_eq!(std::fs::read(&file).unwrap(), before);

        // an add-on with a file for each pack
        let addon = dir.join("all.mcaddon");
        zip(&addon, &[("a.mcpack", &file), ("b.mcpack", &file)]);
        let root = open(&addon).unwrap();
        assert!(root.join("a").is_dir() && root.join("b").is_dir());
        assert!(!root.join("a.mcpack").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_cannot_be_opened_leaves_nothing() {
        let dir = folder("bad");
        let file = dir.join("broken.mcworld");
        std::fs::write(&file, b"this is no archive").unwrap();
        assert!(open(&file).is_err());
        let key = kebitx_core::codec::crc32(file.to_string_lossy().as_bytes());
        assert!(!home().join(format!("{key:08x}")).exists());
        // a Java pack stays one
        let meta = dir.join("pack.mcmeta");
        std::fs::write(&meta, "{}").unwrap();
        let java = dir.join("java.zip");
        zip(&java, &[("pack.mcmeta", &meta)]);
        assert!(!is_one(&java));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

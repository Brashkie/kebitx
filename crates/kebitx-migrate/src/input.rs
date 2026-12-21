//! What `kebitx migrate` is given: a folder, or a `.jar` / `.zip` (a mod, a zipped pack), read where it
//! is. An archive is read in memory and never written out: a game's `.jar` has 34 000 files, and
//! creating them one by one, and taking them away, was nine tenths of the time.
//!
//! The archive is untrusted: an entry whose name would land outside the
//! folder (`..`, an absolute path, a drive letter) is refused, as is an
//! archive too large to be a pack or a mod.

use kebitx_core::codec::zip::ZipArchive;
use kebitx_core::filesystem::{all_files, read_limited, MAX_TEXT_BYTES};
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};

/// Above this much, an archive is not a pack or a mod.
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRY: u64 = 256 * 1024 * 1024;

/// What is read: a folder, or an archive.
pub struct Input {
    /// The folder, or the archive.
    pub path: PathBuf,
    archive: Option<Archive>,
}

struct Archive {
    zip: ZipArchive,
    /// Each file, by its name as a folder would have it (`/` between folders), and as the archive has it.
    names: HashMap<String, String>,
    files: Vec<String>,
}

impl Input {
    /// A folder, read where it is, whether or not it is there: a file of one that is not is not found.
    pub fn folder(path: &Path) -> Input {
        Input {
            path: path.to_path_buf(),
            archive: None,
        }
    }

    /// Every file, relative to the root, with `/` between folders.
    pub fn files(&self) -> Vec<String> {
        match &self.archive {
            Some(a) => a.files.clone(),
            None => all_files(&self.path)
                .iter()
                .filter_map(|f| {
                    f.strip_prefix(&self.path)
                        .ok()
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                })
                .collect(),
        }
    }

    /// A file's bytes, if they are no more than `limit`.
    pub fn read_limited(&self, rel: &str, limit: u64) -> Option<Vec<u8>> {
        match &self.archive {
            Some(a) => a.zip.read(a.names.get(rel)?, limit).ok(),
            None => read_limited(&self.path.join(rel), limit).ok(),
        }
    }

    /// A file's bytes, whatever its size.
    pub fn read(&self, rel: &str) -> Option<Vec<u8>> {
        match &self.archive {
            Some(_) => self.read_limited(rel, MAX_ENTRY),
            None => std::fs::read(self.path.join(rel)).ok(),
        }
    }

    /// A text file, as `kebitx_core::filesystem::read_text` reads one.
    pub fn read_text(&self, rel: &str) -> io::Result<String> {
        match &self.archive {
            Some(_) => {
                let bytes = self
                    .read_limited(rel, MAX_TEXT_BYTES)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, rel.to_string()))?;
                String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
            }
            None => kebitx_core::filesystem::read_text(&self.path.join(rel)),
        }
    }

    /// An image's width and height, told by its content.
    pub fn dimensions(&self, rel: &str) -> Option<(u32, u32)> {
        match &self.archive {
            Some(_) => {
                let tga = rel.to_ascii_lowercase().ends_with(".tga");
                kebitx_core::image::size_of_bytes(&self.read(rel)?, tga)
            }
            None => kebitx_core::image::dimensions(&self.path.join(rel)),
        }
    }

    /// Whether a folder of this name is there, with something in it.
    pub fn has_dir(&self, rel: &str) -> bool {
        match &self.archive {
            Some(a) => {
                let inside = format!("{}/", rel.trim_end_matches('/'));
                a.files.iter().any(|f| f.starts_with(&inside))
            }
            None => self.path.join(rel).is_dir(),
        }
    }

    /// The folders directly in this one.
    pub fn folders_in(&self, rel: &str) -> BTreeSet<String> {
        match &self.archive {
            Some(a) => {
                let inside = format!("{}/", rel.trim_end_matches('/'));
                a.files
                    .iter()
                    .filter_map(|f| f.strip_prefix(&inside)?.split_once('/'))
                    .map(|(dir, _)| dir.to_string())
                    .collect()
            }
            None => std::fs::read_dir(self.path.join(rel))
                .map(|d| {
                    d.flatten()
                        .filter(|e| e.path().is_dir())
                        .map(|e| e.file_name().to_string_lossy().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// A file, copied to `to`.
    pub fn copy_to(&self, rel: &str, to: &Path) -> io::Result<()> {
        match &self.archive {
            Some(_) => {
                let bytes = self
                    .read(rel)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, rel.to_string()))?;
                std::fs::write(to, bytes)
            }
            None => std::fs::copy(self.path.join(rel), to).map(|_| ()),
        }
    }

    /// What is read, as kebitx-java sees a mod.
    pub fn java_source(&self) -> Option<kebitx_java::Source> {
        match &self.archive {
            Some(_) => kebitx_java::Source::open(&self.path).ok(),
            None => Some(kebitx_java::Source::Dir(self.path.clone())),
        }
    }
}

/// Is this entry name safe to write under a folder?
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.starts_with('\\')
        && !name.contains(':')
        && !name.split(['/', '\\']).any(|part| part == "..")
}

pub fn open(path: &Path) -> Result<Input, String> {
    if path.is_dir() {
        return Ok(Input::folder(path));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "jar" | "zip") {
        return Err(format!("{}: not a folder, .jar or .zip", path.display()));
    }
    let zip = ZipArchive::open(path)?;
    let names = checked_names(&zip, path)?;
    let zip = zip.in_memory()?;
    // as a folder has them: `/` between folders, and one file of each name
    let mut by_name = HashMap::new();
    for name in names {
        by_name.entry(name.replace('\\', "/")).or_insert(name);
    }
    let mut files: Vec<String> = by_name.keys().cloned().collect();
    files.sort();
    Ok(Input {
        path: path.to_path_buf(),
        archive: Some(Archive {
            zip,
            names: by_name,
            files,
        }),
    })
}

/// The files of an archive, once every name and the total size are checked: nothing that would land
/// outside a folder, and no more than a pack or a mod is (`read` refuses an entry whose real size is
/// not the one declared, so the declared sizes bound what is read).
fn checked_names(zip: &ZipArchive, path: &Path) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = zip.names().filter(|n| !n.ends_with('/')).cloned().collect();
    names.sort();
    let mut total = 0u64;
    for name in &names {
        if !safe_name(name) {
            return Err(format!(
                "{}: entry {name:?} would land outside the folder: refused",
                path.display()
            ));
        }
        total = total.saturating_add(zip.size(name).unwrap_or(u64::MAX));
        if total > MAX_TOTAL {
            return Err(format!(
                "{}: larger than a pack or a mod can be",
                path.display()
            ));
        }
    }
    Ok(names)
}

/// Writes everything an archive holds under `root`. Nothing is written when a name
/// in it would land outside, or when it is larger than a pack, a mod or a world for sharing is.
pub fn extract(path: &Path, root: &Path) -> Result<(), String> {
    let zip = ZipArchive::open(path)?;
    let names = checked_names(&zip, path)?;
    // the folders, once each
    let dirs: BTreeSet<PathBuf> = names
        .iter()
        .filter_map(|n| root.join(n).parent().map(Path::to_path_buf))
        .collect();
    for dir in &dirs {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // decoding and writing on every core: creating thousands of small files one after the other
    // was most of the time
    let zip = zip.in_memory()?;
    let written = kebitx_core::par::par_map(&names, |name| {
        let bytes = zip.read(name, MAX_ENTRY)?;
        std::fs::write(root.join(name), bytes).map_err(|e| format!("{name}: {e}"))
    });
    if let Some(e) = written.into_iter().find_map(Result::err) {
        return Err(e);
    }
    Ok(())
}

/// A mod's loader and name, from its metadata file.
pub fn mod_meta(input: &Input) -> Option<(&'static str, String)> {
    let m = kebitx_java::meta::read(&input.java_source()?)?;
    let name = m.display_name();
    Some((m.loader, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_entry_names_are_refused() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "C:/windows/x",
            "\\\\server\\x",
            "..\\x",
            "",
        ] {
            assert!(!safe_name(bad), "{bad}");
        }
        for good in [
            "assets/demo/lang/en_us.json",
            "fabric.mod.json",
            "a/b/c.class",
        ] {
            assert!(safe_name(good), "{good}");
        }
    }
}

//! Where the game keeps its `com.mojang` folder.
//!
//! `KEBITX_COM_MOJANG` names it on any system; Android's is found from a
//! terminal on the device. Two layouts exist on Windows. The current launcher keeps packs under
//! `%APPDATA%\Minecraft Bedrock\Users\Shared\games\com.mojang`; the old UWP
//! package kept everything under its `LocalState`. The first candidate that
//! already has `development_behavior_packs` wins; otherwise the first that
//! exists.

use std::env;
use std::path::PathBuf;

pub fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    // any system: named by hand
    if let Some(d) = env::var_os("KEBITX_COM_MOJANG") {
        out.push(PathBuf::from(d));
    }
    // Android (from a terminal on the device)
    out.push(PathBuf::from(
        "/storage/emulated/0/Android/data/com.mojang.minecraftpe/files/games/com.mojang",
    ));
    if let Some(appdata) = env::var_os("APPDATA") {
        out.push(
            PathBuf::from(appdata)
                .join("Minecraft Bedrock")
                .join("Users")
                .join("Shared")
                .join("games")
                .join("com.mojang"),
        );
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        out.push(
            PathBuf::from(local)
                .join("Packages")
                .join("Microsoft.MinecraftUWP_8wekyb3d8bbwe")
                .join("LocalState")
                .join("games")
                .join("com.mojang"),
        );
    }
    out
}

/// Every `com.mojang` folder that exists: the candidates, and each player's own
/// under the current launcher, where their worlds are.
pub fn all_roots() -> Vec<PathBuf> {
    let mut out = candidates();
    if let Some(appdata) = env::var_os("APPDATA") {
        let users = PathBuf::from(appdata)
            .join("Minecraft Bedrock")
            .join("Users");
        if let Ok(entries) = std::fs::read_dir(users) {
            out.extend(
                entries
                    .flatten()
                    .map(|e| e.path().join("games").join("com.mojang"))
                    .filter(|p| !out.contains(p))
                    .collect::<Vec<_>>(),
            );
        }
    }
    out.retain(|p| p.is_dir());
    out
}

pub fn com_mojang() -> Option<PathBuf> {
    choose(
        env::var_os("KEBITX_COM_MOJANG").map(PathBuf::from),
        &candidates(),
    )
}

/// The folder named by hand if it is there, whatever the others have; then as said above.
fn choose(named: Option<PathBuf>, c: &[PathBuf]) -> Option<PathBuf> {
    if let Some(named) = named.filter(|p| p.is_dir()) {
        return Some(named);
    }
    c.iter()
        .find(|p| p.join("development_behavior_packs").is_dir())
        .or_else(|| c.iter().find(|p| p.is_dir()))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_named_by_hand_wins_over_one_already_in_use() {
        let dir = env::temp_dir().join(format!("kebitx-mojang-{}", std::process::id()));
        let (named, used) = (dir.join("named"), dir.join("used"));
        std::fs::create_dir_all(&named).unwrap();
        std::fs::create_dir_all(used.join("development_behavior_packs")).unwrap();
        let all = [named.clone(), used.clone()];
        assert_eq!(choose(Some(named.clone()), &all), Some(named.clone()));
        // not named, or not there: the one in use, as ever
        assert_eq!(choose(None, &all), Some(used.clone()));
        assert_eq!(choose(Some(dir.join("gone")), &all), Some(used));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

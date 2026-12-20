//! A world, or a Java pack, converted to the other edition, straight into the game's own worlds: always a new one, and
//! the one it comes from is only read.

use crate::{cancelled, Lines};
use kebitx_build::mojang;
use kebitx_core::i18n::{tf, tr};
use kebitx_core::json::Json;
use kebitx_java::modset::Progress;
use kebitx_java::JavaAssets;
use kebitx_migrate::beings::BeingsReport;
use kebitx_migrate::held::HeldReport;
use kebitx_migrate::terrain::{ConvertError, ConvertOptions};
use kebitx_migrate::whole::{self, Outcome, Request, Stage};
use kebitx_migrate::Verdict;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn is_bedrock(world: &Path) -> bool {
    world.join("db").join("CURRENT").is_file() && world.join("level.dat").is_file()
}

fn folder_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// The Bedrock worlds a conversion from Java can start from, the smallest first: a world just
/// made is what it needs. Not those kebitx made, which are not the game's own.
fn templates(roots: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(u64, String, PathBuf)> = roots
        .iter()
        .filter_map(|root| std::fs::read_dir(root.join("minecraftWorlds")).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path()))
        .filter(|world| is_bedrock(world))
        .map(|world| {
            (
                folder_size(&world.join("db")),
                crate::places::world_name(&world),
                world,
            )
        })
        .filter(|(_, name, _)| !name.contains("(kebitx"))
        .collect();
    found.sort();
    found.dedup_by(|a, b| a.2 == b.2);
    found.into_iter().map(|(_, n, w)| (n, w)).collect()
}

/// Where Java keeps its worlds.
fn java_worlds(launchers: &[PathBuf]) -> Option<PathBuf> {
    launchers
        .iter()
        .find(|dir| dir.join("versions").is_dir() || dir.join("saves").is_dir())
        .map(|dir| dir.join("saves"))
}

fn nothing(root: &Path, kind: &str, why: String) -> String {
    Lines {
        kind: tr(kind).to_string(),
        broken: 0,
        summary: vec![why],
        problems: Vec::new(),
        notes: Vec::new(),
        extra: vec![("nothing".to_string(), Json::Bool(true))],
    }
    .json(root)
}

const FAILED: &str = "It could not be converted";

/// Can this be converted at all?
fn is_pack(root: &Path) -> bool {
    !kebitx_java::is_mod_folder(root) && kebitx_java::is_java(root)
}

/// The folders a pack of this name can have, among the ones the game reads while a pack is worked
/// on: free in both, so that its two halves have the same name.
fn pack_folders(game: &Path, name: &str) -> (PathBuf, PathBuf) {
    let resource = game.join("development_resource_packs");
    let behavior = game.join("development_behavior_packs");
    let mut tried = name.to_string();
    for n in 2.. {
        if !resource.join(&tried).exists() && !behavior.join(&tried).exists() {
            break;
        }
        tried = format!("{name} {n}");
    }
    (resource.join(&tried), behavior.join(&tried))
}

fn pack_name(root: &Path) -> String {
    let name = if root.is_dir() {
        root.file_name()
    } else {
        root.file_stem()
    };
    whole::new_name(&name.map(|n| n.to_string_lossy()).unwrap_or_default())
}

/// What converting this world would do, before anyone says yes: the question, what will appear,
/// and from Java, the worlds it can start from, as `World\tname\tpath`. `nothing` when it cannot
/// be done, and why. Writes nothing.
pub fn plan_json(root: &Path) -> Option<String> {
    plan_with(root, &mojang::all_roots(), &JavaAssets::launcher_dirs())
}

fn plan_with(root: &Path, bedrock: &[PathBuf], java: &[PathBuf]) -> Option<String> {
    let mut notes = Vec::new();
    let question = if whole::from_java(root) {
        for (name, path) in templates(bedrock) {
            let name = name.replace(['\t', '\n', '\r'], " ");
            notes.push(format!("World\t{name}\t{}", path.display()));
        }
        if notes.is_empty() {
            let help = "Create a new world in Bedrock, enter it once and leave. Then try again: the conversion needs one made by the game to start from.";
            return Some(nothing(root, FAILED, tr(help).to_string()));
        }
        "Convert this world to Bedrock?"
    } else if is_bedrock(root) {
        if java_worlds(java).is_none() {
            let why = tr("Minecraft Java must be installed on this computer.");
            return Some(nothing(root, FAILED, why.to_string()));
        }
        "Convert this world to Java?"
    } else if is_pack(root) {
        if bedrock.is_empty() {
            let why = tr("Minecraft Bedrock must be installed on this computer.");
            return Some(nothing(root, FAILED, why.to_string()));
        }
        "Convert this pack to Bedrock?"
    } else {
        let why = tr("Could not read the world");
        return Some(nothing(root, FAILED, why.to_string()));
    };
    let summary = if is_pack(root) {
        tf(
            "A new pack, {0}, will appear in the game. This one is only read.",
            &[&pack_name(root)],
        )
    } else {
        let name = whole::new_name(&whole::name_of(root));
        tf(
            "A new world, {0}, will appear in the game. This one is only read.",
            &[&name],
        )
    };
    let lines = Lines {
        kind: tr(question).to_string(),
        broken: 0,
        summary: vec![summary],
        problems: Vec::new(),
        notes,
        extra: Vec::new(),
    };
    Some(lines.json(root))
}

fn say(stage: Stage) -> &'static str {
    tr(match stage {
        Stage::Games => "Reading both games",
        Stage::Reading => "Reading what to convert",
        Stage::Writing => "Writing the new one",
        Stage::Checking => "Checking what was written",
    })
}

fn why(error: &ConvertError) -> String {
    match error {
        ConvertError::NoBedrockGame => {
            tr("Minecraft Bedrock must be installed on this computer.").to_string()
        }
        ConvertError::NoJavaGame | ConvertError::NoVersion(_) => {
            tr("Minecraft Java must be installed on this computer.").to_string()
        }
        other => other.to_string(),
    }
}

fn total(counts: &BTreeMap<String, u64>) -> u64 {
    counts.values().sum()
}

/// One note per kind of thing, as `what\tname\thow many`, most first.
fn rows(what: &str, counts: &BTreeMap<String, u64>, notes: &mut Vec<String>) {
    let mut sorted: Vec<(&String, &u64)> = counts.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (name, count) in sorted {
        notes.push(format!("{what}\t{name}\t{count}"));
    }
}

/// What both ways say the same of.
struct Told<'a> {
    proven: u64,
    likely: u64,
    partial: u64,
    missing: &'a BTreeMap<String, u64>,
    dropped: &'a BTreeMap<String, u64>,
    held: &'a HeldReport,
    beings: &'a BeingsReport,
    /// Chunks with their own biomes, and how many had one that is not known.
    biomes: (u64, u64),
}

impl<'a> Told<'a> {
    fn of(outcome: &'a Outcome) -> Self {
        match outcome {
            Outcome::ToJava { done, .. } => Told {
                proven: done.proven,
                likely: done.likely,
                partial: done.partial,
                missing: &done.missing,
                dropped: &done.dropped,
                held: &done.held,
                beings: &done.beings,
                biomes: (done.biomes, done.biomes_unknown.values().sum()),
            },
            Outcome::ToBedrock(done) => Told {
                proven: done.proven,
                likely: done.likely,
                partial: done.partial,
                missing: &done.missing,
                dropped: &done.dropped,
                held: &done.held,
                beings: &done.beings,
                biomes: (done.biomes, done.biomes_unknown.values().sum()),
            },
        }
    }

    fn summary(&self) -> Vec<String> {
        let lost = total(self.missing);
        let all = (self.proven + self.likely + self.partial + lost).max(1) as f64;
        let share = |n: u64| format!("{:.2}", n as f64 * 100.0 / all);
        vec![
            tf(
                "Blocks: {0} % proven, {1} % on less evidence, {2} % with a detail lost, {3} left as air",
                &[
                    &share(self.proven),
                    &share(self.likely),
                    &share(self.partial),
                    &lost,
                ],
            ),
            tf(
                "Entities: {0} converted, {1} lost",
                &[&total(&self.beings.written), &total(&self.beings.lost)],
            ),
            tf(
                "Chests, signs and the like: {0} converted, {1} lost",
                &[&total(&self.held.written), &total(&self.held.lost)],
            ),
            tf(
                "Biomes: {0} chunks converted, {1} with one that is not known",
                &[&self.biomes.0, &self.biomes.1],
            ),
        ]
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        rows("Block left as air", self.missing, &mut notes);
        rows("Block detail lost", self.dropped, &mut notes);
        rows("Entity lost", &self.beings.lost, &mut notes);
        rows("Entity incomplete", &self.beings.partial, &mut notes);
        rows("Contents lost", &self.held.lost, &mut notes);
        rows("Contents incomplete", &self.held.partial, &mut notes);
        rows("Item lost", &self.held.items_lost, &mut notes);
        rows("Loot table lost", &self.held.loot_lost, &mut notes);
        notes
    }
}

/// Converts a world into the other game's worlds: a report as `kebitx_world`'s, of what did not go
/// over whole, with the new world's folder as `package_file`.
pub fn convert_report(root: &Path, template: Option<&Path>, go: Progress) -> Option<String> {
    if is_pack(root) {
        return pack_into(root, mojang::com_mojang().as_deref(), go);
    }
    let worlds = if whole::from_java(root) {
        template.and_then(Path::parent).map(Path::to_path_buf)
    } else {
        java_worlds(&JavaAssets::launcher_dirs())
    };
    convert_into(root, template, worlds.as_deref(), go)
}

/// What a file is, from why it converts or not: what people call it.
fn kind_of(reason: &str) -> &'static str {
    let starts = |words: &[&str]| words.iter().any(|w| reason.starts_with(w));
    let has = |words: &[&str]| words.iter().any(|w| reason.contains(w));
    if has(&[
        "nothing to write",
        "nothing for Bedrock to change",
        "already has",
        "already play",
    ]) {
        "The same in Bedrock already: nothing to write"
    } else if has(&["OptiFine", "shared sheet of OptiFine"]) {
        "OptiFine extras"
    } else if has(&["shader"]) {
        "Shaders"
    } else if starts(&["Java code"]) {
        "Java code"
    } else if has(&["metadata"]) {
        "Pack details"
    } else if has(&[
        "flipbook",
        "animated texture",
        "texture animation",
        "(.mcmeta) that",
        "frame",
    ]) {
        "Animated textures"
    } else if has(&["sound", "plays a file"]) {
        "Sounds"
    } else if has(&["language"]) {
        "Texts"
    } else if has(&["loot table"]) {
        "Loot tables"
    } else if has(&["recipe", "tag:"]) {
        "Recipes"
    } else if has(&["function", "macro line"]) {
        "Functions"
    } else if has(&["mod block", "mod item"]) {
        "Items and blocks of the mod"
    } else if has(&["model", "blockstate", "item definition", "cullface"]) {
        "Models"
    } else if has(&["texture", "sprite", "picture"]) {
        "Textures"
    } else {
        "Other files"
    }
}

/// Converts a Java pack or mod into the packs this game folder has in development.
pub fn pack_into(root: &Path, game: Option<&Path>, go: Progress) -> Option<String> {
    let Some(game) = game else {
        let why = tr("Minecraft Bedrock must be installed on this computer.");
        return Some(nothing(root, FAILED, why.to_string()));
    };
    let (resource, behavior) = pack_folders(game, &pack_name(root));
    let done = whole::convert_pack(root, &resource, &behavior, &mut |stage, done, of| {
        go(say(stage), done, of)
    });
    let done = match done {
        Ok(done) => done,
        Err(ConvertError::Cancelled) => return Some(cancelled(root)),
        Err(error) => return Some(nothing(root, FAILED, why(&error))),
    };
    let r = &done.report;
    // by what each file is, in words; and for each, the reasons, most first
    let mut kinds: BTreeMap<(Verdict, &str), Vec<(usize, &str)>> = BTreeMap::new();
    for ((verdict, reason), count) in r.by_reason() {
        let kind = kind_of(reason);
        kinds
            .entry((verdict, kind))
            .or_default()
            .push((count, reason));
    }
    let mut notes = Vec::new();
    for ((verdict, kind), mut reasons) in kinds {
        let what = match verdict {
            Verdict::Converts => "File converted",
            Verdict::Adapts => "File to adapt",
            Verdict::Rebuild => "File to rebuild",
        };
        reasons.sort_by(|a, b| b.cmp(a));
        let count: usize = reasons.iter().map(|(n, _)| n).sum();
        let reasons: Vec<String> = reasons
            .iter()
            .map(|(n, reason)| format!("{n}: {}", tr(reason)))
            .collect();
        notes.push(format!(
            "{what}\t{}\t{count}\t{}",
            tr(kind),
            reasons.join("\u{1f}")
        ));
    }
    let mut details = vec![tf("New pack: {0}", &[&done.resource.display()])];
    if let Some(behavior) = &done.behavior {
        details.push(tf("Its recipes and the like: {0}", &[&behavior.display()]));
    }
    details.push(if done.broken == 0 {
        tr("The new pack was analysed: nothing in it is broken.").to_string()
    } else {
        tf(
            "The new pack was analysed: {0} problems. Open it here to see them.",
            &[&done.broken],
        )
    });
    if !r.models.is_empty() || !r.tasks.is_empty() {
        let drafts = done.resource.join("kebitx_drafts");
        details.push(tf("To finish by hand: {0}", &[&drafts.display()]));
    }
    details.push(
        tr("If the game is open, close it and open it again to see the new pack.").to_string(),
    );
    let folder = done
        .resource
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let lines = Lines {
        kind: tf("Pack converted: {0}", &[&folder]),
        broken: 0,
        summary: vec![
            tf(
                "Its files: {0} convert, {1} need adapting, {2} have to be rebuilt",
                &[
                    &r.count(Verdict::Converts),
                    &r.count(Verdict::Adapts),
                    &r.count(Verdict::Rebuild),
                ],
            ),
            tf("Files written: {0}", &[&done.files]),
        ],
        problems: Vec::new(),
        notes,
        extra: vec![
            ("world_view".to_string(), Json::Bool(true)),
            ("details".to_string(), Json::Str(details.join("\n"))),
            (
                "package_file".to_string(),
                Json::Str(done.resource.to_string_lossy().to_string()),
            ),
        ],
    };
    Some(lines.json(root))
}

/// The same, into this folder of worlds.
pub fn convert_into(
    root: &Path,
    template: Option<&Path>,
    worlds: Option<&Path>,
    go: Progress,
) -> Option<String> {
    let Some(worlds) = worlds else {
        let missing = if whole::from_java(root) {
            "Minecraft Bedrock must be installed on this computer."
        } else {
            "Minecraft Java must be installed on this computer."
        };
        return Some(nothing(root, FAILED, tr(missing).to_string()));
    };
    let to = whole::free_folder(worlds, &whole::new_name(&whole::name_of(root)));
    // the same name in the game's list as its folder's: two copies are told apart
    let folder = to
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let request = Request {
        source: root.to_path_buf(),
        to: to.clone(),
        name: Some(folder.clone()),
        template: template.map(Path::to_path_buf),
        options: ConvertOptions::default(),
    };
    let outcome = match whole::convert(&request, &mut |stage, done, of| go(say(stage), done, of)) {
        Ok(outcome) => outcome,
        Err(ConvertError::Cancelled) => return Some(cancelled(root)),
        Err(error) => return Some(nothing(root, FAILED, why(&error))),
    };
    if !outcome.reads_back() {
        // the folder is new, made here: a world that is not what was meant is of no use to anyone
        let _ = std::fs::remove_dir_all(&to);
        let why = tr("What was written did not read back as it should, so it was not kept.");
        return Some(nothing(root, FAILED, why.to_string()));
    }
    let told = Told::of(&outcome);
    let details = [
        tf("New world: {0}", &[&to.display()]),
        tr("Everything written was read back and is as it was meant.").to_string(),
        tr("If the game is open, close it and open it again to see the new world.").to_string(),
    ];
    let lines = Lines {
        kind: tf("World converted: {0}", &[&folder]),
        broken: 0,
        summary: told.summary(),
        problems: Vec::new(),
        notes: told.notes(),
        extra: vec![
            ("world_view".to_string(), Json::Bool(true)),
            ("details".to_string(), Json::Str(details.join("\n"))),
            (
                "package_file".to_string(),
                Json::Str(to.to_string_lossy().to_string()),
            ),
        ],
    };
    Some(lines.json(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(dir: &Path, name: &str, size: usize) {
        std::fs::create_dir_all(dir.join("db")).unwrap();
        std::fs::write(dir.join("db").join("CURRENT"), "MANIFEST-000001\n").unwrap();
        std::fs::write(dir.join("db").join("000003.log"), vec![0u8; size]).unwrap();
        std::fs::write(dir.join("level.dat"), "").unwrap();
        std::fs::write(dir.join("levelname.txt"), name).unwrap();
    }

    #[test]
    fn a_plan_says_what_it_would_do_and_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("kebitx-convert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bedrock = dir.join("com.mojang");
        let worlds = bedrock.join("minecraftWorlds");
        world(&worlds.join("aa"), "big", 9000);
        world(&worlds.join("bb"), "new", 10);
        world(&worlds.join("cc"), "other (kebitx)", 1);
        std::fs::create_dir_all(worlds.join("not a world")).unwrap();
        // the world just made comes first, and never one of kebitx's own
        let found = templates(std::slice::from_ref(&bedrock));
        let folders: Vec<_> = found.iter().filter_map(|(_, p)| p.file_name()).collect();
        assert_eq!(folders, ["bb", "aa"]);

        let java = dir.join(".minecraft");
        let ask = |root: &Path, java: &Path, bedrock: &Path| {
            let plan = plan_with(root, &[bedrock.to_path_buf()], &[java.to_path_buf()]);
            kebitx_core::json::parse(&plan.unwrap()).unwrap()
        };
        let refused = |plan: &Json| plan.get("nothing") == Some(&Json::Bool(true));
        // to Java, which is not there, and then is
        assert!(refused(&ask(&worlds.join("aa"), &java, &bedrock)));
        std::fs::create_dir_all(java.join("saves")).unwrap();
        assert!(!refused(&ask(&worlds.join("aa"), &java, &bedrock)));
        // from Java, with a world to start from and without
        let saved = java.join("saves").join("mine");
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::write(saved.join("level.dat"), [0x1f, 0x8b, 8, 0]).unwrap();
        let plan = ask(&saved, &java, &bedrock);
        assert!(!refused(&plan));
        let notes = plan.get("notes").and_then(|n| n.as_array()).unwrap();
        assert_eq!(notes.len(), 2);
        assert!(refused(&ask(&saved, &java, &dir.join("nowhere"))));
        // neither
        assert!(refused(&ask(&dir, &java, &bedrock)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_reason_says_what_the_file_is() {
        for (reason, kind) in [
            ("texture at the same path in Bedrock", "Textures"),
            (
                "texture animation: becomes a flipbook entry",
                "Animated textures",
            ),
            (
                "the Java game's own file, unchanged: nothing for Bedrock to change",
                "The same in Bedrock already: nothing to write",
            ),
            (
                "OptiFine model part (.jpm): read with the .jem that names it",
                "OptiFine extras",
            ),
            (
                "pack metadata: a Bedrock manifest is generated",
                "Pack details",
            ),
            (
                "mod block model: converted to the custom block's geometry",
                "Items and blocks of the mod",
            ),
            ("outside assets/: no automatic rule", "Other files"),
        ] {
            assert_eq!(kind_of(reason), kind, "{reason}");
        }
    }

    #[test]
    fn a_packs_two_halves_have_the_same_name() {
        let game = std::env::temp_dir().join(format!("kebitx-halves-{}", std::process::id()));
        // one half of the second is taken, so the third
        std::fs::create_dir_all(game.join("development_resource_packs/p")).unwrap();
        std::fs::create_dir_all(game.join("development_behavior_packs/p 2")).unwrap();
        let (resource, behavior) = pack_folders(&game, "p");
        assert!(resource.ends_with("development_resource_packs/p 3"));
        assert!(behavior.ends_with("development_behavior_packs/p 3"));
        assert_eq!(
            pack_name(Path::new("nowhere/Nice pack.zip")),
            "Nice pack (kebitx)"
        );
        let _ = std::fs::remove_dir_all(&game);
    }

    /// With both games installed: a pack of the game's own textures, one of them changed.
    #[test]
    fn a_real_pack_converted_for_an_app() {
        if std::env::var_os("KEBITX_TEST_JAVA_WORLD").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("kebitx-pack-{}", std::process::id()));
        let textures = dir.join("Mine/assets/minecraft/textures/block");
        std::fs::create_dir_all(&textures).unwrap();
        let meta = r#"{"pack":{"pack_format":15,"description":"t"}}"#;
        std::fs::write(dir.join("Mine/pack.mcmeta"), meta).unwrap();
        let image = kebitx_core::codec::png::Rgba {
            width: 16,
            height: 16,
            pixels: vec![200; 16 * 16 * 4],
        };
        let png = kebitx_core::codec::png::encode(&image);
        std::fs::write(textures.join("stone.png"), png).unwrap();
        let game = dir.join("com.mojang");
        let mine = dir.join("Mine");
        let report = pack_into(&mine, Some(&game), &mut |_, _, _| true).unwrap();
        let report = kebitx_core::json::parse(&report).unwrap();
        let made = report.get("package_file").and_then(|p| p.as_str());
        let made = PathBuf::from(made.expect("a pack"));
        assert!(made.ends_with("development_resource_packs/Mine (kebitx)"));
        assert!(made.join("manifest.json").is_file());
        assert!(made.join("textures/blocks/stone.png").is_file());
        // told to stop, nothing more is there
        let checking = say(Stage::Checking);
        let stopped = pack_into(&mine, Some(&game), &mut |stage, _, _| stage != checking);
        assert!(stopped.unwrap().contains("\"cancelled\""));
        let packs = std::fs::read_dir(game.join("development_resource_packs"));
        assert_eq!(packs.unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Set `KEBITX_TEST_JAVA_WORLD` and `KEBITX_TEST_TEMPLATE`: the report an app shows, of a world
    /// written in a temporary folder.
    #[test]
    fn a_real_world_converted_for_an_app() {
        let (Some(java), Some(template)) = (
            std::env::var_os("KEBITX_TEST_JAVA_WORLD"),
            std::env::var_os("KEBITX_TEST_TEMPLATE"),
        ) else {
            return;
        };
        let worlds = std::env::temp_dir().join(format!("kebitx-worlds-{}", std::process::id()));
        std::fs::create_dir_all(&worlds).unwrap();
        let mut stages = Vec::new();
        let report = convert_into(
            Path::new(&java),
            Some(Path::new(&template)),
            Some(&worlds),
            &mut |stage, _, _| {
                if stages.last().map(String::as_str) != Some(stage) {
                    stages.push(stage.to_string());
                }
                true
            },
        );
        let report = kebitx_core::json::parse(&report.unwrap()).unwrap();
        let made = report.get("package_file").and_then(|p| p.as_str());
        assert!(Path::new(made.unwrap()).join("level.dat").is_file());
        assert_eq!(stages.len(), 4);
        // told to stop, nothing is left
        let before = std::fs::read_dir(&worlds).unwrap().count();
        let stopped = convert_into(
            Path::new(&java),
            Some(Path::new(&template)),
            Some(&worlds),
            &mut |stage, _, _| stage != stages[3],
        );
        assert!(stopped.unwrap().contains("\"cancelled\""));
        assert_eq!(std::fs::read_dir(&worlds).unwrap().count(), before);
        let _ = std::fs::remove_dir_all(&worlds);
    }
}

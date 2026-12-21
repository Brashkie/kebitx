//! A whole world converted, either way, with everything a conversion needs found on this computer:
//! what the command line and the apps both run, so that they do the same.

use crate::carried::{Carrier, Definitions};
use crate::held::{java_loot_tables, BlockEntityTypes, Held, ItemTable};
use crate::java::{JavaAssets, JavaJar};
use crate::learned::Learned;
use crate::terrain::{self, ConvertError, ConvertOptions, Converted, Tables, WorldInfo};
use crate::to_bedrock::{self, BedrockTarget, ToBedrock};
use crate::{beings, blocks, lang, loot, placed, states};
use std::path::{Path, PathBuf};

/// What a conversion is doing: what comes next, for whoever waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Reading both games' own files.
    Games,
    /// Reading the world.
    Reading,
    /// Writing the new one.
    Writing,
    /// Reading back what was written.
    Checking,
}

/// Told the stage, how much of it is done and of how much; `false` stops the conversion.
pub type Go<'a> = &'a mut dyn FnMut(Stage, usize, usize) -> bool;

/// What to convert, and where.
#[derive(Debug, Clone)]
pub struct Request {
    pub source: PathBuf,
    /// A folder that does not exist.
    pub to: PathBuf,
    /// What the new world is called; its source's name, marked, if it is not said.
    pub name: Option<String>,
    /// From Java, a world Bedrock made: what cannot be worked out comes from it.
    pub template: Option<PathBuf>,
    pub options: ConvertOptions,
}

/// What came of it.
#[derive(Debug)]
pub enum Outcome {
    ToJava {
        world: String,
        /// The version of Java it was written for.
        version: String,
        water_proven: bool,
        done: Box<Converted>,
    },
    ToBedrock(Box<ToBedrock>),
}

impl Outcome {
    /// Whether what was written is what is read.
    pub fn reads_back(&self) -> bool {
        match self {
            Outcome::ToJava { done, .. } => done.reads_back(),
            Outcome::ToBedrock(done) => done.reads_back(),
        }
    }
}

/// Is this a world of Java's?
pub fn from_java(world: &Path) -> bool {
    kebitx_world::java::is_world(world)
}

/// A name a folder can have, and a world people can tell from the one it came from.
pub fn new_name(source: &str) -> String {
    let name: String = source
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .collect();
    let name = name.trim().trim_end_matches('.');
    let name = if name.is_empty() { "world" } else { name };
    format!("{name} (kebitx)")
}

/// A new folder for a world among others: its name, and a number if that one is taken.
pub fn free_folder(worlds: &Path, name: &str) -> PathBuf {
    let first = worlds.join(name);
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| worlds.join(format!("{name} {n}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// The name a world has for people: in its own file for Bedrock, its folder's for Java.
pub fn name_of(world: &Path) -> String {
    let folder = || {
        world
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    if from_java(world) {
        folder()
    } else {
        kebitx_world::bedrock::level_info(world).name
    }
}

struct Games {
    install: PathBuf,
    jar: JavaJar,
}

fn games() -> Result<Games, ConvertError> {
    let install = kebitx_core::vanilla::install_dir().ok_or(ConvertError::NoBedrockGame)?;
    let jar = JavaAssets::discover()
        .and_then(|j| j.jar_in(None))
        .ok_or(ConvertError::NoJavaGame)?;
    Ok(Games { install, jar })
}

/// The number of Java's version, as worlds have it.
fn data_version(jar: &JavaJar) -> Option<i32> {
    let file = jar.read("version.json")?;
    let file = kebitx_core::json::parse(&String::from_utf8_lossy(&file)).ok()?;
    match file.get("world_version")? {
        kebitx_core::json::Json::Num(n) => Some(*n as i32),
        _ => None,
    }
}

/// Converts a world to the other edition. The source and the template are only read. If it stops
/// half way, because it was told to or could not go on, what it had written is taken away.
pub fn convert(request: &Request, go: Go) -> Result<Outcome, ConvertError> {
    let existed = request.to.exists();
    let outcome = if from_java(&request.source) {
        to_bedrock(request, go)
    } else {
        to_java(request, go)
    };
    if outcome.is_err() && !existed && request.to.exists() {
        // nothing in it is anyone else's: it was not there before
        let _ = std::fs::remove_dir_all(&request.to);
    }
    outcome
}

/// What both games say, whichever way a world goes: each part is read on a core of its own.
struct Words {
    table: blocks::BlockTable,
    states: states::StateTable,
    kept: Learned,
    items: ItemTable,
    entities: beings::EntityTable,
    types: BlockEntityTypes,
}

/// What a thread came to. A panic in one is a bug: it goes on here, and nothing is quietly left out.
fn of<T>(handle: std::thread::ScopedJoinHandle<T>) -> T {
    handle
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

fn words(install: &Path, jar: &crate::java::JavaJar) -> Words {
    // what needs the texts of the game waits for them; the rest does not
    let lang = std::sync::OnceLock::new();
    let lang = || {
        &lang
            .get_or_init(|| lang::BedrockLang::from_install(install))
            .en
    };
    let (kept, table, states, items, entities, types) = std::thread::scope(|s| {
        let kept = s.spawn(Learned::embedded);
        let java = s.spawn(|| blocks::java_side(jar));
        let bedrock = s.spawn(|| blocks::bedrock_side(install, lang()));
        let proofs = s.spawn(|| states::game_proofs(install));
        let props = s.spawn(|| states::java_props(jar));
        let items = s.spawn(|| ItemTable::new(jar, lang()));
        let entities = s.spawn(|| beings::EntityTable::new(jar, lang()));
        let types = s.spawn(|| BlockEntityTypes::from_jar(jar));
        let (mut proofs, mut props, kept) = (of(proofs), of(props), of(kept));
        kept.apply_to(&mut proofs);
        kept.extend_props(&mut props);
        let states = states::StateTable::new(proofs, props).knowing(&kept);
        (
            kept,
            blocks::build(&of(java), &of(bedrock)),
            states,
            of(items),
            of(entities),
            of(types),
        )
    });
    Words {
        table,
        states,
        kept,
        items,
        entities,
        types,
    }
}

fn to_java(request: &Request, go: Go) -> Result<Outcome, ConvertError> {
    let source = &request.source;
    terrain::check_paths(source, &request.to)?;
    if !go(Stage::Games, 0, 1) {
        return Err(ConvertError::Cancelled);
    }
    let Games { install, jar } = games()?;
    let data_version = data_version(&jar).ok_or_else(|| ConvertError::NoVersion(jar.id.clone()))?;
    // its name, seed and spawn: one small file, and not the whole world
    let world = kebitx_world::bedrock::level_info(source);
    let said = words(&install, &jar);
    let water_proven = placed::water_proven(&said.kept.water);
    let loot = java_loot_tables(&jar);
    let [x, y, z] = world.spawn.unwrap_or([0, 64, 0]);
    let info = WorldInfo {
        name: request
            .name
            .clone()
            .unwrap_or_else(|| format!("{} (kebitx)", world.name)),
        data_version,
        version: jar.id.clone(),
        seed: world.seed.unwrap_or(0),
        // Bedrock's "find the surface" is no height
        spawn: [x, if (-64..320).contains(&y) { y } else { 64 }, z],
    };
    let tables = Tables {
        blocks: &said.table,
        states: &said.states,
        water_proven,
        held: Held {
            blocks: &said.table,
            items: &said.items,
            types: &said.types,
            loot: &loot,
            only_proven: request.options.only_proven,
        },
        entities: &said.entities,
        biomes: &said.kept.biomes,
    };
    let done = terrain::convert(source, &request.to, &info, &tables, &request.options, go)?;
    Ok(Outcome::ToJava {
        world: world.name,
        version: jar.id,
        water_proven,
        done: Box::new(done),
    })
}

fn to_bedrock(request: &Request, go: Go) -> Result<Outcome, ConvertError> {
    let template = request.template.as_ref().ok_or(ConvertError::NoTemplate)?;
    to_bedrock::check(&request.source, &request.to, template)?;
    if !go(Stage::Games, 0, 1) {
        return Err(ConvertError::Cancelled);
    }
    let Games { install, jar } = games()?;
    // what each game says, and the new world: none waits for another
    let (said, drops, loot_refs, definitions, template) = std::thread::scope(|s| {
        let drops = s.spawn(|| to_bedrock::java_block_drops(&jar));
        let loot_refs = s.spawn(|| loot::LootRefs::build(&install, &jar));
        let definitions = s.spawn(|| Definitions::from_install(&install));
        let template = s.spawn(|| to_bedrock::read_template(template));
        let said = words(&install, &jar);
        (
            said,
            of(drops),
            of(loot_refs),
            of(definitions),
            of(template),
        )
    });
    let template = template.map_err(ConvertError::Read)?;
    let target = BedrockTarget {
        blocks: &said.table,
        states: &said.states,
        learned: &said.kept,
        drops: &drops,
    };
    let carrier = Carrier::new(
        &target,
        &said.items,
        &loot_refs,
        &said.entities,
        &definitions,
        &said.types,
    );
    let name = request
        .name
        .clone()
        .unwrap_or_else(|| format!("{} (kebitx)", name_of(&request.source)));
    let done = to_bedrock::convert(
        &request.source,
        &request.to,
        &template,
        &name,
        &carrier,
        &request.options,
        go,
    )?;
    Ok(Outcome::ToBedrock(Box::new(done)))
}

/// A Java pack or mod, converted.
#[derive(Debug)]
pub struct PackOutcome {
    pub report: crate::MigrationReport,
    pub resource: PathBuf,
    pub behavior: Option<PathBuf>,
    pub files: usize,
    /// What the analysis of the new pack finds wrong in it.
    pub broken: usize,
}

/// Converts a Java resource pack or mod (a folder, a .zip or a .jar) to a Bedrock pack: `resource`
/// and, if it has recipes and the like, `behavior`, neither of which exists. The source is only
/// read; stopped half way, what was written is taken away.
pub fn convert_pack(
    source: &Path,
    resource: &Path,
    behavior: &Path,
    go: Go,
) -> Result<PackOutcome, ConvertError> {
    for folder in [resource, behavior] {
        if folder.exists() {
            return Err(ConvertError::Exists(folder.to_path_buf()));
        }
    }
    // the new pack is analysed once it is written
    let _changing = kebitx_core::snapshot::Changing::now();
    let outcome = pack_into(source, resource, behavior, go);
    if outcome.is_err() {
        // neither was there before: all that is in them was written here
        for folder in [resource, behavior] {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
    outcome
}

fn pack_into(
    source: &Path,
    resource: &Path,
    behavior: &Path,
    go: Go,
) -> Result<PackOutcome, ConvertError> {
    let mut next = |stage| {
        if go(stage, 0, 1) {
            Ok(())
        } else {
            Err(ConvertError::Cancelled)
        }
    };
    next(Stage::Games)?;
    let input = crate::input::open(source).map_err(ConvertError::Read)?;
    let root = &input;
    let catalog = kebitx_core::vanilla::VanillaCatalog::discover()
        .filter(|c| !c.is_empty())
        .ok_or(ConvertError::NoBedrockGame)?;
    let (_, _, format) = crate::pack_meta(root);
    let sources = crate::Sources::discover_for(Some(root), format);
    next(Stage::Reading)?;
    let mut report = crate::inspect(root, sources.refs(&catalog));
    if !report.is_java_pack {
        return Err(ConvertError::NotJavaPack(source.to_path_buf()));
    }
    if let Some(stem) = source.file_stem().filter(|_| !source.is_dir()) {
        report.name = stem.to_string_lossy().to_string();
    }
    next(Stage::Writing)?;
    // written with another name and then put in its place, as the game looks for each kind in a
    // folder of its own
    let written = crate::convert(root, &report, resource).map_err(|error| ConvertError::Write {
        path: resource.to_path_buf(),
        error,
    })?;
    let behavior = match written.behavior_out {
        None => None,
        Some(beside) => {
            if let Some(parent) = behavior.parent() {
                std::fs::create_dir_all(parent).map_err(|e| ConvertError::write(parent, &e))?;
            }
            if let Err(e) = std::fs::rename(&beside, behavior) {
                let _ = std::fs::remove_dir_all(&beside);
                return Err(ConvertError::write(behavior, &e));
            }
            Some(behavior.to_path_buf())
        }
    };
    next(Stage::Checking)?;
    // the new pack goes through the same analysis as any other
    let found = kebitx_core::analyze::analyze_with(resource, &catalog);
    Ok(PackOutcome {
        resource: resource.to_path_buf(),
        behavior,
        files: written.files,
        broken: found.broken() + found.case_mismatches,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_world_has_a_folder_of_its_own() {
        assert_eq!(new_name("Mi mundo"), "Mi mundo (kebitx)");
        assert_eq!(new_name("a/b: <c>?."), "ab c (kebitx)");
        assert_eq!(new_name("..."), "world (kebitx)");
        let dir = std::env::temp_dir().join(format!("kebitx-free-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("w")).unwrap();
        std::fs::create_dir_all(dir.join("w 2")).unwrap();
        assert_eq!(free_folder(&dir, "other"), dir.join("other"));
        assert_eq!(free_folder(&dir, "w"), dir.join("w 3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_was_there_is_never_taken_away() {
        let dir = std::env::temp_dir().join(format!("kebitx-whole-{}", std::process::id()));
        let there = dir.join("there");
        std::fs::create_dir_all(dir.join("world/db")).unwrap();
        std::fs::create_dir_all(&there).unwrap();
        std::fs::write(there.join("mine.txt"), "mine").unwrap();
        let request = Request {
            source: dir.join("world"),
            to: there.clone(),
            name: None,
            template: None,
            options: ConvertOptions::default(),
        };
        assert!(convert(&request, &mut |_, _, _| true).is_err());
        assert!(there.join("mine.txt").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Set `KEBITX_TEST_JAVA_WORLD` and `KEBITX_TEST_TEMPLATE`, as for `to_bedrock`: told to stop
    /// at each stage, a conversion leaves nothing behind.
    #[test]
    fn a_real_conversion_told_to_stop_leaves_nothing() {
        let (Some(java), Some(template)) = (
            std::env::var_os("KEBITX_TEST_JAVA_WORLD"),
            std::env::var_os("KEBITX_TEST_TEMPLATE"),
        ) else {
            return;
        };
        let to = std::env::temp_dir().join(format!("kebitx-stop-{}", std::process::id()));
        for stop in [
            Stage::Games,
            Stage::Reading,
            Stage::Writing,
            Stage::Checking,
        ] {
            let request = Request {
                source: PathBuf::from(&java),
                to: to.clone(),
                name: None,
                template: Some(PathBuf::from(&template)),
                options: ConvertOptions::default(),
            };
            let mut reached = false;
            let outcome = convert(&request, &mut |stage, _, _| {
                reached |= stage == stop;
                stage != stop
            });
            assert!(reached, "{stop:?}");
            assert!(matches!(outcome, Err(ConvertError::Cancelled)), "{stop:?}");
            assert!(!to.exists(), "{stop:?}");
        }
    }
}

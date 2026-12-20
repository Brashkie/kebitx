#![forbid(unsafe_code)]

mod java;

use kebitx_build::watch::Outcome;
use kebitx_build::{BuildOptions, Project, Target};
use kebitx_core::analyze::{
    analyze_with, analyze_world_all, holds_nothing, is_resource_pack, is_world, resource_packs_in,
};
use kebitx_core::compat::{check_world, module_inventory, CompatIssue, CompatReport, Severity};
use kebitx_core::explain;
use kebitx_core::graphics::{self, GraphicsIssue};
use kebitx_core::manifest::{pack_at, parse_version, world_packs, Pack};
use kebitx_core::optimize;
use kebitx_core::passes::unused_definition::{self, DefKind};
use kebitx_core::passes::{duplicate_resource, unused_asset};
use kebitx_core::report::{AnalysisReport, Issue};
use kebitx_core::vanilla::VanillaCatalog;
use std::env;
use std::path::Path;
use std::process::exit;

const USAGE: &str = "usage:
  kebitx analyze <pack_or_world_path> [--all] [--timings]
  kebitx analyze <java_pack_or_mod: folder, .jar or .zip> [--all] [--game <version>]
  kebitx build [project_dir] [--target local|development|mcaddon|mcpack|mcworld] [--no-check] [--watch]
  kebitx repair <pack_or_world_path> [--fix case,looks,unused] [--apply]
  kebitx repair <mods_folder> [--fix duplicates,incompatible] [--apply] [--game <version>]
  kebitx repair --undo <backup_folder>
  kebitx world <bedrock_or_java_world_folder> [--all]
  kebitx convert <bedrock_world_folder> --to <new_folder> [--all] [--strict] [--only-proven]
                 [--no-entities] [--no-block-entities] [--config <settings_file>]
  kebitx blocks [--all] [--pairs] [--states] [--world <folder>] [--java-report <blocks.json>] [--table <file>] [--save <file>]
  kebitx compare <before> <after> [--all]
  kebitx migrate <java_pack_folder_or_jar> [--out <new_folder>] [--all]
  kebitx catalog [--list stems|flipbooks|tiles|sounds]
  kebitx --version | --help";

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--version" | "-V") => {
            let native = if kebitx_core::codec::NATIVE {
                " (native kernel: Zig)"
            } else {
                ""
            };
            println!("kebitx {}{native}", env!("CARGO_PKG_VERSION"));
            exit(0);
        }
        Some("--help" | "-h" | "help") => {
            println!("kebitx {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"));
            exit(0);
        }
        Some("build") => exit(run_build(&args[2..])),
        Some("repair") => exit(run_repair(&args[2..])),
        Some("world") => exit(run_world(&args[2..])),
        Some("blocks") => exit(run_blocks(&args[2..])),
        Some("convert") => exit(run_convert(&args[2..])),
        Some("compare") => exit(run_compare(&args[2..])),
        Some("migrate") => exit(run_migrate(&args[2..])),
        Some("catalog") => exit(run_catalog(&args[2..])),
        Some("analyze") => {
            let Some(path) = args.get(2) else {
                eprintln!("{USAGE}");
                exit(2);
            };
            let show_all = args.iter().any(|a| a == "--all");
            let root = Path::new(path);
            if kebitx_java::is_mod_folder(root) {
                let game = args
                    .iter()
                    .position(|a| a == "--game")
                    .and_then(|i| args.get(i + 1))
                    .map(String::as_str);
                exit(java::run_java_set(root, show_all, game));
            }
            if kebitx_java::is_java(root) {
                let game = args
                    .iter()
                    .position(|a| a == "--game")
                    .and_then(|i| args.get(i + 1))
                    .map(String::as_str);
                exit(java::run_java_analyze(root, show_all, game));
            }
            if !root.is_dir() {
                eprintln!("not a folder: {path}");
                exit(2);
            }

            let show_timings = args.iter().any(|a| a == "--timings");
            let wall = std::time::Instant::now();
            // Built once and reported, so the reader can tell a clean pack from one
            // analysed without knowing what the game provides.
            let catalog = timed("game catalog", || {
                VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty)
            });

            if kebitx_world::java::is_world(root) {
                eprintln!("{path}: a saved Java world, with no packs to check.");
                eprintln!("To see what it holds: kebitx world \"{path}\"");
                exit(2);
            }
            if holds_nothing(root) {
                eprintln!("{path}: no pack, world or mods here.");
                eprintln!(
                    "A pack has manifest.json, a world has level.dat, and a mods folder has .jar files."
                );
                exit(2);
            }
            println!("Kebitx Analysis — {path}");
            println!();
            print_catalog(&catalog);

            // A folder with a resource manifest is one pack. A folder that holds
            // resource packs is a world: every pack inside is resolved against
            // the union of all of them. `level.dat` or pack lists make it a world
            // even with no resource pack inside: its lists can still point at
            // packs that are missing. Anything else (a loose pack without a
            // manifest, as an author's work folder often is) is analysed as a
            // single pack rather than refused.
            let is_world = is_world(root);
            let is_pack = is_resource_pack(root);
            let single = !is_world && (is_pack || resource_packs_in(root).is_empty());
            let game = if catalog.is_empty() {
                None
            } else {
                parse_version(&catalog.version)
            };
            let extra_packs = if single {
                vec![pack_at(root)]
            } else {
                world_packs(root)
            };

            // Every stage only reads the catalog and the files: they run at the
            // same time, and are printed afterwards in the usual order. Nothing
            // changes the files during an analysis, so each is read only once.
            kebitx_core::snapshot::enable();
            let (packs, compat, modules, extras) = std::thread::scope(|s| {
                let refs = s.spawn(|| {
                    timed("references", || {
                        if single {
                            vec![(String::new(), analyze_with(root, &catalog))]
                        } else if is_pack {
                            Vec::new()
                        } else {
                            analyze_world_all(root, &catalog)
                        }
                    })
                });
                let compat = s.spawn(|| {
                    (!single).then(|| timed("compatibility", || check_world(root, game)))
                });
                let modules = s.spawn(|| {
                    if single {
                        Default::default()
                    } else {
                        timed("script modules", || module_inventory(root))
                    }
                });
                let extras = compute_extras(&extra_packs, &catalog);
                (join(refs), join(compat), join(modules), extras)
            });
            kebitx_core::snapshot::disable();

            let broken = if single {
                let r = &packs[0].1;
                print_report(r);
                print_issues(r, show_all);
                print_connections(
                    &kebitx_core::connect::check(&extra_packs, &catalog),
                    show_all,
                );
                print_graphics(&extras.graphics, show_all);
                print_assets(&extras, catalog.is_empty(), show_all);
                print_optimize(&extras.opt, show_all);
                summary(r)
            } else {
                let mut total = AnalysisReport::default();
                println!(
                    "  World: {} packs, each resolved against the union of its kind",
                    packs.len()
                );
                println!();
                println!(
                    "  {:24} {:>8} {:>9} {:>7} {:>6} {:>6}",
                    "pack", "entities", "atlas", "broken", "case", "empty"
                );
                for (name, r) in &packs {
                    println!(
                        "  {:24} {:>8} {:>9} {:>7} {:>6} {:>6}",
                        name,
                        r.entities,
                        r.atlas_entries,
                        r.broken(),
                        r.case_mismatches,
                        r.atlas_empty
                    );
                    total.absorb(r);
                }
                println!();
                print_report(&total);
                print_issues(&total, show_all);
                let compat = compat.unwrap_or_default();
                print_compat(&compat, show_all);
                print_modules(&modules);
                print_connections(
                    &kebitx_core::connect::check(&extra_packs, &catalog),
                    show_all,
                );
                print_graphics(&extras.graphics, show_all);
                print_assets(&extras, catalog.is_empty(), show_all);
                print_optimize(&extras.opt, show_all);
                summary(&total) + compat.errors()
            };
            if show_timings {
                print_timings(wall.elapsed());
            }
            exit(if broken == 0 { 0 } else { 1 });
        }
        _ => {
            eprintln!("{USAGE}");
            exit(2);
        }
    }
}

/// Stage timings (`--timings`). A mutex, not a thread-local: the stages run on
/// several threads at once.
static TIMINGS: std::sync::Mutex<Vec<(&'static str, std::time::Duration)>> =
    std::sync::Mutex::new(Vec::new());

/// Run `f`, remembering how long it took under `label`.
fn timed<T>(label: &'static str, f: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let out = f();
    if let Ok(mut t) = TIMINGS.lock() {
        t.push((label, start.elapsed()));
    }
    out
}

/// Each stage's own time, then the wall-clock time of the whole analysis.
/// Stages overlap, so the wall clock is less than their sum.
fn print_timings(wall: std::time::Duration) {
    let Ok(t) = TIMINGS.lock() else { return };
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    println!();
    println!("  Timings (stages run concurrently):");
    for (label, d) in t.iter() {
        println!("    {label:22} {:>8.1} ms", ms(*d));
    }
    println!("    {:22} {:>8.1} ms", "wall clock", ms(wall));
}

fn join<T>(h: std::thread::ScopedJoinHandle<'_, T>) -> T {
    h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// The graphics and optimisation passes, at the same time.
struct Extras {
    graphics: graphics::GraphicsReport,
    unused: unused_asset::UnusedReport,
    defs: unused_definition::UnusedDefinitions,
    dups: Vec<duplicate_resource::DuplicateGroup>,
    opt: optimize::OptReport,
}

fn compute_extras(packs: &[Pack], catalog: &VanillaCatalog) -> Extras {
    std::thread::scope(|s| {
        let g = s.spawn(|| timed("graphics", || graphics::check(packs, catalog)));
        let u = s.spawn(|| timed("unused assets", || unused_asset::run(packs, catalog)));
        let d = s.spawn(|| {
            timed("unused definitions", || {
                unused_definition::run(packs, catalog)
            })
        });
        let o = s.spawn(|| timed("optimization", || optimize::run(packs)));
        let dups = timed("identical files", || duplicate_resource::run(packs));
        Extras {
            graphics: join(g),
            unused: join(u),
            defs: join(d),
            dups,
            opt: join(o),
        }
    })
}

/// What costs memory, space or frame time on a phone. Information.
fn print_optimize(o: &optimize::OptReport, show_all: bool) {
    use optimize::OptIssue;
    let limit = if show_all { usize::MAX } else { 10 };
    let mb = |b: u64| b as f64 / 1048576.0;
    println!("  Optimization (phones as the reference):");
    println!(
        "    {} textures ({} unreadable), {:.0} MB decoded if all were loaded; {} models, {} cubes",
        o.images,
        o.unreadable_images,
        mb(o.video_bytes),
        o.models,
        o.cubes
    );
    let count = |f: fn(&OptIssue) -> bool| o.issues.iter().filter(|i| f(i)).count();
    println!("    oversized icons: {};  textures of {}x{} or more: {};  images mislabelled: {};  models of {}+ cubes: {}",
             count(|i| matches!(i, OptIssue::BigIcon { .. })),
             2048, 2048, count(|i| matches!(i, OptIssue::BigTexture { .. })),
             count(|i| matches!(i, OptIssue::MislabelledImage { .. })),
             optimize::HEAVY_MODEL_CUBES, count(|i| matches!(i, OptIssue::HeavyModel { .. })));
    for i in o.issues.iter().take(limit) {
        match i {
            OptIssue::BigIcon {
                pack,
                width,
                height,
                bytes,
            } => println!(
                "    ICON     {pack}/pack_icon.png: {width}x{height}, {:.0} KB",
                *bytes as f64 / 1024.0
            ),
            OptIssue::BigTexture {
                pack,
                path,
                width,
                height,
                video_bytes,
            } => println!(
                "    TEXTURE  {pack}/{path}: {width}x{height}, {:.0} MB decoded",
                mb(*video_bytes)
            ),
            OptIssue::MislabelledImage {
                pack,
                path,
                content,
            } => println!("    FORMAT   {pack}/{path}: the content is {content:?}"),
            OptIssue::HeavyModel {
                geometry,
                file,
                cubes,
                bones,
            } => println!("    MODEL    {geometry}: {cubes} cubes, {bones} bones  ({file})"),
        }
        print_explanation(&explain::optimize(i));
    }
    if o.issues.len() > limit {
        println!("    ... and {} more (use --all)", o.issues.len() - limit);
    }
    println!();
}

/// `kebitx build`: returns the exit code (0 built, 1 build failed, 2 usage).
fn run_build(args: &[String]) -> i32 {
    let mut dir = ".".to_string();
    let mut opts = BuildOptions::default();
    let mut watch = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--no-check" => opts.check = Some(false),
            "--watch" => watch = true,
            "--target" => {
                i += 1;
                opts.target = match args.get(i).and_then(|t| Target::parse(t)) {
                    Some(t) => Some(t),
                    None => {
                        eprintln!("--target needs one of: {}\n{USAGE}", Target::NAMES);
                        return 2;
                    }
                };
            }
            other if !other.starts_with('-') => dir = other.to_string(),
            other => {
                eprintln!("unknown option {other}\n{USAGE}");
                return 2;
            }
        }
        i += 1;
    }
    let project = match Project::load(Path::new(&dir)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    println!(
        "Kebitx Build — {} ({})",
        project.name,
        project.root.display()
    );
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    if watch {
        println!("  watching for changes (Ctrl+C to stop)");
        kebitx_build::watch::watch(
            &project.root,
            &opts,
            &catalog,
            std::time::Duration::from_millis(500),
            None,
            |o| {
                println!();
                match o {
                    Outcome::Built(r) => print_built(&r),
                    Outcome::Failed(e) => print_failed(&e),
                    Outcome::BadProject(e) => eprintln!("  {e}"),
                }
            },
        );
        return 0;
    }
    match kebitx_build::build(&project, &opts, &catalog) {
        Ok(r) => {
            print_built(&r);
            0
        }
        Err(e) => {
            print_failed(&e);
            1
        }
    }
}

/// `kebitx catalog [--list ...]`: what the installed game provides, as kebitx
/// sees it — the evidence every "the game ships it" verdict rests on.
fn run_catalog(args: &[String]) -> i32 {
    let Some(c) = VanillaCatalog::discover() else {
        eprintln!("  Minecraft Bedrock is not installed (or not found)");
        return 2;
    };
    let list = args
        .iter()
        .position(|a| a == "--list")
        .and_then(|i| args.get(i + 1));
    let Some(list) = list else {
        println!(
            "Kebitx Catalog — Minecraft {}{}",
            c.version,
            if c.from_cache { " (cached)" } else { "" }
        );
        println!(
            "  {} bundles read, {} unreadable",
            c.bundles_read, c.bundles_bad
        );
        println!(
            "  {} textures, {} texture and sound paths",
            c.texture_count(),
            c.asset_stems().count()
        );
        println!(
            "  {} geometries, {} animations, {} animation controllers, {} render controllers, {} materials",
            c.geometry_count(),
            c.animation_count(),
            c.animation_controller_count(),
            c.render_controller_count(),
            c.material_count()
        );
        println!(
            "  {} flipbooks, {} textures on the terrain atlas, {} on the item atlas, {} sound events",
            c.flipbook_count(),
            c.terrain_texture_count(),
            c.item_atlas_count(),
            c.sound_events().count()
        );
        return 0;
    };
    let mut lines: Vec<String> = match list.as_str() {
        "stems" => c.asset_stems().cloned().collect(),
        "flipbooks" => c
            .flipbooks()
            .map(|(s, t)| {
                format!(
                    "{s} -> {}{}",
                    t.tile,
                    t.index.map(|i| format!("[{i}]")).unwrap_or_default()
                )
            })
            .collect(),
        "tiles" => c
            .terrain_textures()
            .map(|(s, ts)| {
                let tiles: Vec<String> = ts
                    .iter()
                    .map(|t| {
                        format!(
                            "{}{}",
                            t.tile,
                            t.index.map(|i| format!("[{i}]")).unwrap_or_default()
                        )
                    })
                    .collect();
                format!("{s} -> {}", tiles.join(", "))
            })
            .collect(),
        "sounds" => c.sound_events().map(|(e, d)| format!("{e} {d}")).collect(),
        other => {
            eprintln!("  unknown list: {other} (stems, flipbooks, tiles, sounds)");
            return 2;
        }
    };
    lines.sort();
    // a list is meant for pipes: a reader that stops early (`head`) ends the
    // output quietly instead of a panic
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for l in lines {
        if writeln!(out, "{l}").is_err() {
            break;
        }
    }
    0
}

/// `kebitx migrate <java pack> [--out <folder>] [--all]`: the compatibility
/// report; with `--out`, the conversion of what provably converts, analysed
/// again before it is called done.
fn run_migrate(args: &[String]) -> i32 {
    use kebitx_migrate::Verdict;
    let show_all = args.iter().any(|a| a == "--all");
    let out = args
        .iter()
        .position(|a| a == "--out")
        .and_then(|i| args.get(i + 1));
    let Some(src) = args
        .iter()
        .enumerate()
        .find(|(i, a)| !a.starts_with('-') && (*i == 0 || args[i - 1] != "--out"))
        .map(|(_, a)| a)
    else {
        eprintln!("{USAGE}");
        return 2;
    };
    // a folder, or a .jar / .zip (a mod, a zipped pack) extracted first
    let input = match kebitx_migrate::input::open(Path::new(src)) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("  {e}");
            return 2;
        }
    };
    let root = input.root.as_path();
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    if catalog.is_empty() {
        eprintln!(
            "  the game catalog is needed to know what converts (Minecraft Bedrock installed)"
        );
        return 2;
    }
    let (_, _, pack_format) = kebitx_migrate::pack_meta(root);
    let sources = kebitx_migrate::Sources::discover_for(Some(root), pack_format);
    let mut r = kebitx_migrate::inspect(root, sources.refs(&catalog));
    if let Some(stem) = Path::new(src)
        .file_stem()
        .filter(|_| !Path::new(src).is_dir())
    {
        r.name = stem.to_string_lossy().to_string();
    }
    println!("Kebitx Migrate — {src}");
    match (&sources.java, &sources.java_jar) {
        (Some(j), Some(jar)) => println!(
            "  Java reference: {} (assets index {}, game {} for format {}{})",
            j.dir.display(),
            j.index,
            jar.id,
            jar.format,
            if jar.exact { "" } else { ": not the pack's format, the newest stable stands in" }
        ),
        (Some(j), None) => println!(
            "  Java reference: {} (assets index {}; no game .jar: pixels and strings cannot be proven)",
            j.dir.display(),
            j.index
        ),
        _ => println!(
            "  Java reference: not found (Java Edition installed?): sounds, pixels and strings cannot be proven"
        ),
    }
    if !r.is_java_pack {
        println!(
            "  no pack.mcmeta and no mod metadata: not a Java pack or mod (or not its root folder)"
        );
        return 2;
    }
    println!(
        "  Java pack: {} (pack_format {})",
        r.description,
        r.pack_format
            .map(|f| f.to_string())
            .unwrap_or_else(|| "?".into())
    );
    let total = r.entries.len().max(1);
    for v in [Verdict::Converts, Verdict::Adapts, Verdict::Rebuild] {
        let n = r.count(v);
        println!(
            "  {:9} {:6} files ({:.0}%)",
            v.name(),
            n,
            n as f64 * 100.0 / total as f64
        );
    }
    println!();
    for ((v, reason), n) in r.by_reason() {
        println!("    {:9} {n:6}  {reason}", v.name());
    }
    if !r.flipbooks.is_empty() {
        println!();
        println!(
            "  {} animated texture(s) become flipbooks",
            r.flipbooks.len()
        );
    }
    if !r.images.is_empty() {
        println!();
        println!(
            "  {} picture(s) cut or composed from pack textures (shared sheets, other layouts)",
            r.images.len()
        );
    }
    if let Some((loader, name)) = &r.mod_info {
        let items = r
            .behavior
            .keys()
            .filter(|p| p.starts_with("items/"))
            .count();
        let blocks = r
            .behavior
            .keys()
            .filter(|p| p.starts_with("blocks/"))
            .count();
        println!();
        println!(
            "  {name} ({loader} mod): {items} item(s) and {blocks} block(s) as Bedrock custom ones; {} task(s) for a person in kebitx_drafts/mod_tasks.txt",
            r.tasks.len()
        );
    }
    if !r.cem.is_empty() {
        println!();
        for c in &r.cem {
            let proven = c.parts.values().filter(|b| b.is_some()).count();
            println!(
                "  OptiFine model {}: {proven} of {} part(s) proven to be bones of {}; {} animation expression(s) not converted",
                c.entity,
                c.parts.len(),
                c.geometry.as_deref().unwrap_or("no Bedrock geometry"),
                c.animations
            );
        }
    }
    if !r.models.is_empty() {
        println!();
        let unverified = r.models.iter().filter(|m| m.unverified > 0).count();
        let unmapped = r
            .models
            .iter()
            .filter(|m| m.textures.values().any(Option::is_none))
            .count();
        println!(
            "  {} changed model(s) converted to Bedrock geometry ({} with rotations to check in game, {} with textures not proven); custom blocks and attachables drafted in kebitx_drafts/",
            r.models.len(),
            unverified,
            unmapped
        );
    }
    if !r.languages.is_empty() {
        println!();
        for (file, l) in &r.languages {
            println!(
                "  {file} -> {}: {} string(s) proven ({} to write), {} without proof{}",
                l.bedrock.as_deref().unwrap_or("no Bedrock language"),
                l.mapped,
                l.lines.len(),
                l.unmapped,
                if l.unwritable > 0 {
                    format!(", {} with line breaks", l.unwritable)
                } else {
                    String::new()
                }
            );
        }
    }
    if !r.sound_events.is_empty() {
        println!();
        println!(
            "  sound events: {} in sounds.json, {} rewritten in sound_definitions.json",
            r.sound_events.len(),
            r.sound_definitions.len()
        );
        let mut by: std::collections::BTreeMap<(Verdict, &str), usize> =
            std::collections::BTreeMap::new();
        for e in &r.sound_events {
            *by.entry((e.verdict, e.reason)).or_insert(0) += 1;
        }
        for ((v, reason), n) in by {
            println!("    {:9} {n:6}  {reason}", v.name());
        }
    }
    if show_all {
        println!();
        for e in &r.entries {
            match &e.bedrock {
                Some(b) => println!("    {:9} {} -> {b}", e.verdict.name(), e.java),
                None => println!("    {:9} {}  ({})", e.verdict.name(), e.java, e.reason),
            }
        }
        for e in &r.sound_events {
            match &e.bedrock {
                Some(b) => println!(
                    "    {:9} sound event {} -> {b}  ({})",
                    e.verdict.name(),
                    e.java,
                    e.reason
                ),
                None => println!(
                    "    {:9} sound event {}  ({})",
                    e.verdict.name(),
                    e.java,
                    e.reason
                ),
            }
        }
    }
    let Some(out) = out else {
        println!();
        println!("  report only: add --out <new folder> to write the Bedrock pack");
        return 0;
    };
    match kebitx_migrate::convert(root, &r, Path::new(out)) {
        Ok(c) => {
            println!();
            println!(
                "  wrote {} file(s) to {}{}",
                c.files,
                c.out.display(),
                if c.skipped_duplicates > 0 {
                    format!(
                        " ({} sharing a target with another, skipped)",
                        c.skipped_duplicates
                    )
                } else {
                    String::new()
                }
            );
            if let Some(bp) = &c.behavior_out {
                println!(
                    "  behavior pack (recipes, loot tables) written to {}",
                    bp.display()
                );
            }
            // the converted pack goes through the same analysis as any other
            let a = analyze_with(&c.out, &catalog);
            println!(
                "  analysis of the result: {} broken reference(s), {} case mismatch(es)",
                a.broken(),
                a.case_mismatches
            );
            if a.broken() + a.case_mismatches == 0 {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("  {e}");
            1
        }
    }
}

/// `kebitx compare <before> <after>`: exit 1 when something that worked
/// before fails now, 0 otherwise, 2 on usage errors.
fn run_compare(args: &[String]) -> i32 {
    let show_all = args.iter().any(|a| a == "--all");
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let [before, after] = paths.as_slice() else {
        eprintln!("{USAGE}");
        return 2;
    };
    for p in [before, after] {
        if !Path::new(p.as_str()).is_dir() {
            eprintln!("not a folder: {p}");
            return 2;
        }
    }
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    println!("Kebitx Compare — {before} -> {after}");
    let (b, a) = std::thread::scope(|s| {
        let b = s.spawn(|| kebitx_core::regression::snapshot(Path::new(before.as_str()), &catalog));
        let a = kebitx_core::regression::snapshot(Path::new(after.as_str()), &catalog);
        (join(b), a)
    });
    let r = kebitx_core::regression::compare(&b, &a);
    let limit = if show_all { usize::MAX } else { 15 };
    let list = |title: &str, items: Vec<String>| {
        println!("  {title}: {}", items.len());
        for i in items.iter().take(limit) {
            println!("    {i}");
        }
        if items.len() > limit {
            println!("    ... and {} more (use --all)", items.len() - limit);
        }
    };
    println!(
        "  problems: {} before, {} after",
        b.problems.len(),
        a.problems.len()
    );
    list(
        "NEW problems (worked before, fail now)",
        r.new_problems.clone(),
    );
    list("fixed problems", r.fixed_problems.clone());
    if !r.removed_packs.is_empty() || !r.added_packs.is_empty() {
        list(
            "packs GONE (there before, not now)",
            r.removed_packs.clone(),
        );
        list(
            "problems lost with their pack (not fixed: the pack is gone)",
            r.lost_problems.clone(),
        );
        println!("  packs added: {}", r.added_packs.len());
    }
    list(
        "removed (defined before, gone now: other packs or worlds may still use them)",
        r.removed
            .iter()
            .map(|(k, id)| format!("{k:20} {id}"))
            .collect(),
    );
    println!("  added: {}", r.added.len());
    if r.is_regression() {
        println!(
            "  REGRESSION: {} new problem(s), {} pack(s) gone",
            r.new_problems.len(),
            r.removed_packs.len()
        );
        1
    } else {
        println!("  OK — nothing that worked before fails now");
        0
    }
}

/// What a conversion is asked for, either way: a file of settings, and then the command line. What
/// is wrong in the file is said here.
fn convert_options(args: &[String]) -> Option<kebitx_migrate::terrain::ConvertOptions> {
    use kebitx_migrate::terrain::ConvertOptions;
    // settings: a file, and then what the command line says
    let path = args
        .iter()
        .position(|a| a == "--config")
        .and_then(|i| args.get(i + 1));
    let mut options = match path {
        None => ConvertOptions::default(),
        Some(path) => match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| ConvertOptions::parse(&text).map_err(|e| e.to_string()))
        {
            Ok(options) => options,
            Err(why) => {
                eprintln!("{path}: {why}");
                return None;
            }
        },
    };
    let flag = |name: &str| args.iter().any(|a| a == name);
    options.strict |= flag("--strict");
    options.only_proven |= flag("--only-proven");
    options.entities &= !flag("--no-entities");
    options.block_entities &= !flag("--no-block-entities");
    Some(options)
}

/// `kebitx convert <java_world> --to <new> --template <bedrock_world>`: a Java world's terrain,
/// as a new Bedrock world on a template the game made.
fn run_convert_to_bedrock(args: &[String]) -> i32 {
    use kebitx_migrate::whole;
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let (Some(source), Some(to), Some(template)) =
        (args.first(), value("--to"), value("--template"))
    else {
        eprintln!(
            "usage: kebitx convert <java_world_folder> --to <new_folder> --template <bedrock_world_folder> [--strict] [--no-entities] [--no-block-entities] [--config <file>] [--all]\n  the template: a new world made by Bedrock itself, flat or not; it is only read"
        );
        return 2;
    };
    let Some(options) = convert_options(args) else {
        return 2;
    };
    if options.only_proven {
        eprintln!("--only-proven is for Bedrock to Java: from Java it is not there yet");
        return 2;
    }
    let show_all = args.iter().any(|a| a == "--all");
    let (source, to, template) = (Path::new(source), Path::new(to), Path::new(template));
    let request = whole::Request {
        source: source.to_path_buf(),
        to: to.to_path_buf(),
        name: None,
        template: Some(template.to_path_buf()),
        options,
    };
    let done = match whole::convert(&request, &mut |_, _, _| true) {
        Ok(whole::Outcome::ToBedrock(done)) => done,
        Ok(whole::Outcome::ToJava { .. }) => return 2,
        Err(why) => {
            eprintln!("{why}");
            return 2;
        }
    };
    let total = (done.proven + done.likely + done.partial + done.no_pair).max(1) as f64;
    let share = |n: u64| n as f64 * 100.0 / total;
    println!("{} -> {}, Bedrock", source.display(), to.display());
    println!(
        "  Written: {} chunks, {} parts, {:.1} MB",
        done.chunks,
        done.parts,
        done.bytes as f64 / 1_048_576.0
    );
    println!("  Blocks, without air:");
    for (label, n) in [
        ("Block and states proven", done.proven),
        ("Something resting on less", done.likely),
        ("Right block, a state lost", done.partial),
        ("No pair, left as air", done.no_pair),
    ] {
        println!("    {label:<30}{n:>14}  {:6.2} %", share(n));
    }
    println!("  With water inside: {}", done.wet);
    if done.java_default > 0 {
        println!(
            "  In Java's default state, which is not known here: {} (Bedrock's most common state stands for it; counted above as resting on less)",
            done.java_default
        );
    }
    if done.other_dimensions > 0 {
        println!(
            "  Not written: {} parts of a dimension the template has no chunk of (open its nether or end once in Bedrock), or Bedrock has not",
            done.other_dimensions
        );
    }
    if done.above_roof > 0 {
        println!(
            "  Not written: {} blocks above y 127 in the nether, where Bedrock's ends",
            done.above_roof
        );
    }
    println!("  Biomes: {} chunks with their own", done.biomes);
    for (name, n) in &done.biomes_unknown {
        println!("    {n:>12}  chunks with {name}, whose number in Bedrock is not known");
    }
    let limit = if show_all { usize::MAX } else { 12 };
    let ranked = |title: &str, counts: &std::collections::BTreeMap<String, u64>| {
        if counts.is_empty() {
            return;
        }
        let mut list: Vec<_> = counts.iter().collect();
        list.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        println!("  {title}:");
        for (k, n) in list.iter().take(limit) {
            println!("    {n:>12}  {k}");
        }
        if list.len() > limit {
            println!("    ... {} more (--all)", list.len() - limit);
        }
    };
    ranked("Written on less than proof, by Java state", &done.less);
    ranked("Left as air, no pair", &done.missing);
    ranked("Java properties lost", &done.dropped);
    let sum = |m: &std::collections::BTreeMap<String, u64>| m.values().sum::<u64>();
    if done.held_left_out > 0 {
        println!(
            "  What blocks hold: {} left out, as asked",
            done.held_left_out
        );
    } else {
        println!(
            "  What blocks hold: {} written, {} read back as written, {} of them without all they had, {} on their name alone",
            sum(&done.held.written),
            done.held_read_back,
            sum(&done.held.partial),
            done.held.inferred_type
        );
        println!(
            "    Items: {} written ({} on less than proof, {} without what they carried), {} lost",
            done.held.items_written,
            done.held.items_likely,
            done.held.item_data_lost,
            sum(&done.held.items_lost)
        );
        println!(
            "    Double chests: {} halves joined, {} left single",
            done.held.chests_joined, done.held.chests_left_single
        );
        if done.held.sign_style_lost > 0 {
            println!(
                "    Sides of signs dyed or glowing, written plain: {}",
                done.held.sign_style_lost
            );
        }
        ranked("What blocks held, lost", &done.held.lost);
        ranked("Loot tables Bedrock has none of", &done.held.loot_lost);
        ranked("Items lost", &done.held.items_lost);
    }
    if done.beings_left_out > 0 {
        println!("  Entities: {} left out, as asked", done.beings_left_out);
    } else {
        println!(
            "  Entities: {} written, {} read back as written, {} on less than proof, {} without all they had, {} lost",
            sum(&done.beings.written),
            done.beings_read_back,
            done.beings.likely,
            sum(&done.beings.partial),
            sum(&done.beings.lost)
        );
        ranked("Entities written", &done.beings.written);
        ranked("Entities without all they had", &done.beings.partial);
        ranked("Entities lost", &done.beings.lost);
    }
    println!(
        "  Read back: {} blocks as meant, {} not",
        done.verified, done.wrong
    );
    if !done.reads_back() {
        eprintln!("the world written does not read back as meant");
        return 2;
    }
    if request.options.strict && done.lost_anything() {
        eprintln!("--strict: something was lost, see above");
        return 3;
    }
    0
}

/// A Bedrock world as a new Java world, only ever in a new folder; from Java, the other way.
fn run_convert(args: &[String]) -> i32 {
    if args
        .first()
        .is_some_and(|a| kebitx_world::java::is_world(Path::new(a)))
    {
        return run_convert_to_bedrock(args);
    }
    use kebitx_migrate::whole;
    let show_all = args.iter().any(|a| a == "--all");
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let (Some(source), Some(to)) = (args.first().filter(|a| !a.starts_with("--")), value("--to"))
    else {
        eprintln!("usage: kebitx convert <bedrock_world_folder> --to <new_folder> [--all]");
        return 2;
    };
    let (source, to) = (Path::new(source), Path::new(to));
    let Some(options) = convert_options(args) else {
        return 2;
    };
    let request = whole::Request {
        source: source.to_path_buf(),
        to: to.to_path_buf(),
        name: None,
        template: None,
        options,
    };
    let (world, version, water_proven, done) = match whole::convert(&request, &mut |_, _, _| true) {
        Ok(whole::Outcome::ToJava {
            world,
            version,
            water_proven,
            done,
        }) => (world, version, water_proven, done),
        Ok(whole::Outcome::ToBedrock(_)) => return 2,
        Err(why) => {
            eprintln!("{why}");
            return 2;
        }
    };
    let blocks_total = (done.proven + done.likely + done.partial + done.no_pair).max(1) as f64;
    let share = |n: u64| n as f64 * 100.0 / blocks_total;
    println!("{world} -> {}, for Java {version}", to.display());
    println!(
        "  Written: {} chunks, {} parts, {} region files, {:.1} MB",
        done.chunks,
        done.sections,
        done.regions,
        done.bytes as f64 / 1_048_576.0
    );
    println!("  Blocks, without air:");
    println!(
        "    Block and states proven       {:>14}  {:6.2} %",
        done.proven,
        share(done.proven)
    );
    println!(
        "    Something resting on less     {:>14}  {:6.2} %",
        done.likely,
        share(done.likely)
    );
    println!(
        "    Right block, a state lost     {:>14}  {:6.2} %",
        done.partial,
        share(done.partial)
    );
    println!(
        "    No pair, left as air          {:>14}  {:6.2} %",
        done.no_pair,
        share(done.no_pair)
    );
    println!(
        "  Read back: {} blocks compared, {} wrong, {} parts missing",
        done.verified, done.wrong, done.missing_sections
    );
    let limit = if show_all { usize::MAX } else { 12 };
    fn most(map: &std::collections::BTreeMap<String, u64>) -> Vec<(&String, &u64)> {
        let mut list: Vec<(&String, &u64)> = map.iter().collect();
        list.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        list
    }
    println!(
        "  Water inside blocks: {} kept as waterlogged ({}), {} in blocks whose waterlogged is not known here",
        done.waterlogged,
        if water_proven {
            "proven by the game's own structures"
        } else {
            "not proven yet: those rest on less"
        },
        done.water_not_held.values().sum::<u64>()
    );
    for (id, n) in most(&done.water_not_held).into_iter().take(limit) {
        println!("    {n:>14}  {id}");
    }
    if !done.inside_lost.is_empty() {
        println!(
            "  Something else inside a block, which Java has no place for: {}",
            done.inside_lost.values().sum::<u64>()
        );
        for (id, n) in most(&done.inside_lost).into_iter().take(limit) {
            println!("    {n:>14}  {id}");
        }
    }
    println!("  States lost, most first: {}", done.dropped.len());
    for (state, n) in most(&done.dropped).into_iter().take(limit) {
        println!("    {n:>14}  {state}");
    }
    println!("  Blocks left as air, most first: {}", done.missing.len());
    for (id, n) in most(&done.missing).into_iter().take(limit) {
        println!("    {n:>14}  {id}");
    }
    let h = &done.held;
    let written: u64 = h.written.values().sum();
    println!(
        "  What blocks hold: {written} block entities written ({} read back), {} on a type that rests on its name",
        done.held_read_back, h.inferred_type
    );
    println!(
        "    {} items in them ({} resting on less), {} lost, {} written without what they carried",
        h.items_written,
        h.items_likely,
        h.items_lost.values().sum::<u64>(),
        h.item_data_lost
    );
    for (label, map) in [
        ("Block entities lost, with what they held", &h.lost),
        (
            "Block entities written with part of what they held",
            &h.partial,
        ),
        ("Items lost", &h.items_lost),
        ("Loot tables Java has no table for", &h.loot_lost),
    ] {
        if map.is_empty() {
            continue;
        }
        println!("    {label}: {}", map.values().sum::<u64>());
        for (id, n) in most(map).into_iter().take(limit) {
            println!("      {n:>12}  {id}");
        }
    }
    if h.chests_joined + h.chests_left_single > 0 {
        println!(
            "    Double chests: {} halves joined, {} left single",
            h.chests_joined, h.chests_left_single
        );
    }
    if h.sign_style_lost + h.sign_lines_lost > 0 {
        println!(
            "    Signs: {} with a colour or glow not kept, {} with lines past the fourth",
            h.sign_style_lost, h.sign_lines_lost
        );
    }
    let b = &done.beings;
    let written_beings: u64 = b.written.values().sum();
    println!(
        "  Entities: {written_beings} written ({} read back), {} on a pair that rests on less",
        done.beings_read_back, b.likely
    );
    for (label, map) in [
        ("Entities lost", &b.lost),
        ("Entities written with part of what they were", &b.partial),
    ] {
        if map.is_empty() {
            continue;
        }
        println!("    {label}: {}", map.values().sum::<u64>());
        for (id, n) in most(map).into_iter().take(limit) {
            println!("      {n:>12}  {id}");
        }
    }
    println!(
        "  Doors with their two halves joined: {};  halves of beds with their colour: {}",
        done.doors_joined, done.beds_coloured
    );
    println!("  Biomes: {} chunks with their own", done.biomes);
    for (number, n) in &done.biomes_unknown {
        println!("    {n:>12}  chunks with number {number}, whose name is not known");
    }
    if done.other_dimensions > 0 {
        println!("    {} parts in other dimensions", done.other_dimensions);
    }
    println!("  Open a copy in Java, never the original: converted worlds have opened in 26.3.");
    if !done.reads_back() {
        eprintln!("What was written does not read back as it should.");
        return 2;
    }
    if done.water_left_unproven + done.held_skipped + done.beings_skipped > 0 {
        println!(
            "  Left out as asked: {} blocks left dry, their water not proven; {} block entities; {} entities",
            done.water_left_unproven, done.held_skipped, done.beings_skipped
        );
    }
    // strict: anything lost, or resting on less, is a failure
    if request.options.strict && done.lost_anything() {
        eprintln!("--strict: not everything was converted as it was, as the report above says.");
        return 3;
    }
    0
}

/// What the game's own conversions prove, and the rules learned from them.
fn show_states(t: &kebitx_migrate::states::StateTable, limit: usize) {
    println!();
    println!(
        "  States the game itself converted: {}, from {} pieces in both forms ({} left out with two answers)",
        t.proofs.pairs.len(),
        t.proofs.pieces,
        t.proofs.disputed
    );
    let list = |p: &std::collections::BTreeMap<String, String>| {
        p.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    for (j, (b, n)) in t.proofs.pairs.iter().take(limit) {
        println!(
            "    {} [{}] -> {} [{}]  ({n})",
            j.block,
            list(&j.props),
            b.block,
            list(&b.props)
        );
    }
    println!();
    println!("  Rules learned from them: {}", t.rules.len());
    for r in &t.rules {
        let values: Vec<String> = r.values.iter().map(|(v, w)| format!("{v}={w}")).collect();
        let blocks: std::collections::BTreeSet<&str> =
            r.seen.iter().map(|(b, _)| b.as_str()).collect();
        println!(
            "    {} -> {}: {}  (on {} blocks)",
            r.java_prop,
            r.bedrock_state,
            values.join(" "),
            blocks.len()
        );
    }
}

/// A learned table, whole or not at all: a table cut in half would not read.
fn save_table(file: &str, learned: &kebitx_migrate::learned::Learned) -> std::io::Result<()> {
    let temporary = format!("{file}.tmp");
    let saved = std::fs::write(&temporary, learned.write())
        .and_then(|()| std::fs::rename(&temporary, file));
    if saved.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    saved
}

/// Which block of one edition is which of the other, from both installed games; and
/// with `--world`, how much of that world has a pair.
fn run_blocks(args: &[String]) -> i32 {
    use kebitx_migrate::blocks::{self, Verdict};
    let show_all = args.iter().any(|a| a == "--all");
    let world_path = args
        .iter()
        .position(|a| a == "--world")
        .and_then(|i| args.get(i + 1));
    let value_of = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let table_path = value_of("--table");
    let save_path = value_of("--save");
    // a table of states: the one that comes with kebitx, or the one asked for
    let mut learned = match table_path {
        None => kebitx_migrate::learned::Learned::embedded(),
        Some(path) => match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| kebitx_migrate::learned::Learned::parse(&text))
        {
            Ok(table) => table,
            Err(why) => {
                eprintln!("{path}: {why}");
                return 2;
            }
        },
    };
    let report_path = value_of("--java-report");
    if let Some(path) = report_path {
        let added = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| learned.add_java_report(&text));
        match added {
            Ok((defaults, values)) => println!(
                "From Java's own block report: {defaults} default states and {values} property values not known before"
            ),
            Err(why) => {
                eprintln!("{path}: {why}");
                return 2;
            }
        }
    }
    if let Some(path) = save_path {
        if (world_path.is_none() && report_path.is_none()) || !args.iter().any(|a| a == "--states")
        {
            eprintln!(
                "--save needs --states, and --world or --java-report: a table is learned from what the game saved"
            );
            return 2;
        }
        // writing over a table is only for the one that was read
        if Path::new(path).exists() && table_path != Some(path) {
            eprintln!("{path} exists: add --table {path} to add to it");
            return 2;
        }
    }
    let Some(install) = kebitx_core::vanilla::install_dir() else {
        eprintln!(
            "Bedrock's own files are needed: the game is not installed, or set KEBITX_BEDROCK_DIR"
        );
        return 2;
    };
    let Some(jar) = kebitx_migrate::JavaAssets::discover().and_then(|j| j.jar_in(None)) else {
        eprintln!("Java's own files are needed: the game is not installed, or set KEBITX_JAVA_DIR");
        return 2;
    };
    let lang = kebitx_migrate::lang::BedrockLang::from_install(&install);
    let java = blocks::java_side(&jar);
    let bedrock = blocks::bedrock_side(&install, &lang.en);
    let table = blocks::build(&java, &bedrock);
    println!("Blocks, from both installed games:");
    println!(
        "  Java {} blocks, Bedrock {} blocks",
        java.ids.len(),
        bedrock.ids.len()
    );
    println!(
        "  Proven   {:>5}  (two kinds of evidence agree: identifier, English name, picture)",
        table.count(Verdict::Proven)
    );
    println!(
        "  Likely   {:>5}  (one kind of evidence)",
        table.count(Verdict::Likely)
    );
    println!(
        "  Doubtful {:>5}  (the same identifier, and nothing else in common)",
        table.count(Verdict::Doubtful)
    );
    println!("  Java only    {:>5}", table.java_only.len());
    println!("  Bedrock only {:>5}", table.bedrock_only.len());
    println!("  This says which block, and not yet its states.");
    // every pair and its evidence, tab separated, to read or to process
    if args.iter().any(|a| a == "--pairs") {
        for p in &table.pairs {
            println!(
                "{}\t{}\t{:?}\tid={} name={} pic={}\t{}\t{}",
                p.java,
                p.bedrock,
                p.verdict,
                p.same_id as u8,
                p.same_name as u8,
                p.same_picture as u8,
                java.names.get(&p.java).map_or("-", String::as_str),
                bedrock.names.get(&p.bedrock).map_or("-", String::as_str),
            );
        }
        return 0;
    }
    let limit = if show_all { usize::MAX } else { 12 };
    let renamed: Vec<_> = table.pairs.iter().filter(|p| !p.same_id).collect();
    println!();
    println!("  Other identifier in each game: {}", renamed.len());
    for p in renamed.iter().take(limit) {
        println!("    {:32} {:32} {:?}", p.java, p.bedrock, p.verdict);
    }
    let lists: [(&str, Vec<String>); 3] = [
        (
            "Doubtful",
            table
                .pairs
                .iter()
                .filter(|p| p.verdict == Verdict::Doubtful)
                .map(|p| p.java.clone())
                .collect(),
        ),
        ("Java only", table.java_only.clone()),
        ("Bedrock only", table.bedrock_only.clone()),
    ];
    for (title, list) in &lists {
        println!();
        println!("  {title}: {}", list.len());
        for id in list.iter().take(limit) {
            println!("    {id}");
        }
        if list.len() > limit {
            println!("    ... and {} more (use --all)", list.len() - limit);
        }
    }
    let want_states = args.iter().any(|a| a == "--states");
    let mut state_table = want_states.then(|| {
        use kebitx_migrate::states;
        let mut proofs = states::game_proofs(&install);
        learned.apply_to(&mut proofs);
        println!();
        println!(
            "  States kept from worlds: {}, from {} of them, {} disputed",
            learned.pairs.len(),
            learned.worlds.len(),
            learned.disputed.len()
        );
        let mut java_props = states::java_props(&jar);
        learned.extend_props(&mut java_props);
        states::StateTable::new(proofs, java_props).knowing(&learned)
    });
    if let (Some(t), None) = (&state_table, world_path) {
        show_states(t, limit);
    }
    // a report alone: what it taught is all there is to keep
    if let (None, Some(file)) = (world_path, save_path) {
        if let Err(why) = save_table(file, &learned) {
            eprintln!("{file}: {why}");
            return 2;
        }
        println!("    Saved in {file}");
    }
    if let Some(path) = world_path {
        let w = match kebitx_world::inspect(Path::new(path), &mut |_, _| true) {
            Ok(Some(world)) => world,
            Ok(None) => return 2,
            Err(why) => {
                eprintln!("{path}: {why}");
                return 2;
            }
        };
        if let (Some(t), true) = (&mut state_table, w.java) {
            use kebitx_migrate::states;
            let id = kebitx_migrate::learned::fingerprint(&w.name, w.seed);
            let version = w.version.as_deref().unwrap_or("?");
            let added = learned.add_java_world(&id, version, &w.block_states);
            println!();
            if added.already {
                println!("  This Java world is in the table already: nothing added");
            } else {
                println!(
                    "  From this Java world's palettes: {} values of Java's block properties not known before",
                    added.new
                );
            }
            let mut proofs = states::game_proofs(&install);
            learned.apply_to(&mut proofs);
            let mut java_props = states::java_props(&jar);
            learned.extend_props(&mut java_props);
            *t = states::StateTable::new(proofs, java_props).knowing(&learned);
        }
        if let (Some(t), false) = (&mut state_table, w.java) {
            use kebitx_migrate::{placed, states};
            match placed::learn(&install, Path::new(path), &w, &table, &t.java) {
                Ok(found) => {
                    println!();
                    println!(
                        "  In this world, the game's own structures: {} of {} found, in {} places, {} blocks compared",
                        found.found, found.structures, found.placements, found.cells
                    );
                    println!(
                        "    Turned placements: {}. States they and the others both answer: {}, with another answer: {}",
                        found.turned_placements,
                        found.turned_compared,
                        found.turned_disagree.len()
                    );
                    for (java, a, b) in found.turned_disagree.iter().take(limit) {
                        println!(
                            "      {} {:?}: {:?} or {:?}",
                            java.block, java.props, a.props, b.props
                        );
                    }
                    println!(
                        "    States learned from them: {}, left out for having no clear answer: {}",
                        found.pairs.len(),
                        found.disputed
                    );
                    let water: Vec<String> = found
                        .water
                        .iter()
                        .map(|((value, wet), n)| {
                            format!(
                                "waterlogged={value} {} {n}",
                                if *wet { "wet" } else { "dry" }
                            )
                        })
                        .collect();
                    println!(
                        "    Water inside, against Java's waterlogged: {} ({})",
                        water.join(", "),
                        if placed::water_proven(&found.water) {
                            "proven"
                        } else {
                            "not proven"
                        }
                    );
                    let id = kebitx_migrate::learned::fingerprint(&w.name, w.seed);
                    let version = w.version.as_deref().unwrap_or("?");
                    let added = learned.add_world(&id, version, &found);
                    // a table from before these counts has none: a world in it adds them once
                    if !added.already || learned.bedrock_wet.is_empty() {
                        learned.add_bedrock_wet(&w.blocks, &w.wet_blocks);
                    }
                    if !added.already || learned.beings.is_empty() {
                        match kebitx_migrate::kept::learn(Path::new(path), &w.blocks) {
                            Ok(kept) => {
                                println!(
                                    "    What blocks carry: {} blocks. How entities are saved: {} kinds",
                                    kept.holders.len(),
                                    kept.beings.len()
                                );
                                learned.add_kept(&kept);
                            }
                            Err(why) => eprintln!("{path}: {why}"),
                        }
                    }
                    let vocabulary =
                        learned.add_bedrock_vocabulary(&w.block_states, &w.state_types);
                    println!(
                        "    Bedrock block states learned: {vocabulary} values not known before"
                    );
                    if added.already {
                        println!("    This world is in the table already: nothing added");
                    } else {
                        println!(
                            "    New to the table: {}, confirmed: {}, contradicted: {}",
                            added.new,
                            added.confirmed,
                            added.contradicted.len()
                        );
                    }
                    for (java, known, other) in &added.contradicted {
                        println!(
                            "      {}: the table says {}, this world {}",
                            java.text(),
                            known.text(),
                            other.text()
                        );
                    }
                    let mut proofs = states::game_proofs(&install);
                    learned.apply_to(&mut proofs);
                    let mut java_props = states::java_props(&jar);
                    learned.extend_props(&mut java_props);
                    *t = states::StateTable::new(proofs, java_props).knowing(&learned);
                }
                Err(why) => eprintln!("{path}: {why}"),
            }
            show_states(t, limit);
        }
        if let (Some(_), Some(file)) = (&state_table, save_path) {
            if let Err(why) = save_table(file, &learned) {
                eprintln!("{file}: {why}");
                return 2;
            }
            println!("    Saved in {file}");
        }
        let c = blocks::coverage(&table, &w.blocks, w.java, &kebitx_world::bedrock::AIR);
        let total = c.total().max(1) as f64;
        let share = |n: u64| n as f64 * 100.0 / total;
        println!();
        println!("  World {}: {} blocks, without air", w.name, c.total());
        println!(
            "    Proven pair   {:>14}  {:6.2} %",
            c.proven,
            share(c.proven)
        );
        println!(
            "    Likely pair   {:>14}  {:6.2} %",
            c.likely,
            share(c.likely)
        );
        println!(
            "    Doubtful      {:>14}  {:6.2} %",
            c.doubtful,
            share(c.doubtful)
        );
        println!("    No pair       {:>14}  {:6.2} %", c.none, share(c.none));
        println!(
            "    Other add-ons {:>14}  {:6.2} %",
            c.other_namespace,
            share(c.other_namespace)
        );
        println!("    Not usable, most first: {}", c.missing.len());
        for (id, count) in c.missing.iter().take(limit) {
            println!("      {count:>12}  {id}");
        }
        if c.missing.len() > limit {
            println!("      ... and {} more (use --all)", c.missing.len() - limit);
        }
        if let Some(t) = &state_table {
            if w.java {
                println!();
                println!("    States: only from Bedrock to Java so far.");
            } else {
                let s = kebitx_migrate::states::coverage(
                    &table,
                    t,
                    &w.block_states,
                    &kebitx_world::bedrock::AIR,
                );
                let total = (s.proven + s.likely + s.unknown + s.no_block).max(1) as f64;
                let share = |n: u64| n as f64 * 100.0 / total;
                println!();
                println!("    States of these blocks, in Java's words:");
                println!(
                    "      No states, or converted by the game {:>14}  {:6.2} %",
                    s.proven,
                    share(s.proven)
                );
                println!(
                    "      The same words only                 {:>14}  {:6.2} %",
                    s.likely,
                    share(s.likely)
                );
                println!(
                    "      A state nothing here translates     {:>14}  {:6.2} %",
                    s.unknown,
                    share(s.unknown)
                );
                println!(
                    "      The block itself has no pair        {:>14}  {:6.2} %",
                    s.no_block,
                    share(s.no_block)
                );
                let mut stopped: Vec<_> = s.stopped.iter().collect();
                stopped.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(b.0)));
                println!(
                    "      States that stopped them, most first: {}",
                    stopped.len()
                );
                for (state, (count, blocks)) in stopped.iter().take(limit) {
                    let most = blocks
                        .iter()
                        .max_by_key(|(id, n)| (**n, std::cmp::Reverse(*id)))
                        .map_or("", |(id, _)| id.as_str());
                    println!("        {count:>12}  {state}  (most on {most})");
                }
            }
        }
    }
    0
}

/// What a world of either edition has saved. Reads, and never writes.
fn run_world(args: &[String]) -> i32 {
    let show_all = args.iter().any(|a| a == "--all");
    let Some(path) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let w = match kebitx_world::inspect(Path::new(path), &mut |_, _| true) {
        Ok(Some(world)) => world,
        Ok(None) => return 2,
        Err(why) => {
            eprintln!("{path}: {why}");
            return 2;
        }
    };
    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    println!(
        "World: {} ({})",
        w.name,
        if w.java { "Java" } else { "Bedrock" }
    );
    if let Some(version) = &w.version {
        println!("  Last opened with:  {version}");
    }
    if let Some(seed) = w.seed {
        println!("  Seed:              {seed}");
    }
    for (number, d) in &w.dimensions {
        let name = match number {
            _ if d.name.is_some() => d.name.clone().unwrap_or_default(),
            0 => "Overworld".to_string(),
            1 => "Nether".to_string(),
            2 => "The End".to_string(),
            n => format!("Dimension {n}"),
        };
        println!(
            "  {name:18} {} chunks, {} chunk parts, x {}..{}, z {}..{} (in chunks)",
            d.chunks, d.subchunks, d.bounds.min_x, d.bounds.max_x, d.bounds.min_z, d.bounds.max_z
        );
    }
    println!("  Players:           {}", w.players);
    if w.java {
        println!(
            "  Size:              {:.1} MB on disk; unpacked, terrain {:.1} MB, entities {:.1} MB; players {:.1} MB",
            mb(w.disk_bytes),
            mb(w.sizes.terrain),
            mb(w.sizes.entities),
            mb(w.sizes.players)
        );
    } else {
        println!(
            "  Size:              {:.1} MB on disk; unpacked, terrain {:.1} MB, entities {:.1} MB, block entities {:.1} MB, players {:.1} MB, other {:.1} MB",
        mb(w.disk_bytes),
        mb(w.sizes.terrain),
        mb(w.sizes.entities),
        mb(w.sizes.block_entities),
        mb(w.sizes.players),
        mb(w.sizes.other)
        );
    }
    let list = |title: &str, counts: &std::collections::BTreeMap<String, u64>| {
        let mut sorted: Vec<(&String, &u64)> = counts.iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        println!();
        println!(
            "  {title}: {} kinds, {} in all",
            sorted.len(),
            counts.values().sum::<u64>()
        );
        let limit = if show_all { usize::MAX } else { 15 };
        for (name, count) in sorted.iter().take(limit) {
            println!("    {count:>12}  {name}");
        }
        if sorted.len() > limit {
            println!("    ... and {} more (use --all)", sorted.len() - limit);
        }
    };
    list("Blocks", &w.blocks);
    list("Entities", &w.entities);
    list("Block entities", &w.block_entities);
    println!();
    if w.old_subchunks > 0 {
        println!(
            "  {} chunk parts in an old format were not counted.",
            w.old_subchunks
        );
    }
    let d = &w.damage;
    if w.unreadable + (d.tables + d.blocks + d.missing_tables) as u64 > 0 {
        println!(
            "  Not readable: {} values, {} tables, {} blocks, {} tables missing.",
            w.unreadable, d.tables, d.blocks, d.missing_tables
        );
    } else {
        println!("  Everything was read: no damage.");
    }
    0
}

fn run_repair(args: &[String]) -> i32 {
    use kebitx_repair::{Change, Fix};
    if args.first().map(String::as_str) == Some("--undo") {
        let Some(backup) = args.get(1) else {
            eprintln!("{USAGE}");
            return 2;
        };
        return match kebitx_repair::restore(Path::new(backup)) {
            Ok(n) => {
                println!("  restored {n} file(s) from {backup}");
                0
            }
            Err(e) => {
                eprintln!("  {e}");
                1
            }
        };
    }
    if let Some(dir) = args
        .iter()
        .find(|a| !a.starts_with('-') && kebitx_java::is_mod_folder(Path::new(a.as_str())))
    {
        return java::run_java_repair(Path::new(dir), args);
    }
    let mut path = None;
    let mut fixes = vec![Fix::Case];
    let mut do_apply = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => do_apply = true,
            "--fix" => {
                i += 1;
                let parsed: Option<Vec<Fix>> = args
                    .get(i)
                    .map(|s| s.split(',').map(Fix::parse).collect())
                    .unwrap_or(None);
                match parsed {
                    Some(f) if !f.is_empty() => fixes = f,
                    _ => {
                        eprintln!("--fix takes case, looks, unused, or several: --fix case,looks\n{USAGE}");
                        return 2;
                    }
                }
            }
            other if !other.starts_with('-') => path = Some(other.to_string()),
            other => {
                eprintln!("unknown option {other}\n{USAGE}");
                return 2;
            }
        }
        i += 1;
    }
    let Some(path) = path else {
        eprintln!("{USAGE}");
        return 2;
    };
    let root = Path::new(&path);
    if !root.is_dir() {
        eprintln!("not a folder: {path}");
        return 2;
    }
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    if fixes.contains(&Fix::Unused) && catalog.is_empty() {
        // without the catalog, a pack's replacement of a game file looks unused
        eprintln!("  --fix unused needs the game catalog (Minecraft installed): refusing to delete without it");
        return 2;
    }
    println!("Kebitx Repair — {path}");
    let plan = kebitx_repair::plan(root, &catalog, &fixes);
    if plan.changes.is_empty() {
        println!("  nothing to repair");
        return 0;
    }
    let (mut edits, mut deletes, mut bytes) = (0, 0, 0u64);
    for c in &plan.changes {
        let rel = c
            .file()
            .strip_prefix(root)
            .unwrap_or(c.file())
            .display()
            .to_string();
        match c {
            Change::Edit {
                old,
                new,
                occurrences,
                reason,
                ..
            } => {
                edits += 1;
                println!("  EDIT    {rel}: {old} -> {new} ({occurrences}x)");
                println!("          {reason}");
            }
            Change::Rewrite { reason, .. } => {
                edits += 1;
                println!("  EDIT    {rel}");
                println!("          {reason}");
            }
            Change::Delete {
                bytes: b, reason, ..
            } => {
                deletes += 1;
                bytes += b;
                println!("  DELETE  {rel} ({:.1} KB): {reason}", *b as f64 / 1024.0);
            }
        }
    }
    println!();
    println!(
        "  {edits} edit(s), {deletes} deletion(s) ({:.2} MB)",
        bytes as f64 / 1048576.0
    );
    if !do_apply {
        println!("  preview only: nothing was written. Run again with --apply to repair.");
        return 0;
    }
    match kebitx_repair::apply(root, &plan, &catalog) {
        Ok(r) => {
            let s = |s: &kebitx_repair::Score| {
                format!(
                    "{} broken, {} case, {} compat errors, {} unused, {} seen wrong, {} heavy",
                    s.broken,
                    s.case_mismatches,
                    s.compat_errors,
                    s.unused_assets,
                    s.looks_wrong,
                    s.heavy
                )
            };
            println!("  before: {}", s(&r.before));
            println!("  after:  {}", s(&r.after));
            if r.kept {
                println!("  KEPT: strictly better. Backup: {}", r.backup.display());
                println!(
                    "  undo with: kebitx repair --undo \"{}\"",
                    r.backup.display()
                );
                0
            } else {
                println!("  ROLLED BACK: not strictly better; every file is as it was");
                1
            }
        }
        Err(e) => {
            eprintln!("  {e}");
            1
        }
    }
}

fn print_steps(r: &kebitx_build::BuildReport) {
    println!("  copied {} files to {}", r.files, r.work.display());
    for (name, t) in &r.filters {
        println!("  filter {name}: ok ({} ms)", t.as_millis());
    }
    if r.checked {
        println!(
            "  check: {} broken reference(s), {} compatibility error(s)",
            r.broken, r.compat_errors
        );
    }
}

fn print_built(r: &kebitx_build::BuildReport) {
    print_steps(r);
    for p in &r.exported {
        println!("  exported {}", p.display());
    }
    println!("  OK");
}

fn print_failed(e: &kebitx_build::BuildError) {
    print_steps(&e.report);
    eprintln!("  BUILD FAILED at {}: {}", e.stage, e.message);
}

/// An add-on as one thing: what goes from each of its packs to the other.
fn print_connections(c: &kebitx_core::connect::Connections, show_all: bool) {
    if !c.is_whole() && c.away == 0 {
        return;
    }
    println!("  Between packs:");
    if c.is_whole() {
        println!("    checked together: {}", c.packs.join(", "));
        println!("    {} joined;  {} not", c.joined, c.loose.len());
    }
    if c.away > 0 {
        println!("    {} pack(s) it needs are not here", c.away);
    }
    for l in c.loose.iter().take(if show_all { usize::MAX } else { 10 }) {
        let e = explain::loose(l);
        println!(
            "    LOOSE    {:?} {} -> {}  ({})",
            l.kind, l.owner, l.wants, l.file
        );
        println!("               [{}] {}", e.confidence.name(), e.fix);
    }
    if !show_all && c.loose.len() > 10 {
        println!("    ... {} more (--all shows them)", c.loose.len() - 10);
    }
    println!();
}

/// Why a model or texture looks wrong. Warnings: they explain a visual
/// defect, they do not stop the game from loading anything.
fn print_graphics(g: &graphics::GraphicsReport, show_all: bool) {
    let limit = if show_all { usize::MAX } else { 10 };
    println!("  Graphics:");
    println!(
        "    {} models ({} declare no canvas, skipped), {} cubes; {} texture/model pairs checked",
        g.models, g.models_without_canvas, g.cubes, g.pairs_checked
    );
    println!("    {} entity animations compared bone by bone ({} entities skipped: a model of theirs is not in the packs)",
             g.animations_checked, g.entities_unknown_bones);
    println!(
        "    {} move some bones the model lacks (normal for shared animations, not listed)",
        g.animations_partial
    );
    let count = |tag: &str| g.issues.iter().filter(|i| graphics_tag(i) == tag).count();
    println!(
        "    UV outside the canvas: {};  stretched textures: {};  animations that move nothing: {}",
        count("UV"),
        count("STRETCH"),
        count("BONES")
    );
    println!("    bones hanging from nothing: {};  repeated bone names: {};  inverted cubes: {};  compiled shaders: {}",
             count("PARENT"), count("DUPBONE"), count("INVERT"), count("SHADER"));
    println!(
        "    faces that flicker: {};  damaged images: {};  flipbooks past their image: {};  cubes with nothing painted: {} (information)",
        count("FIGHT"), count("DAMAGED"), count("FRAMES"), count("UNPAINT")
    );
    println!(
        "    information: empty cubes {}, extreme animation scales {}, Vibrant Visuals packs {}",
        count("EMPTY"),
        count("SCALE"),
        count("VIBRANT")
    );
    // defects first, then what only explains a look
    let mut issues: Vec<&GraphicsIssue> = g.issues.iter().collect();
    issues.sort_by_key(|i| i.is_info());
    for i in issues.iter().take(limit) {
        let tag = graphics_tag(i);
        match i {
            GraphicsIssue::UvOutside { geometry, file, cubes, worst, bone, .. } =>
                println!("    {tag:8} {geometry}: {cubes} cube(s) outside, worst {worst:.1} texels (bone '{bone}')  ({file})"),
            GraphicsIssue::Stretched { geometry, texture, declared, image, entities, .. } =>
                println!("    {tag:8} {texture} is {}x{}, {geometry} expects {}:{}  (used by {})",
                         image.0, image.1, declared[0], declared[1], entities.join(", ")),
            GraphicsIssue::AnimationBones { entity, animation, missing } =>
                println!("    {tag:8} {entity}: {animation} does nothing — the model has none of: {}", missing.join(", ")),
            GraphicsIssue::BoneParentMissing { geometry, file, bone, parent } =>
                println!("    {tag:8} {geometry}: bone '{bone}' hangs from '{parent}', which the model does not have  ({file})"),
            GraphicsIssue::DuplicateBones { geometry, file, bones } =>
                println!("    {tag:8} {geometry}: more than one bone named {}  ({file})", bones.join(", ")),
            GraphicsIssue::InvertedCubes { geometry, file, cubes, bone, .. } =>
                println!("    {tag:8} {geometry}: {cubes} cube(s) inside out (first in bone '{bone}')  ({file})"),
            GraphicsIssue::FightingFaces { geometry, file, texture, pairs, bone, .. } =>
                println!("    {tag:8} {geometry}: {pairs} pair(s) of faces in one plane, with {texture} (first in bone '{bone}')  ({file})"),
            GraphicsIssue::UnpaintedCubes { geometry, file, texture, of, which, .. } =>
                println!("    {tag:8} {geometry}: {} of {of} cube(s) with nothing painted in {texture}  ({file})", which.len()),
            GraphicsIssue::DamagedImage { file, why, .. } =>
                println!("    {tag:8} {file}: {why}"),
            GraphicsIssue::FlipbookFrames { texture, there, asked, .. } =>
                println!("    {tag:8} {texture}: asks for {asked} frames, and has {there}"),
            GraphicsIssue::EmptyCubes { geometry, file, cubes } =>
                println!("    {tag:8} {geometry}: {cubes} cube(s) of size 0  ({file})"),
            GraphicsIssue::AnimationScale { animation, file, bone, value } =>
                println!("    {tag:8} {animation}: bone '{bone}' scaled to [{}, {}, {}]  ({file})", value[0], value[1], value[2]),
            GraphicsIssue::ShaderNeedsModifiedClient { pack, files } =>
                println!("    {tag:8} {pack}: {files} compiled shader file(s) (*.material.bin)"),
            GraphicsIssue::VibrantVisuals { pack, parts } =>
                println!("    {tag:8} {pack}: Vibrant Visuals content ({})", parts.join(", ")),
        }
        print_explanation(&explain::graphics(i));
    }
    if issues.len() > limit {
        println!("    ... and {} more (use --all)", issues.len() - limit);
    }
    println!();
}

fn graphics_tag(i: &GraphicsIssue) -> &'static str {
    match i {
        GraphicsIssue::UvOutside { .. } => "UV",
        GraphicsIssue::Stretched { .. } => "STRETCH",
        GraphicsIssue::AnimationBones { .. } => "BONES",
        GraphicsIssue::BoneParentMissing { .. } => "PARENT",
        GraphicsIssue::DuplicateBones { .. } => "DUPBONE",
        GraphicsIssue::InvertedCubes { .. } => "INVERT",
        GraphicsIssue::FightingFaces { .. } => "FIGHT",
        GraphicsIssue::UnpaintedCubes { .. } => "UNPAINT",
        GraphicsIssue::DamagedImage { .. } => "DAMAGED",
        GraphicsIssue::FlipbookFrames { .. } => "FRAMES",
        GraphicsIssue::EmptyCubes { .. } => "EMPTY",
        GraphicsIssue::AnimationScale { .. } => "SCALE",
        GraphicsIssue::ShaderNeedsModifiedClient { .. } => "SHADER",
        GraphicsIssue::VibrantVisuals { .. } => "VIBRANT",
    }
}

/// The second line of every listed finding: confidence and a fix.
fn print_explanation(e: &explain::Explanation) {
    println!("               [{}] {}", e.confidence.name(), e.fix);
}

/// Unused and duplicated textures/sounds. Information for optimisation (size
/// matters on phones); never part of the exit code.
fn print_assets(e: &Extras, no_catalog: bool, show_all: bool) {
    let limit = if show_all { usize::MAX } else { 10 };
    let mb = |b: u64| b as f64 / (1024.0 * 1024.0);

    let u = &e.unused;
    println!("  Unused assets (textures and sounds nothing references):");
    println!(
        "    scanned {} files; {} used by the game itself (replacements, engine paths)",
        u.scanned, u.replace_game
    );
    println!(
        "    unused: {} files, {:.2} MB",
        u.unused.len(),
        mb(u.bytes())
    );
    if no_catalog {
        println!("    note: without the game catalog, replacements of game files look unused");
    }
    for a in u.unused.iter().take(limit) {
        println!(
            "    {:>9.1} KB  {}/{}",
            a.bytes as f64 / 1024.0,
            a.pack,
            a.path
        );
    }
    if u.unused.len() > limit {
        println!("    ... and {} more (use --all)", u.unused.len() - limit);
    }
    println!();

    let defs = &e.defs;
    println!("  Unused definitions (geometry, animations, controllers nothing names):");
    let count = |k: DefKind| defs.unused.iter().filter(|u| u.kind == k).count();
    println!("    {} defined; unused: {} geometry, {} animations, {} animation controllers, {} render controllers",
             defs.defined, count(DefKind::Geometry), count(DefKind::Animation),
             count(DefKind::AnimationController), count(DefKind::RenderController));
    for u in defs.unused.iter().take(limit) {
        println!("    {:20} {}  ({})", u.kind.name(), u.id, u.file);
    }
    if defs.unused.len() > limit {
        println!("    ... and {} more (use --all)", defs.unused.len() - limit);
    }
    println!();

    let d = &e.dups;
    let wasted: u64 = d.iter().map(|g| g.wasted()).sum();
    println!("  Identical files (same bytes; never merged automatically):");
    println!(
        "    {} groups, {:.2} MB in extra copies",
        d.len(),
        mb(wasted)
    );
    for g in d.iter().take(limit) {
        println!(
            "    {:>9.1} KB x{}  {}",
            g.bytes as f64 / 1024.0,
            g.files.len(),
            g.files.join(", ")
        );
    }
    if d.len() > limit {
        println!("    ... and {} more (use --all)", d.len() - limit);
    }
    println!();
}

fn print_compat(c: &CompatReport, show_all: bool) {
    println!(
        "  Compatibility ({} packs, behavior packs included):",
        c.packs
    );
    println!(
        "    errors:   {}  (the game refuses or drops something)",
        c.errors()
    );
    println!(
        "    warnings: {}  (two different versions, the game silently keeps one)",
        c.warnings()
    );
    // errors first: they are what stops a world from working
    let mut issues: Vec<&CompatIssue> = c.issues.iter().collect();
    issues.sort_by_key(|i| i.severity() != Severity::Error);
    let limit = if show_all { usize::MAX } else { 12 };
    let v = |v: &[u32; 3]| format!("{}.{}.{}", v[0], v[1], v[2]);
    for i in issues.iter().take(limit) {
        match i {
            CompatIssue::DuplicateUuid { uuid, places } =>
                println!("    ERROR  uuid {uuid} used by: {}", places.join(", ")),
            CompatIssue::EngineTooNew { pack, needs, game } =>
                println!("    ERROR  {pack} needs Minecraft {} (installed: {})", v(needs), v(game)),
            CompatIssue::MissingDependency { pack, uuid } =>
                println!("    ERROR  {pack} depends on pack {uuid}, not in the world"),
            CompatIssue::MissingListedPack { list, uuid } =>
                println!("    ERROR  {list} activates {uuid}, not in the world"),
            CompatIssue::NotActivated { pack } =>
                println!("    WARN   {pack} is in the world but not activated"),
            CompatIssue::ConflictingFile { path, packs } =>
                println!("    WARN   {path} differs in: {}", packs.join(", ")),
            CompatIssue::ConflictingDefinition { kind, id, places } =>
                println!("    WARN   {kind} {id} defined differently in: {}", places.join(", ")),
            CompatIssue::InvalidModuleVersion { pack, module, version } =>
                println!("    ERROR  {pack} requires {module} version '{version}', not a valid version"),
            CompatIssue::ConflictingModuleVersions { pack, module, versions } =>
                println!("    ERROR  {pack} requires {module} twice: {}", versions.join(" and ")),
            CompatIssue::BetaApisOff { pack, module, version } =>
                println!("    ERROR  {pack} uses {module} {version}; the world has Beta APIs off, its scripts will not run"),
            CompatIssue::NeedsBetaApis { pack, module, version } =>
                println!("    WARN   {pack} uses {module} {version}: needs the Beta APIs experiment on"),
        }
        print_explanation(&explain::compat(i));
    }
    if issues.len() > limit {
        println!("    ... and {} more (use --all)", issues.len() - limit);
    }
    println!();
}

/// Which script modules the packs use, and at which versions. Kebitx cannot
/// read which versions the installed game supports, so it shows them instead.
fn print_modules(inv: &ModuleInventory) {
    if inv.is_empty() {
        return;
    }
    println!("  Script modules used (compare with what your game version supports):");
    for (module, versions) in inv {
        for (version, packs) in versions {
            println!("    {module} {version}: {}", packs.join(", "));
        }
    }
    println!();
}

fn print_catalog(c: &VanillaCatalog) {
    if c.is_empty() {
        println!("  Vanilla catalog:     NOT FOUND — every vanilla reference will");
        println!("                       look missing. Install not detected.");
    } else {
        println!(
            "  Vanilla catalog:     Minecraft {} — {} textures, {} geometries",
            c.version,
            c.texture_count(),
            c.geometry_count()
        );
        println!("                       {} animations, {} anim controllers, {} render controllers, {} materials",
                 c.animation_count(), c.animation_controller_count(), c.render_controller_count(), c.material_count());
        println!(
            "                       from {} bundles ({} unreadable){}",
            c.bundles_read,
            c.bundles_bad,
            if c.from_cache {
                ", cached (KEBITX_NO_CACHE=1 to rebuild)"
            } else {
                ""
            }
        );
    }
    println!();
}

fn print_report(r: &AnalysisReport) {
    if r.behavior_pack {
        println!("  Behavior files read: {}", r.behavior_files);
        println!("  References followed: {}", r.behavior_refs);
        println!("    resolved:          {}", r.behavior_resolved);
        println!(
            "    the game's:        {}  (`minecraft:` names are not judged)",
            r.behavior_external
        );
        println!(
            "    unverified:        {}  (may be in a pack that is not here)",
            r.behavior_unverified
        );
        println!("    missing:           {}", r.behavior_missing);
        println!(
            "    dead:              {}  (names what does not exist; that part does nothing)",
            r.behavior_dead
        );
        println!();
    }
    println!("  Entities:            {}", r.entities);
    println!();
    println!("  Textures declared:   {}", r.textures_declared);
    println!("  Textures resolved:   {}", r.textures_resolved);
    println!(
        "  Textures external:   {}  (the game provides them)",
        r.textures_external
    );
    println!("  Textures missing:    {}", r.textures_missing);
    println!();
    println!("  Geometry declared:   {}", r.geometry_declared);
    println!("  Geometry resolved:   {}", r.geometry_resolved);
    println!(
        "  Geometry external:   {}  (the game provides them)",
        r.geometry_external
    );
    println!("  Geometry missing:    {}", r.geometry_missing);
    println!();
    println!(
        "  Animations declared: {}  (animations + animation controllers)",
        r.animations_declared
    );
    println!("  Animations resolved: {}", r.animations_resolved);
    println!("  Animations external: {}", r.animations_external);
    println!("  Animations missing:  {}", r.animations_missing);
    println!();
    println!("  Render ctrl declared: {}", r.render_controllers_declared);
    println!("  Render ctrl resolved: {}", r.render_controllers_resolved);
    println!("  Render ctrl external: {}", r.render_controllers_external);
    println!("  Render ctrl missing:  {}", r.render_controllers_missing);
    println!();
    println!("  Materials declared:  {}", r.materials_declared);
    println!(
        "  Materials resolved:  {}  (a pack's materials/*.material)",
        r.materials_resolved
    );
    println!(
        "  Materials external:  {}  (the game provides them)",
        r.materials_external
    );
    println!("  Materials missing:   {}", r.materials_missing);
    if r.materials_unchecked > 0 {
        println!(
            "  Materials unchecked: {}  (no game catalog: not provable)",
            r.materials_unchecked
        );
    }
    println!();
    println!(
        "  Slots checked:       {}  (Texture./Geometry./Material. a controller asks for)",
        r.slots_checked
    );
    println!("  Slots resolved:      {}", r.slots_resolved);
    println!(
        "  Slots bounded:       {}  (array; the runtime picks, some candidates exist)",
        r.slots_bounded
    );
    println!(
        "  Slots opaque:        {}  (Molang expression; not evaluated)",
        r.slots_opaque
    );
    println!("  Slots missing:       {}", r.slots_missing);
    println!();
    println!(
        "  Atlas entries:       {}  ({} texture paths)",
        r.atlas_entries, r.atlas_paths
    );
    println!("  Atlas resolved:      {}", r.atlas_resolved);
    println!("  Atlas external:      {}", r.atlas_external);
    println!("  Atlas missing:       {}", r.atlas_missing);
    println!(
        "  Atlas EMPTY:         {}  (a shortname with no texture: pink, guaranteed)",
        r.atlas_empty
    );
    println!();
    println!(
        "  Case mismatches:     {}  (work on Windows, pink on Android/iOS)",
        r.case_mismatches
    );
    println!(
        "  Unreadable files:    {}  (not analysed, so not counted as broken)",
        r.unreadable
    );
    println!();
}

fn print_issues(r: &AnalysisReport, show_all: bool) {
    if r.issues.is_empty() {
        return;
    }
    let limit = if show_all { usize::MAX } else { 12 };
    println!("  Issues:");
    for i in r.issues.iter().take(limit) {
        match i {
            Issue::Missing {
                kind,
                owner,
                reference,
            } => println!("    MISSING  {kind:20} {owner} -> {reference}"),
            Issue::Dead {
                kind,
                owner,
                reference,
            } => println!("    DEAD     {kind:20} {owner} -> {reference}"),
            Issue::CaseMismatch {
                owner,
                reference,
                on_disk,
            } => println!("    CASE     {owner}: '{reference}' is on disk as '{on_disk}'"),
            Issue::EmptyTextureSet { file, shortname } => {
                println!("    EMPTY    {file}: '{shortname}' declares no texture")
            }
            Issue::Unreadable { file, why } => println!("    UNREAD   {file}: {why}"),
        }
        print_explanation(&explain::issue(i));
    }
    if r.issues.len() > limit {
        println!("    ... and {} more (use --all)", r.issues.len() - limit);
    }
    println!();
}

fn summary(r: &AnalysisReport) -> usize {
    let broken = r.broken();
    if r.behavior_pack && r.behavior_refs == 0 && broken == 0 && r.case_mismatches == 0 {
        println!("  Nothing to check: this behavior pack names no file, item or event.");
    } else if broken == 0 && r.case_mismatches == 0 {
        println!("  OK — no broken references.");
    } else {
        if broken > 0 {
            println!("  {broken} broken reference(s) (KnownMissing or empty set).");
        }
        if r.case_mismatches > 0 {
            println!(
                "  {} case mismatch(es): fine on Windows, broken on Android/iOS.",
                r.case_mismatches
            );
        }
    }
    if r.behavior_dead > 0 {
        println!(
            "  {} dead reference(s): they name what does not exist, and that part does nothing.",
            r.behavior_dead
        );
    }
    // Case mismatches fail the run too: the world is played from phones.
    broken + r.case_mismatches
}

/// module -> version -> packs, as `compat::module_inventory` returns it.
type ModuleInventory =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<String>>>;

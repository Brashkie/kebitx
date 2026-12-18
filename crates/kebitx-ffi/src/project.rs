//! For who makes add-ons: an add-on project (a folder with `kebitx.json`) built, and two versions of
//! a pack or a world compared.

use crate::Lines;
use kebitx_build::config::{Project, Target, PROJECT_FILE};
use kebitx_build::BuildOptions;
use kebitx_core::analyze::holds_nothing;
use kebitx_core::i18n::{tf, tr};
use kebitx_core::json::Json;
use kebitx_core::regression;
use kebitx_core::vanilla::VanillaCatalog;
use kebitx_java::modset::Progress;
use std::path::Path;

pub fn is_project(root: &Path) -> bool {
    root.join(PROJECT_FILE).is_file()
}

/// The name of a file or folder, without where it is.
fn short(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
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

/// What a project is: its packs, and in `details` the programs of its own that building it runs.
/// `targets` says what it can be built into, its own choice first.
pub fn project_report(root: &Path) -> String {
    let project = match Project::load(root) {
        Ok(project) => project,
        Err(why) => return nothing(root, "This add-on project cannot be read", why),
    };
    let mut targets = vec!["development", "mcaddon", "mcpack", "local"];
    if project.world.is_some() {
        targets.push("mcworld");
    }
    let own = targets
        .iter()
        .position(|t| Target::parse(t) == Some(project.target));
    if let Some(own) = own {
        let own = targets.remove(own);
        targets.insert(0, own);
    }
    let packs = [&project.behavior, &project.resource];
    let commands: Vec<String> = project.filters.iter().map(|f| f.run.join(" ")).collect();
    let mut extra = vec![
        ("nothing".to_string(), Json::Bool(true)),
        ("targets".to_string(), Json::Str(targets.join(" "))),
    ];
    if !commands.is_empty() {
        extra.push(("details".to_string(), Json::Str(commands.join("\n"))));
    }
    Lines {
        kind: tf("Add-on project: {0}", &[&project.name]),
        broken: 0,
        summary: vec![
            tf("Packs: {0}", &[&packs.iter().flat_map(|p| p.iter()).count()]),
            tr("Build it to check it and put it in the game, or in a file to share. What you wrote is not touched.")
                .to_string(),
        ],
        problems: Vec::new(),
        notes: Vec::new(),
        extra,
    }
    .json(root)
}

/// Builds a project into one of its `targets`: a report with what it made, the first of it as
/// `package_file`. What does not pass the analysis is not exported.
pub fn build_json(root: &Path, target: &str) -> Option<String> {
    const FAILED: &str = "It could not be built";
    let target = Target::parse(target)?;
    let project = match Project::load(root) {
        Ok(project) => project,
        Err(why) => return Some(nothing(root, "This add-on project cannot be read", why)),
    };
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    let options = BuildOptions {
        target: Some(target),
        check: None,
    };
    let built = match kebitx_build::build(&project, &options, &catalog) {
        Ok(built) => built,
        Err(error) => {
            let r = &error.report;
            let why = if r.broken + r.compat_errors > 0 {
                tf(
                    "{0} broken references and {1} compatibility errors: nothing was exported. Open its packs here to see them.",
                    &[&r.broken, &r.compat_errors],
                )
            } else {
                error.message.clone()
            };
            return Some(nothing(root, FAILED, why));
        }
    };
    let mut extra = Vec::new();
    if let Some(first) = built.exported.first() {
        let first = first.to_string_lossy().to_string();
        extra.push(("package_file".to_string(), Json::Str(first)));
    }
    let checked = if built.checked {
        "It was analysed before: nothing in it is broken."
    } else {
        "It was not analysed: the project asks for that."
    };
    let lines = Lines {
        kind: tf("Add-on built: {0}", &[&project.name]),
        broken: 0,
        summary: vec![tf("Files: {0}", &[&built.files]), tr(checked).to_string()],
        problems: Vec::new(),
        notes: built
            .exported
            .iter()
            .map(|p| format!("{}: {}", short(p), p.display()))
            .collect(),
        extra,
    };
    Some(lines.json(root))
}

/// What changed from `before` to `after`: what works no more as `problems`, with `kept` when there
/// is none; and the rest as rows for a list, `what\tname\t`.
pub fn compare_json(after: &Path, before: &Path, go: Progress) -> Option<String> {
    const FAILED: &str = "They could not be compared";
    for root in [before, after] {
        if !root.is_dir() || holds_nothing(root) {
            let why = tf("There is no pack and no world in {0}", &[&root.display()]);
            return Some(nothing(after, FAILED, why));
        }
    }
    let same = before.canonicalize().ok() == after.canonicalize().ok();
    if same {
        let why = tr("They are the same folder: choose a copy from before.");
        return Some(nothing(after, FAILED, why.to_string()));
    }
    let stages = [
        "Reading the game",
        "Reading the one from before",
        "Reading this one",
    ];
    let mut next = |i: usize| go(tr(stages[i]), i, stages.len());
    if !next(0) {
        return Some(crate::cancelled(after));
    }
    let catalog = VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty);
    if !next(1) {
        return Some(crate::cancelled(after));
    }
    let was = regression::snapshot(before, &catalog);
    if !next(2) {
        return Some(crate::cancelled(after));
    }
    let is = regression::snapshot(after, &catalog);
    let r = regression::compare(&was, &is);
    let mut notes = Vec::new();
    let mut add = |what: &str, items: &mut dyn Iterator<Item = String>| {
        for item in items {
            notes.push(format!("{what}\t{}\t", item.replace(['\t', '\n'], " ")));
        }
    };
    add("New problem", &mut r.new_problems.iter().map(|p| is.say(p)));
    add("Pack gone", &mut r.removed_packs.iter().cloned());
    add("Fixed", &mut r.fixed_problems.iter().map(|p| was.say(p)));
    let of_kind = |(kind, id): &(&str, String)| format!("{} {id}", tr(kind));
    add("Removed", &mut r.removed.iter().map(of_kind));
    add("Added", &mut r.added.iter().map(of_kind));
    add("Pack added", &mut r.added_packs.iter().cloned());
    let worse = r.is_regression();
    let kind = if worse {
        "It got worse: something that worked fails now"
    } else if notes.is_empty() {
        "Nothing changed between them"
    } else {
        "Nothing that worked fails now"
    };
    let mut extra = vec![("world_view".to_string(), Json::Bool(true))];
    extra.push(("compared".to_string(), Json::Bool(true)));
    extra.push(("kept".to_string(), Json::Bool(!worse)));
    if !r.removed.is_empty() {
        let help = tr("What was removed may still be used by other packs or worlds.");
        extra.push(("details".to_string(), Json::Str(help.to_string())));
    }
    let lines = Lines {
        kind: tr(kind).to_string(),
        broken: r.new_problems.len() + r.removed_packs.len(),
        summary: vec![
            tf(
                "Problems: {0} before, {1} now",
                &[&was.problems.len(), &is.problems.len()],
            ),
            tf("Compared with {0}", &[&short(before)]),
        ],
        problems: Vec::new(),
        notes,
        extra,
    };
    Some(lines.json(after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name)
    }
    fn parse(report: &str) -> Json {
        kebitx_core::json::parse(report).unwrap()
    }
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    #[test]
    fn a_project_says_what_it_runs_and_is_built() {
        let dir = std::env::temp_dir().join(format!("kebitx-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        copy(&fixture("build_project"), &dir);
        let write = |filters: &str| {
            let text = format!(
                r#"{{"name":"mine","packs":{{"behavior":"packs/BP","resource":"packs/RP"}},"check":false,
                "filters":[{filters}],"export":{{"target":"mcaddon"}}}}"#
            );
            std::fs::write(dir.join(PROJECT_FILE), text).unwrap();
        };
        // the programs it would run are said before anything runs
        write(r#"{"run":["node","x.js"]}"#);
        let report = parse(&project_report(&dir));
        let text = |j: &Json, key: &str| j.get(key).and_then(Json::as_str).map(str::to_string);
        assert_eq!(text(&report, "details").as_deref(), Some("node x.js"));
        assert!(text(&report, "targets").unwrap().starts_with("mcaddon "));

        write("");
        let report = parse(&build_json(&dir, "local").unwrap());
        let made = PathBuf::from(text(&report, "package_file").expect("something made"));
        assert!(made.join("manifest.json").is_file(), "{made:?}");
        assert!(build_json(&dir, "no such thing").is_none());
        // a project that cannot be read says why, and builds nothing
        std::fs::write(dir.join(PROJECT_FILE), "{").unwrap();
        for report in [project_report(&dir), build_json(&dir, "local").unwrap()] {
            let report = parse(&report);
            assert_eq!(report.get("nothing"), Some(&Json::Bool(true)));
            assert_eq!(report.get("targets"), None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_stops_working_is_said_in_words() {
        let dir = std::env::temp_dir().join(format!("kebitx-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (good, broken) = (dir.join("good"), dir.join("broken"));
        for to in [&good, &broken] {
            copy(&fixture("build_project/packs/RP"), to);
        }
        // the picture its entity names is gone
        std::fs::remove_file(broken.join("textures/entity/crate.png")).unwrap();
        let worse = compare_json(&broken, &good, &mut |_, _, _| true).unwrap();
        let worse = parse(&worse);
        assert_eq!(worse.get("kept"), Some(&Json::Bool(false)));
        let notes = worse.get("notes").and_then(Json::as_array).unwrap();
        let first = notes[0].as_str().unwrap();
        assert!(first.starts_with("New problem\t"), "{first}");
        // for people, and not as the engine writes them down
        assert!(!first.contains('{'), "{first}");
        let better = compare_json(&good, &broken, &mut |_, _, _| true).unwrap();
        assert_eq!(parse(&better).get("kept"), Some(&Json::Bool(true)));
        let nothing = Json::Bool(true);
        for wrong in [good.clone(), fixture("deflate")] {
            let report = compare_json(&good, &wrong, &mut |_, _, _| true).unwrap();
            assert_eq!(parse(&report).get("nothing"), Some(&nothing), "{wrong:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

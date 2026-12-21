//! Repairs through the C ABI: the same plan, backup, second analysis and undo as
//! `kebitx repair`, with the safe fixes only: wrong case and what is seen wrong in a Bedrock
//! pack or world, and duplicate jars in a Java mods folder. Deleting files or taking
//! out incompatible mods stays in the CLI, where it must be asked for by name.
//!
//! What is applied must be what was shown: the preview gives a fingerprint of
//! its changes, and applying plans again and refuses if they differ. When only some were asked
//! for, their keys come after it, so that it applies those and no other.

use crate::visual::{sights, Findings};
use crate::Lines;
use kebitx_core::codec::crc32;
use kebitx_core::i18n::{tf, tr};
use kebitx_core::json::Json;
use kebitx_core::vanilla::VanillaCatalog;
use kebitx_java::modset::ModFolder;
use kebitx_java::repair as mods;
use kebitx_repair::plan::add_looks;
use kebitx_repair::{Change, Fix};
use std::path::Path;
use std::sync::Arc;

/// What a folder's repair would do, as lines, and how to carry it out.
enum Planned {
    Bedrock {
        plan: kebitx_repair::Plan,
        catalog: Arc<VanillaCatalog>,
        /// Each change as a report gives a cause, to be seen before and after.
        causes: Vec<String>,
    },
    Mods {
        removals: Vec<mods::Removal>,
        jar: Option<kebitx_java::JavaJar>,
    },
    /// Nothing here can be repaired this way: why.
    Unsupported(&'static str),
}

/// With `only`, the repairs with those keys, one per line, and nothing else.
fn planned(root: &Path, only: Option<&str>) -> Planned {
    if kebitx_java::is_mod_folder(root) {
        let folder = ModFolder::open(root);
        let jar = kebitx_java::JavaAssets::discover().and_then(|j| folder.game_for(&j));
        let report = folder.analyze(jar.as_ref());
        return Planned::Mods {
            removals: mods::plan(&report, &[mods::Fix::Duplicates]),
            jar,
        };
    }
    if kebitx_java::is_java(root) {
        return Planned::Unsupported(tr(
            "Repairs exist for Bedrock packs and worlds, and for Java mods folders.",
        ));
    }
    if !root.is_dir() {
        return Planned::Unsupported(tr("Not a folder."));
    }
    // from the files as they are now, and not as someone who looks at them kept them
    let _changing = kebitx_core::snapshot::Changing::now();
    let catalog = Arc::new(VanillaCatalog::discover().unwrap_or_else(VanillaCatalog::empty));
    let mut plan = match only {
        None => kebitx_repair::plan(root, &catalog, &[Fix::Case]),
        Some(_) => kebitx_repair::Plan::default(),
    };
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    let mut causes: Vec<String> = Vec::new();
    for c in &plan.changes {
        if let Change::Edit {
            old, new, reason, ..
        } = c
        {
            let (what, why) = (clean(&format!("{old} → {new}")), clean(reason));
            let file = c.file().strip_prefix(root).unwrap_or(c.file());
            causes.push(format!("1\t{what}\t{why}\t{}\t\t", file.display()));
        }
    }
    let keys: Option<Vec<String>> = only.map(|o| o.lines().map(str::to_string).collect());
    let found = Findings::now(root, Arc::clone(&catalog));
    let (sights, all) = sights(&found);
    let chosen = match &keys {
        Some(keys) => found.repairs(Some(keys)),
        None => all,
    };
    found.keep();
    for r in &chosen.repairs {
        let seen = sights.iter().find(|s| s.repairs.contains(&r.key));
        let files: Vec<String> = r
            .files
            .iter()
            .map(|f| clean(&f.strip_prefix(root).unwrap_or(f).display().to_string()))
            .collect();
        causes.push(format!(
            "1\t{}\t{}\t{}\t{}\t{}",
            clean(&r.what),
            seen.map_or(String::new(), |s| clean(&s.what)),
            files.join("\n"),
            seen.map_or(String::new(), |s| clean(&s.view)),
            r.key
        ));
    }
    add_looks(&mut plan.changes, chosen.changes());
    Planned::Bedrock {
        plan,
        catalog,
        causes,
    }
}

fn change_lines(root: &Path, planned: &Planned) -> Vec<String> {
    match planned {
        Planned::Bedrock { plan, .. } => plan
            .changes
            .iter()
            .map(|c| {
                let file = c.file().strip_prefix(root).unwrap_or(c.file()).display();
                match c {
                    Change::Edit {
                        old,
                        new,
                        occurrences,
                        reason,
                        ..
                    } => tf(
                        "Edit {0}: {1} -> {2} ({3}x). {4}",
                        &[&file, old, new, occurrences, reason],
                    ),
                    Change::Rewrite { new, reason, .. } => {
                        // and what it would hold: another content is another change
                        let sum = format!("{:08x}", crc32(new));
                        tf("Edit {0}. {1} ({2})", &[&file, reason, &sum])
                    }
                    Change::Delete { reason, .. } => tf("Delete {0}. {1}", &[&file, reason]),
                }
            })
            .collect(),
        Planned::Mods { removals, .. } => removals
            .iter()
            .map(|r| tf("Take out {0}: {1}", &[&r.jar, &r.reason]))
            .collect(),
        Planned::Unsupported(_) => Vec::new(),
    }
}

/// Changes in another order or with another word are other changes.
fn fingerprint(lines: &[String]) -> String {
    format!("{:08x}-{}", crc32(lines.join("\n").as_bytes()), lines.len())
}

fn result(kind: &str, summary: Vec<String>, problems: Vec<String>) -> Lines {
    Lines {
        kind: kind.to_string(),
        broken: problems.len(),
        summary,
        problems,
        notes: Vec::new(),
        extra: Vec::new(),
    }
}

/// The preview: nothing is written.
pub fn plan_json(root: &Path) -> Option<String> {
    plan_of(root, None)
}

/// The same, of the repairs with those keys.
pub fn plan_of(root: &Path, only: Option<&str>) -> Option<String> {
    let planned = planned(root, only);
    let lines = change_lines(root, &planned);
    let summary =
        match &planned {
            Planned::Unsupported(why) => vec![why.to_string()],
            _ if lines.is_empty() => vec![tr("Nothing kebitx can repair safely here.").to_string()],
            _ => vec![
            tr("Every file is backed up first, and the result stays only if it is strictly better.")
                .to_string(),
        ],
        };
    let mut report = result(tr("Repair preview"), summary, Vec::new());
    let mut print = fingerprint(&lines);
    if let Some(keys) = only {
        print = format!("{print}\n{keys}");
    }
    report
        .extra
        .push(("fingerprint".to_string(), Json::Str(print)));
    if let Planned::Bedrock { causes, .. } = planned {
        let causes = causes.into_iter().map(Json::Str).collect();
        report
            .extra
            .push(("problem_causes".to_string(), Json::Arr(causes)));
    }
    report.broken = lines.len();
    report.problems = lines;
    Some(report.json(root))
}

/// Carries out the repair the preview with `expected` showed.
pub fn apply_json(root: &Path, expected: &str) -> Option<String> {
    let (print, only) = match expected.split_once('\n') {
        Some((print, keys)) => (print, Some(keys)),
        None => (expected, None),
    };
    let planned = planned(root, only);
    let lines = change_lines(root, &planned);
    if lines.is_empty() || fingerprint(&lines) != print {
        return Some(
            result(
                tr("Nothing was changed"),
                vec![
                    tr("The folder changed since the preview. Preview the repair again.")
                        .to_string(),
                ],
                Vec::new(),
            )
            .json(root),
        );
    }
    let outcome = match &planned {
        Planned::Bedrock { plan, catalog, .. } => {
            kebitx_repair::apply(root, plan, catalog).map(|a| {
                let count = |s: &kebitx_repair::Score| {
                    s.broken + s.case_mismatches + s.compat_errors + s.looks_wrong + s.heavy
                };
                (
                    count(&a.before),
                    count(&a.after),
                    a.kept,
                    a.backup,
                    Vec::new(),
                )
            })
        }
        Planned::Mods { removals, jar } => mods::apply(root, removals, jar.as_ref())
            .map(|a| (a.before, a.after, a.kept, a.backup, a.new_problems)),
        Planned::Unsupported(why) => Err(why.to_string()),
    };
    let (before, after, kept, backup, new_problems) = match outcome {
        Ok(done) => done,
        Err(e) => return Some(result(tr("The repair failed"), vec![e], Vec::new()).json(root)),
    };
    let counts = tf("Problems: {0} before, {1} after.", &[&before, &after]);
    let mut report = if kept {
        result(
            tr("Repair kept"),
            vec![counts, tf("Backup: {0}", &[&backup.display()])],
            Vec::new(),
        )
    } else {
        result(
            tr("Repair rolled back"),
            vec![
                counts,
                tr("It was not strictly better, so every file is as it was.").to_string(),
            ],
            new_problems,
        )
    };
    report.extra.push(("kept".to_string(), Json::Bool(kept)));
    if kept {
        report.extra.push((
            "backup".to_string(),
            Json::Str(backup.to_string_lossy().to_string()),
        ));
    }
    Some(report.json(root))
}

/// Puts back what a kept repair changed.
pub fn undo_json(backup: &Path) -> Option<String> {
    Some(match kebitx_repair::restore(backup) {
        Ok(n) => result(
            tr("Repair undone"),
            vec![tf("Restored {0} file(s).", &[&n])],
            Vec::new(),
        )
        .json(backup),
        Err(e) => result(tr("Undo failed"), vec![e], Vec::new()).json(backup),
    })
}

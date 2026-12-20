/* kebitx — analysis of Minecraft packs, worlds and mods, as a C ABI.
 *
 * Link against kebitx_ffi (kebitx_ffi.dll / libkebitx_ffi.so / .dylib), or
 * load it at run time. Strings are UTF-8 and NUL-terminated.
 */
#ifndef KEBITX_H
#define KEBITX_H

#ifdef __cplusplus
extern "C" {
#endif

/* The engine version. Static: never free it. */
const char *kebitx_version(void);

/* Analyse a pack or a world folder. Returns a JSON report:
 *
 *   { "path", "engine", "game_version" (null without the game installed),
 *     "mode": "pack" | "world", "packs", "entities", "broken",
 *     "case_mismatches", "compat_errors", "unused_assets",
 *     "issues": [ { "pack", "kind", "owner", "reference", "confidence", "fix" } ] }
 *
 * Returns NULL if path is NULL, not UTF-8, not a folder, or the analysis
 * failed. Free the result with kebitx_string_free. */
char *kebitx_analyze(const char *path);

/* Analyse whatever path is, the way `kebitx analyze` decides: a Java mods folder,
 * a Java pack or mod (folder, .jar or .zip), or a Bedrock pack or world. Returns
 * a JSON report with the lines people read:
 *
 *   { "path", "engine", "kind", "broken",
 *     "summary": [ line ], "problems": [ line ], "notes": [ line ],
 *     "dead": [ line ] }
 *
 * Bedrock reports also group them: "problem_causes" and "dead_causes" have one
 * line per thing to fix, as "count\twhat\tfix\tplaces\tview\trepairs", the places one per line;
 * what there is to see of it, and the keys of its repairs, may be empty. "repairable" says
 * whether there is any repair.
 *
 * "broken" counts what is proven broken; "notes" is information only; "dead",
 * only for Bedrock, names what does not exist where that part just does nothing. With
 * "nothing": true, nothing could be checked (not a pack, a world or a mods folder;
 * a world with no packs; a behavior pack that names nothing): "summary" says why,
 * and it is no verdict on anything. A file of the game (.mcpack, .mcaddon, .mcworld,
 * .mctemplate) is read from a copy of what it holds: "path" is then that folder, the one to
 * repair or to package. Returns
 * NULL as kebitx_analyze does. Free the result with kebitx_string_free. It can
 * take seconds: call it away from a user interface's thread. */
char *kebitx_report(const char *path);

/* Told what comes next, how many steps are done and of how many. A value other
 * than 0 cancels. Called on the thread that called kebitx_report_with_progress. */
typedef int (*kebitx_progress)(const char *stage, unsigned done, unsigned total, void *user);

/* As kebitx_report, telling progress (which may be NULL) what it is doing. A
 * cancelled analysis returns a report with "cancelled": true. It stops between
 * steps: a mod in a mods folder, or a stage elsewhere. */
char *kebitx_report_with_progress(const char *path, kebitx_progress progress, void *user);

/* The preview of a repair: the safe fixes only (wrong case and what is seen wrong in a
 * Bedrock pack or world, duplicate jars in a Java mods folder). Writes nothing. A report
 * whose "problems" are the changes, with the "fingerprint" to apply them; for Bedrock,
 * "problem_causes" has each as a cause of kebitx_report: its view is of what is wrong. */
char *kebitx_repair_plan(const char *path);

/* The same, of some repairs only: the last part of a cause of kebitx_report, their keys, one
 * per line. Its fingerprint applies those and no other. */
char *kebitx_repair_plan_of(const char *path, const char *keys);

/* Applies the repair if it still is what the preview with this fingerprint
 * showed. Every file is backed up first, and the result stays only if it is
 * strictly better. A report with "kept" and, when kept, "backup". Without "kept",
 * nothing was changed. Do not interrupt it: it cannot be cancelled. */
char *kebitx_repair_apply(const char *path, const char *fingerprint);

/* Puts back what a kept repair changed, from the "backup" it reported. */
char *kebitx_repair_undo(const char *backup);

/* What can be given a verdict on this computer, so nobody has to know where the
 * game keeps it: a report with one note per place, as
 * "what\tname\tpath\tmore\tview": how long ago a world was played, and its
 * picture, for kebitx_view_open; what it has not is empty, or not there. A what
 * of "Shortcut" is a game folder to browse from, not to analyse. */
char *kebitx_places(void);

/* What a Bedrock world has saved: a report with "world_view": true, whose notes are
 * "what\tname\thow many" (Block, Entity or Block entity), most first. Reads, and
 * never writes. "details" has more, one per line. A report's "inspect" says a world
 * can be read so. */
char *kebitx_world(const char *path, kebitx_progress progress, void *user);

/* Puts a pack or a world in one file for the game: a report, with "package_file"
 * when it worked. A report's "package" ("mcpack" or "mcworld") says the extension. */
char *kebitx_package(const char *path, const char *out);

/* What converting a world to the other edition, or a Java pack or mod to Bedrock, would do: a
 * report with the question in "kind" and, for a Java world, the Bedrock worlds it can start from
 * as notes, "World\tname\tpath", the best first. "nothing" when it cannot be done: "summary"
 * says why. Writes nothing. A report's "convert" says that something can be converted. */
char *kebitx_convert_plan(const char *path);

/* Converts it, to a new folder among the other game's own; what it comes from is only read. base is
 * one of the worlds of the plan for a Java world, and NULL otherwise. A report as kebitx_world's,
 * of what did not go over whole, with the new folder as "package_file". Cancelled, nothing new
 * is left. */
char *kebitx_convert(const char *path, const char *base, kebitx_progress progress, void *user);

/* Compares a pack or a world with an earlier version of itself: a report with "world_view" and
 * "compared", whose notes are "what\tname\t", and "kept" when nothing that worked fails now. Only
 * reads. A report's "compare" says that it can be done. */
char *kebitx_compare(const char *path, const char *before, kebitx_progress progress, void *user);

/* Builds an add-on project (a folder with kebitx.json) into one of the "targets" of its report:
 * a report, with "package_file" when it worked. It runs the project's own programs, which its
 * report lists in "details": ask before. NULL for a target there is not. */
char *kebitx_build(const char *path, const char *target);

/* Every model and texture of a pack or a world: a report with "world_view" and "gallery", whose
 * notes are "what\tname\tsize\twhere\tview" (Model or Texture). A report's "gallery" says there are any. */
char *kebitx_gallery(const char *path, kebitx_progress progress, void *user);

/* Opens a view: the last part of a row of kebitx_gallery, or of a cause of kebitx_report when it has one,
 * which points out what is wrong. *what is 1 for a model, 2 for an image and 3 for both, and 4 more if its
 * textures move by themselves. NULL if it cannot be shown. kebitx_view_draw draws it in w by h pixels of 0xRRGGBB, over ground: the model turned by
 * turn and tilt degrees (turn 180 is its front), or with flat its image, moved by as many pixels. */
typedef struct kebitx_view kebitx_view;
kebitx_view *kebitx_view_open(const char *view, int *what);
void kebitx_view_draw(const kebitx_view *v, int flat, double turn, double tilt, double zoom,
                      unsigned ground, unsigned *pixels, int w, int h);
/* The view of a finding as it would be seen once repaired: path is what was analysed, keys and view
 * the last two parts of its cause. As kebitx_view_open. Nothing of the pack is written. */
kebitx_view *kebitx_repair_view(const char *path, const char *keys, const char *view, int *what);

/* Moves the model on its picture by so many pixels, as it is drawn in w by h with the same turn, tilt and zoom: from
 * then on it is drawn there, and turned around what is in the middle. With w or h 0, its own middle is there again. */
void kebitx_view_slide(kebitx_view *v, double turn, double tilt, double zoom, double right, double down, int w, int h);

/* What can move it, a line each: "name\tseconds\trepeats\twalks\tneeds". 0 seconds: it has no end. repeats, and
 * walks (it is of one who walks), are 0 or 1 (and see below); needs is what only the game knows and counts as 0 here, with
 * commas between. Empty when nothing does. kebitx_view_put puts it as number animation of them does, so
 * many seconds after it began; with -1, at rest. Its textures, if they move, go on with the time too. */
char *kebitx_view_animations(const kebitx_view *v);
void kebitx_view_put(kebitx_view *v, int animation, double seconds);

/* The first animation may be all an entity plays at once, as in the game: its repeats is then 2. What it does
 * depends on what can be said of it, a line each: "query.is_sneaking\t0", with what is said now. kebitx_view_say
 * says one: 1 is yes, 0 no. query.is_moving is whether it walks. */
char *kebitx_view_asks(const kebitx_view *v);
void kebitx_view_say(kebitx_view *v, const char *name, double value);
void kebitx_view_close(kebitx_view *v);

/* The language of what is said from now on, for the whole process, by its code:
 * "es", "pt-BR", ... Returns 1, or 0 with nothing changed if there is no such
 * language. English until it is chosen. */
int kebitx_set_language(const char *code);

/* Every language, one per line: its code, a tab and its name for itself. Static:
 * never free it. */
const char *kebitx_languages(void);

/* A text of the list (crates/kebitx-core/lang/en.txt) in the language in use, with
 * {0}, {1} where values go; text itself when the list does not have it. Never free
 * the answer. */
const char *kebitx_tr(const char *text);

/* Free a string returned by any function here. NULL is ignored. */
void kebitx_string_free(char *s);

#ifdef __cplusplus
}
#endif

#endif /* KEBITX_H */

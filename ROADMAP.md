# Kebitx roadmap

Nine phases, plus tracks that run alongside them: platforms, building add-ons and security. Each one
keeps the same rule as today: **nothing is declared broken without enough evidence**, and every
new capability arrives with fixtures that reproduce a real case.

Items marked `[x]` are done and covered by tests. Concrete numbers come from a real reference
world (29 packs, 13 resource packs) that the engine is validated against.

---

## Phase 1 — Complete the current core

Finish the indexes and passes the engine already promises, so the core can be trusted before
anything is built on top of it.

- [x] Vanilla catalog (`External`), including the `.brarchive` bundles used since 1.26.51
- [x] Texture atlases in every shape (`variations`, tints, per-face)
- [x] Empty texture sets reported as their own defect
- [x] Case mismatches (work on Windows, fail on Android/iOS)
- [x] World mode: resolve every pack against the union of all of them
- [x] Trailing commas accepted; unreadable files reported instead of skipped
- [x] Animation index, and the references from client entities to it
  — the reference world has 125 references to animations that do not exist on the client
  (10 of them name a controller only a behavior pack defines, which the client never sees)
- [x] Animation-controller index (map values and the legacy `animation_controllers` array)
- [x] Render-controller index: references by name, in string and object form
- [x] Render-controller internals: every `Texture.` / `Geometry.` / `Material.` slot checked per
  (entity, controller) pair. Molang-indexed arrays are `BoundedOpaque` unless every candidate is
  missing; expressions and per-bone materials are opaque; when packs define one controller
  differently, only what is missing under all definitions is reported. The reference world:
  2439 slots, 0 missing — a first draft reported 288, all false positives from per-bone
  materials on bones only a dead variant shows
- [x] Vanilla render-controller bodies in the catalog, so entities that use the game's
  controllers get their slots checked too (381 more slots on the reference world, 0 missing)
- [x] The catalog reads the game's resource packs only: the client never sees behavior packs
- [x] Orphan pass (`unused_asset`) for textures and sounds — when in doubt, do not report. A file
  is used if any text file of any pack names it (raw scan of quoted strings, so a reference is
  over-counted, never lost), if a path built at runtime could produce it (UI bindings, script
  templates), if a texture set names it, if it replaces a game file, or if the engine reads its
  path by convention (custom sky cubemap). Preload lists and `contents.json` are not uses. The
  reference world: 5099 files, 348 unused (4.1 MB) — among them 88 bullet sounds no sound
  definition plays, and leftovers in the world's own packs (`piano3..7`, `moon.png`)
- [x] Shared-bytes pass (`duplicate_resource`): informational only, never auto-merge; identity
  proved byte for byte. The reference world: 166 groups, 0.92 MB in extra copies
- [x] Orphans for definitions (`unused_definition`): geometry, animations, animation controllers
  and render controllers that no file outside their own definition folder names (functions
  included: `/playanimation` plays animations no entity names), that no model inherits from,
  and that the game does not use. Tokens must start at a boundary, or `animation.x` inside
  `controller.animation.x` would hide the orphan. The reference world: 3209 definitions, 1245
  unused — 1038 of them shipped unused by one addon, confirmed by an independent text search
- [x] Compatibility checks across packs, behavior packs included, in both world layouts (packs
  as subfolders, or under `behavior_packs/` + `resource_packs/`):
  - errors: duplicate UUIDs in manifests; `min_engine_version` above the installed game;
    dependencies on packs not in the world; `world_*_packs.json` activating missing packs
  - warnings, only when the versions really differ (compared structurally: formatting, comments
    and key order do not count): files the game does not merge (`loot_tables/`, `trading/`,
    `ui/`, `materials/`, `biomes_client.json`, `sounds.json`) in several packs; one identifier
    defined differently (entities, items, blocks, client entities, geometry, animations,
    controllers); packs present but not activated
  - the reference world: 0 errors, 20 warnings — among them items whose file reuses another
    item's identifier (`refresco_lata_fantastic.json` declares `cerveza_lata_linex`), so one
    of the two never exists in game
- [x] Script-module dependencies, as far as the files prove: invalid versions, one module
  required twice with different versions, and beta modules against the world's Beta APIs
  experiment (read from `level.dat` with a hardened NBT reader; without `level.dat` it is a
  warning). Plus an inventory of which pack uses which module version
- Not provable, so not checked: whether the INSTALLED game supports a given stable module
  version. The game ships no list of them and its executable is not readable; a hand-kept
  table per game version would go stale with every update. The inventory shows the versions
  instead, for the reader to compare
- [ ] Later — evidence for the stable-version question, in this order:
  1. read the game's own `ContentLog__*.txt` (written when *Content Log File* is on in the
     creator settings): the installed game reporting its own script errors, no table needed
  2. a module ↔ game version table GENERATED from the npm metadata Mojang publishes (beta
     versions carry their target game version), stored as a dated data file with its source.
     Verdict only when the installed game is inside the table's range; a newer game gets "table
     out of date", never a false error. A user-supplied file can override it

**Exit criterion:** on the reference world, every finding is a real defect and the defects
fixed by hand earlier are all found again. Zero false positives.

## Phase 2 — Graphics diagnostics

Explain *why* a model or texture looks wrong.

- [x] UVs outside the declared canvas, box and per-face. Box UV is checked face by face, and
  faces with zero area (the sides of a flat plane) are skipped: they never render. Box overflow
  must exceed one texel (fractional sizes round loosely). The reference world: 1385 models,
  46942 cubes, 113 models with UVs outside — measuring the whole box layout instead of its
  real faces had given 167
- [x] Texture proportions versus the declared `texture_width` / `texture_height` (stretched
  textures). Pairs come only from render controllers that name both directly; controllers with
  `uv_anim` are not paired (a 75-frame flipbook strip is 75 times taller on purpose — three
  portals were false positives before this rule). The reference world: 402 pairs, 1 stretched
  (a 1500×1200 blood decal on a 64×64 canvas). Image sizes are read from PNG/TGA headers only
- [ ] Attachables (same render path as entities) in the texture/model pairing
- [x] Degenerate models: bones whose `parent` no bone has (inherited bones of old-format models
  count), repeated bone names, cubes turned inside out (negative size, or an inflate that shrinks
  a side past zero), cubes of size 0. The reference world: 3 detached bones, 1 model with `head`
  and `body` twice, 20 models with inverted cubes (some are deliberate — a sight's reticle — so
  medium confidence), 17 with empty cubes (information)
- [x] Extreme animation scales: a bone scaled to 0 (it vanishes while the animation plays) or to
  20× or more — constant values and keyframes; Molang is not evaluated. Information: often
  intended. The reference world: 153
- Rotations are deliberately NOT reported: every angle is valid and large values are intended
  spins; nothing about a rotation value is provably wrong
- [x] Animations that move nothing: none of their bones exists in any of the entity's models
  (the union of all its models, old-format parents included, and of every definition of a model
  defined in several packs). Animations that miss only SOME bones are counted, not reported —
  shared animations like `look_at_target` move arms a buffalo does not have, by design. Entities
  with a model outside the packs are skipped. The reference world: 1236 entity animations, 49
  that move nothing — a penguin whose head bone is `cabeza` so it never looks at anything, 16
  backpacks whose model has `bone` where the animation moves `backpack`, corpses without the
  blood bones. A first draft reported 60 bullets as well: their model is defined three times
  and only the first definition had been read
- [x] Materials referenced by entities that no pack or the game defines. The game's come from
  its `materials/*.material` files (JSON; `name:parent` keys) and from what its own entities
  use; a pack's from its `materials/*.material`. Case is ignored. Without the game catalog
  nothing is claimed — almost every material is the game's. The reference world: 896 material
  references, 2 missing (`custom_animated` on two XaierCities NPCs; the original addon does
  not define it either)
- [x] Shader packs that only work with a modified client (`*.material.bin`, subpacks included):
  said so, and pointed to Vibrant Visuals; Vibrant Visuals content (`atmospherics/`,
  `lighting/`, `pbr`, ...) noted as needing a capable device. Checked on a real shader pack
  (Newb: 22 compiled files)
- [x] Every finding carries file, location, cause, **confidence** and a possible fix (`explain`):
  confidence is about the consequence — high when the files alone decide what the game does,
  medium when it depends on how the world is played, low when it may well be intended

## Phase 3 — Repair

Go from diagnosis to a repair that can be checked.

`kebitx-repair`, and `kebitx repair <path> [--fix case,unused] [--apply]`.

- [x] Preview of every change before writing anything: without `--apply` nothing is written
- [x] Backup of every file touched, with an index, next to the world (never inside it, so it is
  never packaged); `kebitx repair --undo <backup>` restores it
- [x] Changes made **in place**: one exact quoted literal replaced in the text, never a
  re-serialized file — comments, order, tints, weights, variations and unknown keys stay byte
  for byte. A file changed since the plan is refused
- [x] A second analysis after the repair; if the result is not strictly better (nothing worse,
  something better), every change is rolled back
- [x] Deletions only for things proven unused, and only with `--fix unused` (which refuses to
  run without the game catalog)
- First repairs: references whose case differs from the file (`--fix case`, the default) and
  unused textures and sounds (`--fix unused`)
- Validated on the reference world:
  - on the pre-fix copy, `--fix case` found exactly the 6 `desert_N` / `Desert_N.png` defects
    once hunted by hand; after the repair `diff -r` shows 6 changed lines in one file and
    nothing else; `--undo` gives back an identical world
  - on the final world, deleting the 349 "unused" files made ONE reference break, so the repair
    rolled itself back and left the world identical. The cause was a real bug in the orphan
    pass: the atlas names `"textures/items/food/raw_burger "` and the file is
    `raw_burger .png` — the space was trimmed on one side only. Fixed and covered by a test;
    348 files (4.1 MB) now delete with nothing broken, and `--undo` restores them all
- [ ] More repairs, one at a time and each with its fixture: empty atlas entries, a
  render-controller slot the entity names in another case, duplicate identifiers created by
  copy-paste (needs a new identifier and every reference to it updated)

Why the strictness: on the reference world, 86 blocks turned into pink checkerboards not because
of an addon but because of an automatic "fix" that rebuilt texture entries from what it had read
— and it could not read `variations`. Repair is the most dangerous thing this tool will ever do.

## Phase 4 — Java → Bedrock migrator

A separate crate on top of `kebitx-core`. It does not compete with world converters (Chunker);
it migrates mods, resource packs, models and addons.

- [x] Compatibility report first: what converts, what adapts, what must be rebuilt (`kebitx migrate`)
- [x] Textures: by path, by a name-table rename the game confirms (file exists, its atlas shows
  it), or by a proven name (same kind, same subject, unclaimed, same proportions)
- [x] Animated textures → flipbooks, tick for tick (per-frame times, interpolation)
- [x] `sounds.json` → `sound_definitions.json`: events mapped only by identical file sets,
  checked against the installed Java game and the installed Bedrock game
- [x] Textures proven by pixels against both games: whole pictures at other paths, cuts to
  Bedrock's layout (zombie, husk), sprites pasted into Bedrock's sheets (particles)
- [x] Language files: keys proven by identical English (unique, or unique within a key family)
- [x] Textures redrawn by Bedrock on the same layout: proven by the shape of what is drawn
  (banner patterns, villager biomes, armour); material maps never matched
- [x] Models, blockstates and every other data file compared with the Java game's own:
  unchanged needs nothing, changed or new says what Bedrock needs instead
- [x] Changed models → Bedrock geometry with the rules of Mojang's own conversion (reproduced
  from the games by a test); custom blocks and attachables drafted for a person to finish
- [ ] Still in resource packs, with the evidence: fox, sheep, saddles (redrawn on other layouts,
  Java's layout is in its code), 401 GUI sprites (no picture, shape or cell in Bedrock)
- [x] OptiFine entity models: parts proven to be Bedrock bones by the pixels their boxes paint;
  positions and animations reported, not converted (no pair in the games to check them)
- [x] Data-pack recipes → behavior-pack recipes, held to both games' own (861 of 1275 Java
  vanilla recipes reproduce Bedrock's exactly); changed vanilla recipes replace Bedrock's by
  identifier; names renamed only where the games' recipes prove them
- [x] Loot tables held to both games' own (84 of 192 at the same path mean the same; readings
  of `survives_explosion` and smelting taken from Mojang's tables); tags spelled out in the recipes
  that use them
- [x] Mods (`.jar`): flat items and stateless blocks → Bedrock custom items and blocks, with
  components Bedrock's own definitions use, geometry and culling from Mojang's rules, loot,
  recipes and names linked; blocks with states and 3D items to the task list
- [x] Forge / Fabric code: a task list for reimplementation — never claimed as automatic
- [x] Functions: every line checked against the commands Bedrock has (no translation: no pair
  in the games to prove one); advancements and world generation reported by kind
- [x] Mods: block states → permutations drafted with the rules of Bedrock's own `shelf_mushroom`
  (facing → cardinal direction, `y` → rotation, 8 of 8); 3D items → attachables drafted
- [x] Every migrated project is analysed again by the core before it is called done
- [x] Worlds converted by Chunker: analysed as any world. Checked with a round trip of the
  reference world's 28 packs on real chunks (Bedrock → Java 26.3 → Bedrock 1.26.50, Chunker
  1.21.0): Chunker drops every pack and both pack lists. `compare` used to call that "123
  problems fixed, OK"; a problem now counts as fixed only while its pack is there (packs by
  manifest UUID), so the result is a regression: 28 packs gone, 123 lost, 0 fixed. With the
  packs put back, `analyze` is identical to the original's, line for line

Whole worlds were left to Chunker at first. Kebitx converts them itself now, both ways: see Phase 9.

Language split for this phase: Rust analyses the source and orchestrates the output; Zig and C/C++
join only where a binary format or an existing library makes them clearly better. If Rust can do
a conversion correctly, it stays in Rust.

## Phase 5 — Optimization and visual testing

With mobile devices as the reference target.

`optimize`: information, measured from the files, with what each costs on a phone.

- [x] Oversized pack icons (over 256 px a side or 200 KB) and textures of 2048×2048 or more
  (decoded size shown; the sum of every texture's decoded size too). The reference world: 10
  icons still at 480–866 px, and our own `weather.png` at 2048×2048 — 16 MB of video memory
  for rain
- [x] Images whose content is another format than their extension: 20 JPEGs named `.png` in
  AdhaCraft, and a PNG named `.tga` in AplokGuns. Image formats are now told by content
  everywhere (PNG, JPEG, TGA), which also let the stretched-texture check read those files
- [x] Byte-identical duplicates across packs (the shared-bytes pass of Phase 1)
- [x] Geometry metrics: cubes and bones per model, the heaviest first (500+ cubes reported):
  `geometry.imperialship`, 1879 cubes in one bone
- [x] Pixel by pixel: faces that fight for one plane, cubes with nothing painted, damaged images, flipbooks past
  their image. Measured on the game's own 159 models: no false alarm
- [x] Seeing it: each model in 3D and its texture, with what is wrong marked, in the app
- [x] Models as their animations move them, and Java's block and item models. Every one with a shape opens: 4084
  models of Java 26.3, and those of a real world of 902 with their 568 animations
- [x] Animation controllers: everything an entity plays at once, as in the game
- [x] Java's creatures, whose shape is only in code: 360 models of 26.3 built by running it, and mods'
- [x] What Java's creatures do by code and not by keyframes: legs, tails, a blaze's rods, by running it too
- Not done, on purpose: non-power-of-two textures (not a provable problem on today's mobile
  GPUs) and unused alpha channels (needs decoding every image; maybe later, measured first)
- [x] Regression checks between two versions of a project: `kebitx compare <before> <after>`
  lists problems that are NEW (the regression; exit 1), problems fixed, and what is no longer
  defined (textures, models, animations, controllers, entities other packs may still use).
  Problems are compared by content; paths inside them are made relative, so a copy in another
  folder compares equal. The reference world's own pipeline, original against final: 0 new
  problems, 639 fixed; the 1131 definitions gone are those of the packs it removed on purpose
- Compatibility per game version: what the files prove is done (`min_engine_version` against
  the installed game, script modules); checking several game versions needs several installs,
  which the engine cannot get by itself
- Screenshot comparison: needs the game driven automatically, which the unmodified client does
  not allow; left out rather than faked

## Phase 6 — Ecosystem

- [x] A C ABI (`kebitx-ffi`, header `crates/kebitx-ffi/include/kebitx.h`): `kebitx_version`,
  `kebitx_analyze` (a JSON report with counts and every issue explained), `kebitx_string_free`.
  The only crate with `unsafe`, confined to the C-string frontier, each block with its safety
  condition; a Rust panic never crosses into C (it answers NULL). Tested by calling it exactly
  as C does
- [x] Reference consumer of the C ABI written in Zig (`native/zig/kebitx-check`): loads the
  library at run time, so the C ABI is the whole contract; built `ReleaseSafe`. On the reference
  world it reports the same numbers as the Rust CLI
- [x] Zig as the cross-compilation linker (`native/zig/cross`): the CLI builds for Linux x86-64
  and ARM64 from Windows. Checked as valid ELF executables; not run here (no Linux on this
  machine)
- [x] Android: a fully static ARM64 build (`aarch64-unknown-linux-musl`, zig cc as linker with
  `-C link-self-contained=no` so Rust's and Zig's start files do not collide), 1.6 MB, the kind
  of binary Termux or `adb shell` run. Built and checked as a static ARM64 executable; not yet
  run on a phone
- [ ] Optional desktop interface: now part of Phase 8
- [ ] Integration with modeling tools (Blockbench)
- [ ] An extensible system of rules and adapters
- [x] The analysis as a standalone step other build tools can call at the end of their
  pipelines: `kebitx analyze` (0 clean, 1 broken, 2 usage) and `kebitx compare` (1 on a
  regression), or the C ABI for tools that want the report as JSON

---

## Phase 7 — Java Edition as a first-class target

Until now Java is where migrations come from. This phase makes it a platform kebitx analyses,
repairs and optimises for its own sake, with the same rule: verdicts proven against the
installed game (its `.jar`, its assets), never guessed. Levels, from least to most risk:

**Level 1 — static analysis (no code runs)**
- [x] `kebitx analyze` for Java resource packs and mods (`kebitx-java`). It reads folders,
  `.jar` and `.zip` in place, and checks against the pack, the mod and the game version whose
  format the pack declares (format ranges included). Broken:
  - models whose parent does not exist;
  - textures that do not exist;
  - blockstates and item definitions naming missing models;
  - unbound `#variables` in used models;
  - animations that do not divide into frames;
  - `.png` files that are not PNGs (the game's own `PngInfo.validateHeader`).

  Information: missing language keys, and proportions other than the game's.

  Only `minecraft` and a mod's own namespace are proven; other mods' references are counted
  as unchecked. The game's own assets give 0 findings (26.2: 20 873 references; 26.3:
  23 517). On real content:
  - Faithful 32x 26.3: 0 broken, and one real off-size frame (`noxious_gas_08`, 32×30);
  - Farmer's Delight: 1591 references, 0 broken.
- [x] A class-file (bytecode) reader in Rust (`kebitx_java::class`, std only, fuzzed by
  truncation and byte changes). It checks the game classes, fields and methods each mod names,
  and its `@Mixin` targets, against the installed version: "this mod calls a method that does
  not exist in 26.3".
  - **Names:** since 26.x the `.jar` is not obfuscated, so names match as they are. Mods built
    for obfuscated versions (intermediary names) are detected and not compared.
  - **Lookup:** as the JVM does. Missing only when the whole chain is known.
  - **Environment:** the mod's bundled jars, read in memory, and what Mixins merge into their
    targets.
  - **Not claimed:** Forge/NeoForge patches and unbundled dependencies.
  - **Proofs:**
    - the game against itself: 26.2, 340 963 references; 26.3, 350 837; all resolve;
    - Lithium and Sodium for 26.3: 0 missing;
    - Lithium for 26.2 run on 26.3: 6 failures, each confirmed in the `.jar`s (the
      `RedStoneWireBlock` → `RedstoneWireBlock` rename among them)
- [x] What Mixins need of their targets (`kebitx_java::mixin`):
  - `@Shadow` and `@Overwrite`, with prefix and aliases;
  - `@Accessor` and `@Invoker` with explicit names;
  - the method of every injector (Mixin's and MixinExtras'), never an inherited one;
  - every `@At(target)`.

  A required injection (`require`, else the config's `defaultRequire`) that matches nothing is
  broken; with `require = 0` it is information.
  - **Lithium for 26.2 on 26.3:** 17 failures; a sample was confirmed with `javap` in both
    versions (`swingTime`, `spawners`, `tickChunks`, `serverTick`).
  - **Lithium and Sodium for 26.3:** nothing broken. Sodium's one `require = 0` injection is
    information.
- [x] Mod sets (`kebitx_java::modset`): a `mods/` folder analysed as the loader sees it.
  - **The game:** the installed version every mod accepts.
  - **Each mod:** checked against the game and the others; their classes and Mixins count.
  - **Refusals:** duplicate ids, missing dependencies (bundled jars provide), wrong versions
    (Fabric predicates and Maven ranges, `minecraft` included), Fabric `breaks` and NeoForge
    `incompatible`.
  - **Information:** `@Overwrite` conflicts and mixed loaders.
  - **Real sets for 26.3:** Fabric API + Lithium + Mod Menu + Sodium are clean. A bad set gets
    exactly its three refusals.
  - **Fixture test:** one problem of each kind, and nothing else.
- [x] Repairs as for Bedrock (`kebitx_java::repair`): preview, backup next to the folder (the
  same format, so `kebitx repair --undo` restores it), re-analysis, kept only if strictly
  better.
  - **Fixes:** `duplicates` keeps the highest version the game accepts; `incompatible` takes
    out mods that reject the game's version.
  - **Real set:** 20 problems → 1 → 0, and `--undo` restores every jar byte for byte.
  - **Rollback:** a removal that leaves another mod without the version it needs is undone on
    its own (test).

**Level 2 — measuring a running game (with the JVM that is already there)**
- [ ] Read profiles the player records: Java Flight Recorder (`.jfr`) and spark reports — hot
  methods, allocation, GC pauses, tick time — attributed to the mod whose classes they are in
- [ ] JVM options: advice only, and only from a measurement (a flag that helps peak speed can
  hurt start-up or memory); never changed blindly

**Level 3 — native work where it is measurable**
- [ ] Offline work on a mod's assets (textures, models) in Rust or Zig, as for Bedrock
- [ ] Native acceleration inside the game (JNI): only for an isolated, measured hot spot, where
  the gain outweighs crossing the boundary

**Research, not a commitment — a runtime of its own with a JIT (`kebitx-jit`)**

Replacing the JVM means implementing what Minecraft and its mods expect of Java: class loading
and reflection, `invokedynamic`, Mixin rewriting bytecode as classes load, threads, a garbage
collector, the native libraries (LWJGL). HotSpot's and Graal's JITs are among the best that
exist, and Java Edition's time goes mostly to rendering, chunk meshing, entity ticks and
allocation — what Sodium, Lithium or FerriteCore improve from inside Java. Taken up only if:
- a small Java program runs under it correctly, then the game with a real loader and real mods;
- measured FPS, tick time and memory beat HotSpot on the same machine;
- every behaviour it changes can be checked. Until then it is not on the plan.

## Phase 8 — Applications: desktop, Android, tablet

Kebitx with a window, for people who do not use a terminal. The engine stays one: the apps show
what it proves and hold no rules of their own. Repairs stay as they are in the CLI: a preview
first, a backup, and an undo.

**No dependencies:** the apps are pure C and C++ on each system's own APIs, with no interface
toolkit and no third-party library. The engine stays one, behind the C ABI. What cannot be avoided
is a compiler, the system's own libraries, Objective-C to open a window on macOS, and Android's
own tools to package an APK.

- [x] What the computer, Minecraft and Kebitx are using, as it happens: processor, memory, disk, and on Windows the
  graphics card
- [ ] Graphics use on Linux and macOS
- [ ] The whole engine through the C ABI:
  - [x] `kebitx_report`: anything `kebitx analyze` reads (Bedrock, Java packs and mods, mods folders),
    as the same lines the CLI prints
  - [x] repair: preview, apply and undo (the safe fixes), where applying only does what the
    preview showed
  - [x] progress and cancellation of the analysis: between mods in a mods folder, between stages
    elsewhere
  - [x] convert a world either way: what it would do, and then doing it, with progress and cancellation
  - [x] convert a Java pack or mod, into the game's packs in development
  - [x] compare two versions, and build an add-on project
- [ ] Desktop:
  - [x] Windows, in C on Win32 (`apps/desktop`): open a folder or a file, or drop one, and read the
    report; the analysis runs on its own thread
  - [x] Preview a repair, apply it, undo it. A repair running cannot be cancelled, or closed
  - [x] The app in the release's Windows archive, with nothing to install
  - [x] Reading long reports: a filter, a verdict in colour, what does nothing apart from what is broken,
    the report to copy, the folder to open, recent items, light and dark themes
  - [x] Converting a world, straight into the other game's worlds, and a Java pack into Bedrock's
  - [x] What of a pack converts, by kind of file, in the seven languages
  - [ ] Every reason behind it in the seven languages: the common ones are, the rest are in English
  - [x] Only the buttons that do something now, with what comes next first
  - [x] Comparing with an earlier version, and building an add-on project
  - [x] Findings grouped by what to fix, and packing a pack or a world into one file
  - [x] The logo, its colours and the icon
  - [x] Seven languages for the window and the findings, from one catalogue in the engine
  - [ ] A native speaker's review of each translation
  - [ ] The reasons inside a repair's preview lines are still in English
  - [x] The Linux window: the same look, languages, filter and buttons as on Windows
  - [x] One window for every system, Windows too, with its new design
  - [ ] Screen readers on Linux, macOS and Android: on Windows they are told of every part
  - [x] Finding what to open: a first screen with what can be checked on this computer (from the
    engine, for every system's app), a path box, the system's file dialog, and shortcuts
  - [ ] Linux, on the same core:
    - [x] In C with the X11 protocol itself, no library but libc (`apps/desktop/src/x11.c`), with its own
      folder browser, as X11 has no system dialog
    - [x] Its own drawing and text, shared by the systems to come, and tested with no screen on any
    - [x] Drag and drop; text that follows the desktop's scale
    - [x] In the release archives, which are not published if it does not run from them
    - [ ] Seen on a real desktop: CI runs it on a real X server with no screen
  - [ ] macOS, on the same core:
    - [x] In C through the Objective-C runtime (`apps/desktop/src/mac.c`), one app for Apple Silicon and Intel
    - [x] A `.dmg` in each release, not published if it does not run from it
    - [ ] Seen on somebody's Mac: CI runs it on one with nobody at the screen
    - [ ] Accents from dead keys, which need AppKit's text input
  - [x] Windows as one `.exe`, with the engine inside; Linux as a `.deb`
  - [x] `.mcpack`, `.mcaddon`, `.mcworld` and `.mctemplate` opened on every system, from a copy
  - [x] Fonts of cubic curves (CFF), which is how Android and many Linux have Chinese
- [x] Behavior packs checked, alone or as a world uses them, with the game's own files as the test
  against false findings
- [x] A world in the game's folders reads the packs its lists activate from those folders; a repair
  stays in the world's own folder
- [x] Behavior pack to resource pack: an item's icon, a block's geometry and materials, who draws each entity
- [x] `kebitx analyze` on a folder that holds no pack: it says so, and fails
- [x] The engine as an Android library: `.so` files built with the NDK
- [ ] Android storage, checked on a real device before any screen is designed: what an app can
  read of the game's folders, and what must go through the system's file picker
- [x] APK in C through `NativeActivity`, with layouts for phone and tablet, signed, in each release
- [x] CI installs it on Android 7, 11 and 14, opens a pack with it, goes back and writes in it
- [ ] Text from keyboards that compose (Chinese, accents): they need Android's own text input
- [ ] Handing a package straight to Minecraft from the app
- [ ] Tablet and phone performance measured on real devices, large packs included

## Phase 9 — Kebitx as the whole toolbox

The goal, with no hurry: nobody needs another tool for what can be done with add-ons and worlds, and
kebitx owns all of it. Same rules as ever: own code, no third-party libraries, and nothing claimed
that was not proven on real files.

**Worlds, with no converter from anyone else.** Kebitx has no code of [Chunker](https://github.com/HiveGamesOSS/Chunker) and never calls it,
which converts terrain both ways but leaves most entities behind.

- [x] Read a Bedrock world: its LevelDB and Mojang's compression, with the DEFLATE already here
- [x] World inspector: dimensions, chunks, what blocks and entities it holds, what its size goes on
- [ ] Compare it with a world's packs: entities and blocks saved that no pack here defines
- [x] Read a Java world: Anvil regions, on the NBT already here, in the layouts of 26.1 and before
- [x] Read a world the game itself saved in Java
- [x] A block table for both editions, from each game's own data, with its evidence and not typed by hand
- [x] Block states, what the game itself proves: its own structures, in both forms, from Bedrock to Java
- [x] More states: line up a structure the game placed in a real world with its file, block by block
- [x] The same with turned placements, their states turned, and checked against the others
- [x] Keep what is learned beyond one run: a table that does not need a world at hand
- [ ] Contrast that table with other worlds: it comes from one
- [ ] The rest of the states: what no structure holds, and those Java has no equivalent for
- [x] The blocks Bedrock splits by a property of Java's, which their names say: double slabs, lit and powered ones
- [x] Every core: 69 s to 11 s for a world of 1 227 million blocks, the same world written
- [x] Java to Bedrock on every core: 62 s to 18 s for a world of 983 million blocks, the same world written
- [x] Both ways again (2.12.0): to Java 21 s to 5.8 s and 1 273 MB to 420 MB; to Bedrock 23 s to 15.6 s and 1 757 MB to 680 MB, and
  the world it writes is compressed as the game's own, 859 MB to 156 MB
- [x] And again (2.13.0), the same bytes written: to Java 5.1 s to 4.1 s, to Bedrock 13.6 s to 5.9 s; reading a world, twice as fast
- [x] States a world itself can prove: a vine needs a block behind it, so which bit is which side can be read
  from thousands of them
- [ ] The other blocks one game splits: `wool` against `white_wool`
- [ ] Which identifier Bedrock writes today: its files keep older keys, so a world must prove it
- [x] Convert terrain from Bedrock to Java, with a report of what did not convert, read back block by block
- [x] Write what a world the game saved has: chunks, palettes, `level.dat`, `world_gen_settings.dat`
- [x] Open a converted world in Java: it loads and can be played
- [x] What blocks hold: items, loot tables and the text of signs
- [x] Double chests: Bedrock pairs them in their block entity, Java in the block's state
- [x] Entities: villagers and the rest, with what is proven of each
- [x] Settings for a conversion, typed errors, one reading of the world
- [x] What a falling block carries
- [ ] A villager's level and trades, a cat's colour: numbers with no proof yet
- [x] Directions the game's structures did not show: trapdoors, doors, walls' sides
- [x] Convert terrain from Java to Bedrock, on a template Bedrock made, read back part by part
- [x] Java's default states, from the report of Java's own data generator
- [x] Open a converted world in Bedrock: it loads, with its terrain as in Java
- [x] Java to Bedrock: the nether and the end, each on the template's own dimension
- [x] Java to Bedrock: water inside the blocks Bedrock keeps wet, from Bedrock worlds
- [x] Java to Bedrock: what blocks hold and entities, as Bedrock worlds save them
- [x] Open in Bedrock a world converted with its chests and entities
- [ ] Java to Bedrock: vaults, trial spawners, armour, enchantments, the colour of a sheep
- [x] Java to Bedrock: wall torches, beds and their colour
- [ ] The colour of banners, which way decorated pots and bee nests look, beetroots: no proof yet
- [ ] Biomes of Bedrock worlds before 1.18, which were saved by column
- [x] Water inside other blocks, as `waterlogged`: written, and not fully proven yet
- [x] Java's block properties from Java worlds' palettes, kept in the learned table
- [ ] More of them: dripstone and coral were in no world read so far
- [x] Biomes: Bedrock saves numbers, and no file of the game says which is which; the same seed in both games does
- [ ] Entities, signs, chests and inventories: where Chunker stops
- [x] Prove it: the same world converted and read back, block by block (both ways)

**More for packs and add-ons.**

- [x] Repair what is seen wrong, with before and after in 3D
- [ ] The same for an add-on's other pack, from the one that is open

- [ ] Pack explorer: browse what a pack has, with textures and icons on screen, by the own decoder
- [ ] Apply the optimizer: shrink oversized icons and textures, with a preview, a backup and an undo
- [ ] Remove what is unused, as a repair: `kebitx repair` knows it, the app does not offer it yet
- [x] Compare two versions of a pack from the app
- [x] Migrate Java to Bedrock from the app, with its report and its reasons
- [ ] Make a new pack from a template, with a valid manifest and new UUIDs
- [ ] Install a pack or a world straight into the game's folders, with an undo
- [ ] A report to hand over: HTML or JSON, from the app

## Platforms

- [x] Windows, Linux, macOS, Android: what is Windows-only (registry, package manager) is
  behind `cfg(windows)`; clippy clean, warnings as errors, for every target; Linux binaries link
  with `zig cc`; CI runs the tests on Windows, Linux and macOS
- [x] Bedrock's own files from any layout: the installed client (GDK or UWP, newest version,
  the GDK's read from `MicrosoftGame.Config`), a Bedrock Dedicated Server, Mojang's samples, or
  `KEBITX_BEDROCK_DIR` — a server's layout gives a catalog identical to the installed one
- [x] Caches in each system's own folder; `com.mojang` on Android or by `KEBITX_COM_MOJANG`
- [x] Run the tests on Linux and macOS: CI runs every test on Windows, Linux and macOS, green
  since 2.0.0 (the one test that assumed an installed game now reads the game version the
  report gives)
- [ ] Run the binaries on a phone (the Android build is published, not yet run on a device)

## Build — compiling add-ons (`kebitx build`)

Kebitx builds add-ons too: a project declares its packs and a list of
filters; the build copies the packs to a scratch folder, runs the filters in order, checks the
result with the analysis engine, and exports it. The source is never modified.

- [x] Project file `kebitx.json`: packs, filters, export target; a project name that could
  escape its folder (`..`, separators) is refused
- [x] Filters: external programs run on the scratch copy (any language), in order, with
  `KEBITX_WORK` / `KEBITX_BP` / `KEBITX_RP` / `KEBITX_PROJECT` / `KEBITX_NAME`; a failing filter
  stops the build. `kebitx-filter-example` documents the contract and is what the tests run
- [x] Built-in check: the analysis runs on the built packs (references, case, compatibility);
  errors stop the export, `--no-check` skips it
- [x] Export targets: a local `build/` folder; the game's `development_*_packs` (the new
  `%APPDATA%\Minecraft Bedrock\Users\Shared\games\com.mojang` first, then the old UWP location,
  or `export.com_mojang`); a `.mcaddon` archive (stored ZIP, fixed dates: reproducible; opened
  by Windows' own extractor in the check)
- [x] Safety: an export only replaces a folder the build itself created (marker file); anything
  else at the target is refused, never deleted. Symbolic links are not followed
- [x] `.mcpack` per pack (files at the archive's root), and a `.mcworld` target: the world
  template in `export.world`, the packs inside, and `world_*_packs.json` activating them (other
  packs in the lists kept, an older entry of ours replaced, a stale copy in the template dropped)
- [x] Watch mode (`--watch`): polling, std only; rebuilds once the sources have changed and then
  settled, so a burst of saves is one build; build outputs never trigger a rebuild
- [ ] The world pipeline of the reference project (`za`) expressed as filters

## Performance

Measure first, with `cargo bench` (`crates/kebitx-core/benches/engine.rs`) and `--timings`; keep a
change only if the report stays byte-for-byte the same.

- [x] Benchmarks: JSON parsing, the game catalog, and every world stage
  (`KEBITX_BENCH_WORLD` points them at a real world)
- [x] `--timings` per stage; `KEBITX_THREADS` to compare with sequential
- [x] Folder walking without a system call per entry (the largest single cost)
- [x] `par_map`: every file-heavy stage on every core, results in input order
- [x] Game install found through the registry instead of starting PowerShell
- [x] JSON: sorted-vector objects, string runs copied whole, exact fast path for numbers
- [x] Game bundles: only the index is read on open; contents on demand
- [x] Stages run concurrently in the CLI
- [x] Read every file once per run (`snapshot`, enabled only by `kebitx analyze`)
- [x] The game catalog cached on disk, keyed by install folder, game version and the packs'
  modification time; the installed game's real catalog round-trips through it exactly (a test);
  damaged or foreign files are rejected whole. 233 ms → 12 ms
- Result on the reference world: 7.6 s → 0.47 s for a full `kebitx analyze`, report unchanged
- [x] Java Edition, measured on the 26.3 `.jar` (`crates/kebitx-java/tests/profile.rs`):
  - **The `.jar` file:** opened once per archive, no longer once per entry (9.1 s cold for
    11 383 entries).
  - **DEFLATE:** a 10-bit Huffman lookup table and block copies.
  - **CRC-32:** slicing by 8, 4× faster.
  - **A mods folder:** classes read once and in parallel, the game's index built at the same
    time.

  - **The game's index:** the `.jar` read into memory once, and each class's tables built on
    every core (350 → 182 ms).

  Result: a mods folder 2.23 s → 0.64 s, one mod 1.07 s → 0.37 s, reports unchanged.
- [x] Native code, decided by measurement, on the same 11 383 streams with CRC checks:
  - **The decoders:** Zig's `std.compress.flate` 82 MB/s; kebitx 85 → 187 MB/s; zlib (C)
    260 MB/s; libdeflate (C) 597 MB/s.
  - **Why no C:** libdeflate would save about 36 ms of the 350 ms index, because decoding
    already runs on every core. That is not worth a C toolchain on 7 targets. The serial
    phases, fixed in Rust, saved 170 ms.
- [x] Native kernels where pictures are decoded (later reduced to the Zig one: see below;
  `--features native`, `crates/kebitx-native`,
  `native/zig/kebitx-native`):
  - **The kernels:** libdeflate (C, vendored unmodified) for DEFLATE and zlib, and a Zig `@Vector`
    kernel for PNG unfiltering, one static library built by Zig for Cargo's target.
  - **Measured on the same input:** libdeflate 597 MB/s against kebitx's 187 MB/s; Zig 1 228 MB/s
    on baseline x86-64 against 651 MB/s for kebitx's specialised Rust. The Rust itself went from
    one generic loop to a loop per filter.
  - **The proof:** differential tests (150 streams from another compressor, 1 559 damaged
    inputs, every filter case) show identical bytes on both paths. All 175 tests pass in both
    builds, and CI runs both on Windows, Linux and macOS.
  - **Result:** decoding the 8 218 Bedrock textures, 1.22 s → 0.87 s on one core.
- [x] `kebitx migrate`, stage by stage (`crates/kebitx-migrate/tests/profile.rs`), on Faithful
  32x: 6.9 s → 3.5 s, with the full report identical.
  - **Extraction:** names and sizes are checked first, then the files are written on every
    core: 1.84 → 0.95 s.
  - **`map_files`:** one bundle no longer runs on one core: 1.47 → 0.62 s.
  - **`inspect`:** cells are hashed in place, there is one slot per cell size, and files are
    judged on every core: 2.15 → 0.49 s.
- [x] PNG completeness, found by measuring. 42 of the game's own textures could not be decoded,
  so they could prove nothing in `kebitx migrate`:
  - **35 interlaced (Adam7):** now supported;
  - **6 with a damaged iCCP:** an ancillary chunk's bad CRC is now ignored, as the specification
    allows and libpng does;
  - **1 not a PNG:** still refused, rightly.

  **Checked:** against javax.imageio on 287 of the game's PNGs, all of the above included: the
  same RGBA pixels, every one. On Faithful 32x, one more texture converts with a pixel proof
  (`humanoid_baby/chainmail` → `chainmail_baby`).
- [x] PNG → RGBA: direct paths for 8-bit RGBA and RGB (98 % of the game's pixels). That part
  went from 100–340 ms to 74–155 ms of the textures' decoding, so a Zig kernel for it would not
  pay; it is not written.
- [ ] Zig 0.15: Zig 0.14 cannot link its own build runner on the newest macOS (CI runs the
  native job on `macos-15` meanwhile). Moving means porting the three `build.zig` and the
  Zig sources to the new standard library (`std.compress.flate` and `std.io` changed), and
  checking that `fixtures/deflate/streams.bin` stays byte for byte the same
- [x] The game's class index is lazy: it lists the `.jar`'s names and reads a class the first time
  something asks about it. One mod 316 → 165 ms, a mods folder 635 → 477 ms, reports unchanged.
  This replaces the idea of keeping the index on disk.
- [x] No third-party code, decided by measurement:
  - **DEFLATE in safe Rust:** 187 → 313 MB/s with a fast loop over a careful path that decides every
    error. Tables by doubling, kept per thread; copies by whole words.
  - **libdeflate removed:** on real commands kebitx alone is within 4 % (Sodium 152 against 155 ms,
    a mods folder 424 against 407 ms, `migrate` 3.21 against 3.09 s).
  - **The same loop in Zig, not kept:** about 4 % over safe Rust, not worth the `unsafe` boundary.
  - **criterion replaced** by a small harness in `benches/engine.rs`: `Cargo.lock` went from 82
    packages to kebitx's own 9.
  - **Release binaries in pure Rust:** the Zig PNG kernel is 1.9× faster in isolation, and on
    `migrate` the same (3.19 against 3.20 s). It stays optional.
- [ ] Next candidates, to be measured first:
  - `kebitx migrate`: reading the pack in place instead of extracting it (0.95 s left);
  - a mods folder: each mod's classes are parsed for the context and again for its own check.
- [ ] Fewer outside tools in CI: `softprops/action-gh-release` could be the `gh` command runners
  already have, and `dtolnay/rust-toolchain` could be `rustup`. What cannot go is the Rust compiler
  and its standard library, and GitHub itself.

## Security — hardening against hostile input

Kebitx reads files nobody vetted: add-ons downloaded from anywhere, and the game's own bundles.
A malformed file must at worst be reported as unreadable — never crash the analysis, never touch
memory it should not. This runs alongside every phase, not after them.

- [x] `#![forbid(unsafe_code)]` in the library and the binary
- [x] JSON nesting limited to `MAX_DEPTH` (128): a file of `[[[[…` is an `Err`, not a stack
  overflow
- [x] Unterminated block comments cannot move the JSON cursor past the end of the input
- [x] `.brarchive`: every count, offset and size checked with overflow-checked arithmetic before
  it indexes anything; hostile bundles covered by tests
- [x] `cargo clippy --all-targets -- -D warnings` clean
- [x] Mutation fuzzing on stable Rust, std only (`tests/fuzz_smoke.rs`): every reader of
  untrusted input — JSON, models, entities, atlases, render controllers, manifests, materials,
  `.brarchive`, `level.dat`, PNG/JPEG/TGA headers — gets damaged versions of the real fixtures;
  nothing may panic, and parsed JSON written back must parse to the same value. Deterministic;
  `KEBITX_FUZZ_ITERS` for long sessions. A session of 1.3 million text and 300 000 binary
  mutations found nothing
- [ ] Coverage-guided fuzzing (`cargo-fuzz`, needs nightly and works best on Linux), with any
  crash kept as a regression fixture
- [x] `level.dat` NBT reader: lengths checked against the remaining bytes before allocating,
  nesting bounded; truncated, hostile and deeply nested input covered by tests
- [ ] Kani proofs for the `.brarchive` reader: no panic, no out-of-bounds read, for any input
- [x] Limits on input size: text files over 64 MiB (the largest real one is 3.8 MB), assets over
  256 MiB and bundle entries over 64 MiB are refused before reading, and the limit is enforced
  while reading; the catalog cache is capped too. Every whole-file read goes through
  `filesystem::read_limited`
- [x] The C ABI crate (`kebitx-ffi`) is the only place `unsafe` may exist, each block documented
  and covered by tests
- [x] Zig code built in `ReleaseSafe`, so bounds and overflow checks stay on in release
- [x] CI (`.github/workflows/ci.yml`): clippy, every test and a short fuzzing pass on Windows and
  Linux, and the Zig consumer analysing a fixture through the C ABI. Written, not yet run: the
  project is not in a repository yet

**On adding more languages for safety:** a third language (for example Ada/SPARK) cannot verify
Rust or Zig code — it only verifies itself — and every language boundary is a new place for memory
errors. Safety comes from the tools of the languages already in use: the compiler, clippy,
fuzzing and Kani.

---

## Cross-cutting rules

**Native code needs a benchmark.** A module moves to Zig or C/C++ only when a measurement shows a
hot path worth it, behind a defined C ABI. Zig is not automatically faster than Rust or C++.

**Zig as a toolchain** is useful from day one regardless: cross-compiling kebitx for Linux, macOS
and Android from Windows.

**Split crates as areas become real**, not before. The planned layout in the README is a target.

**No Python.** Prototypes and verification tools are written in Rust (or Zig where it fits).

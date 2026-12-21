# Changelog

All notable changes to Kebitx are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [2.13.0] - 2026-12-21

The whole engine, faster, with what it writes and what it reports the same, byte for byte.

### Changed

- **Java to Bedrock, 13.6 s to 5.9 s; Bedrock to Java, 5.1 s to 4.1 s,** on the same world and the same computer, with
  every file written the same, byte for byte (218 and 423 files compared). They take more memory for it while they work: 890 MB
  at most to Bedrock, from 680, and 575 MB to Java, from 420.
  - **What waits to be sorted, packed four times as fast,** with a packing of its own that never leaves memory: DEFLATE was used
    to write each part, to read it again a second later, and to write it once more.
  - **One band of the world is written while the next is read,** and what each game says, the new world, entities and the sorting of
    half a million keys are on every core.
  - **Each part turned in one pass:** heights from the top down, and no further than where every column has met a block.
  - **Reading back a Bedrock world, 4.4 s to 1.6 s.** Each block of the database was uncompressed into memory that grew,
    and was copied each time; and given back by one core, while eleven asked for more. Now the memory of a group of
    blocks is used again by the next, and the keys already met are kept as numbers.
  - **The same states, written once.** Each part's palette was made again, entry by entry, and written: now each state is
    written once and its bytes are used by every part that has it.
  - **What the game proves, read where it lies.** Of the thousands of structures of the game, only palettes and jigsaws
    are made into values, and not their blocks: with the next, 31 % fewer asks for memory in a conversion.
  - **Entries of palettes read once for every core,** and not once for each of the hundreds of threads a world is read by.
  - **The compressor** makes its codes with no memory of its own: 93 to 113 MB/s on small inputs.
  - **Packed in bits** with a loop for each width, and the check of each part on four sums at once.
- **`kebitx world` twice as fast,** on a Java world (1.85 s to 0.90 s) and on a Bedrock one (2.96 s to 1.48 s), with the
  same report, word for word: chunks are read where they lie, and not made into trees of values, and a part's blocks are
  counted from its packed numbers.
- **`kebitx migrate` of a `.zip` or a `.jar` never writes it out:** it is read in memory. A pack of 3 500 files, 2.84 s to
  0.90 s; the game's own `.jar` (34 000 files), 12.6 s to 1.5 s. The pack written is the same, file for file, and is written on
  every core.
- **`kebitx analyze`, 0.30 s to 0.25 s** on large packs: each texture is read once, and each folder listed once, for every
  stage; and a picture is told what it is by the bytes read already.
- **On Windows, the system's newer heap,** in the CLI and in the app: conversions take 10 % less, as the cores no longer wait for each other to ask for memory. It costs memory while
  it works, 115 MB more at most to Java and 13 MB to Bedrock, and gives it back in seconds: 71 MB are left after a
  conversion, and 78 before. Windows before 10 2004 passes over it.
- **The 3D view, a third faster on every core and 42 % on one,** with the same picture, pixel for pixel: the nearest faces are
  drawn first, and what is behind is passed over sixteen pixels at a time. A model of 139 cubes at 1280 by 720, 21 ms to 14 ms
  a frame, and 113 ms to 66 ms on one core.
- **PNG decoding,** in Rust, twice as fast: a loop for each width of a pixel. 791 to 1 777 MB/s.
- `kebitx blocks`, 0.57 s to 0.43 s.
- The app's lists of models, pictures and worlds are sorted with each name in small letters made once, and not at each
  comparison.
- With `--features native`, the compressor is in C (`native/c/deflate.c`), the same steps and the same bytes: Rust, C and
  Zig were measured on what two conversions compress, and C and Zig tied, a tenth ahead of Rust.

### Fixed

- A repair made while the app was reading something else could be judged by the files as they were before it, and be rolled back
  though it was right. What writes files says so now, and nothing read before it is used after.

### Removed

- **The Zig kernel for PNG unfiltering**, since 2.3.0: kebitx's Rust is now as fast (1 777 MB/s against 1 757). The native
  kernel is C, which Zig still builds.

## [2.12.0] - 2026-12-20

### Added

- **What is seen wrong, repaired.** Each finding of a model or an image that has a sure repair carries a wrench in the app: it is
  seen **before and repaired**, in 3D and from the same place, and repaired by itself or with all the others. Faces that
  flicker, faces past their image, stretched textures, cubes inside out, flipbooks that ask for frames that are not there,
  materials neither the pack nor the game has, huge icons, and images that are not what their name says. The same check that found
  it has to find it no more before it is offered; only what changes of a file is written, and every other byte stays; and as any
  repair, it is backed up, analysed again, and undone. In the CLI, `kebitx repair <pack> --fix looks`.
- **The whole add-on, as one thing.** A pack is checked with its partner, found by what their manifests ask for: entities no
  resource pack draws, items whose icon is in no list, blocks with a texture or a model nobody has or that nothing says how to draw,
  things drawn that nobody defines, a partner in an older version than is asked for, and packs it needs that are not there.
- **Performance, seen as it happens.** A new place in the app shows what the processor and the memory of the computer are
  doing, and what **Minecraft** (Bedrock or Java, found by itself when it is opened) and **Kebitx** take of them: two lines of
  time, of two minutes, ten or an hour, with what each was at any moment under the pointer, and a table with the most memory
  each has had, the graphics card (on Windows), the disk and how long it has been open. On top, in words: there is room to
  spare, the processor is at its limit, memory is almost full. It asks the system only while it is looked at, needs no
  permission, and tells nobody. On a phone an app can only see itself, and it says so.
- **Move what is seen.** With the wheel pressed, or the right button, the model goes where the pointer does, up, down or to a side,
  and from then on is turned around what is in the middle; the wheel brings nearer the place pointed at; Ctrl and the arrows;
  and on a phone or a trackpad, two fingers.
- **Biomes, both ways.** No file of either game says which of Java's biomes each of Bedrock's numbers is, and now it is
  proven: since 1.18 both make the same biomes of the same seed, so Java's own function was asked what there is at 748 040 places
  of a Bedrock world, and each number was one name. The nether's, by their own blocks. All 60 a world of 33 261 chunks
  has: not one unknown.
- **What numbers mean, counted in a world.** A vine has a wall behind it, a rail joins those beside it, water that flows is
  one less deep than what it comes from: over some hundreds of thousands of blocks, the world itself says what each number is.
  Vines, lichen and sculk, rails, trapdoors, doors, beds with their colour, cocoa, corals, buttons, torches on walls, dripstone, stems,
  huge mushrooms, snow, crops, and water and lava that flow.
- `kebitx_repair_plan_of`, `kebitx_repair_view` and `kebitx_view_slide` in the C ABI.

### Changed

- **Bedrock to Java: of a world of 1 227 million blocks, those that lose a detail go from 6 826 448 to 22 608, and those left as
  air from 22 649 to 348.** Taken to Java and back to Bedrock, 99.98 % of the blocks are the same to the last state, and most
  of the rest are older ways to write the same.
- **Java to Bedrock:** the same world, 4 659 293 to 2 162 and 1 223 to 120. Beds and double slabs are written too.
- **Bedrock to Java is over three times as fast, with a third of the memory:** that world, with every block read back, goes from 21 s and
  1 273 MB to 5.8 s and 420 MB. **Java to Bedrock,** from 23 s and 1 757 MB to 15.6 s and 680 MB, and the world it writes
  takes 156 MB on the disk and not 859: its blocks are compressed as the game's own are.
- Worlds on the first screen come from the last one played, and say how long ago that was; and of each path, its end, which
  is what tells it from others.
- After a repair is undone there is a **Back** to the report.
- The app reads each file of a pack once, and checks everything at the same time.

### Fixed

- **The upper half of every door looked the wrong way in Java.** Bedrock keeps where a door looks and whether it is open in its
  lower half, and its hinges in the upper one; Java, all of it in both. They are joined now.
- Outlines were taken for cubes inside out. A cube with its three sizes negative is how authors draw an outline around
  something: it is no defect now, and it is drawn as in the game. One turned on two axes is as any other, too.
- `uv_rotation` was not read: a face turned on its picture was shown, and compared, as if it was not.

## [2.11.0] - 2026-12-19

### Added

- **Models move, and play all they play at once, as in the game.** In **Models and textures** each Bedrock creature is seen
  alive: its scripts, its controllers and how much of each animation shows are worked out by kebitx, Molang included. What
  only the game knows can be said with a press: walking, sneaking, sitting, a baby, angry. Each animation can be seen by
  itself too, paused, and gone through.
- **Java's models in 3D.** Blocks and items, from a folder or straight from a `.jar` or `.zip`, with their parents from the
  installed game, flat items with their edges, and textures that move as their `.mcmeta` says.
- **And Java's creatures, which are in no file.** kebitx runs the little of the game's code that builds them, and has their
  exact shape, their animations and the texture their renderer names: 360 models of Java 26.3, zombies to the warden, and
  those a mod builds the same way. They walk and stand as the game's own formulas move them, worked out moment by moment. A resource pack shows the game's creatures as it paints them. GeckoLib's models are there
  too. It needs a game whose code has its names: 26.1 or newer.
- **The gallery in pictures,** drawn as they come into sight, or as a list; and worlds and packs with their own picture on the
  first screen. Worlds' are JPEG, which kebitx now reads by itself.
- `kebitx_view_animations`, `kebitx_view_put`, `kebitx_view_asks` and `kebitx_view_say` in the C ABI.

### Changed

- A model is drawn on every core, some lines at a time.
- Where a pack uses a texture of the game's, the model is shown with it; of several textures one over the other, with the
  one that paints most.

### Fixed

- Java models of 26.x that say more than a name of a texture (`"sprite"`) lost it when converted to Bedrock.
- A face with no `uv_size` has its own size, as the game's arrow: it was left out.
- A bone that says no cubes shows those of the model it inherits from, also from another file: armours were empty.

## [2.10.0] - 2026-12-18

### Added

- **A new design for the app, the same on every system.** What was found comes with what can be done about it right
  below; the list has the rest of the window, and what is chosen in it, with how to fix it and what it touches, opens
  beside it. Where there is nothing to list, each thing that can be done is a card that says what it does. Empty
  panels are gone, and so are the counts of nothing.
- **See what is wrong, in 3D and pixel by pixel.** The app shows each model as the game draws it, to be turned and
  zoomed, with the cubes that are wrong in red; and its texture, with what those cubes take of it, inside the image or
  out. **Models and textures** lists every one of a pack or a world, and opens them the same way. It is drawn by kebitx
  itself, with no graphics card or library.
- **What looks wrong is in the app,** in the seven languages. `kebitx analyze` had it and the app said nothing of it: UVs
  outside the image, stretched textures, cubes inside out, animations that move nothing, bones that hang from nothing,
  shaders the game ignores, textures too large for a phone.
- **New checks, pixel by pixel:** faces in one plane that show different colours, and flicker; cubes with nothing
  painted; images that cannot be read; flipbooks that ask for more frames than there are. On the 159 models of the game
  itself and 902 of other packs, none of the first was a false alarm. Blocks and what is held or worn are now paired with their
  textures too.
- `kebitx_gallery`, `kebitx_view_open`, `kebitx_view_draw` and `kebitx_view_close` in the C ABI.
- The window goes down to the size of a phone's on any system, and then takes the shape of one.
- Tab goes through every button, and shows where it is; text boxes select, cut and copy; Ctrl+C on a finding copies
  it whole; the path box completes what is typed, on Linux and macOS too.
- **Bedrock to Java: 99.16 % of a real world's blocks with every state proven**, from 96.25 %. A switch that is off, on
  a block Java has in one form only, is not a loss. Blocks Bedrock has two of and Java one (`lit_redstone_lamp`,
  `powered_repeater`, `oak_double_slab`) go to Java's with its property, and redstone wire with its signal: they were
  left as air.

### Changed

- **The Windows app is the shared window too,** and no longer one of its own: 2 100 lines less in its own file, and what is
  improved is improved everywhere. Windows' file dialogs, files dropped on it, following the system's theme and screen
  readers are as they were. Its settings are brought over the first time.
- **Java to Bedrock on every core:** a world of 983 million blocks, 62 s to 18 s, with the
  same bytes written.
- **Worlds on every core.** Converting a world of 1 227 million blocks: 69 s to 11 s, with the same bytes written;
  inspecting it: 8.1 s to 1.6 s.
- **Worlds written take 12 % less:** the compressor makes codes for each block of data.
- With `--features native`, the checksums of worlds are in C, with the processor's own instructions. Rust, C, Zig and
  assembly were measured on the same work, and each job went to the one that won.

### Fixed

- The count of items "resting on less" changed from one run to the next.
- A wet block could be counted with the quality of another that becomes the same in Java.

## [2.9.0] - 2026-12-18

### Added

- **Kebitx for Android**, as an APK: the whole app, with a window made for phones and tablets. Lists follow the finger,
  the system's back goes back, and a pack or a world opens with Kebitx from any other app. In C, with no Java and
  no permission for the network. Android 7 or newer.
- **Kebitx for macOS**, as a `.dmg`: the same window, for Apple Silicon and Intel in one app.
- **One file for Windows:** `Kebitx-windows-x64.exe` has the engine inside. Nothing has to be beside it.
- **A `.deb` for Linux**, x64 and ARM64, with the app in the applications menu and the CLI.
- **[DOWNLOADS.md](DOWNLOADS.md):** a link for each system, always to the latest version, and how to open each
  one for the first time.
- **`.mcpack`, `.mcaddon`, `.mcworld` and `.mctemplate` files open in the app**, and a `.zip` of a Bedrock pack. What
  they hold is read from a copy, and the file is never changed. After a repair, **Package...** makes a new one, an
  add-on of several packs included.
- The app reads fonts of cubic curves (CFF), so Chinese shows on Android and on Linux with Noto CJK.
- CI uses each app as people get it: the APK on emulators of Android 7, 11 and 14, the `.dmg` on a Mac, the `.deb`
  installed, and the `.exe` alone in a folder.

## [2.8.0] - 2026-12-18

### Added

- **The Linux app looks and does as the one on Windows:** converting, comparing, building, packaging, the seven
  languages, both themes, its own folder browser, the clipboard, and files dropped on the window. It is in C
  with no library but libc: it speaks X11 itself, and draws everything into memory, with a TrueType reader
  of its own for the system's fonts. It comes in the Linux archives of the release.
- **One window for every system to come** (`ui.c`, `draw.c`), which a program with no screen also runs, so
  what Linux shows is tested on any system.
- **Convert a world from the app:** open a world and press **Convert**. It asks first, makes a new
  world in the other game's own list, and shows what did not go over whole. From Java it offers the Bedrock
  worlds to start from, the smallest first. Cancelling, or closing the window, takes away what was
  half written. In the seven languages.
- **Convert a Java pack or mod from the app**, with the same button: a new pack goes to the game's packs in
  development, its recipes and the like to a behavior pack of the same name, and it is analysed at once. The
  list says, by kind of file, what converted, what needs adapting and what has to be rebuilt, and each row
  its reasons: the common ones in the seven languages, the rest in English.
- **Compare two versions from the app:** of a pack or a world, what fails now and worked before, what was
  fixed, and what was added or removed.
- **Build an add-on from the app:** a folder with `kebitx.json` is an add-on project. It goes to the game or to a
  file to share. The programs a project runs to be built are shown before, and it asks.
- **`kebitx_compare` and `kebitx_build`** in the C ABI.
- **`kebitx_convert_plan` and `kebitx_convert`** in the C ABI, with progress and cancellation.
- **`kebitx convert` from Java to Bedrock takes what blocks hold and entities along:** items in their
  slots, loot tables, the text of signs, what a spawner spawns, double chests joined; and entities with
  their place, name, young, hands and cargo, a villager's trade, and an animal's variant where the game's
  own definition has Java's word for it. Each is read back and compared whole. On a Java 26.3 world: 498
  entities and 155 block entities written, all as meant. What has no proof is left out and counted.
  Opened in Bedrock: its animals, a dungeon with its chest and its spawner, and water with no holes.
- **The learned table knows how Bedrock keeps things:** which block entity each block carries and the
  fields it always has, which parts of its definition each kind of entity has on, and which items of
  blocks are saved without the block. Kinds and counts only: never a place, a name or a text somebody
  wrote.
- `--no-entities`, `--no-block-entities` and `--config` work from Java to Bedrock too.

### Fixed

- `KEBITX_COM_MOJANG` is used whenever that folder exists. It lost to a game folder that already had packs
  in development, so what was meant for one folder went to the other.

### Changed

- **The app shows only the buttons that do something now**, with what comes next first. Amounts are next to their
  names, details have more room, and a world or a project with nothing to judge is no longer a warning.
- From Java to Bedrock, which half of a double chest a chest is no longer counts as a property lost: its
  block entity keeps it.

## [2.7.0] - 2026-12-14

### Added

- **Java worlds are read too:** `kebitx world` and **Inspect world** read region files with own code, in
  the layouts of 26.1 on (`dimensions/`, `players/data`) and before, with zlib, gzip, LZ4 and chunks in
  their own `.mcc` files. The names come from the game's own classes. Saved Java worlds appear on the
  app's first screen. Tested on a world saved by the game in 26.3, whose palettes take three forms: every
  block adds up.
- **NBT in Java's byte order** and **gzip** in the core, checked against 1 511 of the game's own files.
- **`kebitx blocks`: which block of one edition is which of the other**, from both installed games and
  never typed by hand. An English name that means one block on each side decides first, because
  identifiers lie (Bedrock's `snow` is Java's `snow_block`); the same identifier and the same picture add
  evidence. Each pair says what it rests on, and `--world` tells how much of a world has a pair. It
  says which block, not yet its states, and it converts nothing.
- **`kebitx blocks --states`: the states of a block, from Bedrock to Java.** The same structure in Java's
  format and in the game's converted registry is a conversion made by Mojang, read with a strict reader
  of that file: 40 states proven, none disputed, all agreeing with the block table. Other states translate
  only if name and values plainly match, and say so. The rest is listed as unknown, and with `--world`
  counted by the blocks it stops.
- **`kebitx blocks --states --world`: states learned from what the game placed.** The game's structures
  are found in a real world and lined up with their files, block by block, so each block says one state
  in both editions' words, turned placements too, with their states turned. On one world: 88 structures
  in 1668 places, 160 states, and rules such as which way stairs face. The 73 states that turned placements
  and the others both answer agree. A rule seen on other blocks only is said to be inferred.
- **Learned states are kept:** `data/learned_states.txt` comes with kebitx, so `--states` needs no world;
  `--save` and `--table` make and add to one. It holds no names or places. A world counts once, and two
  worlds that disagree make a state disputed. It comes from one world so far.
- **`kebitx convert`: a Bedrock world's terrain as a new Java world**, only ever in a new folder, with a
  report of what each block rests on and what was lost, and read back block by block with the world
  reader. Water inside a block becomes `waterlogged=true` where Java's block has it, resting on less until
  the game's own structures prove it. Terrain only. A converted world of 1213 million blocks opened in Java
  26.3 and could be played.
- **Java worlds teach Java's block properties:** `kebitx blocks --states --world <Java world> --save`
  keeps what their palettes say, the block, the property and its values, and nothing else. From one new
  world of 26.3, 312 values the game's files do not say, such as `waterlogged` on glow lichen.
- **`kebitx convert` brings what blocks hold:** items in containers, the loot tables of those never
  opened, and the text of signs, each counted by what it rests on, and read back. What is a number and
  nothing proves (a bed's colour, a potion's kind) is left out and counted. `--strict` fails on any loss.
- **The first pieces to write a Bedrock world:** a LevelDB writer of its own (sorted tables, an index, a
  manifest), NBT in Bedrock's byte order, and chunk parts as the game saves them today, each read back
  by the readers kebitx already had.
- **`kebitx convert` from Java to Bedrock:** a Java world's terrain as a new Bedrock world, on a template:
  a new world Bedrock itself made (`--template`), whose `level.dat` and the records nothing here can work
  out are copied. Each block takes all its states, of the type Bedrock worlds save them as, and a state
  Java has nothing for takes the value those worlds have most. Read back part by part. On a Java 26.3 world
  of 26 million blocks without air: 88.38 % proven, 103 blocks left as air, 5 s, none wrong. It opened
  in Bedrock with no error, its terrain as in Java. The nether and the end are written too, each on a
  chunk of the template's own dimension; the nether's blocks above y 127, where Bedrock's ends, are
  counted and not written.
- **Water inside kelp and seagrass:** Bedrock keeps water inside some blocks that Java's have no
  `waterlogged` for. Which ones comes from Bedrock worlds: kept in the learned table, a block counts
  when its worlds saved it wet in 999 of 1000 at least, over 1000 blocks. On one world: kelp 871 617 of
  871 618, seagrass 497 737 of 497 776, every bubble column.
- **A block with no pair takes the one it drops:** `kelp_plant` drops `kelp`, `tall_seagrass` drops
  `seagrass`, by Java's own loot tables. Only if it drops exactly one block that has a pair, and on less.
- **Java's default states, from Java's own report:** Java saves a block in its default state with no
  properties, so which state that is has to be known. `kebitx blocks --states --java-report blocks.json`
  learns it from the report Java's data generator writes (`--reports`), with every value of every
  property; 884 defaults are in the learned table now.
- **The learned table knows Bedrock's states:** the type each is saved as and its values, and the state
  each block is most saved in, from what Bedrock worlds saved.
- **Double chests are joined, and falling blocks keep their block.** Which half is `left` comes from the
  double chests in Java's own structures; a half is joined only with the other.
- **`kebitx convert` can be set:** `--only-proven`, `--no-entities`, `--no-block-entities`, `--strict`, or the same
  in a file given with `--config`, where a setting not known is an error. It reads the Bedrock world once
  instead of four times (84 s to 67 s on one world, with the same files written), and its errors are typed.
- **`kebitx convert` brings entities:** their place, turn and name, an item on the ground, what a chest
  minecart holds, a villager's profession, each read back. Which Java entity a Bedrock one is comes from
  the game's own list of types and both games' English names; what has no proof is counted.
- **The Java class reader keeps the texts a class uses**, which is where the game lists its block entity
  types.
- **The Bedrock reader reads a part's second layer**, what is inside its blocks, and says so.
- **NBT can be written** in Java's byte order, and `java::for_each_section` says where each block of a Java
  world is.
- **Worlds count each block's states**, in `World::block_states`, in both editions, and
  `bedrock::for_each_part` says where each block of a Bedrock world is.

### Changed

- **`kebitx analyze` on a saved Java world** points to `kebitx world`, instead of saying it holds nothing.

## [2.6.0] - 2026-11-06

kebitx now holds no third-party code, and has a first desktop app. libdeflate and every crate are
gone: DEFLATE is kebitx's own decoder, in safe Rust. The Windows archive comes with an app in C, with
no toolkit and in seven languages: it finds what is on your computer, reports it grouped by what to
fix, repairs with a preview and an undo, and makes a pack or a world one file for the game. Behavior
packs are checked now, not only resource packs, and a world is read as the game loads it. Bedrock
worlds can be inspected with kebitx's own reader of the game's database, the first step to converting
worlds with no other tool. Against 2.5.0's binaries, which used libdeflate, speed is about the same.

### Changed

- **No third-party code.** `Cargo.lock` went from 82 packages to kebitx's own 9, and `native/c`
  is gone. kebitx holds only its own code.
- **DEFLATE and zlib are kebitx's own decoder** in every build, with no `unsafe`: 187 → 313 MB/s on
  the game's class files, with the CRC-32 check, against kebitx's previous decoder. Against the
  libdeflate build that 2.5.0 shipped: `analyze` on Sodium about the same (152 and 155 ms), a mods
  folder 4 % slower at most (424 and 407 ms), and `migrate` on Faithful 32x 4 % slower (3.21 and
  3.09 s).
- **The prebuilt CLI is pure Rust again**, and building it needs no Zig. The Zig PNG kernel is
  faster in isolation, but on whole commands it takes the same time. It stays behind
  `--features native`, and `kebitx --version` says when it is built in.
- **Nothing to install on Windows:** the CLI and the C ABI library carry the C runtime inside, and
  no longer ask for `VCRUNTIME140.dll`.
- **`kebitx analyze` on a folder that holds no pack, world or mods is now an error** (exit code 2). It
  used to print "OK": a script pointed at the wrong folder must not pass.
- **`kebitx analyze` and the gate of `kebitx build` also check behavior packs.** A pack that passed
  before can now fail on what they prove broken.
- **The packs a world's lists activate are found in the game's folders**, so they no longer read as
  packs the world does not have.

### Added

- **A desktop app for Windows, in C on Win32** (`apps/desktop`, and in the Windows archive): no toolkit
  and no third-party library. Its first screen lists what can be checked on this computer, to open
  with a double-click; there is also a path box with autocomplete, Windows' own file dialog with the
  game's folders in its side bar, drag and drop, and keyboard shortcuts. Preview a repair, apply it
  and undo it. Analyses show their progress and can be cancelled. What was opened lately comes first,
  a filter and clickable tiles narrow any list, the verdict has its colour, and the next step stands
  out. It has a dark look of its own, a light one, or follows the system. The report can be copied, and
  its folder opened in Explorer.
- **Worlds are read with own code:** `kebitx world`, **Inspect world** in the app and `kebitx_world`
  tell what a Bedrock world has saved: chunks by dimension, how many of each block, entity and block
  entity, its players and what its size goes on. The new crate `kebitx-world` reads the game's LevelDB
  with no library, verifies its checksums, and never writes. Worlds with saved data and no packs now
  appear on the app's first screen. Tested on one real world, in two versions of the game.
- **Findings grouped by what to fix** (app and C ABI): thirty places naming one missing thing are one
  row, what touches most first, with every place in its details. One click shows them all again.
- **Package from the app:** a pack becomes a `.mcpack`, a world a `.mcworld`. It says first if there are
  problems, and that a world's packs from the game's folders do not go inside. `kebitx_package`.
- **The logo** in the app, its icon and the README, and the window takes its violet.
- **Seven languages** (app and C ABI): English, Spanish, Portuguese, French, German, Russian and Chinese,
  findings included, from one catalogue in `crates/kebitx-core/lang` that every system's app shares.
  The CLI stays in English. The translations have had no native review.
- **A simpler app for Linux, not in the releases yet** (`apps/desktop/src/x11.c`): no library but libc,
  speaking the X11 protocol itself, with its own folder browser. It has neither the new look nor the
  languages, and it only runs under Xvfb in CI so far.
- **Behavior packs are checked**, alone or as a world uses them: entities, items, blocks, recipes,
  loot and trade tables, functions, spawn rules, feature rules, animations and scripts. Before, one
  read as "OK" with nothing looked at. Two levels, because the game's own files name groups, events
  and tables that do not exist, and run:
  - `MISSING` is broken: a script, a script module, a function, a server animation, a recipe symbol.
  - `DEAD` is reported and not counted: that part just does nothing.
  - Whatever cannot be known from here stays unverified, and `minecraft:` names are never judged.
  - A test runs the checker over the game's own files: none may read as broken.
  - `kebitx build`'s gate counts these too.
- **A world in the game's folders is read as the game loads it:** the packs in its folder, and those
  its lists activate from the game's folders, with what they depend on. A repair still only writes to
  the packs in its own folder.
- **No verdict when nothing was checked (C ABI and app):** a folder that holds no pack, a world with
  no packs, and a behavior pack that names nothing answer `"nothing": true` and say
  why, and no longer read as "OK".
- **The C ABI:**
  - `kebitx_report`: anything `kebitx analyze` reads, Bedrock or Java, with the lines the CLI prints.
  - `kebitx_report_with_progress`: the same, telling its steps, and it can be cancelled between them.
  - `kebitx_places`: what can be checked on this computer.
  - `kebitx_world`: what a Bedrock world has saved, with its steps, and it can be cancelled.
  - `kebitx_package`: a pack or a world in one file for the game.
  - `kebitx_set_language`, `kebitx_languages` and `kebitx_tr`: reports and texts in another language.
  - `kebitx_repair_plan`, `kebitx_repair_apply` and `kebitx_repair_undo`, with the safe fixes. Applying
    takes the preview's fingerprint, and refuses if the folder changed since.
- **Fast loop against careful path:** tests that both give the same bytes, the same input used and
  the same error, on 150 streams from another compressor, on damaged streams, at output limits
  and on 20 000 random inputs.

### Known limits

- The translations were written with no native review, and the reasons inside a repair's preview lines
  are still in English.
- The app's Linux version has not run on a real desktop.
- The app was not tried on Windows 10 or on high-DPI screens.

### Removed

- **libdeflate (C)**, vendored in `native/c/third_party`, and `native/c/bench-inflate`. On real
  commands kebitx's decoder is within 4 %.
- **criterion and its 74 crates:** `cargo bench` now runs a small harness in `benches/engine.rs`.
- **`zig build bench-inflate`** and the Zig DEFLATE benchmark.

## [2.5.0] - 2026-11-05

Analysing a mod takes about half the time, because the game's classes are now read only when
asked for. The prebuilt CLI ships with the native kernels, and CI builds every release target
with them first. Metadata reading is now one module, which fixed several small errors in how
mods are read. Reports on the real mods tested are unchanged.

### Changed

- **The game's class index is lazy.** It lists the `.jar`'s names and reads a class the first
  time something asks about it, because a mod names a small part of the game.
  `kebitx analyze` on one mod: 316 → 165 ms. On a mods folder (4 mods): 635 → 477 ms.
- **The release's CLI ships with the native kernels**, with Zig building them for each target.
  The binary grows by 28 KB on Windows, and `kebitx --version` says when they are built in. The
  C ABI library stays pure Rust. Its macOS builds move to `macos-15`.
- **`zig build bench-inflate`** in `native/zig/kebitx-native` replaces the separate
  `native/zig/bench-inflate` project.

### Added

- **CI:** a `release-targets` job builds the CLI with the native kernels for all 7 release
  targets, on the release's own runners. Where the binary can run, it also runs the differential
  tests, so a problem shows up before a tag is pushed.
- **`every_bedrock_texture_decodes`:** a test that every texture of the installed Bedrock game
  with a PNG signature decodes.

### Fixed

- **`mods.toml` values:** single-quoted values are read, and multi-line strings are skipped, so
  a `description` line that looks like a table or a key no longer breaks the metadata.
- **False "missing dependency" reports:** every `[[mods]]` of a jar now counts as provided, not
  only the first. So does Quilt's `provides`.
- **Jars for several loaders:** when the first metadata file is malformed, the next one that can
  be read is used.
- **`kebitx migrate`:** a comment after `displayName` no longer ends up in the mod's name.
- **An unreadable class of the game:** it now counts as existing, and what it declares is
  unknown. It was reported as a missing class.

### Internal

- **`kebitx_java::meta`** is the one reader of mod metadata, replacing three. `Source::each_bundled`
  is the one walk over bundled jars, replacing two.
- **`ModFolder`** opens a folder once, so the CLI no longer reads every mod's metadata twice.
- **The Java commands** moved out of `main.rs` into `crates/kebitx-cli/src/java.rs`.
- **Removed:** profiling tests that have served their purpose, and other leftovers.

## [2.3.0] - 2026-11-05

C and Zig join the engine, where measurement shows they pay, as optional native kernels for
decoding. Each one is checked byte for byte against the Rust it replaces, and without them
kebitx stays pure Rust. `kebitx migrate` is 2× faster. The PNG decoder now reads every valid
texture of the game; 41 were refused before.

### Added

- **Optional native kernels:** `--features native`, which needs Zig 0.14.
  - **libdeflate (C)** for DEFLATE and zlib: 597 MB/s against 187 MB/s for the Rust decoder.
  - **A Zig `@Vector` kernel** for PNG unfiltering: 1 228 MB/s on baseline x86-64, against
    651 MB/s.
  - **How they are built:** Zig builds both into one static library for Cargo's target
    (`native/zig/kebitx-native`), and `crates/kebitx-native` wraps it. Without the feature,
    kebitx is pure Rust and needs no Zig.
- **Differential tests:** `crates/kebitx-core/tests/native.rs`, with 150 DEFLATE/zlib streams
  from another compressor (`fixtures/deflate/streams.bin`, generated by `zig build gen-streams`).
  Native and Rust give identical bytes, including on damaged input.
- **CI:** a `native` job on Windows, Linux and macOS. It runs the Zig tests, clippy and every
  test with the native kernels, and checks that the fixture is what its generator writes.
- **libdeflate 1.26**, decompression side, vendored unmodified under
  `native/c/third_party/libdeflate`, with its MIT license, version and sha256.
- **Profiles for `kebitx migrate`:** `crates/kebitx-migrate/tests/profile.rs` (ignored tests).
- **`ZipArchive::size`:** the uncompressed size an archive declares for an entry, to check
  limits before reading.

### Changed

- **`kebitx migrate` is 2× faster, with identical reports:** Faithful 32x went from 6.9 s to
  3.5 s.
  - **Archives:** extracted on every core, after every name and the total size are checked.
  - **The game's textures:** each file is decoded on any core (bundles held one core): 1.47 →
    0.62 s.
  - **Picture matching:** regions are hashed without cropping, there is one index slot per cell
    size, and files are judged in parallel: 2.15 → 0.49 s.
- **`vanilla::files::map_files`:** reads first, then runs its function file by file on every
  core. This helps everything that reads the game's bundles.
- **PNG unfiltering in Rust** has a loop per filter instead of one generic loop: 1.5× faster.
- **`codec::inflate`, `zlib_decompress` and `png::unfilter`** use the native kernels when they
  are built in. The Rust versions stay as `inflate_rust`, `zlib_decompress_rust` and
  `unfilter_rust`.
- **PNG → RGBA** has direct paths for 8-bit RGBA and RGB, which are 98 % of the game's pixels.
  Decoding the game's textures takes 1.1 s in pure Rust and 0.65 s native, on one core.

### Fixed

- **PNG decoding refused 41 valid textures of the game itself**, which could then prove
  nothing in `kebitx migrate`:
  - **Interlaced (Adam7) PNGs (35)** are now decoded.
  - **A bad CRC in an ancillary chunk (6, a damaged `iCCP`)** is now ignored, as the PNG
    specification allows and libpng does. A bad CRC in a critical chunk is still an error.
  - **Checked against javax.imageio** on 287 of the game's PNGs, these included: the same
    pixels, every one.
  - **Effect on Faithful 32x:** one more texture converts with a pixel proof
    (`entity/equipment/humanoid_baby/chainmail` → `textures/models/armor/chainmail_baby`).

## [2.2.0] - 2026-10-19

Performance, decided by measurement. The Java analysis is about 3× faster, with identical
reports. Zig's and C's DEFLATE decoders (zlib, libdeflate) were measured on the same input
before choosing where to optimize, and the benchmarks stay in the repository.

### Changed

- **Faster Java analysis, with the same reports.** A mods folder is analysed in 2.23 s → 0.64 s,
  one mod in 1.07 s → 0.37 s.
  - **Game index:** the `.jar` is read into memory once and every core builds its classes'
    tables: 350 → 182 ms.
  - **ZIP reading:** a `.jar` is opened once instead of once per entry.
  - **DEFLATE:** decodes Huffman codes through a 10-bit lookup table, about 2× faster.
  - **CRC-32:** computes eight bytes at a time, 4× faster.
  - **Mods folder:** classes are read once and in parallel, and the game's index is built at
    the same time.

### Added

- **`native/zig/bench-inflate` and `native/c/bench-inflate`:** Zig's decoder, zlib and
  libdeflate measured on the same input as kebitx's (82, 260 and 597 MB/s; kebitx 85 → 187).
  - **Zig** brought nothing.
  - **libdeflate** would save about 36 ms of a 350 ms index, so no native code was added. The
    serial phases, fixed in Rust, saved 170 ms.
- **`ZipArchive::in_memory`:** an archive read whole, for reading most of it on every core.
- **`crates/kebitx-java/tests/profile.rs`:** the time per stage on the installed game and on a
  mods folder (ignored tests, run on demand).
- **`ZipArchive::read_raw`:** an entry's stored bytes.

## [2.1.0] - 2026-10-19

Java Edition becomes a target of its own (Phase 7, Level 1 complete). Kebitx analyses Java
resource packs, mods and whole `mods/` folders against the installed game, including each mod's
code and Mixins, and repairs a mods folder with the same guarantees as Bedrock.

### Added

- **`kebitx analyze` for Java Edition** resource packs and mods (Fabric, Quilt, Forge and
  NeoForge), from a folder, `.jar` or `.zip` read in place.
  - **Checked against:** the installed game version whose format the pack declares (format
    ranges included) or, for a mod, the newest stable version. The report says which version
    was used and which version the mod declares.
  - **Broken:**
    - missing model parents, textures and models;
    - unbound texture variables in used models;
    - animations that do not divide into frames;
    - `.png` files that are not PNGs.
  - **Information:** missing language keys, and textures in proportions other than the game's.
  - **What is proven:** only the `minecraft` namespace and a mod's own namespace. Other mods'
    references are counted as unchecked.
- **New crate `kebitx-java`** for Phase 7: the installed Java game (moved from
  `kebitx-migrate`, which now uses it), sources read in place, and the analysis.
- **The installed game finds the version for a pack's format range** (`min_format` to
  `max_format`, `supported_formats`).
- **A mod's code checked against the game:** a class-file reader of its own, written with the
  standard library only.
  - **What is checked:** every game class, field and method the mod names, and every `@Mixin`
    target. Members are looked up as the JVM does. The mod's bundled jars, read in memory, and
    what Mixins merge into the game's classes count.
  - **Not claimed:**
    - Forge and NeoForge patches, and dependencies the mod does not bundle (listed as
      information);
    - mods built for obfuscated versions (intermediary names), which are not compared.
- **What Mixins need of their targets:**
  - `@Shadow`, `@Overwrite`, `@Accessor` and `@Invoker` members;
  - the methods injectors go into (Mixin's and MixinExtras');
  - `@At` targets.

  An injection that matches nothing is broken when it is required (`require`, or the config's
  `injectors.defaultRequire`), and information otherwise.
- **`kebitx analyze <mods folder>`:** a whole `mods/` folder, as the loader sees it.
  - **Per mod:** each one is checked against the game and the others.
  - **Refusals:** duplicate ids, missing dependencies, wrong versions (`minecraft` included),
    and declared `breaks` / `incompatible`.
  - **Information:** `@Overwrite` conflicts and mixed loaders.
  - **The game:** the installed version every mod accepts is chosen.
- **`kebitx repair <mods folder>`:** `--fix duplicates` (the default) and `incompatible`.
  - **How it works:** it takes jars out of the folder with a backup, analyses again, and keeps
    the result only if it is strictly better.
  - **Undo:** `kebitx repair --undo` restores Java backups as well as Bedrock ones.
- **Version requirements as the loaders read them:** Fabric predicates (`~`, `^`, `>=`, `.x`,
  pre-releases) and Maven ranges (Forge, NeoForge).
- **The game version comes from the mod.** It is the one version the mod names
  (`~26.2`, `26.3.x`, `[1.21.1]`), or the one chosen with `--game <version>`.
- **`ZipArchive::from_bytes`:** archives read in memory (a `.jar` inside a `.jar`), never
  written to disk.

### Verified

- **No false positives:** the game's own assets, analysed as a pack, give no finding — Java
  26.2 (20 873 references) and 26.3 (23 517 references).
- **Faithful 32x 26.3:** nothing broken. One real off-size particle frame is reported as
  information.
- **Farmer's Delight 1.21.1:** 1591 references checked, 0 broken.
- **Java 26.x is not obfuscated:** the `.jar` keeps the real class names, which settles how the
  bytecode reader matches names.
- **The game's code against itself:** every reference resolves — 26.2 (340 963) and 26.3
  (350 837).
- **Lithium and Sodium for 26.3, on 26.3:** nothing missing. Sodium's calls into Fabric API are
  resolved through its bundled jars' Mixins.
- **Lithium for 26.2, run on 26.3:** 17 failures with the Mixin checks. A sample was confirmed
  with `javap` in both versions.

## [2.0.0] - 2026-10-16

First public release. Kebitx is a semantic engine for Minecraft Bedrock add-ons: it analyses,
repairs, compares and builds packs and worlds, and migrates Java Edition resource packs, data
packs and mods to Bedrock. It is written in Rust with the standard library only.

### Highlights

- **No false alarms.** A reference is reported as broken only when it is proven missing. If
  Kebitx cannot be sure, it says nothing rather than guess.
- **Knows what the game provides.** Kebitx reads the installed Bedrock game, including its
  `.brarchive` bundles, so a reference to a vanilla asset is never reported as broken.
- **Migrates from Java using the games' own files as proof.** Pixels, sound files, English
  strings and Mojang's own converted pairs decide what converts. Name similarity alone never
  does.
- **Fast.** A whole 29-pack world is analysed in about 0.5 s (it was 7.6 s before the
  performance work). The game catalog is cached on disk.
- **Runs on every major platform.** Windows, Linux, macOS and Android, plus a C ABI for other
  languages.

### Added

#### Analysis (`kebitx analyze`)

- **References.** The textures, geometry, animations, animation controllers, render controllers
  and materials each client entity uses. Each one is resolved against the union of a world's
  resource packs, the way the game resolves it.
- **Render-controller slots** (`Texture.*`, `Geometry.*`, `Material.*`), checked for each entity
  that uses the controller.
- **Texture atlases** (`terrain_texture.json`, `item_texture.json`), in every shape: plain, list,
  tinted, `variations` and per face.
- **Empty texture sets** and **case mismatches**. A case mismatch works on Windows and breaks on
  Android and iOS.
- **Compatibility between packs.** Duplicate UUIDs, a `min_engine_version` above the installed
  game, missing dependencies, pack lists that point to packs that are not there, and silent
  overrides.
- **Script modules.** Invalid versions, duplicate modules, and beta APIs in a world where they
  are turned off.
- **Unused content.** Unused assets, with their size, and unused definitions.
- **Identical files**, with the space the extra copies take.
- **Graphics.** UVs outside the texture, stretched textures, animations that move nothing,
  missing materials, broken bone hierarchies, degenerate cubes and extreme scales.
- **Optimization for phones.** Oversized textures and icons, a file whose content does not match
  its extension, and the heaviest models.
- **Explanations.** Every finding comes with a confidence level and a possible fix.

#### Repair, compare and build

- **`kebitx repair`** makes case and unused-file fixes:
  - preview by default; nothing is written without `--apply`;
  - a backup is made outside the world first;
  - edits change only the exact text that needs fixing;
  - the world is analysed again afterwards, and the repair is rolled back automatically unless
    the result is strictly better;
  - `--undo` restores a backup.
- **`kebitx compare`** shows what changed between two versions: new problems, fixed problems,
  and definitions that are gone. A problem counts as fixed only while its pack still exists.
  A pack that disappears is a regression; packs are matched by their manifest UUID.
- **`kebitx build`** turns a project into an add-on:
  - filters run on a scratch copy, so the source is never touched;
  - the analysis runs as a gate before export;
  - export targets: the game's development folders, `.mcpack`, `.mcaddon` or `.mcworld`;
  - `--watch` rebuilds when the sources change.

#### Java to Bedrock migration (`kebitx migrate`)

- **Textures** convert:
  - when Bedrock has the same path;
  - through a rename table that the game's own atlases confirm;
  - when the pixels are identical, as a whole picture, a cut or a cell of a sheet;
  - when the drawn shape proves they share a layout.
- **Flipbooks.** Animated textures become flipbook entries, tick for tick.
- **Sounds** are mapped when the Java and Bedrock events play exactly the same files.
- **Languages** carry over when a Java key and a Bedrock key have identical English text.
- **Block and item models** become Bedrock geometry, with culling rules. The conversion rules are
  taken from Mojang's own converted pair, `straw_bed_foot`.
- **Recipes and loot tables** are compared by meaning:
  - 861 of the 1275 vanilla recipes in Java 26.3 convert to exactly Bedrock's own;
  - 84 of the 192 loot tables that both games have mean the same;
  - unknown tags are expanded into their items.
- **OptiFine CEM models.** A part is matched to a bone only when both paint exactly the same
  pixels.
- **Mods (`.jar`)** from Fabric, Quilt, Forge and NeoForge:
  - flat items become custom items;
  - blocks become custom blocks with geometry, materials and loot;
  - blocks with states are drafted as permutations, using the rules of Mojang's
    `shelf_mushroom`;
  - 3D items are drafted as attachables;
  - the mod's code goes on a task list for a person to reimplement.
- **Functions.** Every line is checked against the 115 commands Bedrock has.
- **Output.** Converted content goes to a resource pack and a behavior pack with stable UUIDs.
  Drafts and task lists are kept apart for review. The result is analysed again before the
  command finishes.
- **`kebitx catalog`** shows what the installed game provides, as Kebitx sees it.

#### Platform and integration

- **Finds the game on any system.**
  - Windows: the GDK install or the UWP package, whichever is newer.
  - Anywhere: `KEBITX_BEDROCK_DIR` can point to a client, a Bedrock Dedicated Server or
    Mojang's published samples.
- **Per-platform paths** for the cache, `.minecraft` and `com.mojang`.
- **Built-in codecs**, standard library only: DEFLATE/zlib, PNG (decode and encode), TGA and ZIP.
- **C ABI** (`kebitx-ffi`, `include/kebitx.h`), with a reference consumer written in Zig.
- **`kebitx --version`** and **`kebitx --help`**.

#### Project

- **CI on Windows, Linux and macOS.** It runs formatting, clippy with warnings as errors, every
  test, a short fuzzing pass and documentation checks. It also checks the build for musl,
  Android, Intel macOS and Windows GNU, and runs the Zig consumer.
- **Release workflow.** It produces binaries for Windows, Linux (glibc and static musl, x64 and
  ARM64), Android and macOS (Apple Silicon and Intel), with SHA256 checksums.
- **Verified with Chunker.** A real 28-pack world was converted Bedrock → Java → Bedrock with
  Chunker: Kebitx detects that the packs are lost and analyses the converted world like any
  other.

### Known limits

- Kebitx cannot guarantee that a visual defect disappears in game. Some defects depend on the
  renderer, the game version or Molang that is only evaluated at runtime.
- Mod code (`.class`) is never converted; it must be reimplemented.
- Java shaders have no general Bedrock equivalent.
- The tests were run on Windows by the author. Linux and macOS are covered by CI.

[Unreleased]: https://github.com/Brashkie/kebitx/compare/v2.13.0...HEAD
[2.13.0]: https://github.com/Brashkie/kebitx/compare/v2.12.0...v2.13.0
[2.12.0]: https://github.com/Brashkie/kebitx/compare/v2.11.0...v2.12.0
[2.11.0]: https://github.com/Brashkie/kebitx/compare/v2.10.0...v2.11.0
[2.10.0]: https://github.com/Brashkie/kebitx/compare/v2.9.0...v2.10.0
[2.9.0]: https://github.com/Brashkie/kebitx/compare/v2.8.0...v2.9.0
[2.8.0]: https://github.com/Brashkie/kebitx/compare/v2.7.0...v2.8.0
[2.7.0]: https://github.com/Brashkie/kebitx/compare/v2.6.0...v2.7.0
[2.6.0]: https://github.com/Brashkie/kebitx/compare/v2.5.0...v2.6.0
[2.5.0]: https://github.com/Brashkie/kebitx/compare/v2.3.0...v2.5.0
[2.3.0]: https://github.com/Brashkie/kebitx/compare/v2.2.0...v2.3.0
[2.2.0]: https://github.com/Brashkie/kebitx/compare/v2.1.0...v2.2.0
[2.1.0]: https://github.com/Brashkie/kebitx/compare/v2.0.0...v2.1.0
[2.0.0]: https://github.com/Brashkie/kebitx/releases/tag/v2.0.0

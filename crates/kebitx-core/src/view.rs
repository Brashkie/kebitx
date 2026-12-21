//! A model or an image drawn into memory, for a window to show: the model from any side, at rest
//! or as an animation moves it, and its texture with what each cube takes of it. No graphics card
//! and no library: triangles, a depth for each pixel, and the texture's own pixels, as the game
//! shows them.

use crate::animation::{self, Animation, Ends, Scripts};
use crate::codec::png::Rgba;
use crate::codec::zip::ZipArchive;
use crate::i18n::tr;
use crate::java_model;
use crate::json::{self, Json};
use crate::mesh::{faces, posed, side_uv, Face, SIDES};
use crate::mix::{Mix, Named};
use crate::molang::Bones;
use crate::parser::model::{parse_models, ModelDef};
use crate::pixels::from_bytes;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

/// The largest picture drawn, a side: more is asked by mistake.
const MOST_SIDE: usize = 4096;
/// A file inside an archive is at most this big.
const MOST_BYTES: u64 = 64 * 1024 * 1024;

/// What can be seen, kept ready to be drawn again and again.
pub struct View {
    /// A Bedrock model, which animations can move.
    model: Option<ModelDef>,
    moves: Late,
    /// All of them at once, as its entity says.
    mix: Option<Mix>,
    scripts: Scripts,
    bones: Bones,
    /// As they are at the moment it was put at.
    faces: Vec<Face>,
    /// What the faces show, by the number each says; `None` when nobody says what.
    pictures: Vec<Option<Picture>>,
    /// All of them, side by side, when there are several.
    sheet: Option<Rgba>,
    canvas: [f64; 2],
    /// Java's faces are seen from their front only: two of them may share a place.
    one_sided: bool,
    /// The cubes that are outlines, seen from their front only too: what they go around is inside.
    outlines: HashSet<usize>,
    /// What is past one side of its texture comes in by the other, as Java's creatures have it.
    wraps: bool,
    time: f64,
    /// The cubes to point out, by number.
    marked: HashSet<usize>,
    /// What those take of the canvas.
    marks: Vec<[f64; 4]>,
    middle: [f64; 3],
    /// How far from that middle one looks at, moved there by hand.
    aside: [f64; 3],
    radius: f64,
    /// What the camera was last placed for: an animation, or rest.
    framed: Option<usize>,
}

/// An animation by the name its entity gives it.
struct Moving {
    name: String,
    animation: Animation,
}

type Later = dyn Fn() -> Vec<(String, Animation)> + Send + Sync;

/// Animations that are there, or that are worked out when someone first asks for them.
#[derive(Default)]
struct Late {
    there: OnceLock<Vec<Moving>>,
    later: Option<Box<Later>>,
}

impl Late {
    fn all(&self) -> &[Moving] {
        self.there.get_or_init(|| {
            let found = self.later.as_ref().map(|f| f()).unwrap_or_default();
            let each = found.into_iter();
            each.map(|(name, animation)| Moving { name, animation })
                .collect()
        })
    }
}

/// A texture, and its frames if it moves.
struct Picture {
    image: Rgba,
    /// How tall one frame is.
    tall: u32,
    /// Which frame, and the moment it ends, in seconds.
    frames: Vec<(u32, f64)>,
    /// Some of its pixels are seen through.
    glassy: bool,
    /// Some are drawn with what is not seen through, and still let a little of what is behind in.
    hazy: bool,
}

impl Picture {
    fn still(image: Rgba) -> Picture {
        let tall = image.height;
        Picture::of(image, tall, Vec::new())
    }

    fn of(image: Rgba, tall: u32, frames: Vec<(u32, f64)>) -> Picture {
        let has = |of: std::ops::Range<u8>| {
            let mut alphas = image.pixels.iter().skip(3).step_by(4);
            alphas.any(|a| of.contains(a))
        };
        Picture {
            glassy: has(8..250),
            hazy: has(250..255),
            image,
            tall,
            frames,
        }
    }

    /// With what Java's `.mcmeta` says of it.
    fn moving(image: Rgba, meta: Option<&Json>) -> Picture {
        let Some(says) = meta.and_then(|m| m.get("animation")) else {
            return Picture::still(image);
        };
        let whole = |v: Option<&Json>| match v {
            Some(Json::Num(n)) if *n >= 1.0 && *n < 1e6 => Some(*n as u32),
            _ => None,
        };
        let (wide, tall) = (whole(says.get("width")), whole(says.get("height")));
        let tall = match (wide, tall) {
            (_, Some(tall)) => tall,
            (Some(_), None) => image.height,
            (None, None) => image.width.min(image.height),
        };
        let there = image.height / tall.max(1);
        if there < 2 {
            let tall = tall.clamp(1, image.height.max(1));
            return Picture::of(image, tall, Vec::new());
        }
        let each = whole(says.get("frametime")).unwrap_or(1);
        let mut end = 0.0;
        let mut add = |frame: u32, ticks: u32| {
            end += f64::from(ticks) / 20.0;
            (frame, end)
        };
        let frames = match says.get("frames").and_then(Json::as_array) {
            Some(all) => all
                .iter()
                .filter_map(|f| {
                    let (index, time) = match f {
                        Json::Num(n) => (*n, each),
                        _ => match f.get("index")? {
                            Json::Num(n) => (*n, whole(f.get("time")).unwrap_or(each)),
                            _ => return None,
                        },
                    };
                    (index >= 0.0 && index < f64::from(there)).then(|| add(index as u32, time))
                })
                .collect(),
            None => (0..there).map(|i| add(i, each)).collect(),
        };
        Picture::of(image, tall, frames)
    }

    /// The first line of the frame shown at a moment.
    fn top(&self, time: f64) -> u32 {
        let Some((_, all)) = self.frames.last() else {
            return 0;
        };
        let time = time.rem_euclid(*all);
        let shown = self.frames.iter().find(|(_, end)| time < *end);
        shown.map_or(0, |(i, _)| i * self.tall)
    }
}

/// From where it is looked at. For an image, `turn` and `tilt` are how far it is moved, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub turn: f64,
    pub tilt: f64,
    pub zoom: f64,
}

/// An animation of a model: what its entity calls it, what it is, and the file it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub name: String,
    pub id: String,
    pub file: String,
}

/// What moves a model: its animations, and the file of the entity that says them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Moves {
    pub all: Vec<Move>,
    pub entity: String,
}

/// What a finding or a list says can be seen: `model|file|identifier|image|cubes|animations|entity`,
/// `image|file` or `java|pack|model|game`. A file is a path, or `archive!/name`, or
/// `game!/name` for one of Bedrock's own. A model's are several, with `*` between, when it
/// takes bones from the models of others.
pub fn model_key(file: &str, geometry: &str, image: Option<&str>, cubes: &[usize]) -> String {
    let cubes: Vec<String> = cubes.iter().take(2000).map(usize::to_string).collect();
    format!(
        "model|{file}|{geometry}|{}|{}",
        image.unwrap_or_default(),
        cubes.join(",")
    )
}

/// The same, with what moves it: `file>name=id>name=id*file>...`.
pub fn moving_key(key: &str, moves: &Moves) -> String {
    let clean = |s: &str| !s.contains(['|', '*', '>', '=']);
    let mut files: Vec<(&str, String)> = Vec::new();
    for m in &moves.all {
        if !clean(&m.name) || !clean(&m.id) || m.file.contains(['|', '*', '>']) {
            continue;
        }
        let one = format!(">{}={}", m.name, m.id);
        match files.iter_mut().find(|(f, _)| *f == m.file) {
            Some((_, all)) => all.push_str(&one),
            None => files.push((&m.file, one)),
        }
    }
    let files: Vec<String> = files
        .into_iter()
        .map(|(f, all)| f.to_string() + &all)
        .collect();
    format!("{key}|{}|{}", files.join("*"), moves.entity)
}

pub fn image_key(file: &str) -> String {
    format!("image|{file}")
}

/// A Java model, by its path in a pack or a mod; `game` is the `.jar` its parents may be in.
pub fn java_key(pack: &Path, model: &str, game: Option<&Path>) -> String {
    let game = game.map(|g| g.display().to_string()).unwrap_or_default();
    format!("java|{}|{model}|{game}", pack.display())
}

/// An archive as it was when it was last opened.
struct Opened {
    path: PathBuf,
    stamp: (u64, Option<SystemTime>),
    zip: Arc<ZipArchive>,
}

/// The last two opened, a mod and the game: each model looked at is in the same ones, and reading
/// the list of what the game's has (27 000 files) takes longer than drawing it.
static ARCHIVES: Mutex<Vec<Opened>> = Mutex::new(Vec::new());

fn archive(path: &Path) -> Option<Arc<ZipArchive>> {
    let about = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let stamp = (about.len(), about.modified().ok());
    let mut all = ARCHIVES.lock().ok()?;
    if let Some(i) = all.iter().position(|o| o.path == path && o.stamp == stamp) {
        let it = all.remove(i);
        all.push(it);
    } else {
        let zip = Arc::new(ZipArchive::open(path).ok()?);
        all.retain(|o| o.path != path);
        if all.len() > 1 {
            all.remove(0);
        }
        all.push(Opened {
            path: path.to_path_buf(),
            stamp,
            zip,
        });
    }
    all.last().map(|o| o.zip.clone())
}

/// What a key says of a file: its bytes, wherever it is.
fn read(place: &str) -> Option<Vec<u8>> {
    if let Some(rel) = place.strip_prefix("game!/") {
        return crate::vanilla::files::read_one(&crate::vanilla::install_dir()?, rel);
    }
    if let Some((zip, name)) = place.split_once("!/") {
        if Path::new(zip).is_file() {
            return archive(Path::new(zip))?.read(name, MOST_BYTES).ok();
        }
    }
    crate::snapshot::read(place).ok().map(|b| b.to_vec())
}

/// How many pixels of an image can be seen; 0 if it cannot be read.
pub fn painted(place: &str) -> usize {
    let image = read(place).and_then(|b| from_bytes(&b));
    let seen = |p: &Rgba| {
        p.pixels
            .iter()
            .skip(3)
            .step_by(4)
            .filter(|a| **a > 8)
            .count()
    };
    image.as_ref().map_or(0, seen)
}

fn read_json(place: &str) -> Option<Json> {
    json::parse(
        std::str::from_utf8(&read(place)?)
            .ok()?
            .trim_start_matches('\u{feff}'),
    )
    .ok()
}

/// A folder or an archive.
enum Pack<'a> {
    Folder(&'a Path),
    Archive(Arc<ZipArchive>),
}

impl<'a> Pack<'a> {
    fn open(path: &'a str) -> Option<Pack<'a>> {
        let path = Path::new(path);
        if path.is_dir() {
            Some(Pack::Folder(path))
        } else {
            archive(path).map(Pack::Archive)
        }
    }
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        match self {
            Pack::Folder(_) if name.split('/').any(|p| p == "..") => None,
            Pack::Folder(root) => {
                crate::filesystem::read_limited(&root.join(name), MOST_BYTES).ok()
            }
            Pack::Archive(zip) => zip.read(name, MOST_BYTES).ok(),
        }
    }
}

impl View {
    /// Opens what one of the keys above says.
    pub fn open(key: &str) -> Option<View> {
        let parts: Vec<&str> = key.split('|').collect();
        let part = |i: usize| parts.get(i).copied().filter(|p| !p.is_empty());
        let file = part(1)?;
        match parts[0] {
            "image" => {
                let image = from_bytes(&read(file)?)?;
                let meta = read_json(&format!("{file}.mcmeta"));
                Some(View {
                    canvas: [f64::from(image.width), f64::from(image.height)],
                    pictures: vec![Some(Picture::moving(image, meta.as_ref()))],
                    ..View::empty()
                })
            }
            "model" => {
                let files = file.split('*').filter_map(read_json);
                let models: Vec<ModelDef> = files.flat_map(|f| parse_models(&f)).collect();
                let model = whole(&models, part(2)?)?;
                let marked = part(4)
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|n| n.parse().ok())
                    .collect();
                let image = part(3).and_then(|i| from_bytes(&read(i)?));
                let mut view = View::of(model, image, marked)?;
                let entity = part(6).and_then(read_json);
                view.scripts = entity.as_ref().map(Scripts::read).unwrap_or_default();
                let (moves, controllers) = part(5).map(moving).unwrap_or_default();
                view.moves.there = OnceLock::from(moves);
                view.mix = entity.as_ref().and_then(|e| view.mixed(e, &controllers));
                Some(view)
            }
            "java" => View::java(file, part(2)?, part(3)),
            _ => None,
        }
    }

    /// A model that is in no file; `image` is a file as a key says it. `later` gives its animations,
    /// by name, when they are first asked for: a small picture of it needs none.
    pub fn of_model(model: ModelDef, image: Option<&str>, later: Box<Later>) -> Option<View> {
        let image = image.and_then(|i| from_bytes(&read(i)?));
        let mut view = View::of(model, image, HashSet::new())?;
        view.wraps = true;
        view.moves.later = Some(later);
        Some(view)
    }

    fn empty() -> View {
        View {
            model: None,
            moves: Late::default(),
            mix: None,
            scripts: Scripts::default(),
            bones: Bones::default(),
            faces: Vec::new(),
            pictures: Vec::new(),
            sheet: None,
            canvas: [16.0; 2],
            one_sided: false,
            outlines: HashSet::new(),
            wraps: false,
            time: 0.0,
            marked: HashSet::new(),
            marks: Vec::new(),
            middle: [0.0; 3],
            aside: [0.0; 3],
            radius: 1.0,
            framed: None,
        }
    }

    fn java(pack: &str, model: &str, game: Option<&str>) -> Option<View> {
        let pack = Pack::open(pack)?;
        let game = game.and_then(Pack::open);
        let read = |name: &str| {
            pack.read(name)
                .or_else(|| game.as_ref().and_then(|g| g.read(name)))
        };
        let picture = |id: &str| {
            let path = java_model::texture_path(id)?;
            let image = from_bytes(&read(&path)?)?;
            let meta = read(&format!("{path}.mcmeta"));
            let meta = meta.and_then(|m| json::parse(&String::from_utf8_lossy(&m)).ok());
            Some(Picture::moving(image, meta.as_ref()))
        };
        let model = java_model::resolve(model, &read).ok()?;
        let (faces, textures) = model.faces(&|id| {
            let p = picture(id)?;
            p.image.crop(0, 0, p.image.width, p.tall)
        });
        let pictures: Vec<Option<Picture>> = textures
            .iter()
            .map(|t| match t.strip_prefix('#') {
                // a shape others give their textures to
                Some(_) => None,
                None => Some(picture(t).unwrap_or_else(|| Picture::still(missing()))),
            })
            .collect();
        let shown: Vec<&Picture> = pictures.iter().flatten().collect();
        let sheet = (shown.len() > 1).then(|| side_by_side(&shown));
        let mut view = View {
            pictures,
            sheet,
            faces,
            one_sided: true,
            ..View::empty()
        };
        view.place_camera().then_some(view)
    }

    /// Where the middle of its faces is, and how far they reach. False when there is nothing to see.
    fn place_camera(&mut self) -> bool {
        let Some((low, high)) = reach(&self.faces, None) else {
            return false;
        };
        self.look_at(low, high);
        true
    }

    fn look_at(&mut self, low: [f64; 3], high: [f64; 3]) {
        self.middle = [0, 1, 2].map(|i| (low[i] + high[i]) / 2.0);
        let half = [0, 1, 2].map(|i| (high[i] - low[i]) / 2.0);
        self.radius = half.iter().map(|h| h * h).sum::<f64>().sqrt().max(0.1);
    }

    /// Goes through an animation once, to see all it does where one looks from.
    fn frame(&mut self, animation: Option<usize>) {
        let Some(model) = &self.model else { return };
        let each: Vec<&Animation> = self.moves.all().iter().map(|m| &m.animation).collect();
        let all_at_once = self.mix.is_some() && animation == Some(0);
        let one = animation
            .and_then(|i| i.checked_sub(usize::from(self.mix.is_some())))
            .and_then(|i| each.get(i));
        let lasts = one.map_or(0.0, |a| a.lasts());
        let lasts = if lasts > 0.0 { lasts } else { 2.0 };
        let mut now = self.mix.as_mut().and_then(Mix::leave);
        let mut all = None;
        for i in 0..=SEEN {
            let time = lasts * f64::from(i) / f64::from(SEEN);
            let pose = match (&mut self.mix, one) {
                (Some(mix), _) if all_at_once => {
                    Some(mix.pose(time, &each, &self.scripts, &self.bones))
                }
                (_, one) => one.map(|a| a.pose(time, &self.scripts, &self.bones)),
            };
            all = reach(&posed(model, pose.as_ref()), all);
            if pose.is_none() {
                break;
            }
        }
        if let Some(mix) = &mut self.mix {
            mix.resume(now.take());
        }
        if let Some((low, high)) = all {
            self.look_at(low, high);
        }
        self.framed = animation;
    }

    fn of(model: ModelDef, picture: Option<Rgba>, marked: HashSet<usize>) -> Option<View> {
        let canvas = model
            .texture_size
            .filter(|s| s.iter().all(|v| *v > 0.0))
            .or_else(|| {
                let p = picture.as_ref()?;
                Some([f64::from(p.width), f64::from(p.height)])
            })
            .unwrap_or([64.0, 64.0]);
        let cubes = model.bones.iter().flat_map(|b| &b.cubes);
        let marks = cubes
            .enumerate()
            .filter(|(i, _)| marked.contains(i))
            .flat_map(|(_, c)| SIDES.iter().filter_map(|s| side_uv(c, *s)))
            .map(|(a, b)| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ]
            })
            .collect();
        let outlines = model.bones.iter().flat_map(|b| &b.cubes).enumerate();
        let mut view = View {
            outlines: outlines
                .filter(|(_, c)| c.outline())
                .map(|(i, _)| i)
                .collect(),
            faces: faces(&model),
            bones: animation::bones_of(&model),
            model: Some(model),
            pictures: picture
                .map(|p| Some(Picture::still(p)))
                .into_iter()
                .collect(),
            canvas,
            marked,
            marks,
            ..View::empty()
        };
        view.place_camera().then_some(view)
    }

    /// What its entity plays, when it says so.
    fn mixed(&self, entity: &Json, controllers: &[Written]) -> Option<Mix> {
        let animations = self.moves.all().iter().enumerate().map(|(i, m)| Named {
            name: &m.name,
            id: "",
            animation: Some(i),
            controller: None,
        });
        let controllers = controllers.iter().map(|(name, id, body)| Named {
            name,
            id,
            animation: None,
            controller: Some(body),
        });
        let all: Vec<Named> = animations.chain(controllers).collect();
        let mut mix = Mix::read(entity, &all)?;
        mix.learn(&self.each(), &self.scripts);
        Some(mix)
    }

    fn each(&self) -> Vec<&Animation> {
        self.moves.all().iter().map(|m| &m.animation).collect()
    }

    /// What can be said of it when all plays at once, a line each: `query.is_sneaking`, a tab and
    /// what is said now.
    pub fn asks(&self) -> String {
        let all = self.mix.as_ref().map_or(&[][..], Mix::asks);
        let lines: Vec<String> = all.iter().map(|(n, v)| format!("{n}\t{v}")).collect();
        lines.join("\n")
    }

    /// Says one of them.
    pub fn say(&mut self, name: &str, value: f64) {
        if let Some(mix) = &mut self.mix {
            mix.say(name, if value.is_finite() { value } else { 0.0 });
            // it may reach other places now
            self.framed = None;
        }
    }

    /// Its animations, a line each: its name, how many seconds it lasts (0: it never ends), `1` if
    /// it begins again, `2` for the first when it is all at once, as in the game, `1` if it is of one who walks, and what it needs to know that only the
    /// game does, with commas between.
    pub fn animations(&self) -> String {
        let all = self.mix.as_ref();
        let all = all.map(|_| format!("{}\t0\t2\t0\t", tr("As in the game")));
        let lines = self.moves.all().iter().map(|m| {
            let a = &m.animation;
            format!(
                "{}\t{}\t{}\t{}\t{}",
                m.name,
                a.lasts(),
                u8::from(a.ends == Ends::Repeats),
                u8::from(a.walks(&self.scripts)),
                a.unknown(&self.scripts).join(", ")
            )
        });
        all.into_iter().chain(lines).collect::<Vec<_>>().join("\n")
    }

    /// Do its textures move by themselves?
    pub fn flickers(&self) -> bool {
        self.pictures.iter().flatten().any(|p| p.frames.len() > 1)
    }

    /// Puts it as an animation does, `time` seconds after it began; with a number there is not, at
    /// rest. Its textures go on with the time too.
    pub fn put(&mut self, animation: Option<usize>, time: f64) {
        self.time = if time.is_finite() { time.max(0.0) } else { 0.0 };
        if self.framed != animation {
            self.frame(animation);
        }
        let Some(model) = &self.model else {
            return;
        };
        let pose = match (animation, &mut self.mix) {
            (Some(0), Some(mix)) => {
                let each: Vec<&Animation> = self.moves.all().iter().map(|m| &m.animation).collect();
                Some(mix.pose(self.time, &each, &self.scripts, &self.bones))
            }
            (Some(i), mix) => {
                let one = i.checked_sub(usize::from(mix.is_some()));
                let one = one.and_then(|i| self.moves.all().get(i));
                one.map(|m| m.animation.pose(self.time, &self.scripts, &self.bones))
            }
            (None, _) => None,
        };
        self.faces = posed(model, pose.as_ref());
    }

    /// The image it is drawn with, as it lies flat.
    fn flat(&self) -> Option<&Rgba> {
        self.sheet
            .as_ref()
            .or_else(|| self.pictures.iter().flatten().next().map(|p| &p.image))
    }

    pub fn has_model(&self) -> bool {
        !self.faces.is_empty()
    }

    pub fn has_image(&self) -> bool {
        self.flat().is_some() || !self.marks.is_empty()
    }

    /// The model in `out`, `wide` by its length, as 0xRRGGBB, over `ground`.
    pub fn draw_model(&self, camera: Camera, ground: u32, wide: usize, out: &mut [u32]) {
        let Some(tall) = height(wide, out) else {
            return;
        };
        // drawn twice as large, and each pixel the mean of four: no steps along the edges
        let (w, h) = (wide * 2, tall * 2);
        let triangles = self.triangles(camera, w, h);
        // some lines at a time, whichever core is free: what they need fits close to it
        let bands = Mutex::new(out.chunks_mut(LINES * wide).enumerate());
        let work = || {
            let mut big = Layer {
                w,
                from: 0,
                h: 0,
                color: Vec::new(),
                depth: Vec::new(),
                owner: Vec::new(),
                least: Vec::new(),
            };
            loop {
                let next = bands.lock().ok().and_then(|mut b| b.next());
                let Some((i, out)) = next else { break };
                big.clear(i * LINES * 2, out.len() / wide * 2, ground);
                for t in &triangles {
                    big.triangle(t);
                }
                for (y, row) in out.chunks_exact_mut(wide).enumerate() {
                    let two = &big.color[y * 2 * w..(y * 2 + 2) * w];
                    let (above, below) = two.split_at(w);
                    let pairs = above.as_chunks().0.iter().zip(below.as_chunks().0);
                    for (p, ([a, b], [c, d])) in row.iter_mut().zip(pairs) {
                        *p = mean([*a, *b, *c, *d]);
                    }
                }
            }
        };
        let cores = if wide * tall < 20_000 {
            1
        } else {
            crate::par::threads().clamp(1, MOST_CORES)
        };
        std::thread::scope(|s| {
            for _ in 1..cores {
                s.spawn(work);
            }
            work();
        });
    }

    /// Moves the model on its picture by so many pixels, as that camera sees it: it is turned
    /// around what is then in the middle. No farther than it can still be found.
    pub fn slide(&mut self, camera: Camera, right: f64, down: f64, w: usize, h: usize) {
        let pixel =
            self.radius / (w.min(h).max(1) as f64 / 2.0 * 0.94 * camera.zoom.clamp(0.2, 40.0));
        let (x, y) = (-right * pixel, down * pixel);
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        // from the picture's axes to the model's: the way back of `turned`
        let (st, ct) = camera.turn.to_radians().sin_cos();
        let (sp, cp) = camera.tilt.to_radians().sin_cos();
        let (y, z) = (y * cp, -y * sp);
        let by = [x * ct - z * st, y, z * ct + x * st];
        for (a, b) in self.aside.iter_mut().zip(by) {
            *a += b;
        }
        let long = self.aside.iter().map(|v| v * v).sum::<f64>().sqrt();
        let most = self.radius * 1.5;
        if long > most {
            self.aside = self.aside.map(|v| v * most / long);
        }
    }

    /// Its middle is in the middle again.
    pub fn center(&mut self) {
        self.aside = [0.0; 3];
    }

    /// Its faces as they are seen on a picture of `w` by `h`: what is seen through comes after what
    /// is not.
    fn triangles(&self, camera: Camera, w: usize, h: usize) -> Vec<Triangle<'_>> {
        let zoom = camera.zoom.clamp(0.2, 40.0);
        let (st, ct) = camera.turn.to_radians().sin_cos();
        let (sp, cp) = camera.tilt.to_radians().sin_cos();
        let far = self.radius * 4.0;
        let lens = w.min(h) as f64 / 2.0 * far / self.radius * 0.94 * zoom;
        let turned = |p: [f64; 3]| {
            let [x, y, z] = [0, 1, 2].map(|i| p[i] - self.middle[i] - self.aside[i]);
            let (x, z) = (x * ct + z * st, z * ct - x * st);
            [x, y * cp - z * sp, y * sp + z * cp]
        };
        let mut out = Vec::with_capacity(self.faces.len() * 2);
        let mut seen_through = Vec::new();
        for face in &self.faces {
            let at = face.corners.map(turned);
            // behind who looks
            if at.iter().any(|p| far - p[2] < self.radius * 0.05) {
                continue;
            }
            let side = |a: [f64; 3], b: [f64; 3]| [0, 1, 2].map(|i| b[i] - a[i]);
            let n = cross(side(at[0], at[3]), side(at[0], at[1]));
            let long = n.iter().map(|v| v * v).sum::<f64>().sqrt();
            // its front looks away from here
            if (self.one_sided || self.outlines.contains(&face.cube))
                && n[0] * -at[0][0] + n[1] * -at[0][1] + n[2] * (far - at[0][2]) <= 0.0
            {
                continue;
            }
            // lit from above, a little from the left, and from where one looks
            let light = if long > 0.0 {
                (n[0] * -0.25 + n[1] * 0.75 + n[2] * 0.6).abs() / long
            } else {
                1.0
            };
            let marked = self.marked.contains(&face.cube);
            let picture = self.pictures.get(face.picture).and_then(Option::as_ref);
            let paint = Paint {
                picture,
                top: picture.map_or(0, |p| p.top(self.time)),
                canvas: self.canvas,
                wraps: self.wraps,
                light: ((0.45 + 0.55 * light.min(1.0)) * 256.0) as u32,
                marked,
                faded: !marked && !self.marked.is_empty(),
                through: false,
            };
            let corner = |i: usize| {
                let near = 1.0 / (far - at[i][2]);
                Corner {
                    x: w as f64 / 2.0 + at[i][0] * lens * near,
                    y: h as f64 / 2.0 - at[i][1] * lens * near,
                    near,
                    u: face.uv[i][0] * near,
                    v: face.uv[i][1] * near,
                }
            };
            let c = [corner(0), corner(1), corner(2), corner(3)];
            for corners in [[c[0], c[1], c[2]], [c[0], c[2], c[3]]] {
                let order = out.len() as u32;
                out.push(Triangle {
                    corners,
                    paint,
                    order,
                });
                if !marked && !picture.is_some_and(|p| p.glassy) {
                    continue;
                }
                let through = Paint {
                    through: true,
                    ..paint
                };
                seen_through.push(Triangle {
                    corners,
                    paint: through,
                    order: 0,
                });
            }
        }
        for (i, t) in seen_through.iter_mut().enumerate() {
            t.order = (out.len() + i) as u32;
        }
        // The nearest first, and most of what is behind is passed over. What covers all under it
        // gives the same picture in any order, as `order` says who is there of two as near; what
        // lets something in does not, and is left as it was.
        let mixes = self.pictures.iter().flatten().any(|p| p.hazy);
        let number = |t: &Triangle| t.corners.iter().all(|c| (c.x + c.y + c.near).is_finite());
        if !mixes && out.iter().all(number) {
            let near = |t: &Triangle| t.corners.iter().map(|c| c.near).sum::<f64>();
            out.sort_by(|a, b| near(b).total_cmp(&near(a)));
        }
        out.append(&mut seen_through);
        out
    }

    /// The image in `out`, each of its pixels a square, with what the marked cubes take of it.
    pub fn draw_image(&self, camera: Camera, ground: u32, wide: usize, out: &mut [u32]) {
        let Some(tall) = height(wide, out) else {
            return;
        };
        out.fill(ground);
        // with no image known, where it would be
        let flat = self.flat();
        let size = match flat {
            Some(p) => [f64::from(p.width), f64::from(p.height)],
            None => self.canvas,
        };
        let unit = [size[0] / self.canvas[0], size[1] / self.canvas[1]];
        let marks: Vec<[f64; 4]> = self
            .marks
            .iter()
            .map(|m| {
                [
                    m[0] * unit[0],
                    m[1] * unit[1],
                    m[2] * unit[0],
                    m[3] * unit[1],
                ]
            })
            .collect();
        // what a cube takes from outside the image is shown outside it
        let (mut low, mut high) = ([0.0, 0.0], size);
        for m in &marks {
            for i in 0..2 {
                low[i] = f64::min(low[i], m[i]).max(-size[i] * 2.0);
                high[i] = f64::max(high[i], m[i + 2]).min(size[i] * 3.0);
            }
        }
        let room = [wide as f64, tall as f64];
        let fit = (0..2)
            .map(|i| room[i] * 0.92 / (high[i] - low[i]))
            .fold(f64::MAX, f64::min);
        let mut scale = fit * camera.zoom.clamp(0.2, 200.0);
        if scale >= 2.0 {
            scale = scale.floor(); // every pixel the same size
        }
        let move_ = [camera.turn, camera.tilt];
        let from =
            [0, 1].map(|i| (room[i] / 2.0 + move_[i] - (low[i] + high[i]) / 2.0 * scale).round());
        let to_image = |p: usize, i: usize| (p as f64 + 0.5 - from[i]) / scale;
        for (y, row) in out.chunks_exact_mut(wide).enumerate() {
            let v = to_image(y, 1);
            if v < 0.0 || v >= size[1] {
                continue;
            }
            for (x, p) in row.iter_mut().enumerate() {
                let u = to_image(x, 0);
                if u < 0.0 || u >= size[0] {
                    continue;
                }
                let color = match flat {
                    Some(p) if scale >= 1.0 => p.pixel(u as u32, v as u32),
                    Some(p) => area(p, u, v, 1.0 / scale),
                    None => [0; 4],
                };
                // under what is transparent, squares of two greys
                let square = if (x / 8 + y / 8).is_multiple_of(2) {
                    0x9a9a9a
                } else {
                    0xc4c4c4
                };
                *p = mix(square, rgb(color), u32::from(color[3]));
            }
        }
        for m in &marks {
            let edge = |v: f64, i: usize| (v * scale + from[i]).round() as i64;
            let (x0, y0, x1, y1) = (edge(m[0], 0), edge(m[1], 1), edge(m[2], 0), edge(m[3], 1));
            let mut dot = |x: i64, y: i64| {
                if x >= 0 && y >= 0 && (x as usize) < wide && (y as usize) < tall {
                    out[y as usize * wide + x as usize] = MARK;
                }
            };
            for x in x0.max(0)..=x1.min(wide as i64) {
                for y in [y0, y0 + 1, y1 - 1, y1] {
                    dot(x, y);
                }
            }
            for y in y0.max(0)..=y1.min(tall as i64) {
                for x in [x0, x0 + 1, x1 - 1, x1] {
                    dot(x, y);
                }
            }
        }
    }
}

/// How many moments of an animation are looked at to place the camera.
const SEEN: u32 = 24;

/// The lowest and the highest corner of some faces, and of what was before them; `None` when there
/// are none, or they are out of reason.
fn reach(faces: &[Face], so_far: Option<([f64; 3], [f64; 3])>) -> Option<([f64; 3], [f64; 3])> {
    let (mut low, mut high) = so_far.unwrap_or(([f64::MAX; 3], [f64::MIN; 3]));
    for p in faces.iter().flat_map(|f| &f.corners) {
        for i in 0..3 {
            low[i] = low[i].min(p[i]);
            high[i] = high[i].max(p[i]);
        }
    }
    let fine = low.iter().chain(&high).all(|v| v.abs() < 1e6);
    if fine {
        Some((low, high))
    } else {
        so_far
    }
}

const MARK: u32 = 0x00ff_3b5c;
/// Cores that draw one picture: with more, starting them costs what they save.
const MOST_CORES: usize = 8;
/// Lines of a picture drawn at a time.
const LINES: usize = 16;

/// A controller: its name, what it is, and its body.
type Written = (String, String, Json);

/// The animations of a key, and the controllers.
fn moving(part: &str) -> (Vec<Moving>, Vec<Written>) {
    let (mut out, mut controllers) = (Vec::new(), Vec::new());
    for file in part.split('*') {
        let mut parts = file.split('>');
        let Some(root) = parts.next().and_then(read_json) else {
            continue;
        };
        for (name, id) in parts.filter_map(|p| p.split_once('=')) {
            if let Some(animation) = animation::find(&root, id) {
                out.push(Moving {
                    name: name.to_string(),
                    animation,
                });
                continue;
            }
            let all = root.get("animation_controllers").and_then(Json::as_object);
            let one = all.and_then(|a| a.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)));
            controllers.extend(one.map(|(_, b)| (name.to_string(), id.to_string(), b.clone())));
        }
    }
    out.sort_by_cached_key(|m: &Moving| m.name.to_lowercase());
    (out, controllers)
}

/// What Java shows where a texture is not there.
fn missing() -> Rgba {
    let mut p = Rgba::new(2, 2);
    for (i, pixel) in p.pixels.as_chunks_mut().0.iter_mut().enumerate() {
        let on = matches!(i, 0 | 3);
        *pixel = if on {
            [0xf8, 0, 0xf8, 255]
        } else {
            [0, 0, 0, 255]
        };
    }
    p
}

fn side_by_side(all: &[&Picture]) -> Rgba {
    let gap = 2;
    let wide = all.iter().map(|p| p.image.width + gap).sum::<u32>() - gap;
    let tall = all.iter().map(|p| p.image.height).max().unwrap_or(1);
    let mut out = Rgba::new(wide, tall);
    let mut x = 0;
    for p in all {
        out.paste(&p.image, x, 0);
        x += p.image.width + gap;
    }
    out
}

/// A model with the bones it inherits, which the old format writes in another: those of its own win.
pub fn whole(models: &[ModelDef], identifier: &str) -> Option<ModelDef> {
    let find = |id: &str| {
        models
            .iter()
            .find(|m| m.identifier.eq_ignore_ascii_case(id))
    };
    let mut out = find(identifier)?.clone();
    let mut parent = out.parent.clone();
    for _ in 0..32 {
        let Some(m) = parent.as_deref().and_then(find) else {
            break;
        };
        for bone in &m.bones {
            let own = out
                .bones
                .iter_mut()
                .find(|b| b.name.eq_ignore_ascii_case(&bone.name));
            match own {
                None => out.bones.push(bone.clone()),
                // one that says no cubes has those it inherits, as large as it says: an armour's
                Some(own) if own.cubes.is_empty() => {
                    let (name, inflate) = (own.name.clone(), own.inflate.or(bone.inflate));
                    *own = bone.clone();
                    (own.name, own.inflate) = (name, inflate);
                    for cube in &mut own.cubes {
                        cube.inflate = inflate.unwrap_or(cube.inflate);
                    }
                }
                Some(_) => {}
            }
        }
        out.texture_size = out.texture_size.or(m.texture_size);
        parent.clone_from(&m.parent);
    }
    Some(out)
}

fn height(wide: usize, out: &[u32]) -> Option<usize> {
    let tall = out.len().checked_div(wide)?;
    (wide <= MOST_SIDE && tall > 0 && tall <= MOST_SIDE && tall * wide == out.len()).then_some(tall)
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn rgb(c: [u8; 4]) -> u32 {
    u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])
}

/// `over` on `under`, as opaque as `alpha` of 255.
fn mix(under: u32, over: u32, alpha: u32) -> u32 {
    let one = |s: u32| {
        let (a, b) = (under >> s & 255, over >> s & 255);
        ((a * (255 - alpha) + b * alpha + 127) / 255) << s
    };
    one(16) | one(8) | one(0)
}

fn mean(p: [u32; 4]) -> u32 {
    let one = |s: u32| ((p.iter().map(|c| c >> s & 255).sum::<u32>() + 2) / 4) << s;
    one(16) | one(8) | one(0)
}

/// The mean of the pixels around a place, for an image drawn smaller than it is.
fn area(p: &Rgba, u: f64, v: f64, wide: f64) -> [u8; 4] {
    let (mut sum, mut alpha, mut count) = ([0u32; 3], 0u32, 0u32);
    for j in 0..3 {
        for i in 0..3 {
            let x = (u + (f64::from(i) - 1.0) * wide / 3.0).clamp(0.0, f64::from(p.width - 1));
            let y = (v + (f64::from(j) - 1.0) * wide / 3.0).clamp(0.0, f64::from(p.height - 1));
            let c = p.pixel(x as u32, y as u32);
            for k in 0..3 {
                sum[k] += u32::from(c[k]) * u32::from(c[3]);
            }
            alpha += u32::from(c[3]);
            count += 1;
        }
    }
    let of = |s: u32| s.checked_div(alpha).unwrap_or(0) as u8;
    [of(sum[0]), of(sum[1]), of(sum[2]), (alpha / count) as u8]
}

#[derive(Clone, Copy)]
struct Corner {
    x: f64,
    y: f64,
    /// One over how far it is: what is linear on the screen.
    near: f64,
    u: f64,
    v: f64,
}

struct Triangle<'a> {
    corners: [Corner; 3],
    paint: Paint<'a>,
    /// Its place among all, as the model has them: of two as near, the first is seen.
    order: u32,
}

#[derive(Clone, Copy)]
struct Paint<'a> {
    picture: Option<&'a Picture>,
    /// The first line of the frame it shows.
    top: u32,
    canvas: [f64; 2],
    wraps: bool,
    /// Of 256.
    light: u32,
    marked: bool,
    faded: bool,
    through: bool,
}

impl Paint<'_> {
    /// The colour at a place of the canvas and how opaque; `None` where nothing is.
    fn at(&self, u: f64, v: f64) -> Option<(u32, u32)> {
        let (color, alpha) = match self.picture {
            None => (0x00b9_b4c8, 255),
            Some(p) => {
                let (wide, tall) = (f64::from(p.image.width), f64::from(p.tall));
                let mut x = (u / self.canvas[0] * wide).floor();
                let mut y = (v / self.canvas[1] * tall).floor();
                if self.wraps {
                    (x, y) = (x.rem_euclid(wide), y.rem_euclid(tall));
                }
                if x < 0.0 || y < 0.0 || x >= wide || y >= tall {
                    // outside the image: the colours the game has for what is missing
                    let odd = (u.floor() as i64 + v.floor() as i64) & 1 == 1;
                    (if odd { 0x0000_0000 } else { 0x00f8_00f8 }, 255)
                } else {
                    let c = p.image.pixel(x as u32, y as u32 + self.top);
                    (rgb(c), u32::from(c[3]))
                }
            }
        };
        // a marked cube with nothing painted is still shown, faintly
        let alpha = if self.marked { alpha.max(110) } else { alpha };
        if alpha < 8 || (alpha < 250) != self.through {
            return None;
        }
        let lit = |s: u32| (((color >> s & 255) * self.light) >> 8) << s;
        let mut color = lit(16) | lit(8) | lit(0);
        if self.marked {
            color = mix(color, MARK, 120);
        } else if self.faded {
            let grey =
                (color >> 16 & 255) * 3 / 10 + (color >> 8 & 255) * 6 / 10 + (color & 255) / 10;
            color = mix(color, grey << 16 | grey << 8 | grey, 170);
        }
        Some((color, alpha))
    }
}

/// Some lines of a picture.
struct Layer {
    w: usize,
    /// The first of them.
    from: usize,
    h: usize,
    color: Vec<u32>,
    depth: Vec<f32>,
    /// The `order` of what is drawn there.
    owner: Vec<u32>,
    /// Of each piece of `PIECE` pixels of a line, no more than the least of their depths: what is
    /// drawn only adds depth, so it stays true while it is not brought up to date.
    least: Vec<f32>,
}

/// Pixels of a line that a triangle can pass over at once, when all of them are in front of it.
const PIECE: usize = 16;

impl Layer {
    /// Other lines, with nothing on them.
    fn clear(&mut self, from: usize, h: usize, ground: u32) {
        (self.from, self.h) = (from, h);
        self.color.clear();
        self.color.resize(self.w * h, ground);
        self.depth.clear();
        self.depth.resize(self.w * h, 0.0);
        // nothing is before what is on the ground
        self.owner.clear();
        self.owner.resize(self.w * h, 0);
        self.least.clear();
        self.least.resize(self.w.div_ceil(PIECE) * h, 0.0);
    }

    fn triangle(&mut self, t: &Triangle) {
        let [a, b, c] = &t.corners;
        let whole = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
        if whole.abs() < 1e-9 || !whole.is_finite() {
            return;
        }
        let edge = |v: f64, most: usize| v.clamp(0.0, most as f64) as usize;
        let (x0, x1) = (a.x.min(b.x).min(c.x), a.x.max(b.x).max(c.x));
        let (y0, y1) = (a.y.min(b.y).min(c.y), a.y.max(b.y).max(c.y));
        let top = self.from as f64;
        // how the share of each corner goes along a line
        let (dq, dr) = ((c.y - a.y) / whole, (a.y - b.y) / whole);
        for y in edge(y0.floor() - top, self.h)..edge(y1.ceil() - top, self.h) {
            let py = y as f64 + top + 0.5;
            let q0 = (-(c.x - a.x) * (py - a.y) - a.x * (c.y - a.y)) / whole;
            let r0 = ((b.x - a.x) * (py - a.y) + a.x * (b.y - a.y)) / whole;
            // where the line is inside: q, r and what is left over 0
            let (mut from, mut to) = (x0.floor(), x1.ceil());
            for (at, step) in [(q0, dq), (r0, dr), (1.0 - q0 - r0, -dq - dr)] {
                if step > 0.0 {
                    from = from.max(-at / step - 1.5);
                } else if step < 0.0 {
                    to = to.min(-at / step + 1.5);
                } else if at < 0.0 {
                    to = from;
                }
            }
            let (start, end) = (edge(from, self.w), edge(to, self.w));
            if end <= start {
                continue;
            }
            // The nearest the triangle comes on a piece of the line is at one of its ends, as near goes
            // in a straight line, and a little more for how it is rounded. A piece whose every pixel
            // is nearer already is passed over: none of them would be drawn.
            let near_at = |x: usize| {
                let px = x as f64 + 0.5;
                let (q, r) = (q0 + dq * px, r0 + dr * px);
                a.near * (1.0 - q - r) + b.near * q + c.near * r
            };
            let slack = (a.near.abs() + b.near.abs() + c.near.abs()) * 1e-9;
            let pieces = self.w.div_ceil(PIECE);
            for piece in start / PIECE..=(end - 1) / PIECE {
                let (lo, hi) = (start.max(piece * PIECE), end.min(piece * PIECE + PIECE));
                let (first, last) = (near_at(lo), near_at(hi - 1));
                let sure = (first + last + slack).is_finite();
                if sure && ((first.max(last) + slack) as f32) < self.least[y * pieces + piece] {
                    continue;
                }
                self.pixels(t, y, lo..hi, (q0, dq, r0, dr));
                // what is in front now: a depth that is not a number is never passed over
                let line = &self.depth[y * self.w..(y + 1) * self.w];
                let here = &line[piece * PIECE..(piece * PIECE + PIECE).min(self.w)];
                self.least[y * pieces + piece] = here.iter().fold(f32::INFINITY, |least, d| {
                    if d.is_nan() || least == f32::NEG_INFINITY {
                        f32::NEG_INFINITY
                    } else {
                        least.min(*d)
                    }
                });
            }
        }
    }

    /// Some pixels of a line of a triangle, four at a time: each pixel of a line of a triangle is on
    /// its own, and the same steps on four at once are vectors, the very same numbers as one by one.
    fn pixels(
        &mut self,
        t: &Triangle,
        y: usize,
        xs: std::ops::Range<usize>,
        (q0, dq, r0, dr): (f64, f64, f64, f64),
    ) {
        let [a, b, c] = &t.corners;
        let end = xs.end;
        for x in xs.step_by(4) {
            let (mut q, mut r, mut p, mut near) = ([0.0f64; 4], [0.0; 4], [0.0; 4], [0.0; 4]);
            for k in 0..4 {
                let px = (x + k) as f64 + 0.5;
                (q[k], r[k]) = (q0 + dq * px, r0 + dr * px);
                p[k] = 1.0 - q[k] - r[k];
                near[k] = a.near * p[k] + b.near * q[k] + c.near * r[k];
            }
            for k in 0..4.min(end - x) {
                let (p, q, r, near) = (p[k], q[k], r[k], near[k]);
                if p < 0.0 || q < 0.0 || r < 0.0 {
                    continue;
                }
                let at = y * self.w + x + k;
                let (there, here) = (self.depth[at], near as f32);
                if here < there || here == there && t.order >= self.owner[at] {
                    continue;
                }
                let u = (a.u * p + b.u * q + c.u * r) / near;
                let v = (a.v * p + b.v * q + c.v * r) / near;
                if let Some((color, alpha)) = t.paint.at(u, v) {
                    self.color[at] = mix(self.color[at], color, alpha);
                    self.depth[at] = here;
                    self.owner[at] = t.order;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: u32 = 0x0010_2030;
    const FRONT: Camera = Camera {
        turn: 180.0,
        tilt: 0.0,
        zoom: 1.0,
    };

    fn model() -> ModelDef {
        let text = r#"{"minecraft:geometry": [{"description": {"identifier": "geometry.a",
            "texture_width": 16, "texture_height": 16}, "bones": [{"name": "b", "cubes": [
            {"origin": [-2, 0, -2], "size": [4, 4, 4], "uv": [0, 0]}]}]}]}"#;
        parse_models(&json::parse(text).unwrap()).remove(0)
    }

    /// Its front half red and half green, from left to right; the rest blue.
    fn picture() -> Rgba {
        let mut p = Rgba::new(16, 16);
        for y in 0..16 {
            for x in 0..16 {
                let front = (4..8).contains(&x) && (4..8).contains(&y);
                let c = match (front, x < 6) {
                    (true, true) => [255, 0, 0, 255],
                    (true, false) => [0, 255, 0, 255],
                    _ => [0, 0, 255, 255],
                };
                let i = (y * 16 + x) * 4;
                p.pixels[i..i + 4].copy_from_slice(&c);
            }
        }
        p
    }

    /// What is passed over and the order things are drawn in change no pixel: cubes one inside another,
    /// with faces in the same place, as one after another with each pixel tried would draw them.
    #[test]
    fn nearest_first_is_the_same_picture() {
        let mut x = 11u32;
        let mut next = |most: u32| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 16) % most
        };
        let cubes: Vec<String> = (0..24)
            .map(|_| {
                let (o, s) = ([0; 3].map(|_| next(5)), [0; 3].map(|_| next(4) + 1));
                let uv = [next(12), next(12)];
                format!(r#"{{"origin": {o:?}, "size": {s:?}, "uv": {uv:?}}}"#)
            })
            .collect();
        let text = format!(
            r#"{{"minecraft:geometry": [{{"description": {{"identifier": "geometry.a",
            "texture_width": 16, "texture_height": 16}}, "bones": [{{"name": "b", "cubes": [{}]}}]}}]}}"#,
            cubes.join(",")
        );
        let model = parse_models(&json::parse(&text).unwrap()).remove(0);
        // all or nothing, some seen through, and some that let a little in
        for alphas in [[255, 255, 0], [255, 120, 30], [255, 252, 0]] {
            let mut image = Rgba::new(16, 16);
            for p in image.pixels.as_chunks_mut::<4>().0 {
                let c = [next(256), next(256), next(256)].map(|c| c as u8);
                p.copy_from_slice(&[c[0], c[1], c[2], alphas[next(3) as usize]]);
            }
            for marked in [HashSet::new(), HashSet::from([1, 7])] {
                let view = View::of(model.clone(), Some(image.clone()), marked).unwrap();
                for i in 0..8 {
                    let camera = Camera {
                        turn: f64::from(i) * 45.0,
                        tilt: f64::from(i * 20) - 60.0,
                        zoom: 1.0 + f64::from(i),
                    };
                    let (w, h) = (118, 90);
                    let mut triangles = view.triangles(camera, w, h);
                    let mut layer = Layer {
                        w,
                        from: 0,
                        h: 0,
                        color: Vec::new(),
                        depth: Vec::new(),
                        owner: Vec::new(),
                        least: Vec::new(),
                    };
                    layer.clear(0, h, GROUND);
                    triangles.iter().for_each(|t| layer.triangle(t));
                    triangles.sort_by_key(|t| t.order);
                    assert!(layer.color == plainly(&triangles, w, h), "{alphas:?}, {i}");
                }
            }
        }
    }

    /// Triangles one after another, each pixel tried, with nothing passed over.
    fn plainly(triangles: &[Triangle], w: usize, h: usize) -> Vec<u32> {
        let (mut color, mut depth) = (vec![GROUND; w * h], vec![0f32; w * h]);
        for t in triangles {
            let [a, b, c] = &t.corners;
            let whole = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
            if whole.abs() < 1e-9 {
                continue;
            }
            let (dq, dr) = ((c.y - a.y) / whole, (a.y - b.y) / whole);
            for at in 0..w * h {
                let (px, py) = ((at % w) as f64 + 0.5, (at / w) as f64 + 0.5);
                let q0 = (-(c.x - a.x) * (py - a.y) - a.x * (c.y - a.y)) / whole;
                let r0 = ((b.x - a.x) * (py - a.y) + a.x * (b.y - a.y)) / whole;
                let (q, r) = (q0 + dq * px, r0 + dr * px);
                let p = 1.0 - q - r;
                let near = a.near * p + b.near * q + c.near * r;
                if p < 0.0 || q < 0.0 || r < 0.0 || near as f32 <= depth[at] {
                    continue;
                }
                let u = (a.u * p + b.u * q + c.u * r) / near;
                let v = (a.v * p + b.v * q + c.v * r) / near;
                if let Some((over, alpha)) = t.paint.at(u, v) {
                    color[at] = mix(color[at], over, alpha);
                    depth[at] = near as f32;
                }
            }
        }
        color
    }

    /// The front of an entity, seen from the front, is as its texture is drawn: not mirrored.
    #[test]
    fn the_front_is_seen_as_it_is_painted() {
        let view = View::of(model(), Some(picture()), HashSet::new()).unwrap();
        let mut out = vec![0; 100 * 80];
        view.draw_model(FRONT, GROUND, 100, &mut out);
        let at = |x: usize, y: usize| out[y * 100 + x];
        assert_eq!(at(1, 1), GROUND);
        let (left, right) = (at(42, 40), at(58, 40));
        assert!(left >> 16 > 90 && left & 0xffff == 0, "{left:06x}");
        assert!(
            right >> 8 & 255 > 90 && right & 0xff_00ff == 0,
            "{right:06x}"
        );
    }

    #[test]
    fn a_marked_cube_stands_out_and_an_image_shows_what_it_takes() {
        let view = View::of(model(), Some(picture()), HashSet::from([0])).unwrap();
        let mut plain = vec![0; 64 * 64];
        let mut marked = plain.clone();
        View::of(model(), Some(picture()), HashSet::new())
            .unwrap()
            .draw_model(FRONT, GROUND, 64, &mut plain);
        view.draw_model(FRONT, GROUND, 64, &mut marked);
        assert_ne!(plain, marked);
        let still = Camera {
            turn: 0.0,
            tilt: 0.0,
            zoom: 1.0,
        };
        view.draw_image(still, GROUND, 64, &mut marked);
        assert!(marked.contains(&MARK));
    }

    /// The game's armour: a humanoid's bones, larger.
    /// What was in the middle goes where it was moved to, from wherever it is looked at; what is
    /// nearer, a little farther, as anything seen from close.
    #[test]
    fn a_model_is_moved_by_the_pixels_asked_for() {
        let middle_of = |view: &View, camera: Camera| {
            let mut out = vec![GROUND; 200 * 200];
            view.draw_model(camera, GROUND, 200, &mut out);
            let seen = out.iter().enumerate().filter(|(_, p)| **p != GROUND);
            let (n, x, y) = seen.fold((0.0, 0.0, 0.0), |(n, x, y), (i, _)| {
                (n + 1.0, x + (i % 200) as f64, y + (i / 200) as f64)
            });
            (x / n, y / n)
        };
        for (turn, tilt) in [(0.0, 0.0), (215.0, 18.0), (90.0, -60.0), (10.0, 90.0)] {
            let camera = Camera {
                turn,
                tilt,
                zoom: 0.4,
            };
            let mut view = View::of(model(), Some(picture()), HashSet::new()).unwrap();
            let before = middle_of(&view, camera);
            view.slide(camera, 30.0, -20.0, 200, 200);
            let after = middle_of(&view, camera);
            let off = (after.0 - before.0 - 30.0, after.1 - before.1 + 20.0);
            assert!(
                off.0.abs() < 6.0 && off.1.abs() < 6.0,
                "{turn} {tilt}: {off:?}"
            );
            view.center();
            assert_eq!(middle_of(&view, camera), before);
            view.slide(camera, f64::NAN, 1e300, 0, 0);
            assert!(view.aside.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn a_bone_with_no_cubes_has_those_it_inherits() {
        let text = r#"{"geometry.man": {"bones": [{"name": "head", "pivot": [0, 24, 0], "cubes": [
            {"origin": [-4, 24, -4], "size": [8, 8, 8], "uv": [0, 0]}]}]},
            "geometry.helmet:geometry.man": {"bones": [{"name": "Head", "inflate": 1.5}]}}"#;
        let models = parse_models(&json::parse(text).unwrap());
        let helmet = whole(&models, "geometry.helmet").unwrap();
        assert_eq!(helmet.bones.len(), 1);
        assert_eq!(helmet.bones[0].pivot, [0.0, 24.0, 0.0]);
        assert_eq!(helmet.bones[0].cubes[0].inflate, 1.5);
    }

    /// A folder of its own, gone when the test ends.
    struct Folder(std::path::PathBuf);
    impl Folder {
        fn new(name: &str, files: &[(&str, &[u8])]) -> Folder {
            let dir =
                std::env::temp_dir().join(format!("kebitx-view-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for (path, bytes) in files {
                let path = dir.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, bytes).unwrap();
            }
            Folder(dir)
        }
        fn at(&self, name: &str) -> String {
            self.0.join(name).display().to_string()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_animation_moves_what_is_drawn_and_rest_puts_it_back() {
        let f = Folder::new(
            "anim",
            &[
                ("m.json", br#"{"minecraft:geometry": [{"description": {"identifier": "geometry.a"},
                    "bones": [{"name": "b", "cubes": [{"origin": [-2, 0, -2], "size": [4, 4, 4], "uv": [0, 0]}]}]}]}"#),
                ("a.json", br#"{"animations": {"animation.a.up": {"loop": true, "animation_length": 1,
                    "bones": {"B": {"position": {"0.0": [0, 0, 0], "0.5": [0, 4, 0]}}}},
                    "animation.a.walk": {"bones": {"b": {"rotation": ["q.modified_distance_moved", "q.is_angry", 0]}}}}}"#),
            ],
        );
        let one = |name: &str, id: &str| Move {
            name: name.into(),
            id: id.into(),
            file: f.at("a.json"),
        };
        let moves = Moves {
            all: vec![
                one("walk", "animation.a.walk"),
                one("up", "Animation.A.up"),
                one("x", "gone"),
            ],
            entity: String::new(),
        };
        let key = moving_key(&model_key(&f.at("m.json"), "geometry.a", None, &[]), &moves);
        let mut view = View::open(&key).unwrap();
        assert_eq!(
            view.animations(),
            "up\t1\t1\t0\t\nwalk\t0\t0\t1\tquery.is_angry"
        );
        let drawn = |view: &View| {
            let mut out = vec![0; 64 * 64];
            view.draw_model(FRONT, GROUND, 64, &mut out);
            out
        };
        let rest = drawn(&view);
        view.put(Some(0), 0.5);
        let up = drawn(&view);
        assert_ne!(rest, up);
        view.put(Some(0), 1.5);
        assert_eq!(drawn(&view), up, "it begins again");
        view.put(None, 0.0);
        assert_eq!(drawn(&view), rest);
        view.put(Some(9), f64::NAN);
        assert_eq!(drawn(&view), rest);
    }

    #[test]
    fn a_java_model_is_drawn_with_its_textures_and_their_frames() {
        // two frames, red and green, and a texture that is not there
        let mut strip = Rgba::new(4, 8);
        for (i, p) in strip.pixels.as_chunks_mut().0.iter_mut().enumerate() {
            *p = if i < 16 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
        }
        let strip = crate::codec::png::encode(&strip);
        let f = Folder::new(
            "java",
            &[
                (
                    "assets/a/models/block/x.json",
                    br##"{"textures": {"all": "a:block/x", "no": "a:gone"},
                    "elements": [{"from": [0, 0, 0], "to": [16, 16, 16], "faces": {
                        "north": {"texture": "#all"}, "south": {"texture": "#no"}}}]}"##,
                ),
                ("assets/a/textures/block/x.png", &strip),
                (
                    "assets/a/textures/block/x.png.mcmeta",
                    br#"{"animation": {"frametime": 10}}"#,
                ),
            ],
        );
        let key = java_key(&f.0, "assets/a/models/block/x.json", None);
        let mut view = View::open(&key).unwrap();
        assert!(view.has_model() && view.has_image() && view.flickers());
        let middle = |view: &View, turn: f64| {
            let mut out = vec![0; 64 * 64];
            view.draw_model(Camera { turn, ..FRONT }, GROUND, 64, &mut out);
            out[32 * 64 + 20]
        };
        let red = middle(&view, 180.0);
        assert!(red >> 16 > 90 && red & 0xffff == 0, "{red:06x}");
        view.put(None, 0.6);
        let green = middle(&view, 180.0);
        assert!(
            green >> 8 & 255 > 90 && green & 0xff_00ff == 0,
            "{green:06x}"
        );
        // the other side: what is missing, and not the back of this one
        let back = middle(&view, 0.0);
        assert!(
            back >> 8 & 255 == 0 && (back == 0 || back >> 16 & 255 == back & 255),
            "{back:06x}"
        );
    }

    #[test]
    fn what_cannot_be_seen_is_refused_and_odd_sizes_do_nothing() {
        for key in [
            "",
            "image|nowhere.png",
            "model|nowhere.json|a||",
            "other|x",
            "java|nowhere|a",
            "image|game!/../x.png",
        ] {
            assert!(View::open(key).is_none(), "{key}");
        }
        let view = View::of(model(), None, HashSet::new()).unwrap();
        for (wide, len) in [(0, 0), (0, 10), (7, 10), (5000, 5000)] {
            view.draw_model(FRONT, GROUND, wide, &mut vec![0; len]);
        }
        // from inside, and with no texture
        let near = Camera {
            zoom: 1e9,
            turn: f64::NAN,
            ..FRONT
        };
        view.draw_model(near, GROUND, 8, &mut [0; 64]);
    }
}

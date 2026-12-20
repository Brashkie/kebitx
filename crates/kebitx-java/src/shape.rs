//! Java's creatures: their models and what moves them are written in code, the game's
//! (`LayerDefinitions`) or a mod's, and are taken by running that code (see `vm`).
//!
//! What comes out is said as a Bedrock model, whose rules are the same but for where Y begins: 24
//! over the ground and down in Java, the ground and up in Bedrock. The game's own code for a part
//! (`ModelPart`, `Cube`) was read to make sure: angles in the order Z, Y, X, the same unfolding of a
//! box, the faces of one side called by the other's name, as X runs the other way.
//!
//! Since 26.1 the game's code has its names. What was built for a version that has not is not read.

use crate::class;
use crate::vm::{Machine, V};
use kebitx_core::animation::{Animation, Does, Frames};
use kebitx_core::i18n::tr;
use kebitx_core::mesh::{side_uv, Side, SIDES};
use kebitx_core::parser::model::{Bone, Cube, CubeUv, FaceUv, ModelDef};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const LAYER: &str = "net/minecraft/client/model/geom/builders/LayerDefinition";
const LAYERS: &str = "net/minecraft/client/model/geom/LayerDefinitions";
/// The file only the game has.
pub const IS_GAME: &str = "net/minecraft/client/model/geom/LayerDefinitions.class";
const NAMES: &str = "net/minecraft/client/model/geom/ModelLayers";
const ANIMATION: &str = "net/minecraft/client/animation/AnimationDefinition";
/// What a model is called whose first bone is the root of all; else that one, which did nothing, is
/// not there.
const ROOTED: &str = "java rooted";
/// Where feet are, in Java's numbers.
const GROUND: f64 = 24.0;

/// A creature, or a part of one that is drawn by itself: its armour, its saddle.
pub struct Shape {
    /// `minecraft:zombie`, or `minecraft:zombie#outer` for a layer over it; a mod's, by its class.
    pub name: String,
    pub model: ModelDef,
    pub animations: Vec<(String, Animation)>,
    /// The classes that may move it, `net/minecraft/client/model/...`: see `moves`.
    pub classes: Vec<String>,
    /// The textures its renderer names, `textures/entity/zombie/zombie.png`.
    pub textures: Vec<String>,
}

type Read<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

/// Every model of the game, from its `.jar`; `files` are the names in it.
pub fn of_game<'f>(files: impl Iterator<Item = &'f str>, read: Read) -> Vec<Shape> {
    let mut vm = Machine::new(read);
    let kind = "()Ljava/util/Map;";
    let Ok(all) = vm.call_each(LAYERS, "createRoots", kind) else {
        return Vec::new();
    };
    // by which name of the code each is known
    let names = vm.fixed(NAMES);
    let files: Vec<&str> = files.collect();
    let of_models = files.iter().filter_map(|f| f.strip_suffix(".class"));
    let of_models: Vec<&str> = of_models
        .filter(|f| f.starts_with("net/minecraft/client/model/") && f.ends_with("Model"))
        .collect();
    let renderers: Vec<&str> = files
        .iter()
        .copied()
        .filter(|f| {
            f.starts_with("net/minecraft/client/renderer/")
                && (f.ends_with("Renderer.class") || f.contains("Renderer$"))
        })
        .collect();
    let users = Users::of(&renderers, read);
    let mut out = Vec::new();
    for one in all.each() {
        let V::Entry(pair) = &one else { continue };
        let Some(model) = model_of(&pair.1) else {
            continue;
        };
        let part = |v: &V, name: &str| v.field(name).and_then(|f| f.text());
        let place = pair.0.field("model").unwrap_or(V::Unknown);
        let (Some(space), Some(path)) = (part(&place, "namespace"), part(&place, "path")) else {
            continue;
        };
        let name = match part(&pair.0, "layer").as_deref() {
            None | Some("main") => format!("{space}:{path}"),
            Some(layer) => format!("{space}:{path}#{layer}"),
        };
        let known = names.iter().find(|(_, v)| v.same(&pair.0));
        let known = known.map(|(n, _)| n.to_string()).unwrap_or_default();
        let (textures, mut models) = users.about(&known);
        let mut words = path.rsplit(['_', '/']).filter(|w| *w != "baby");
        let alike = |word: &str| -> Vec<String> {
            let simple = |m: &&&str| m.rsplit('/').next().unwrap_or(m).to_lowercase();
            let has = of_models.iter().filter(|m| simple(m).contains(word));
            has.map(|m| m.to_string()).collect()
        };
        // no renderer names this one: the models with its name, and the one it is finds its parts
        if models.is_empty() {
            let found = words.find_map(|w| Some(alike(w)).filter(|a| !a.is_empty()));
            models = found.unwrap_or_default();
        }
        let animations = animations(&mut vm, &models, read, &model);
        let animations = of_its_age(animations, &name);
        out.push(Shape {
            name,
            model,
            animations,
            classes: models,
            textures,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The models a mod's classes build, each method that gives one; `game` reads what is the game's.
pub fn of_mod(classes: &[String], own: Read, game: Read) -> Vec<Shape> {
    let read = |name: &str| own(name).or_else(|| game(name));
    let mut vm = Machine::new(&read);
    let kind = format!("()L{LAYER};");
    let mut out = Vec::new();
    for file in classes {
        let Some(c) = own(file).and_then(|b| class::parse(&b).ok()) else {
            continue;
        };
        let simple = c.name.rsplit('/').next().unwrap_or(&c.name).to_string();
        let builds: Vec<String> = c
            .methods
            .iter()
            .filter(|m| m.descriptor == kind && m.access & 0x0008 != 0)
            .map(|m| m.name.clone())
            .collect();
        for method in &builds {
            let made = vm.call(&c.name, method, &kind);
            let Some(model) = made.ok().as_ref().and_then(model_of) else {
                continue;
            };
            let name = if builds.len() == 1 {
                simple.clone()
            } else {
                format!("{simple}#{method}")
            };
            let models = vec![c.name.clone()];
            let animations = animations(&mut vm, &models, &read, &model);
            out.push(Shape {
                name,
                model,
                animations,
                classes: models,
                textures: Vec::new(),
            });
        }
    }
    out
}

/// Textures, and models.
type Named = (Vec<String>, Vec<String>);

/// Which renderers use each name of `ModelLayers`, and what else they name.
struct Users {
    /// For a layer: the textures and the models, of the renderers that name it.
    by_layer: BTreeMap<String, Named>,
}

impl Users {
    fn of(renderers: &[&str], read: Read) -> Users {
        let mut parsed: HashMap<String, class::ClassFile> = HashMap::new();
        for file in renderers {
            if let Some(c) = read(file).and_then(|b| class::parse(&b).ok()) {
                parsed.insert(c.name.clone(), c);
            }
        }
        let mut by_layer: BTreeMap<String, Named> = BTreeMap::new();
        let mut names: Vec<&String> = parsed.keys().collect();
        names.sort();
        for name in names {
            let c = &parsed[name];
            let layers = c.refs.iter().filter(|r| r.owner == NAMES);
            let layers: BTreeSet<&String> = layers.map(|r| &r.name).collect();
            // what it draws with may be said by the renderer it comes from
            let (mut textures, mut models) = (Vec::new(), Vec::new());
            let mut at = Some(c);
            for _ in 0..16 {
                let Some(c) = at else { break };
                let is_one = |s: &&String| s.starts_with("textures/") && s.ends_with(".png");
                textures.extend(c.strings.iter().filter(is_one).cloned());
                let model = |n: &&String| {
                    n.starts_with("net/minecraft/client/model/") && n.ends_with("Model")
                };
                models.extend(c.classes.iter().filter(model).cloned());
                // a class inside another is part of it
                let outer = c.name.split_once('$').map(|(o, _)| o.to_string());
                let next = outer.as_ref().or(c.super_name.as_ref());
                at = next.and_then(|s| parsed.get(s));
            }
            for layer in layers {
                let of_it = by_layer.entry(layer.clone()).or_default();
                of_it.0.extend(textures.iter().cloned());
                of_it.1.extend(models.iter().cloned());
            }
        }
        Users { by_layer }
    }

    fn about(&self, layer: &str) -> (Vec<String>, Vec<String>) {
        self.by_layer.get(layer).cloned().unwrap_or_default()
    }
}

/// The animations that some models' code names, and that move nothing this model has not.
fn animations(
    vm: &mut Machine,
    models: &[String],
    read: Read,
    model: &ModelDef,
) -> Vec<(String, Animation)> {
    let kind = format!("L{ANIMATION};");
    let mut wanted: BTreeSet<(String, String)> = BTreeSet::new();
    for name in models {
        let mut at = Some(name.clone());
        for _ in 0..16 {
            let file = at.take().map(|n| format!("{n}.class"));
            let Some(c) = file.and_then(|f| class::parse(&read(&f)?).ok()) else {
                break;
            };
            let named = c.refs.iter().filter(|r| r.descriptor == kind);
            wanted.extend(named.map(|r| (r.owner.clone(), r.name.clone())));
            at = c.super_name;
        }
    }
    let bones: BTreeSet<String> = model
        .bones
        .iter()
        .map(|b| b.name.to_ascii_lowercase())
        .collect();
    let mut out: Vec<(String, Animation)> = Vec::new();
    for (owner, name) in wanted {
        let found = vm.fixed(&owner).into_iter().find(|(n, _)| **n == *name);
        let Some(animation) = found.and_then(|(_, v)| animation_of(vm, &v)) else {
            continue;
        };
        if animation.bones().all(|b| bones.contains(b)) {
            let name = name.to_lowercase();
            // a baby's are written apart, some with the same names
            let baby = owner.to_lowercase().contains("baby") && !name.contains("baby");
            let name = if baby { format!("baby_{name}") } else { name };
            out.push((name, animation));
        }
    }
    out
}

/// Of those of a grown one and a baby's, its own; all of them when they are not apart.
fn of_its_age(all: Vec<(String, Animation)>, of: &str) -> Vec<(String, Animation)> {
    let baby = of.contains("baby");
    let own = |name: &str| name.contains("baby") == baby;
    if !baby || all.iter().any(|(n, _)| own(n)) {
        return all.into_iter().filter(|(n, _)| own(n)).collect();
    }
    all
}

fn three(v: &V) -> Option<[f64; 3]> {
    let axis = |name: &str| v.field(name)?.number();
    Some([axis("x")?, axis("y")?, axis("z")?])
}

/// How three numbers are said.
type To = fn([f64; 3]) -> [f64; 3];

fn animation_of(vm: &mut Machine, v: &V) -> Option<Animation> {
    let length = v.field("lengthInSeconds")?.number()?;
    let repeats = v.field("looping")?.number()? != 0.0;
    let known = |vm: &mut Machine, what: &str| {
        vm.fixed(&format!(
            "net/minecraft/client/animation/AnimationChannel${what}"
        ))
    };
    let (targets, ways) = (known(vm, "Targets"), known(vm, "Interpolations"));
    let is = |all: &[(std::rc::Rc<str>, V)], name: &str, v: &V| {
        all.iter().any(|(n, one)| **n == *name && one.same(v))
    };
    let mut all = Vec::new();
    for one in v.field("boneAnimations")?.each() {
        let V::Entry(pair) = one else { continue };
        let bone = pair.0.text()?;
        for channel in pair.1.each() {
            let target = channel.field("target")?;
            // radians, and Y downwards: said as an author would, who wrote degrees and upwards
            let (does, by): (Does, To) = if is(&targets, "ROTATION", &target) {
                (Does::Turns, |v| v.map(f64::to_degrees))
            } else if is(&targets, "POSITION", &target) {
                (Does::Moves, |[x, y, z]| [x, -y, z])
            } else if is(&targets, "SCALE", &target) {
                (Does::Sizes, |v| v.map(|n| n + 1.0))
            } else {
                return None;
            };
            let mut frames = Frames::new();
            for key in channel.field("keyframes")?.each() {
                let of = |name: &str| three(&key.field(name)?).map(by);
                let curved = is(&ways, "CATMULLROM", &key.field("interpolation")?);
                frames.push((
                    key.field("timestamp")?.number()?,
                    of("preTarget")?,
                    of("postTarget")?,
                    curved,
                ));
            }
            all.push((bone.to_string(), does, frames));
        }
    }
    Some(Animation::of_frames(length, repeats, all))
}

/// A `LayerDefinition`, as a model. `None` when some of it is not known: half of one is none.
fn model_of(layer: &V) -> Option<ModelDef> {
    let material = layer.field("material")?;
    let size = |name: &str| material.field(name)?.number();
    let canvas = [size("xTexSize")?, size("yTexSize")?];
    let root = layer.field("mesh")?.field("root")?;
    let mut bones = Vec::new();
    part(&root, "root", None, [0.0; 3], &mut bones, 0)?;
    // what hangs from nothing is the same with no root
    let still = |b: &Bone| {
        b.cubes.is_empty()
            && b.rotation == [0.0; 3]
            && b.scale == [1.0; 3]
            && b.pivot == [0.0, GROUND, 0.0]
    };
    let rooted = !bones.first().is_some_and(still);
    if !rooted {
        let root = bones.remove(0);
        // one under it with its name was told apart by it
        let twice = format!("{0}/{0}", root.name);
        for b in &mut bones {
            if b.parent.as_ref() == Some(&root.name) {
                b.parent = None;
            }
            if b.parent.as_ref() == Some(&twice) {
                b.parent = Some(root.name.clone());
            }
            if b.name == twice {
                b.name.clone_from(&root.name);
            }
        }
    }
    Some(ModelDef {
        identifier: if rooted { ROOTED } else { "java" }.into(),
        texture_size: Some(canvas),
        bones,
        parent: None,
    })
}

/// A part and those that hang from it. `from` is where the one it hangs from is turned around.
fn part(
    v: &V,
    name: &str,
    parent: Option<&str>,
    from: [f64; 3],
    out: &mut Vec<Bone>,
    deep: usize,
) -> Option<()> {
    if deep > 32 || out.len() > 4096 {
        return None;
    }
    let pose = v.field("partPose")?;
    let of = |names: [&str; 3]| -> Option<[f64; 3]> {
        let [x, y, z] = names.map(|n| pose.field(n).and_then(|v| v.number()));
        Some([x?, y?, z?])
    };
    let offset = of(["x", "y", "z"])?;
    let at = [0, 1, 2].map(|i| from[i] + offset[i]);
    // two parts may have one name, under different ones
    let taken = out.iter().any(|b| b.name.eq_ignore_ascii_case(name));
    let name = match parent {
        Some(p) if taken => format!("{p}/{name}"),
        _ => name.to_string(),
    };
    let mut cubes = Vec::new();
    for c in v.field("cubes")?.each() {
        cubes.push(cube(&c, at)?);
    }
    out.push(Bone {
        name: name.clone(),
        parent: parent.map(str::to_string),
        pivot: [at[0], GROUND - at[1], at[2]],
        rotation: of(["xRot", "yRot", "zRot"])?.map(f64::to_degrees),
        bind_pose: [0.0; 3],
        scale: of(["xScale", "yScale", "zScale"])?,
        inflate: None,
        cubes,
    });
    let V::Map(children) = v.field("children")? else {
        return None;
    };
    let children = children.borrow().clone();
    for (child, v) in &children {
        part(v, &child.text()?, Some(&name), at, out, deep + 1)?;
    }
    Some(())
}

fn cube(v: &V, at: [f64; 3]) -> Option<Cube> {
    let (origin, size) = (three(&v.field("origin")?)?, three(&v.field("dimensions")?)?);
    let grow = v.field("grow")?;
    let grow = {
        let [x, y, z] = ["growX", "growY", "growZ"].map(|n| grow.field(n).and_then(|v| v.number()));
        [x?, y?, z?]
    };
    let pair = |name: &str| {
        let uv = v.field(name)?;
        let one = |n: &str| uv.field(n)?.number();
        Some([one("u")?, one("v")?])
    };
    let (uv, scale) = (pair("texCoord")?, pair("texScale")?);
    let faces = v.field("visibleFaces")?.each();
    let shows = |side: Side| {
        // X runs the other way, and Y too
        let java = match side {
            Side::North => "NORTH",
            Side::South => "SOUTH",
            Side::East => "WEST",
            Side::West => "EAST",
            Side::Up => "DOWN",
            Side::Down => "UP",
        };
        let named = |f: &V| f.field("$name").and_then(|n| n.text());
        faces.iter().any(|f| named(f).as_deref() == Some(java))
    };
    let mut out = Cube {
        origin: [
            at[0] + origin[0],
            GROUND - (at[1] + origin[1] + size[1]),
            at[2] + origin[2],
        ],
        size,
        uv: Some(CubeUv::Box(uv)),
        inflate: grow[0],
        pivot: None,
        rotation: [0.0; 3],
        mirror: v.field("mirror")?.number()? != 0.0,
    };
    let plain = scale == [1.0; 2] && grow[0] == grow[1] && grow[1] == grow[2];
    if plain && SIDES.iter().all(|s| shows(*s)) {
        return Some(out);
    }
    // what a Bedrock box cannot say: each side by itself, with the pixels it had
    let sides = SIDES.iter().filter(|s| shows(**s)).filter_map(|s| {
        let (a, b) = side_uv(&out, *s)?;
        let [a, b] = [a, b].map(|p| [p[0] / scale[0], p[1] / scale[1]]);
        // the two that lie flat are written from their other corner
        let (a, b) = if matches!(s, Side::Up | Side::Down) {
            (b, a)
        } else {
            (a, b)
        };
        Some(FaceUv {
            name: s.name().to_string(),
            at: a,
            size: [b[0] - a[0], b[1] - a[1]],
            turns: 0,
        })
    });
    out.uv = Some(CubeUv::PerFace(sides.collect()));
    out.mirror = false;
    out.inflate = 0.0;
    for (i, by) in grow.into_iter().enumerate() {
        out.origin[i] -= by;
        out.size[i] += 2.0 * by;
    }
    Some(out)
}

const PART: &str = "net/minecraft/client/model/geom/ModelPart";
const POSE: &str = "net/minecraft/client/model/geom/PartPose";
/// The speed of a player who walks, as the game has it for legs, at most 1; and its ticks.
const WALK: f64 = 4.317 / 20.0 * 4.0;
const TICKS: f64 = 20.0;
/// How long what the code does is looked at, in seconds: eight steps of most legs, which turn by
/// 0.6662 for each tick at full speed. And how many times a second.
const LASTS: f64 = 8.0 * std::f64::consts::TAU / (0.6662 * WALK * TICKS);
const FRAMES: f64 = 24.0;

/// What a creature's own code does with it, worked out moment by moment: as it walks, and as it
/// stands. Nothing when the code needs more than its parts and how it goes.
pub fn moves(shape: &Shape, read: Read) -> Vec<(String, Animation)> {
    let mut vm = Machine::new(read);
    let name = shape
        .name
        .rsplit(':')
        .next()
        .unwrap_or(&shape.name)
        .to_lowercase();
    let baby = name.contains("baby");
    let words: Vec<&str> = name
        .split(['_', '#', '/'])
        .filter(|w| *w != "baby")
        .collect();
    let mut classes: Vec<(usize, &String)> = Vec::new();
    for c in &shape.classes {
        let simple = c.rsplit('/').next().unwrap_or(c).to_lowercase();
        let unlike = words.iter().filter(|w| !simple.contains(**w)).count();
        let other_age = usize::from(simple.contains("baby") != baby) * 100;
        if !classes.iter().any(|(_, k)| *k == c) {
            // of two as alike, the one that says no more
            classes.push(((unlike + other_age) * 100 + simple.len(), c));
        }
    }
    classes.sort_by_key(|(rank, _)| *rank);
    for (_, class) in classes {
        let Some(mut one) = Alive::new(&mut vm, shape, class, read) else {
            continue;
        };
        let walking = one.animation(&mut vm, WALK);
        let standing = one.animation(&mut vm, 0.0);
        let (Some(walking), Some(standing)) = (walking, standing) else {
            continue;
        };
        let mut out = vec![(tr("Walking").to_string(), walking.of_a_walker())];
        if let Some(still) = Some(standing).filter(|a| a.bones().next().is_some()) {
            out.push((tr("Standing").to_string(), still));
        }
        // one that nothing moves is left as it is
        out.retain(|(_, a)| a.bones().next().is_some());
        return out;
    }
    Vec::new()
}

/// A model as its class has it, and what it is told each frame.
struct Alive {
    class: String,
    kind: String,
    model: V,
    state: V,
    /// Each part, with its bone's name and what it has at rest.
    parts: Vec<(String, V, [f64; 9])>,
}

const FIELDS: [&str; 9] = [
    "xRot", "yRot", "zRot", "x", "y", "z", "xScale", "yScale", "zScale",
];

impl Alive {
    fn new(vm: &mut Machine, shape: &Shape, class: &str, read: Read) -> Option<Alive> {
        let parsed = |name: &str| class::parse(&read(&format!("{name}.class"))?).ok();
        let own = parsed(class)?;
        // one that is only for others to come from is no model
        if own.access & 0x0400 != 0 {
            return None;
        }
        let (root, parts) = parts_of(vm, &shape.model)?;
        let takes_root = format!("(L{PART};");
        let makes = own.methods.iter().filter(|m| m.name == "<init>");
        let make = makes
            .filter(|m| m.descriptor.starts_with(&takes_root))
            .min_by_key(|m| m.descriptor.len())?;
        let mut given = vec![root];
        given.extend(unset(&make.descriptor[takes_root.len()..]));
        let model = vm.build(class, &make.descriptor, given).ok()?;
        // the method that moves it, and what that is told
        let mut told: Vec<String> = Vec::new();
        let mut at = Some(own);
        let kind = loop {
            let c = at?;
            let is_one = |m: &&class::Member| {
                let made_by_the_compiler = m.access & 0x1000 != 0;
                m.name == "setupAnim" && !made_by_the_compiler && m.access & 0x0400 == 0
            };
            // a class may be told more than the one it comes from asks for: see below
            let each = c.methods.iter().filter_map(|m| {
                let what = m.descriptor.strip_prefix("(L")?.split(';').next()?;
                what.ends_with("RenderState").then(|| what.to_string())
            });
            told.extend(each);
            if let Some(m) = c.methods.iter().find(is_one) {
                break m.descriptor.clone();
            }
            at = parsed(c.super_name.as_deref()?);
        };
        let mut state = kind.strip_prefix("(L")?.split(';').next()?.to_string();
        for one in told {
            if vm.is_one(&one, &state) {
                state = one;
            }
        }
        let state = vm.build(&state, "()V", Vec::new()).ok()?;
        state.write("isBaby", V::Int(i32::from(shape.name.contains("baby"))));
        Some(Alive {
            class: class.to_string(),
            kind,
            model,
            state,
            parts,
        })
    }

    fn animation(&mut self, vm: &mut Machine, speed: f64) -> Option<Animation> {
        let count = (LASTS * FRAMES).ceil() as usize;
        let mut frames = vec![[Frames::new(), Frames::new(), Frames::new()]; self.parts.len()];
        for i in 0..=count {
            let time = LASTS * i as f64 / count as f64;
            let ticks = time * TICKS;
            for (field, n) in [
                ("ageInTicks", ticks),
                ("walkAnimationPos", ticks * speed),
                ("walkAnimationSpeed", speed),
            ] {
                self.state.write(field, V::Float(n as f32));
            }
            let goes = V::Int(i32::from(speed > 0.0));
            self.state.write("isMoving", goes);
            let given = vec![self.state.clone()];
            vm.on(&self.model, &self.class, "setupAnim", &self.kind, given)
                .ok()?;
            for ((_, part, rest), to) in self.parts.iter().zip(&mut frames) {
                let mut now = [0.0; 9];
                for (n, field) in now.iter_mut().zip(FIELDS) {
                    *n = part.field(field)?.number()?;
                }
                let seen = part.field("visible")?.number()? != 0.0;
                let turned = [0, 1, 2].map(|i| (now[i] - rest[i]).to_degrees());
                // Y goes down in Java
                let moved = [now[3] - rest[3], rest[4] - now[4], now[5] - rest[5]];
                let sized = [6, 7, 8].map(|i| match rest[i] {
                    r if r != 0.0 && seen => now[i] / r,
                    _ => 0.0,
                });
                for (frames, v) in to.iter_mut().zip([turned, moved, sized]) {
                    frames.push((time, v, v, false));
                }
            }
        }
        let mut all = Vec::new();
        for ((name, _, _), three) in self.parts.iter().zip(frames) {
            let does = [(Does::Turns, 0.0), (Does::Moves, 0.0), (Does::Sizes, 1.0)];
            for (frames, (does, none)) in three.into_iter().zip(does) {
                let still = |v: &[f64; 3]| v.iter().all(|n| (n - none).abs() < 1e-4);
                if !frames.iter().all(|f| still(&f.1)) {
                    all.push((name.clone(), does, frames));
                }
            }
        }
        Some(Animation::of_frames(LASTS, true, all))
    }
}

/// What a descriptor's other values are when nobody says: 0, no, and nothing.
fn unset(kinds: &str) -> Vec<V> {
    let (mut out, mut rest) = (Vec::new(), kinds);
    while let Some(first) = rest.chars().next().filter(|c| *c != ')') {
        let mut end = 1;
        out.push(match first {
            'L' | '[' => {
                end = rest.find(';').map_or(rest.len(), |i| i + 1);
                V::Null
            }
            'F' => V::Float(0.0),
            'D' => V::Double(0.0),
            'J' => V::Long(0),
            _ => V::Int(0),
        });
        rest = &rest[end..];
    }
    out
}

type Parts = Vec<(String, V, [f64; 9])>;

/// A model's bones as the parts the game's code moves: the root, and each with its name.
fn parts_of(vm: &mut Machine, model: &ModelDef) -> Option<(V, Parts)> {
    let mut made: HashMap<&str, (V, [f64; 3])> = HashMap::new();
    let mut out = Parts::new();
    let part = |vm: &mut Machine, rest: [f64; 9]| -> Option<(V, V)> {
        let children = V::map(Vec::new());
        let given = vec![V::list(Vec::new()), children.clone()];
        let one = vm
            .build(PART, "(Ljava/util/List;Ljava/util/Map;)V", given)
            .ok()?;
        let order = [3, 4, 5, 0, 1, 2, 6, 7, 8];
        let given = order.map(|i| V::Float(rest[i] as f32)).to_vec();
        let pose = vm.build(POSE, "(FFFFFFFFF)V", given).ok()?;
        let kind = format!("(L{POSE};)V");
        vm.on(&one, PART, "setInitialPose", &kind, vec![pose.clone()])
            .ok()?;
        vm.on(&one, PART, "loadPose", &kind, vec![pose]).ok()?;
        Some((one, children))
    };
    let still = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let mut root = None;
    if model.identifier != ROOTED {
        root = Some(part(vm, still)?);
    }
    for b in &model.bones {
        // where it is, as Java counts it
        let at = [b.pivot[0], GROUND - b.pivot[1], b.pivot[2]];
        let above = b.parent.as_deref().and_then(|p| made.get(p));
        let from = above.map_or([0.0; 3], |(_, at)| *at);
        let mut rest = still;
        for i in 0..3 {
            rest[i] = b.rotation[i].to_radians();
            rest[3 + i] = at[i] - from[i];
            rest[6 + i] = b.scale[i];
        }
        let (one, children) = part(vm, rest)?;
        let to = above
            .map(|(c, _)| c.clone())
            .or(root.as_ref().map(|(_, c)| c.clone()));
        if let Some(V::Map(to)) = to {
            // its name in its parent: see `part`
            let own = b
                .parent
                .as_ref()
                .and_then(|p| b.name.strip_prefix(p.as_str())?.strip_prefix('/'));
            let own = own.unwrap_or(&b.name);
            to.borrow_mut().push((V::Str(own.into()), one.clone()));
        }
        made.insert(&b.name, (children.clone(), at));
        // what was written is 32 bits: so is what it is compared with
        out.push((
            b.name.clone(),
            one.clone(),
            rest.map(|n| f64::from(n as f32)),
        ));
        if root.is_none() {
            root = Some((one, children));
        }
    }
    Some((root?.0, out))
}

/// The texture a model is drawn with, among those there are: `true` when its renderer names it.
/// `size` is an image's. What it is drawn with has the proportions of its canvas. `all` are the
/// shapes it is one of: what has the name of another is the other's.
pub fn texture_of<'t>(
    shape: &Shape,
    all: &[Shape],
    there: &'t BTreeSet<String>,
    size: &dyn Fn(&str) -> Option<(u32, u32)>,
) -> Option<(&'t String, bool)> {
    let canvas = shape.model.texture_size?;
    let fits = |t: &&String| {
        size(t).is_some_and(|(w, h)| {
            (f64::from(w) * canvas[1] - f64::from(h) * canvas[0]).abs() < 1e-6
        })
    };
    let words = |s: &str| -> BTreeSet<String> { s.split('_').map(str::to_lowercase).collect() };
    let stem = |t: &str| {
        let file = t.rsplit('/').next().unwrap_or(t);
        file.split('.').next().unwrap_or(file).to_string()
    };
    let bare = |s: &Shape| {
        let name = s.name.rsplit(':').next().unwrap_or(&s.name);
        name.split('#').next().unwrap_or(name).to_string()
    };
    let name = bare(shape);
    let own = words(&name);
    // a boat's is where its name says
    if let Some(t) = there
        .get(&format!("assets/minecraft/textures/entity/{name}.png"))
        .filter(fits)
    {
        return Some((t, name.contains('/')));
    }
    let full = |t: &String| there.get(&format!("assets/minecraft/{t}"));
    let named: Vec<&String> = shape
        .textures
        .iter()
        .filter_map(full)
        .filter(fits)
        .collect();
    let baby = own.contains("baby");
    let rank = |t: &&&String| {
        let w = words(&stem(t));
        let odd = own.symmetric_difference(&w).count();
        (w.contains("baby") != baby, odd, t.len())
    };
    let best = named.iter().min_by_key(rank).copied();
    let close = |t: &&String| !words(&stem(t)).is_disjoint(&own);
    if let Some(t) = best.filter(|t| named.len() == 1 || close(t)) {
        return Some((t, true));
    }
    let others: BTreeSet<BTreeSet<String>> = all.iter().map(|s| words(&bare(s))).collect();
    let entity = there.iter().filter(|t| t.contains("/textures/entity/"));
    let alike = entity.filter(|t| {
        let w = words(&stem(t));
        w == own || (own.is_subset(&w) && w.contains("baby") == baby && !others.contains(&w))
    });
    let mut alike: Vec<&String> = alike.filter(fits).collect();
    alike.sort_by_key(|t| rank(&t));
    alike.first().map(|t| (*t, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kebitx_core::codec::zip::ZipArchive;

    /// Against the installed game, when it is one whose code has its names: a zombie as anyone
    /// knows it, and no creature left out.
    #[test]
    fn the_games_creatures_are_those_of_its_code() {
        let jar = crate::JavaAssets::discover().and_then(|g| g.jar_for(None));
        let Some(zip) = jar
            .map(|j| j.zip)
            .filter(|z: &ZipArchive| z.contains(&format!("{LAYERS}.class")))
        else {
            return;
        };
        let read = |name: &str| zip.read(name, 16 << 20).ok();
        let all = of_game(zip.names().map(String::as_str), &read);
        let find = |name: &str| {
            all.iter()
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("{name}"))
        };
        let zombie = find("minecraft:zombie");
        let head = zombie
            .model
            .bones
            .iter()
            .find(|b| b.name == "head")
            .unwrap();
        // the same numbers as Bedrock's own `geometry.zombie`
        assert_eq!(head.pivot, [0.0, 24.0, 0.0]);
        assert_eq!(head.cubes[0].origin, [-4.0, 24.0, -4.0]);
        assert_eq!(head.cubes[0].size, [8.0; 3]);
        let arm = zombie
            .model
            .bones
            .iter()
            .find(|b| b.name == "right_arm")
            .unwrap();
        assert_eq!(arm.pivot, [-5.0, 22.0, 0.0]);
        assert_eq!(arm.cubes[0].origin, [-8.0, 12.0, -2.0]);
        assert!(all.len() > 200, "{}", all.len());
        // an armour is its body, larger: the helmet has the head, and the rest nothing
        let helmet = find("minecraft:zombie#helmet");
        let cubes = |s: &Shape| s.model.bones.iter().flat_map(|b| &b.cubes).count();
        assert!((1..=2).contains(&cubes(helmet)), "{}", cubes(helmet));
        assert!(!find("minecraft:camel").animations.is_empty());
        // a zombie's legs go one before and the other behind, as the game's code swings them
        let walk = moves(zombie, &read);
        assert_eq!(walk.len(), 2);
        let pose = walk[0]
            .1
            .pose(0.1, &Default::default(), &Default::default());
        let (right, left) = (pose["right_leg"].rotation[0], pose["left_leg"].rotation[0]);
        assert!(
            (right + left).abs() < 0.5 && right.abs() > 1.0,
            "{right} {left}"
        );
        let swing = (0.1 * 20.0 * WALK * 0.6662f64).cos() * 1.4 * WALK;
        assert!((right - swing.to_degrees()).abs() < 1.0, "{right}");
    }
}

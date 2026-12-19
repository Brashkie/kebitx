//! What moves a model: the animations of a Bedrock file, and where they put each bone at a
//! moment.
//!
//! The conventions are Blockbench's, as in `mesh`: what an animation says of a bone's angles and
//! place is added to what the model says, and its sizes multiply. Between two keyframes the way
//! is straight, or a Catmull-Rom curve where either asks for one.

use crate::json::{self, Json};
use crate::molang::{Bones, Program, Scope};
use crate::parser::model::ModelDef;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// A walk, for what an animation asks of one: 0.863 of the fastest the legs go, and 20 steps of the
/// game a second. It is what the game makes of a player who walks (4.317 blocks a second,
/// times 4 a tick, and never over 1).
const WALK: f64 = 4.317 / 20.0 * 4.0;
const TICKS: f64 = 20.0;

/// How a bone is put by an animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Posed {
    /// In degrees, over the model's.
    pub rotation: [f64; 3],
    pub position: [f64; 3],
    pub scale: [f64; 3],
    /// Its angles are from the model's own axes, whatever it hangs from.
    pub upright: bool,
}

impl Posed {
    pub const STILL: Posed = Posed {
        rotation: [0.0; 3],
        position: [0.0; 3],
        scale: [1.0; 3],
        upright: false,
    };
}

/// Bone (in small letters) -> how it is put.
pub type Pose = HashMap<String, Posed>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// Begins again.
    Repeats,
    /// Stays as it ended, or goes back to rest.
    Once,
}

#[derive(Debug, Clone)]
struct Key {
    time: f64,
    /// Arriving at it, and leaving it.
    pre: [Program; 3],
    post: [Program; 3],
    curved: bool,
    /// GeckoLib's: how the way to it is gone.
    easing: Option<Easing>,
}

#[derive(Debug, Clone)]
enum Channel {
    Same([Program; 3]),
    /// In order of time; never empty.
    Keys(Vec<Key>),
}

#[derive(Debug, Clone, Default)]
struct Moves {
    rotation: Option<Channel>,
    position: Option<Channel>,
    scale: Option<Channel>,
    upright: bool,
}

#[derive(Debug, Clone)]
pub struct Animation {
    pub ends: Ends,
    /// In seconds; 0 when it has no end: it is worked out from what happens.
    pub length: f64,
    /// What its time is, when it is not the clock's.
    time: Option<Program>,
    /// How much of it is seen when several play at once.
    weight: Option<Program>,
    /// What played before it on its bones is not seen.
    alone: bool,
    /// By bone, in small letters.
    bones: Vec<(String, Moves)>,
    /// It was worked out for one who walks.
    walker: bool,
    /// Expressions that could not be read: they count as 0.
    pub unread: usize,
}

/// The animations and the controllers a file has.
pub fn named(text: &str) -> Vec<String> {
    let root = json::parse(text.trim_start_matches('\u{feff}')).ok();
    let part = |key: &str| root.as_ref().and_then(|r| r.get(key)?.as_object());
    let both = ["animations", "animation_controllers"].map(part);
    let all = both.into_iter().flatten();
    all.flat_map(|a| a.keys().cloned()).collect()
}

/// The one called `id` in a file.
pub fn find(root: &Json, id: &str) -> Option<Animation> {
    let all = root.get("animations")?.as_object()?;
    let body = all.iter().find(|(k, _)| k.eq_ignore_ascii_case(id))?.1;
    Some(read(body))
}

/// What a bone does, in numbers: the time of each keyframe, what it arrives at, what it leaves from,
/// and whether the way to the next is a curve.
pub type Frames = Vec<(f64, [f64; 3], [f64; 3], bool)>;

/// What is done to a bone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Turns,
    Moves,
    Sizes,
}

impl Animation {
    /// From numbers, as Java's code has them: a bone and what is done to it, each with its frames.
    pub fn of_frames(length: f64, repeats: bool, all: Vec<(String, Does, Frames)>) -> Animation {
        let mut bones: Vec<(String, Moves)> = Vec::new();
        for (bone, does, frames) in all {
            let of = |v: [f64; 3]| v.map(Program::number);
            let mut keys: Vec<Key> = frames
                .into_iter()
                .map(|(time, pre, post, curved)| Key {
                    time,
                    pre: of(pre),
                    post: of(post),
                    curved,
                    easing: None,
                })
                .collect();
            keys.sort_by(|a, b| a.time.total_cmp(&b.time));
            if keys.is_empty() {
                continue;
            }
            let bone = bone.to_ascii_lowercase();
            let i = bones.iter().position(|(b, _)| *b == bone);
            let i = i.unwrap_or_else(|| {
                bones.push((bone, Moves::default()));
                bones.len() - 1
            });
            let moves = &mut bones[i].1;
            let to = match does {
                Does::Turns => &mut moves.rotation,
                Does::Moves => &mut moves.position,
                Does::Sizes => &mut moves.scale,
            };
            *to = Some(Channel::Keys(keys));
        }
        Animation {
            ends: if repeats { Ends::Repeats } else { Ends::Once },
            length,
            time: None,
            weight: None,
            alone: false,
            bones,
            walker: false,
            unread: 0,
        }
    }
}

impl Animation {
    /// The same, said to be of one who walks.
    pub fn of_a_walker(mut self) -> Animation {
        self.walker = true;
        self
    }
}

fn read(body: &Json) -> Animation {
    let mut unread = 0;
    let mut bones = Vec::new();
    let mut last = 0.0f64;
    for (name, says) in body
        .get("bones")
        .and_then(Json::as_object)
        .into_iter()
        .flatten()
    {
        let mut channel = |key: &str| {
            let found = read_channel(says.get(key)?, &mut unread)?;
            if let Channel::Keys(keys) = &found {
                last = keys.iter().map(|k| k.time).fold(last, f64::max);
            }
            Some(found)
        };
        let moves = Moves {
            rotation: channel("rotation"),
            position: channel("position"),
            scale: channel("scale"),
            upright: says
                .get("relative_to")
                .and_then(|r| r.get("rotation")?.as_str())
                == Some("entity"),
        };
        bones.push((name.to_ascii_lowercase(), moves));
    }
    let mut own = |key: &str| one(body.get(key)?, &mut unread);
    let (time, weight) = (own("anim_time_update"), own("blend_weight"));
    let length = match body.get("animation_length") {
        Some(Json::Num(n)) if *n > 0.0 && n.is_finite() => *n,
        _ => last,
    };
    let repeats = matches!(body.get("loop"), Some(Json::Bool(true)));
    Animation {
        ends: if repeats { Ends::Repeats } else { Ends::Once },
        length,
        time,
        weight,
        alone: body.get("override_previous_animation") == Some(&Json::Bool(true)),
        bones,
        walker: false,
        unread,
    }
}

fn program(text: &str, unread: &mut usize) -> Program {
    Program::read(text).unwrap_or_else(|| {
        *unread += 1;
        Program::number(0.0)
    })
}

fn one(v: &Json, unread: &mut usize) -> Option<Program> {
    match v {
        Json::Num(n) => Some(Program::number(*n)),
        Json::Str(s) => Some(program(s, unread)),
        _ => None,
    }
}

/// Three values, or one for all three.
fn three(v: &Json, unread: &mut usize) -> Option<[Program; 3]> {
    if let Some(all) = v.as_array() {
        return match all.as_slice() {
            [x, y, z] => Some([one(x, unread)?, one(y, unread)?, one(z, unread)?]),
            [x] => one(x, unread).map(|p| [p.clone(), p.clone(), p]),
            _ => None,
        };
    }
    if let Some(v) = v.get("vector") {
        return three(v, unread);
    }
    one(v, unread).map(|p| [p.clone(), p.clone(), p])
}

fn read_channel(v: &Json, unread: &mut usize) -> Option<Channel> {
    let Some(entries) = v.as_object() else {
        return three(v, unread).map(Channel::Same);
    };
    if v.get("vector").is_some() {
        return three(v, unread).map(Channel::Same);
    }
    let mut keys: Vec<Key> = entries
        .iter()
        .filter_map(|(time, v)| {
            let time: f64 = time.trim().parse().ok().filter(|t: &f64| t.is_finite())?;
            let text = |key: &str| v.get(key).and_then(Json::as_str);
            let (pre, post) = match (v.get("pre"), v.get("post")) {
                (None, None) => {
                    let same = three(v, unread)?;
                    (same.clone(), same)
                }
                (pre, post) => {
                    let post = post.and_then(|v| three(v, unread));
                    let pre = pre
                        .and_then(|v| three(v, unread))
                        .or_else(|| post.clone())?;
                    (pre.clone(), post.unwrap_or(pre))
                }
            };
            Some(Key {
                time,
                pre,
                post,
                curved: text("lerp_mode") == Some("catmullrom"),
                easing: text("easing").and_then(Easing::named),
            })
        })
        .collect();
    keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    (!keys.is_empty()).then_some(Channel::Keys(keys))
}

/// How far a value has gone when its time has gone so far.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Easing {
    /// 0 going out of a keyframe, 1 arriving at the next, 2 both.
    place: u8,
    curve: Curve,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Curve {
    Step,
    Sine,
    Power(i32),
    Expo,
    Circle,
    Back,
    Elastic,
    Bounce,
}

impl Easing {
    /// `easeInOutSine` and the like; `linear` and what is not known are `None`.
    fn named(name: &str) -> Option<Easing> {
        let name = name.to_ascii_lowercase();
        if name == "step" {
            return Some(Easing {
                place: 0,
                curve: Curve::Step,
            });
        }
        let rest = name.strip_prefix("ease")?;
        let (place, curve) = if let Some(c) = rest.strip_prefix("inout") {
            (2, c)
        } else if let Some(c) = rest.strip_prefix("in") {
            (0, c)
        } else {
            (1, rest.strip_prefix("out")?)
        };
        let curve = match curve {
            "sine" => Curve::Sine,
            "quad" => Curve::Power(2),
            "cubic" => Curve::Power(3),
            "quart" => Curve::Power(4),
            "quint" => Curve::Power(5),
            "expo" => Curve::Expo,
            "circ" => Curve::Circle,
            "back" => Curve::Back,
            "elastic" => Curve::Elastic,
            "bounce" => Curve::Bounce,
            _ => return None,
        };
        Some(Easing { place, curve })
    }

    fn at(self, t: f64) -> f64 {
        match self.place {
            0 => self.curve.at(t),
            1 => 1.0 - self.curve.at(1.0 - t),
            _ if t < 0.5 => self.curve.at(t * 2.0) / 2.0,
            _ => 1.0 - self.curve.at(2.0 - t * 2.0) / 2.0,
        }
    }
}

impl Curve {
    fn at(self, t: f64) -> f64 {
        match self {
            Curve::Step => f64::from(t >= 1.0),
            Curve::Sine => 1.0 - (t * std::f64::consts::FRAC_PI_2).cos(),
            Curve::Power(n) => t.powi(n),
            Curve::Expo if t <= 0.0 => 0.0,
            Curve::Expo => 2f64.powf(10.0 * (t - 1.0)),
            Curve::Circle => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
            Curve::Back => t * t * (2.70158 * t - 1.70158),
            Curve::Elastic => {
                let c = (t * std::f64::consts::FRAC_PI_2).cos();
                1.0 - c.powi(3) * (t * std::f64::consts::PI).cos()
            }
            Curve::Bounce => {
                let t = 1.0 - t;
                let hit = |from: f64, up: f64| 7.5625 * (t - from).powi(2) + up;
                1.0 - if t < 1.0 / 2.75 {
                    hit(0.0, 0.0)
                } else if t < 2.0 / 2.75 {
                    hit(1.5 / 2.75, 0.75)
                } else if t < 2.5 / 2.75 {
                    hit(2.25 / 2.75, 0.9375)
                } else {
                    hit(2.625 / 2.75, 0.984375)
                }
            }
        }
    }
}

impl Channel {
    /// Its three values at `time`; `this` is what each would write over.
    fn at(&self, time: f64, this: [f64; 3], scope: &mut Scope) -> [f64; 3] {
        let mut work = |all: &[Program; 3]| {
            let mut i = 0;
            [0; 3].map(|_| {
                scope.this = this[i];
                i += 1;
                all[i - 1].value(scope)
            })
        };
        let keys = match self {
            Channel::Same(all) => return work(all),
            Channel::Keys(keys) => keys,
        };
        let next = keys.partition_point(|k| k.time <= time);
        if next == 0 {
            return work(&keys[0].pre);
        }
        let from = &keys[next - 1];
        let Some(to) = keys.get(next) else {
            return work(&from.post);
        };
        let gone = (time - from.time) / (to.time - from.time);
        let (a, b) = (work(&from.post), work(&to.pre));
        if from.curved || to.curved {
            let before = match next.checked_sub(2) {
                Some(i) => work(&keys[i].post),
                None => a,
            };
            let after = match keys.get(next + 1) {
                Some(k) => work(&k.pre),
                None => b,
            };
            return [0, 1, 2].map(|i| curve([before[i], a[i], b[i], after[i]], gone));
        }
        let gone = to.easing.map_or(gone, |e| e.at(gone));
        [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * gone)
    }
}

/// Between the second and the third, on a curve through the four.
fn curve([p0, p1, p2, p3]: [f64; 4], t: f64) -> f64 {
    let (v0, v1) = ((p2 - p0) / 2.0, (p3 - p1) / 2.0);
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * p1 - 2.0 * p2 + v0 + v1) * t3 + (3.0 * p2 - 3.0 * p1 - 2.0 * v0 - v1) * t2 + v0 * t + p1
}

/// What an entity works out before its animations, once and for each frame.
#[derive(Debug, Clone, Default)]
pub struct Scripts {
    first: Vec<Program>,
    each: Vec<Program>,
}

/// Works out what an entity does before its animations: as it appears, and for each frame.
pub(crate) fn run_scripts(scripts: &Scripts, first: bool, scope: &mut Scope) {
    let all = if first { &scripts.first } else { &scripts.each };
    for p in all {
        p.value(scope);
    }
}

impl Scripts {
    pub(crate) fn all(&self) -> impl Iterator<Item = &Program> {
        self.first.iter().chain(&self.each)
    }

    /// From a client entity's or an attachable's file.
    pub fn read(root: &Json) -> Scripts {
        let says = ["minecraft:client_entity", "minecraft:attachable"]
            .iter()
            .find_map(|k| root.get(k)?.get("description")?.get("scripts"));
        let list = |key: &str| {
            let all = says.and_then(|s| s.get(key)?.as_array());
            all.into_iter()
                .flatten()
                .filter_map(|v| Program::read(v.as_str()?))
                .collect()
        };
        Scripts {
            first: list("initialize"),
            each: list("pre_animation"),
        }
    }
}

/// Someone who walks, or not, as the game would tell it `time` seconds after they began.
pub(crate) fn known(time: f64, distance: f64, walking: bool) -> Scope {
    let mut scope = Scope::default();
    let speed = if walking { WALK } else { 0.0 };
    for (name, n) in [
        ("life_time", time),
        ("time_stamp", time * TICKS),
        ("delta_time", 1.0 / 60.0),
        ("frame_alpha", (time * TICKS).rem_euclid(1.0)),
        ("modified_distance_moved", distance),
        ("walk_distance", distance),
        ("modified_move_speed", speed),
        ("ground_speed", if walking { 4.317 } else { 0.0 }),
        ("is_moving", f64::from(walking)),
        ("is_on_ground", 1.0),
        ("is_alive", 1.0),
        ("model_scale", 1.0),
        ("anim_time", time),
    ] {
        scope.queries.insert(name.to_string(), n);
    }
    // the game's own, not its packs': they divide by the first and multiply nothing
    scope
        .variables
        .insert("variable.gliding_speed_value".into(), 1.0);
    scope
}

pub(crate) const ATTACK: &str = "variable.attack_time";
/// What the game gives an entity before its scripts, and is known here.
const GIVEN: [&str; 2] = [ATTACK, "variable.gliding_speed_value"];

/// The bones of a model as `this` and the scripts see them. Where one is counts from 24 over the
/// ground: the game's own wolf puts the leg at 8 to `-16 - this`, and it stays where it was.
pub fn bones_of(model: &ModelDef) -> Bones {
    let each = model.bones.iter().rev().map(|b| {
        let [x, y, z] = b.pivot;
        (b.name.to_ascii_lowercase(), ([x, y - 24.0, z], b.rotation))
    });
    Arc::new(each.collect())
}

impl Animation {
    /// What is known of the moment `time`, in seconds since it began.
    fn scope(&self, time: f64, scripts: &Scripts, bones: &Bones) -> (f64, Scope) {
        let mut scope = known(time, time * TICKS * WALK, true);
        scope.bones.clone_from(bones);
        // an attack goes from 0 to 1: shown alone, it is one after another
        scope
            .variables
            .insert(ATTACK.to_string(), time.rem_euclid(1.0));
        for p in scripts.first.iter().chain(&scripts.each) {
            p.value(&mut scope);
        }
        let at = self.moment(time, &mut scope);
        (at, scope)
    }

    /// Where in it one is, `time` seconds after it began.
    fn moment(&self, time: f64, scope: &mut Scope) -> f64 {
        scope.queries.insert("anim_time".to_string(), time);
        let mut at = match &self.time {
            Some(p) => p.value(scope),
            None => time,
        };
        if self.length > 0.0 {
            at = match self.ends {
                Ends::Repeats => at.rem_euclid(self.length),
                Ends::Once => at.clamp(0.0, self.length),
            };
        }
        scope.queries.insert("anim_time".to_string(), at);
        at
    }

    /// Adds what it does to what others did.
    pub(crate) fn add(&self, time: f64, weight: f64, scope: &mut Scope, to: &mut Pose) {
        self.moment(time, scope);
        let weight = weight * self.weight.as_ref().map_or(1.0, |w| w.value(scope));
        if weight != 0.0 {
            self.put(time, weight, scope, to);
        }
    }

    fn put(&self, time: f64, weight: f64, scope: &mut Scope, to: &mut Pose) {
        let at = self.moment(time, scope);
        for (bone, moves) in &self.bones {
            let now = to.entry(bone.clone()).or_insert(Posed::STILL);
            let (place, angles) = scope.bones.get(bone).copied().unwrap_or_default();
            let over = [0, 1, 2].map(|i| angles[i] + now.rotation[i]);
            if let Some(v) = &moves.rotation {
                let v = v.at(at, over, scope);
                for (i, r) in now.rotation.iter_mut().enumerate() {
                    *r = if self.alone { *r * (1.0 - weight) } else { *r } + v[i] * weight;
                }
            }
            if let Some(v) = &moves.position {
                let over = [0, 1, 2].map(|i| place[i] + now.position[i]);
                let v = v.at(at, over, scope);
                for (i, p) in now.position.iter_mut().enumerate() {
                    *p = if self.alone { *p * (1.0 - weight) } else { *p } + v[i] * weight;
                }
            }
            if let Some(v) = &moves.scale {
                let v = v.at(at, now.scale, scope);
                for (i, s) in now.scale.iter_mut().enumerate() {
                    let by = 1.0 + (v[i] - 1.0) * weight;
                    *s = if self.alone { by } else { *s * by };
                }
            }
            now.upright |= moves.upright;
        }
    }

    /// Where it puts each bone it moves, `time` seconds since it began.
    pub fn pose(&self, time: f64, scripts: &Scripts, bones: &Bones) -> Pose {
        let (_, mut scope) = self.scope(time, scripts, bones);
        let mut out = Pose::with_capacity(self.bones.len());
        // alone, it is seen whole
        self.put(time, 1.0, &mut scope, &mut out);
        out
    }

    /// Has it ended, so many seconds after it began? One that begins again never does.
    pub(crate) fn over(&self, time: f64) -> bool {
        self.ends == Ends::Once && self.time.is_none() && time >= self.length
    }

    /// Its time goes on by itself: it has a beginning and an end.
    pub fn lasts(&self) -> f64 {
        if self.time.is_some() {
            0.0
        } else {
            self.length
        }
    }

    pub(crate) fn programs<'a>(&'a self) -> impl Iterator<Item = &'a Program> {
        let channels = self
            .bones
            .iter()
            .flat_map(|(_, m)| [&m.rotation, &m.position, &m.scale])
            .flatten();
        channels
            .flat_map(|c| match c {
                Channel::Same(all) => all.iter().collect::<Vec<_>>(),
                Channel::Keys(keys) => {
                    let both = |k: &'a Key| k.pre.iter().chain(&k.post);
                    keys.iter().flat_map(both).collect()
                }
            })
            .chain(&self.time)
            .chain(&self.weight)
    }

    /// All it reads, what it has from its entity's scripts and they read included.
    fn asks(&self, scripts: &Scripts) -> BTreeSet<String> {
        let mut asks = BTreeSet::new();
        self.programs().for_each(|p| p.asks(&mut asks));
        // what comes later may be what something before it needs
        loop {
            let before = asks.len();
            for p in scripts.first.iter().chain(&scripts.each) {
                let mut sets = BTreeSet::new();
                p.sets(&mut sets);
                if !sets.is_disjoint(&asks) {
                    p.asks(&mut asks);
                }
            }
            if asks.len() == before {
                return asks;
            }
        }
    }

    /// What it asks of the game that is not known here, and so is 0: `query.is_angry`.
    pub fn unknown(&self, scripts: &Scripts) -> Vec<String> {
        let known = self
            .scope(0.0, &Scripts::default(), &Bones::default())
            .1
            .queries;
        let mut sets = BTreeSet::new();
        for p in scripts.first.iter().chain(&scripts.each) {
            p.sets(&mut sets);
        }
        let is_known = |a: &String| match a.strip_prefix("query.") {
            Some(name) => known.contains_key(name),
            None => sets.contains(a) || a.starts_with("temp.") || GIVEN.contains(&a.as_str()),
        };
        let asks = self.asks(scripts).into_iter();
        asks.filter(|a| !is_known(a)).collect()
    }

    /// Does it ask how far or how fast one goes?
    pub fn walks(&self, scripts: &Scripts) -> bool {
        if self.walker {
            return true;
        }
        let asks = self.asks(scripts);
        [
            "modified_distance_moved",
            "modified_move_speed",
            "walk_distance",
            "ground_speed",
        ]
        .iter()
        .any(|q| asks.contains(&format!("query.{q}")))
    }

    /// The bones it moves, in small letters.
    pub fn bones(&self) -> impl Iterator<Item = &str> {
        self.bones.iter().map(|(name, _)| name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn animation(body: &str) -> Animation {
        let text = format!(r#"{{"animations": {{"animation.A": {body}}}}}"#);
        find(&json::parse(&text).unwrap(), "animation.a").unwrap()
    }

    /// One bone, 8 over the ground, turned by 30 degrees.
    fn leg() -> Bones {
        Arc::new(HashMap::from([(
            "leg".to_string(),
            ([0.0, -16.0, 0.0], [30.0, 0.0, 0.0]),
        )]))
    }

    fn at(a: &Animation, time: f64) -> Posed {
        a.pose(time, &Scripts::default(), &leg())["leg"]
    }

    #[test]
    fn keyframes_are_gone_through_in_time() {
        let a = animation(
            r#"{"loop": true, "animation_length": 2, "bones": {"Leg": {
                "rotation": {"1.0": [10, "math.sin(90) * 20", 0], "0.0": [0, 0, 0],
                             "1.5": {"pre": [30, 0, 0], "post": [50, 0, 0]}},
                "scale": 2}}}"#,
        );
        assert_eq!(a.lasts(), 2.0);
        assert_eq!(at(&a, 0.5).rotation, [5.0, 10.0, 0.0]);
        assert_eq!(at(&a, 1.25).rotation, [20.0, 10.0, 0.0]);
        // past the last, as that one leaves it; and then again from the beginning
        assert_eq!(at(&a, 1.75).rotation, [50.0, 0.0, 0.0]);
        assert_eq!(at(&a, 2.5).rotation, [5.0, 10.0, 0.0]);
        assert_eq!(at(&a, 0.0).scale, [2.0; 3]);
        assert_eq!(at(&a, 0.0).position, [0.0; 3]);
    }

    #[test]
    fn a_curve_goes_through_its_keyframes_and_an_easing_ends_where_it_says() {
        let a = animation(
            r#"{"bones": {"leg": {"position": {
                "0": {"post": [0, 0, 0], "lerp_mode": "catmullrom"},
                "1": {"post": [10, 0, 0], "lerp_mode": "catmullrom"},
                "2": {"post": [0, 0, 0], "lerp_mode": "catmullrom"}}}}}"#,
        );
        assert_eq!((a.ends, a.lasts()), (Ends::Once, 2.0));
        for (time, x) in [(0.0, 0.0), (1.0, 10.0), (2.0, 0.0), (9.0, 0.0)] {
            assert!((at(&a, time).position[0] - x).abs() < 1e-9);
        }
        assert!(at(&a, 0.5).position[0] > 5.0, "{:?}", at(&a, 0.5));
        for place in ["In", "Out", "InOut"] {
            for c in [
                "Sine", "Quad", "Cubic", "Quart", "Quint", "Expo", "Circ", "Back", "Elastic",
                "Bounce",
            ] {
                let e = Easing::named(&format!("ease{place}{c}")).unwrap();
                assert!(e.at(0.0).abs() < 2e-3, "{e:?}");
                assert!((e.at(1.0) - 1.0).abs() < 2e-3, "{e:?}");
            }
        }
        assert_eq!(Easing::named("linear"), None);
    }

    /// The game's own `animation.quadruped.setup` and `.walk`, in short.
    #[test]
    fn expressions_move_bones_and_what_is_not_known_is_told() {
        let a = animation(
            r#"{"loop": true, "bones": {"leg": {"rotation": ["-this", "v.mine", "v.other"],
                "position": ["query.modified_distance_moved * 0 + query.is_angry", "-16 - this", "("]}}}"#,
        );
        assert_eq!(
            (a.lasts(), a.unread, a.walks(&Scripts::default())),
            (0.0, 1, true)
        );
        let entity = json::parse(
            r#"{"minecraft:client_entity": {"description": {"scripts":
                {"initialize": ["variable.mine = 4 + q.is_baby;"], "pre_animation": ["v.mine = v.mine + 1;"]}}}}"#,
        )
        .unwrap();
        let scripts = Scripts::read(&entity);
        let leg = a.pose(1.0, &scripts, &leg())["leg"];
        assert_eq!(leg.rotation, [-30.0, 5.0, 0.0]);
        assert_eq!(leg.position, [0.0; 3]);
        assert_eq!(
            a.unknown(&scripts),
            ["query.is_angry", "query.is_baby", "variable.other"]
        );
    }
}

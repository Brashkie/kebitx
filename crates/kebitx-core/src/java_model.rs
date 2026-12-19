//! Java block and item models: their parents applied, and the faces they draw.
//!
//! The rules were read off the game's own code (26.3, `resources/model/cuboid`):
//!
//! - a turn is about its `origin`: about one axis by `angle`, or about X, Y and then Z; `rescale`
//!   makes each axis larger by what the largest part of it shrank to, before the turn;
//! - a face with no `uv` shows the part of its texture that lies where it does; `rotation` turns the
//!   picture clockwise, a quarter at a time;
//! - what hangs from `builtin/generated` is its layers, each a sheet from 7.5 to 8.5 in Z, with an
//!   edge wherever a pixel that is drawn meets one that is not.
//!
//! A texture is 16 units a side, whatever its pixels.

use crate::codec::png::Rgba;
use crate::json::{self, Json};
use crate::mesh::{corners, Face, Place, Point, Side, SIDES};
use std::collections::BTreeMap;

/// A model with its parents applied.
#[derive(Debug, Default, Clone)]
pub struct Resolved {
    /// texture variable -> value (`#other` or a texture id), parents first
    pub textures: BTreeMap<String, String>,
    pub elements: Option<Vec<Json>>,
    pub display: BTreeMap<String, Json>,
    /// The chain ended in `builtin/generated`: a flat item sprite.
    pub generated: bool,
    /// It ended in `builtin/entity`: the game's code draws it.
    pub by_code: bool,
}

/// `minecraft:block/stone` or `block/stone` -> `assets/minecraft/models/block/stone.json`.
pub fn model_path(id: &str) -> Option<String> {
    asset(id, "models", "json")
}

/// `minecraft:block/stone` -> `assets/minecraft/textures/block/stone.png`.
pub fn texture_path(id: &str) -> Option<String> {
    asset(id, "textures", "png")
}

fn asset(id: &str, folder: &str, extension: &str) -> Option<String> {
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
    if path.is_empty() || path.contains("..") {
        return None;
    }
    Some(format!("assets/{ns}/{folder}/{path}.{extension}"))
}

/// The model at `path` with its parent chain applied (at most 32 deep: a
/// loop is an error, not a hang). `read` gives a file's bytes, of the pack or of the game.
pub fn resolve(path: &str, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Resolved, String> {
    let mut chain = Vec::new();
    let mut next = Some(path.to_string());
    let mut r = Resolved::default();
    while let Some(p) = next.take() {
        if chain.len() >= 32 {
            return Err("model parents loop or nest too deep".into());
        }
        let model = read(&p)
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok())
            .ok_or_else(|| format!("model not found: {p}"))?;
        if let Some(parent) = model.get("parent").and_then(Json::as_str) {
            match parent.trim_start_matches("minecraft:") {
                "builtin/generated" => r.generated = true,
                "builtin/entity" => r.by_code = true,
                other if other.starts_with("builtin/") => {}
                _ => next = Some(model_path(parent).ok_or("bad parent")?),
            }
        }
        chain.push(model);
    }
    for model in chain.iter().rev() {
        if let Some(t) = model.get("textures").and_then(Json::as_object) {
            for (k, v) in t.iter() {
                // since 26.x a texture may say more than its name
                if let Some(v) = v.as_str().or_else(|| v.get("sprite")?.as_str()) {
                    r.textures.insert(k.clone(), v.to_string());
                }
            }
        }
        if let Some(e) = model.get("elements").and_then(Json::as_array) {
            r.elements = Some(e.clone());
        }
        if let Some(d) = model.get("display").and_then(Json::as_object) {
            for (k, v) in d.iter() {
                r.display.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(r)
}

impl Resolved {
    /// `#side` followed to a texture id, if it ends in one.
    pub fn texture(&self, reference: &str) -> Option<String> {
        let mut cur = reference.to_string();
        for _ in 0..32 {
            match cur.strip_prefix('#') {
                Some(name) => cur = self.textures.get(name)?.clone(),
                None => return Some(cur),
            }
        }
        None
    }

    /// The textures of its layers, when it is a flat item.
    fn layers(&self) -> Vec<String> {
        (0..)
            .map_while(|i| self.textures.get(&format!("layer{i}")))
            .filter_map(|t| self.texture(t))
            .collect()
    }

    /// Has it a shape of its own to be seen?
    pub fn shows(&self) -> bool {
        self.elements.as_ref().is_some_and(|e| !e.is_empty())
            || (self.generated && self.elements.is_none() && !self.layers().is_empty())
    }

    /// Its faces, each with the texture it shows, by its number in the list that comes with
    /// them: a texture's id, or the name of one nobody says. `picture` gives a texture's pixels.
    pub fn faces(&self, picture: &dyn Fn(&str) -> Option<Rgba>) -> (Vec<Face>, Vec<String>) {
        let mut textures: Vec<String> = Vec::new();
        let mut number = |id: String| {
            textures.iter().position(|t| *t == id).unwrap_or_else(|| {
                textures.push(id);
                textures.len() - 1
            })
        };
        let mut out = Vec::new();
        let Some(elements) = &self.elements else {
            for (layer, id) in self.layers().into_iter().enumerate() {
                // an armour's trim is coloured by the game as it starts: no file has it
                if id.trim_start_matches("minecraft:").starts_with("trims/") {
                    continue;
                }
                let pixels = picture(&id);
                sheet(layer, number(id), pixels.as_ref(), &mut out);
            }
            return (out, textures);
        };
        for (cube, e) in elements.iter().enumerate() {
            let (Some(from), Some(to)) = (vec3(e.get("from")), vec3(e.get("to"))) else {
                continue;
            };
            let place = e.get("rotation").map_or(Place::STILL, turn);
            let faces = e.get("faces").and_then(Json::as_object);
            for (name, face) in faces.into_iter().flatten() {
                let Some(side) = SIDES.into_iter().find(|s| s.name() == name) else {
                    continue;
                };
                let asked = face.get("texture").and_then(Json::as_str).unwrap_or("#");
                // a variable may be written with no `#`
                let id = self
                    .texture(&format!("#{}", asked.trim_start_matches('#')))
                    .unwrap_or_else(|| asked.to_string());
                let [u0, v0, u1, v1] = vec4(face.get("uv")).unwrap_or(default_uv(side, from, to));
                let turns =
                    num(face.get("rotation")).map_or(0, |r| (r / 90.0).rem_euclid(4.0) as usize);
                let uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
                out.push(Face {
                    corners: corners((from, to), side).map(|p| place.apply(p)),
                    uv: [0, 1, 2, 3].map(|i| uv[(i + 4 - turns) % 4]),
                    side,
                    cube,
                    picture: number(id),
                });
            }
        }
        (out, textures)
    }
}

fn num(v: Option<&Json>) -> Option<f64> {
    match v? {
        Json::Num(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn vec3(v: Option<&Json>) -> Option<Point> {
    match v?.as_array()?.as_slice() {
        [x, y, z] => Some([num(Some(x))?, num(Some(y))?, num(Some(z))?]),
        _ => None,
    }
}

fn vec4(v: Option<&Json>) -> Option<[f64; 4]> {
    match v?.as_array()?.as_slice() {
        [a, b, c, d] => Some([num(Some(a))?, num(Some(b))?, num(Some(c))?, num(Some(d))?]),
        _ => None,
    }
}

/// An element's `rotation`.
fn turn(r: &Json) -> Place {
    let origin = vec3(r.get("origin")).unwrap_or([8.0; 3]);
    let of = |key: &str| num(r.get(key)).unwrap_or(0.0);
    let angles = match (r.get("axis").and_then(Json::as_str), of("angle")) {
        (Some("x"), a) => [a, 0.0, 0.0],
        (Some("y"), a) => [0.0, a, 0.0],
        (Some("z"), a) => [0.0, 0.0, a],
        _ => [of("x"), of("y"), of("z")],
    };
    let mut scale = [1.0; 3];
    if r.get("rescale") == Some(&Json::Bool(true)) {
        let bare = Place::around([0.0; 3], angles, scale);
        for (i, s) in scale.iter_mut().enumerate() {
            let mut axis = [0.0; 3];
            axis[i] = 1.0;
            let long = bare
                .apply(axis)
                .map(f64::abs)
                .into_iter()
                .fold(0.0, f64::max);
            *s = 1.0 / long.max(0.1);
        }
    }
    Place::around(origin, angles, scale)
}

/// The UV of a face that says none: the element's own extent.
fn default_uv(side: Side, f: Point, t: Point) -> [f64; 4] {
    match side {
        Side::North => [16.0 - t[0], 16.0 - t[1], 16.0 - f[0], 16.0 - f[1]],
        Side::South => [f[0], 16.0 - t[1], t[0], 16.0 - f[1]],
        Side::East => [16.0 - t[2], 16.0 - t[1], 16.0 - f[2], 16.0 - f[1]],
        Side::West => [f[2], 16.0 - t[1], t[2], 16.0 - f[1]],
        Side::Up => [f[0], f[2], t[0], t[2]],
        Side::Down => [f[0], 16.0 - t[2], t[0], 16.0 - f[2]],
    }
}

/// A layer of a flat item: its two sides, and its edges. Pixels in a row share one.
fn sheet(layer: usize, picture: usize, pixels: Option<&Rgba>, out: &mut Vec<Face>) {
    let mut add = |from: Point, to: Point, side: Side, [u0, v0, u1, v1]: [f64; 4]| {
        out.push(Face {
            corners: corners((from, to), side),
            uv: [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            side,
            cube: layer,
            picture,
        });
    };
    let (low, high) = ([0.0, 0.0, 7.5], [16.0, 16.0, 8.5]);
    add(low, high, Side::South, [0.0, 0.0, 16.0, 16.0]);
    add(low, high, Side::North, [16.0, 0.0, 0.0, 16.0]);
    let Some(p) = pixels else { return };
    // where a line has to have an edge: drawn here, and not at its side
    let solid = |x: i64, y: i64| {
        (0..i64::from(p.width)).contains(&x)
            && (0..i64::from(p.height)).contains(&y)
            && p.pixel(x as u32, y as u32)[3] > 0
    };
    let (w, h) = (i64::from(p.width), i64::from(p.height));
    let (px, py) = (16.0 / w as f64, 16.0 / h as f64);
    let runs = |lines: i64,
                long: i64,
                edge: &dyn Fn(i64, i64) -> bool,
                add: &mut dyn FnMut(f64, f64, f64)| {
        for line in 0..lines {
            let mut from = None;
            for i in 0..=long {
                match (i < long && edge(line, i), from) {
                    (true, None) => from = Some(i),
                    (false, Some(start)) => {
                        add(line as f64, start as f64, i as f64);
                        from = None;
                    }
                    _ => {}
                }
            }
        }
    };
    for (side, by) in [(Side::Up, -1), (Side::Down, 1)] {
        runs(
            h,
            w,
            &|y, x| solid(x, y) && !solid(x, y + by),
            &mut |y, a, b| {
                let edge = 16.0 - (y + if by < 0 { 0.0 } else { 1.0 }) * py;
                let (from, to) = ([a * px, edge, 7.5], [b * px, edge, 8.5]);
                add(from, to, side, [a * px, y * py, b * px, (y + 1.0) * py]);
            },
        );
    }
    for (side, by) in [(Side::West, -1), (Side::East, 1)] {
        runs(
            w,
            h,
            &|x, y| solid(x, y) && !solid(x + by, y),
            &mut |x, a, b| {
                let edge = (x + if by < 0 { 0.0 } else { 1.0 }) * px;
                let (from, to) = ([edge, 16.0 - b * py, 7.5], [edge, 16.0 - a * py, 8.5]);
                add(from, to, side, [x * px, a * py, (x + 1.0) * px, b * py]);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(files: &[(&str, &str)], id: &str) -> Result<Resolved, String> {
        resolve(&model_path(id).unwrap(), &|path| {
            let found = files
                .iter()
                .find(|(id, _)| model_path(id).as_deref() == Some(path));
            found.map(|(_, text)| text.as_bytes().to_vec())
        })
    }

    #[test]
    fn a_block_takes_its_shape_from_its_parent_and_its_textures_from_itself() {
        let files = [
            (
                "mod:block/a",
                r##"{"parent": "block/cube", "textures": {"all": {"sprite": "mod:block/a", "force_translucent": true}}}"##,
            ),
            (
                "block/cube",
                r##"{"textures": {"side": "#all"}, "elements": [{"from": [0, 0, 0], "to": [16, 8, 16],
                "faces": {"north": {"texture": "#side"}, "up": {"texture": "#side", "uv": [0, 0, 8, 4], "rotation": 90},
                          "east": {"texture": "#none"}}}]}"##,
            ),
            ("block/loop", r##"{"parent": "block/loop"}"##),
        ];
        let r = of(&files, "mod:block/a").unwrap();
        assert!(r.shows() && !r.generated);
        let (faces, textures) = r.faces(&|_| None);
        assert_eq!(textures, ["#none", "mod:block/a"]);
        let side = |s: Side| faces.iter().find(|f| f.side == s).unwrap();
        // half a block high: the lower half of its texture
        assert_eq!(side(Side::North).uv[0], [0.0, 8.0]);
        assert_eq!(side(Side::North).corners[0], [16.0, 8.0, 0.0]);
        // turned clockwise: what was at the bottom left is at the top left
        assert_eq!(side(Side::Up).uv[0], [0.0, 4.0]);
        assert_eq!((side(Side::East).picture, side(Side::Up).picture), (0, 1));
        assert!(of(&files, "block/loop").is_err() && of(&files, "block/nothing").is_err());
    }

    /// The game's `block/cross`: two sheets that, turned by 45 degrees, reach the corners.
    #[test]
    fn what_is_rescaled_reaches_as_far_as_before() {
        let files = [(
            "block/cross",
            r##"{"elements": [{"from": [0, 0, 8], "to": [16, 16, 8],
            "rotation": {"origin": [8, 8, 8], "axis": "y", "angle": 45, "rescale": true},
            "faces": {"north": {"texture": "#cross"}}}]}"##,
        )];
        let (faces, _) = of(&files, "block/cross").unwrap().faces(&|_| None);
        let [x, y, z] = faces[0].corners[0];
        // turned about Y, what was at +X goes to -Z
        assert!(
            (x - 16.0).abs() + (y - 16.0).abs() + z.abs() < 1e-9,
            "{:?}",
            faces[0].corners
        );
    }

    #[test]
    fn a_flat_item_has_an_edge_where_its_picture_ends() {
        let files = [(
            "item/dot",
            r#"{"parent": "builtin/generated", "textures": {"layer0": "item/dot"}}"#,
        )];
        let r = of(&files, "item/dot").unwrap();
        assert!(r.shows());
        let mut p = Rgba::new(16, 16);
        // two pixels side by side, at (3, 5) and (4, 5)
        for x in [3, 4] {
            p.pixels[(5 * 16 + x) * 4 + 3] = 255;
        }
        let (faces, _) = r.faces(&|_| Some(p.clone()));
        assert_eq!(faces.len(), 2 + 4);
        let up = faces.iter().find(|f| f.side == Side::Up).unwrap();
        assert_eq!(up.corners[0], [3.0, 11.0, 7.5]);
        assert_eq!(up.corners[2], [5.0, 11.0, 8.5]);
        assert_eq!((up.uv[0], up.uv[2]), ([3.0, 5.0], [5.0, 6.0]));
        let east = faces.iter().find(|f| f.side == Side::East).unwrap();
        assert_eq!(east.corners[0], [5.0, 11.0, 8.5]);
    }
}

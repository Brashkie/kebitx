//! What a model shows, pixel by pixel: the checks that need the picture and the faces at once.
//!
//! - **Faces that fight**: two faces in the same plane, looking the same way, one over the other, that
//!   show different colours there. Which one is seen changes from pixel to pixel and from frame to
//!   frame: it flickers.
//! - **Cubes with nothing painted**: every pixel their faces show is fully transparent.
//! - **Damaged images**: what they hold cannot be read as a picture.
//! - **Frames that are not there**: a flipbook that asks for more frames than its image has.
//!
//! Precision first. Faces are only compared inside one bone and between cubes that are not turned,
//! where both planes are the same number in the file; a part of them that another cube covers is not
//! counted, since nobody sees it. Box UVs of fractional sizes round in ways the format leaves open,
//! so those cubes are left out.

use crate::codec::png::Rgba;
use crate::codec::{png, tga};
use crate::filesystem::all_files;
use crate::graphics::GraphicsIssue;
use crate::image::{probe, Format};
use crate::json::{self, Json};
use crate::manifest::Pack;
use crate::mesh::{bounds, side_turns, side_uv, Side, SIDES};
use crate::par::par_map;
use crate::parser::model::{Cube, CubeUv, ModelDef};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Planes closer than this are one, in the model's units.
const SAME_PLANE: f64 = 1e-4;
/// The least two faces have to share, in square units, to be seen.
const LEAST_SHARED: f64 = 0.05;
/// How many points of what two faces share are looked at, a side.
const MOST_POINTS: usize = 24;

/// The picture in a file, whatever its name says it is. `Ok(None)`: a kind that is not read here.
pub fn load(file: &Path) -> Result<Option<Rgba>, String> {
    // read once, and told what it is by its own bytes
    let bytes = match crate::snapshot::read(file) {
        Ok(bytes) => bytes,
        // as before: not an image that can be opened is no image, and one that can, damage
        Err(e) => return probe(file).map_or(Ok(None), |_| Err(e.to_string())),
    };
    let Some(info) = crate::image::probe_bytes(file, &bytes) else {
        return Ok(None);
    };
    let picture = match info.format {
        Format::Png => png::decode(&bytes),
        Format::Tga => tga::decode(&bytes),
        Format::Jpeg => return Ok(None),
    };
    match picture {
        Ok(p) => Ok(Some(p)),
        Err(e) if e.contains("not supported") || e.contains("out of range") => Ok(None),
        Err(e) => Err(e),
    }
}

/// The picture in some bytes, whatever kind it is; `None` if it cannot be read here.
pub fn from_bytes(bytes: &[u8]) -> Option<Rgba> {
    if bytes.starts_with(b"\x89PNG") {
        png::decode(bytes).ok()
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        crate::codec::jpeg::decode(bytes).ok()
    } else {
        tga::decode(bytes).ok()
    }
}

/// The images of a pack whose pixels cannot be read.
pub fn damaged(packs: &[&Pack]) -> Vec<GraphicsIssue> {
    let files: Vec<(&Pack, PathBuf)> = packs
        .iter()
        .flat_map(|p| {
            all_files(&p.root.join("textures"))
                .into_iter()
                .map(move |f| (*p, f))
        })
        .filter(|(_, f)| {
            f.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("tga"))
        })
        .collect();
    let found = par_map(&files, |(p, f)| {
        let why = match load(f) {
            // a checksum that does not match is not looked at by every reader
            Err(e) if !e.contains("CRC mismatch") => e,
            _ => return None,
        };
        Some(GraphicsIssue::DamagedImage {
            file: format!("{}/{}", p.folder, inside(p, f)),
            why,
            image: f.clone(),
        })
    });
    found.into_iter().flatten().collect()
}

fn inside(pack: &Pack, file: &Path) -> String {
    file.strip_prefix(&pack.root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Flipbooks that name a frame their image does not reach. `images` finds a texture's file.
pub fn flipbooks(packs: &[&Pack], images: &HashMap<String, PathBuf>) -> Vec<GraphicsIssue> {
    let mut out = Vec::new();
    for p in packs {
        let Some(root) =
            crate::snapshot::read_to_string(p.root.join("textures/flipbook_textures.json"))
                .ok()
                .and_then(|s| json::parse(&s).ok())
        else {
            continue;
        };
        for entry in root.as_array().into_iter().flatten() {
            let (Some(texture), Some(frames)) = (
                entry.get("flipbook_texture").and_then(Json::as_str),
                entry.get("frames").and_then(Json::as_array),
            ) else {
                continue;
            };
            let last = frames
                .iter()
                .filter_map(|f| match f {
                    Json::Num(n) if *n >= 0.0 => Some(*n as u64),
                    _ => None,
                })
                .max();
            let Some(file) = images.get(&crate::filesystem::asset_stem(texture)) else {
                continue;
            };
            let (Some(last), Some(info)) = (last, probe(file)) else {
                continue;
            };
            let there = u64::from(info.height / info.width.max(1));
            if there > 0 && last >= there {
                out.push(GraphicsIssue::FlipbookFrames {
                    texture: texture.to_string(),
                    there,
                    asked: last + 1,
                    image: file.clone(),
                });
            }
        }
    }
    out
}

/// Are all this cube's places on the canvas certain?
fn certain(cube: &Cube) -> bool {
    !matches!(cube.uv, Some(CubeUv::Box(_))) || cube.size.iter().all(|s| s.fract() == 0.0)
}

/// The cubes of a model none of whose pixels is painted in any of these pictures. One with
/// a face outside the picture is left out: what shows there is not known.
pub fn unpainted(model: &ModelDef, pictures: &[&Rgba]) -> Vec<usize> {
    let Some([tw, th]) = model.texture_size.filter(|s| s[0] > 0.0 && s[1] > 0.0) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let cubes = model.bones.iter().flat_map(|b| &b.cubes);
    for (number, cube) in cubes.enumerate().filter(|(_, c)| certain(c)) {
        let sides: Vec<_> = SIDES.iter().filter_map(|s| side_uv(cube, *s)).collect();
        let empty = !sides.is_empty()
            && pictures.iter().all(|p| {
                sides.iter().all(|(a, b)| {
                    let (sx, sy) = (f64::from(p.width) / tw, f64::from(p.height) / th);
                    let (x0, x1) = (a[0].min(b[0]) * sx, a[0].max(b[0]) * sx);
                    let (y0, y1) = (a[1].min(b[1]) * sy, a[1].max(b[1]) * sy);
                    if x0 < 0.0 || y0 < 0.0 || x1 > f64::from(p.width) || y1 > f64::from(p.height) {
                        return false;
                    }
                    // every pixel it touches, even by an edge
                    (y0.floor() as u32..y1.ceil() as u32).all(|y| {
                        (x0.floor() as u32..x1.ceil() as u32).all(|x| p.pixel(x, y)[3] == 0)
                    })
                })
            });
        if empty {
            out.push(number);
        }
    }
    out
}

/// A face of a cube that is not turned, flat on its plane.
struct Flat<'a> {
    cube: &'a Cube,
    number: usize,
    side: Side,
    plane: f64,
    low: [f64; 2],
    high: [f64; 2],
}

/// The two axes of a side's plane.
fn across(side: Side) -> (usize, usize) {
    match side.axis().0 {
        0 => (2, 1),
        1 => (0, 2),
        _ => (0, 1),
    }
}

impl Flat<'_> {
    /// The colour it shows at a point of its plane.
    fn color(&self, at: [f64; 2], size: [f64; 2], picture: &Rgba) -> Option<[u8; 4]> {
        let (a, b) = side_uv(self.cube, self.side)?;
        let part = |k: usize| (at[k] - self.low[k]) / (self.high[k] - self.low[k]);
        // from the top left corner, as the face is seen from outside
        let (right, down) = match self.side {
            Side::North | Side::East => (1.0 - part(0), 1.0 - part(1)),
            Side::South | Side::West => (part(0), 1.0 - part(1)),
            Side::Up => (part(0), part(1)),
            Side::Down => (part(0), 1.0 - part(1)),
        };
        // and from the corner of its picture, which may be turned on it
        let (right, down) = match side_turns(self.cube, self.side) {
            1 => (down, 1.0 - right),
            2 => (1.0 - right, 1.0 - down),
            3 => (1.0 - down, right),
            _ => (right, down),
        };
        let u = (a[0] + (b[0] - a[0]) * right) / size[0] * f64::from(picture.width);
        let v = (a[1] + (b[1] - a[1]) * down) / size[1] * f64::from(picture.height);
        (u >= 0.0 && v >= 0.0 && u < f64::from(picture.width) && v < f64::from(picture.height))
            .then(|| picture.pixel(u as u32, v as u32))
    }
}

/// The cubes whose faces fight, and the bone of the first; from how many pairs of faces.
pub struct Fight {
    pub pairs: usize,
    pub bone: String,
    pub cubes: Vec<usize>,
    /// Each pair: the one that should be in front, and the one behind it. The smaller face goes in
    /// front, or nothing of it would be seen; of two alike, the one written later.
    pub order: Vec<(usize, usize)>,
}

/// See the top of the file.
pub fn fighting(model: &ModelDef, picture: &Rgba) -> Option<Fight> {
    let size = model.texture_size.filter(|s| s.iter().all(|v| *v > 0.0))?;
    let mut found = Fight {
        pairs: 0,
        bone: String::new(),
        cubes: Vec::new(),
        order: Vec::new(),
    };
    let mut first = 0;
    for bone in &model.bones {
        let numbered = || bone.cubes.iter().enumerate().map(|(i, c)| (first + i, c));
        let still: Vec<(usize, &Cube)> = numbered()
            .filter(|(_, c)| c.rotation == [0.0; 3] && c.size.iter().all(|s| *s >= 0.0))
            .collect();
        first += bone.cubes.len();
        // faces by their side and plane: only those can meet
        let mut planes: HashMap<(Side, i64), Vec<Flat>> = HashMap::new();
        for (number, cube) in still.iter().filter(|(_, c)| certain(c)) {
            let (low, high) = bounds(cube);
            for side in SIDES.into_iter().filter(|s| side_uv(cube, *s).is_some()) {
                let (axis, up) = side.axis();
                let (i, j) = across(side);
                let plane = if up { high[axis] } else { low[axis] };
                planes
                    .entry((side, (plane / SAME_PLANE).round() as i64))
                    .or_default()
                    .push(Flat {
                        cube,
                        number: *number,
                        side,
                        plane,
                        low: [low[i], low[j]],
                        high: [high[i], high[j]],
                    });
            }
        }
        let mut keys: Vec<_> = planes.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let faces = &planes[&key];
            for (n, a) in faces.iter().enumerate() {
                for b in &faces[n + 1..] {
                    if fight(a, b, size, picture, &still) {
                        found.pairs += 1;
                        if found.bone.is_empty() {
                            found.bone.clone_from(&bone.name);
                        }
                        found.cubes.extend([a.number, b.number]);
                        let size = |f: &Flat| (f.high[0] - f.low[0]) * (f.high[1] - f.low[1]);
                        let (a_first, numbers) = (size(a) < size(b) - 1e-9, (a.number, b.number));
                        let later = numbers.0 > numbers.1 && size(a) <= size(b) + 1e-9;
                        found.order.push(if a_first || later {
                            numbers
                        } else {
                            (numbers.1, numbers.0)
                        });
                    }
                }
            }
        }
    }
    found.cubes.sort_unstable();
    found.cubes.dedup();
    (found.pairs > 0).then_some(found)
}

/// Do these two show different colours somewhere both are seen?
fn fight(a: &Flat, b: &Flat, size: [f64; 2], picture: &Rgba, all: &[(usize, &Cube)]) -> bool {
    let low = [a.low[0].max(b.low[0]), a.low[1].max(b.low[1])];
    let high = [a.high[0].min(b.high[0]), a.high[1].min(b.high[1])];
    let shared = [high[0] - low[0], high[1] - low[1]];
    if shared[0] <= 0.0 || shared[1] <= 0.0 || shared[0] * shared[1] < LEAST_SHARED {
        return false;
    }
    let (axis, up) = a.side.axis();
    let (i, j) = across(a.side);
    // just in front of them: is it inside another cube?
    let front = a.plane + if up { 0.01 } else { -0.01 };
    let covered = |at: [f64; 2]| {
        all.iter().any(|(number, c)| {
            let (l, h) = bounds(c);
            *number != a.number
                && *number != b.number
                && front > l[axis]
                && front < h[axis]
                && at[0] > l[i]
                && at[0] < h[i]
                && at[1] > l[j]
                && at[1] < h[j]
        })
    };
    let steps = shared.map(|s| ((s * 2.0).ceil() as usize).clamp(1, MOST_POINTS));
    (0..steps[0]).any(|x| {
        (0..steps[1]).any(|y| {
            let at = [
                low[0] + shared[0] * (x as f64 + 0.5) / steps[0] as f64,
                low[1] + shared[1] * (y as f64 + 0.5) / steps[1] as f64,
            ];
            match (a.color(at, size, picture), b.color(at, size, picture)) {
                (Some(p), Some(q)) => p[3] > 0 && q[3] > 0 && apart(p, q) && !covered(at),
                _ => false,
            }
        })
    })
}

/// Colours an eye tells apart.
fn apart(p: [u8; 4], q: [u8; 4]) -> bool {
    (0..3).any(|i| p[i].abs_diff(q[i]) > 24)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::model::Bone;

    fn cube(origin: [f64; 3], size: [f64; 3], uv: [f64; 2]) -> Cube {
        Cube {
            origin,
            size,
            uv: Some(CubeUv::Box(uv)),
            inflate: 0.0,
            pivot: None,
            rotation: [0.0; 3],
            mirror: false,
        }
    }

    fn model(cubes: Vec<Cube>) -> ModelDef {
        ModelDef {
            identifier: "geometry.t".into(),
            texture_size: Some([32.0, 32.0]),
            bones: vec![Bone {
                name: "body".into(),
                parent: None,
                pivot: [0.0; 3],
                rotation: [0.0; 3],
                bind_pose: [0.0; 3],
                scale: [1.0; 3],
                inflate: None,
                cubes,
            }],
            parent: None,
        }
    }

    /// The left half red, the right half blue.
    fn two_colours() -> Rgba {
        let mut p = Rgba::new(32, 32);
        for (i, px) in p.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px = if i % 32 < 16 {
                [200, 0, 0, 255]
            } else {
                [0, 0, 200, 255]
            };
        }
        p
    }

    #[test]
    fn two_faces_in_one_plane_fight_only_if_it_is_seen() {
        let p = two_colours();
        let red = cube([0.0, 0.0, 0.0], [4.0, 4.0, 4.0], [0.0, 0.0]);
        // half over it, its top and its sides at the same height
        let blue = cube([2.0, 0.0, 0.0], [4.0, 4.0, 4.0], [16.0, 0.0]);
        let f = fighting(&model(vec![red.clone(), blue.clone()]), &p).expect("they fight");
        assert_eq!((f.cubes.clone(), f.bone.as_str()), (vec![0, 1], "body"));
        assert_eq!(f.pairs, 4, "up, down, north and south");
        assert_eq!(f.order, [(1, 0); 4], "alike: the later one in front");
        // a detail painted on something larger goes in front of it, wherever it is written
        let small = cube([1.0, 1.0, 0.0], [2.0, 2.0, 1.0], [16.0, 0.0]);
        let f = fighting(&model(vec![small, red.clone()]), &p).expect("they fight");
        assert_eq!(f.order, [(0, 1)]);

        // the same colour: nobody can tell which is in front
        let same = cube([2.0, 0.0, 0.0], [4.0, 4.0, 4.0], [0.0, 8.0]);
        assert!(fighting(&model(vec![red.clone(), same]), &p).is_none());
        // side by side: they share an edge and no more
        let beside = cube([4.0, 0.0, 0.0], [4.0, 4.0, 4.0], [16.0, 0.0]);
        assert!(fighting(&model(vec![red.clone(), beside]), &p).is_none());
        // one a little larger, as a layer over another is made
        let mut over = blue.clone();
        over.inflate = 0.25;
        assert!(fighting(&model(vec![red.clone(), over]), &p).is_none());
        // and all of it inside a third one
        let cover = cube([-1.0, -1.0, -1.0], [9.0, 6.0, 6.0], [0.0, 0.0]);
        assert!(fighting(&model(vec![red, blue, cover]), &p).is_none());
    }

    #[test]
    fn a_cube_with_nothing_painted_is_told_from_one_with_a_single_pixel() {
        let m = model(vec![
            cube([0.0; 3], [2.0, 2.0, 2.0], [0.0, 0.0]),
            cube([9.0, 0.0, 0.0], [2.0, 2.0, 2.0], [16.0, 16.0]),
        ]);
        let mut p = Rgba::new(64, 64); // twice the canvas
        assert_eq!(unpainted(&m, &[&p]), [0, 1]);
        // the front of the second: canvas (18, 18)
        let i = (37 * 64 + 37) * 4;
        p.pixels[i + 3] = 1;
        assert_eq!(unpainted(&m, &[&p]), [0]);
        assert_eq!(unpainted(&m, &[&Rgba::new(32, 32), &p]), [0]);
    }
}

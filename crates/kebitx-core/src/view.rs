//! A model or an image drawn into memory, for a window to show: the model from any side, and its
//! texture with what each cube takes of it. No graphics card and no library: triangles, a depth for
//! each pixel, and the texture's own pixels, as the game shows them.

use crate::codec::png::Rgba;
use crate::json;
use crate::mesh::{faces, side_uv, Face, SIDES};
use crate::parser::model::{parse_models, ModelDef};
use crate::pixels::load;
use std::collections::HashSet;
use std::path::Path;

/// The largest picture drawn, a side: more is asked by mistake.
const MOST_SIDE: usize = 4096;

/// What can be seen, kept ready to be drawn again and again.
pub struct View {
    faces: Vec<Face>,
    picture: Option<Rgba>,
    canvas: [f64; 2],
    /// The cubes to point out, by number.
    marked: HashSet<usize>,
    /// What those take of the canvas.
    marks: Vec<[f64; 4]>,
    middle: [f64; 3],
    radius: f64,
}

/// From where it is looked at. For an image, `turn` and `tilt` are how far it is moved, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub turn: f64,
    pub tilt: f64,
    pub zoom: f64,
}

/// What a finding or a list says can be seen: `model|file|identifier|image|cubes` or `image|file`.
pub fn model_key(file: &Path, geometry: &str, image: Option<&Path>, cubes: &[usize]) -> String {
    let cubes: Vec<String> = cubes.iter().take(2000).map(usize::to_string).collect();
    format!(
        "model|{}|{geometry}|{}|{}",
        file.display(),
        image.map(|i| i.display().to_string()).unwrap_or_default(),
        cubes.join(",")
    )
}

pub fn image_key(file: &Path) -> String {
    format!("image|{}", file.display())
}

impl View {
    /// Opens what one of the keys above says.
    pub fn open(key: &str) -> Option<View> {
        let mut parts = key.split('|');
        match (parts.next()?, Path::new(parts.next()?)) {
            ("image", file) => {
                let picture = load(file).ok()??;
                let canvas = [f64::from(picture.width), f64::from(picture.height)];
                Some(View {
                    faces: Vec::new(),
                    picture: Some(picture),
                    canvas,
                    marked: HashSet::new(),
                    marks: Vec::new(),
                    middle: [0.0; 3],
                    radius: 1.0,
                })
            }
            ("model", file) => {
                let geometry = parts.next()?;
                let image = parts.next().filter(|i| !i.is_empty());
                let marked = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|n| n.parse().ok())
                    .collect();
                let text = crate::snapshot::read_to_string(file).ok()?;
                let models = parse_models(&json::parse(&text).ok()?);
                let model = whole(&models, geometry)?;
                let picture = image.and_then(|i| load(Path::new(i)).ok().flatten());
                View::of(&model, picture, marked)
            }
            _ => None,
        }
    }

    fn of(model: &ModelDef, picture: Option<Rgba>, marked: HashSet<usize>) -> Option<View> {
        let faces = faces(model);
        let canvas = model
            .texture_size
            .filter(|s| s.iter().all(|v| *v > 0.0))
            .or_else(|| {
                let p = picture.as_ref()?;
                Some([f64::from(p.width), f64::from(p.height)])
            })
            .unwrap_or([64.0, 64.0]);
        let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in faces.iter().flat_map(|f| &f.corners) {
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        if faces.is_empty() || !low.iter().chain(&high).all(|v| v.abs() < 1e6) {
            return None;
        }
        let middle = [0, 1, 2].map(|i| (low[i] + high[i]) / 2.0);
        let radius = faces
            .iter()
            .flat_map(|f| &f.corners)
            .map(|p| (0..3).map(|i| (p[i] - middle[i]).powi(2)).sum::<f64>())
            .fold(0.01, f64::max)
            .sqrt();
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
        Some(View {
            faces,
            picture,
            canvas,
            marked,
            marks,
            middle,
            radius,
        })
    }

    pub fn has_model(&self) -> bool {
        !self.faces.is_empty()
    }

    pub fn has_image(&self) -> bool {
        self.picture.is_some() || !self.marks.is_empty()
    }

    /// The model in `out`, `wide` by its length, as 0xRRGGBB, over `ground`.
    pub fn draw_model(&self, camera: Camera, ground: u32, wide: usize, out: &mut [u32]) {
        let Some(tall) = height(wide, out) else {
            return;
        };
        // drawn twice as large, and each pixel the mean of four: no steps along the edges
        let (w, h) = (wide * 2, tall * 2);
        let mut big = Layer {
            w,
            h,
            color: vec![ground; w * h],
            depth: vec![0.0; w * h],
        };
        let zoom = camera.zoom.clamp(0.2, 40.0);
        let (st, ct) = camera.turn.to_radians().sin_cos();
        let (sp, cp) = camera.tilt.to_radians().sin_cos();
        let far = self.radius * 4.0;
        let lens = w.min(h) as f64 / 2.0 * far / self.radius * 0.94 * zoom;
        let turned = |p: [f64; 3]| {
            let [x, y, z] = [0, 1, 2].map(|i| p[i] - self.middle[i]);
            let (x, z) = (x * ct + z * st, z * ct - x * st);
            [x, y * cp - z * sp, y * sp + z * cp]
        };
        // what is seen through is drawn after what is not
        for through in [false, true] {
            for face in &self.faces {
                let at = face.corners.map(turned);
                let side = |a: [f64; 3], b: [f64; 3]| [0, 1, 2].map(|i| b[i] - a[i]);
                let n = cross(side(at[0], at[3]), side(at[0], at[1]));
                let long = n.iter().map(|v| v * v).sum::<f64>().sqrt();
                // lit from above, a little from the left, and from where one looks
                let light = if long > 0.0 {
                    (n[0] * -0.25 + n[1] * 0.75 + n[2] * 0.6).abs() / long
                } else {
                    1.0
                };
                let marked = self.marked.contains(&face.cube);
                let paint = Paint {
                    view: self,
                    light: 0.45 + 0.55 * light.min(1.0),
                    marked,
                    faded: !marked && !self.marked.is_empty(),
                    through,
                };
                let corner = |i: usize| {
                    let near = 1.0 / (far - at[i][2]).max(self.radius * 0.05);
                    Corner {
                        x: w as f64 / 2.0 + at[i][0] * lens * near,
                        y: h as f64 / 2.0 - at[i][1] * lens * near,
                        near,
                        u: face.uv[i][0] * near,
                        v: face.uv[i][1] * near,
                    }
                };
                let c = [corner(0), corner(1), corner(2), corner(3)];
                big.triangle([&c[0], &c[1], &c[2]], &paint);
                big.triangle([&c[0], &c[2], &c[3]], &paint);
            }
        }
        for (y, row) in out.chunks_exact_mut(wide).enumerate() {
            for (x, p) in row.iter_mut().enumerate() {
                let at = y * 2 * w + x * 2;
                *p = mean([
                    big.color[at],
                    big.color[at + 1],
                    big.color[at + w],
                    big.color[at + w + 1],
                ]);
            }
        }
    }

    /// The image in `out`, each of its pixels a square, with what the marked cubes take of it.
    pub fn draw_image(&self, camera: Camera, ground: u32, wide: usize, out: &mut [u32]) {
        let Some(tall) = height(wide, out) else {
            return;
        };
        out.fill(ground);
        // with no image known, where it would be
        let size = match &self.picture {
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
                let color = match &self.picture {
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

const MARK: u32 = 0x00ff_3b5c;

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
            if !out
                .bones
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(&bone.name))
            {
                out.bones.push(bone.clone());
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

struct Corner {
    x: f64,
    y: f64,
    /// One over how far it is: what is linear on the screen.
    near: f64,
    u: f64,
    v: f64,
}

struct Paint<'a> {
    view: &'a View,
    light: f64,
    marked: bool,
    faded: bool,
    through: bool,
}

impl Paint<'_> {
    /// The colour at a place of the canvas and how opaque; `None` where nothing is.
    fn at(&self, u: f64, v: f64) -> Option<(u32, u32)> {
        let canvas = self.view.canvas;
        let (color, alpha) = match &self.view.picture {
            None => (0x00b9_b4c8, 255),
            Some(p) => {
                let x = (u / canvas[0] * f64::from(p.width)).floor();
                let y = (v / canvas[1] * f64::from(p.height)).floor();
                if x < 0.0 || y < 0.0 || x >= f64::from(p.width) || y >= f64::from(p.height) {
                    // outside the image: the colours the game has for what is missing
                    let odd = (u.floor() as i64 + v.floor() as i64) & 1 == 1;
                    (if odd { 0x0000_0000 } else { 0x00f8_00f8 }, 255)
                } else {
                    let c = p.pixel(x as u32, y as u32);
                    (rgb(c), u32::from(c[3]))
                }
            }
        };
        // a marked cube with nothing painted is still shown, faintly
        let alpha = if self.marked { alpha.max(110) } else { alpha };
        if alpha < 8 || (alpha < 250) != self.through {
            return None;
        }
        let lit = |s: u32| ((f64::from(color >> s & 255) * self.light) as u32).min(255) << s;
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

struct Layer {
    w: usize,
    h: usize,
    color: Vec<u32>,
    depth: Vec<f32>,
}

impl Layer {
    fn triangle(&mut self, [a, b, c]: [&Corner; 3], paint: &Paint) {
        let whole = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
        if whole.abs() < 1e-9 || !whole.is_finite() {
            return;
        }
        let edge = |v: f64, most: usize| v.clamp(0.0, most as f64) as usize;
        let (x0, x1) = (a.x.min(b.x).min(c.x), a.x.max(b.x).max(c.x));
        let (y0, y1) = (a.y.min(b.y).min(c.y), a.y.max(b.y).max(c.y));
        for y in edge(y0.floor(), self.h)..edge(y1.ceil(), self.h) {
            let py = y as f64 + 0.5;
            for x in edge(x0.floor(), self.w)..edge(x1.ceil(), self.w) {
                let px = x as f64 + 0.5;
                let q = ((px - a.x) * (c.y - a.y) - (c.x - a.x) * (py - a.y)) / whole;
                let r = ((b.x - a.x) * (py - a.y) - (px - a.x) * (b.y - a.y)) / whole;
                let p = 1.0 - q - r;
                if p < 0.0 || q < 0.0 || r < 0.0 {
                    continue;
                }
                let near = a.near * p + b.near * q + c.near * r;
                let at = y * self.w + x;
                if near as f32 <= self.depth[at] {
                    continue;
                }
                let u = (a.u * p + b.u * q + c.u * r) / near;
                let v = (a.v * p + b.v * q + c.v * r) / near;
                if let Some((color, alpha)) = paint.at(u, v) {
                    self.color[at] = mix(self.color[at], color, alpha);
                    self.depth[at] = near as f32;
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

    /// The front of an entity, seen from the front, is as its texture is drawn: not mirrored.
    #[test]
    fn the_front_is_seen_as_it_is_painted() {
        let view = View::of(&model(), Some(picture()), HashSet::new()).unwrap();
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
        let view = View::of(&model(), Some(picture()), HashSet::from([0])).unwrap();
        let mut plain = vec![0; 64 * 64];
        let mut marked = plain.clone();
        View::of(&model(), Some(picture()), HashSet::new())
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

    #[test]
    fn what_cannot_be_seen_is_refused_and_odd_sizes_do_nothing() {
        for key in ["", "image|nowhere.png", "model|nowhere.json|a||", "other|x"] {
            assert!(View::open(key).is_none(), "{key}");
        }
        let view = View::of(&model(), None, HashSet::new()).unwrap();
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

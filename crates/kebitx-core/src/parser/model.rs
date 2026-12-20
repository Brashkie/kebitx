//! The inside of a model file: texture canvas, bones, cubes and their UVs.
//!
//! Both formats:
//! - new (1.12+): `"minecraft:geometry": [{ "description": { "identifier",
//!   "texture_width", "texture_height" }, "bones": [...] }]`
//! - old (1.8): `"geometry.x": { "texturewidth", "textureheight", "bones": [...] }`,
//!   the key optionally carrying a parent: `"geometry.x:geometry.parent"`.
//!
//! What is not in the file stays unknown (`None`): a canvas size the game would
//! default is not guessed, so a check that needs it is simply skipped.

use crate::json::Json;

#[derive(Debug, Clone, PartialEq)]
pub enum CubeUv {
    /// Box UV: one offset, the six faces unfolded around it.
    Box([f64; 2]),
    /// Per-face UV.
    PerFace(Vec<FaceUv>),
}

/// What one face shows.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceUv {
    /// `north`, `up`, ...
    pub name: String,
    pub at: [f64; 2],
    /// A negative size flips the face. One the file does not say is the face's own, as the game's
    /// arrow has them.
    pub size: [f64; 2],
    /// Quarters of a turn, clockwise: `uv_rotation`.
    pub turns: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cube {
    /// Its corner with the lowest numbers, in the file's own axes.
    pub origin: [f64; 3],
    pub size: [f64; 3],
    pub uv: Option<CubeUv>,
    /// Grows (or, negative, shrinks) the cube on every side; 0 if absent.
    pub inflate: f64,
    /// What it is turned around; its own middle when the file does not say.
    pub pivot: Option<[f64; 3]>,
    /// In degrees.
    pub rotation: [f64; 3],
    /// Box UV only: painted the other way round.
    pub mirror: bool,
}

impl Cube {
    /// On how many axes it goes the wrong way: a negative size, or an `inflate` that shrinks it
    /// past nothing. `None` for a flat one, which has no inside.
    fn backwards(&self) -> Option<usize> {
        let sides = self.size.map(|s| s + 2.0 * self.inflate);
        let flat = sides.contains(&0.0) || self.size.contains(&0.0);
        (!flat).then(|| sides.iter().filter(|s| **s < 0.0).count())
    }

    /// Its faces look inwards, which nobody asks for by one axis only. (By two, it is turned half
    /// around and looks as any other.)
    pub fn inside_out(&self) -> bool {
        self.backwards() == Some(1)
    }

    /// Backwards on its three axes: how authors draw an outline around something, since only
    /// what is behind it is seen.
    pub fn outline(&self) -> bool {
        self.backwards() == Some(3)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    pub name: String,
    /// The bone it hangs from, as written; `None` for a root bone.
    pub parent: Option<String>,
    pub pivot: [f64; 3],
    /// In degrees; the bones that hang from it turn too.
    pub rotation: [f64; 3],
    /// Old format: how its own cubes lie, in degrees. What hangs from it does not
    /// turn with this: a fox's body lies down and its legs stay under it.
    pub bind_pose: [f64; 3],
    /// How large it is, and what hangs from it: no Bedrock file says it, Java's code does.
    pub scale: [f64; 3],
    /// What it says of all its cubes: a model that inherits makes another's bone larger with it.
    pub inflate: Option<f64>,
    pub cubes: Vec<Cube>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelDef {
    pub identifier: String,
    /// Declared canvas in UV units; `None` when the file does not say.
    pub texture_size: Option<[f64; 2]>,
    pub bones: Vec<Bone>,
    /// Old format only: `"geometry.child:geometry.parent"` inherits the
    /// parent's bones.
    pub parent: Option<String>,
}

pub fn parse_models(root: &Json) -> Vec<ModelDef> {
    let mut out = Vec::new();
    for g in root
        .get("minecraft:geometry")
        .and_then(Json::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let Some(desc) = g.get("description") else {
            continue;
        };
        let Some(id) = desc.get("identifier").and_then(Json::as_str) else {
            continue;
        };
        out.push(ModelDef {
            identifier: id.to_string(),
            texture_size: pair(desc.get("texture_width"), desc.get("texture_height")),
            bones: bones(g.get("bones")),
            parent: None,
        });
    }
    for (key, g) in root.as_object().into_iter().flatten() {
        if !key.starts_with("geometry.") {
            continue;
        }
        let mut parts = key.splitn(2, ':');
        out.push(ModelDef {
            identifier: parts.next().unwrap_or(key).trim().to_string(),
            texture_size: pair(g.get("texturewidth"), g.get("textureheight")),
            bones: bones(g.get("bones")),
            parent: parts.next().map(|p| p.trim().to_string()),
        });
    }
    out
}

fn num(v: Option<&Json>) -> Option<f64> {
    match v? {
        Json::Num(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn pair(a: Option<&Json>, b: Option<&Json>) -> Option<[f64; 2]> {
    Some([num(a)?, num(b)?])
}

fn vec_n<const N: usize>(v: Option<&Json>) -> Option<[f64; N]> {
    let a = v?.as_array()?;
    if a.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (i, x) in a.iter().enumerate() {
        out[i] = num(Some(x))?;
    }
    Some(out)
}

fn bones(v: Option<&Json>) -> Vec<Bone> {
    let mut out = Vec::new();
    for b in v.and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let Some(name) = b.get("name").and_then(Json::as_str) else {
            continue;
        };
        // a cube that does not say takes its bone's
        let own_inflate = num(b.get("inflate"));
        let inflate = own_inflate.unwrap_or(0.0);
        let mirror = b.get("mirror") == Some(&Json::Bool(true));
        let cubes = b
            .get("cubes")
            .and_then(Json::as_array)
            .map(|cs| {
                cs.iter()
                    .filter_map(|c| {
                        let size = vec_n::<3>(c.get("size"))?;
                        Some(Cube {
                            origin: vec_n::<3>(c.get("origin")).unwrap_or([0.0; 3]),
                            size,
                            uv: uv(c.get("uv"), size),
                            inflate: num(c.get("inflate")).unwrap_or(inflate),
                            pivot: vec_n::<3>(c.get("pivot")),
                            rotation: vec_n::<3>(c.get("rotation")).unwrap_or([0.0; 3]),
                            mirror: match c.get("mirror") {
                                Some(Json::Bool(m)) => *m,
                                _ => mirror,
                            },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let parent = b.get("parent").and_then(Json::as_str).map(str::to_string);
        out.push(Bone {
            name: name.to_string(),
            parent,
            pivot: vec_n::<3>(b.get("pivot")).unwrap_or([0.0; 3]),
            rotation: vec_n::<3>(b.get("rotation")).unwrap_or([0.0; 3]),
            bind_pose: vec_n::<3>(b.get("bind_pose_rotation")).unwrap_or([0.0; 3]),
            scale: [1.0; 3],
            inflate: own_inflate,
            cubes,
        });
    }
    out
}

fn uv(v: Option<&Json>, [x, y, z]: [f64; 3]) -> Option<CubeUv> {
    let v = v?;
    if v.as_array().is_some() {
        return vec_n::<2>(Some(v)).map(CubeUv::Box);
    }
    let faces = v
        .as_object()?
        .iter()
        .filter_map(|(face, f)| {
            let size = match f.get("uv_size") {
                Some(says) => vec_n::<2>(Some(says))?,
                None => match face.as_str() {
                    "north" | "south" => [x, y],
                    "east" | "west" => [z, y],
                    _ => [x, z],
                },
            };
            let turns = num(f.get("uv_rotation")).map_or(0, |r| (r / 90.0).rem_euclid(4.0) as u8);
            Some(FaceUv {
                name: face.clone(),
                at: vec_n::<2>(f.get("uv"))?,
                size,
                turns,
            })
        })
        .collect();
    Some(CubeUv::PerFace(faces))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    /// The game's arrow: 16 long and 5 high, from the corner of its texture.
    #[test]
    fn a_face_that_says_no_size_has_its_own() {
        let arrow = json::parse(
            r#"{"minecraft:geometry": [{"description": {"identifier": "geometry.arrow"}, "bones": [{"name": "body",
                "cubes": [{"origin": [0, -1.5, -3], "size": [0, 5, 16], "uv": {"east": {"uv": [0, 0]}}}]}]}]}"#,
        )
        .unwrap();
        let uv = CubeUv::PerFace(vec![FaceUv {
            name: "east".into(),
            at: [0.0, 0.0],
            size: [16.0, 5.0],
            turns: 0,
        }]);
        assert_eq!(parse_models(&arrow)[0].bones[0].cubes[0].uv, Some(uv));
    }

    #[test]
    fn both_formats_and_both_uv_kinds() {
        let new = json::parse(
            r#"{"minecraft:geometry": [{"description": {"identifier": "geometry.a", "texture_width": 64, "texture_height": 32},
                "bones": [{"name": "body", "cubes": [
                    {"origin": [0,0,0], "size": [8, 12, 4], "uv": [16, 16]},
                    {"origin": [0,0,0], "size": [1, 1, 1], "uv": {"north": {"uv": [0, 0], "uv_size": [1, -1], "uv_rotation": 270}}}
                ]}]}]}"#,
        )
        .unwrap();
        let m = &parse_models(&new)[0];
        assert_eq!(m.texture_size, Some([64.0, 32.0]));
        assert_eq!(m.bones[0].cubes[0].uv, Some(CubeUv::Box([16.0, 16.0])));
        assert_eq!(
            m.bones[0].cubes[1].uv,
            Some(CubeUv::PerFace(vec![FaceUv {
                name: "north".into(),
                at: [0.0, 0.0],
                size: [1.0, -1.0],
                turns: 3,
            }]))
        );

        let old =
            json::parse(r#"{"geometry.b:geometry.a": {"bones": [{"name": "head"}]}}"#).unwrap();
        let m = &parse_models(&old)[0];
        assert_eq!(m.identifier, "geometry.b");
        assert_eq!(m.parent.as_deref(), Some("geometry.a"));
        assert_eq!(
            m.texture_size, None,
            "not in the file: unknown, not guessed"
        );
    }
}

//! A model as the faces it draws: where each corner is, and which pixel it shows.
//!
//! The conventions are Blockbench's when it opens a Bedrock model, so what is seen here is what
//! an author sees there: X is mirrored, rotations about X and Y are too, and the angles of a bone are
//! applied in the order Z, Y, X. North is -Z, where an entity looks.

use crate::parser::model::{Bone, Cube, CubeUv, ModelDef};
use std::collections::HashMap;

pub type Point = [f64; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    North,
    South,
    East,
    West,
    Up,
    Down,
}

pub const SIDES: [Side; 6] = [
    Side::North,
    Side::South,
    Side::East,
    Side::West,
    Side::Up,
    Side::Down,
];

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::North => "north",
            Side::South => "south",
            Side::East => "east",
            Side::West => "west",
            Side::Up => "up",
            Side::Down => "down",
        }
    }

    /// The axis it looks along, and whether towards the larger numbers.
    pub fn axis(self) -> (usize, bool) {
        match self {
            Side::East => (0, true),
            Side::West => (0, false),
            Side::Up => (1, true),
            Side::Down => (1, false),
            Side::South => (2, true),
            Side::North => (2, false),
        }
    }
}

/// A face: its corners from outside, top left, top right, bottom right and bottom left, and the
/// place of the canvas each one shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub corners: [Point; 4],
    pub uv: [[f64; 2]; 4],
    pub side: Side,
    /// The cube's number, counting through the bones in order.
    pub cube: usize,
}

/// A cube as a box, in Blockbench's axes and before any turn: its lowest corner and its highest,
/// `inflate` included.
pub fn bounds(cube: &Cube) -> (Point, Point) {
    let [x, y, z] = cube.origin;
    let [sx, sy, sz] = cube.size;
    let i = cube.inflate;
    (
        [-(x + sx) - i, y - i, z - i],
        [-x + i, y + sy + i, z + sz + i],
    )
}

/// The corners of a side of a box, in the order of [`Face::corners`].
fn corners((a, b): (Point, Point), side: Side) -> [Point; 4] {
    let ([x0, y0, z0], [x1, y1, z1]) = (a, b);
    match side {
        Side::North => [[x1, y1, z0], [x0, y1, z0], [x0, y0, z0], [x1, y0, z0]],
        Side::South => [[x0, y1, z1], [x1, y1, z1], [x1, y0, z1], [x0, y0, z1]],
        Side::East => [[x1, y1, z1], [x1, y1, z0], [x1, y0, z0], [x1, y0, z1]],
        Side::West => [[x0, y1, z0], [x0, y1, z1], [x0, y0, z1], [x0, y0, z0]],
        Side::Up => [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]],
        Side::Down => [[x0, y0, z1], [x1, y0, z1], [x1, y0, z0], [x0, y0, z0]],
    }
}

/// Where a side's top left and bottom right are on the canvas; `None` for a side with no area, or
/// that the file gives nothing to show.
pub fn side_uv(cube: &Cube, side: Side) -> Option<([f64; 2], [f64; 2])> {
    let [x, y, z] = cube.size.map(f64::abs);
    let (wide, tall) = match side {
        Side::North | Side::South => (x, y),
        Side::East | Side::West => (z, y),
        Side::Up | Side::Down => (x, z),
    };
    if wide <= 0.0 || tall <= 0.0 {
        return None;
    }
    match cube.uv.as_ref()? {
        CubeUv::PerFace(faces) => {
            let (_, [u, v], [w, h]) = faces.iter().find(|(name, _, _)| name == side.name())?;
            let (a, b) = ([*u, *v], [u + w, v + h]);
            // the two that lie flat are written from their other corner
            Some(match side {
                Side::Up | Side::Down => (b, a),
                _ => (a, b),
            })
        }
        CubeUv::Box([u, v]) => {
            let [x, y, z] = [x.floor(), y.floor(), z.floor()];
            // a mirrored cube swaps its two ends, and shows every side the other way round
            let shown = match (side, cube.mirror) {
                (Side::East, true) => Side::West,
                (Side::West, true) => Side::East,
                (side, _) => side,
            };
            let ([mut u0, v0], [mut u1, v1]) = match shown {
                Side::East => ([0.0, z], [z, z + y]),
                Side::North => ([z, z], [z + x, z + y]),
                Side::West => ([z + x, z], [z + x + z, z + y]),
                Side::South => ([2.0 * z + x, z], [2.0 * z + 2.0 * x, z + y]),
                Side::Up => ([z + x, z], [z, 0.0]),
                Side::Down => ([z + 2.0 * x, 0.0], [z + x, z]),
            };
            if cube.mirror {
                (u0, u1) = (u1, u0);
            }
            Some(([u + u0, v + v0], [u + u1, v + v1]))
        }
    }
}

/// Turning and moving, as three rows of four.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place([[f64; 4]; 3]);

impl Place {
    pub const STILL: Place = Place([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Around `pivot`, by the angles a Bedrock file writes, in degrees.
    fn turn(pivot: Point, [x, y, z]: Point) -> Place {
        if [x, y, z] == [0.0; 3] {
            return Place::STILL;
        }
        let pivot = [-pivot[0], pivot[1], pivot[2]];
        let ((sx, cx), (sy, cy), (sz, cz)) = (
            (-x).to_radians().sin_cos(),
            (-y).to_radians().sin_cos(),
            z.to_radians().sin_cos(),
        );
        let r = [
            [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
            [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
            [-sy, cy * sx, cy * cx],
        ];
        let row = |i: usize| {
            let moved: f64 = (0..3).map(|k| r[i][k] * pivot[k]).sum();
            [r[i][0], r[i][1], r[i][2], pivot[i] - moved]
        };
        Place([row(0), row(1), row(2)])
    }

    /// What `inner` does, and then this.
    fn after(&self, inner: &Place) -> Place {
        let mut out = [[0.0; 4]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| self.0[i][k] * inner.0[k][j]).sum();
            }
            row[3] += self.0[i][3];
        }
        Place(out)
    }

    pub fn apply(&self, p: Point) -> Point {
        self.0
            .map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3])
    }
}

/// Where a cube is turned around when it says no pivot: its middle.
fn cube_pivot(cube: &Cube) -> Point {
    cube.pivot.unwrap_or_else(|| {
        let (o, s) = (cube.origin, cube.size);
        [o[0] + s[0] / 2.0, o[1] + s[1] / 2.0, o[2] + s[2] / 2.0]
    })
}

/// Where each bone is, its parents' turns included, in the order of the model's.
fn bone_places(bones: &[Bone]) -> Vec<Place> {
    let by_name: HashMap<String, usize> = bones
        .iter()
        .enumerate()
        .rev() // of two with one name, the first
        .map(|(i, b)| (b.name.to_ascii_lowercase(), i))
        .collect();
    (0..bones.len())
        .map(|i| {
            let mut place = Place::STILL;
            let mut at = Some(i);
            // a model may say that two bones hang from each other
            for _ in 0..bones.len().min(256) {
                let Some(bone) = at.map(|n| &bones[n]) else {
                    break;
                };
                place = Place::turn(bone.pivot, bone.rotation).after(&place);
                at = bone
                    .parent
                    .as_ref()
                    .and_then(|p| by_name.get(&p.to_ascii_lowercase()).copied());
            }
            place
        })
        .collect()
}

/// Every face of a model that can show.
pub fn faces(model: &ModelDef) -> Vec<Face> {
    let places = bone_places(&model.bones);
    let mut out = Vec::new();
    let mut number = 0;
    for (bone, place) in model.bones.iter().zip(&places) {
        let place = place.after(&Place::turn(bone.pivot, bone.bind_pose));
        for cube in &bone.cubes {
            let turned = place.after(&Place::turn(cube_pivot(cube), cube.rotation));
            for side in SIDES {
                let Some(([u0, v0], [u1, v1])) = side_uv(cube, side) else {
                    continue;
                };
                out.push(Face {
                    corners: corners(bounds(cube), side).map(|p| turned.apply(p)),
                    uv: [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    side,
                    cube: number,
                });
            }
            number += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(origin: Point, size: Point) -> Cube {
        Cube {
            origin,
            size,
            uv: Some(CubeUv::Box([0.0, 0.0])),
            inflate: 0.0,
            pivot: None,
            rotation: [0.0; 3],
            mirror: false,
        }
    }

    fn bone(name: &str, parent: Option<&str>, pivot: Point, rotation: Point, c: Cube) -> Bone {
        Bone {
            name: name.into(),
            parent: parent.map(str::to_string),
            pivot,
            rotation,
            bind_pose: [0.0; 3],
            cubes: vec![c],
        }
    }

    fn near(a: Point, b: Point) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }

    /// Sides that touch in the model touch on the canvas: a head is not painted in pieces.
    #[test]
    fn the_sides_of_a_box_meet_where_its_unfolding_does() {
        for mirror in [false, true] {
            let mut c = cube([-4.0, 24.0, -4.0], [8.0, 8.0, 6.0]);
            c.mirror = mirror;
            let model = ModelDef {
                identifier: "geometry.head".into(),
                texture_size: Some([64.0, 64.0]),
                bones: vec![bone("head", None, [0.0; 3], [0.0; 3], c)],
                parent: None,
            };
            let all = faces(&model);
            assert_eq!(all.len(), 6);
            let find = |s: Side| all.iter().find(|f| f.side == s).unwrap();
            let uv_at = |f: &Face, p: Point| {
                let i = f.corners.iter().position(|c| near(*c, p)).unwrap();
                f.uv[i]
            };
            // the front and the top, by the edge they share
            for p in [[4.0, 32.0, -4.0], [-4.0, 32.0, -4.0]] {
                assert_eq!(uv_at(find(Side::North), p), uv_at(find(Side::Up), p));
            }
            // the front and the side painted before it
            let (side, x) = if mirror {
                (Side::West, -4.0)
            } else {
                (Side::East, 4.0)
            };
            for y in [24.0, 32.0] {
                let p = [x, y, -4.0];
                assert_eq!(uv_at(find(Side::North), p), uv_at(find(side), p));
            }
        }
    }

    #[test]
    fn a_bone_turns_with_the_one_it_hangs_from() {
        let model = ModelDef {
            identifier: "geometry.arm".into(),
            texture_size: None,
            bones: vec![
                // the child first: the order in the file says nothing
                bone(
                    "hand",
                    Some("ARM"),
                    [0.0; 3],
                    [0.0; 3],
                    cube([0.0; 3], [2.0, 2.0, 2.0]),
                ),
                bone(
                    "arm",
                    None,
                    [0.0, 10.0, 0.0],
                    [90.0, 0.0, 0.0],
                    cube([0.0; 3], [1.0; 3]),
                ),
            ],
            parent: None,
        };
        let all = faces(&model);
        // (0, 0, 0), 10 under the pivot, goes to its height, in front or behind by 10
        let moved = all
            .iter()
            .filter(|f| f.cube == 0)
            .flat_map(|f| f.corners)
            .any(|p| near([p[0].abs(), p[1], p[2].abs()], [0.0, 10.0, 10.0]));
        assert!(moved, "{all:?}");
    }

    /// The game's fox, its numbers: the body lies along Z and the head stays before it.
    #[test]
    fn a_bind_pose_turns_its_own_cubes_and_not_what_hangs_from_them() {
        let mut body = bone(
            "body",
            None,
            [0.0, 8.0, 0.0],
            [0.0; 3],
            cube([-3.0, 0.0, -3.0], [6.0, 11.0, 6.0]),
        );
        body.bind_pose = [90.0, 0.0, 0.0];
        let head = bone(
            "head",
            Some("body"),
            [0.0, 8.0, -3.0],
            [0.0; 3],
            cube([-4.0, 4.0, -9.0], [8.0, 6.0, 6.0]),
        );
        let model = ModelDef {
            identifier: "geometry.fox".into(),
            texture_size: None,
            bones: vec![body, head],
            parent: None,
        };
        let range = |cube: usize, axis: usize| {
            faces(&model)
                .iter()
                .filter(|f| f.cube == cube)
                .flat_map(|f| f.corners)
                .fold((f64::MAX, f64::MIN), |(a, b), p| {
                    (a.min(p[axis]), b.max(p[axis]))
                })
        };
        let is = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() + (a.1 - b.1).abs() < 1e-9;
        assert!(
            is(range(0, 1), (5.0, 11.0)),
            "its height, {:?}",
            range(0, 1)
        );
        assert!(
            is(range(0, 2), (-3.0, 8.0)),
            "its length, {:?}",
            range(0, 2)
        );
        assert!(is(range(1, 2), (-9.0, -3.0)), "the head, {:?}", range(1, 2));
    }

    #[test]
    fn bones_that_hang_from_each_other_do_not_hang_the_engine() {
        let c = || cube([0.0; 3], [1.0; 3]);
        let model = ModelDef {
            identifier: "geometry.loop".into(),
            texture_size: None,
            bones: vec![
                bone("a", Some("b"), [0.0; 3], [1.0, 0.0, 0.0], c()),
                bone("b", Some("a"), [0.0; 3], [1.0, 0.0, 0.0], c()),
            ],
            parent: None,
        };
        assert_eq!(faces(&model).len(), 12);
    }
}

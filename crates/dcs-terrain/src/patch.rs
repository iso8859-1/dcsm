//! Pieces of a map's ground for drawing it in 3D: triangles cut to a square,
//! with what they are (land, water, roads, ...) and the forests over them.

use std::collections::{HashMap, HashSet};

/// What a triangle of the ground is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Ground {
    Land = 0,
    Water = 1,
    Road = 2,
    Rail = 3,
    Runway = 4,
    Forest = 5,
    ForestSide = 6,
}

/// A corner of a triangle, in map coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub x: f64,
    pub z: f64,
    pub height: f64,
    /// x and z of the unit normal, which points up.
    pub normal: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    /// Metres from the area's south-west corner.
    pub x: f32,
    pub z: f32,
    pub height: f32,
    pub normal: [f32; 2],
    pub kind: u8,
    /// Forest cover, 0 to 255 (coarse ground); of forests: whether it is up
    /// at the tree tops (255) or on the ground.
    pub cover: u8,
}

/// Triangles as indices of [`Patch::vertices`].
#[derive(Clone, Debug, Default)]
pub struct Patch {
    pub vertices: Vec<Vertex>,
    pub ground: Vec<u32>,
    /// Down from the edges of the area, to hide gaps to coarser neighbours.
    pub skirt: Vec<u32>,
    pub forest: Vec<u32>,
}

/// How far the skirt goes down, metres.
const SKIRT: f32 = 120.0;

/// A position to the centimetre (relative to the area).
type Key = (i64, i64);

pub struct PatchBuilder {
    /// min x, min z, max x, max z.
    area: [f64; 4],
    out: Patch,
    seen: HashMap<(Key, i64, u8, u8), u32>,
    /// Forest triangles by their corners: some are stored twice.
    trees: HashMap<[Key; 3], [Corner; 3]>,
}

impl PatchBuilder {
    pub fn new(area: [f64; 4]) -> PatchBuilder {
        PatchBuilder {
            area,
            out: Patch::default(),
            seen: HashMap::new(),
            trees: HashMap::new(),
        }
    }

    /// Whether a triangle's box touches the area.
    pub fn touches(&self, t: &[Corner; 3]) -> bool {
        let range = |v: [f64; 3]| (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
        let ((x0, x1), (z0, z1)) = (range(t.map(|c| c.x)), range(t.map(|c| c.z)));
        x0 < self.area[2] && x1 > self.area[0] && z0 < self.area[3] && z1 > self.area[1]
    }

    fn key(&self, c: &Corner) -> Key {
        let cm = |v: f64| (v * 100.0).round() as i64;
        (cm(c.x - self.area[0]), cm(c.z - self.area[1]))
    }

    fn vertex(&mut self, c: &Corner, kind: Ground, cover: u8) -> u32 {
        let key = (
            self.key(c),
            (c.height * 100.0).round() as i64,
            kind as u8,
            cover,
        );
        let v = Vertex {
            x: (c.x - self.area[0]) as f32,
            z: (c.z - self.area[1]) as f32,
            height: c.height as f32,
            normal: c.normal.map(|v| v as f32),
            kind: kind as u8,
            cover,
        };
        // Sides of forests meet at corners with different normals.
        if kind == Ground::ForestSide {
            self.out.vertices.push(v);
            return self.out.vertices.len() as u32 - 1;
        }
        let vertices = &mut self.out.vertices;
        *self.seen.entry(key).or_insert_with(|| {
            vertices.push(v);
            vertices.len() as u32 - 1
        })
    }

    /// Adds a triangle of the ground.
    pub fn ground(&mut self, t: [Corner; 3], kind: Ground) {
        self.ground_cover(t, kind, [0; 3]);
    }

    /// A triangle with the forest cover at its corners, which must be inside
    /// the area if there is any.
    pub fn ground_cover(&mut self, t: [Corner; 3], kind: Ground, cover: [u8; 3]) {
        let poly = clip(&t, self.area);
        if poly.len() < 3 {
            return;
        }
        let at: Vec<u32> = poly
            .iter()
            .enumerate()
            .map(|(k, c)| self.vertex(c, kind, if poly.len() == 3 { cover[k] } else { 0 }))
            .collect();
        for k in 1..at.len() - 1 {
            self.out.ground.extend([at[0], at[k], at[k + 1]]);
        }
        for k in 0..poly.len() {
            let n = (k + 1) % poly.len();
            if on_edge(&poly[k], &poly[n], self.area) {
                self.skirt(at[k], at[n]);
            }
        }
    }

    fn skirt(&mut self, a: u32, b: u32) {
        let low = |s: &mut Self, i: u32| {
            let v = s.out.vertices[i as usize];
            s.out.vertices.push(Vertex {
                height: v.height - SKIRT,
                ..v
            });
            s.out.vertices.len() as u32 - 1
        };
        let (c, d) = (low(self, a), low(self, b));
        self.out.skirt.extend([a, b, c, b, d, c]);
    }

    /// Adds a triangle covered by forest.
    pub fn forest(&mut self, t: [Corner; 3]) {
        let mut key = t.map(|c| self.key(&c));
        key.sort_unstable();
        self.trees.insert(key, t);
    }

    pub fn finish(mut self) -> Patch {
        // Sides where only one triangle has the edge: the forest's outline.
        let trees: Vec<([Key; 3], [Corner; 3])> = std::mem::take(&mut self.trees)
            .into_iter()
            .collect::<Vec<_>>();
        let mut inner = HashSet::new();
        let mut outline: HashMap<(Key, Key), (Corner, Corner, Corner)> = HashMap::new();
        for (_, t) in &trees {
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                let (ka, kb) = (self.key(&a), self.key(&b));
                let e = (ka.min(kb), ka.max(kb));
                if !inner.contains(&e) && outline.insert(e, (a, b, c)).is_some() {
                    outline.remove(&e);
                    inner.insert(e);
                }
            }
        }
        for (_, t) in &trees {
            let at: Vec<u32> = clip(t, self.area)
                .iter()
                .map(|c| self.vertex(c, Ground::Forest, 255))
                .collect();
            for k in 1..at.len().max(1) - 1 {
                self.out.forest.extend([at[0], at[k], at[k + 1]]);
            }
        }
        for (a, b, c) in outline.into_values() {
            let Some((a, b)) = clip_line(a, b, self.area) else {
                continue;
            };
            // Away from the triangle's third corner.
            let (dx, dz) = (b.x - a.x, b.z - a.z);
            let len = dx.hypot(dz);
            if len < 0.01 {
                continue;
            }
            let mut n = [dz / len, -dx / len];
            if (c.x - a.x) * n[0] + (c.z - a.z) * n[1] > 0.0 {
                n = n.map(|v| -v);
            }
            let side = |c: Corner| Corner { normal: n, ..c };
            let [p, q, r, s] = [(a, 0), (b, 0), (a, 255), (b, 255)]
                .map(|(c, up)| self.vertex(&side(c), Ground::ForestSide, up));
            self.out.forest.extend([p, q, r, q, s, r]);
        }
        self.out
    }
}

fn between(a: &Corner, b: &Corner, t: f64) -> Corner {
    let mix = |a: f64, b: f64| a + (b - a) * t;
    Corner {
        x: mix(a.x, b.x),
        z: mix(a.z, b.z),
        height: mix(a.height, b.height),
        normal: [mix(a.normal[0], b.normal[0]), mix(a.normal[1], b.normal[1])],
    }
}

/// How far inside each side of the area a point is.
fn insides(area: [f64; 4]) -> [impl Fn(&Corner) -> f64; 4] {
    [0, 1, 2, 3].map(move |k| {
        move |c: &Corner| match k {
            0 => c.x - area[0],
            1 => c.z - area[1],
            2 => area[2] - c.x,
            _ => area[3] - c.z,
        }
    })
}

/// A triangle cut to the area (Sutherland-Hodgman).
fn clip(t: &[Corner; 3], area: [f64; 4]) -> Vec<Corner> {
    let mut poly = t.to_vec();
    for inside in insides(area) {
        if poly.iter().all(|c| inside(c) >= 0.0) {
            continue;
        }
        let mut next = Vec::with_capacity(poly.len() + 1);
        for k in 0..poly.len() {
            let (a, b) = (&poly[k], &poly[(k + 1) % poly.len()]);
            let (da, db) = (inside(a), inside(b));
            if da >= 0.0 {
                next.push(*a);
            }
            if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                next.push(between(a, b, da / (da - db)));
            }
        }
        poly = next;
    }
    poly
}

fn clip_line(mut a: Corner, mut b: Corner, area: [f64; 4]) -> Option<(Corner, Corner)> {
    for inside in insides(area) {
        let (da, db) = (inside(&a), inside(&b));
        if da < 0.0 && db < 0.0 {
            return None;
        }
        if da < 0.0 {
            a = between(&a, &b, da / (da - db));
        } else if db < 0.0 {
            b = between(&a, &b, da / (da - db));
        }
    }
    Some((a, b))
}

/// Whether the line runs along one side of the area.
fn on_edge(a: &Corner, b: &Corner, area: [f64; 4]) -> bool {
    insides(area)
        .iter()
        .any(|d| d(a).abs() < 0.01 && d(b).abs() < 0.01)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, z: f64) -> Corner {
        Corner {
            x,
            z,
            height: x,
            normal: [0.0; 2],
        }
    }

    #[test]
    fn cuts_and_skirts() {
        let mut b = PatchBuilder::new([0.0, 0.0, 10.0, 10.0]);
        b.ground(
            [at(-10.0, 0.0), at(10.0, 0.0), at(10.0, 20.0)],
            Ground::Land,
        );
        let p = b.finish();
        // Cut to the corner triangle... of the square: a quadrilateral.
        let area: f32 = p
            .ground
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| p.vertices[t[k] as usize]);
                ((b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z)).abs() / 2.0
            })
            .sum();
        assert!((area - 100.0).abs() < 0.01, "{area}");
        assert!(p.vertices.iter().take(4).all(|v| v.height == v.x));
        // Along all four sides.
        assert_eq!(p.skirt.len(), 4 * 6);
    }

    #[test]
    fn forest_outline() {
        // Two triangles sharing an edge, one of them stored twice.
        let mut b = PatchBuilder::new([0.0, 0.0, 100.0, 100.0]);
        b.forest([at(10.0, 10.0), at(50.0, 10.0), at(10.0, 50.0)]);
        b.forest([at(50.0, 10.0), at(50.0, 50.0), at(10.0, 50.0)]);
        b.forest([at(10.0, 50.0), at(50.0, 10.0), at(50.0, 50.0)]);
        let p = b.finish();
        let sides = p
            .vertices
            .iter()
            .filter(|v| v.kind == Ground::ForestSide as u8);
        // Four sides of four vertices, facing outwards; none at the diagonal.
        let sides: Vec<_> = sides.collect();
        assert_eq!(sides.len(), 16);
        for v in sides {
            let out = (v.x - 30.0) * v.normal[0] + (v.z - 30.0) * v.normal[1];
            assert!(out > 0.0);
        }
        assert_eq!(p.forest.len(), 2 * 3 + 4 * 6);
    }
}

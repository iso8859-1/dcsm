//! The ground mesh of a map (`Surface/<map>.surface5`), read from the user's
//! own DCS install: heights, road and railway surfaces, and forests.
//!
//! The mesh is split into square tiles, each a node with a matrix (only its
//! translation is used) and a bounding box. The file repeats the whole tiling
//! at several levels of detail; the first group is the finest, and its tile
//! count is the u32 two words before the first matrix.
//!
//! In a tile, `Pbase` holds the vertices (about 50 m apart), the `Surface5.0`
//! record the triangles (`TRI`) with their flags (`TRITYPE`), and further
//! records surfaces that pick vertices with `baseIndex`. Forests are such
//! records (`Forest`, on some maps `Trees`), and built-up ground (`Town`).
//!
//! Checked against `land.getHeight` and `land.getSurfaceType` on Caucasus,
//! Cold War Germany, Syria and Afghanistan: heights on land agree within the
//! rounding of the exports.

use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use crate::landcover::{self, LandCover};
use crate::landscape::{self, Landscape, Stream, f32_at, str_at, stream_at, u32_at};
use crate::patch::{Corner, Ground, Patch, PatchBuilder};
use crate::roads::{self, Surfaces};
use crate::{Grid, GridSpec, Result, Surface, invalid};

const SEA: u32 = 1;
const LAKE: u32 = 2;
const RIVER: u32 = 4;
const ROAD: u32 = 8;
const RAIL: u32 = 16;
const RUNWAY: u32 = 32;

/// The coarse mesh at the map's edges has a few huge triangles flagged as
/// roads or forest. Real ones are never this large (metres).
const MAX_FEATURE_EDGE: f64 = 3000.0;

/// Height of DCS's land outside the modelled map (Caucasus, Cold War Germany).
const FILLER: f32 = 5.0;

type Point = [f64; 2];

/// The mesh of a map.
pub struct Mesh {
    file: Landscape,
    tiles: Vec<Node>,
}

struct Node {
    /// Its part of the metadata.
    start: usize,
    end: usize,
    translation: [f64; 3],
    /// min x, min z, max x, max z.
    area: [f64; 4],
}

/// Where the data of a tile is.
struct Layout {
    translation: [f64; 3],
    points: Stream,
    triangles: Stream,
    flags: Stream,
    forest: Parts,
    towns: Parts,
}

/// Triangles, and the vertices they pick.
type Parts = Vec<(Stream, Stream)>;

/// What [`Patches::shapes`] can give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Forest,
    /// Built-up ground.
    Town,
}

/// One tile's triangles, in map coordinates.
struct Tile {
    /// x, height, z.
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
    flags: Vec<u32>,
    forest: Vec<[u32; 3]>,
}

/// The upper 3 x 4 of an identity matrix (f32).
fn identity() -> [u8; 48] {
    let mut m = [0u8; 48];
    for i in [0, 5, 10] {
        m[i * 4..i * 4 + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    m
}

fn u32s(b: &[u8]) -> impl Iterator<Item = u32> + '_ {
    b.chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
}

fn triples(b: &[u8]) -> Vec<[u32; 3]> {
    b.chunks_exact(12)
        .map(|c| [0, 4, 8].map(|i| u32::from_le_bytes(c[i..i + 4].try_into().unwrap())))
        .collect()
}

/// The material name of a record's end at `at`: `u32 2`, a class like
/// `Splatmap5.1`, the material.
fn material_at(b: &[u8], at: usize) -> Option<(&str, usize)> {
    if u32_at(b, at)? != 2 {
        return None;
    }
    let (class, p) = str_at(b, at + 4, 48)?;
    let c = class.as_bytes();
    let n = c.len();
    let versioned = n > 3
        && c[n - 1].is_ascii_digit()
        && c[n - 2] == b'.'
        && c[n - 3].is_ascii_digit()
        && c[..n - 2]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let (name, end) = str_at(b, p, 48)?;
    let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_');
    (versioned && named).then_some((name, end))
}

/// One record: its streams by name.
type Record<'a> = HashMap<&'a str, Stream>;

/// The records of a tile with their material, and the streams after the last.
fn records(meta: &[u8]) -> (Vec<(&str, Record<'_>)>, Record<'_>) {
    let mut out = Vec::new();
    let mut open = Record::new();
    let mut p = 0;
    // Records end with material settings of varying length, so streams and
    // materials are searched for, not parsed one after another.
    while p + 8 <= meta.len() {
        let k = meta[p];
        if (k != 1 && k != 2) || meta[p + 1..p + 4] != [0, 0, 0] {
            p += 1;
            continue;
        }
        let shape = |n: &str| match n {
            "TRI" => Some((6, 12)),
            "TRITYPE" | "baseIndex" => Some((4, 4)),
            "P" | "Pbase" => Some((2, 12)),
            _ => None,
        };
        if let Some((name, s, end)) = stream_at(meta, p)
            && shape(name) == Some((s.element, s.size))
        {
            open.insert(name, s);
            p = end;
        } else if let Some((name, end)) = material_at(meta, p) {
            out.push((name, std::mem::take(&mut open)));
            p = end;
        } else {
            p += 1;
        }
    }
    (out, open)
}

/// The samples of a regular grid (`origin + i * step`) inside a triangle,
/// edges included, clipped to `0..n`, with the weights of its corners.
fn samples(
    t: [Point; 3],
    origin: Point,
    step: f64,
    n: [i64; 2],
    mut hit: impl FnMut(i64, i64, [f64; 3]),
) {
    let range = |k: usize| {
        let v = t.map(|p| (p[k] - origin[k]) / step);
        let lo = v[0].min(v[1]).min(v[2]).ceil() as i64;
        let hi = v[0].max(v[1]).max(v[2]).floor() as i64;
        (lo.max(0), hi.min(n[k] - 1))
    };
    let ((i0, i1), (j0, j1)) = (range(0), range(1));
    let [a, b, c] = t;
    let det = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if det.abs() < 1e-9 {
        return;
    }
    for i in i0..=i1 {
        let x = origin[0] + i as f64 * step - c[0];
        for j in j0..=j1 {
            let z = origin[1] + j as f64 * step - c[1];
            let u = ((b[1] - c[1]) * x + (c[0] - b[0]) * z) / det;
            let v = ((c[1] - a[1]) * x + (a[0] - c[0]) * z) / det;
            let w = 1.0 - u - v;
            if u >= -1e-9 && v >= -1e-9 && w >= -1e-9 {
                hit(i, j, [u, v, w]);
            }
        }
    }
}

/// The cells `size` metres wide that a triangle touches.
fn touched(t: [Point; 3], size: f64, mut hit: impl FnMut(i64, i64)) {
    let range = |k: usize| {
        let v = t.map(|p| p[k] / size);
        (
            v[0].min(v[1]).min(v[2]).floor() as i64,
            v[0].max(v[1]).max(v[2]).floor() as i64,
        )
    };
    let ((i0, i1), (j0, j1)) = (range(0), range(1));
    // Separating axes: the cells' own are covered by the ranges; these are
    // the normals of the triangle's sides.
    let axes = [0, 1, 2].map(|k| {
        let (p, q) = (t[k], t[(k + 1) % 3]);
        let n = [p[1] - q[1], q[0] - p[0]];
        let d = t.map(|v| v[0] * n[0] + v[1] * n[1]);
        (
            n,
            d[0].min(d[1]).min(d[2]),
            d[0].max(d[1]).max(d[2]),
            (n[0].abs() + n[1].abs()) * size / 2.0,
        )
    });
    for i in i0..=i1 {
        for j in j0..=j1 {
            let c = [(i as f64 + 0.5) * size, (j as f64 + 0.5) * size];
            if axes.iter().all(|(n, lo, hi, r)| {
                let d = c[0] * n[0] + c[1] * n[1];
                d + r >= *lo && d - r <= *hi
            }) {
                hit(i, j);
            }
        }
    }
}

/// A tile's vertices: x, height, z.
fn read_vertices(file: &Landscape, l: &Layout, f: &mut File) -> Result<Vec<[f64; 3]>> {
    Ok(file
        .read(f, &l.points)?
        .chunks_exact(12)
        .map(|c| {
            [0, 1, 2].map(|k| {
                f64::from(f32::from_le_bytes(c[k * 4..k * 4 + 4].try_into().unwrap()))
                    + l.translation[k]
            })
        })
        .collect())
}

/// The triangles of `parts` by the tile's `n` vertices.
fn read_parts(file: &Landscape, parts: &Parts, n: u32, f: &mut File) -> Result<Vec<[u32; 3]>> {
    let mut triangles = Vec::new();
    for (tri, index) in parts {
        let index: Vec<u32> = u32s(&file.read(f, index)?).collect();
        for t in triples(&file.read(f, tri)?) {
            let t = t.map(|i| index.get(i as usize).copied().unwrap_or(u32::MAX));
            if t.iter().any(|&i| i >= n) {
                return Err(invalid(format!(
                    "{}: forest or town triangles do not fit together",
                    file.path.display()
                )));
            }
            triangles.push(t);
        }
    }
    Ok(triangles)
}

fn read_tile(file: &Landscape, l: &Layout, f: &mut File) -> Result<Tile> {
    let vertices = read_vertices(file, l, f)?;
    let forest = read_parts(file, &l.forest, vertices.len() as u32, f)?;
    let triangles = triples(&file.read(f, &l.triangles)?);
    let flags: Vec<u32> = u32s(&file.read(f, &l.flags)?).collect();
    let n = vertices.len() as u32;
    if flags.len() != triangles.len() || triangles.iter().flatten().any(|&i| i >= n) {
        return Err(invalid(format!(
            "{}: ground triangles do not fit together",
            file.path.display()
        )));
    }
    Ok(Tile {
        vertices,
        triangles,
        flags,
        forest,
    })
}

/// A map's mesh, for reading small areas of it.
pub struct Patches {
    file: Landscape,
    /// min x, min z, max x, max z, and the data.
    tiles: Vec<([f64; 4], Layout)>,
}

impl Patches {
    /// The ground and forests of an area (min x, min z, max x, max z).
    pub fn patch(&self, area: [f64; 4]) -> Result<Patch> {
        let mut patch = PatchBuilder::new(area);
        let mut file = File::open(&self.file.path)?;
        for (a, layout) in &self.tiles {
            if a[0] <= area[2] && a[2] >= area[0] && a[1] <= area[3] && a[3] >= area[1] {
                let t = read_tile(&self.file, layout, &mut file)?;
                add_tile(&mut patch, &t);
            }
        }
        Ok(patch.finish())
    }

    /// The forests or towns touching an area as triangles of (x, z).
    /// Neighbours can overlap.
    pub fn shapes(&self, area: [f64; 4], shape: Shape) -> Result<Vec<[[f64; 2]; 3]>> {
        let mut out = Vec::new();
        let mut file = File::open(&self.file.path)?;
        for (a, layout) in &self.tiles {
            let near = a[0] <= area[2] && a[2] >= area[0] && a[1] <= area[3] && a[3] >= area[1];
            let parts = match shape {
                Shape::Forest => &layout.forest,
                Shape::Town => &layout.towns,
            };
            if !near || parts.is_empty() {
                continue;
            }
            let vertices = read_vertices(&self.file, layout, &mut file)?;
            let triangles = read_parts(&self.file, parts, vertices.len() as u32, &mut file)?;
            out.extend(
                triangles
                    .iter()
                    .filter(|tri| !is_large(&vertices, tri))
                    .map(|tri| {
                        tri.map(|i| {
                            let [x, _, z] = vertices[i as usize];
                            [x, z]
                        })
                    })
                    .filter(|t| {
                        (0..2).all(|k| {
                            t.iter().any(|p| p[k] > area[k]) && t.iter().any(|p| p[k] < area[k + 2])
                        })
                    }),
            );
        }
        Ok(out)
    }
}

/// Whether a triangle is too large for a road or forest.
fn is_large(vertices: &[[f64; 3]], tri: &[u32; 3]) -> bool {
    let p = tri.map(|i| vertices[i as usize]);
    (0..3).any(|k| {
        let q = p[(k + 1) % 3];
        (p[k][0] - q[0]).hypot(p[k][2] - q[2]) > MAX_FEATURE_EDGE
    })
}

/// Adds a tile's triangles to a patch.
fn add_tile(patch: &mut PatchBuilder, t: &Tile) {
    // Smooth shading: the normal of a vertex from the triangles around it
    // (their cross products, so larger ones count more).
    let mut normals = vec![[0f64; 3]; t.vertices.len()];
    for tri in &t.triangles {
        let [a, b, c] = tri.map(|i| t.vertices[i as usize]);
        let (u, v) = (
            [0, 1, 2].map(|k| b[k] - a[k]),
            [0, 1, 2].map(|k| c[k] - a[k]),
        );
        let mut n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        if n[1] < 0.0 {
            n = n.map(|v| -v);
        }
        for &i in tri {
            for k in 0..3 {
                normals[i as usize][k] += n[k];
            }
        }
    }
    let corner = |i: u32| {
        let (p, n) = (t.vertices[i as usize], normals[i as usize]);
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-9);
        Corner {
            x: p[0],
            z: p[2],
            height: p[1],
            normal: [n[0] / len, n[2] / len],
        }
    };
    let large = |tri: &[u32; 3]| is_large(&t.vertices, tri);
    for (tri, &flag) in t.triangles.iter().zip(&t.flags) {
        let mut c = tri.map(corner);
        if !patch.touches(&c) {
            continue;
        }
        let kind = if flag & SEA != 0 {
            // The mesh has the bed.
            for v in &mut c {
                v.height = 0.0;
                v.normal = [0.0; 2];
            }
            Ground::Water
        } else if flag & (LAKE | RIVER) != 0 {
            Ground::Water
        } else if flag & (RUNWAY | ROAD | RAIL) == 0 || large(tri) {
            Ground::Land
        } else if flag & RUNWAY != 0 {
            Ground::Runway
        } else if flag & ROAD != 0 {
            Ground::Road
        } else {
            Ground::Rail
        };
        patch.ground(c, kind);
    }
    for tri in &t.forest {
        let c = tri.map(corner);
        if patch.touches(&c) && !large(tri) {
            patch.forest(c);
        }
    }
}

/// Points per side of a forest cell (10 m apart).
const FOREST_N: i64 = 5;

/// What a map's mesh covers besides heights.
pub struct Cover {
    pub forest: LandCover,
    pub roads: Surfaces,
}

impl Mesh {
    /// The mesh of a map, from its folder in the DCS install
    /// ([`landscape::terrain_dir`]).
    pub fn open(terrain: &Path) -> Result<Mesh> {
        Mesh::open_file(&landscape::file_in(terrain, "Surface", "surface5")?)
    }

    fn open_file(path: &Path) -> Result<Mesh> {
        let file = Landscape::open(path, "landscape5::Surface5File")?;
        let bad = |m: &str| invalid(format!("{}: {m}", path.display()));
        let starts: Vec<usize> = memchr::memmem::find_iter(&file.meta, &identity()).collect();
        let first = *starts.first().ok_or_else(|| bad("no mesh tiles"))?;
        let count = first
            .checked_sub(8)
            .and_then(|p| u32_at(&file.meta, p))
            .unwrap_or(0) as usize;
        if count == 0 || count > starts.len() {
            return Err(bad("implausible number of mesh tiles"));
        }
        let mut tiles = Vec::with_capacity(count);
        for (k, &start) in starts.iter().take(count).enumerate() {
            let f = |i: usize| f32_at(&file.meta, start + i * 4).map(f64::from);
            let node = (|| {
                let t = [f(12)?, f(13)?, f(14)?];
                Some(Node {
                    start,
                    end: starts.get(k + 1).copied().unwrap_or(file.meta.len()),
                    translation: t,
                    area: [f(16)? + t[0], f(18)? + t[2], f(19)? + t[0], f(21)? + t[2]],
                })
            })()
            .filter(|n| n.area.iter().all(|v| v.is_finite() && v.abs() < 1e8))
            .ok_or_else(|| bad("implausible mesh tile"))?;
            tiles.push(node);
        }
        Ok(Mesh { file, tiles })
    }

    fn tile(&self, node: &Node, f: &mut File) -> Result<Tile> {
        read_tile(&self.file, &self.layout(node)?, f)
    }

    /// Where a tile's data is.
    fn layout(&self, node: &Node) -> Result<Layout> {
        let bad = |m: &str| invalid(format!("{}: {m}", self.file.path.display()));
        let (records, rest) = records(&self.file.meta[node.start..node.end]);
        let base = records
            .iter()
            .find(|(_, r)| r.contains_key("TRITYPE") && r.contains_key("TRI"))
            .ok_or_else(|| bad("a tile without ground triangles"))?;
        let points = rest
            .get("Pbase")
            .ok_or_else(|| bad("a tile without vertices"))?;
        let parts = |names: &[&str]| -> Parts {
            records
                .iter()
                .filter(|(name, _)| names.contains(name))
                .filter_map(|(_, r)| Some((*r.get("TRI")?, *r.get("baseIndex")?)))
                .collect()
        };
        Ok(Layout {
            translation: node.translation,
            points: *points,
            triangles: base.1["TRI"],
            flags: base.1["TRITYPE"],
            forest: parts(&["Forest", "Trees"]),
            towns: parts(&["Town"]),
        })
    }

    /// The mesh for reading small areas of it: only where its data is, not
    /// the file's metadata (Cold War Germany: 435 MB).
    pub fn patches(self) -> Result<Patches> {
        let tiles = self
            .tiles
            .iter()
            .map(|n| Ok((n.area, self.layout(n)?)))
            .collect::<Result<_>>()?;
        Ok(Patches {
            file: Landscape {
                meta: Vec::new(),
                ..self.file
            },
            tiles,
        })
    }

    /// Runs `work` on every tile touching `area` (min x, min z, max x, max z)
    /// on all cores, and `merge` on the results, here.
    fn each<T: Send>(
        &self,
        area: [f64; 4],
        work: impl Fn(&Node, Tile) -> T + Sync,
        mut merge: impl FnMut(T),
    ) -> Result<()> {
        let nodes: Vec<&Node> = self
            .tiles
            .iter()
            .filter(|n| {
                n.area[0] <= area[2]
                    && n.area[2] >= area[0]
                    && n.area[1] <= area[3]
                    && n.area[3] >= area[1]
            })
            .collect();
        // Leave a core to the rest of the computer; more than 8 only wait for
        // the disk.
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get().saturating_sub(1))
            .clamp(1, 8);
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            // Few results wait at a time, so memory stays bounded.
            let (tx, rx) = mpsc::sync_channel(threads);
            for _ in 0..threads {
                let (tx, next, nodes, work) = (tx.clone(), &next, &nodes, &work);
                s.spawn(move || {
                    let mut file = match File::open(&self.file.path) {
                        Ok(f) => f,
                        Err(e) => {
                            let _ = tx.send(Err(e.into()));
                            return;
                        }
                    };
                    while let Some(node) = nodes.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let r = self.tile(node, &mut file).map(|t| work(node, t));
                        if tx.send(r).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(tx);
            for r in rx {
                merge(r?);
            }
            Ok(())
        })
    }

    /// A grid of `step` metres over the whole mesh, its points at multiples of
    /// the step.
    pub fn extent(&self, step: f64) -> GridSpec {
        let edge = |i: usize, f: fn(f64, f64) -> f64, none: f64| {
            self.tiles.iter().map(|t| t.area[i]).fold(none, f)
        };
        let from = |i| (edge(i, f64::min, f64::INFINITY) / step).ceil() * step;
        let n = |i, from: f64| {
            let to = (edge(i, f64::max, f64::NEG_INFINITY) / step).floor() * step;
            ((to - from) / step).max(0.0) as usize + 1
        };
        let (x0, z0) = (from(0), from(1));
        GridSpec {
            x0,
            z0,
            step,
            nx: n(2, x0),
            nz: n(3, z0),
        }
    }

    /// Heights and surfaces on a grid, as DCS reports them. Outside the mesh
    /// DCS has flat filler land at 5 m.
    ///
    /// Where surfaces lie above each other (bridges), DCS reports the lowest.
    /// The mesh has the beds of waters: the sea is set to 0 as in DCS; lakes
    /// keep the bed, about a metre below DCS's surface.
    pub fn grid(&self, spec: GridSpec) -> Result<Grid> {
        let mut heights = vec![f32::INFINITY; spec.points()];
        let mut flags = vec![0u8; spec.points()];
        self.each(
            [spec.x0, spec.z0, spec.x1(), spec.z1()],
            |_, t| {
                let mut hits: Vec<(u32, f32, u8)> = Vec::new();
                for (tri, &flag) in t.triangles.iter().zip(&t.flags) {
                    let v = tri.map(|i| t.vertices[i as usize]);
                    samples(
                        v.map(|p| [p[0], p[2]]),
                        [spec.x0, spec.z0],
                        spec.step,
                        [spec.nx as i64, spec.nz as i64],
                        |i, j, w| {
                            let h = v[0][1] * w[0] + v[1][1] * w[1] + v[2][1] * w[2];
                            let k = i as usize * spec.nz + j as usize;
                            hits.push((k as u32, h as f32, (flag & 0x3f) as u8));
                        },
                    );
                }
                hits
            },
            |hits| {
                for (k, h, f) in hits {
                    let k = k as usize;
                    heights[k] = heights[k].min(h);
                    flags[k] |= f;
                }
            },
        )?;
        let mut surface = vec![Surface::Water.code(); spec.points()];
        for k in 0..spec.points() {
            let f = u32::from(flags[k]);
            if heights[k] == f32::INFINITY {
                heights[k] = FILLER;
                surface[k] = Surface::Land.code();
                continue;
            }
            if f & SEA != 0 {
                heights[k] = 0.0;
            }
            surface[k] = if f & (SEA | LAKE | RIVER) != 0 {
                Surface::Water
            } else if f & RUNWAY != 0 {
                Surface::Runway
            } else if f & ROAD != 0 {
                Surface::Road
            } else {
                Surface::Land
            }
            .code();
        }
        Ok(Grid {
            spec,
            heights,
            surface,
        })
    }

    /// Forests (per 50 m cell) and road and railway surfaces (10 m) of the
    /// whole map.
    pub fn cover(&self) -> Result<Cover> {
        type Blocks = HashMap<(i32, i32), Box<[u32]>>;
        let side = i64::from(landcover::BLOCK);
        let cells = (side * side) as usize;
        let mut forest = Blocks::new();
        let mut all_roads = Surfaces::default();
        let step = landcover::CELL / FOREST_N as f64;
        self.each(
            [
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::INFINITY,
            ],
            |node, t| {
                let flat = |tri: &[u32; 3]| {
                    let v = tri.map(|i| {
                        let p = t.vertices[i as usize];
                        [p[0], p[2]]
                    });
                    let small = (0..3).all(|k| {
                        let (p, q) = (v[k], v[(k + 1) % 3]);
                        (p[0] - q[0]).hypot(p[1] - q[1]) <= MAX_FEATURE_EDGE
                    });
                    small.then_some(v)
                };
                let mut blocks = Blocks::new();
                // Points at the centres of 10 m squares, numbered from the
                // tile's corner.
                let gx = (node.area[0] / step).floor() as i64 - 1;
                let gz = (node.area[1] / step).floor() as i64 - 1;
                let origin = [(gx as f64 + 0.5) * step, (gz as f64 + 0.5) * step];
                for v in t.forest.iter().filter_map(flat) {
                    samples(v, origin, step, [i64::MAX, i64::MAX], |i, j, _| {
                        let (i, j) = (i + gx, j + gz);
                        let (ci, cj) = (i.div_euclid(FOREST_N), j.div_euclid(FOREST_N));
                        let block = blocks
                            .entry((ci.div_euclid(side) as i32, cj.div_euclid(side) as i32))
                            .or_insert_with(|| vec![0u32; cells].into());
                        block[(ci.rem_euclid(side) * side + cj.rem_euclid(side)) as usize] |=
                            1 << (i.rem_euclid(FOREST_N) * FOREST_N + j.rem_euclid(FOREST_N));
                    });
                }
                let mut found = Surfaces::default();
                for (tri, &flag) in t.triangles.iter().zip(&t.flags) {
                    if flag & (ROAD | RAIL) == 0 {
                        continue;
                    }
                    let Some(v) = flat(tri) else { continue };
                    touched(v, roads::STEP, |i, j| {
                        found.set(i, j, flag & ROAD != 0, flag & RAIL != 0);
                    });
                }
                (blocks, found)
            },
            |(blocks, found)| {
                for (key, b) in blocks {
                    match forest.entry(key) {
                        std::collections::hash_map::Entry::Vacant(e) => {
                            e.insert(b);
                        }
                        std::collections::hash_map::Entry::Occupied(mut e) => {
                            for (a, b) in e.get_mut().iter_mut().zip(b.iter()) {
                                *a |= b;
                            }
                        }
                    }
                }
                all_roads.merge(found);
            },
        )?;
        let full = (FOREST_N * FOREST_N) as u32;
        let forest = forest
            .into_iter()
            .map(|(k, b)| {
                let share = b.iter().map(|m| (m.count_ones() * 255 / full) as u8);
                (k, share.collect())
            })
            .collect();
        Ok(Cover {
            forest: LandCover::new(forest),
            roads: all_roads,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landscape::tests::{file, put_str, put_stream};

    fn le_f32(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn le_u32(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn put_material(meta: &mut Vec<u8>, class: &str, name: &str) {
        meta.extend_from_slice(&2u32.to_le_bytes());
        put_str(meta, class);
        put_str(meta, name);
        meta.extend_from_slice(&[7, 0, 0, 0, 9]); // settings, of odd length
    }

    /// One tile at (1000, 2000): a 400 x 400 m square of ground rising with x
    /// from 10 to 50 m, forest on one half, a road bridge at 100 m over its
    /// corner, and sea beside it.
    fn mesh() -> Mesh {
        let v = [
            // the ground
            [0.0, 10.0, 0.0],
            [400.0, 50.0, 0.0],
            [0.0, 10.0, 400.0],
            [400.0, 50.0, 400.0],
            // the bridge
            [0.0, 100.0, 0.0],
            [120.0, 100.0, 0.0],
            [0.0, 100.0, 120.0],
            // the sea bed
            [0.0, -30.0, 400.0],
            [400.0, -30.0, 400.0],
            [0.0, -30.0, 800.0],
            [400.0, -30.0, 800.0],
        ];
        let tri = [0u32, 1, 2, 1, 3, 2, 4, 5, 6, 7, 8, 9, 8, 10, 9];
        let (mut meta, mut data) = (Vec::new(), vec![0u8; 5]);
        meta.extend_from_slice(&le_u32(&[1, 0]));
        meta.extend_from_slice(&identity());
        meta.extend_from_slice(&le_f32(&[1000.0, 0.0, 2000.0, 1.0]));
        meta.extend_from_slice(&le_f32(&[0.0, -30.0, 0.0, 400.0, 100.0, 800.0]));
        put_stream(&mut meta, &mut data, "TRI", 6, 12, &le_u32(&tri));
        put_stream(
            &mut meta,
            &mut data,
            "TRITYPE",
            4,
            4,
            &le_u32(&[0, 0, 8, 1, 1]),
        );
        put_material(&mut meta, "Surface5.0", "Land");
        put_stream(&mut meta, &mut data, "baseIndex", 4, 4, &le_u32(&[1, 3, 2]));
        put_stream(&mut meta, &mut data, "TRI", 6, 12, &le_u32(&[0, 1, 2]));
        put_material(&mut meta, "Simple5.1", "Forest");
        // The town: the other half of the ground.
        put_stream(&mut meta, &mut data, "baseIndex", 4, 4, &le_u32(&[0, 1, 2]));
        put_stream(&mut meta, &mut data, "TRI", 6, 12, &le_u32(&[0, 1, 2]));
        put_material(&mut meta, "Simple5.1", "Town");
        put_stream(
            &mut meta,
            &mut data,
            "Pbase",
            2,
            12,
            &le_f32(&v.concat().iter().map(|v| *v as f32).collect::<Vec<_>>()),
        );
        let path = std::env::temp_dir().join(format!(
            "dcsm-mesh-{}-{:?}.surface5",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&path, file("landscape5::Surface5File", &meta, &data)).unwrap();
        Mesh::open_file(&path).unwrap()
    }

    #[test]
    fn grid_from_mesh() {
        let m = mesh();
        let spec = GridSpec {
            x0: 1000.0,
            z0: 2000.0,
            step: 100.0,
            nx: 6,
            nz: 9,
        };
        let g = m.grid(spec).unwrap();
        let at = |i: usize, j: usize| {
            (
                (g.sample(i, j) * 100.0).round() / 100.0,
                Surface::from_code(g.surface[i * spec.nz + j]),
            )
        };
        // Under the bridge: the ground's height, DCS's surface "road".
        assert_eq!(at(0, 0), (10.0, Surface::Road));
        assert_eq!(at(1, 1), (20.0, Surface::Land));
        assert_eq!(at(4, 3), (50.0, Surface::Land));
        // The sea is at 0, not at its bed; beyond the mesh is filler.
        assert_eq!(at(2, 6), (0.0, Surface::Water));
        assert_eq!(at(5, 0), (5.0, Surface::Land));
        std::fs::remove_file(&m.file.path).unwrap();
    }

    #[test]
    fn forest_and_roads_from_mesh() {
        let m = mesh();
        let c = m.cover().unwrap();
        // The forest triangle has corners (1400, 2000), (1400, 2400), (1000, 2400).
        assert_eq!(c.forest.forest(1375.0, 2375.0, 10.0), 1.0);
        assert_eq!(c.forest.forest(1025.0, 2025.0, 10.0), 0.0);
        assert_eq!(c.roads.at(1005.0, 2005.0), (true, false));
        assert_eq!(c.roads.at(1105.0, 2105.0), (false, false));
        std::fs::remove_file(&m.file.path).unwrap();
    }

    #[test]
    fn touched_cells() {
        let mut cells = Vec::new();
        // A sliver through three cells, missing every centre.
        touched([[1.0, 1.0], [25.0, 1.0], [25.0, 1.5]], 10.0, |i, j| {
            cells.push((i, j))
        });
        assert_eq!(cells, [(0, 0), (1, 0), (2, 0)]);
        // The far corner of a triangle's box is not touched.
        cells.clear();
        touched([[0.5, 0.5], [29.0, 0.5], [0.5, 29.0]], 10.0, |i, j| {
            cells.push((i, j))
        });
        assert!(cells.contains(&(1, 1)) && !cells.contains(&(2, 2)));
    }

    #[test]
    fn patches() {
        let mesh = mesh().patches().unwrap();
        let shapes = |area, shape| mesh.shapes(area, shape).unwrap();
        let all = [1000.0, 2000.0, 1400.0, 2400.0];
        let [forest] = shapes(all, Shape::Forest)[..] else {
            panic!("one forest triangle")
        };
        assert!(forest.contains(&[1400.0, 2000.0]) && forest.contains(&[1000.0, 2400.0]));
        let [town] = shapes(all, Shape::Town)[..] else {
            panic!("one town triangle")
        };
        assert!(town.contains(&[1000.0, 2000.0]) && !town.contains(&[1400.0, 2400.0]));
        assert!(shapes([5000.0, 2000.0, 5400.0, 2400.0], Shape::Town).is_empty());
        // North-west quarter: ground, forest, the bridge; no sea.
        let p = mesh.patch([1000.0, 2000.0, 1200.0, 2200.0]).unwrap();
        let area = |kind: Ground| -> f64 {
            p.ground
                .chunks_exact(3)
                .map(|t| [0, 1, 2].map(|k| &p.vertices[t[k] as usize]))
                .filter(|t| t[0].kind == kind as u8)
                .map(|[a, b, c]| {
                    f64::from(((b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z)).abs()) / 2.0
                })
                .sum()
        };
        assert!((area(Ground::Land) - 200.0 * 200.0).abs() < 1.0);
        assert!((area(Ground::Road) - 120.0 * 120.0 / 2.0).abs() < 1.0);
        assert_eq!(area(Ground::Water), 0.0);
        for v in &p.vertices {
            assert!((0.0..=200.0).contains(&v.x) && (0.0..=200.0).contains(&v.z));
            if v.kind == Ground::Land as u8 && v.height >= 10.0 {
                // The ground rises with x, by 10 %.
                assert!((v.height - 10.0 - v.x * 0.1).abs() < 0.01);
            }
        }
        // The sea is at 0, not at its bed.
        let sea = mesh.patch([1000.0, 2500.0, 1400.0, 2700.0]).unwrap();
        assert!(!sea.ground.is_empty());
        for &i in &sea.ground {
            let v = &sea.vertices[i as usize];
            assert_eq!((v.kind, v.height), (Ground::Water as u8, 0.0));
        }
        // Nothing there at all.
        let none = mesh.patch([9000.0, 9000.0, 9100.0, 9100.0]).unwrap();
        assert!(none.vertices.is_empty());
    }
}

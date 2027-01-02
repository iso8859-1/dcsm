//! What the editor's 3D view draws: pieces of the ground with the forests,
//! and the objects on it. Close up they come from the map's own files in the
//! user's DCS install (nothing of it is stored), farther away from the
//! cached heights.
//!
//! Tiles, as [`crate::tile_response`] serves them, little endian:
//!
//! `/ground/<theatre>/<west>/<south>/<east>/<north>/<cells>/<1 or 2>`, 2 for
//! the map's own mesh, 1 for a grid of `cells` x `cells`:
//! - header: `u32` vertices, indices of the ground, of the skirt (down from
//!   the edges, against gaps), of the forests;
//! - per vertex: `f32` east and north from the south-west corner, `f32`
//!   height; `u8` normal east and north (128: 0), what it is
//!   ([`dcs_terrain::patch::Ground`]), forest cover;
//! - `u32` indices of the triangles.
//!
//! `/things/<theatre>/<west>/<south>/<east>/<north>/<looks>/1`, `looks` the
//! sum of 1 buildings, 2 trees, 4 fences, 8 masts, 16 small things:
//! - header: `u32` objects, length of the types;
//! - `f64` id per object; then per object `f32` east and north from the
//!   south-west corner, height above the sea, heading (radians); then `u32`
//!   type per object;
//! - the types as JSON: `[name, hit points, look, box]`, the box as
//!   [`dcs_terrain::features::ObjectType::bounds`].
//!
//! `/satellite/<theatre>/<west>/<south>/<east>/<north>/<size>/1`, a square:
//! - header: `u32` pixels along a side (`size`, a power of two, or fewer if
//!   there is no more to see), `f32` metres per pixel of the image in DCS;
//! - the texture as [`dcs_terrain::satellite::Image::blocks`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use dcs_terrain::los::Solid;
use dcs_terrain::mesh::Shape;
use dcs_terrain::patch::{Corner, Ground, Patch, PatchBuilder};
use dcs_terrain::satellite::{self, Satellite};
use dcs_terrain::scene::{Look, Scene, Things};
use dcs_terrain::{Grid, Surface, Terrain};
use serde::Serialize;

use crate::{AppState, Forest, parse_tile_path, render};

/// A map's files, opened.
pub struct Live {
    theatre: String,
    ground: dcs_terrain::mesh::Patches,
    things: Things,
    dir: PathBuf,
    /// Opened when first wanted.
    satellite: OnceLock<Result<Satellite, String>>,
}

/// Whether the 3D view has the map's own files.
#[derive(Serialize, Debug)]
pub struct View3d {
    /// Forests, roads, buildings and exact ground can be shown.
    pub detailed: bool,
    /// The map has a satellite image.
    pub satellite: bool,
    /// Why there are no details.
    pub problem: Option<String>,
}

/// Opens a map's files in the DCS install (`dcs`, or the registry's) for the
/// 3D view (up to about a second).
pub fn open_3d(state: &AppState, theatre: String, dcs: Option<String>) -> Result<View3d, String> {
    let mut live = state.live.lock().unwrap_or_else(|e| e.into_inner());
    // Also when it is this map already: DCS may have been updated since.
    *live = None;
    Ok(match open(theatre, dcs) {
        Ok(l) => {
            let satellite = satellite::available(&l.dir);
            *live = Some(Arc::new(l));
            View3d {
                detailed: true,
                satellite,
                problem: None,
            }
        }
        Err(e) => View3d {
            detailed: false,
            satellite: false,
            problem: Some(e.to_string()),
        },
    })
}

fn open(theatre: String, dcs: Option<String>) -> dcs_terrain::Result<Live> {
    let dir = dcs_terrain::read::terrain_dir(dcs.as_deref().map(Path::new), &theatre)?;
    let models = dcs_terrain::models::read(&dir)?;
    Ok(Live {
        theatre,
        ground: dcs_terrain::mesh::Mesh::open(&dir)?.patches()?,
        things: Scene::open(&dir)?.things(&models),
        dir,
        satellite: OnceLock::new(),
    })
}

/// The buildings around a place as boxes, for the line of sight; opens the
/// map's files if they are not yet.
pub(crate) fn solids(
    state: &AppState,
    theatre: &str,
    dcs: Option<String>,
    (x, z): (f64, f64),
    radius: f64,
) -> dcs_terrain::Result<Vec<Solid>> {
    let live = {
        let mut live = state.live.lock().unwrap_or_else(|e| e.into_inner());
        match live.clone().filter(|l| l.theatre == theatre) {
            Some(l) => l,
            None => live
                .insert(Arc::new(open(theatre.to_owned(), dcs)?))
                .clone(),
        }
    };
    let area = [x - radius, z - radius, x + radius, z + radius];
    let types = live.things.types();
    Ok(live
        .things
        .near(area, |l| l == Look::Building)?
        .into_iter()
        .filter(|o| !see_through(&types[o.kind].name))
        .map(|o| {
            let [x0, _, z0, x1, top, z1] = types[o.kind].bounds.map(f64::from);
            Solid {
                x: o.x,
                z: o.z,
                heading: f64::from(o.heading),
                footprint: [x0, z0, x1, z1],
                top,
            }
        })
        .collect())
}

/// Buildings whose box is mostly air: bridges, cranes, roofs on posts.
fn see_through(name: &str) -> bool {
    name.starts_with("MOST")
        || ["MSTIK", "BRIDGE", "VIADUCT", "KRAN", "CRANE", "CANOPY"]
            .iter()
            .any(|w| name.contains(w))
}

fn live(state: &AppState, theatre: &str) -> Option<Arc<Live>> {
    let live = state.live.lock().unwrap_or_else(|e| e.into_inner());
    live.clone().filter(|l| l.theatre == theatre)
}

/// Most cells along a side of a coarse tile.
const MAX_CELLS: usize = 256;

/// The answer to a `/ground`, `/things` or `/satellite` path; none for others.
pub(crate) fn response(state: &AppState, path: &str) -> Option<(u16, &'static str, Vec<u8>)> {
    let (kind, rest) = path.strip_prefix('/')?.split_once('/')?;
    if !["ground", "things", "satellite"].contains(&kind) {
        return None;
    }
    let Some((theatre, [west, south, east, north], a, b)) = parse_tile_path(rest) else {
        return Some((400, "text/plain", b"bad tile path".to_vec()));
    };
    let live = live(state, &theatre);
    let area = [south, west, north, east];
    let result = match (&live, kind) {
        (Some(l), "ground") if b == 2 => l
            .ground
            .patch(area)
            .map(|p| encode_ground(&p))
            .map_err(|e| e.to_string()),
        (_, "ground") => state.terrain(&theatre).and_then(|t| {
            let forest = state.forest(&theatre)?;
            coarse(&t, &forest, area, a.min(MAX_CELLS))
                .map(|p| encode_ground(&p))
                .map_err(|e| e.to_string())
        }),
        (Some(l), "things") => things(l, area, a as u32).map_err(|e| e.to_string()),
        (Some(l), _) => satellite(l, area, a),
        (None, _) => Err("the map's files are not open".to_owned()),
    };
    Some(match result {
        Ok(body) => (200, "application/octet-stream", body),
        Err(e) => (500, "text/plain", e.into_bytes()),
    })
}

fn satellite(live: &Live, area: [f64; 4], size: usize) -> Result<Vec<u8>, String> {
    let all = live
        .satellite
        .get_or_init(|| Satellite::open(&live.dir).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(Clone::clone)?;
    let size = size.next_power_of_two();
    let image = all
        .image(area[0], area[1], area[2] - area[0], size)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(8 + image.blocks.len());
    out.extend_from_slice(&(image.size as u32).to_le_bytes());
    out.extend_from_slice(&(image.pixel as f32).to_le_bytes());
    out.extend_from_slice(&image.blocks);
    Ok(out)
}

/// Largest pixel (metres) for which the forest and town overlays are drawn
/// from the map's files. Farther out the stored 50 m cells show as much.
const EXACT_PIXEL: f64 = 40.0;
/// Largest pixel for which single trees are drawn in their places.
const TREE_PIXEL: f64 = 8.0;

/// The forest overlay of the flat map. Close up, with the map's files open,
/// it has the forests' exact outlines and the single trees.
pub(crate) fn forest_image(
    state: &AppState,
    theatre: &str,
    forest: &Forest,
    bbox: [f64; 4],
    w: usize,
    h: usize,
) -> Result<Vec<u8>, String> {
    let [west, south, east, north] = bbox;
    let pixel = ((east - west) / w as f64).max((north - south) / h as f64);
    if pixel <= EXACT_PIXEL
        && let Some(l) = live(state, theatre)
    {
        return exact_forest(&l, bbox, w, h, pixel <= TREE_PIXEL).map_err(|e| e.to_string());
    }
    Ok(render::render_forest(forest, bbox, w, h))
}

fn exact_forest(
    live: &Live,
    bbox: [f64; 4],
    w: usize,
    h: usize,
    trees: bool,
) -> dcs_terrain::Result<Vec<u8>> {
    /// No tree's crown is wider.
    const REACH: f64 = 15.0;
    let [west, south, east, north] = bbox;
    let mut mask = render::Mask::new(bbox, w, h);
    for t in live
        .ground
        .shapes([south, west, north, east], Shape::Forest)?
    {
        mask.triangle(t);
    }
    if trees {
        let area = [south - REACH, west - REACH, north + REACH, east + REACH];
        let types = live.things.types();
        for o in live.things.near(area, |l| l == Look::Tree)? {
            let [x0, _, z0, x1, _, z1] = types[o.kind].bounds.map(f64::from);
            let radius = ((x1 - x0) + (z1 - z0)) / 4.0;
            mask.circle(o.x, o.z, radius.clamp(1.0, REACH));
        }
    }
    Ok(mask.image(render::FOREST))
}

/// The town overlay of the flat map, as [`forest_image`].
pub(crate) fn town_image(
    state: &AppState,
    theatre: &str,
    bbox: [f64; 4],
    w: usize,
    h: usize,
) -> Result<Vec<u8>, String> {
    let towns = state.towns(theatre)?;
    let [west, south, east, north] = bbox;
    let pixel = ((east - west) / w as f64).max((north - south) / h as f64);
    if pixel <= EXACT_PIXEL
        && let Some(l) = live(state, theatre)
    {
        let mut mask = render::Mask::new(bbox, w, h);
        let shapes = l.ground.shapes([south, west, north, east], Shape::Town);
        for t in shapes.map_err(|e| e.to_string())? {
            mask.triangle(t);
        }
        return Ok(render::render_town_outlines(&mask, &towns));
    }
    Ok(render::render_towns(&towns, bbox, w, h))
}

/// The ground of an area (min x, min z, max x, max z) as a grid.
fn coarse(
    terrain: &Terrain,
    forest: &Forest,
    area: [f64; 4],
    cells: usize,
) -> dcs_terrain::Result<Patch> {
    let step = [
        (area[2] - area[0]) / cells as f64,
        (area[3] - area[1]) / cells as f64,
    ];
    let mut grids: HashMap<usize, Arc<Grid>> = HashMap::new();
    // One more row around, for the normals.
    let side = cells + 3;
    let at = |i: usize, j: usize| {
        (
            area[0] + (i as f64 - 1.0) * step[0],
            area[1] + (j as f64 - 1.0) * step[1],
        )
    };
    let mut samples: Vec<Option<(f64, bool)>> = vec![None; side * side];
    for i in 0..side {
        for j in 0..side {
            let (x, z) = at(i, j);
            // Finer than the cells is no use, but coarser ones show.
            let Some(index) = terrain.index_at(x, z, step[0].min(step[1]) / 4.0) else {
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(e) = grids.entry(index) {
                e.insert(terrain.grid(index)?);
            }
            let g = &grids[&index];
            let water = g.water(x, z).map_or_else(
                || {
                    matches!(
                        g.surface(x, z),
                        Some(Surface::Water | Surface::ShallowWater)
                    )
                },
                |w| w >= 0.5,
            );
            samples[i * side + j] = g.height(x, z).map(|h| (h, water));
        }
    }
    let corner = |i: usize, j: usize| {
        let (h, water) = samples[i * side + j]?;
        let near = |i: usize, j: usize| samples[i * side + j].map_or(h, |s| s.0);
        let dx = (near(i + 1, j) - near(i - 1, j)) / (2.0 * step[0]);
        let dz = (near(i, j + 1) - near(i, j - 1)) / (2.0 * step[1]);
        let len = (dx * dx + dz * dz + 1.0).sqrt();
        let (x, z) = at(i, j);
        let resolution = step[0].max(step[1]);
        let trees = render::forest_at(forest, x, z, resolution);
        let c = Corner {
            x,
            z,
            height: h,
            normal: [-dx / len, -dz / len],
        };
        Some((c, water, (trees * 255.0) as u8))
    };
    let mut patch = PatchBuilder::new(area);
    for i in 1..=cells {
        for j in 1..=cells {
            let c = [
                corner(i, j),
                corner(i + 1, j),
                corner(i + 1, j + 1),
                corner(i, j + 1),
            ];
            for t in [[c[0], c[1], c[2]], [c[0], c[2], c[3]]] {
                let [Some(a), Some(b), Some(c)] = t else {
                    continue;
                };
                let wet = [a.1, b.1, c.1].iter().filter(|w| **w).count() >= 2;
                let kind = if wet { Ground::Water } else { Ground::Land };
                patch.ground_cover([a.0, b.0, c.0], kind, [a.2, b.2, c.2]);
            }
        }
    }
    Ok(patch.finish())
}

fn encode_ground(p: &Patch) -> Vec<u8> {
    let indices = p.ground.len() + p.skirt.len() + p.forest.len();
    let mut out = Vec::with_capacity(16 + p.vertices.len() * 16 + indices * 4);
    for n in [
        p.vertices.len(),
        p.ground.len(),
        p.skirt.len(),
        p.forest.len(),
    ] {
        out.extend_from_slice(&(n as u32).to_le_bytes());
    }
    let unit = |v: f32| (v * 127.0 + 128.0).round() as u8;
    for v in &p.vertices {
        for f in [v.z, v.x, v.height] {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out.extend_from_slice(&[unit(v.normal[1]), unit(v.normal[0]), v.kind, v.cover]);
    }
    for i in p.ground.iter().chain(&p.skirt).chain(&p.forest) {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out
}

fn bit(look: Look) -> u32 {
    match look {
        Look::Building => 1,
        Look::Tree => 2,
        Look::Fence => 4,
        Look::Mast => 8,
        Look::Small => 16,
    }
}

fn things(live: &Live, area: [f64; 4], looks: u32) -> dcs_terrain::Result<Vec<u8>> {
    let all = live.things.near(area, |l| bit(l) & looks != 0)?;
    let mut types = Vec::new();
    let mut index: HashMap<usize, u32> = HashMap::new();
    let kinds: Vec<u32> = all
        .iter()
        .map(|o| {
            *index.entry(o.kind).or_insert_with(|| {
                let t = &live.things.types()[o.kind];
                types.push((&t.name, t.life, t.look.map_or(0, bit), t.bounds));
                types.len() as u32 - 1
            })
        })
        .collect();
    let names = serde_json::to_vec(&types).unwrap_or_default();
    let mut out = Vec::with_capacity(8 + all.len() * 28 + names.len());
    out.extend_from_slice(&(all.len() as u32).to_le_bytes());
    out.extend_from_slice(&(names.len() as u32).to_le_bytes());
    for o in &all {
        out.extend_from_slice(&(o.id as f64).to_le_bytes());
    }
    for o in &all {
        for v in [o.z - area[1], o.x - area[0], o.y, f64::from(o.heading)] {
            out.extend_from_slice(&(v as f32).to_le_bytes());
        }
    }
    for k in kinds {
        out.extend_from_slice(&k.to_le_bytes());
    }
    out.extend_from_slice(&names);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcs_terrain::GridSpec;

    #[test]
    fn coarse_ground() {
        // Rising with x by 10 %, water where z < 200.
        let spec = GridSpec {
            x0: 0.0,
            z0: 0.0,
            step: 100.0,
            nx: 11,
            nz: 11,
        };
        let grid = Grid {
            spec,
            heights: (0..121).map(|k| (k / 11) as f32 * 10.0).collect(),
            surface: (0..121).map(|k| if k % 11 < 2 { 3 } else { 1 }).collect(),
        };
        let terrain = Terrain::new("Test", vec![grid], Vec::new());
        let p = coarse(&terrain, &Forest::default(), [0.0, 0.0, 800.0, 800.0], 8).unwrap();
        assert_eq!(p.ground.len(), 8 * 8 * 6);
        assert_eq!(p.skirt.len(), 4 * 8 * 6);
        for &i in &p.ground {
            let v = &p.vertices[i as usize];
            assert!((v.height - v.x * 0.1).abs() < 0.01);
            assert!(v.normal[0] <= 0.0 && v.normal[1].abs() < 1e-6);
            assert!(v.kind == Ground::Land as u8 || v.z <= 200.0);
        }
        let bytes = encode_ground(&p);
        let n = p.vertices.len();
        assert_eq!(
            bytes.len(),
            16 + n * 16 + (p.ground.len() + p.skirt.len()) * 4
        );
        assert_eq!(bytes[0..4], (n as u32).to_le_bytes());
        // Partly outside the grid: only what there is.
        let p = coarse(&terrain, &Forest::default(), [500.0, 0.0, 1300.0, 800.0], 8).unwrap();
        assert_eq!(p.ground.len(), 5 * 8 * 6);
    }

    #[test]
    fn open_structures() {
        for n in [
            "MOSTIK",
            "MOST(ROAD)BIG",
            "KRAN-STROI",
            "CANOPY",
            "PORTCRANE02",
        ] {
            assert!(see_through(n), "{n}");
        }
        for n in ["HOME1_A", "BARN_SMALL_01", "ANGAR_A_NEW", "TANK"] {
            assert!(!see_through(n), "{n}");
        }
    }

    #[test]
    fn paths() {
        let state = AppState::new(None);
        assert!(response(&state, "/Test/0/0/1/1/8/1").is_none());
        assert_eq!(response(&state, "/ground/Test/0/0").unwrap().0, 400);
        assert_eq!(response(&state, "/things/Test/0/0/9/9/1/1").unwrap().0, 500);
        let (status, _, _) = response(&state, "/satellite/Test/0/0/9/9/8/1").unwrap();
        assert_eq!(status, 500);
        // No terrain: an empty tile.
        let (status, _, body) = response(&state, "/ground/Test/0/0/900/900/8/1").unwrap();
        assert_eq!((status, body), (200, vec![0; 16]));
    }
}

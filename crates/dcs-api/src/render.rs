//! Renders terrain map images: hillshade over a height tint, and water.
//!
//! Map axes as the UI uses them: east is DCS `z` (mission `y`), north is DCS `x`.

use std::collections::HashMap;
use std::sync::Arc;

use dcs_terrain::{Grid, Surface, Terrain};

/// Largest image side in pixels.
pub const MAX_SIZE: usize = 1024;

/// Hillshade light: from the north-west, 45° above the horizon (east, north, up).
const LIGHT: [f64; 3] = [-0.5, 0.5, std::f64::consts::FRAC_1_SQRT_2];

/// Renders the area `west..east`, `south..north` (metres) as RGBA, `w` x `h`
/// pixels, the first row in the north. Pixels without data are transparent.
pub fn render(
    terrain: &Terrain,
    [west, south, east, north]: [f64; 4],
    w: usize,
    h: usize,
) -> dcs_terrain::Result<Vec<u8>> {
    let px = (east - west) / w as f64;
    let py = (north - south) / h as f64;
    // Use grids no finer than about half a pixel: zoomed out, the overview
    // suffices and the detailed tiles stay unloaded.
    let min_step = px.min(py) * 0.5;

    let mut grids: HashMap<usize, Arc<Grid>> = HashMap::new();
    let (sw, sh) = (w + 2, h + 2);
    let mut heights = vec![f64::NAN; sw * sh];
    let mut surfaces = vec![None; sw * sh];
    for r in 0..sh {
        let x = north - (r as f64 - 0.5) * py;
        for c in 0..sw {
            let z = west + (c as f64 - 0.5) * px;
            let Some(index) = terrain.index_at(x, z, min_step) else {
                continue;
            };
            let grid = match grids.get(&index) {
                Some(g) => g.clone(),
                None => {
                    let g = terrain.grid(index)?;
                    grids.insert(index, g.clone());
                    g
                }
            };
            // Water sampled at 10 m along shores and rivers, where there is.
            // Pixels larger than a sample are water if any sample in them is,
            // so that rivers narrower than a pixel stay unbroken.
            let water = grid.water(x, z).map(|coarse| {
                let fine = &terrain.water;
                let blend = || fine.water(x, z, |x, z| grid.water(x, z).unwrap_or(coarse));
                if px.max(py) > 10.0 {
                    let (hx, hz) = (py / 2.0, px / 2.0);
                    match fine.any_water(x - hx, z - hz, x + hx, z + hz) {
                        Some(true) => 1.0,
                        Some(false) => blend().unwrap_or(coarse),
                        None => coarse,
                    }
                } else {
                    blend().unwrap_or(coarse)
                }
            });
            if let (Some(height), Some(water)) = (grid.height(x, z), water) {
                heights[r * sw + c] = height;
                surfaces[r * sw + c] = match grid.surface(x, z) {
                    _ if water < 0.5 => Some(Surface::Land),
                    Some(Surface::ShallowWater) => Some(Surface::ShallowWater),
                    _ => Some(Surface::Water),
                };
            }
        }
    }

    // Exaggerate relief when zoomed out, where slopes average out.
    let relief = (px / 50.0).clamp(1.0, 4.0);
    let mut rgba = vec![0u8; w * h * 4];
    for r in 0..h {
        for c in 0..w {
            let i = (r + 1) * sw + c + 1;
            let height = heights[i];
            let Some(surface) = surfaces[i] else {
                continue;
            };
            let at = |j: usize| {
                if heights[j].is_nan() {
                    height
                } else {
                    heights[j]
                }
            };
            let dzdx = (at(i + 1) - at(i - 1)) / (2.0 * px) * relief;
            let dzdy = (at(i - sw) - at(i + sw)) / (2.0 * py) * relief;
            let len = (dzdx * dzdx + dzdy * dzdy + 1.0).sqrt();
            let shade = ((-dzdx * LIGHT[0] - dzdy * LIGHT[1] + LIGHT[2]) / len).max(0.0);

            let (color, lit) = match surface {
                Surface::Water => ([150.0, 190.0, 225.0], false),
                Surface::ShallowWater => ([175.0, 210.0, 232.0], false),
                // Roads and runways are narrower than the samples (100 m):
                // single samples would show as blocks. The UI draws runways
                // from the airfield data.
                _ => (tint(height), true),
            };
            let k = if lit { 0.45 + 0.75 * shade } else { 1.0 };
            let o = (r * w + c) * 4;
            for ch in 0..3 {
                rgba[o + ch] = (color[ch] * k).clamp(0.0, 255.0) as u8;
            }
            rgba[o + 3] = 255;
        }
    }
    Ok(rgba)
}

/// Metres between contour lines, by the size of a pixel; none when zoomed out
/// so far that they would only darken the hills.
fn contour_interval(pixel: f64) -> Option<f64> {
    [
        (6.0, 10.0),
        (20.0, 20.0),
        (50.0, 50.0),
        (120.0, 100.0),
        (300.0, 200.0),
    ]
    .iter()
    .find(|(px, _)| pixel <= *px)
    .map(|(_, i)| *i)
}

/// Contour lines overlay, every fifth one stronger.
pub fn render_contours(
    terrain: &Terrain,
    [west, south, east, north]: [f64; 4],
    w: usize,
    h: usize,
) -> dcs_terrain::Result<Vec<u8>> {
    let px = (east - west) / w as f64;
    let py = (north - south) / h as f64;
    let mut rgba = vec![0u8; w * h * 4];
    let Some(interval) = contour_interval(px.max(py)) else {
        return Ok(rgba);
    };
    let (sw, sh) = (w + 2, h + 2);
    let mut heights = vec![f64::NAN; sw * sh];
    let mut grids: HashMap<usize, Arc<Grid>> = HashMap::new();
    for r in 0..sh {
        let x = north - (r as f64 - 0.5) * py;
        for c in 0..sw {
            let z = west + (c as f64 - 0.5) * px;
            let Some(index) = terrain.index_at(x, z, px.min(py) * 0.5) else {
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(e) = grids.entry(index) {
                e.insert(terrain.grid(index)?);
            }
            if let Some(v) = grids[&index].height(x, z) {
                heights[r * sw + c] = v / interval;
            }
        }
    }
    for r in 0..h {
        for c in 0..w {
            let i = (r + 1) * sw + c + 1;
            let v = heights[i];
            // Lines per pixel: how steep it is here.
            let slope = ((heights[i + 1] - heights[i - 1]) / 2.0)
                .hypot((heights[i - sw] - heights[i + sw]) / 2.0);
            if slope.is_nan() || slope < 1e-4 {
                continue;
            }
            let line = v.round();
            let major = line.rem_euclid(5.0) == 0.0;
            // Where they run together, only a tone.
            let dense = (0.35 / slope).min(1.0);
            let pixels = (v - line).abs() / slope;
            let a = ((if major { 1.4 } else { 1.0 }) - pixels).clamp(0.0, 1.0) * dense;
            let o = (r * w + c) * 4;
            rgba[o..o + 4].copy_from_slice(&[
                115,
                75,
                40,
                (a * if major { 220.0 } else { 130.0 }) as u8,
            ]);
        }
    }
    Ok(rgba)
}

/// Trees per 100 m cell at which the forest shading is full (Caucasus: half
/// the cells with trees have 1 or 2, the densest about 60).
const FULL_TREES: f64 = 15.0;
/// Share of the ground under buildings at which the town shading is full.
const FULL_TOWN: f64 = 0.08;

/// An overlay image: transparent, `rgb` where `amount(x, z, resolution)`
/// (0 to 1) is above a trace, more opaque the more.
fn overlay(
    [west, south, east, north]: [f64; 4],
    w: usize,
    h: usize,
    rgb: [u8; 3],
    opacity: f64,
    amount: impl Fn(f64, f64, f64) -> f64,
) -> Vec<u8> {
    let px = (east - west) / w as f64;
    let py = (north - south) / h as f64;
    let resolution = px.max(py);
    let mut rgba = vec![0u8; w * h * 4];
    for r in 0..h {
        let x = north - (r as f64 + 0.5) * py;
        for c in 0..w {
            let z = west + (c as f64 + 0.5) * px;
            let a = amount(x, z, resolution).clamp(0.0, 1.0);
            if a < 0.03 {
                continue;
            }
            let o = (r * w + c) * 4;
            rgba[o..o + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], (a * opacity) as u8]);
        }
    }
    rgba
}

/// Pixels larger than this (metres) show no road surfaces: they would only
/// make the land lighter.
const MAX_ROAD_PIXEL: f64 = 40.0;

/// Road overlay: the 10 m squares with roads and railways, in the colours of
/// the map's lines, which are drawn over them.
pub fn render_roads(
    roads: Option<&dcs_terrain::roads::RoadMap>,
    [west, south, east, north]: [f64; 4],
    w: usize,
    h: usize,
) -> dcs_terrain::Result<Vec<u8>> {
    let px = (east - west) / w as f64;
    let py = (north - south) / h as f64;
    let mut rgba = vec![0u8; w * h * 4];
    let Some(roads) = roads.filter(|_| px.max(py) <= MAX_ROAD_PIXEL) else {
        return Ok(rgba);
    };
    let area = roads.area(south, west, north, east)?;
    // A pixel larger than a square shows any road in it, so roads stay whole.
    let step = dcs_terrain::roads::STEP;
    let (nx, nz) = (
        (py / step).ceil().max(1.0) as usize,
        (px / step).ceil().max(1.0) as usize,
    );
    for r in 0..h {
        for c in 0..w {
            let (mut road, mut rail) = (false, false);
            for a in 0..nx {
                let x = north - (r as f64 + (a as f64 + 0.5) / nx as f64) * py;
                for b in 0..nz {
                    let z = west + (c as f64 + (b as f64 + 0.5) / nz as f64) * px;
                    let s = area.at(x, z);
                    road |= s.0;
                    rail |= s.1;
                }
            }
            let color = match (road, rail) {
                (true, _) => [250, 245, 230, 170],
                (_, true) => [90, 70, 60, 150],
                _ => continue,
            };
            let o = (r * w + c) * 4;
            rgba[o..o + 4].copy_from_slice(&color);
        }
    }
    Ok(rgba)
}

pub(crate) const FOREST: [u8; 3] = [30, 105, 40];
pub(crate) const TOWN: [u8; 3] = [215, 135, 35];
const OPACITY: f64 = 150.0;
/// Ground under a single tree, square metres (a crown of 8 m).
const CROWN: f64 = 50.0;

/// Forest overlay: green by how much of the ground is under trees.
pub fn render_forest(forest: &crate::Forest, bbox: [f64; 4], w: usize, h: usize) -> Vec<u8> {
    overlay(bbox, w, h, FOREST, OPACITY, |x, z, res| {
        forest_at(forest, x, z, res)
    })
}

/// How much forest there is, 0 to 1. On a map whose own forests are known,
/// its single trees count with the ground they cover; else, where the land
/// cover misses them, by their number.
pub fn forest_at(forest: &crate::Forest, x: f64, z: f64, resolution: f64) -> f64 {
    let single = forest.trees.density(x, z, resolution);
    let cover = forest
        .cover
        .as_ref()
        .map_or(0.0, |c| c.share(x, z, resolution));
    if forest.own {
        (cover + single * CROWN / forest.trees.cell.powi(2).max(CROWN)).min(1.0)
    } else {
        (single / FULL_TREES).clamp(0.0, 1.0).powf(0.7).max(cover)
    }
}

/// Places per side of a pixel at which [`Mask`] looks.
const SUB: usize = 4;

/// Shapes drawn as the share of each pixel under them; overlapping ones
/// count once.
pub struct Mask {
    bbox: [f64; 4],
    w: usize,
    h: usize,
    /// A bit per place.
    pixels: Vec<u16>,
}

impl Mask {
    pub fn new(bbox: [f64; 4], w: usize, h: usize) -> Mask {
        Mask {
            bbox,
            w,
            h,
            pixels: vec![0; w * h],
        }
    }

    /// Fills, in every row of places from `low` to `high` (x, north), what
    /// `span` gives for its x: from and to (z, east).
    fn fill(&mut self, low: f64, high: f64, span: impl Fn(f64) -> Option<(f64, f64)>) {
        let [west, south, east, north] = self.bbox;
        let (cols, rows) = (self.w * SUB, self.h * SUB);
        let (dx, dz) = ((north - south) / rows as f64, (east - west) / cols as f64);
        // The first place at or after `v`, in places.
        let first = |v: f64, n: usize| (v - 0.5).ceil().clamp(0.0, n as f64) as usize;
        for r in first((north - high) / dx, rows)..first((north - low) / dx, rows) {
            let Some((from, to)) = span(north - (r as f64 + 0.5) * dx) else {
                continue;
            };
            for c in first((from - west) / dz, cols)..first((to - west) / dz, cols) {
                self.pixels[r / SUB * self.w + c / SUB] |= 1 << (r % SUB * SUB + c % SUB);
            }
        }
    }

    /// A triangle of (x, z).
    pub fn triangle(&mut self, t: [[f64; 2]; 3]) {
        let xs = t.map(|p| p[0]);
        let low = xs[0].min(xs[1]).min(xs[2]);
        let high = xs[0].max(xs[1]).max(xs[2]);
        self.fill(low, high, |x| {
            let mut span: Option<(f64, f64)> = None;
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if (a[0] <= x) != (b[0] <= x) {
                    let z = a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]);
                    span = Some(span.map_or((z, z), |(l, h)| (l.min(z), h.max(z))));
                }
            }
            span
        });
    }

    pub fn circle(&mut self, x: f64, z: f64, radius: f64) {
        self.fill(x - radius, x + radius, |at| {
            let half = (radius * radius - (at - x).powi(2)).max(0.0).sqrt();
            Some((z - half, z + half))
        });
    }

    /// The overlay of what was drawn.
    pub fn image(&self, rgb: [u8; 3]) -> Vec<u8> {
        self.shaded(rgb, |_, _, _| 1.0)
    }

    /// The overlay, lighter where `amount(x, z, resolution)` is below 1.
    pub fn shaded(&self, rgb: [u8; 3], amount: impl Fn(f64, f64, f64) -> f64) -> Vec<u8> {
        let [west, south, east, north] = self.bbox;
        let px = (east - west) / self.w as f64;
        let py = (north - south) / self.h as f64;
        let full = (SUB * SUB) as f64;
        self.pixels
            .iter()
            .enumerate()
            .flat_map(|(k, p)| {
                let mut a = f64::from(p.count_ones()) / full * OPACITY;
                if a > 0.0 {
                    let x = north - ((k / self.w) as f64 + 0.5) * py;
                    let z = west + ((k % self.w) as f64 + 0.5) * px;
                    a *= amount(x, z, px.max(py));
                }
                [rgb[0], rgb[1], rgb[2], a as u8]
            })
            .collect()
    }
}

/// Town overlay: orange where buildings cover the ground.
pub fn render_towns(
    towns: &dcs_terrain::objects::Density,
    bbox: [f64; 4],
    w: usize,
    h: usize,
) -> Vec<u8> {
    overlay(bbox, w, h, TOWN, OPACITY, |x, z, res| {
        built_up(towns, x, z, res)
    })
}

/// How much of a town there is by its buildings, 0 to 1.
fn built_up(towns: &dcs_terrain::objects::Density, x: f64, z: f64, resolution: f64) -> f64 {
    // Below a third of full, nothing: scattered houses are not a town.
    ((towns.density(x, z, resolution) / FULL_TOWN - 0.33) * 1.5).clamp(0.0, 1.0)
}

/// Town overlay of the map's own built-up ground, drawn in `outlines`. Some
/// maps (Caucasus) have it far around the houses: lighter where few are.
pub fn render_town_outlines(outlines: &Mask, towns: &dcs_terrain::objects::Density) -> Vec<u8> {
    const EMPTY: f64 = 0.4;
    outlines.shaded(TOWN, |x, z, res| {
        EMPTY + (1.0 - EMPTY) * built_up(towns, x, z, res)
    })
}

/// Land colour by height.
fn tint(h: f64) -> [f64; 3] {
    const STOPS: [(f64, [f64; 3]); 6] = [
        (0.0, [150.0, 180.0, 130.0]),
        (300.0, [185.0, 195.0, 145.0]),
        (1000.0, [205.0, 190.0, 150.0]),
        (2000.0, [180.0, 160.0, 135.0]),
        (3000.0, [200.0, 195.0, 190.0]),
        (4500.0, [245.0, 245.0, 245.0]),
    ];
    if h <= STOPS[0].0 {
        return STOPS[0].1;
    }
    for pair in STOPS.windows(2) {
        let ((h0, c0), (h1, c1)) = (pair[0], pair[1]);
        if h <= h1 {
            let t = (h - h0) / (h1 - h0);
            return [0, 1, 2].map(|k| c0[k] + (c1[k] - c0[k]) * t);
        }
    }
    STOPS[STOPS.len() - 1].1
}

/// Encodes RGBA pixels as PNG.
pub fn png(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().expect("PNG header");
        writer.write_image_data(rgba).expect("PNG data");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcs_terrain::GridSpec;

    #[test]
    fn mask_has_the_share_of_a_pixel() {
        // 10 x 10 pixels of 10 m.
        let mut m = Mask::new([0.0, 0.0, 100.0, 100.0], 10, 10);
        // The south-west half, in two triangles that overlap.
        m.triangle([[0.0, 0.0], [100.0, 0.0], [0.0, 100.0]]);
        m.triangle([[0.0, 0.0], [50.0, 0.0], [0.0, 50.0]]);
        let alpha = |m: &Mask, r: usize, c: usize| m.image(FOREST)[(r * 10 + c) * 4 + 3];
        assert_eq!(alpha(&m, 9, 0), OPACITY as u8);
        assert_eq!(alpha(&m, 0, 9), 0);
        // On the diagonal about half.
        assert!((40..110).contains(&alpha(&m, 5, 5)), "{}", alpha(&m, 5, 5));
        // A circle has its area, also partly outside.
        let mut m = Mask::new([0.0, 0.0, 100.0, 100.0], 10, 10);
        m.circle(50.0, 50.0, 30.0);
        m.circle(100.0, 0.0, 5.0);
        let places: u32 = m.pixels.iter().map(|p| p.count_ones()).sum();
        let area = f64::from(places) * 6.25;
        assert!((area - 2827.0 - 20.0).abs() < 60.0, "{area}");
    }

    #[test]
    fn towns_keep_their_outline_and_are_lighter_without_houses() {
        let houses = (0..3).flat_map(|i| (0..3).map(move |j| ((i, j), 1.0)));
        let towns = dcs_terrain::objects::Density::new(100.0, houses.collect());
        // 20 x 10 pixels of 100 m: the town has the lower half, its houses
        // only the south-west.
        let mut m = Mask::new([0.0, 0.0, 2000.0, 1000.0], 20, 10);
        m.triangle([[0.0, 0.0], [500.0, 0.0], [0.0, 2000.0]]);
        m.triangle([[500.0, 2000.0], [500.0, 0.0], [0.0, 2000.0]]);
        let image = render_town_outlines(&m, &towns);
        let alpha = |r: usize, c: usize| image[(r * 20 + c) * 4 + 3];
        assert_eq!(alpha(8, 1), OPACITY as u8);
        assert_eq!(alpha(8, 15), (OPACITY * 0.4) as u8);
        assert_eq!(alpha(2, 1), 0);
    }

    #[test]
    fn single_trees_count_with_their_ground() {
        let mut f = crate::Forest {
            trees: dcs_terrain::objects::Density::new(
                100.0,
                (0..9).map(|k| ((k / 3, k % 3), 15.0)).collect(),
            ),
            ..Default::default()
        };
        assert_eq!(forest_at(&f, 150.0, 150.0, 10.0), 1.0);
        f.own = true;
        assert!((forest_at(&f, 150.0, 150.0, 10.0) - 0.075).abs() < 1e-6);
    }

    #[test]
    fn renders_a_slope_and_leaves_gaps_transparent() {
        // 10 x 10 km rising to the east, water in the north-west corner.
        let n = 11;
        let mut grid = Grid {
            spec: GridSpec {
                x0: 0.0,
                z0: 0.0,
                step: 1000.0,
                nx: n,
                nz: n,
            },
            heights: (0..n * n).map(|k| (k % n) as f32 * 100.0).collect(),
            surface: vec![1; n * n],
        };
        for (i, j) in [(n - 2, 0), (n - 2, 1), (n - 1, 0), (n - 1, 1)] {
            grid.surface[i * n + j] = 3;
        }
        let t = Terrain::new("Test", vec![grid], vec![]);
        // 20 km wide, so the eastern half has no data.
        let img = render(&t, [0.0, 0.0, 20_000.0, 10_000.0], 20, 10).unwrap();
        let px = |r: usize, c: usize| &img[(r * 20 + c) * 4..(r * 20 + c) * 4 + 4];
        assert_eq!(px(5, 5)[3], 255);
        assert_eq!(px(5, 15)[3], 0, "no data east of the grid");
        assert_eq!(px(0, 0)[..3], [150, 190, 225], "water, unshaded");
        // A slope rising to the east faces west, towards the light: brighter
        // than flat ground.
        let flat = tint(450.0).map(|v| (v * (0.45 + 0.75 * LIGHT[2])) as u8);
        assert!(px(5, 5)[0] > flat[0], "{:?} vs flat {flat:?}", px(5, 5));
        assert!(!png(&img, 20, 10).is_empty());
    }
}

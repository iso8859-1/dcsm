//! Line of sight over the terrain: which ground around an observer can be
//! seen (a viewshed), on a square grid centred on the observer.
//!
//! Heights come from the cached grids. Buildings (boxes) and forests can
//! block the view as well ([`Cover`]); one sees [`FOREST_DEPTH`] into a
//! forest. The grid is swept along rays from the observer to
//! every cell on its border; along a ray, a point is visible when the angle
//! up to it is at least the steepest angle to the terrain before it. A cell
//! counts as visible if at least half of the rays through it see it.
//! [`nested`] adds finer grids around the observer, where buildings are
//! narrower than the cells of a large radius.
//!
//! The earth's curvature lowers distant terrain by `d² / (2 k R)`; `k` is
//! the refraction factor (1: geometric, 4/3: the usual radar horizon).

use crate::{Result, Surface, Terrain};

/// Earth radius in metres.
pub const EARTH_RADIUS: f64 = 6_371_000.0;

/// Cell states in [`Viewshed::visible`].
pub const HIDDEN: u8 = 0;
pub const VISIBLE: u8 = 1;
/// Farther than the radius, or no terrain data.
pub const OUTSIDE: u8 = 2;

/// What to compute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// Observer position (DCS x = north, z = east).
    pub x: f64,
    pub z: f64,
    /// Eye height above the ground at the observer, metres.
    pub eye: f64,
    /// Height above the ground of what is looked for (0: the ground itself).
    pub target: f64,
    /// Radius in metres.
    pub radius: f64,
    /// Cell size in metres.
    pub step: f64,
    /// Refraction factor for the earth's curvature; None for a flat earth.
    pub curvature: Option<f64>,
    /// The whole square, not only the circle in it.
    pub square: bool,
}

/// A viewshed. Row 0 is the northernmost row, column 0 the westernmost.
#[derive(Debug, Clone)]
pub struct Viewshed {
    pub n: usize,
    pub step: f64,
    /// Position of cell (0, 0): x (north) and z (east).
    pub x0: f64,
    pub z0: f64,
    /// Eye height above sea level.
    pub eye: f64,
    /// Ground height per cell (NaN without data).
    pub heights: Vec<f32>,
    /// [`HIDDEN`], [`VISIBLE`] or [`OUTSIDE`] per cell.
    pub visible: Vec<u8>,
    /// [`Surface`] code per cell (0 without data).
    pub surface: Vec<u8>,
}

impl Viewshed {
    /// Centre of cell `(row, col)`: x (north), z (east).
    pub fn position(&self, row: usize, col: usize) -> (f64, f64) {
        (
            self.x0 - row as f64 * self.step,
            self.z0 + col as f64 * self.step,
        )
    }
}

/// Curvature drop at distance `d`.
fn drop(d: f64, curvature: Option<f64>) -> f64 {
    curvature.map_or(0.0, |k| d * d / (2.0 * k * EARTH_RADIUS))
}

/// Cells of a grid per cell of the next finer one, along a side. Odd: the
/// edges of the finer grid then lie on those of the coarser one.
const FINER: usize = 5;
/// Cells this small (metres) need no finer grid.
const FINE: f64 = 2.0;

/// A viewshed and finer ones of the ground around the observer, each a
/// square of whole cells of the one before it, with at most `most` cells
/// along a side.
pub fn nested(terrain: &Terrain, p: &Params, cover: &Cover, most: usize) -> Result<Vec<Viewshed>> {
    let mut levels = vec![*p];
    // Squares within the circle.
    let mut reach = p.radius / std::f64::consts::SQRT_2;
    let mut coarse = p.step;
    while coarse > FINE {
        let step = coarse / FINER as f64;
        reach = reach.min((most / 2) as f64 * step);
        let whole = (reach / coarse - 0.5).floor();
        if whole < 1.0 {
            break;
        }
        let half = whole as usize * FINER + FINER / 2;
        levels.push(Params {
            // Not a hair more than that many cells.
            radius: (half as f64 - 0.01) * step,
            step,
            square: true,
            ..*p
        });
        coarse = step;
    }
    std::thread::scope(|s| {
        let runs: Vec<_> = levels
            .iter()
            .map(|p| s.spawn(|| viewshed(terrain, p, cover)))
            .collect();
        runs.into_iter()
            .map(|r| r.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

/// Computes a viewshed. Fails only when terrain grids cannot be read.
pub fn viewshed(terrain: &Terrain, p: &Params, cover: &Cover) -> Result<Viewshed> {
    let half = (p.radius / p.step).ceil().max(1.0) as usize;
    let n = 2 * half + 1;
    let x0 = p.x + half as f64 * p.step;
    let z0 = p.z - half as f64 * p.step;
    let mut heights = vec![f32::NAN; n * n];
    let mut surface = vec![0u8; n * n];
    for r in 0..n {
        let x = x0 - r as f64 * p.step;
        for c in 0..n {
            let z = z0 + c as f64 * p.step;
            if let Some(h) = terrain.height(x, z)? {
                heights[r * n + c] = h as f32;
                surface[r * n + c] = terrain.surface(x, z)?.map_or(0, Surface::code);
            }
        }
    }
    let ground = terrain
        .height(p.x, p.z)?
        .unwrap_or(heights[half * n + half] as f64);
    let eye = ground + p.eye;
    let mut woods = Vec::new();
    if let Some(is_forest) = cover.forest {
        woods.reserve(n * n);
        for r in 0..n {
            let x = x0 - r as f64 * p.step;
            woods.extend((0..n).map(|c| is_forest(x, z0 + c as f64 * p.step)));
        }
    }
    let visible = sweep(&heights, &woods, cover.boxes, n, p, eye);
    Ok(Viewshed {
        n,
        step: p.step,
        x0,
        z0,
        eye,
        heights,
        visible,
        surface,
    })
}

/// A building: a solid box on the ground.
#[derive(Debug, Clone, Copy)]
pub struct Solid {
    pub x: f64,
    pub z: f64,
    /// Radians, clockwise from north.
    pub heading: f64,
    /// Footprint in the building's axes (x forward, z right): min x, z, max
    /// x, z.
    pub footprint: [f64; 4],
    /// Height above the ground.
    pub top: f64,
}

/// What stands on the ground and blocks the view.
#[derive(Default)]
pub struct Cover<'a> {
    pub boxes: &'a [Solid],
    /// Whether there is forest at a place (x, z); None: forests do not block.
    pub forest: Option<&'a (dyn Fn(f64, f64) -> bool + Sync)>,
}

/// Height of forests, metres. DCS gives none for its forest areas: that of
/// usual trees.
pub const FOREST_HEIGHT: f64 = 15.0;
/// How far one sees into (or out of) a forest, metres.
pub const FOREST_DEPTH: f64 = 50.0;

/// The rays of the sweep: to every cell on the border, by angle.
fn rays(half: i64) -> Vec<(f64, i64, i64)> {
    let mut rays: Vec<(f64, i64, i64)> = (-half..half)
        .flat_map(|k| [(-half, k), (k, half), (half, -k), (-k, -half)])
        .map(|(r, c)| ((c as f64).atan2(-r as f64), r, c))
        .collect();
    rays.sort_by(|a, b| a.0.total_cmp(&b.0));
    rays
}

/// What the boxes hide: ray, distance from which on, and up to which slope;
/// by ray and distance.
fn shadows(
    boxes: &[Solid],
    rays: &[(f64, i64, i64)],
    p: &Params,
    eye: f64,
    ground: impl Fn(f64, f64) -> Option<f64>,
) -> Vec<(u32, f32, f32)> {
    use std::f64::consts::{PI, SQRT_2, TAU};
    let mut out = Vec::new();
    let reach = p.radius * if p.square { SQRT_2 } else { 1.0 };
    for b in boxes {
        let (sin, cos) = b.heading.sin_cos();
        let [x0, z0, x1, z1] = b.footprint;
        // The observer in the box's axes.
        let (dx, dz) = (p.x - b.x, p.z - b.z);
        let o = [dx * cos + dz * sin, dz * cos - dx * sin];
        if o[0] >= x0 && o[0] <= x1 && o[1] >= z0 && o[1] <= z1 {
            // In or on it: it does not block its own view.
            continue;
        }
        let far = [x0, x1].into_iter().flat_map(|x| [(x, z0), (x, z1)]);
        if far.clone().all(|(x, z)| (x - o[0]).hypot(z - o[1]) > reach) {
            continue;
        }
        let Some(h) = ground(b.x, b.z) else {
            continue;
        };
        // Angles of the corners, around that of the middle.
        let mid = ((z0 + z1) / 2.0 - o[1]).atan2((x0 + x1) / 2.0 - o[0]);
        let (mut lo, mut hi) = (0f64, 0f64);
        for (x, z) in far {
            let a = ((z - o[1]).atan2(x - o[0]) - mid + PI).rem_euclid(TAU) - PI;
            lo = lo.min(a);
            hi = hi.max(a);
        }
        let from = (mid + b.heading + lo + PI).rem_euclid(TAU) - PI;
        let start = rays.partition_point(|r| r.0 < from);
        for k in 0..rays.len() {
            let i = (start + k) % rays.len();
            let angle = rays[i].0;
            if (angle - from).rem_euclid(TAU) > hi - lo {
                break;
            }
            let (s, c) = (angle - b.heading).sin_cos();
            let (mut near, mut end) = (0f64, f64::INFINITY);
            for (o, d, a, b) in [(o[0], c, x0, x1), (o[1], s, z0, z1)] {
                if d.abs() < 1e-12 {
                    if o < a || o > b {
                        end = -1.0;
                    }
                    continue;
                }
                let (t0, t1) = ((a - o) / d, (b - o) / d);
                near = near.max(t0.min(t1));
                end = end.min(t0.max(t1));
            }
            if end <= near {
                continue;
            }
            let slope = |d: f64| (h + b.top - drop(d, p.curvature) - eye) / d;
            let steep = slope(near.max(0.1)).max(slope(end));
            out.push((i as u32, end as f32, steep as f32));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    out
}

/// The radial sweep over a height grid centred on the observer. `woods`:
/// forest per cell, or empty.
fn sweep(
    heights: &[f32],
    woods: &[bool],
    boxes: &[Solid],
    n: usize,
    p: &Params,
    eye: f64,
) -> Vec<u8> {
    let half = (n / 2) as i64;
    // Rays that see a cell less those that do not; MIN: none came by.
    let mut votes = vec![i32::MIN; n * n];
    let centre = half as usize * n + half as usize;
    votes[centre] = 1;
    let radius2 = if p.square {
        f64::INFINITY
    } else {
        (p.radius / p.step).powi(2)
    };
    let rays = rays(half);
    let ground = |x: f64, z: f64| {
        let r = half - ((x - p.x) / p.step).round() as i64;
        let c = half + ((z - p.z) / p.step).round() as i64;
        let inside = (0..n as i64).contains(&r) && (0..n as i64).contains(&c);
        let h = f64::from(*heights.get(inside.then(|| r as usize * n + c as usize)?)?);
        (!h.is_nan()).then_some(h)
    };
    let shadows = shadows(boxes, &rays, p, eye, ground);
    let mut next = 0;
    for (number, &(_, er, ec)) in rays.iter().enumerate() {
        while next < shadows.len() && (shadows[next].0 as usize) < number {
            next += 1;
        }
        let len = er.abs().max(ec.abs());
        let stride = ((er * er + ec * ec) as f64).sqrt() / len as f64 * p.step;
        let mut steepest = f64::NEG_INFINITY;
        // Metres of forest without a gap up to here.
        let mut wood = 0.0;
        for t in 1..=len {
            let fr = er as f64 * t as f64 / len as f64;
            let fc = ec as f64 * t as f64 / len as f64;
            let (r, c) = (half + fr.round() as i64, half + fc.round() as i64);
            let (dr, dc) = ((r - half) as f64, (c - half) as f64);
            let cells2 = dr * dr + dc * dc;
            if cells2 > radius2 {
                break;
            }
            // The buildings passed since the last cell.
            while let Some(&(ray, end, slope)) = shadows.get(next)
                && ray as usize == number
                && f64::from(end) < t as f64 * stride
            {
                steepest = steepest.max(f64::from(slope));
                next += 1;
            }
            let i = r as usize * n + c as usize;
            let h = heights[i] as f64;
            if h.is_nan() {
                continue;
            }
            let d = cells2.sqrt() * p.step;
            let ground = h - drop(d, p.curvature);
            let slope = |up: f64| (ground + up - eye) / d;
            let seen = slope(p.target) >= steepest;
            let before = if votes[i] == i32::MIN { 0 } else { votes[i] };
            votes[i] = before + if seen { 1 } else { -1 };
            steepest = steepest.max(slope(0.0));
            if woods.get(i) == Some(&true) {
                wood += stride;
                if wood >= FOREST_DEPTH {
                    steepest = steepest.max(slope(FOREST_HEIGHT));
                }
            } else {
                wood = 0.0;
            }
        }
    }
    let state = |v: i32| match v {
        i32::MIN => OUTSIDE,
        0.. => VISIBLE,
        _ => HIDDEN,
    };
    votes.into_iter().map(state).collect()
}

/// Whether `target` (height above sea level) at `(tx, tz)` can be seen from
/// an eye at `(x, z, eye)`, by walking the line between them every `step`
/// metres. For checks of single lines (and against DCS's `land.isVisible`).
pub fn line_visible(
    terrain: &Terrain,
    (x, z, eye): (f64, f64, f64),
    (tx, tz, target): (f64, f64, f64),
    step: f64,
    curvature: Option<f64>,
) -> Result<bool> {
    let d = ((tx - x).powi(2) + (tz - z).powi(2)).sqrt();
    if d < step {
        return Ok(true);
    }
    let target_slope = (target - drop(d, curvature) - eye) / d;
    let samples = (d / step).floor() as usize;
    for i in 1..samples {
        let s = i as f64 * step;
        let f = s / d;
        let Some(h) = terrain.height(x + (tx - x) * f, z + (tz - z) * f)? else {
            continue;
        };
        if (h - drop(s, curvature) - eye) / s > target_slope {
            return Ok(false);
        }
    }
    Ok(true)
}

/// DCS's own line of sight from a visibility export (see
/// [`crate::export::ExportSpec::visibility`]).
#[derive(Debug, Clone, Default)]
pub struct Check {
    pub theatre: String,
    /// Target heights above the ground.
    pub targets: Vec<f64>,
    pub observers: Vec<CheckObserver>,
}

#[derive(Debug, Clone, Default)]
pub struct CheckObserver {
    pub x: f64,
    pub z: f64,
    /// Eye height above sea level.
    pub eye: f64,
    /// Target points: x, z, ground height, and per target height whether
    /// DCS sees it.
    pub points: Vec<(f64, f64, f64, Vec<bool>)>,
}

/// True for a visibility export file.
pub fn is_check(text: &str) -> bool {
    text.lines().take(6).any(|l| l.trim() == "kind visibility")
}

/// Reads a visibility export file.
pub fn parse_check(text: &str) -> std::result::Result<Check, String> {
    let mut check = Check::default();
    for (n, line) in text.lines().enumerate() {
        let bad = || format!("line {}: {line:?}", n + 1);
        let mut parts = line.split_whitespace();
        let num = |s: Option<&str>| s.and_then(|s| s.parse::<f64>().ok()).ok_or_else(bad);
        match parts.next() {
            Some("theatre") => check.theatre = parts.collect::<Vec<_>>().join(" "),
            Some("los") => {
                num(parts.next())?;
                check.targets = parts
                    .map(|p| p.parse().map_err(|_| bad()))
                    .collect::<std::result::Result<_, _>>()?;
            }
            Some("o") => check.observers.push(CheckObserver {
                x: num(parts.next())?,
                z: num(parts.next())?,
                eye: num(parts.next())?,
                points: Vec::new(),
            }),
            Some("v") => {
                let (x, z, g) = (num(parts.next())?, num(parts.next())?, num(parts.next())?);
                let seen: Vec<bool> = parts
                    .next()
                    .ok_or_else(bad)?
                    .bytes()
                    .map(|b| b == b'1')
                    .collect();
                check
                    .observers
                    .last_mut()
                    .ok_or_else(bad)?
                    .points
                    .push((x, z, g, seen));
            }
            _ => {}
        }
    }
    if check.observers.is_empty() {
        return Err("no observers (an unfinished export?)".to_owned());
    }
    Ok(check)
}

/// How well a curvature model agrees with DCS.
#[derive(Debug, Clone, PartialEq)]
pub struct Agreement {
    /// "flat", "curved" (k = 1), "radar" (k = 4/3).
    pub model: &'static str,
    pub curvature: Option<f64>,
    pub checks: usize,
    pub agree: usize,
    /// DCS sees it, the model does not.
    pub only_dcs: usize,
    /// The model sees it, DCS does not.
    pub only_model: usize,
    /// Disagreements where the line clears or misses the terrain by more
    /// than 10 m in the model (not explained by the 100 m height grid).
    pub clear: usize,
}

/// Compares the line of sight models with DCS's.
pub fn compare(terrain: &Terrain, check: &Check) -> Result<Vec<Agreement>> {
    let models = [
        ("flat", None),
        ("curved", Some(1.0)),
        ("radar", Some(4.0 / 3.0)),
    ];
    let mut out = Vec::new();
    for (model, curvature) in models {
        let mut a = Agreement {
            model,
            curvature,
            checks: 0,
            agree: 0,
            only_dcs: 0,
            only_model: 0,
            clear: 0,
        };
        for o in &check.observers {
            for (x, z, ground, seen) in &o.points {
                for (h, dcs) in check.targets.iter().zip(seen) {
                    let target = (*x, *z, ground + h);
                    let ours = line_visible(terrain, (o.x, o.z, o.eye), target, 25.0, curvature)?;
                    a.checks += 1;
                    if ours == *dcs {
                        a.agree += 1;
                        continue;
                    }
                    if *dcs {
                        a.only_dcs += 1;
                    } else {
                        a.only_model += 1;
                    }
                    // Margin: how far the target could move without changing the result.
                    let moved = (*x, *z, ground + h + if ours { -10.0 } else { 10.0 });
                    if line_visible(terrain, (o.x, o.z, o.eye), moved, 25.0, curvature)? == ours {
                        a.clear += 1;
                    }
                }
            }
        }
        out.push(a);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Grid, GridSpec};

    /// Flat ground at 0 with a 100 m wall running north-south 1 km east of
    /// the centre.
    fn terrain() -> Terrain {
        let n = 201;
        let spec = GridSpec {
            x0: -10_000.0,
            z0: -10_000.0,
            step: 100.0,
            nx: n,
            nz: n,
        };
        let mut heights = vec![0.0f32; n * n];
        for i in 0..n {
            heights[i * n + 110] = 100.0; // z = 1000
        }
        let g = Grid {
            spec,
            heights,
            surface: vec![1; n * n],
        };
        Terrain::new("Test", vec![g], vec![])
    }

    fn params() -> Params {
        Params {
            x: 0.0,
            z: 0.0,
            eye: 2.0,
            target: 0.0,
            radius: 5000.0,
            step: 100.0,
            curvature: None,
            square: false,
        }
    }

    #[test]
    fn a_wall_hides_what_is_behind_it() {
        let t = terrain();
        let v = viewshed(&t, &params(), &Cover::default()).unwrap();
        assert_eq!(v.n, 101);
        let at = |x: f64, z: f64| {
            let r = ((v.x0 - x) / v.step).round() as usize;
            let c = ((z - v.z0) / v.step).round() as usize;
            v.visible[r * v.n + c]
        };
        assert_eq!(at(0.0, -3000.0), VISIBLE, "open ground to the west");
        assert_eq!(at(0.0, 1000.0), VISIBLE, "the wall itself");
        assert_eq!(at(0.0, 3000.0), HIDDEN, "behind the wall");
        assert_eq!(at(4000.0, 4000.0), OUTSIDE, "beyond the radius");
        // A target 400 m up behind the wall shows over it.
        let high = viewshed(
            &t,
            &Params {
                target: 400.0,
                ..params()
            },
            &Cover::default(),
        )
        .unwrap();
        let c = ((3000.0 - high.z0) / high.step).round() as usize;
        assert_eq!(high.visible[(high.n / 2) * high.n + c], VISIBLE);
        assert!(!line_visible(&t, (0.0, 0.0, 2.0), (0.0, 3000.0, 0.0), 50.0, None).unwrap());
        assert!(line_visible(&t, (0.0, 0.0, 2.0), (0.0, 3000.0, 400.0), 50.0, None).unwrap());
    }

    /// Flat ground at 0, cells of 10 m.
    fn plain(cover: &Cover, eye: f64) -> impl Fn(f64, f64) -> u8 + use<> {
        let spec = GridSpec {
            x0: -2000.0,
            z0: -2000.0,
            step: 100.0,
            nx: 41,
            nz: 41,
        };
        let g = Grid {
            spec,
            heights: vec![0.0; 41 * 41],
            surface: vec![1; 41 * 41],
        };
        let p = Params {
            eye,
            target: 2.0,
            radius: 1000.0,
            step: 10.0,
            ..params()
        };
        let v = viewshed(&Terrain::new("Test", vec![g], vec![]), &p, cover).unwrap();
        move |x: f64, z: f64| {
            let r = ((v.x0 - x) / v.step).round() as usize;
            let c = ((z - v.z0) / v.step).round() as usize;
            v.visible[r * v.n + c]
        }
    }

    #[test]
    fn a_building_hides_only_what_is_behind_it() {
        // 40 m long along its x axis, which points east: 200 m north, so
        // 40 m wide as seen from the observer. 10 m high.
        let house = Solid {
            x: 200.0,
            z: 0.0,
            heading: std::f64::consts::FRAC_PI_2,
            footprint: [-20.0, -5.0, 20.0, 5.0],
            top: 10.0,
        };
        let boxes = [house];
        let cover = Cover {
            boxes: &boxes,
            forest: None,
        };
        let at = plain(&cover, 2.0);
        assert_eq!(at(180.0, 0.0), VISIBLE, "before it");
        assert_eq!(at(230.0, 0.0), HIDDEN, "right behind it");
        assert_eq!(at(800.0, 60.0), HIDDEN, "in its shadow");
        assert_eq!(at(800.0, 100.0), VISIBLE, "beside its shadow");
        assert_eq!(at(230.0, 40.0), VISIBLE, "beside it");
        assert_eq!(at(-800.0, 0.0), VISIBLE, "the other way");
        // From 50 m up one looks over it: the shadow (to targets 2 m high)
        // ends 200 / (50 - 10) * (50 - 2) = about 246 m away.
        let at = plain(&cover, 50.0);
        assert_eq!(at(220.0, 0.0), HIDDEN);
        assert_eq!(at(270.0, 0.0), VISIBLE);
        // Standing on it, it is not in the way.
        let boxes = [Solid { x: 0.0, ..house }];
        let at = plain(
            &Cover {
                boxes: &boxes,
                forest: None,
            },
            12.0,
        );
        assert_eq!(at(0.0, 500.0), VISIBLE);
        assert_eq!(at(500.0, 0.0), VISIBLE);
        // To the south, where the angles wrap around.
        let boxes = [Solid { x: -200.0, ..house }];
        let at = plain(
            &Cover {
                boxes: &boxes,
                forest: None,
            },
            2.0,
        );
        for z in [-60.0, 0.0, 60.0] {
            assert_eq!(at(-800.0, z), HIDDEN, "{z}");
        }
        assert_eq!(at(-800.0, 100.0), VISIBLE);
        assert_eq!(at(-800.0, -100.0), VISIBLE);
    }

    #[test]
    fn finer_grids_show_the_shadow_of_a_small_house() {
        let g = Grid {
            spec: GridSpec {
                x0: -20_000.0,
                z0: -20_000.0,
                step: 100.0,
                nx: 401,
                nz: 401,
            },
            heights: vec![0.0; 401 * 401],
            surface: vec![1; 401 * 401],
        };
        // 10 m wide, 100 m north; its shadow is 20 m wide at 200 m.
        let boxes = [Solid {
            x: 100.0,
            z: 0.0,
            heading: 0.0,
            footprint: [-5.0, -5.0, 5.0, 5.0],
            top: 8.0,
        }];
        let cover = Cover {
            boxes: &boxes,
            forest: None,
        };
        let p = Params {
            target: 2.0,
            radius: 15_000.0,
            step: 50.0,
            ..params()
        };
        let levels = nested(&Terrain::new("Test", vec![g], vec![]), &p, &cover, 1201).unwrap();
        let steps: Vec<f64> = levels.iter().map(|v| v.step).collect();
        assert_eq!(steps, [50.0, 10.0, 2.0]);
        for (a, b) in levels.iter().zip(&levels[1..]) {
            assert!(b.n <= 1201);
            assert!(!b.visible.contains(&OUTSIDE), "all of the square");
            // The edges meet.
            let edge = |v: &Viewshed| v.x0 + v.step / 2.0;
            let cells = (edge(a) - edge(b)) / a.step;
            assert!((cells - cells.round()).abs() < 1e-9, "{cells}");
        }
        let v = &levels[2];
        let at = |x: f64, z: f64| {
            let r = ((v.x0 - x) / v.step).round() as usize;
            let c = ((z - v.z0) / v.step).round() as usize;
            v.visible[r * v.n + c]
        };
        assert_eq!(at(200.0, 0.0), HIDDEN);
        assert_eq!(at(200.0, 8.0), HIDDEN);
        assert_eq!(at(200.0, 14.0), VISIBLE);
        assert_eq!(at(200.0, -14.0), VISIBLE);
        assert_eq!(at(80.0, 0.0), VISIBLE);
    }

    #[test]
    fn a_forest_hides_what_is_deep_in_it_and_behind() {
        let forest = |x: f64, _: f64| (300.0..500.0).contains(&x);
        let cover = Cover {
            boxes: &[],
            forest: Some(&forest),
        };
        let at = plain(&cover, 2.0);
        assert_eq!(at(290.0, 0.0), VISIBLE);
        assert_eq!(at(320.0, 0.0), VISIBLE, "its edge");
        assert_eq!(at(400.0, 0.0), HIDDEN, "inside");
        assert_eq!(at(700.0, 0.0), HIDDEN, "behind");
        assert_eq!(at(-700.0, 0.0), VISIBLE);
    }

    #[test]
    fn curvature_hides_distant_ground() {
        // Flat sea-level plain, 40 km: from 2 m the horizon is about 5 km.
        let n = 801;
        let g = Grid {
            spec: GridSpec {
                x0: -40_000.0,
                z0: -40_000.0,
                step: 100.0,
                nx: n,
                nz: n,
            },
            heights: vec![0.0; n * n],
            surface: vec![1; n * n],
        };
        let t = Terrain::new("Test", vec![g], vec![]);
        let p = Params {
            radius: 20_000.0,
            curvature: Some(1.0),
            ..params()
        };
        let v = viewshed(&t, &p, &Cover::default()).unwrap();
        let row = v.n / 2;
        let col = |z: f64| ((z - v.z0) / v.step).round() as usize;
        assert_eq!(v.visible[row * v.n + col(-4000.0)], VISIBLE);
        assert_eq!(v.visible[row * v.n + col(-15000.0)], HIDDEN);
        let flat = viewshed(
            &t,
            &Params {
                curvature: None,
                ..p
            },
            &Cover::default(),
        )
        .unwrap();
        assert_eq!(flat.visible[row * flat.n + col(-15000.0)], VISIBLE);
    }
}

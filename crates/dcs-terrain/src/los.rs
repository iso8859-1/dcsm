//! Line of sight over the terrain: which ground around an observer can be
//! seen (a viewshed), on a square grid centred on the observer.
//!
//! Heights come from the cached grids (bare ground: trees and buildings do
//! not block the view). The grid is swept along rays from the observer to
//! every cell on its border; along a ray, a point is visible when the angle
//! up to it is at least the steepest angle to the terrain before it. A cell
//! counts as visible if any ray through it sees it.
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

/// Computes a viewshed. Fails only when terrain grids cannot be read.
pub fn viewshed(terrain: &Terrain, p: &Params) -> Result<Viewshed> {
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
    let visible = sweep(&heights, n, p, eye);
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

/// The radial sweep over a height grid centred on the observer.
fn sweep(heights: &[f32], n: usize, p: &Params, eye: f64) -> Vec<u8> {
    let half = (n / 2) as i64;
    let mut visible = vec![OUTSIDE; n * n];
    let centre = half as usize * n + half as usize;
    visible[centre] = VISIBLE;
    let radius2 = (p.radius / p.step).powi(2);
    let mut ray = |er: i64, ec: i64| {
        let len = er.abs().max(ec.abs());
        let mut steepest = f64::NEG_INFINITY;
        for t in 1..=len {
            let fr = er as f64 * t as f64 / len as f64;
            let fc = ec as f64 * t as f64 / len as f64;
            let (r, c) = (half + fr.round() as i64, half + fc.round() as i64);
            let (dr, dc) = ((r - half) as f64, (c - half) as f64);
            let cells2 = dr * dr + dc * dc;
            if cells2 > radius2 {
                break;
            }
            let i = r as usize * n + c as usize;
            let h = heights[i] as f64;
            if h.is_nan() {
                continue;
            }
            let d = cells2.sqrt() * p.step;
            let ground = h - drop(d, p.curvature);
            let slope = (ground - eye) / d;
            let target = (ground + p.target - eye) / d;
            if target >= steepest {
                visible[i] = VISIBLE;
            } else if visible[i] == OUTSIDE {
                visible[i] = HIDDEN;
            }
            steepest = steepest.max(slope);
        }
    };
    for k in -half..=half {
        ray(-half, k);
        ray(half, k);
        ray(k, -half);
        ray(k, half);
    }
    visible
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
        }
    }

    #[test]
    fn a_wall_hides_what_is_behind_it() {
        let t = terrain();
        let v = viewshed(&t, &params()).unwrap();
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
        )
        .unwrap();
        let c = ((3000.0 - high.z0) / high.step).round() as usize;
        assert_eq!(high.visible[(high.n / 2) * high.n + c], VISIBLE);
        assert!(!line_visible(&t, (0.0, 0.0, 2.0), (0.0, 3000.0, 0.0), 50.0, None).unwrap());
        assert!(line_visible(&t, (0.0, 0.0, 2.0), (0.0, 3000.0, 400.0), 50.0, None).unwrap());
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
        let v = viewshed(&t, &p).unwrap();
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
        )
        .unwrap();
        assert_eq!(flat.visible[row * flat.n + col(-15000.0)], VISIBLE);
    }
}

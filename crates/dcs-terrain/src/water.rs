//! Water at 10 m where the grids are too coarse: shores and rivers. The map
//! features export (`lua/export.lua`) samples 100 m cells at 10 m where water
//! meets land, following rivers from cell to cell; a cell is 10 x 10 bits.
//!
//! Cell `(ci, cj)` spans x `ci * 100 .. (ci + 1) * 100` (likewise z); its
//! sample `(a, b)` is at x `ci * 100 + (a + 0.5) * 10`, z `cj * 100 + (b + 0.5) * 10`,
//! bit `a * 10 + b`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

use crate::{GridSpec, Result, invalid};

/// Cell size and samples per cell side.
pub const CELL: f64 = 100.0;
pub const N: i64 = 10;
const STEP: f64 = CELL / N as f64;

/// Sampled cells: `(ci, cj)` to their water bits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FineWater {
    pub cells: HashMap<(i32, i32), u128>,
}

impl FineWater {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Whether sample `(gx, gz)` (global 10 m indices) is water, if sampled.
    fn sample(&self, gx: i64, gz: i64) -> Option<bool> {
        let cell = (gx.div_euclid(N) as i32, gz.div_euclid(N) as i32);
        let bits = self.cells.get(&cell)?;
        let bit = gx.rem_euclid(N) * N + gz.rem_euclid(N);
        Some(bits >> bit & 1 == 1)
    }

    /// Whether `(x, z)` lies in a sampled cell.
    pub fn covers(&self, x: f64, z: f64) -> bool {
        let cell = ((x / CELL).floor() as i32, (z / CELL).floor() as i32);
        self.cells.contains_key(&cell)
    }

    /// How much of `(x, z)` is water, 0 to 1, interpolated bilinearly between
    /// the 10 m samples around it; `coarse` gives the value where a sample is
    /// missing. `None` where none of the four samples are sampled.
    pub fn water(&self, x: f64, z: f64, coarse: impl Fn(f64, f64) -> f64) -> Option<f64> {
        if self.cells.is_empty() {
            return None;
        }
        let (fx, fz) = (x / STEP - 0.5, z / STEP - 0.5);
        let (i, j) = (fx.floor() as i64, fz.floor() as i64);
        let (ti, tj) = (fx - i as f64, fz - j as f64);
        let s = [
            self.sample(i, j),
            self.sample(i, j + 1),
            self.sample(i + 1, j),
            self.sample(i + 1, j + 1),
        ];
        if s.iter().all(Option::is_none) {
            return None;
        }
        let v = |k: usize, gi: i64, gj: i64| match s[k] {
            Some(w) => f64::from(u8::from(w)),
            None => coarse((gi as f64 + 0.5) * STEP, (gj as f64 + 0.5) * STEP),
        };
        Some(
            (v(0, i, j) * (1.0 - tj) + v(1, i, j + 1) * tj) * (1.0 - ti)
                + (v(2, i + 1, j) * (1.0 - tj) + v(3, i + 1, j + 1) * tj) * ti,
        )
    }

    /// Whether any sample in the area `x0..x1`, `z0..z1` is water (at least
    /// the nearest sample counts); `None` if the area touches no sampled
    /// cell, or is over 500 m (too coarse for rivers to show).
    pub fn any_water(&self, x0: f64, z0: f64, x1: f64, z1: f64) -> Option<bool> {
        if self.cells.is_empty() || x1 - x0 > 5.0 * CELL || z1 - z0 > 5.0 * CELL {
            return None;
        }
        // Samples whose centre lies in the area.
        let first = |v0: f64| (v0 / STEP - 0.5).ceil() as i64;
        let last = |v0: f64, v1: f64| ((v1 / STEP - 0.5).floor() as i64).max(first(v0));
        let (gx0, gx1, gz0, gz1) = (first(x0), last(x0, x1), first(z0), last(z0, z1));
        let mut seen = false;
        for ci in gx0.div_euclid(N)..=gx1.div_euclid(N) {
            for cj in gz0.div_euclid(N)..=gz1.div_euclid(N) {
                let Some(&bits) = self.cells.get(&(ci as i32, cj as i32)) else {
                    continue;
                };
                seen = true;
                if bits == 0 {
                    continue;
                }
                // The area's samples in this cell, as a mask.
                let (a0, a1) = ((gx0 - ci * N).max(0), (gx1 - ci * N).min(N - 1));
                let (b0, b1) = ((gz0 - cj * N).max(0), (gz1 - cj * N).min(N - 1));
                let row = ((1u128 << (b1 - b0 + 1)) - 1) << b0;
                let mask = (a0..=a1).fold(0u128, |m, a| m | row << (a * N));
                if bits & mask != 0 {
                    return Some(true);
                }
            }
        }
        seen.then_some(false)
    }

    /// Water at the nearest sample, if `(x, z)` is in a sampled cell.
    pub fn is_water(&self, x: f64, z: f64) -> Option<bool> {
        self.sample((x / STEP).floor() as i64, (z / STEP).floor() as i64)
    }
}

/// A cell's bits as in the export: ten rows `a` of three hex digits (bit `b`
/// of a row is sample `b`), or `0` for no water.
pub fn parse_bits(s: &str) -> Option<u128> {
    if s == "0" {
        return Some(0);
    }
    if s.len() != 3 * N as usize {
        return None;
    }
    let mut bits = 0u128;
    for a in 0..N as usize {
        let row = u128::from_str_radix(s.get(a * 3..a * 3 + 3)?, 16).ok()?;
        if row >> N != 0 {
            return None;
        }
        bits |= row << (a * N as usize);
    }
    Some(bits)
}

/// Cache file of a tile, in `<theatre>/water/`.
fn file_name(area: &GridSpec) -> String {
    format!("x{}_z{}.bin.z", area.x0, area.z0)
}

/// Stores a tile's cells (replacing an earlier export of the same tile).
pub fn store(dir: &Path, area: &GridSpec, cells: &[(i32, i32, u128)]) -> Result<()> {
    let dir = dir.join("water");
    std::fs::create_dir_all(&dir)?;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    for (ci, cj, bits) in cells {
        z.write_all(&ci.to_le_bytes())?;
        z.write_all(&cj.to_le_bytes())?;
        z.write_all(&bits.to_le_bytes())?;
    }
    crate::write_file(&dir.join(file_name(area)), &z.finish()?)?;
    Ok(())
}

/// All stored cells of a map (empty without any).
pub fn load(dir: &Path) -> Result<FineWater> {
    let dir = dir.join("water");
    let mut out = FineWater::default();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".bin.z"))
        .collect();
    paths.sort();
    for p in paths {
        let mut data = Vec::new();
        flate2::read::ZlibDecoder::new(std::fs::File::open(&p)?).read_to_end(&mut data)?;
        if data.len() % 24 != 0 {
            return Err(invalid(format!("{}: bad length", p.display())));
        }
        for r in data.chunks_exact(24) {
            let ci = i32::from_le_bytes(r[0..4].try_into().unwrap());
            let cj = i32::from_le_bytes(r[4..8].try_into().unwrap());
            let bits = u128::from_le_bytes(r[8..24].try_into().unwrap());
            out.cells.insert((ci, cj), bits);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_by_row() {
        // Row 0: samples 0 and 9; row 9: sample 1.
        let s = format!("201{}002", "000".repeat(8));
        let bits = parse_bits(&s).unwrap();
        assert_eq!(bits, 1 | 1 << 9 | 1 << 91);
        assert_eq!(parse_bits("0"), Some(0));
        assert_eq!(parse_bits("400"), None);
        assert_eq!(parse_bits(&format!("400{}", "000".repeat(9))), None);
    }

    #[test]
    fn samples_and_blending() {
        let mut w = FineWater::default();
        // Cell (-1, 2): x -100..0, z 200..300; a river along a = 3 (x -65).
        let row = 0x3FFu128 << 30;
        w.cells.insert((-1, 2), row);
        assert_eq!(w.is_water(-65.0, 250.0), Some(true));
        assert_eq!(w.is_water(-55.0, 250.0), Some(false));
        assert_eq!(w.is_water(-65.0, 350.0), None);
        // On the sample, between it and the next row, outside: coarse.
        assert_eq!(w.water(-65.0, 250.0, |_, _| 0.0), Some(1.0));
        assert_eq!(w.water(-60.0, 250.0, |_, _| 0.0), Some(0.5));
        assert_eq!(w.water(-65.0, 500.0, |_, _| 0.0), None);
        // At the cell's edge, the missing neighbour samples are coarse.
        assert_eq!(w.water(-65.0, 300.0, |_, _| 1.0), Some(1.0));
        assert!(w.covers(-1.0, 299.0) && !w.covers(0.0, 299.0));
        // A pixel over the river, one beside it, one outside, a large one.
        assert_eq!(w.any_water(-70.0, 240.0, -60.0, 260.0), Some(true));
        assert_eq!(w.any_water(-40.0, 240.0, -20.0, 260.0), Some(false));
        assert_eq!(w.any_water(-70.0, 400.0, -60.0, 420.0), None);
        assert_eq!(w.any_water(-300.0, 0.0, 0.0, 400.0), Some(true));
        assert_eq!(w.any_water(-1000.0, 0.0, 0.0, 1000.0), None);
    }

    #[test]
    fn stores_and_loads() {
        let dir = std::env::temp_dir().join(format!("dcsm-water-{}", std::process::id()));
        let area = GridSpec {
            x0: -50_000.0,
            z0: 450_000.0,
            step: 1000.0,
            nx: 50,
            nz: 50,
        };
        store(&dir, &area, &[(-500, 4500, 7), (-499, 4500, 1 << 99)]).unwrap();
        let w = load(&dir).unwrap();
        assert_eq!(w.cells.len(), 2);
        assert_eq!(w.cells[&(-499, 4500)], 1 << 99);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

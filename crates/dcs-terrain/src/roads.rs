//! Road and railway surfaces at 10 m, from the ground mesh ([`crate::mesh`]):
//! every square of 10 x 10 m a road or track touches. They complete the lines
//! of the map features export, which misses small roads on large maps.
//!
//! Stored in 50 km files, loaded when first drawn: a large map has millions
//! of cells. Cells are as in [`crate::water`]: 100 m, 10 x 10 bits.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::{Result, invalid};

/// Size of a square in metres.
pub const STEP: f64 = 10.0;
/// Squares per cell side, cells per file side.
const N: i64 = 10;
const FILE_CELLS: i32 = 500;
const FOLDER: &str = "roads";
/// Files kept loaded.
const LOADED: usize = 32;

/// Road and railway bits per cell.
type Cells = HashMap<(i32, i32), [u128; 2]>;

#[derive(Clone, Debug, Default)]
pub struct Surfaces {
    cells: Cells,
}

fn split(i: i64, j: i64) -> ((i32, i32), i64) {
    (
        (i.div_euclid(N) as i32, j.div_euclid(N) as i32),
        i.rem_euclid(N) * N + j.rem_euclid(N),
    )
}

impl Surfaces {
    /// Marks square `(i, j)` (global 10 m indices).
    pub(crate) fn set(&mut self, i: i64, j: i64, road: bool, rail: bool) {
        let (cell, bit) = split(i, j);
        let c = self.cells.entry(cell).or_default();
        c[0] |= u128::from(road) << bit;
        c[1] |= u128::from(rail) << bit;
    }

    pub(crate) fn merge(&mut self, other: Surfaces) {
        for (k, b) in other.cells {
            let c = self.cells.entry(k).or_default();
            c[0] |= b[0];
            c[1] |= b[1];
        }
    }

    /// Whether the square at `(x, z)` has a road, a railway.
    pub fn at(&self, x: f64, z: f64) -> (bool, bool) {
        let (cell, bit) = split((x / STEP).floor() as i64, (z / STEP).floor() as i64);
        let c = self.cells.get(&cell).copied().unwrap_or_default();
        (c[0] >> bit & 1 == 1, c[1] >> bit & 1 == 1)
    }

    /// Squares with a road, with a railway.
    pub fn count(&self) -> (u64, u64) {
        self.cells.values().fold((0, 0), |(a, b), c| {
            (
                a + u64::from(c[0].count_ones()),
                b + u64::from(c[1].count_ones()),
            )
        })
    }
}

fn file_name((i, j): (i32, i32)) -> String {
    format!("{i}_{j}.bin.z")
}

/// Stores a map's surfaces (replacing earlier ones).
pub fn store(dir: &Path, surfaces: &Surfaces) -> Result<()> {
    let dir = dir.join(FOLDER);
    std::fs::create_dir_all(&dir)?;
    let mut files: HashMap<(i32, i32), Vec<(i32, i32)>> = HashMap::new();
    for &(i, j) in surfaces.cells.keys() {
        files
            .entry((i.div_euclid(FILE_CELLS), j.div_euclid(FILE_CELLS)))
            .or_default()
            .push((i, j));
    }
    for (&key, cells) in &mut files {
        cells.sort_unstable();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        for c in cells {
            z.write_all(&c.0.to_le_bytes())?;
            z.write_all(&c.1.to_le_bytes())?;
            for bits in surfaces.cells[c] {
                z.write_all(&bits.to_le_bytes())?;
            }
        }
        crate::write_file(&dir.join(file_name(key)), &z.finish()?)?;
    }
    // Files of an earlier version of the map that has no roads there now.
    for e in std::fs::read_dir(&dir)? {
        let path = e?.path();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let stale = name
            .is_some_and(|n| n.ends_with(".bin.z") && !files.keys().any(|k| file_name(*k) == n));
        if stale {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn load(path: &Path) -> Result<Cells> {
    let mut data = Vec::new();
    match std::fs::File::open(path) {
        Ok(f) => flate2::read::ZlibDecoder::new(f).read_to_end(&mut data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Cells::new()),
        Err(e) => return Err(e.into()),
    };
    if data.len() % 40 != 0 {
        return Err(invalid(format!("{}: damaged", path.display())));
    }
    let i32_ = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap());
    let u128_ = |b: &[u8]| u128::from_le_bytes(b.try_into().unwrap());
    Ok(data
        .chunks_exact(40)
        .map(|r| {
            (
                (i32_(&r[0..4]), i32_(&r[4..8])),
                [u128_(&r[8..24]), u128_(&r[24..40])],
            )
        })
        .collect())
}

/// The stored surfaces of a map, loaded file by file as needed.
pub struct RoadMap {
    dir: PathBuf,
    /// Most recently used last.
    loaded: Mutex<Vec<LoadedFile>>,
}

/// A file's position and cells.
type LoadedFile = ((i32, i32), Arc<Cells>);

impl RoadMap {
    /// A map's surfaces, if stored.
    pub(crate) fn open(dir: &Path) -> Option<RoadMap> {
        let dir = dir.join(FOLDER);
        dir.is_dir().then(|| RoadMap {
            dir,
            loaded: Mutex::default(),
        })
    }

    fn file(&self, key: (i32, i32)) -> Result<Arc<Cells>> {
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = loaded.iter().position(|(k, _)| *k == key) {
            let e = loaded.remove(p);
            let cells = e.1.clone();
            loaded.push(e);
            return Ok(cells);
        }
        let cells = Arc::new(load(&self.dir.join(file_name(key)))?);
        if loaded.len() >= LOADED {
            loaded.remove(0);
        }
        loaded.push((key, cells.clone()));
        Ok(cells)
    }

    /// The surfaces in an area (all cells that touch it).
    pub fn area(&self, x0: f64, z0: f64, x1: f64, z1: f64) -> Result<Surfaces> {
        let cell = |v: f64| (v / (STEP * N as f64)).floor() as i32;
        let (i0, i1, j0, j1) = (cell(x0), cell(x1), cell(z0), cell(z1));
        let mut out = Surfaces::default();
        for fi in i0.div_euclid(FILE_CELLS)..=i1.div_euclid(FILE_CELLS) {
            for fj in j0.div_euclid(FILE_CELLS)..=j1.div_euclid(FILE_CELLS) {
                let cells = self.file((fi, fj))?;
                if cells.is_empty() {
                    continue;
                }
                for i in i0.max(fi * FILE_CELLS)..=i1.min((fi + 1) * FILE_CELLS - 1) {
                    for j in j0.max(fj * FILE_CELLS)..=j1.min((fj + 1) * FILE_CELLS - 1) {
                        if let Some(b) = cells.get(&(i, j)) {
                            out.cells.insert((i, j), *b);
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_loads_areas() {
        let dir = std::env::temp_dir().join(format!("dcsm-roads-{}", std::process::id()));
        assert!(RoadMap::open(&dir).is_none());
        let mut s = Surfaces::default();
        s.set(-1, 5, true, false); // x -10..0, z 50..60
        s.set(5000, 5, false, true); // x 50000, the next file
        store(&dir, &s).unwrap();
        let m = RoadMap::open(&dir).unwrap();
        let a = m.area(-100.0, 0.0, 50_100.0, 100.0).unwrap();
        assert_eq!(a.at(-5.0, 55.0), (true, false));
        assert_eq!(a.at(-15.0, 55.0), (false, false));
        assert_eq!(a.at(50_005.0, 55.0), (false, true));
        assert_eq!(a.count(), (1, 1));
        assert_eq!(m.area(1000.0, 0.0, 2000.0, 9.0).unwrap().count(), (0, 0));
        // A later version of the map without the railway.
        let mut s = Surfaces::default();
        s.set(-1, 5, true, false);
        store(&dir, &s).unwrap();
        assert_eq!(std::fs::read_dir(dir.join(FOLDER)).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

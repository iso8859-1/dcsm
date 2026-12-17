//! Queries over the cached terrain of one map.
//!
//! Grids are loaded when first needed and kept in a small cache: a map at
//! 100 m is about 1 GB in memory, far more than one view needs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dcs_lua::Value;

use crate::cache::{Cache, load_grid};
use crate::{Grid, GridSpec, Result, Surface};

/// How many file-backed grids stay loaded by default (100 m tiles: 80 MB each).
pub const DEFAULT_LOADED_GRIDS: usize = 4;

/// The cached terrain data of one map.
pub struct Terrain {
    pub theatre: String,
    /// Finest grid first.
    entries: Vec<Entry>,
    pub airbases: Vec<Value>,
    /// Loaded file-backed grids, most recently used last.
    loaded: Mutex<Vec<(usize, Arc<Grid>)>>,
    capacity: usize,
    /// Water at 10 m along shores and rivers, where exported.
    pub water: crate::water::FineWater,
}

struct Entry {
    spec: GridSpec,
    source: Source,
}

enum Source {
    Memory(Arc<Grid>),
    File(PathBuf),
}

impl Terrain {
    /// The terrain cached for `theatre` under `cache_root`. Reads only the
    /// grid headers; grids load on first use.
    pub fn load(cache_root: &Path, theatre: &str) -> Result<Terrain> {
        let cache = Cache::new(cache_root);
        let entries = cache
            .grid_files(theatre)?
            .into_iter()
            .map(|(spec, path)| Entry {
                spec,
                source: Source::File(path),
            })
            .collect();
        let mut terrain = Terrain::from_entries(theatre, entries, cache.airbases(theatre)?);
        terrain.water = cache.water(theatre)?;
        Ok(terrain)
    }

    /// Terrain from grids in memory.
    pub fn new(theatre: &str, grids: Vec<Grid>, airbases: Vec<Value>) -> Terrain {
        let entries = grids
            .into_iter()
            .map(|g| Entry {
                spec: g.spec,
                source: Source::Memory(Arc::new(g)),
            })
            .collect();
        Terrain::from_entries(theatre, entries, airbases)
    }

    fn from_entries(theatre: &str, mut entries: Vec<Entry>, airbases: Vec<Value>) -> Terrain {
        entries.sort_by(|a, b| a.spec.step.total_cmp(&b.spec.step));
        Terrain {
            theatre: theatre.to_owned(),
            entries,
            airbases,
            loaded: Mutex::new(Vec::new()),
            capacity: DEFAULT_LOADED_GRIDS,
            water: Default::default(),
        }
    }

    /// How many file-backed grids stay loaded (at least 1).
    pub fn set_capacity(&mut self, grids: usize) {
        self.capacity = grids.max(1);
    }

    /// The grids, finest first.
    pub fn specs(&self) -> Vec<GridSpec> {
        self.entries.iter().map(|e| e.spec).collect()
    }

    /// Grid `index` (in the order of [`Terrain::specs`]), loading it if needed.
    pub fn grid(&self, index: usize) -> Result<Arc<Grid>> {
        let path = match &self.entries[index].source {
            Source::Memory(g) => return Ok(g.clone()),
            Source::File(p) => p,
        };
        let lock = || self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        let cached = |loaded: &mut Vec<(usize, Arc<Grid>)>| {
            let pos = loaded.iter().position(|(i, _)| *i == index)?;
            let entry = loaded.remove(pos);
            let grid = entry.1.clone();
            loaded.push(entry);
            Some(grid)
        };
        if let Some(grid) = cached(&mut lock()) {
            return Ok(grid);
        }
        // Load without holding the lock, so queries on loaded grids go on.
        // Two threads may load the same grid at once; the first one stays.
        let grid = Arc::new(load_grid(path)?);
        let mut loaded = lock();
        if let Some(grid) = cached(&mut loaded) {
            return Ok(grid);
        }
        if loaded.len() >= self.capacity {
            loaded.remove(0);
        }
        loaded.push((index, grid.clone()));
        Ok(grid)
    }

    /// Index of the grid covering the largest area (the overview), if any.
    pub fn overview_index(&self) -> Option<usize> {
        (0..self.entries.len()).max_by(|&a, &b| {
            self.entries[a]
                .spec
                .area()
                .total_cmp(&self.entries[b].spec.area())
        })
    }

    /// The grid covering the largest area (the overview), if any.
    pub fn overview(&self) -> Result<Option<Arc<Grid>>> {
        self.overview_index().map(|i| self.grid(i)).transpose()
    }

    /// Index of the finest grid covering `(x, z)` whose step is at least
    /// `min_step` (0 for the finest there is); else the coarsest grid there,
    /// if its step is at least a quarter of `min_step`. Much finer grids are
    /// left out: for a coarse image, loading an 80 MB tile for a few pixels
    /// costs far more than it shows.
    pub fn index_at(&self, x: f64, z: f64, min_step: f64) -> Option<usize> {
        let covering = || (0..self.entries.len()).filter(|&i| self.entries[i].spec.contains(x, z));
        covering()
            .find(|&i| self.entries[i].spec.step >= min_step)
            .or_else(|| covering().last())
            .filter(|&i| self.entries[i].spec.step >= min_step / 4.0)
    }

    /// The finest grid covering `(x, z)`.
    pub fn grid_at(&self, x: f64, z: f64) -> Result<Option<Arc<Grid>>> {
        self.index_at(x, z, 0.0).map(|i| self.grid(i)).transpose()
    }

    /// Ground height in metres at `(x, z)`, from the finest grid there.
    pub fn height(&self, x: f64, z: f64) -> Result<Option<f64>> {
        Ok(self.grid_at(x, z)?.and_then(|g| g.height(x, z)))
    }

    /// Surface type at `(x, z)`, from the finest grid there.
    /// Where water was sampled at 10 m, that decides between land and water.
    pub fn surface(&self, x: f64, z: f64) -> Result<Option<Surface>> {
        let surface = self.grid_at(x, z)?.and_then(|g| g.surface(x, z));
        Ok(match (surface, self.water.is_water(x, z)) {
            (Some(s), Some(true)) if s.is_ground() => Some(Surface::Water),
            (Some(s), Some(false)) if !s.is_ground() => Some(Surface::Land),
            (s, _) => s,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GridSpec;

    fn flat(x0: f64, z0: f64, step: f64, n: usize, h: f32) -> Grid {
        Grid {
            spec: GridSpec {
                x0,
                z0,
                step,
                nx: n,
                nz: n,
            },
            heights: vec![h; n * n],
            surface: vec![1; n * n],
        }
    }

    #[test]
    fn finest_grid_wins() {
        let coarse = flat(0.0, 0.0, 1000.0, 11, 100.0);
        let fine = flat(2000.0, 2000.0, 100.0, 11, 105.0);
        let t = Terrain::new("Test", vec![coarse, fine], vec![]);
        assert_eq!(t.height(2500.0, 2500.0).unwrap(), Some(105.0));
        assert_eq!(t.height(5000.0, 5000.0).unwrap(), Some(100.0));
        assert_eq!(t.height(-1.0, 0.0).unwrap(), None);
        assert_eq!(t.overview().unwrap().unwrap().spec.step, 1000.0);
        // A minimum step picks the coarse grid even where the fine one is.
        assert_eq!(t.index_at(2500.0, 2500.0, 500.0), Some(1));
        assert_eq!(t.index_at(2500.0, 2500.0, 2000.0), Some(1));
        // Only the fine grid here (none at all for a coarse image).
        let t = Terrain::new("Test", vec![flat(0.0, 0.0, 100.0, 11, 1.0)], vec![]);
        assert_eq!(t.index_at(500.0, 500.0, 300.0), Some(0));
        assert_eq!(t.index_at(500.0, 500.0, 1000.0), None);
    }

    #[test]
    fn grids_load_on_demand() {
        let dir = std::env::temp_dir().join(format!("dcsm-terrain-lazy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let grids = dir.join("Test").join("grids");
        std::fs::create_dir_all(&grids).unwrap();
        for (i, g) in [
            flat(0.0, 0.0, 1000.0, 11, 100.0),
            flat(0.0, 0.0, 100.0, 11, 101.0),
            flat(5000.0, 5000.0, 100.0, 11, 102.0),
        ]
        .iter()
        .enumerate()
        {
            std::fs::write(
                grids.join(format!("{i}.grid")),
                crate::cache::encode_grid(g).unwrap(),
            )
            .unwrap();
        }
        let mut t = Terrain::load(&dir, "Test").unwrap();
        t.set_capacity(1);
        assert_eq!(t.specs().len(), 3);
        assert_eq!(t.height(500.0, 500.0).unwrap(), Some(101.0));
        assert_eq!(t.height(5500.0, 5500.0).unwrap(), Some(102.0));
        assert_eq!(t.height(500.0, 500.0).unwrap(), Some(101.0));
        assert_eq!(t.height(9000.0, 2000.0).unwrap(), Some(100.0));
        assert_eq!(t.loaded.lock().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

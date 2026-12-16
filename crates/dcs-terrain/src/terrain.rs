//! Queries over the cached terrain of one map.

use std::path::Path;

use dcs_lua::Value;

use crate::cache::Cache;
use crate::{Grid, Result, Surface};

/// The cached terrain data of one map.
pub struct Terrain {
    pub theatre: String,
    /// Finest grid first.
    grids: Vec<Grid>,
    pub airbases: Vec<Value>,
}

impl Terrain {
    /// Loads everything cached for `theatre` under `cache_root`.
    pub fn load(cache_root: &Path, theatre: &str) -> Result<Terrain> {
        let cache = Cache::new(cache_root);
        Ok(Terrain::new(
            theatre,
            cache.grids(theatre)?,
            cache.airbases(theatre)?,
        ))
    }

    pub fn new(theatre: &str, mut grids: Vec<Grid>, airbases: Vec<Value>) -> Terrain {
        grids.sort_by(|a, b| a.spec.step.total_cmp(&b.spec.step));
        Terrain {
            theatre: theatre.to_owned(),
            grids,
            airbases,
        }
    }

    /// Grids, finest first.
    pub fn grids(&self) -> &[Grid] {
        &self.grids
    }

    /// The grid covering the largest area (the overview), if any.
    pub fn overview(&self) -> Option<&Grid> {
        self.grids
            .iter()
            .max_by(|a, b| a.spec.area().total_cmp(&b.spec.area()))
    }

    /// The finest grid covering `(x, z)`.
    pub fn grid_at(&self, x: f64, z: f64) -> Option<&Grid> {
        self.grids.iter().find(|g| g.spec.contains(x, z))
    }

    /// Ground height in metres at `(x, z)`, from the finest grid there.
    pub fn height(&self, x: f64, z: f64) -> Option<f64> {
        self.grid_at(x, z)?.height(x, z)
    }

    /// Surface type at `(x, z)`, from the finest grid there.
    pub fn surface(&self, x: f64, z: f64) -> Option<Surface> {
        self.grid_at(x, z)?.surface(x, z)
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
        assert_eq!(t.height(2500.0, 2500.0), Some(105.0));
        assert_eq!(t.height(5000.0, 5000.0), Some(100.0));
        assert_eq!(t.height(-1.0, 0.0), None);
        assert_eq!(t.overview().unwrap().spec.step, 1000.0);
    }
}

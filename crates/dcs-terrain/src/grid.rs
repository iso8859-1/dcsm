//! Regular grids of terrain samples.

/// A regular grid: sample `(i, j)` is at `x = x0 + i * step`, `z = z0 + j * step`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSpec {
    pub x0: f64,
    pub z0: f64,
    pub step: f64,
    pub nx: usize,
    pub nz: usize,
}

impl GridSpec {
    pub fn points(&self) -> usize {
        self.nx * self.nz
    }

    /// Largest sampled `x`.
    pub fn x1(&self) -> f64 {
        self.x0 + (self.nx.max(1) - 1) as f64 * self.step
    }

    /// Largest sampled `z`.
    pub fn z1(&self) -> f64 {
        self.z0 + (self.nz.max(1) - 1) as f64 * self.step
    }

    pub fn contains(&self, x: f64, z: f64) -> bool {
        x >= self.x0 && x <= self.x1() && z >= self.z0 && z <= self.z1()
    }

    /// Area in square metres.
    pub fn area(&self) -> f64 {
        (self.x1() - self.x0) * (self.z1() - self.z0)
    }
}

/// Surface type, as `land.SurfaceType` of the DCS scripting API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Land,
    ShallowWater,
    Water,
    Road,
    Runway,
    /// A value this version does not know.
    Other(u8),
}

impl Surface {
    pub fn from_code(code: u8) -> Surface {
        match code {
            1 => Surface::Land,
            2 => Surface::ShallowWater,
            3 => Surface::Water,
            4 => Surface::Road,
            5 => Surface::Runway,
            other => Surface::Other(other),
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Surface::Land => 1,
            Surface::ShallowWater => 2,
            Surface::Water => 3,
            Surface::Road => 4,
            Surface::Runway => 5,
            Surface::Other(c) => c,
        }
    }

    /// Solid ground (land, road or runway).
    pub fn is_ground(self) -> bool {
        matches!(self, Surface::Land | Surface::Road | Surface::Runway)
    }
}

/// Sampled heights (metres) and surface codes, row by row (`i * nz + j`).
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub spec: GridSpec,
    pub heights: Vec<f32>,
    pub surface: Vec<u8>,
}

impl Grid {
    fn index(&self, i: usize, j: usize) -> usize {
        i * self.spec.nz + j
    }

    /// Height at a sample.
    pub fn sample(&self, i: usize, j: usize) -> f32 {
        self.heights[self.index(i, j)]
    }

    /// Height at `(x, z)`, interpolated bilinearly; `None` outside the grid.
    pub fn height(&self, x: f64, z: f64) -> Option<f64> {
        let s = &self.spec;
        if !s.contains(x, z) {
            return None;
        }
        let fi = (x - s.x0) / s.step;
        let fj = (z - s.z0) / s.step;
        let i = (fi.floor() as usize).min(s.nx.saturating_sub(2));
        let j = (fj.floor() as usize).min(s.nz.saturating_sub(2));
        if s.nx < 2 || s.nz < 2 {
            return Some(f64::from(self.sample(i, j)));
        }
        let (u, v) = (fi - i as f64, fj - j as f64);
        let h = |a: usize, b: usize| f64::from(self.sample(a, b));
        Some(
            h(i, j) * (1.0 - u) * (1.0 - v)
                + h(i + 1, j) * u * (1.0 - v)
                + h(i, j + 1) * (1.0 - u) * v
                + h(i + 1, j + 1) * u * v,
        )
    }

    /// The height of DCS's filler ground outside the modelled map, if this
    /// grid has any: the most common ground height, if it makes up over a
    /// quarter of all ground samples and at least 100 of them (5 m on
    /// Caucasus). Same rule as the
    /// export mission's map search.
    pub fn filler_height(&self) -> Option<f32> {
        let mut counts: std::collections::HashMap<u32, usize> = Default::default();
        let mut ground = 0;
        for (h, &s) in self.heights.iter().zip(&self.surface) {
            if Surface::from_code(s).is_ground() {
                ground += 1;
                *counts.entry(h.to_bits()).or_default() += 1;
            }
        }
        let (bits, most) = counts.into_iter().max_by_key(|&(bits, c)| (c, bits))?;
        (most >= 100 && most * 4 > ground).then(|| f32::from_bits(bits))
    }

    /// True if sample `(i, j)` is modelled ground (not water, not filler).
    pub fn is_modelled_ground(&self, i: usize, j: usize, filler: Option<f32>) -> bool {
        let k = self.index(i, j);
        Surface::from_code(self.surface[k]).is_ground() && Some(self.heights[k]) != filler
    }

    /// Surface at the nearest sample; `None` outside the grid.
    pub fn surface(&self, x: f64, z: f64) -> Option<Surface> {
        let s = &self.spec;
        if !s.contains(x, z) {
            return None;
        }
        let i = (((x - s.x0) / s.step).round() as usize).min(s.nx - 1);
        let j = (((z - s.z0) / s.step).round() as usize).min(s.nz - 1);
        Some(Surface::from_code(self.surface[self.index(i, j)]))
    }

    /// How much of `(x, z)` is water, 0 to 1: the water samples around it,
    /// interpolated bilinearly. Above 0.5 is water; this gives smooth shores
    /// instead of the blocks of the nearest sample.
    pub fn water(&self, x: f64, z: f64) -> Option<f64> {
        let s = &self.spec;
        if !s.contains(x, z) {
            return None;
        }
        let fi = ((x - s.x0) / s.step).clamp(0.0, (s.nx - 1) as f64);
        let fj = ((z - s.z0) / s.step).clamp(0.0, (s.nz - 1) as f64);
        let (i, j) = ((fi as usize).min(s.nx - 1), (fj as usize).min(s.nz - 1));
        let (i1, j1) = ((i + 1).min(s.nx - 1), (j + 1).min(s.nz - 1));
        let (ti, tj) = (fi - i as f64, fj - j as f64);
        let w = |i, j| {
            let code = self.surface[self.index(i, j)];
            if Surface::from_code(code).is_ground() {
                0.0
            } else {
                1.0
            }
        };
        Some(
            (w(i, j) * (1.0 - tj) + w(i, j1) * tj) * (1.0 - ti)
                + (w(i1, j) * (1.0 - tj) + w(i1, j1) * tj) * ti,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_blends_neighbours() {
        let mut g = grid();
        g.surface = vec![1; 9];
        g.surface[0] = 3; // water at the first sample (1000, -500)
        assert_eq!(g.water(1000.0, -500.0), Some(1.0));
        assert_eq!(g.water(1050.0, -500.0), Some(0.5));
        assert_eq!(g.water(1050.0, -450.0), Some(0.25));
        assert_eq!(g.water(1150.0, -350.0), Some(0.0));
    }

    fn grid() -> Grid {
        // 3 x 3 samples, 100 m apart; height = x/10 + z/100.
        let spec = GridSpec {
            x0: 1000.0,
            z0: -500.0,
            step: 100.0,
            nx: 3,
            nz: 3,
        };
        let mut heights = Vec::new();
        for i in 0..3 {
            for j in 0..3 {
                heights.push((i * 10 + j) as f32);
            }
        }
        Grid {
            spec,
            heights,
            surface: vec![1, 1, 3, 1, 4, 3, 1, 1, 3],
        }
    }

    #[test]
    fn bilinear_height() {
        let g = grid();
        assert_eq!(g.height(1000.0, -500.0), Some(0.0));
        assert_eq!(g.height(1200.0, -300.0), Some(22.0));
        assert_eq!(g.height(1050.0, -450.0), Some(5.5));
        assert_eq!(g.height(1150.0, -350.0), Some(16.5));
        assert_eq!(g.height(999.0, -500.0), None);
        assert_eq!(g.height(1200.1, -500.0), None);
    }

    #[test]
    fn nearest_surface() {
        let g = grid();
        assert_eq!(g.surface(1100.0, -400.0), Some(Surface::Road));
        assert_eq!(g.surface(1140.0, -300.0), Some(Surface::Water));
        assert!(Surface::Runway.is_ground());
        assert!(!Surface::ShallowWater.is_ground());
    }
}

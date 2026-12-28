//! DCS map coordinates and latitude/longitude, as DCS itself converts them:
//! the geo export mission (`lua/export.lua`, `geo` jobs) writes
//! `coord.LOtoLL` on a grid of map points and `coord.LLtoLO` on a grid of
//! latitudes and longitudes; between grid points the conversion is
//! interpolated (both are smooth; at 10 km and 0.1 degrees the error is far
//! below a metre).
//!
//! The export file:
//!
//! ```text
//! dcsm-terrain 1
//! theatre Caucasus
//! name Caucasus geo
//! kind geo
//! grid <step> <x0> <z0> <nx> <nz>            map points, row by row (x, then z)
//! g <lat> <lon>                              one per map point, in that order
//! llgrid <step> <lat0> <lon0> <nlat> <nlon>  latitudes and longitudes in degrees
//! l <x> <z>                                  one per point, by latitude, then longitude
//! done
//! ```

use std::io::{Read, Write};
use std::path::Path;

use crate::{GridSpec, Result, invalid};

/// A grid of latitudes and longitudes (degrees).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatLonGrid {
    pub step: f64,
    pub lat0: f64,
    pub lon0: f64,
    pub nlat: usize,
    pub nlon: usize,
}

/// DCS's conversion between map coordinates and latitude/longitude.
#[derive(Clone, Debug, PartialEq)]
pub struct Geo {
    pub theatre: String,
    /// Map points and their latitude, longitude.
    pub grid: GridSpec,
    pub lat_lon: Vec<(f64, f64)>,
    /// Latitudes, longitudes and their map x, z.
    pub ll_grid: LatLonGrid,
    pub xz: Vec<(f64, f64)>,
}

/// Bilinear interpolation in a grid of pairs; `None` outside.
fn bilinear(
    values: &[(f64, f64)],
    rows: usize,
    cols: usize,
    fr: f64,
    fc: f64,
) -> Option<(f64, f64)> {
    if rows < 2 || cols < 2 || !(0.0..=(rows - 1) as f64).contains(&fr) {
        return None;
    }
    if !(0.0..=(cols - 1) as f64).contains(&fc) {
        return None;
    }
    let (r, c) = ((fr as usize).min(rows - 2), (fc as usize).min(cols - 2));
    let (tr, tc) = (fr - r as f64, fc - c as f64);
    let v = |r: usize, c: usize| values[r * cols + c];
    let mix = |a: (f64, f64), b: (f64, f64), t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    Some(mix(
        mix(v(r, c), v(r, c + 1), tc),
        mix(v(r + 1, c), v(r + 1, c + 1), tc),
        tr,
    ))
}

impl Geo {
    /// Latitude and longitude of map point `(x, z)`; `None` outside the grid.
    pub fn lat_lon(&self, x: f64, z: f64) -> Option<(f64, f64)> {
        let g = &self.grid;
        bilinear(
            &self.lat_lon,
            g.nx,
            g.nz,
            (x - g.x0) / g.step,
            (z - g.z0) / g.step,
        )
    }

    /// Map point `(x, z)` of a latitude and longitude; `None` outside the grid.
    pub fn xz(&self, lat: f64, lon: f64) -> Option<(f64, f64)> {
        let g = &self.ll_grid;
        bilinear(
            &self.xz,
            g.nlat,
            g.nlon,
            (lat - g.lat0) / g.step,
            (lon - g.lon0) / g.step,
        )
    }
}

fn num<T: std::str::FromStr>(s: Option<&str>, what: &str, line: usize) -> Result<T> {
    s.and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid(format!("line {line}: bad {what}")))
}

/// Whether an export file is a geo export (by its `kind` line).
pub fn is_geo(text: &str) -> bool {
    text.lines().take(6).any(|l| l.trim() == "kind geo")
}

/// Reads a geo export file.
pub fn parse(text: &str) -> Result<Geo> {
    let mut theatre = String::new();
    let (mut grid, mut ll_grid) = (None, None);
    let (mut lat_lon, mut xz) = (Vec::new(), Vec::new());
    let mut done = false;
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut w = rest.split_ascii_whitespace();
        match tag {
            "dcsm-terrain" => {
                if rest.trim() != "1" {
                    return Err(invalid(format!("unknown format {rest}")));
                }
            }
            "theatre" => theatre = rest.trim().to_owned(),
            "kind" => {
                if rest.trim() != "geo" {
                    return Err(invalid(format!("not a geo export: kind {rest}")));
                }
            }
            "name" | "" => {}
            "grid" => {
                grid = Some(GridSpec {
                    step: num(w.next(), "grid", n)?,
                    x0: num(w.next(), "grid", n)?,
                    z0: num(w.next(), "grid", n)?,
                    nx: num(w.next(), "grid", n)?,
                    nz: num(w.next(), "grid", n)?,
                })
            }
            "llgrid" => {
                ll_grid = Some(LatLonGrid {
                    step: num(w.next(), "llgrid", n)?,
                    lat0: num(w.next(), "llgrid", n)?,
                    lon0: num(w.next(), "llgrid", n)?,
                    nlat: num(w.next(), "llgrid", n)?,
                    nlon: num(w.next(), "llgrid", n)?,
                })
            }
            "g" => lat_lon.push((
                num(w.next(), "latitude", n)?,
                num(w.next(), "longitude", n)?,
            )),
            "l" => xz.push((num(w.next(), "x", n)?, num(w.next(), "z", n)?)),
            "done" => done = true,
            "error" => return Err(invalid(format!("the export failed: {rest}"))),
            _ => return Err(invalid(format!("line {n}: unknown record {tag}"))),
        }
    }
    let grid = grid.ok_or_else(|| invalid("no grid line"))?;
    let ll_grid = ll_grid.ok_or_else(|| invalid("no llgrid line"))?;
    if !done {
        return Err(invalid(
            "incomplete (no 'done': DCS was closed before it finished)",
        ));
    }
    if lat_lon.len() != grid.nx * grid.nz || xz.len() != ll_grid.nlat * ll_grid.nlon {
        return Err(invalid("the number of points does not match the grids"));
    }
    Ok(Geo {
        theatre,
        grid,
        lat_lon,
        ll_grid,
        xz,
    })
}

impl Geo {
    fn to_text(&self) -> String {
        let (g, l) = (&self.grid, &self.ll_grid);
        let mut s = format!(
            "dcsm-terrain 1\ntheatre {}\nkind geo\ngrid {} {} {} {} {}\n",
            self.theatre, g.step, g.x0, g.z0, g.nx, g.nz
        );
        for (lat, lon) in &self.lat_lon {
            s.push_str(&format!("g {lat} {lon}\n"));
        }
        s.push_str(&format!(
            "llgrid {} {} {} {} {}\n",
            l.step, l.lat0, l.lon0, l.nlat, l.nlon
        ));
        for (x, z) in &self.xz {
            s.push_str(&format!("l {x} {z}\n"));
        }
        s.push_str("done\n");
        s
    }
}

const FILE: &str = "geo.txt.z";

/// Stores a map's conversion (replacing an earlier one).
pub fn store(dir: &Path, geo: &Geo) -> Result<()> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(geo.to_text().as_bytes())?;
    std::fs::create_dir_all(dir)?;
    crate::write_file(&dir.join(FILE), &z.finish()?)?;
    Ok(())
}

/// A map's stored conversion, if exported.
pub fn load(dir: &Path) -> Result<Option<Geo>> {
    let file = match std::fs::File::open(dir.join(FILE)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(file).read_to_string(&mut text)?;
    parse(&text).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up linear map: 1 degree = 100 km, (0, 0) at 40 N 30 E.
    fn sample() -> Geo {
        let grid = GridSpec {
            x0: 0.0,
            z0: 0.0,
            step: 10_000.0,
            nx: 3,
            nz: 3,
        };
        let mut lat_lon = Vec::new();
        for i in 0..3 {
            for j in 0..3 {
                lat_lon.push((40.0 + i as f64 * 0.1, 30.0 + j as f64 * 0.1));
            }
        }
        let ll_grid = LatLonGrid {
            step: 0.1,
            lat0: 40.0,
            lon0: 30.0,
            nlat: 3,
            nlon: 3,
        };
        let mut xz = Vec::new();
        for a in 0..3 {
            for b in 0..3 {
                xz.push((a as f64 * 10_000.0, b as f64 * 10_000.0));
            }
        }
        Geo {
            theatre: "T".into(),
            grid,
            lat_lon,
            ll_grid,
            xz,
        }
    }

    #[test]
    fn converts_both_ways() {
        let g = sample();
        let (lat, lon) = g.lat_lon(15_000.0, 5_000.0).unwrap();
        assert!((lat - 40.15).abs() < 1e-9 && (lon - 30.05).abs() < 1e-9);
        let (x, z) = g.xz(40.15, 30.05).unwrap();
        assert!((x - 15_000.0).abs() < 1e-6 && (z - 5_000.0).abs() < 1e-6);
        assert!(g.lat_lon(25_000.0, 0.0).is_none());
        assert!(g.xz(39.9, 30.0).is_none());
        // On the last row and column.
        assert!(g.lat_lon(20_000.0, 20_000.0).is_some());
    }

    #[test]
    fn text_round_trip_and_store() {
        let g = sample();
        let text = g.to_text();
        assert!(is_geo(&text));
        assert_eq!(parse(&text).unwrap(), g);
        assert!(parse(&text.replace("done\n", "")).is_err());
        let dir = std::env::temp_dir().join(format!("dcsm-geo-{}", std::process::id()));
        store(&dir, &g).unwrap();
        assert_eq!(load(&dir).unwrap(), Some(g));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

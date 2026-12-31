//! The local terrain cache (per user; sampled from the user's own DCS).
//!
//! ```text
//! <root>/<theatre>/grids/overview.grid       (the latest overview)
//! <root>/<theatre>/grids/<step>m_x<x0>_z<z0>_<nx>x<nz>.grid
//! <root>/<theatre>/airbases.lua
//! <root>/<theatre>/airfields.lua
//! <root>/<theatre>/read.txt                  (what was read from DCS's files)
//! ```
//!
//! A `.grid` file: the magic `DCSMGRID`, format version (u32), `x0`, `z0`,
//! `step` (f64), `nx`, `nz` (u32), then zlib-compressed heights (u16 per
//! sample: quarter metres above -1000 m) followed by surface codes (u8).
//! All numbers little-endian. Re-importing the same area replaces its file.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::file::Export;
use crate::{Grid, GridSpec, Result, invalid};

const MAGIC: &[u8; 8] = b"DCSMGRID";
const VERSION: u32 = 1;
const HEADER: usize = 8 + 4 + 3 * 8 + 2 * 4;
const AIRBASES: &str = "airbases.lua";
pub(crate) const OVERVIEW: &str = "overview.grid";
/// Airfields from the map's files, see [`crate::airfields`].
pub(crate) const AIRFIELDS: &str = "airfields.lua";
/// Aircraft sizes, the same for all maps: `<root>/aircraft.lua`.
const AIRCRAFT: &str = "aircraft.lua";
/// Unit types and countries from DCS, the same for all maps: `<root>/units.lua`.
const UNITS: &str = "units.lua";
/// What the pylons of aircraft take, the same for all maps.
const WEAPONS: &str = "weapons.lua";

/// The default cache folder: `%LOCALAPPDATA%\dcsm\terrain` on Windows,
/// `$XDG_CACHE_HOME/dcsm/terrain` or `~/.cache/dcsm/terrain` elsewhere.
pub fn default_root() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("dcsm").join("terrain"))
}

/// A theatre id as a folder name.
fn theatre_dir(root: &Path, theatre: &str) -> Result<PathBuf> {
    let ok = !theatre.is_empty()
        && theatre
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && !theatre.starts_with('.');
    if !ok {
        return Err(invalid(format!("unusable theatre name {theatre:?}")));
    }
    Ok(root.join(theatre))
}

pub(crate) fn grid_file_name(spec: &GridSpec) -> String {
    format!(
        "{}m_x{}_z{}_{}x{}.grid",
        spec.step, spec.x0, spec.z0, spec.nx, spec.nz
    )
}

/// Encodes a grid as a `.grid` file.
pub fn encode_grid(grid: &Grid) -> Result<Vec<u8>> {
    let s = &grid.spec;
    let mut out = Vec::with_capacity(HEADER + grid.heights.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    for v in [s.x0, s.z0, s.step] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [s.nx, s.nz] {
        let v = u32::try_from(v).map_err(|_| invalid("grid too large"))?;
        out.extend_from_slice(&v.to_le_bytes());
    }
    let mut z = ZlibEncoder::new(out, Compression::default());
    let mut raw = Vec::with_capacity(grid.heights.len() * 3);
    for &h in &grid.heights {
        let q = ((f64::from(h) + 1000.0) * 4.0).round().clamp(0.0, 65535.0) as u16;
        raw.extend_from_slice(&q.to_le_bytes());
    }
    raw.extend_from_slice(&grid.surface);
    z.write_all(&raw)?;
    Ok(z.finish()?)
}

/// The grid described by the header of a `.grid` file.
fn decode_spec(bytes: &[u8]) -> Result<GridSpec> {
    if bytes.len() < HEADER || &bytes[..8] != MAGIC {
        return Err(invalid("not a dcsm grid file"));
    }
    let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let f64_at = |o: usize| f64::from_le_bytes(bytes[o..o + 8].try_into().unwrap());
    if u32_at(8) != VERSION {
        return Err(invalid(format!(
            "unsupported grid file version {}",
            u32_at(8)
        )));
    }
    Ok(GridSpec {
        x0: f64_at(12),
        z0: f64_at(20),
        step: f64_at(28),
        nx: u32_at(36) as usize,
        nz: u32_at(40) as usize,
    })
}

/// Reads a `.grid` file.
pub fn load_grid(path: &Path) -> Result<Grid> {
    decode_grid(&std::fs::read(path)?).map_err(|e| invalid(format!("{}: {e}", path.display())))
}

/// Decodes a `.grid` file.
pub fn decode_grid(bytes: &[u8]) -> Result<Grid> {
    let spec = decode_spec(bytes)?;
    let n = spec.points();
    let mut raw = Vec::with_capacity(n * 3);
    ZlibDecoder::new(&bytes[HEADER..]).read_to_end(&mut raw)?;
    if raw.len() != n * 3 {
        return Err(invalid("grid file is truncated"));
    }
    let heights = raw[..n * 2]
        .chunks_exact(2)
        .map(|c| f32::from(u16::from_le_bytes([c[0], c[1]])) / 4.0 - 1000.0)
        .collect();
    Ok(Grid {
        spec,
        heights,
        surface: raw[n * 2..].to_vec(),
    })
}

/// The cache folder.
#[derive(Clone, Debug)]
pub struct Cache {
    pub root: PathBuf,
}

impl Cache {
    pub fn new(root: impl Into<PathBuf>) -> Cache {
        Cache { root: root.into() }
    }

    /// The folder of a map.
    pub(crate) fn dir(&self, theatre: &str) -> Result<PathBuf> {
        theatre_dir(&self.root, theatre)
    }

    /// Stores an export: its grid, and its airfields (replacing earlier ones).
    pub fn store(&self, export: &Export) -> Result<()> {
        let dir = theatre_dir(&self.root, &export.theatre)?;
        if let Some(grid) = &export.grid {
            let grids = dir.join("grids");
            std::fs::create_dir_all(&grids)?;
            let name = if export.overview {
                OVERVIEW.to_owned()
            } else {
                grid_file_name(&grid.spec)
            };
            crate::write_file(&grids.join(&name), &encode_grid(grid)?)?;
            crate::read::exported_grid(&dir, &name)?;
        }
        if !export.airbases.is_empty() {
            std::fs::create_dir_all(&dir)?;
            let list = Value::Table(Table::from_sequence(export.airbases.clone()));
            let text = dcs_lua::write_chunk_repo([("airbases", &list)]);
            crate::write_file(&dir.join(AIRBASES), text.as_bytes())?;
        }
        Ok(())
    }

    /// Theatres with cached data.
    /// Stores a tile of map features (replacing an earlier export of it).
    pub fn store_features(&self, export: &crate::features::FeatureExport) -> Result<()> {
        let dir = theatre_dir(&self.root, &export.theatre)?;
        crate::water::store(&dir, &export.area, &export.water)?;
        crate::features::store(&dir, export)
    }

    /// Stores a map's conversion to latitude/longitude.
    pub fn store_geo(&self, geo: &crate::geo::Geo) -> Result<()> {
        crate::geo::store(&theatre_dir(&self.root, &geo.theatre)?, geo)
    }

    /// A map's conversion to latitude/longitude, if exported.
    pub fn geo(&self, theatre: &str) -> Result<Option<crate::geo::Geo>> {
        crate::geo::load(&theatre_dir(&self.root, theatre)?)
    }

    /// Stores a map's tree cover from land-cover data.
    pub fn store_landcover(
        &self,
        theatre: &str,
        cover: &crate::landcover::LandCover,
    ) -> Result<()> {
        crate::landcover::store(&theatre_dir(&self.root, theatre)?, cover)
    }

    /// A map's tree cover from land-cover data, if made.
    pub fn landcover(&self, theatre: &str) -> Result<Option<crate::landcover::LandCover>> {
        crate::landcover::load(&theatre_dir(&self.root, theatre)?)
    }

    /// Stores what a map's ground mesh covers: forests, road surfaces.
    pub fn store_cover(&self, theatre: &str, cover: &crate::mesh::Cover) -> Result<()> {
        let dir = theatre_dir(&self.root, theatre)?;
        crate::landcover::store_dcs(&dir, &cover.forest)?;
        crate::roads::store(&dir, &cover.roads)
    }

    /// The map's own forests, if read from its files.
    pub fn dcs_forest(&self, theatre: &str) -> Result<Option<crate::landcover::LandCover>> {
        crate::landcover::load_dcs(&theatre_dir(&self.root, theatre)?)
    }

    /// Whether the map's own forests are stored.
    pub fn has_dcs_forest(&self, theatre: &str) -> bool {
        theatre_dir(&self.root, theatre).is_ok_and(|d| crate::landcover::has_dcs(&d))
    }

    /// Road and railway surfaces of a map, if read from its files.
    pub fn roads(&self, theatre: &str) -> Result<Option<crate::roads::RoadMap>> {
        Ok(crate::roads::RoadMap::open(&theatre_dir(
            &self.root, theatre,
        )?))
    }

    /// Stores a height grid from the ground mesh (replacing one of the same area and step).
    pub fn store_grid(&self, theatre: &str, grid: &Grid) -> Result<()> {
        self.store_grid_as(theatre, &grid_file_name(&grid.spec), grid)
    }

    /// Stores a coarse grid of a whole map.
    pub(crate) fn store_overview(&self, theatre: &str, grid: &Grid) -> Result<()> {
        self.store_grid_as(theatre, OVERVIEW, grid)
    }

    fn store_grid_as(&self, theatre: &str, name: &str, grid: &Grid) -> Result<()> {
        let dir = theatre_dir(&self.root, theatre)?.join("grids");
        std::fs::create_dir_all(&dir)?;
        crate::write_file(&dir.join(name), &encode_grid(grid)?)
    }

    /// Stores the sizes of a map's object types.
    pub fn store_sizes(&self, theatre: &str, sizes: &crate::scene::Sizes) -> Result<()> {
        crate::scene::store(&theatre_dir(&self.root, theatre)?, sizes)
    }

    /// Stores a map's roads and railways, read from its files.
    pub fn store_lines(&self, theatre: &str, lines: &[crate::features::Line]) -> Result<()> {
        crate::features::store_lines(&theatre_dir(&self.root, theatre)?, lines)
    }

    /// Whether a map's roads and railways were read from its files.
    pub fn has_lines(&self, theatre: &str) -> bool {
        theatre_dir(&self.root, theatre).is_ok_and(|d| crate::features::has_lines(&d))
    }

    /// Stores a map's objects, read from its files.
    pub fn store_placed(&self, theatre: &str, f: &crate::features::Features) -> Result<()> {
        crate::scene::store_objects(&theatre_dir(&self.root, theatre)?, f)
    }

    /// Stores exported object counts of a map (replacing earlier ones).
    pub fn store_objects(&self, counts: &crate::objects::ObjectCounts) -> Result<()> {
        let dir = theatre_dir(&self.root, &counts.theatre)?;
        crate::objects::store(&dir, counts)?;
        crate::read::exported_trees(&dir)
    }

    /// A map's object counts, if exported.
    pub fn objects(&self, theatre: &str) -> Result<Option<crate::objects::ObjectCounts>> {
        crate::objects::load(&theatre_dir(&self.root, theatre)?, theatre)
    }

    /// Water at 10 m along shores and rivers of a map (empty without any).
    pub fn water(&self, theatre: &str) -> Result<crate::water::FineWater> {
        crate::water::load(&theatre_dir(&self.root, theatre)?)
    }

    /// Whether a features tile of a map is stored.
    pub fn has_features_tile(&self, theatre: &str, area: &GridSpec) -> Result<bool> {
        Ok(crate::features::has_tile(
            &theatre_dir(&self.root, theatre)?,
            area,
        ))
    }

    /// The map features of a map: all exported tiles merged, with the
    /// objects of the map's files if read (empty without either).
    pub fn features(&self, theatre: &str) -> Result<crate::features::Features> {
        let dir = theatre_dir(&self.root, theatre)?;
        let mut f = crate::features::load(&dir)?;
        if let Some(placed) = crate::scene::load_objects(&dir)? {
            f.use_placed(placed);
        }
        let sizes = crate::scene::load(&dir)?;
        for t in &mut f.types {
            if let Some(b) = sizes.get(&t.name.to_lowercase()) {
                t.bounds = Some(*b);
                t.exact = true;
            }
        }
        Ok(f)
    }

    pub fn theatres(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        match std::fs::read_dir(&self.root) {
            Ok(entries) => {
                for e in entries {
                    let e = e?;
                    if e.file_type()?.is_dir() {
                        out.push(e.file_name().to_string_lossy().into_owned());
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        out.sort();
        Ok(out)
    }

    /// The grid files of a theatre, with their grids (read from the headers only).
    pub fn grid_files(&self, theatre: &str) -> Result<Vec<(GridSpec, PathBuf)>> {
        let dir = theatre_dir(&self.root, theatre)?.join("grids");
        let mut paths = Vec::new();
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for e in entries {
                    let path = e?.path();
                    if path.extension().is_some_and(|x| x == "grid") {
                        paths.push(path);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        paths.sort();
        paths
            .into_iter()
            .map(|p| {
                let mut header = [0u8; HEADER];
                std::fs::File::open(&p)?
                    .read_exact(&mut header)
                    .map_err(|e| invalid(format!("{}: {e}", p.display())))?;
                let spec =
                    decode_spec(&header).map_err(|e| invalid(format!("{}: {e}", p.display())))?;
                Ok((spec, p))
            })
            .collect()
    }

    /// All grids of a theatre, loaded.
    pub fn grids(&self, theatre: &str) -> Result<Vec<Grid>> {
        self.grid_files(theatre)?
            .iter()
            .map(|(_, p)| load_grid(p))
            .collect()
    }

    /// Stores the airfields read from a map's files.
    pub fn store_airfields(
        &self,
        theatre: &str,
        airfields: &[crate::airfields::Airfield],
    ) -> Result<()> {
        let dir = theatre_dir(&self.root, theatre)?;
        std::fs::create_dir_all(&dir)?;
        let list = Value::Table(Table::from_sequence(crate::airfields::to_values(airfields)));
        let text = dcs_lua::write_chunk_repo([("airfields", &list)]);
        crate::write_file(&dir.join(AIRFIELDS), text.as_bytes())
    }

    /// The airfields of a theatre: those DCS exported, with what the map's
    /// files add to them; else those of the files whose ids are known. Empty
    /// if the map was neither exported nor read.
    pub fn airbases(&self, theatre: &str) -> Result<Vec<Value>> {
        let mut list = self.list(theatre, AIRBASES, "airbases")?;
        let files = self.list(theatre, AIRFIELDS, "airfields")?;
        if list.is_empty() {
            return Ok(crate::airfields::usable(files));
        }
        crate::airfields::merge(&mut list, files);
        Ok(list)
    }

    /// Whether DCS exported the airfields of a map.
    pub fn has_exported_airfields(&self, theatre: &str) -> bool {
        theatre_dir(&self.root, theatre).is_ok_and(|d| d.join(AIRBASES).is_file())
    }

    /// The list `name` in a Lua file of a theatre (empty without the file).
    fn list(&self, theatre: &str, file: &str, name: &str) -> Result<Vec<Value>> {
        let path = theatre_dir(&self.root, theatre)?.join(file);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let chunk =
            dcs_lua::parse_chunk(&text).map_err(|e| invalid(format!("{}: {e}", path.display())))?;
        Ok(chunk
            .into_iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| match v {
                Value::Table(t) => Some(t.sequence().cloned().collect()),
                _ => None,
            })
            .unwrap_or_default())
    }

    /// Stores aircraft sizes (type name -> table), replacing earlier ones.
    pub fn store_aircraft(&self, aircraft: &Table) -> Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let text = dcs_lua::write_chunk_repo([("aircraft", &Value::Table(aircraft.clone()))]);
        crate::write_file(&self.root.join(AIRCRAFT), text.as_bytes())?;
        Ok(())
    }

    /// Aircraft sizes by type name: `span`, `length`, `height` in metres
    /// (any may be missing). Empty without data.
    pub fn aircraft(&self) -> Result<Table> {
        let path = self.root.join(AIRCRAFT);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Table::new()),
            Err(e) => return Err(e.into()),
        };
        parse_aircraft(&text).map_err(|e| invalid(format!("{}: {e}", path.display())))
    }
}

impl Cache {
    /// Stores unit types and countries (`{ types = {...}, countries = {...} }`).
    pub fn store_units(&self, units: &Table) -> Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let text = dcs_lua::write_chunk_repo([("units", &Value::Table(units.clone()))]);
        crate::write_file(&self.root.join(UNITS), text.as_bytes())?;
        Ok(())
    }

    /// Unit types and countries; empty without data.
    pub fn units(&self) -> Result<Table> {
        self.shared(UNITS, "units")
    }

    /// Stores what the pylons of aircraft take (`{ types = {...}, stores =
    /// {...}, tasks = {...} }`), as the hook wrote it.
    pub fn store_weapons(&self, text: &str) -> Result<()> {
        std::fs::create_dir_all(&self.root)?;
        crate::write_file(&self.root.join(WEAPONS), text.as_bytes())?;
        Ok(())
    }

    /// What the pylons of aircraft take; empty without data.
    pub fn weapons(&self) -> Result<Table> {
        self.shared(WEAPONS, "weapons")
    }

    fn shared(&self, file: &str, name: &str) -> Result<Table> {
        let path = self.root.join(file);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Table::new()),
            Err(e) => return Err(e.into()),
        };
        parse_named(&text, name).map_err(|e| invalid(format!("{}: {e}", path.display())))
    }
}

/// The table assigned to `name` in a Lua file.
pub fn parse_named(text: &str, name: &str) -> std::result::Result<Table, String> {
    let chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
    chunk
        .into_iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| match v {
            Value::Table(t) => Some(t),
            _ => None,
        })
        .ok_or_else(|| format!("no {name} table"))
}

/// The `aircraft` table of an aircraft size file.
pub fn parse_aircraft(text: &str) -> std::result::Result<Table, String> {
    let chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
    chunk
        .into_iter()
        .find(|(n, _)| n == "aircraft")
        .and_then(|(_, v)| match v {
            Value::Table(t) => Some(t),
            _ => None,
        })
        .ok_or_else(|| "no aircraft table".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aircraft_sizes() {
        let root = std::env::temp_dir().join(format!("dcsm-aircraft-{}", std::process::id()));
        let cache = Cache::new(&root);
        assert!(cache.aircraft().unwrap().is_empty());
        let t = parse_aircraft(
            "-- from the hook\naircraft = {\n[\"F-15C\"] = { category = \"plane\", span = 13.05, \
             length = 19.43, height = 5.63, dcs = { [\"wing_span\"] = 13.05 } },\n}\n",
        )
        .unwrap();
        cache.store_aircraft(&t).unwrap();
        let back = cache.aircraft().unwrap();
        let f15 = back.get("F-15C").and_then(Value::as_table).unwrap();
        assert_eq!(f15.get("span").and_then(Value::as_f64), Some(13.05));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn grid_file_round_trip() {
        let grid = Grid {
            spec: GridSpec {
                x0: -450000.0,
                z0: 200000.0,
                step: 1000.0,
                nx: 2,
                nz: 3,
            },
            heights: vec![0.0, -12.25, 5641.5, 1.0, 100.75, -999.0],
            surface: vec![3, 1, 1, 4, 5, 2],
        };
        let decoded = decode_grid(&encode_grid(&grid).unwrap()).unwrap();
        assert_eq!(decoded, grid);
    }

    #[test]
    fn store_and_load() {
        let root = std::env::temp_dir().join(format!("dcsm-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cache = Cache::new(&root);
        let export = crate::file::parse(&crate::file::tests_sample()).unwrap();
        cache.store(&export).unwrap();
        assert_eq!(cache.theatres().unwrap(), vec!["Caucasus".to_owned()]);
        let grids = cache.grids("Caucasus").unwrap();
        assert_eq!(grids.len(), 1);
        assert_eq!(grids[0].spec, export.grid.as_ref().unwrap().spec);
        let airbases = cache.airbases("Caucasus").unwrap();
        assert_eq!(airbases.len(), 1);
        assert!(airbases[0].semantic_eq(&export.airbases[0]));
        assert!(cache.grids("../x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}

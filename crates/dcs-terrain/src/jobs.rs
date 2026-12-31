//! What goes on around the export missions: writing them where DCS finds them,
//! the hook that helps them, and importing what they exported. For
//! `dcsm terrain` and the editor; `say` gets the results, for people.

use std::fmt::Display;
use std::path::{Path, PathBuf};

use crate::cache::Cache;
use crate::export::{self, ExportMission, ExportSpec};
use crate::{GridSpec, Result, Terrain, invalid};

/// Gets a message for people.
pub type Say<'a> = &'a mut dyn FnMut(String);

macro_rules! say {
    ($say:expr, $($a:tt)*) => { $say(format!($($a)*)) };
}
macro_rules! bail {
    ($($a:tt)*) => { return Err(invalid(format!($($a)*))) };
}

/// Says what was being done when an error came up.
trait Context<T> {
    fn with_context<C: Display>(self, what: impl FnOnce() -> C) -> Result<T>;
}

impl<T, E: Display> Context<T> for std::result::Result<T, E> {
    fn with_context<C: Display>(self, what: impl FnOnce() -> C) -> Result<T> {
        self.map_err(|e| invalid(format!("{}: {e}", what())))
    }
}

/// An export mission written for DCS.
#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    pub path: PathBuf,
    /// About how long it runs, if that can be told.
    pub seconds: Option<f64>,
}

/// The hook in `Saved Games\DCS\Scripts\Hooks`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookState {
    Missing,
    /// Another version of dcsm's.
    Old,
    Current,
}

fn hook_path(saved: &Path) -> PathBuf {
    saved.join("Scripts").join("Hooks").join(export::HOOK_FILE)
}

pub fn hook_state(saved: &Path) -> HookState {
    match std::fs::read_to_string(hook_path(saved)) {
        Ok(t) if t == export::HOOK => HookState::Current,
        Ok(_) => HookState::Old,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HookState::Missing,
        Err(_) => HookState::Old, // there, but not readable as text
    }
}

/// Whether mission scripts may write files, as the export missions must: the
/// line `sanitizeModule('io')` in the install's `MissionScripting.lua` is a
/// comment or gone.
pub fn io_allowed(dcs: &Path) -> Result<bool> {
    let text = std::fs::read(dcs.join("Scripts").join("MissionScripting.lua"))?;
    Ok(!String::from_utf8_lossy(&text).lines().any(|l| {
        let l: String = l.chars().filter(|c| !c.is_whitespace()).collect();
        l.starts_with("sanitizeModule('io')") || l.starts_with("sanitizeModule(\"io\")")
    }))
}

/// The files an import would look at: finished or failed exports, and what
/// the hook wrote for all maps.
pub fn waiting(saved: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(export_dir(saved)) else {
        return 0;
    };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| {
            n.ends_with(".txt") || ["units.lua", "aircraft.lua", "weapons.lua"].contains(&&**n)
        })
        .count()
}

/// Where the missions of a map go and where they write to; makes both folders.
fn folders(saved: &Path, theatre: &str, out: Option<PathBuf>) -> Result<(PathBuf, PathBuf)> {
    let out = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    // The missions cannot create folders themselves.
    let exports = export_dir(saved);
    for dir in [&out, &exports] {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    Ok((out, exports))
}

/// The DCS folder in Saved Games.
pub fn saved_games(given: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = given {
        return Ok(p);
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or_else(|| invalid("cannot find the home folder: use --saved-games"))?;
    let base = PathBuf::from(home).join("Saved Games");
    for name in ["DCS", "DCS.openbeta"] {
        if base.join(name).is_dir() {
            return Ok(base.join(name));
        }
    }
    bail!("no DCS folder in {}: use --saved-games", base.display())
}

/// Where the export missions and the hook write to.
pub fn export_dir(saved: &Path) -> PathBuf {
    saved.join("dcsm-terrain")
}

/// The overview: airfields and helipads as DCS has them and, with the hook,
/// parking stand names, unit types, countries and aircraft sizes.
pub fn overview_mission(saved: &Path, theatre: &str, out: Option<PathBuf>) -> Result<Written> {
    let (out_dir, exports) = folders(saved, theatre, out)?;
    let mission = ExportMission::single(ExportSpec::overview(theatre, &exports));
    let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
    mission
        .mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(Written {
        path,
        seconds: mission.estimated_seconds(),
    })
}

/// The overview mission, or with an overview one mission per tile with land.
#[allow(clippy::too_many_arguments)]
pub fn missions(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    step: f64,
    tile: f64,
    force_overview: bool,
    out: Option<PathBuf>,
    say: Say,
) -> Result<()> {
    if step.is_nan() || step < 5.0 {
        bail!("--step must be at least 5 m");
    }
    let (out_dir, exports) = folders(saved, theatre, out)?;

    let terrain = Terrain::load(&cache.root, theatre)?;
    let write = |mission: &ExportMission| -> Result<()> {
        let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
        mission
            .mission()?
            .save(&path)
            .with_context(|| format!("writing {}", path.display()))
    };
    match terrain.overview()? {
        // One read from the map's files lacks what only this mission tells.
        Some(ov) if !force_overview && cache.has_exported_airfields(theatre) => {
            let tiles = export::plan_tiles(&ov, step, tile);
            if tiles.is_empty() {
                bail!("the overview of {theatre} has no land");
            }
            for g in &tiles {
                write(&ExportMission::single(ExportSpec::tile(
                    theatre, *g, &exports,
                )))?;
            }
            let all = ExportMission::all_tiles(theatre, &tiles, &exports);
            write(&all)?;
            let seconds = all.estimated_seconds().unwrap_or(0.0);
            say!(
                say,
                "wrote {} tile missions for {theatre} at {step} m ({} km tiles), and one mission \
                 with all of them (\"dcsm-terrain {}.miz\"), to {}\n\
                 A tile takes about {} s, all together about {} min. Run the ones you need, \
                 then `dcsm terrain import`.",
                tiles.len(),
                tile / 1000.0,
                all.stem,
                out_dir.display(),
                (seconds / tiles.len() as f64).round(),
                (seconds / 60.0).ceil()
            );
        }
        _ => {
            overview_mission(saved, theatre, Some(out_dir.clone()))?;
            say!(
                say,
                "wrote the overview mission for {theatre} to {}\n\
                 Run it in DCS, then `dcsm terrain import`, then run this command again for the \
                 detailed tiles.",
                out_dir.display()
            );
        }
    }
    say!(
        say,
        "The missions need file access for mission scripts: in <DCS install>\\Scripts\\\
         MissionScripting.lua the line sanitizeModule('io') must be commented out."
    );
    Ok(())
}

/// Everything after the overview in one mission.
pub fn everything_mission(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    coarse_roads: bool,
    out: Option<PathBuf>,
    say: Say,
) -> Result<Option<Written>> {
    let (out_dir, exports) = folders(saved, theatre, out)?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!(
            "no overview of {theatre} yet: read the map first (Read map in the editor, or `dcsm terrain read {theatre}`)"
        );
    };
    let step = 100.0;
    let all_heights = export::plan_tiles(&ov, step, export::tile_size(step));
    let all_features = export::plan_tiles(&ov, export::FEATURE_STEP, export::FEATURE_TILE);
    if all_heights.is_empty() {
        bail!("the overview of {theatre} has no land");
    }
    // What a run before already did is left out.
    let grids = cache.grid_files(theatre)?;
    let heights: Vec<GridSpec> = all_heights
        .iter()
        .filter(|t| !grids.iter().any(|(g, _)| crate::read::covers(g, t)))
        .copied()
        .collect();
    let mut features = Vec::new();
    for t in &all_features {
        if !cache.has_features_tile(theatre, t)? {
            features.push(*t);
        }
    }
    let geo = cache.geo(theatre)?.is_none();
    let objects = cache.objects(theatre)?.is_none();
    if heights.is_empty() && features.is_empty() && !geo && !objects {
        say!(say, "everything of {theatre} is exported already");
        return Ok(None);
    }
    let mut mission = ExportMission::everything(
        theatre, &ov.spec, &heights, &features, geo, objects, &exports,
    );
    for j in &mut mission.jobs {
        j.fine_roads &= !coarse_roads;
        j.roads &= !cache.has_lines(theatre);
    }
    let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
    mission
        .mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    let seconds = mission.estimated_seconds().unwrap_or(0.0);
    let part = |which: &dyn Fn(&ExportSpec) -> bool| {
        mission
            .jobs
            .iter()
            .filter(|j| which(j))
            .filter_map(ExportSpec::estimated_seconds)
            .sum::<f64>()
            / 3600.0
            + 0.0 // not -0.0 for none
    };
    say!(
        say,
        "wrote {}\n\
         It exports {}{} of {} height tiles at 100 m, {} of {} map feature tiles{}: up to about {:.1} h (heights {:.1} h, features at \
         most {:.1} h, likely much less, objects {:.1} h). A stopped run keeps the jobs it \
         finished. Then run `dcsm terrain import`{}.",
        path.display(),
        if geo {
            "the latitude/longitude conversion, "
        } else {
            ""
        },
        heights.len(),
        all_heights.len(),
        features.len(),
        all_features.len(),
        if objects {
            " and all map objects by id"
        } else {
            ""
        },
        seconds / 3600.0,
        part(&|j| matches!(j.area, export::Area::Grid(_)) && !j.features),
        part(&|j| j.features),
        part(&|j| matches!(j.area, export::Area::Ids { .. })),
        if cache.has_dcs_forest(theatre) {
            String::new()
        } else {
            format!(" and `dcsm terrain forest {theatre}`")
        },
    );
    Ok(Some(Written {
        path,
        seconds: Some(seconds),
    }))
}

/// The mission for DCS's conversion to latitude/longitude, over the overview.
pub fn geo_mission(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    out: Option<PathBuf>,
    say: Say,
) -> Result<Written> {
    let (out_dir, exports) = folders(saved, theatre, out)?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!(
            "no overview of {theatre} yet: read the map first (Read map in the editor, or `dcsm terrain read {theatre}`)"
        );
    };
    let spec = ExportSpec::geo(theatre, &ov.spec, &exports);
    let path = out_dir.join(format!("dcsm-terrain {}.miz", spec.stem));
    spec.mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    say!(
        say,
        "wrote {}\nIt takes a few seconds. Then run `dcsm terrain import`.",
        path.display()
    );
    Ok(Written {
        path,
        seconds: spec.estimated_seconds(),
    })
}

/// The line of sight check: from the highest 100 m grid point of the map
/// and of each quarter of it, and from one point at middle height.
pub fn los_mission(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    out: Option<PathBuf>,
    say: Say,
) -> Result<()> {
    let (out_dir, exports) = folders(saved, theatre, out)?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!(
            "no overview of {theatre} yet: read the map first (Read map in the editor, or `dcsm terrain read {theatre}`)"
        );
    };
    // Land points of the overview inside a 100 m grid, 30 km from its edges.
    let fine: Vec<GridSpec> = terrain
        .specs()
        .into_iter()
        .filter(|s| s.step <= 100.0)
        .collect();
    let margin = 30_000.0;
    let s = &ov.spec;
    let mut points = Vec::new();
    for i in 0..s.nx {
        for j in 0..s.nz {
            let (x, z) = (s.x0 + i as f64 * s.step, s.z0 + j as f64 * s.step);
            let inside = fine.iter().any(|g| {
                x - margin >= g.x0
                    && x + margin <= g.x1()
                    && z - margin >= g.z0
                    && z + margin <= g.z1()
            });
            if inside && ov.surface(x, z) == Some(crate::Surface::Land) {
                points.push((x, z, terrain.height(x, z)?.unwrap_or(0.0)));
            }
        }
    }
    if points.is_empty() {
        bail!("no 100 m terrain of {theatre} yet: run its tile missions first");
    }
    let (cx, cz) = (
        points.iter().map(|p| p.0).sum::<f64>() / points.len() as f64,
        points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64,
    );
    let highest = |f: &dyn Fn(&(f64, f64, f64)) -> bool| {
        points
            .iter()
            .filter(|p| f(p))
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .map(|p| [p.0, p.1])
    };
    let mut observers: Vec<[f64; 2]> = [
        highest(&|_| true),
        highest(&|p| p.0 >= cx && p.1 >= cz),
        highest(&|p| p.0 >= cx && p.1 < cz),
        highest(&|p| p.0 < cx && p.1 >= cz),
        highest(&|p| p.0 < cx && p.1 < cz),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut by_height = points.clone();
    by_height.sort_by(|a, b| a.2.total_cmp(&b.2));
    let mid = by_height[by_height.len() / 2];
    observers.push([mid.0, mid.1]);
    observers.dedup();
    let spec = ExportSpec::visibility(theatre, observers, &exports);
    let path = out_dir.join(format!("dcsm-terrain {}.miz", spec.stem));
    spec.mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    say!(
        say,
        "wrote {}
It takes a minute or two. Then run `dcsm terrain import`.",
        path.display()
    );
    Ok(())
}

/// The mission for all map objects of a map by id.
pub fn object_mission(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    out: Option<PathBuf>,
    say: Say,
) -> Result<()> {
    // Map object ids start where the features export found the first one.
    let features = cache.features(theatre)?;
    let Some(lowest) = features.objects.iter().map(|o| o.id).min() else {
        bail!(
            "no map features of {theatre} yet: run the missions of \
             `dcsm terrain missions {theatre} --features` and import them first"
        );
    };
    let first = lowest.saturating_sub(export::OBJECT_IDS_MARGIN);
    let (out_dir, exports) = folders(saved, theatre, out)?;
    let spec = ExportSpec::objects(theatre, first, &exports);
    let path = out_dir.join(format!("dcsm-terrain {}.miz", spec.stem));
    spec.mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    say!(
        say,
        "wrote {}\nIt looks up every map object id (trees too) and takes about {} min. \
         Then run `dcsm terrain import`.",
        path.display(),
        (spec.estimated_seconds().unwrap_or(0.0) / 60.0).ceil()
    );
    Ok(())
}

/// Missions for the map features of a map, from its overview.
pub fn feature_missions(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    coarse_roads: bool,
    out: Option<PathBuf>,
    say: Say,
) -> Result<()> {
    let (out_dir, exports) = folders(saved, theatre, out)?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!(
            "no overview of {theatre} yet: read the map first (Read map in the editor, or `dcsm terrain read {theatre}`)"
        );
    };
    let tiles = export::plan_tiles(&ov, export::FEATURE_STEP, export::FEATURE_TILE);
    if tiles.is_empty() {
        bail!("the overview of {theatre} has no land");
    }
    let write = |mission: &mut ExportMission| -> Result<()> {
        for j in &mut mission.jobs {
            j.fine_roads &= !coarse_roads;
            j.roads &= !cache.has_lines(theatre);
        }
        let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
        mission
            .mission()?
            .save(&path)
            .with_context(|| format!("writing {}", path.display()))
    };
    for g in &tiles {
        write(&mut ExportMission::single(ExportSpec::features(
            theatre, *g, &exports,
        )))?;
    }
    let mut all = ExportMission::all_features(theatre, &tiles, &exports);
    write(&mut all)?;
    let seconds = all.estimated_seconds().unwrap_or(0.0);
    say!(
        say,
        "wrote {} map feature missions for {theatre} ({} km tiles), and one mission with all of \
         them (\"dcsm-terrain {}.miz\"), to {}\n\
         A tile takes up to about {} s (less where there are few roads), all together up to \
         about {} min. Run the ones you need, then `dcsm terrain import`.",
        tiles.len(),
        export::FEATURE_TILE / 1000.0,
        all.stem,
        out_dir.display(),
        (seconds / tiles.len() as f64).round(),
        (seconds / 60.0).ceil()
    );
    Ok(())
}

/// Installs or removes the hook.
pub fn hook(saved: &Path, remove: bool, say: Say) -> Result<()> {
    let path = hook_path(saved);
    let dir = saved.join("Scripts").join("Hooks");
    if remove {
        match std::fs::remove_file(&path) {
            Ok(()) => say!(say, "removed {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                say!(say, "not installed: {}", path.display())
            }
            Err(e) => return Err(e).with_context(|| format!("deleting {}", path.display())),
        }
        return Ok(());
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let current = std::fs::read_to_string(&path).ok();
    if current.as_deref() == Some(export::HOOK) {
        say!(say, "already installed: {}", path.display());
        return Ok(());
    }
    std::fs::write(&path, export::HOOK).with_context(|| format!("writing {}", path.display()))?;
    say!(
        say,
        "{} {}\nRestart DCS to load it. It only acts in dcsm terrain export missions.",
        if current.is_some() {
            "updated"
        } else {
            "installed"
        },
        path.display()
    );
    Ok(())
}

/// Parking spots with stand names, and all parking spots, of an export.
fn named_stands(airbases: &[dcs_lua::Value]) -> (usize, usize) {
    let mut named = 0;
    let mut all = 0;
    for ab in airbases {
        let spots = ab
            .as_table()
            .and_then(|t| t.get("parking"))
            .and_then(dcs_lua::Value::as_table);
        for (_, spot) in spots.into_iter().flat_map(|t| t.iter()) {
            all += 1;
            if spot.as_table().is_some_and(|s| s.get("name").is_some()) {
                named += 1;
            }
        }
    }
    (named, all)
}

/// Moves finished exports into the cache; incomplete or failed ones stay.
pub fn import(cache: &Cache, saved: &Path, say: Say) -> Result<()> {
    let dir = export_dir(saved);
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "txt"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    files.sort();
    let mut hook_files = false;
    // Aircraft sizes from the dcsm hook, the same for all maps.
    let sizes = dir.join("aircraft.lua");
    if let Ok(text) = std::fs::read_to_string(&sizes) {
        hook_files = true;
        match crate::cache::parse_aircraft(&text) {
            Ok(t) if !t.is_empty() => {
                cache
                    .store_aircraft(&t)
                    .with_context(|| "storing aircraft sizes")?;
                std::fs::remove_file(&sizes)
                    .with_context(|| format!("deleting {}", sizes.display()))?;
                say!(
                    say,
                    "imported aircraft.lua: sizes of {} aircraft types",
                    t.len()
                );
            }
            Ok(_) => say!(
                say,
                "skipped  aircraft.lua: no aircraft types (see the comments in it)"
            ),
            Err(e) => say!(say, "skipped  aircraft.lua: {e}"),
        }
    }
    // Unit types and countries from the dcsm hook, the same for all maps.
    let units = dir.join("units.lua");
    if let Ok(text) = std::fs::read_to_string(&units) {
        hook_files = true;
        match crate::cache::parse_named(&text, "units") {
            Ok(t) => {
                let count = |key: &str| {
                    t.get(key)
                        .and_then(dcs_lua::Value::as_table)
                        .map_or(0, |t| t.len())
                };
                cache
                    .store_units(&t)
                    .with_context(|| "storing unit types")?;
                std::fs::remove_file(&units)
                    .with_context(|| format!("deleting {}", units.display()))?;
                let modules = if t.get("origins").and_then(dcs_lua::Value::as_bool) == Some(true) {
                    let from_mods =
                        t.get("types")
                            .and_then(dcs_lua::Value::as_table)
                            .map_or(0, |t| {
                                t.iter()
                                    .filter(|(_, v)| {
                                        v.as_table().is_some_and(|e| e.get("required").is_some())
                                    })
                                    .count()
                            });
                    format!(", {from_mods} types from mods (requiredModules)")
                } else {
                    " (no module data: requiredModules are not kept up to date)".to_owned()
                };
                say!(
                    say,
                    "imported units.lua: {} unit types, {} countries{modules}",
                    count("types"),
                    count("countries")
                );
            }
            Err(e) => say!(say, "skipped  units.lua: {e}"),
        }
    }
    // What the pylons of aircraft take, from the dcsm hook, for all maps.
    let weapons = dir.join("weapons.lua");
    if let Ok(text) = std::fs::read_to_string(&weapons) {
        hook_files = true;
        let count = |t: &dcs_lua::Table, key: &str| {
            t.get(key)
                .and_then(dcs_lua::Value::as_table)
                .map_or(0, |t| t.len())
        };
        match crate::cache::parse_named(&text, "weapons") {
            Ok(t) if count(&t, "types") > 0 => {
                cache
                    .store_weapons(&text)
                    .with_context(|| "storing weapons")?;
                std::fs::remove_file(&weapons)
                    .with_context(|| format!("deleting {}", weapons.display()))?;
                say!(
                    say,
                    "imported weapons.lua: {} weapons for {} aircraft types",
                    count(&t, "stores"),
                    count(&t, "types")
                );
            }
            Ok(_) => say!(
                say,
                "skipped  weapons.lua: no aircraft types (see the comments in it)"
            ),
            Err(e) => say!(say, "skipped  weapons.lua: {e}"),
        }
    }
    if files.is_empty() && hook_files {
        return Ok(());
    }
    if files.is_empty() {
        say!(say, "no exports in {}", dir.display());
        return Ok(());
    }
    let (mut imported, mut skipped) = (0, 0);
    for path in files {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        if crate::geo::is_geo(&text) {
            match crate::geo::parse(&text) {
                Ok(geo) => {
                    cache
                        .store_geo(&geo)
                        .with_context(|| format!("storing {name}"))?;
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    let (g, l) = (&geo.grid, &geo.ll_grid);
                    say!(
                        say,
                        "imported {name}: {} (latitude/longitude of {} map points, map points of {} latitudes/longitudes, {:.1}..{:.1} N, {:.1}..{:.1} E)",
                        geo.theatre,
                        g.nx * g.nz,
                        l.nlat * l.nlon,
                        l.lat0,
                        l.lat0 + (l.nlat - 1) as f64 * l.step,
                        l.lon0,
                        l.lon0 + (l.nlon - 1) as f64 * l.step,
                    );
                    imported += 1;
                }
                Err(e) => {
                    say!(say, "skipped  {name}: {e}");
                    skipped += 1;
                }
            }
            continue;
        }
        if crate::los::is_check(&text) {
            let result = crate::los::parse_check(&text)
                .map_err(invalid)
                .and_then(|check| {
                    let terrain = Terrain::load(&cache.root, &check.theatre)?;
                    Ok((
                        check.theatre.clone(),
                        crate::los::compare(&terrain, &check)?,
                    ))
                });
            match result {
                Ok((theatre, models)) => {
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    say!(
                        say,
                        "checked  {name}: {theatre}, the editor's line of sight against DCS's:"
                    );
                    for a in &models {
                        let pct = |n: usize| 100.0 * n as f64 / a.checks.max(1) as f64;
                        say!(
                            say,
                            "         {:<7} {:5.1}% agree ({} checks; only DCS sees {}, only the editor {}; {} of them by more than 10 m)",
                            a.model,
                            pct(a.agree),
                            a.checks,
                            a.only_dcs,
                            a.only_model,
                            a.clear
                        );
                    }
                    imported += 1;
                }
                Err(e) => {
                    say!(say, "skipped  {name}: {e}");
                    skipped += 1;
                }
            }
            continue;
        }
        if crate::objects::is_objects(&text) {
            match crate::objects::parse(&text) {
                Ok(counts) => {
                    cache
                        .store_objects(&counts)
                        .with_context(|| format!("storing {name}"))?;
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    let total = |trees: bool| -> u64 {
                        counts
                            .types
                            .iter()
                            .filter(|(t, _)| crate::objects::is_tree(t) == trees)
                            .map(|(_, c)| c.values().map(|&n| u64::from(n)).sum::<u64>())
                            .sum()
                    };
                    let tree_types: Vec<&str> = counts
                        .types
                        .keys()
                        .filter(|t| crate::objects::is_tree(t))
                        .map(String::as_str)
                        .collect();
                    say!(
                        say,
                        "imported {name}: {} ({} map objects of {} types: {} trees of {} types ({}), {} others)",
                        counts.theatre,
                        counts.total(),
                        counts.types.len(),
                        total(true),
                        tree_types.len(),
                        tree_types.join(", "),
                        total(false),
                    );
                    imported += 1;
                }
                Err(e) => {
                    say!(say, "skipped  {name}: {e}");
                    skipped += 1;
                }
            }
            continue;
        }
        if crate::features::is_features(&text) {
            match crate::features::parse(&text) {
                Ok(export) => {
                    cache
                        .store_features(&export)
                        .with_context(|| format!("storing {name}"))?;
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    let f = &export.features;
                    let routes = |k| f.lines.iter().filter(|l| l.kind == k).count();
                    say!(
                        say,
                        "imported {name}: {} ({} map objects of {} types, {} road and {} railway routes, {} water cells at 10 m)",
                        export.theatre,
                        f.objects.len(),
                        f.types.len(),
                        routes(crate::features::LineKind::Road),
                        routes(crate::features::LineKind::Railway),
                        export.water.len(),
                    );
                    imported += 1;
                }
                Err(e) => {
                    say!(say, "skipped  {name}: {e}");
                    skipped += 1;
                }
            }
            continue;
        }
        match crate::file::parse(&text) {
            Ok(export) => {
                cache
                    .store(&export)
                    .with_context(|| format!("storing {name}"))?;
                // The cache now holds the data; an export is quick to repeat.
                std::fs::remove_file(&path)
                    .with_context(|| format!("deleting {}", path.display()))?;
                let what = match &export.grid {
                    Some(g) => {
                        format!("{} x {} samples at {} m", g.spec.nx, g.spec.nz, g.spec.step)
                    }
                    None => "no grid".into(),
                };
                let airbases = if export.airbases.is_empty() {
                    String::new()
                } else {
                    // The hook's stand list is now part of the airfields.
                    let stands = dir.join(format!("{}_stands.lua", export.theatre));
                    let _ = std::fs::remove_file(stands);
                    let (named, all) = named_stands(&export.airbases);
                    let names = if named == 0 && all > 0 {
                        " without stand names (see: dcsm terrain hook)".to_owned()
                    } else {
                        format!(", {named} of {all} parking spots named")
                    };
                    format!(", {} airfields{names}", export.airbases.len())
                };
                say!(
                    say,
                    "imported {name}: {} ({what}{airbases})",
                    export.theatre
                );
                imported += 1;
            }
            Err(e) => {
                say!(say, "skipped  {name}: {e}");
                skipped += 1;
            }
        }
    }
    say!(
        say,
        "{imported} imported, {skipped} skipped; cache: {}",
        cache.root.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_and_missions() {
        let top = std::env::temp_dir().join(format!("dcsm-jobs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (saved, cache) = (top.join("saved"), Cache::new(top.join("cache")));
        let mut said = Vec::new();
        assert_eq!(hook_state(&saved), HookState::Missing);
        for (remove, state) in [
            (false, HookState::Current),
            (true, HookState::Missing),
            (true, HookState::Missing),
        ] {
            hook(&saved, remove, &mut |t| said.push(t)).unwrap();
            assert_eq!(hook_state(&saved), state);
        }
        hook(&saved, false, &mut |_| {}).unwrap();
        std::fs::write(hook_path(&saved), "-- old").unwrap();
        assert_eq!(hook_state(&saved), HookState::Old);
        hook(&saved, false, &mut |t| said.push(t)).unwrap();
        assert_eq!(hook_state(&saved), HookState::Current);
        assert!(said[0].starts_with("installed") && said[1].starts_with("removed"));
        assert!(said[2].starts_with("not installed") && said[3].starts_with("updated"));

        let w = overview_mission(&saved, "Test", None).unwrap();
        assert!(w.path.is_file() && w.path.starts_with(saved.join("Missions")));
        // The mission writes here.
        assert!(export_dir(&saved).is_dir());
        // The others need to know where the map is.
        let e = everything_mission(&cache, &saved, "Test", false, None, &mut |_| {});
        assert!(e.unwrap_err().to_string().contains("no overview"));

        assert_eq!(waiting(&saved), 0);
        std::fs::write(export_dir(&saved).join("Test_overview.txt"), "half").unwrap();
        std::fs::write(export_dir(&saved).join("Test_stands.lua"), "").unwrap();
        assert_eq!(waiting(&saved), 1);
        let mut said = Vec::new();
        import(&cache, &saved, &mut |t| said.push(t)).unwrap();
        assert!(said[0].starts_with("skipped"), "{said:?}");
        assert_eq!(waiting(&saved), 1, "unfinished ones stay");
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn who_may_write_files() {
        let dir = std::env::temp_dir().join(format!("dcsm-io-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Scripts")).unwrap();
        for (line, allowed) in [
            ("\tsanitizeModule('io')", false),
            ("\tsanitizeModule( \"io\" ) -- no", false),
            ("\t--sanitizeModule('io')", true),
            ("\t-- sanitizeModule('io')", true),
            ("\tsanitizeModule('os')", true),
        ] {
            std::fs::write(dir.join("Scripts/MissionScripting.lua"), line).unwrap();
            assert_eq!(io_allowed(&dir).unwrap(), allowed, "{line}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(io_allowed(&dir).is_err());
    }
}

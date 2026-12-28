//! Export missions: ordinary DCS missions that sample terrain data.
//!
//! Per map, first an *overview* mission: it finds the map's land area on a
//! coarse grid, samples it at 1 km and exports the airfields. From the
//! overview, dcsm plans *tiles* at a finer resolution, only where there is
//! land; each tile is its own mission, sized to take about a minute or two.

use std::path::Path;

use dcs_lua::{Table, Value};
use dcs_miz::Miz;

use crate::{Grid, GridSpec, Result, invalid};

/// The mission script (prefixed with a `DCSM` settings table per mission).
pub const SCRIPT: &str = include_str!("../lua/export.lua");

/// The DCS user-interface hook that provides parking stand names to export
/// missions (see `lua/stands_hook.lua`).
pub const HOOK: &str = include_str!("../lua/stands_hook.lua");

/// File name of the hook in `Saved Games\DCS\Scripts\Hooks`.
pub const HOOK_FILE: &str = "dcsm-stands.lua";

/// Samples per second DCS manages (height and surface type), for estimates.
/// Measured on 400 km tiles at 100 m, sampled in 50 km strips: Syria 460,000,
/// Afghanistan 380,000, GermanyCW 160,000 (Caucasus over long rows: 300,000).
pub const SAMPLES_PER_SECOND: f64 = 250_000.0;

/// Largest tile, in samples (half a minute to two minutes in DCS, a 64 MB export file).
const MAX_TILE_POINTS: usize = 16_100_000;

/// Overview: search range and grids.
const OVERVIEW_STEP: f64 = 1000.0;
const DISCOVER_STEP: f64 = 10_000.0;
const DISCOVER_RANGE: f64 = 1_500_000.0;
const DISCOVER_MARGIN: f64 = 20_000.0;

/// What an export mission samples.
#[derive(Clone, Debug, PartialEq)]
pub enum Area {
    /// Find the land area first (coarse grid over ±range), then sample it.
    Discover {
        step: f64,
        range: f64,
        margin: f64,
    },
    Grid(GridSpec),
    /// Every map object id in `from..to` (see [`crate::objects`]).
    Ids {
        from: u64,
        to: u64,
    },
    /// DCS's conversion to latitude/longitude on this grid, and back on a
    /// grid of `ll_step` degrees (see [`crate::geo`]).
    Geo {
        grid: GridSpec,
        ll_step: f64,
    },
    /// DCS's own line of sight (`land.isVisible`) from each observer along
    /// `rays` directions, every `step` metres up to `radius`, to targets
    /// `targets` metres above the ground (see [`crate::los::Check`]).
    Visibility {
        observers: Vec<[f64; 2]>,
        eye: f64,
        targets: Vec<f64>,
        radius: f64,
        step: f64,
        rays: usize,
    },
}

/// One export mission.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSpec {
    pub theatre: String,
    /// Shown in DCS, e.g. "Caucasus 100 m x-300 z+600".
    pub name: String,
    /// File name without extension, for the mission and the export file.
    pub stem: String,
    /// Absolute path the mission writes to.
    pub out: String,
    pub step: f64,
    pub area: Area,
    pub airbases: bool,
    /// Map objects, roads and railways instead of heights (see
    /// [`crate::features`]); the grid's cells are the road search's.
    pub features: bool,
    /// With features: also the second road pass at 250 m (side roads,
    /// second tracks). DCS's route search is slow on large maps (Cold War
    /// Germany: 30 to 1000 ms a route), where this doubles the time.
    pub fine_roads: bool,
    /// With features: roads and railways at all (not if they were read from
    /// the map's files, see [`crate::roadnet`]).
    pub roads: bool,
}

/// Map objects by id: the end of the id range looked up, the cell size of
/// the counts, and the expected time (about 0.35 us per id, 40 us per object
/// found, some 15 million objects on Caucasus). The range starts a little
/// below the lowest map object id the features export found: lower ids are
/// airfields, units and other live objects, and reading some of those by id
/// crashes DCS.
pub const OBJECT_IDS_END: u64 = 1_000_000_000;
pub const OBJECT_IDS_MARGIN: u64 = 5_000_000;
pub const OBJECT_CELL: f64 = 100.0;
const SECONDS_PER_OBJECT_ID: f64 = 1e-6;

/// Map features: road search grid and tile size.
pub const FEATURE_STEP: f64 = 1000.0;
pub const FEATURE_TILE: f64 = 50_000.0;
/// Seconds per road search cell, at most (two routes at about 7 ms where
/// there are roads, and the 250 m samples of the second pass).
const SECONDS_PER_FEATURE_CELL: f64 = 0.02;

/// Tile size in metres for a resolution: the largest of a few round sizes
/// that keeps a tile at a minute or two of sampling.
pub fn tile_size(step: f64) -> f64 {
    const SIZES_KM: [f64; 10] = [500.0, 400.0, 200.0, 100.0, 50.0, 40.0, 20.0, 10.0, 5.0, 2.0];
    SIZES_KM
        .iter()
        .map(|km| km * 1000.0)
        .find(|size| {
            let n = (size / step).round() as usize + 1;
            n * n <= MAX_TILE_POINTS
        })
        .unwrap_or(2000.0)
}

fn km(v: f64) -> String {
    let k = (v / 1000.0).round() as i64;
    if k >= 0 {
        format!("+{k}")
    } else {
        format!("{k}")
    }
}

fn step_label(step: f64) -> String {
    if step >= 1000.0 && step % 1000.0 == 0.0 {
        format!("{}km", step / 1000.0)
    } else {
        format!("{step}m")
    }
}

fn out_path(dir: &Path, stem: &str) -> String {
    dir.join(format!("{stem}.txt"))
        .to_string_lossy()
        .replace('\\', "/")
}

impl ExportSpec {
    /// The overview of a map: land area at 1 km, and the airfields.
    pub fn overview(theatre: &str, out_dir: &Path) -> ExportSpec {
        let stem = format!("{theatre}_overview");
        ExportSpec {
            theatre: theatre.to_owned(),
            name: format!("{theatre} overview"),
            out: out_path(out_dir, &stem),
            stem,
            step: OVERVIEW_STEP,
            area: Area::Discover {
                step: DISCOVER_STEP,
                range: DISCOVER_RANGE,
                margin: DISCOVER_MARGIN,
            },
            airbases: true,
            features: false,
            fine_roads: false,
            roads: false,
        }
    }

    /// DCS's conversion between map coordinates and latitude/longitude,
    /// over the area of `overview` (every 10 km, and every 0.1 degrees).
    pub fn geo(theatre: &str, overview: &GridSpec, out_dir: &Path) -> ExportSpec {
        const STEP: f64 = 10_000.0;
        let x0 = (overview.x0 / STEP).floor() * STEP;
        let z0 = (overview.z0 / STEP).floor() * STEP;
        let n = |from: f64, to: f64| ((to - from) / STEP).ceil() as usize + 1;
        let grid = GridSpec {
            x0,
            z0,
            step: STEP,
            nx: n(x0, overview.x1()),
            nz: n(z0, overview.z1()),
        };
        let stem = format!("{theatre}_geo");
        ExportSpec {
            theatre: theatre.to_owned(),
            name: format!("{theatre} geo"),
            out: out_path(out_dir, &stem),
            stem,
            step: STEP,
            area: Area::Geo { grid, ll_step: 0.1 },
            airbases: false,
            features: false,
            fine_roads: false,
            roads: false,
        }
    }

    /// A check of the line of sight against DCS's `land.isVisible` from
    /// `observers` (x, z): 10 m eye height, targets 2 m and 100 m above the
    /// ground, 36 directions, every 200 m up to 30 km.
    pub fn visibility(theatre: &str, observers: Vec<[f64; 2]>, out_dir: &Path) -> ExportSpec {
        let stem = format!("{theatre}_los");
        ExportSpec {
            theatre: theatre.to_owned(),
            name: format!("{theatre} line of sight check"),
            out: out_path(out_dir, &stem),
            stem,
            step: 200.0,
            area: Area::Visibility {
                observers,
                eye: 10.0,
                targets: vec![2.0, 100.0],
                radius: 30_000.0,
                step: 200.0,
                rays: 36,
            },
            airbases: false,
            features: false,
            fine_roads: false,
            roads: false,
        }
    }

    /// All map objects of a map by id (trees too), counted per cell; ids
    /// from `first` (see [`OBJECT_IDS_MARGIN`]), or with 0 from the margin
    /// below the lowest map object that features jobs before it in the same
    /// mission found.
    pub fn objects(theatre: &str, first: u64, out_dir: &Path) -> ExportSpec {
        let stem = format!("{theatre}_objects");
        ExportSpec {
            theatre: theatre.to_owned(),
            name: format!("{theatre} map objects"),
            out: out_path(out_dir, &stem),
            stem,
            step: OBJECT_CELL,
            area: Area::Ids {
                from: first,
                to: OBJECT_IDS_END.max(first + 1),
            },
            airbases: false,
            features: false,
            fine_roads: false,
            roads: false,
        }
    }

    /// Map features of one tile (`grid`: its corners as a point grid; the
    /// export searches its cells).
    pub fn features(theatre: &str, grid: GridSpec, out_dir: &Path) -> ExportSpec {
        let place = format!("x{} z{}", km(grid.x0), km(grid.z0));
        let stem = format!("{theatre}_features_{}", place.replace(' ', "_"));
        ExportSpec {
            theatre: theatre.to_owned(),
            name: format!("{theatre} features {place}"),
            out: out_path(out_dir, &stem),
            stem,
            step: grid.step,
            area: Area::Grid(grid),
            airbases: false,
            features: true,
            fine_roads: true,
            roads: true,
        }
    }

    /// One tile.
    pub fn tile(theatre: &str, grid: GridSpec, out_dir: &Path) -> ExportSpec {
        let label = step_label(grid.step);
        let place = format!("x{} z{}", km(grid.x0), km(grid.z0));
        let stem = format!("{theatre}_{label}_{}", place.replace(' ', "_"));
        ExportSpec {
            theatre: theatre.to_owned(),
            name: format!("{theatre} {label} {place}"),
            out: out_path(out_dir, &stem),
            stem,
            step: grid.step,
            area: Area::Grid(grid),
            airbases: false,
            features: false,
            fine_roads: false,
            roads: false,
        }
    }

    /// Expected run time in seconds, if known (not for a discovering overview).
    pub fn estimated_seconds(&self) -> Option<f64> {
        match &self.area {
            // Without roads mostly water: every 100 m, then at 10 m along it.
            Area::Grid(g) if self.features && !self.roads => {
                let cells = |n: usize| (n - 1) as f64 * g.step / 100.0;
                Some(2.0 * cells(g.nx) * cells(g.nz) / SAMPLES_PER_SECOND)
            }
            Area::Grid(g) if self.features => {
                Some((g.nx - 1) as f64 * (g.nz - 1) as f64 * SECONDS_PER_FEATURE_CELL)
            }
            Area::Grid(g) => Some(g.points() as f64 / SAMPLES_PER_SECOND),
            Area::Ids { from, to } => Some((to - from) as f64 * SECONDS_PER_OBJECT_ID),
            Area::Geo { .. } => Some(5.0),
            Area::Visibility {
                observers,
                targets,
                radius,
                step,
                rays,
                ..
            } => Some(
                observers.len() as f64
                    * *rays as f64
                    * (radius / step)
                    * targets.len() as f64
                    * 2e-4,
            ),
            Area::Discover { .. } => None,
        }
    }

    /// The settings of this export, as one entry of the script's `jobs`.
    fn job_table(&self) -> Table {
        let mut t = Table::default();
        t.insert("out", Value::Str(self.out.clone()));
        t.insert("theatre", Value::Str(self.theatre.clone()));
        t.insert("name", Value::Str(self.name.clone()));
        t.insert("step", Value::number(self.step));
        t.insert("airbases", Value::Bool(self.airbases));
        match &self.area {
            Area::Discover {
                step,
                range,
                margin,
            } => {
                let mut d = Table::default();
                d.insert("step", Value::number(*step));
                d.insert("min", Value::number(-range));
                d.insert("max", Value::number(*range));
                d.insert("margin", Value::number(*margin));
                t.insert("discover", Value::Table(d));
            }
            Area::Geo { grid, ll_step } => {
                t.insert("geo", Value::Bool(true));
                t.insert("x0", Value::number(grid.x0));
                t.insert("z0", Value::number(grid.z0));
                t.insert("nx", Value::Int(grid.nx as i64));
                t.insert("nz", Value::Int(grid.nz as i64));
                t.insert("ll_step", Value::number(*ll_step));
            }
            Area::Visibility {
                observers,
                eye,
                targets,
                radius,
                step,
                rays,
            } => {
                t.insert("visibility", Value::Bool(true));
                let points = observers.iter().map(|[x, z]| {
                    let mut p = Table::default();
                    p.insert("x", Value::number(*x));
                    p.insert("z", Value::number(*z));
                    Value::Table(p)
                });
                t.insert("observers", Value::Table(Table::from_sequence(points)));
                t.insert("eye", Value::number(*eye));
                t.insert(
                    "targets",
                    Value::Table(Table::from_sequence(
                        targets.iter().map(|h| Value::number(*h)),
                    )),
                );
                t.insert("radius", Value::number(*radius));
                t.insert("ray_step", Value::number(*step));
                t.insert("rays", Value::Int(*rays as i64));
            }
            Area::Ids { from, to } => {
                t.insert("objects", Value::Bool(true));
                t.insert("ids_from", Value::Int(*from as i64));
                t.insert("ids_to", Value::Int(*to as i64));
                t.insert("ids_margin", Value::Int(OBJECT_IDS_MARGIN as i64));
            }
            Area::Grid(g) => {
                // Features: cells between the grid points.
                let cells = usize::from(self.features);
                t.insert("x0", Value::number(g.x0));
                t.insert("z0", Value::number(g.z0));
                t.insert("nx", Value::Int((g.nx - cells) as i64));
                t.insert("nz", Value::Int((g.nz - cells) as i64));
            }
        }
        if self.features {
            t.insert("features", Value::Bool(true));
            t.insert("fine_roads", Value::Bool(self.fine_roads));
            t.insert("roads", Value::Bool(self.roads));
        }
        t
    }

    /// The mission script of a mission with only this export.
    pub fn script(&self) -> String {
        ExportMission::single(self.clone()).script()
    }

    /// A mission with only this export.
    pub fn mission(&self) -> Result<Miz> {
        ExportMission::single(self.clone()).mission()
    }
}

/// An export mission: one or more exports, run one after another.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportMission {
    pub theatre: String,
    /// Shown in DCS.
    pub name: String,
    /// File name of the mission without extension.
    pub stem: String,
    pub jobs: Vec<ExportSpec>,
}

impl ExportMission {
    pub fn single(spec: ExportSpec) -> ExportMission {
        ExportMission {
            theatre: spec.theatre.clone(),
            name: spec.name.clone(),
            stem: spec.stem.clone(),
            jobs: vec![spec],
        }
    }

    /// All tiles of a map in one mission.
    pub fn all_tiles(theatre: &str, tiles: &[GridSpec], out_dir: &Path) -> ExportMission {
        let step = tiles.first().map(|t| t.step).unwrap_or(0.0);
        let label = step_label(step);
        ExportMission {
            theatre: theatre.to_owned(),
            name: format!("{theatre} {label} all {} tiles", tiles.len()),
            stem: format!("{theatre}_{label}_all"),
            jobs: tiles
                .iter()
                .map(|g| ExportSpec::tile(theatre, *g, out_dir))
                .collect(),
        }
    }

    /// Map features of all these tiles in one mission.
    pub fn all_features(theatre: &str, tiles: &[GridSpec], out_dir: &Path) -> ExportMission {
        ExportMission {
            theatre: theatre.to_owned(),
            name: format!("{theatre} features all {} tiles", tiles.len()),
            stem: format!("{theatre}_features_all"),
            jobs: tiles
                .iter()
                .map(|g| ExportSpec::features(theatre, *g, out_dir))
                .collect(),
        }
    }

    /// Everything of a map after its overview, in one mission: DCS's
    /// latitude/longitude conversion (with `geo`), the height tiles, the map
    /// features, and (with `objects`) all map objects by id, starting from
    /// the features found (so only with feature tiles).
    pub fn everything(
        theatre: &str,
        overview: &GridSpec,
        height_tiles: &[GridSpec],
        feature_tiles: &[GridSpec],
        geo: bool,
        objects: bool,
        out_dir: &Path,
    ) -> ExportMission {
        let mut jobs = Vec::new();
        if geo {
            jobs.push(ExportSpec::geo(theatre, overview, out_dir));
        }
        jobs.extend(
            height_tiles
                .iter()
                .map(|g| ExportSpec::tile(theatre, *g, out_dir)),
        );
        jobs.extend(
            feature_tiles
                .iter()
                .map(|g| ExportSpec::features(theatre, *g, out_dir)),
        );
        if objects && !feature_tiles.is_empty() {
            jobs.push(ExportSpec::objects(theatre, 0, out_dir));
        }
        ExportMission {
            theatre: theatre.to_owned(),
            name: format!("{theatre} everything"),
            stem: format!("{theatre}_everything"),
            jobs,
        }
    }

    /// Expected run time in seconds, if known (not with a discovering overview).
    pub fn estimated_seconds(&self) -> Option<f64> {
        self.jobs.iter().map(ExportSpec::estimated_seconds).sum()
    }

    /// The mission script with its settings.
    pub fn script(&self) -> String {
        let mut t = Table::default();
        t.insert("name", Value::Str(self.name.clone()));
        t.insert("budget", Value::Int(20_000));
        t.insert(
            "jobs",
            Value::Table(Table::from_sequence(
                self.jobs
                    .iter()
                    .map(|j| Value::Table(j.job_table()))
                    .collect::<Vec<_>>(),
            )),
        );
        format!(
            "-- Generated by dcsm (dcsm terrain missions).\nDCSM = {}\n\n{SCRIPT}",
            dcs_lua::write_value(&Value::Table(t))
        )
    }

    /// The export mission.
    pub fn mission(&self) -> Result<Miz> {
        let grids: Vec<GridSpec> = self
            .jobs
            .iter()
            .filter_map(|j| match &j.area {
                Area::Grid(g) => Some(*g),
                Area::Discover { .. }
                | Area::Ids { .. }
                | Area::Geo { .. }
                | Area::Visibility { .. } => None,
            })
            .collect();
        let (cx, cz) = if grids.is_empty() {
            (0.0, 0.0)
        } else {
            let x0 = grids.iter().map(|g| g.x0).fold(f64::INFINITY, f64::min);
            let x1 = grids
                .iter()
                .map(|g| g.x1())
                .fold(f64::NEG_INFINITY, f64::max);
            let z0 = grids.iter().map(|g| g.z0).fold(f64::INFINITY, f64::min);
            let z1 = grids
                .iter()
                .map(|g| g.z1())
                .fold(f64::NEG_INFINITY, f64::max);
            ((x0 + x1) / 2.0, (z0 + z1) / 2.0)
        };
        let time = match self.estimated_seconds() {
            Some(s) if s < 90.0 => format!("about {} seconds", (s / 10.0).ceil() * 10.0),
            Some(s) => format!("about {} minutes", (s / 60.0).ceil()),
            None => "about 1 to 3 minutes".to_owned(),
        };
        let features = self.jobs.iter().any(|j| j.features);
        let what = match (self.jobs.as_slice(), grids.as_slice()) {
            ([job], _) if matches!(job.area, Area::Geo { .. }) => {
                "how DCS converts map coordinates to latitude and longitude and back (to \
                 place open map data such as forests)"
                    .to_owned()
            }
            ([job], _) if matches!(job.area, Area::Visibility { .. }) => {
                "DCS's own line of sight from a few points, to check the editor's line of sight \
                 view against it"
                    .to_owned()
            }
            ([job], _) if matches!(job.area, Area::Ids { .. }) => {
                "all map objects of the map by their ids (trees, shrubs, buildings, poles, ...), \
                 counted per 100 m cell (for the forest layer)"
                    .to_owned()
            }
            (_, [g]) if features => format!(
                "the map objects (buildings, bridges, ...) and the roads and railways in the \
                 area outlined on the map ({} x {} km)",
                (g.x1() - g.x0) / 1000.0,
                (g.z1() - g.z0) / 1000.0
            ),
            (_, gs) if features => format!(
                "the map objects (buildings, bridges, ...) and the roads and railways in the {} \
                 tiles outlined on the map, one after another (each tile is written as soon as \
                 it is finished, so you can also stop early and import the finished ones)",
                gs.len()
            ),
            ([job], _) if matches!(job.area, Area::Discover { .. }) => {
                "the land area of the map at 1 km, and the airfields (runways, parking)".to_owned()
            }
            (_, [g]) => format!(
                "heights and surface types every {} m in the area outlined on the map ({} x {} km)",
                g.step,
                (g.x1() - g.x0) / 1000.0,
                (g.z1() - g.z0) / 1000.0
            ),
            (_, gs) => format!(
                "heights and surface types every {} m in the {} tiles outlined on the map, one \
                 after another (each tile is written as soon as it is finished, so you can \
                 also stop early and import the finished ones)",
                gs.first().map(|g| g.step).unwrap_or_default(),
                gs.len()
            ),
        };
        let description = format!(
            "dcsm terrain export: samples {what}.\n\nStart the mission and wait for the \
             'Done' message ({time}), then quit and run: dcsm terrain import\n\n\
             Needs file access for mission scripts: in <DCS install>/Scripts/MissionScripting.lua \
             comment out the line sanitizeModule('io')."
        );

        let mission_text = format!(
            r#"mission = {{
    coalition = {{
        blue = {{ bullseye = {{ x = {cx}, y = {cz} }}, country = {{}}, name = "blue", nav_points = {{}} }},
        neutrals = {{ bullseye = {{ x = {cx}, y = {cz} }}, country = {{}}, name = "neutrals", nav_points = {{}} }},
        red = {{ bullseye = {{ x = {cx}, y = {cz} }}, country = {{}}, name = "red", nav_points = {{}} }},
    }},
    coalitions = {{ blue = {{ 2 }}, neutrals = {{}}, red = {{ 0 }} }},
    currentKey = 10,
    date = {{ Day = 21, Month = 6, Year = 2020 }},
    descriptionBlueTask = "DictKey_descriptionBlueTask_3",
    descriptionNeutralsTask = "",
    descriptionRedTask = "DictKey_descriptionRedTask_4",
    descriptionText = "DictKey_descriptionText_2",
    drawings = {{ layers = {{
        {{ name = "Red", objects = {{}}, visible = true }},
        {{ name = "Blue", objects = {{}}, visible = true }},
        {{ name = "Neutral", objects = {{}}, visible = true }},
        {{ name = "Common", objects = {{}}, visible = true }},
        {{ name = "Author", objects = {{}}, visible = true }},
    }} }},
    failures = {{}},
    forcedOptions = {{}},
    goals = {{}},
    groundControl = {{
        isPilotControlVehicles = false,
        passwords = {{ artillery_commander = {{}}, forward_observer = {{}}, instructor = {{}}, observer = {{}} }},
        roles = {{
            artillery_commander = {{ blue = 0, name = "ARTILLERY CMD", neutrals = 0, red = 0 }},
            forward_observer = {{ blue = 0, name = "JTAC", neutrals = 0, red = 0 }},
            instructor = {{ blue = 0, name = "INSTRUCTOR", neutrals = 0, red = 0 }},
            observer = {{ blue = 0, name = "OBSERVER", neutrals = 0, red = 0 }},
        }},
    }},
    map = {{ centerX = {cx}, centerY = {cz}, zoom = 1000000 }},
    maxDictId = 4,
    pictureFileNameB = {{}},
    pictureFileNameN = {{}},
    pictureFileNameR = {{}},
    requiredModules = {{}},
    result = {{
        blue = {{ actions = {{}}, conditions = {{}}, func = {{}} }},
        offline = {{ actions = {{}}, conditions = {{}}, func = {{}} }},
        red = {{ actions = {{}}, conditions = {{}}, func = {{}} }},
        total = 0,
    }},
    sortie = "DictKey_sortie_1",
    start_time = 43200,
    theatre = "{theatre}",
    trig = {{
        actions = {{}}, conditions = {{}}, custom = {{}}, customStartup = {{}},
        events = {{}}, flag = {{}}, func = {{}}, funcStartup = {{}},
    }},
    triggers = {{ zones = {{}} }},
    trigrules = {{}},
    version = 23,
    weather = {{
        atmosphere_type = 0,
        clouds = {{ base = 3000, density = 0, iprecptns = 0, thickness = 200 }},
        cyclones = {{}},
        dust_density = 0,
        enable_dust = false,
        enable_fog = false,
        fog = {{ thickness = 0, visibility = 0 }},
        groundTurbulence = 0,
        halo = {{ preset = "off" }},
        modifiedTime = false,
        name = "Summer, clean sky",
        qnh = 760,
        season = {{ temperature = 20 }},
        visibility = {{ distance = 80000 }},
        wind = {{
            at2000 = {{ dir = 0, speed = 0 }},
            at8000 = {{ dir = 0, speed = 0 }},
            atGround = {{ dir = 0, speed = 0 }},
        }},
    }},
}}"#,
            theatre = self.theatre,
        );
        let mut mission = dcs_lua::parse_chunk(&mission_text)
            .map_err(|e| invalid(format!("mission template: {e}")))?;
        let table = mission[0].1.as_table_mut().expect("mission is a table");
        table.insert("initScript", Value::Str(self.script()));
        if !grids.is_empty() {
            let common = table
                .get_mut("drawings")
                .and_then(Value::as_table_mut)
                .and_then(|d| d.get_mut("layers"))
                .and_then(Value::as_table_mut)
                .and_then(|l| l.get_mut(4))
                .and_then(Value::as_table_mut)
                .and_then(|l| l.get_mut("objects"))
                .and_then(Value::as_table_mut)
                .expect("template has the Common layer");
            for (i, (g, job)) in grids.iter().zip(&self.jobs).enumerate() {
                common.insert(i as i64 + 1, area_outline(g, &job.name));
            }
        }

        let dictionary = dcs_lua::parse_chunk(&format!(
            "dictionary = {{ DictKey_sortie_1 = {}, DictKey_descriptionText_2 = {}, \
             DictKey_descriptionBlueTask_3 = \"\", DictKey_descriptionRedTask_4 = \"\" }}",
            lua_string(&format!("dcsm terrain: {}", self.name)),
            lua_string(&description),
        ))
        .map_err(|e| invalid(format!("dictionary: {e}")))?;
        let map_resource = dcs_lua::parse_chunk("mapResource = {}").expect("valid Lua");
        let warehouses = dcs_lua::parse_chunk("warehouses = { airports = {}, warehouses = {} }")
            .expect("valid Lua");

        let mut miz = Miz::new();
        miz.set_entry("theatre", self.theatre.as_bytes().to_vec());
        miz.set_lua("mission", &mission);
        miz.set_lua("l10n/DEFAULT/dictionary", &dictionary);
        miz.set_lua("l10n/DEFAULT/mapResource", &map_resource);
        miz.set_lua("warehouses", &warehouses);
        Ok(miz)
    }
}

fn lua_string(s: &str) -> String {
    dcs_lua::write_value(&Value::Str(s.to_owned()))
}

/// A red rectangle around the sampled area, on the F10 map.
fn area_outline(g: &GridSpec, name: &str) -> Value {
    let (w, h) = (g.x1() - g.x0, g.z1() - g.z0);
    let point = |x: f64, y: f64| {
        let mut p = Table::default();
        p.insert("x", Value::number(x));
        p.insert("y", Value::number(y));
        Value::Table(p)
    };
    let mut o = Table::default();
    o.insert("colorString", Value::Str("0xff0000ff".into()));
    o.insert("fillColorString", Value::Str("0xff000020".into()));
    o.insert("layerName", Value::Str("Common".into()));
    o.insert("mapX", Value::number(g.x0));
    o.insert("mapY", Value::number(g.z0));
    o.insert("name", Value::Str(name.to_owned()));
    o.insert(
        "points",
        // As the DCS editor writes free polygons: the first point (the
        // anchor at mapX/mapY) twice, the other corners, and the first point
        // again to close it (DCS draws the points as given and does not close
        // the outline itself).
        Value::Table(Table::from_sequence(vec![
            point(0.0, 0.0),
            point(0.0, 0.0),
            point(w, 0.0),
            point(w, h),
            point(0.0, h),
            point(0.0, 0.0),
        ])),
    );
    o.insert("polygonMode", Value::Str("free".into()));
    o.insert("primitiveType", Value::Str("Polygon".into()));
    o.insert("style", Value::Str("solid".into()));
    o.insert("thickness", Value::Int(16));
    o.insert("visible", Value::Bool(true));
    Value::Table(o)
}

/// Tiles of `size` metres at `step` covering the land in `overview`, aligned
/// to multiples of the tile size (see [`tile_size`] for a default). A tile is planned if an overview sample in it (edges at its
/// far side excluded) is modelled ground: not water, and not DCS's filler
/// outside the map ([`Grid::filler_height`]). Neighbouring tiles share their
/// edge samples.
pub fn plan_tiles(overview: &Grid, step: f64, size: f64) -> Vec<GridSpec> {
    let n = (size / step).round() as usize + 1;
    let ov = &overview.spec;
    let filler = overview.filler_height();
    let first_x = (ov.x0 / size).floor() as i64;
    let last_x = (ov.x1() / size).floor() as i64;
    let first_z = (ov.z0 / size).floor() as i64;
    let last_z = (ov.z1() / size).floor() as i64;
    let mut tiles = Vec::new();
    for tx in first_x..=last_x {
        for tz in first_z..=last_z {
            let (x0, z0) = (tx as f64 * size, tz as f64 * size);
            let has_land = (0..ov.nx).any(|i| {
                let x = ov.x0 + i as f64 * ov.step;
                x >= x0
                    && x < x0 + size
                    && (0..ov.nz).any(|j| {
                        let z = ov.z0 + j as f64 * ov.step;
                        z >= z0 && z < z0 + size && overview.is_modelled_ground(i, j, filler)
                    })
            });
            if has_land {
                tiles.push(GridSpec {
                    x0,
                    z0,
                    step,
                    nx: n,
                    nz: n,
                });
            }
        }
    }
    tiles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_jobs_search_cells() {
        let g = GridSpec {
            x0: -50_000.0,
            z0: 450_000.0,
            step: FEATURE_STEP,
            nx: 51,
            nz: 51,
        };
        let spec = ExportSpec::features("Caucasus", g, Path::new("C:/out"));
        assert_eq!(spec.stem, "Caucasus_features_x-50_z+450");
        let t = spec.job_table();
        assert_eq!(t.get("features").and_then(Value::as_bool), Some(true));
        assert_eq!(t.get("nx").and_then(Value::as_i64), Some(50));
        assert_eq!(
            spec.estimated_seconds(),
            Some(2500.0 * SECONDS_PER_FEATURE_CELL)
        );
        let script = spec.script();
        let settings = &script[..script.find("-- dcsm terrain export").unwrap()];
        assert!(
            settings.contains("features") && settings.contains("true"),
            "{settings}"
        );
        // Height tiles keep their points.
        let tile = ExportSpec::tile("Caucasus", g, Path::new("C:/out")).job_table();
        assert_eq!(tile.get("nx").and_then(Value::as_i64), Some(51));
        assert!(tile.get("features").is_none());
    }

    #[test]
    fn tile_sizes_keep_missions_short() {
        assert_eq!(tile_size(250.0), 500_000.0);
        assert_eq!(tile_size(100.0), 400_000.0);
        assert_eq!(tile_size(50.0), 200_000.0);
        assert_eq!(tile_size(25.0), 100_000.0);
        assert_eq!(tile_size(10.0), 40_000.0);
    }

    #[test]
    fn tiles_only_where_there_is_land() {
        // Overview 0..400 km x 0..400 km at 100 km; land only at (300 km, 100 km).
        let spec = GridSpec {
            x0: 0.0,
            z0: 0.0,
            step: 100_000.0,
            nx: 5,
            nz: 5,
        };
        let mut surface = vec![3u8; 25];
        surface[3 * 5 + 1] = 1;
        let ov = Grid {
            spec,
            heights: vec![0.0; 25],
            surface,
        };
        let tiles = plan_tiles(&ov, 50.0, tile_size(50.0));
        // 200 km tiles: the land point belongs to x = 200..400, z = 0..200 only.
        assert_eq!(tiles.len(), 1);
        assert_eq!(
            tiles[0],
            GridSpec {
                x0: 200_000.0,
                z0: 0.0,
                step: 50.0,
                nx: 4001,
                nz: 4001
            }
        );
    }

    #[test]
    fn filler_ground_outside_the_map_gets_no_tiles() {
        // 20 x 20 samples at 50 km: all ground; filler at 5 m except one
        // modelled sample at (700 km, 300 km).
        let spec = GridSpec {
            x0: 0.0,
            z0: 0.0,
            step: 50_000.0,
            nx: 20,
            nz: 20,
        };
        let mut heights = vec![5.0f32; 400];
        heights[14 * 20 + 6] = 812.5;
        let ov = Grid {
            spec,
            heights,
            surface: vec![1; 400],
        };
        assert_eq!(ov.filler_height(), Some(5.0));
        let tiles = plan_tiles(&ov, 50.0, tile_size(50.0));
        assert_eq!(tiles.len(), 1);
        assert_eq!((tiles[0].x0, tiles[0].z0), (600_000.0, 200_000.0));
    }

    #[test]
    fn mission_contains_script_and_settings() {
        let spec = ExportSpec::tile(
            "Caucasus",
            GridSpec {
                x0: -300_000.0,
                z0: 600_000.0,
                step: 100.0,
                nx: 2001,
                nz: 2001,
            },
            Path::new("C:/Users/x/Saved Games/DCS/dcsm-terrain"),
        );
        assert_eq!(spec.name, "Caucasus 100m x-300 z+600");
        assert_eq!(spec.stem, "Caucasus_100m_x-300_z+600");
        assert_eq!(
            spec.out,
            "C:/Users/x/Saved Games/DCS/dcsm-terrain/Caucasus_100m_x-300_z+600.txt"
        );
        let miz = spec.mission().unwrap();
        assert_eq!(miz.theatre(), Some("Caucasus"));
        let mission = miz.parse_lua("mission").unwrap();
        let m = mission[0].1.as_table().unwrap();
        let script = m.get("initScript").and_then(Value::as_str).unwrap();
        assert!(script.starts_with("-- Generated by dcsm"));
        assert!(script.contains("land.getHeight"));
        // The settings table is plain Lua data.
        let start = script.find("DCSM = ").unwrap() + "DCSM = ".len();
        let end = script[start..].find("\n\n").unwrap() + start;
        let settings = &script[start..end];
        let settings = dcs_lua::parse_value(settings).unwrap();
        let s = settings
            .as_table()
            .and_then(|t| t.get("jobs")?.as_table()?.get(1)?.as_table())
            .unwrap();
        assert_eq!(s.get("nx").and_then(Value::as_i64), Some(2001));
        assert_eq!(s.get("x0").and_then(Value::as_f64), Some(-300_000.0));
        assert!(miz.parse_lua("l10n/DEFAULT/dictionary").is_ok());
        let outline = m
            .get("drawings")
            .and_then(|d| {
                d.as_table()?
                    .get("layers")?
                    .as_table()?
                    .get(4)?
                    .as_table()?
                    .get("objects")
            })
            .and_then(|o| o.as_table()?.get(1)?.as_table()?.get("points"))
            .and_then(Value::as_table)
            .unwrap();
        assert_eq!(
            outline.len(),
            6,
            "first point twice, three more corners, first point again"
        );
    }

    #[test]
    fn all_tiles_in_one_mission() {
        let tiles: Vec<GridSpec> = (0..3)
            .map(|i| GridSpec {
                x0: -400_000.0,
                z0: i as f64 * 400_000.0,
                step: 100.0,
                nx: 4001,
                nz: 4001,
            })
            .collect();
        let m = ExportMission::all_tiles("Caucasus", &tiles, Path::new("C:/out"));
        assert_eq!(m.name, "Caucasus 100m all 3 tiles");
        assert_eq!(m.stem, "Caucasus_100m_all");
        assert_eq!(m.jobs[2].out, "C:/out/Caucasus_100m_x-400_z+800.txt");
        let seconds = m.estimated_seconds().unwrap();
        assert!((seconds - 3.0 * 4001.0 * 4001.0 / SAMPLES_PER_SECOND).abs() < 1e-6);

        let miz = m.mission().unwrap();
        let mission = miz.parse_lua("mission").unwrap();
        let t = mission[0].1.as_table().unwrap();
        let script = t.get("initScript").and_then(Value::as_str).unwrap();
        let start = script.find("DCSM = ").unwrap() + "DCSM = ".len();
        let end = script[start..].find("\n\n").unwrap() + start;
        let settings = dcs_lua::parse_value(&script[start..end]).unwrap();
        let jobs = settings
            .as_table()
            .unwrap()
            .get("jobs")
            .and_then(Value::as_table)
            .unwrap();
        assert_eq!(jobs.len(), 3);
        let outlines = t
            .get("drawings")
            .and_then(|d| {
                d.as_table()?
                    .get("layers")?
                    .as_table()?
                    .get(4)?
                    .as_table()?
                    .get("objects")
            })
            .and_then(Value::as_table)
            .unwrap();
        assert_eq!(outlines.len(), 3, "one outline per tile");
    }

    #[test]
    fn overview_discovers_the_map() {
        let spec = ExportSpec::overview("Syria", Path::new("/tmp/out"));
        assert!(spec.airbases);
        assert!(matches!(spec.area, Area::Discover { .. }));
        let script = spec.script();
        assert!(script.contains("discover"), "{}", &script[..300]);
        spec.mission().unwrap();
    }
}

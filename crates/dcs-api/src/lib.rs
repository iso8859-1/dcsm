//! The mission editing API: what the dcsm editor and the MCP server
//! (`dcsm mcp`) do with a mission.
//!
//! [`AppState`] holds the open mission ([`doc::Document`]) and the caches
//! (terrain, unit catalog). Each operation is a function taking the state:
//! reads return plain data views, edits (`move_group`, `undo`, `redo`,
//! `save`) return the changed groups. Positions are map metres: east is DCS
//! `z` (mission `y`), north is DCS `x`. Terrain images:
//! [`tile_response`] for a path
//! `/<theatre>/<west>/<south>/<east>/<north>/<width>/<height>`.

pub mod attack;
pub mod catalog;
pub mod doc;
pub mod drawings;
pub mod exports;
pub mod git;
pub mod loadout;
pub mod options;
pub mod orbit;
pub mod radio;
pub mod render;
pub mod roads;
pub mod view3d;
pub mod zones;

pub use dcs_repo::triggers;
pub use drawings::{
    At, DrawingOp, DrawingsView, IconView, drawing_file, drawing_icons, edit_drawings,
    mission_drawings,
};
pub use exports::{
    ExportMissionView, ExportsView, export_mission, exports_status, import_exports, set_hook,
};

pub use view3d::{View3d, open_3d};
pub use zones::{ZoneOp, ZoneValues, ZonesView, edit_zones, mission_zones};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use dcs_lua::{Table, Value};
use dcs_model::Category;
use dcs_repo::RepoGroup;
use dcs_terrain::Terrain;
use doc::{Document, Source};
use serde::{Deserialize, Serialize};

type OnMapRead = Box<dyn Fn(&MapReadView) + Send + Sync>;

/// Shared state: the open mission, the terrain cache, maps opened so far.
pub struct AppState {
    cache_root: Option<PathBuf>,
    terrains: Mutex<HashMap<String, Arc<Terrain>>>,
    doc: Mutex<Option<Document>>,
    /// Unit types and countries, loaded on first use.
    catalog: Mutex<Option<Arc<catalog::Catalog>>>,
    /// What the pylons of aircraft take, loaded on first use.
    weapons: Mutex<Option<Arc<loadout::Weapons>>>,
    /// The radios of the aircraft in the DCS install, loaded on first use.
    radios: Mutex<Option<Arc<radio::Definitions>>>,
    /// Map objects, roads and railways per map, loaded on first use.
    features: Mutex<HashMap<String, Arc<MapFeatures>>>,
    /// Forest per map (land cover and DCS's single trees), loaded on first use.
    forests: Mutex<HashMap<String, Arc<Forest>>>,
    /// Road and railway surfaces per map, opened on first use.
    roads: Mutex<HashMap<String, Option<Arc<dcs_terrain::roads::RoadMap>>>>,
    /// Built-up density per map (from the map objects), made on first use.
    towns: Mutex<HashMap<String, Arc<dcs_terrain::objects::Density>>>,
    /// Latitude/longitude conversion per map, loaded on first use.
    geos: Mutex<HashMap<String, Option<Arc<dcs_terrain::geo::Geo>>>>,
    /// The last import's repository and what it changed, to take it back.
    last_import: Mutex<Option<(PathBuf, dcs_git::ImportUndo)>>,
    /// A map is being read from the DCS install.
    reading: AtomicBool,
    /// How far that is, or how the last one ended.
    map_read: Mutex<Option<MapReadView>>,
    on_map_read: OnceLock<OnMapRead>,
    /// The map shown in 3D, read from the DCS install.
    live: Mutex<Option<Arc<view3d::Live>>>,
}

/// What the forest overlay draws.
#[derive(Default)]
pub struct Forest {
    /// `cover` is the map's own.
    pub own: bool,
    /// DCS's single trees per 100 m cell (map objects).
    pub trees: dcs_terrain::objects::Density,
    /// Tree cover: the map's own forests if read (`dcsm terrain read`), else
    /// from ESA WorldCover.
    pub cover: Option<dcs_terrain::landcover::LandCover>,
}

/// Buildings: types whose footprint is at least this many square metres
/// (smaller ones are poles, signs, vehicles, ...).
const MIN_BUILDING_AREA: f32 = 30.0;
/// Built-up density: footprint area per 100 m cell, spread over the 3 x 3
/// cells around it, so that a town is one area rather than its houses.
const TOWN_CELL: f64 = 100.0;

/// A map's features with the bounds of each line, for area queries.
pub struct MapFeatures {
    features: dcs_terrain::features::Features,
    /// Per line: min x, min z, max x, max z.
    bounds: Vec<[f64; 4]>,
    /// The roads as a network, made when first needed.
    network: OnceLock<dcs_terrain::routes::Network>,
}

impl AppState {
    pub fn new(cache_root: Option<PathBuf>) -> AppState {
        AppState {
            cache_root,
            terrains: Mutex::new(HashMap::new()),
            doc: Mutex::new(None),
            catalog: Mutex::new(None),
            weapons: Mutex::new(None),
            radios: Mutex::new(None),
            features: Mutex::new(HashMap::new()),
            forests: Mutex::new(HashMap::new()),
            roads: Mutex::new(HashMap::new()),
            towns: Mutex::new(HashMap::new()),
            geos: Mutex::new(HashMap::new()),
            last_import: Mutex::new(None),
            reading: AtomicBool::new(false),
            map_read: Mutex::new(None),
            on_map_read: OnceLock::new(),
            live: Mutex::new(None),
        }
    }

    /// Calls `f` whenever reading a map gets on or ends, whoever started it.
    /// Only the first one set is used.
    pub fn on_map_read(&self, f: impl Fn(&MapReadView) + Send + Sync + 'static) {
        let _ = self.on_map_read.set(Box::new(f));
    }

    /// Forgets what is loaded of a map: its cache changed.
    fn forget_map(&self, theatre: &str) {
        fn drop_from<T>(m: &Mutex<HashMap<String, T>>, theatre: &str) {
            m.lock().unwrap_or_else(|e| e.into_inner()).remove(theatre);
        }
        drop_from(&self.terrains, theatre);
        drop_from(&self.features, theatre);
        drop_from(&self.forests, theatre);
        drop_from(&self.roads, theatre);
        // After the features, which it is made from.
        drop_from(&self.towns, theatre);
    }

    /// Forgets all map data and unit types: they changed in the cache.
    fn forget_all(&self) {
        fn clear<T>(m: &Mutex<HashMap<String, T>>) {
            m.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        clear(&self.terrains);
        clear(&self.features);
        clear(&self.forests);
        clear(&self.roads);
        clear(&self.towns);
        clear(&self.geos);
        *self.catalog.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.weapons.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Ok(c) = self.catalog() {
            let mut doc = self.doc.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(doc) = &mut *doc {
                doc.set_catalog(c);
            }
        }
    }

    /// A map's conversion to latitude/longitude, if it was exported.
    pub fn geo(&self, theatre: &str) -> Result<Option<Arc<dcs_terrain::geo::Geo>>, String> {
        let mut geos = self.geos.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(g) = geos.get(theatre) {
            return Ok(g.clone());
        }
        let g = match &self.cache_root {
            Some(root) => dcs_terrain::cache::Cache::new(root)
                .geo(theatre)
                .map_err(|e| e.to_string())?
                .map(Arc::new),
            None => None,
        };
        geos.insert(theatre.to_owned(), g.clone());
        Ok(g)
    }

    /// Built-up density: the share of the ground covered by buildings
    /// around each 100 m cell.
    pub fn towns(&self, theatre: &str) -> Result<Arc<dcs_terrain::objects::Density>, String> {
        // Locked until it is there: made once, and not from data that
        // `forget_map` dropped meanwhile.
        let mut all = self.towns.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = all.get(theatre) {
            return Ok(t.clone());
        }
        let f = self.features(theatre)?;
        let area: Vec<Option<f32>> = f
            .features
            .types
            .iter()
            .map(|t| {
                let a = t.footprint().map(|[x0, z0, x1, z1]| (x1 - x0) * (z1 - z0));
                a.filter(|&a| a >= MIN_BUILDING_AREA && !t.is_bridge())
            })
            .collect();
        let mut cells: HashMap<(i32, i32), f32> = HashMap::new();
        let cell_area = (TOWN_CELL * TOWN_CELL * 9.0) as f32;
        for o in &f.features.objects {
            let Some(a) = area[o.kind] else { continue };
            let (i, j) = (
                (o.x / TOWN_CELL).floor() as i32,
                (o.z / TOWN_CELL).floor() as i32,
            );
            for di in -1..=1 {
                for dj in -1..=1 {
                    *cells.entry((i + di, j + dj)).or_default() += a / cell_area;
                }
            }
        }
        let towns = Arc::new(dcs_terrain::objects::Density::new(TOWN_CELL, cells));
        all.insert(theatre.to_owned(), towns.clone());
        Ok(towns)
    }

    /// Road and railway surfaces, if read from the map's files.
    pub fn roads(&self, theatre: &str) -> Result<Option<Arc<dcs_terrain::roads::RoadMap>>, String> {
        let mut all = self.roads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = all.get(theatre) {
            return Ok(r.clone());
        }
        let r = match &self.cache_root {
            Some(root) => dcs_terrain::cache::Cache::new(root)
                .roads(theatre)
                .map_err(|e| e.to_string())?
                .map(Arc::new),
            None => None,
        };
        all.insert(theatre.to_owned(), r.clone());
        Ok(r)
    }

    pub fn forest(&self, theatre: &str) -> Result<Arc<Forest>, String> {
        let mut all = self.forests.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = all.get(theatre) {
            return Ok(f.clone());
        }
        let forest = match &self.cache_root {
            Some(root) => {
                let cache = dcs_terrain::cache::Cache::new(root);
                let counts = cache.objects(theatre).map_err(|e| e.to_string())?;
                let own = cache.dcs_forest(theatre).map_err(|e| e.to_string())?;
                Forest {
                    own: own.is_some(),
                    trees: counts
                        .map(|c| dcs_terrain::objects::Density::trees(&c))
                        .unwrap_or_default(),
                    cover: match own {
                        Some(own) => Some(own),
                        None => cache.landcover(theatre).map_err(|e| e.to_string())?,
                    },
                }
            }
            None => Forest::default(),
        };
        let forest = Arc::new(forest);
        all.insert(theatre.to_owned(), forest.clone());
        Ok(forest)
    }

    pub fn features(&self, theatre: &str) -> Result<Arc<MapFeatures>, String> {
        let mut all = self.features.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = all.get(theatre) {
            return Ok(f.clone());
        }
        let features = match &self.cache_root {
            Some(root) => dcs_terrain::cache::Cache::new(root)
                .features(theatre)
                .map_err(|e| e.to_string())?,
            None => Default::default(),
        };
        let bounds = features
            .lines
            .iter()
            .map(dcs_terrain::routes::bounds)
            .collect();
        let f = Arc::new(MapFeatures {
            features,
            bounds,
            network: OnceLock::new(),
        });
        all.insert(theatre.to_owned(), f.clone());
        Ok(f)
    }

    /// Unit types and countries from the cache (empty without them).
    pub fn catalog(&self) -> Result<Arc<catalog::Catalog>, String> {
        let mut c = self.catalog.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = &*c {
            return Ok(c.clone());
        }
        let loaded = match &self.cache_root {
            Some(root) => {
                let units = dcs_terrain::cache::Cache::new(root)
                    .units()
                    .map_err(|e| e.to_string())?;
                catalog::Catalog::from_table(&units)
            }
            None => catalog::Catalog::default(),
        };
        let loaded = Arc::new(loaded);
        *c = Some(loaded.clone());
        Ok(loaded)
    }

    /// What aircraft can carry: DCS's list as the hook exported it, and the
    /// loadouts found in the DCS folders.
    pub fn weapons(&self) -> Result<Arc<loadout::Weapons>, String> {
        let mut w = self.weapons.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = &*w {
            return Ok(w.clone());
        }
        let table = match &self.cache_root {
            Some(root) => dcs_terrain::cache::Cache::new(root)
                .weapons()
                .map_err(|e| e.to_string())?,
            None => Table::new(),
        };
        let dcs = dcs_terrain::read::dcs_install(None).ok();
        let saved = dcs_terrain::jobs::saved_games(None).ok();
        let mut loaded = loadout::Weapons::from_table(&table);
        loaded.presets = loadout::read_presets(dcs.as_deref(), saved.as_deref());
        let loaded = Arc::new(loaded);
        *w = Some(loaded.clone());
        Ok(loaded)
    }

    /// The radios of the aircraft in the DCS install and in mods.
    pub fn radios(&self) -> Arc<radio::Definitions> {
        let mut r = self.radios.lock().unwrap_or_else(|e| e.into_inner());
        r.get_or_insert_with(|| {
            let dcs = dcs_terrain::read::dcs_install(None).ok();
            let saved = dcs_terrain::jobs::saved_games(None).ok();
            Arc::new(radio::Definitions::read(dcs.as_deref(), saved.as_deref()))
        })
        .clone()
    }

    /// The cached terrain of a map (empty if nothing is cached).
    pub fn terrain(&self, theatre: &str) -> Result<Arc<Terrain>, String> {
        let mut terrains = self.terrains.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = terrains.get(theatre) {
            return Ok(t.clone());
        }
        let terrain = match &self.cache_root {
            Some(root) => Terrain::load(root, theatre).map_err(|e| e.to_string())?,
            None => Terrain::new(theatre, Vec::new(), Vec::new()),
        };
        let terrain = Arc::new(terrain);
        terrains.insert(theatre.to_owned(), terrain.clone());
        Ok(terrain)
    }
}

#[derive(Serialize, Debug)]
pub struct MissionView {
    pub theatre: String,
    pub groups: Vec<GroupView>,
    pub state: DocState,
}

/// Edit state of the open mission.
#[derive(Serialize, Debug)]
pub struct DocState {
    pub path: String,
    /// The mission came from a `.miz`: saving needs a folder.
    pub from_miz: bool,
    pub dirty: bool,
    pub undo: Option<String>,
    pub redo: Option<String>,
    /// Changes whenever `data/mission.lua` does (settings, triggers,
    /// drawings), to know when to read them again.
    pub mission: String,
}

/// Result of an edit: the groups it changed, and the edit state.
#[derive(Serialize, Debug)]
pub struct EditResult {
    pub groups: Vec<GroupView>,
    /// Files that no longer hold a group (the old file of a renamed group).
    pub removed: Vec<String>,
    pub state: DocState,
}

#[derive(Serialize, Debug)]
pub struct GroupView {
    /// DCS's id of the group, what triggers and scripts use.
    pub id: i64,
    pub name: String,
    pub side: String,
    pub country: String,
    pub category: String,
    /// Repository file of the group.
    pub file: String,
    pub units: Vec<UnitView>,
    pub route: Vec<WaypointView>,
    /// Why the group cannot be moved, if it cannot.
    pub locked: Option<String>,
    pub hidden: bool,
    pub late_activation: bool,
    pub uncontrolled: bool,
    /// Radio frequency in MHz and modulation (0 AM, 1 FM), for aircraft.
    pub frequency: Option<f64>,
    pub modulation: Option<i64>,
    /// Main task, e.g. `CAP`.
    pub task: Option<String>,
    /// The task DCS gives groups for it is missing: a CAP flight, for
    /// example, does not look for targets.
    pub task_incomplete: bool,
    /// Type of the first waypoint: how the group starts.
    pub start: Option<String>,
    /// The airfield it starts at.
    pub airbase: Option<i64>,
}

#[derive(Serialize, Debug)]
pub struct WaypointView {
    pub east: f64,
    pub north: f64,
    pub name: Option<String>,
    /// Waypoint type, e.g. `Turning Point`, `TakeOffParking`, `Land`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub alt: Option<f64>,
    /// At an airfield, FARP or ship: cannot be moved yet.
    pub linked: bool,
    /// The airfield it is at.
    pub airbase: Option<i64>,
    pub alt_type: Option<String>,
    /// Metres per second.
    pub speed: Option<f64>,
    pub action: Option<String>,
    /// ROE, alarm state, formation, ... set here.
    pub options: Vec<options::WaypointOption>,
    pub orbit: Option<orbit::OrbitView>,
    pub attacks: Vec<attack::AttackView>,
    /// Names of its other tasks, e.g. `Escort` (changed in the DCS editor).
    pub other_tasks: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct UnitView {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub east: f64,
    pub north: f64,
    /// Degrees, clockwise from north.
    pub heading: f64,
    pub skill: Option<String>,
    pub alt: Option<f64>,
    /// Parking spot number and stand name, when parked.
    pub parking: Option<i64>,
    pub parking_id: Option<String>,
    /// Aircraft: fuel, countermeasures and weapons.
    pub payload: Option<loadout::Payload>,
}

#[derive(Serialize, Debug)]
pub struct TerrainView {
    pub theatre: String,
    pub grids: Vec<GridView>,
    pub airbases: Vec<AirbaseView>,
    /// Aircraft sizes by type (from the dcsm hook; the same for all maps).
    pub aircraft: HashMap<String, SizeView>,
    /// The forests are the map's own, not from ESA WorldCover (whose credit
    /// must be shown).
    pub own_forest: bool,
}

#[derive(Serialize, Debug)]
pub struct SizeView {
    /// Wing span or rotor diameter, length and height, in metres.
    pub span: Option<f64>,
    pub length: Option<f64>,
    pub height: Option<f64>,
}

/// Aircraft sizes from the cache's `aircraft` table.
pub fn aircraft_sizes(t: &Table) -> HashMap<String, SizeView> {
    t.iter()
        .filter_map(|(k, v)| {
            let name = match k {
                dcs_lua::Key::Str(s) => s.clone(),
                _ => return None,
            };
            let a = v.as_table()?;
            let n = |key: &str| a.get(key).and_then(Value::as_f64);
            Some((
                name,
                SizeView {
                    span: n("span"),
                    length: n("length"),
                    height: n("height"),
                },
            ))
        })
        .collect()
}

#[derive(Serialize, Debug)]
pub struct GridView {
    pub step: f64,
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

#[derive(Serialize, Debug)]
pub struct AirbaseView {
    pub id: i64,
    pub name: String,
    /// 0 airfield, 1 helipad, 2 ship (DCS `Airbase.Category`).
    pub category: i64,
    pub east: f64,
    pub north: f64,
    pub height: f64,
    pub runways: Vec<RunwayView>,
    /// Centre lines of the taxiways, east and north.
    pub taxiways: Vec<Vec<[f64; 2]>>,
    /// Parking stands with names (from the map's files or the dcsm hook).
    pub parking: Vec<StandView>,
}

#[derive(Serialize, Debug)]
pub struct StandView {
    /// Spot number (a unit's `parking`).
    pub index: i64,
    /// Stand name (a unit's `parking_id`).
    pub name: String,
    pub east: f64,
    pub north: f64,
    pub height: f64,
    pub width: f64,
    pub length: f64,
    pub shelter: bool,
    pub helicopters: bool,
    pub airplanes: bool,
}

#[derive(Serialize, Debug)]
pub struct RunwayView {
    pub name: String,
    pub east: f64,
    pub north: f64,
    /// Degrees, clockwise from north.
    pub heading: f64,
    pub length: f64,
    pub width: f64,
}

#[derive(Serialize, Debug)]
pub struct HeightView {
    pub height: f64,
    pub surface: String,
    /// Spacing of the grid the value comes from.
    pub step: f64,
}

fn flag(t: &Table, key: &str) -> bool {
    t.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn group_view(g: &RepoGroup) -> GroupView {
    let x = &g.group.extra;
    GroupView {
        id: g.group.group_id,
        name: g.group.name.clone(),
        side: g.side.clone(),
        country: g.country.clone(),
        category: g.category.key().to_owned(),
        file: g.path.clone(),
        units: g
            .group
            .units
            .iter()
            .map(|u| UnitView {
                id: u.unit_id,
                name: u.name.clone(),
                type_name: u.type_name.clone(),
                east: u.y,
                north: u.x,
                heading: u.heading.unwrap_or(0.0).to_degrees().rem_euclid(360.0),
                skill: u.skill.clone(),
                alt: u.alt,
                parking: doc::parking_of(u),
                parking_id: u
                    .extra
                    .get("parking_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                payload: loadout::payload_of(g.category, u),
            })
            .collect(),
        route: g
            .group
            .route
            .iter()
            .flat_map(|r| &r.points)
            .map(|p| {
                let (options, other_tasks) = options::at_waypoint(g.category, p);
                WaypointView {
                    east: p.y,
                    north: p.x,
                    name: p.name.clone(),
                    kind: p.kind.clone(),
                    alt: p.alt,
                    linked: doc::waypoint_linked(p),
                    airbase: p.extra.get("airdromeId").and_then(Value::as_i64),
                    alt_type: p.alt_type.clone(),
                    speed: p.speed,
                    action: p.action.clone(),
                    options,
                    orbit: orbit::at_waypoint(p),
                    attacks: attack::at_waypoint(
                        g.category,
                        x.get("task").and_then(Value::as_str),
                        p,
                    ),
                    other_tasks,
                }
            })
            .collect(),
        locked: doc::locked(&g.group),
        hidden: flag(x, "hidden"),
        late_activation: flag(x, "lateActivation"),
        uncontrolled: flag(x, "uncontrolled"),
        frequency: x.get("frequency").and_then(Value::as_f64),
        modulation: x.get("modulation").and_then(Value::as_i64),
        task: x.get("task").and_then(Value::as_str).map(str::to_owned),
        task_incomplete: matches!(g.category, Category::Plane | Category::Helicopter)
            && g.group.route.as_ref().is_some_and(|r| {
                !attack::has_role(x.get("task").and_then(Value::as_str), &r.points)
            }),
        airbase: doc::airfield_of(&g.group),
        start: g
            .group
            .route
            .as_ref()
            .and_then(|r| r.points.first())
            .and_then(|p| p.kind.clone()),
    }
}

pub fn doc_state(doc: &Document) -> DocState {
    let (path, from_miz) = match &doc.source {
        Source::Repo(p) => (p, false),
        Source::Miz(p) => (p, true),
    };
    DocState {
        path: path.display().to_string(),
        from_miz,
        dirty: doc.dirty(),
        undo: doc.undo_label().map(str::to_owned),
        redo: doc.redo_label().map(str::to_owned),
        mission: {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            doc.repo().get("data/mission.lua").hash(&mut h);
            format!("{:016x}", h.finish())
        },
    }
}

pub fn mission_view(doc: &Document) -> MissionView {
    MissionView {
        theatre: doc.theatre.clone(),
        groups: doc.groups().map(group_view).collect(),
        state: doc_state(doc),
    }
}

/// The open mission, as it is now (after edits by others, e.g. over MCP).
pub fn current_mission(state: &AppState) -> Result<Option<MissionView>, String> {
    let doc = state.doc.lock().unwrap_or_else(|e| e.into_inner());
    Ok(doc.as_ref().map(mission_view))
}

fn edit_result(doc: &Document, files: &[String]) -> EditResult {
    let mut files = files.to_vec();
    files.sort();
    files.dedup();
    EditResult {
        groups: files
            .iter()
            .filter_map(|f| doc.group(f))
            .map(group_view)
            .collect(),
        removed: files
            .iter()
            .filter(|f| doc.group(f).is_none())
            .cloned()
            .collect(),
        state: doc_state(doc),
    }
}

fn num(t: &Table, key: &str) -> f64 {
    t.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn text(t: &Table, key: &str) -> String {
    match t.get(key) {
        Some(Value::Str(s)) => s.clone(),
        Some(v) => v.as_f64().map(|n| n.to_string()).unwrap_or_default(),
        None => String::new(),
    }
}

/// Grids and airfields of a map.
pub fn terrain_view(terrain: &Terrain) -> TerrainView {
    let grids = terrain
        .specs()
        .iter()
        .map(|s| GridView {
            step: s.step,
            west: s.z0,
            south: s.x0,
            east: s.z1(),
            north: s.x1(),
        })
        .collect();
    let airbases = terrain
        .airbases
        .iter()
        .filter_map(Value::as_table)
        .map(|a| AirbaseView {
            id: a.get("id").and_then(Value::as_i64).unwrap_or(-1),
            parking: a
                .get("parking")
                .and_then(Value::as_table)
                .map(|p| {
                    p.sequence()
                        .filter_map(Value::as_table)
                        .filter(|s| s.get("name").is_some())
                        .map(|s| StandView {
                            index: s.get("index").and_then(Value::as_i64).unwrap_or(-1),
                            name: text(s, "name"),
                            east: num(s, "z"),
                            north: num(s, "x"),
                            height: num(s, "y"),
                            width: num(s, "width"),
                            length: num(s, "length"),
                            shelter: flag(s, "shelter"),
                            helicopters: flag(s, "helicopters"),
                            airplanes: flag(s, "airplanes"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            name: text(a, "name"),
            category: a.get("category").and_then(Value::as_i64).unwrap_or(0),
            east: num(a, "z"),
            north: num(a, "x"),
            height: num(a, "y"),
            taxiways: a
                .get("taxiways")
                .and_then(Value::as_table)
                .map(|t| {
                    t.sequence()
                        .filter_map(Value::as_table)
                        .map(|line| {
                            let v: Vec<f64> = line.sequence().filter_map(Value::as_f64).collect();
                            v.chunks_exact(2).map(|p| [p[1], p[0]]).collect()
                        })
                        .collect()
                })
                .unwrap_or_default(),
            runways: a
                .get("runways")
                .and_then(Value::as_table)
                .map(|r| {
                    r.sequence()
                        .filter_map(Value::as_table)
                        .map(|r| RunwayView {
                            name: text(r, "name"),
                            east: num(r, "z"),
                            north: num(r, "x"),
                            // DCS gives the course counter-clockwise.
                            heading: (-num(r, "course")).to_degrees().rem_euclid(360.0),
                            length: num(r, "length"),
                            width: num(r, "width"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect();
    TerrainView {
        theatre: terrain.theatre.clone(),
        grids,
        airbases,
        aircraft: HashMap::new(),
        own_forest: false,
    }
}

/// Maps with cached terrain.
pub fn theatres(state: &AppState) -> Result<Vec<String>, String> {
    match &state.cache_root {
        Some(root) => dcs_terrain::cache::Cache::new(root)
            .theatres()
            .map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

/// Opens a mission, replacing the open one (the UI asks about unsaved changes).
pub fn open_mission(state: &AppState, path: String) -> Result<MissionView, String> {
    let mut doc = Document::open(Path::new(&path))?;
    if let Ok(c) = state.catalog() {
        doc.set_catalog(c);
    }
    let view = mission_view(&doc);
    *state.doc.lock().unwrap_or_else(|e| e.into_inner()) = Some(doc);
    Ok(view)
}

/// Bullseyes (blue, red) of new missions where the DCS editor's are known; on
/// other maps they are in the middle of the airfields.
const BULLSEYES: [(&str, [[f64; 2]; 2]); 2] = [
    ("Caucasus", [[-291_014.0, 617_414.0], [11_557.0, 371_700.0]]),
    ("Syria", [[-379_712.0, -111_473.0], [-130_663.0, 111_865.0]]),
];

/// Makes a new, empty mission on map `theatre` in the new folder `name` in
/// `folder`, puts it under git (nothing is committed) and opens it.
pub fn new_mission(
    state: &AppState,
    name: String,
    folder: String,
    theatre: String,
) -> Result<MissionView, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("the mission needs a name".to_owned());
    }
    if dcs_repo::sanitize(name) != name {
        return Err(format!(
            "\"{name}\" cannot be a folder name: leave out < > : \" / \\ | ? * and dots at the \
             start or end"
        ));
    }
    let folder = Path::new(&folder);
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let root = folder.join(name);
    if root.exists() && !std::fs::read_dir(&root).is_ok_and(|mut d| d.next().is_none()) {
        return Err(format!("{} exists already", root.display()));
    }
    let terrain = state.terrain(&theatre)?;
    // Airfields only: the DCS editor gives FARPs and ships none.
    let fields: Vec<(i64, [f64; 2])> = terrain
        .airbases
        .iter()
        .filter_map(Value::as_table)
        .filter(|a| a.get("category").and_then(Value::as_i64) == Some(0))
        .filter_map(|a| {
            let num = |k| a.get(k).and_then(Value::as_f64);
            Some((a.get("id")?.as_i64()?, [num("x")?, num("z")?]))
        })
        .collect();
    if fields.is_empty() {
        return Err(format!(
            "the airfields of {theatre} are not known yet, and without them parked aircraft \
             would not appear in DCS: read the map first (\"Read map\" in the editor, or \
             dcsm terrain read {theatre})"
        ));
    }
    let n = fields.len() as f64;
    let middle = [0, 1].map(|i| (fields.iter().map(|f| f.1[i]).sum::<f64>() / n).round());
    let bullseye = BULLSEYES
        .iter()
        .find(|b| b.0 == theatre)
        .map_or([middle, middle], |b| b.1);
    let airfields: Vec<i64> = fields.iter().map(|f| f.0).collect();
    let countries: Vec<i64> = state.catalog()?.countries.iter().map(|c| c.id).collect();
    let repo = dcs_repo::new_mission(&dcs_repo::NewMission {
        name,
        theatre: &theatre,
        airfields: &airfields,
        countries: &countries,
        bullseye,
    })
    .map_err(|e| e.to_string())?;

    // git first: without it, nothing else is written.
    let created = !root.exists();
    std::fs::create_dir_all(&root).map_err(|e| format!("creating {}: {e}", root.display()))?;
    let made = git::init(&root).and_then(|()| repo.save(&root).map_err(|e| e.to_string()));
    if let Err(e) = made {
        // The folder was new or empty: everything in it is from here.
        let _ = std::fs::remove_dir_all(&root);
        if !created {
            let _ = std::fs::create_dir(&root);
        }
        return Err(e);
    }
    open_mission(state, root.to_string_lossy().into_owned())
}

/// Runs `f` on the open mission.
pub fn with_doc<T>(
    state: &AppState,
    f: impl FnOnce(&mut Document) -> Result<T, String>,
) -> Result<T, String> {
    let mut doc = state.doc.lock().unwrap_or_else(|e| e.into_inner());
    f(doc.as_mut().ok_or("no mission is open")?)
}

pub fn move_group(
    state: &AppState,
    file: String,
    east: f64,
    north: f64,
    whole_route: bool,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let file = doc.move_group(&file, east, north, whole_route)?;
        Ok(edit_result(doc, &[file]))
    })
}

pub fn move_waypoint(
    state: &AppState,
    file: String,
    index: usize,
    east: f64,
    north: f64,
) -> Result<EditResult, String> {
    let (east, north) = keep_on_road(state, &file, index, east, north)?;
    with_doc(state, |doc| {
        let file = doc.move_waypoint(&file, index, east, north)?;
        Ok(edit_result(doc, &[file]))
    })
}

/// Where a ground group's waypoint put at (`east`, `north`) goes: on the
/// nearest road if waypoint `like` is On Road (as in DCS's editor), else
/// there.
fn keep_on_road(
    state: &AppState,
    file: &str,
    like: usize,
    east: f64,
    north: f64,
) -> Result<(f64, f64), String> {
    let theatre = with_doc(state, |doc| {
        let g = doc.group(file).filter(|g| g.category == Category::Vehicle);
        let route = g.and_then(|g| g.group.route.as_ref());
        let p = route.and_then(|r| r.points.get(like));
        let on = p.is_some_and(|p| p.action.as_deref() == Some("On Road"));
        Ok(on.then(|| doc.theatre.clone()))
    })?;
    // Without a road near, or a map read, it stays where it was put.
    let any = roads::RoadFilter::Any;
    Ok(theatre
        .and_then(|t| roads::nearest_road(state, &t, east, north, any).ok())
        .map_or((east, north), |p| (p.east, p.north)))
}

/// Metres between the vehicles of a column.
const COLUMN_SPACING: f64 = 20.0;

/// Sets how a ground group moves from waypoint `index` on. On Road puts the
/// waypoint on the nearest road, or the vehicles in a column there if it is
/// the first one.
pub fn set_movement(
    state: &AppState,
    file: String,
    index: usize,
    action: String,
) -> Result<EditResult, String> {
    let (theatre, route, heading, count) = with_doc(state, |doc| {
        let g = doc.group(&file).ok_or_else(|| format!("no group {file}"))?;
        let points = g.group.route.iter().flat_map(|r| &r.points);
        let route: Vec<_> = points.map(|p| (p.y, p.x, p.action.clone())).collect();
        let heading = g.group.units.first().and_then(|u| u.heading);
        let heading = heading.unwrap_or(0.0).to_degrees();
        Ok((doc.theatre.clone(), route, heading, g.group.units.len()))
    })?;
    let (east, north, old) = route.get(index).ok_or(format!("no waypoint {index}"))?;
    let (mut to, mut units) = (None, None);
    if action == "On Road" && old.as_deref() != Some("On Road") {
        let at = (*east, *north);
        if index == 0 {
            let next = route.get(1).map(|p| (p.0, p.1));
            let c = roads::column(state, &theatre, at, next, heading, count, COLUMN_SPACING)?;
            units = Some(c.units);
        } else {
            let p = roads::nearest_road(state, &theatre, at.0, at.1, roads::RoadFilter::Any)?;
            to = Some((p.east, p.north));
        }
    }
    with_doc(state, |doc| {
        let files = doc.set_movement(&file, index, &action, to, units.as_deref())?;
        Ok(edit_result(doc, &files))
    })
}

/// Airfield `id`, or without one the nearest that suits the group (planes
/// need a runway).
fn airfield(
    state: &AppState,
    theatre: &str,
    id: Option<i64>,
    category: Category,
    (east, north): (f64, f64),
) -> Result<doc::Airfield, String> {
    let t = terrain_info(state, theatre.to_owned())?;
    let suits = |b: &&AirbaseView| {
        b.category == 0 && (category == Category::Helicopter || !b.runways.is_empty())
    };
    let far = |b: &AirbaseView| (b.east - east).hypot(b.north - north);
    let mut all = t.airbases.iter().filter(suits);
    let b = match id {
        Some(id) => all
            .find(|b| b.id == id)
            .ok_or("that is no airfield these aircraft can use")?,
        None => all
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .ok_or("no airfields known for this map: read it with Read map")?,
    };
    Ok(doc::Airfield {
        id: b.id,
        east: b.east,
        north: b.north,
        height: b.height,
    })
}

/// Makes a waypoint of an aircraft group a turning point, one to fly over,
/// or a landing at `airbase` (none: the nearest airfield).
pub fn set_waypoint_type(
    state: &AppState,
    file: String,
    index: usize,
    kind: doc::WaypointKind,
    airbase: Option<i64>,
) -> Result<EditResult, String> {
    let mut field = None;
    if kind == doc::WaypointKind::Landing {
        let (theatre, category, at) = with_doc(state, |doc| {
            let g = doc.group(&file).ok_or_else(|| format!("no group {file}"))?;
            let p = g.group.route.as_ref().and_then(|r| r.points.get(index));
            let p = p.ok_or(format!("no waypoint {index}"))?;
            Ok((doc.theatre.clone(), g.category, (p.y, p.x)))
        })?;
        field = Some(airfield(state, &theatre, airbase, category, at)?);
    }
    with_doc(state, |doc| {
        let file = doc.set_waypoint_type(&file, index, kind, field.as_ref())?;
        Ok(edit_result(doc, &[file]))
    })
}

pub fn insert_waypoint(
    state: &AppState,
    file: String,
    index: usize,
    east: f64,
    north: f64,
) -> Result<EditResult, String> {
    // It takes over the movement of the one before.
    let (east, north) = keep_on_road(state, &file, index.max(1) - 1, east, north)?;
    with_doc(state, |doc| {
        let file = doc.insert_waypoint(&file, index, east, north)?;
        Ok(edit_result(doc, &[file]))
    })
}

pub fn delete_waypoint(state: &AppState, file: String, index: usize) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let file = doc.delete_waypoint(&file, index)?;
        Ok(edit_result(doc, &[file]))
    })
}

pub fn set_group_props(
    state: &AppState,
    file: String,
    props: doc::GroupProps,
) -> Result<EditResult, String> {
    if let Some(task) = &props.task {
        let can = attack_options(state, file.clone())?.main_tasks;
        if !can.is_empty() && !can.contains(task) {
            return Err(format!(
                "the aircraft cannot have main task {task}; it can: {}",
                can.join(", ")
            ));
        }
    }
    let radios = match props.frequency.is_some() || props.modulation.is_some() {
        true => state.radios(),
        false => Arc::default(),
    };
    with_doc(state, |doc| {
        let files = doc.set_group_props_with(&file, &props, &radios)?;
        Ok(edit_result(doc, &files))
    })
}

pub fn set_unit_props(
    state: &AppState,
    file: String,
    index: usize,
    props: doc::UnitProps,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.set_unit_props(&file, index, &props)?;
        Ok(edit_result(doc, &files))
    })
}

pub fn set_waypoint_props(
    state: &AppState,
    file: String,
    index: usize,
    props: doc::WaypointProps,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.set_waypoint_props(&file, index, &props)?;
        Ok(edit_result(doc, &files))
    })
}

/// The waypoint options groups of a category (`plane`, `vehicle`, ...) have.
pub fn waypoint_options(category: &str) -> Result<Vec<options::OptionInfo>, String> {
    dcs_model::Category::from_key(category)
        .map(options::available)
        .ok_or_else(|| format!("unknown category {category}"))
}

/// Sets a waypoint option, or removes it (no value).
pub fn set_waypoint_option(
    state: &AppState,
    file: String,
    index: usize,
    key: String,
    value: Option<options::OptionValue>,
    entry: Option<usize>,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let file = doc.set_waypoint_option(&file, index, &key, value.as_ref(), entry)?;
        Ok(edit_result(doc, &[file]))
    })
}

/// What can be chosen for the attacks of a group, and its main tasks.
pub fn attack_options(state: &AppState, file: String) -> Result<attack::AttackOptions, String> {
    let (category, task, type_name) = with_doc(state, |doc| {
        let g = doc.group(&file).ok_or_else(|| format!("no group {file}"))?;
        let task = g.group.extra.get("task").and_then(Value::as_str);
        let unit = g.group.units.first().map(|u| u.type_name.clone());
        Ok((g.category, task.map(str::to_owned), unit))
    })?;
    let known = type_name.and_then(|t| type_info(state, &t).ok());
    let tasks = known.map(|i| i.tasks).unwrap_or_default();
    Ok(attack::options(category, task.as_deref(), tasks))
}

/// Adds an attack to a waypoint (no `entry`), changes the one at `entry` of
/// its task list, or removes that (no `attack`).
pub fn set_attack(
    state: &AppState,
    file: String,
    index: usize,
    entry: Option<usize>,
    attack: Option<attack::Attack>,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let file = doc.set_attack(&file, index, entry, attack.as_ref())?;
        Ok(edit_result(doc, &[file]))
    })
}

/// Sets a waypoint's orbit, or removes it (none).
pub fn set_orbit(
    state: &AppState,
    file: String,
    index: usize,
    orbit: Option<orbit::Orbit>,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let file = doc.set_orbit(&file, index, orbit.as_ref())?;
        Ok(edit_result(doc, &[file]))
    })
}

/// What an aircraft type can carry, and its ready-made loadouts.
pub fn loadout_options(
    state: &AppState,
    type_name: String,
) -> Result<loadout::LoadoutOptions, String> {
    Ok(state.weapons()?.options(&type_name))
}

/// Weights of a unit with its loadout; `None` if the type is not known.
pub fn loadout_weight(
    state: &AppState,
    file: String,
    index: usize,
) -> Result<Option<loadout::Weight>, String> {
    let weapons = state.weapons()?;
    with_doc(state, |doc| {
        let unit = doc.group(&file).and_then(|g| g.group.units.get(index));
        Ok(weapons.weight(unit.ok_or("no such unit")?))
    })
}

/// Changes the payload of some units of a group (none given: all).
pub fn set_payload(
    state: &AppState,
    file: String,
    units: Vec<usize>,
    change: loadout::PayloadChange,
) -> Result<EditResult, String> {
    let weapons = state.weapons()?;
    with_doc(state, |doc| {
        let files = doc.set_payload(&file, &units, &change, &weapons)?;
        Ok(edit_result(doc, &files))
    })
}

/// The radio channels of a player's aircraft.
pub fn radio_channels(
    state: &AppState,
    file: String,
    index: usize,
) -> Result<radio::Radios, String> {
    let radios = state.radios();
    with_doc(state, |doc| doc.radio_channels(&file, index, &radios))
}

/// Changes radio channels of some units of a group (none given: all players
/// of one type).
pub fn set_radio(
    state: &AppState,
    file: String,
    units: Vec<usize>,
    change: radio::RadioChange,
) -> Result<EditResult, String> {
    let radios = state.radios();
    with_doc(state, |doc| {
        let files = doc.set_radio(&file, &units, &change, &radios)?;
        Ok(edit_result(doc, &files))
    })
}

/// How a group starts. On the runway of `airbase`, or without one of the
/// airfield it is at or the nearest.
pub fn set_start(
    state: &AppState,
    file: String,
    start: doc::Start,
    airbase: Option<i64>,
) -> Result<EditResult, String> {
    // Terrain height at the start, for ground starts and minimum altitudes.
    let (theatre, at, category, here) = with_doc(state, |doc| {
        let g = doc.group(&file).ok_or("no such group")?;
        let p = g.group.route.as_ref().and_then(|r| r.points.first());
        let here = doc::airfield_of(&g.group);
        Ok((doc.theatre.clone(), p.map(|p| (p.x, p.y)), g.category, here))
    })?;
    let mut field = None;
    if start == doc::Start::Runway {
        let (x, y) = at.ok_or("it has no route")?;
        field = Some(airfield(
            state,
            &theatre,
            airbase.or(here),
            category,
            (y, x),
        )?);
    }
    let ground = match at {
        Some((x, y)) => state
            .terrain(&theatre)
            .ok()
            .and_then(|t| t.height(x, y).ok().flatten()),
        None => None,
    };
    with_doc(state, |doc| {
        let files = doc.set_start(&file, start, ground, field.as_ref())?;
        Ok(edit_result(doc, &files))
    })
}

/// A country of the open mission.
#[derive(Serialize, Debug)]
pub struct CountryView {
    pub side: String,
    pub name: String,
    /// Listed in the mission already (it has or had groups).
    pub used: bool,
}

/// Countries new groups can use, by side: those the mission lists, then the
/// side's other countries (from its coalition ids and the unit catalog).
pub fn mission_countries(state: &AppState) -> Result<Vec<CountryView>, String> {
    let c = state.catalog()?;
    with_doc(state, |doc| {
        let mut out: Vec<CountryView> = doc
            .countries()
            .into_iter()
            .map(|(side, name)| CountryView {
                side,
                name,
                used: true,
            })
            .collect();
        let mut others: Vec<CountryView> = doc
            .coalition_ids()
            .into_iter()
            .filter_map(|(side, id)| {
                let country = c.countries.iter().find(|k| k.id == id)?;
                let listed = out.iter().any(|o| o.side == side && o.name == country.name);
                (!listed).then(|| CountryView {
                    side,
                    name: country.name.clone(),
                    used: false,
                })
            })
            .collect();
        others.sort_by(|a, b| a.name.cmp(&b.name));
        out.extend(others);
        Ok(out)
    })
}

/// Unit types of a category (`plane`, `helicopter`, `vehicle`, `ship`) that
/// `country` has (all of the category if the country is not known), by
/// display name.
pub fn unit_types(
    state: &AppState,
    country: String,
    category: String,
) -> Result<Vec<catalog::TypeInfo>, String> {
    let c = state.catalog()?;
    let mut list: Vec<catalog::TypeInfo> = c
        .types
        .values()
        .filter(|t| t.category == category)
        .filter(|t| c.has(&country, &t.type_name) != Some(false))
        .cloned()
        .collect();
    list.sort_by_key(|t| t.name.to_lowercase());
    Ok(list)
}

pub fn type_info(state: &AppState, type_name: &str) -> Result<catalog::TypeInfo, String> {
    let c = state.catalog()?;
    if c.is_empty() {
        return Err("no unit types known: DCS must export them (DCS exports menu: install the dcsm hook, then make, fly and import an overview mission)".to_owned());
    }
    c.types
        .get(type_name)
        .cloned()
        .ok_or_else(|| format!("unknown unit type {type_name}"))
}

pub fn set_unit_type(
    state: &AppState,
    file: String,
    index: usize,
    type_name: String,
) -> Result<EditResult, String> {
    let info = type_info(state, &type_name)?;
    let c = state.catalog()?;
    with_doc(state, |doc| {
        let country = doc
            .group(&file)
            .map(|g| g.country.clone())
            .unwrap_or_default();
        let files = doc.set_unit_type(&file, index, &info, c.has(&country, &type_name))?;
        Ok(edit_result(doc, &files))
    })
}

/// A parking stand for a new group: airfield and stand.
#[derive(serde::Deserialize)]
pub struct StandArg {
    pub airbase: i64,
    pub stand: doc::Stand,
}

pub fn new_group(
    state: &AppState,
    side: String,
    country: String,
    type_name: String,
    east: f64,
    north: f64,
    parking: Option<StandArg>,
) -> Result<EditResult, String> {
    let info = type_info(state, &type_name)?;
    let c = state.catalog()?;
    if c.has(&country, &type_name) == Some(false) {
        return Err(format!(
            "{country} does not have {} (DCS would leave it out)",
            info.name
        ));
    }
    let theatre = with_doc(state, |doc| Ok(doc.theatre.clone()))?;
    let ground = state
        .terrain(&theatre)
        .ok()
        .and_then(|t| t.height(north, east).ok().flatten());
    with_doc(state, |doc| {
        let parking = parking.map(|p| (p.airbase, p.stand));
        let id = c.countries.iter().find(|k| k.name == country).map(|k| k.id);
        let files = doc.new_group(&side, &country, &info, north, east, ground, parking, id)?;
        Ok(edit_result(doc, &files))
    })
}

pub fn set_parking(
    state: &AppState,
    file: String,
    airbase: i64,
    stands: Vec<doc::Stand>,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.set_parking(&file, airbase, &stands)?;
        Ok(edit_result(doc, &files))
    })
}

/// Parking for a new or added unit: airfield and one stand per unit.
#[derive(serde::Deserialize)]
pub struct ParkingArg {
    pub airbase: i64,
    pub stands: Vec<doc::Stand>,
}

pub fn duplicate_group(
    state: &AppState,
    file: String,
    east: f64,
    north: f64,
    parking: Option<ParkingArg>,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let parking = parking.map(|p| (p.airbase, p.stands));
        let files = doc.duplicate_group(&file, east, north, parking)?;
        Ok(edit_result(doc, &files))
    })
}

pub fn delete_group(state: &AppState, file: String) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.delete_group(&file)?;
        Ok(edit_result(doc, &files))
    })
}

pub fn add_unit(
    state: &AppState,
    file: String,
    parking: Option<ParkingArg>,
    type_name: Option<String>,
) -> Result<EditResult, String> {
    let typed = match &type_name {
        Some(t) => Some((type_info(state, t)?, state.catalog()?)),
        None => None,
    };
    with_doc(state, |doc| {
        let country = doc
            .group(&file)
            .map(|g| g.country.clone())
            .unwrap_or_default();
        let of_type = typed
            .as_ref()
            .map(|(info, c)| (info, c.has(&country, &info.type_name)));
        let files = doc.add_unit(&file, parking.map(|p| (p.airbase, p.stands)), of_type)?;
        Ok(edit_result(doc, &files))
    })
}

/// Moves one unit of a group on its own.
pub fn move_unit(
    state: &AppState,
    file: String,
    index: usize,
    east: f64,
    north: f64,
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.move_unit(&file, index, east, north)?;
        Ok(edit_result(doc, &files))
    })
}

/// Puts all units of a ground group somewhere, as one edit: per unit east,
/// north and heading in degrees. The group and its first waypoint go to the
/// first unit.
pub fn place_units(
    state: &AppState,
    file: String,
    units: &[(f64, f64, f64)],
) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.place_units(&file, units)?;
        Ok(edit_result(doc, &files))
    })
}

/// The module (mod) each unit type of one comes from, for finding a mod's
/// units; empty without module data.
pub fn unit_modules(state: &AppState) -> Result<HashMap<String, String>, String> {
    let c = state.catalog()?;
    Ok(c.types
        .values()
        .filter_map(|t| Some((t.type_name.clone(), t.required.clone()?)))
        .collect())
}

pub fn remove_unit(state: &AppState, file: String, index: usize) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.remove_unit(&file, index)?;
        Ok(edit_result(doc, &files))
    })
}

pub fn undo(state: &AppState) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.undo();
        Ok(edit_result(doc, &files))
    })
}

pub fn redo(state: &AppState) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        let files = doc.redo();
        Ok(edit_result(doc, &files))
    })
}

/// The mission repository folder (none for a mission from a `.miz`).
pub fn repo_root(state: &AppState) -> Result<PathBuf, String> {
    with_doc(state, |doc| match &doc.source {
        Source::Repo(root) => Ok(root.clone()),
        Source::Miz(_) => Err("save the mission as a repository first".to_owned()),
    })
}

pub fn git_status(state: &AppState) -> Result<git::GitStatus, String> {
    Ok(git::status(&repo_root(state)?))
}

pub fn git_init(state: &AppState) -> Result<git::GitStatus, String> {
    let root = repo_root(state)?;
    git::init(&root)?;
    Ok(git::status(&root))
}

/// Saves unsaved changes, then commits the repository folder.
pub fn git_commit(
    state: &AppState,
    message: String,
) -> Result<(EditResult, git::GitStatus), String> {
    let root = repo_root(state)?;
    let result = with_doc(state, |doc| {
        if doc.dirty() {
            doc.save(None)?;
        }
        Ok(edit_result(doc, &[]))
    })?;
    git::commit(&root, &message)?;
    Ok((result, git::status(&root)))
}

/// Saves the mission; `to` is the folder for a mission from a `.miz`.
pub fn save(state: &AppState, to: Option<String>) -> Result<EditResult, String> {
    with_doc(state, |doc| {
        doc.save(to.as_deref().map(Path::new))?;
        Ok(edit_result(doc, &[]))
    })
}

/// Result of building a `.miz`.
#[derive(Serialize, Debug)]
pub struct BuildView {
    pub path: String,
    /// Warnings of the build, and a note if a later import of this `.miz`
    /// is not protected against reverting newer changes.
    pub warnings: Vec<String>,
    /// When the `.miz` was written (ms since 1970): a later time means it
    /// was saved again, e.g. in the DCS mission editor.
    pub modified: Option<u64>,
}

/// When a file was last written, in ms since 1970; None if it does not exist.
pub fn file_modified(path: String) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64)
}

/// Result of importing a `.miz` into the open mission's repository.
#[derive(Serialize, Debug)]
pub struct ImportView {
    /// `plain` (not under git: the files were replaced), `applied` (the
    /// changes are in the files, not committed) or `unchanged`.
    pub outcome: String,
    /// What happened, for the user.
    pub message: String,
    /// Files the import changed.
    pub changed: Vec<String>,
    /// Files changed both in the DCS editor and here: to resolve by hand.
    pub conflicts: Vec<String>,
    /// [`undo_import`] can take it back.
    pub can_undo: bool,
    /// The mission after the import; None if it cannot be opened (conflict
    /// markers): it is closed then.
    pub mission: Option<MissionView>,
}

/// Imports a `.miz` into a mission repository, as `dcsm import` does: in a
/// git repository as a commit on top of the commit the `.miz` was built
/// from, merged into the current branch (see [`dcs_git::import`]).
pub fn import_file(
    root: &Path,
    miz_path: &Path,
) -> Result<(dcs_git::Imported, dcs_repo::RepoFiles), String> {
    let miz =
        dcs_miz::Miz::open(miz_path).map_err(|e| format!("reading {}: {e}", miz_path.display()))?;
    let mut local = None;
    let (outcome, repo) = dcs_git::import(root, miz_path, |previous| {
        let (repo, state) = dcs_repo::import(&miz, previous)?;
        local = Some(state);
        Ok(repo)
    })
    .map_err(|e| format!("{e:#}"))?;
    if let Some(local) = local {
        local.save(root).map_err(|e| e.to_string())?;
    }
    dcs_repo::ensure_git_files(root).map_err(|e| e.to_string())?;
    Ok((outcome, repo))
}

/// Imports `miz` (saved in the DCS mission editor) into the open mission's
/// repository and reopens it. Under git, the changes made in the DCS editor
/// are merged into the files, with what changed there since the build
/// (committed or not), and left uncommitted. The mission must be saved.
pub fn import_miz(state: &AppState, miz: String) -> Result<ImportView, String> {
    let root = repo_root(state)?;
    if with_doc(state, |doc| Ok(doc.dirty()))? {
        return Err("save the mission first".to_owned());
    }
    let path = PathBuf::from(&miz);
    let (outcome, _) = import_file(&root, &path)?;
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| miz.clone());
    let mut view = ImportView {
        outcome: "plain".to_owned(),
        message: format!("Imported {file} (the mission is not under git: its files were replaced)"),
        changed: Vec::new(),
        conflicts: Vec::new(),
        can_undo: false,
        mission: None,
    };
    *state.last_import.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if let dcs_git::Imported::Applied(c) = outcome {
        let n = c.changed.len();
        view.outcome = if n == 0 { "unchanged" } else { "applied" }.to_owned();
        view.message = if n == 0 {
            format!("{file} has no changes to import")
        } else {
            let files = if n == 1 {
                "1 file".to_owned()
            } else {
                format!("{n} files")
            };
            let base = if c.from_build {
                ""
            } else {
                " It was not built here by dcsm, so it was compared with the last commit."
            };
            format!("Imported {file}: {files} changed, not committed yet (Changes tab).{base}")
        };
        if !c.conflicts.is_empty() {
            view.message = format!(
                "Imported {file}, but {} changed both in the DCS editor and here: resolve the \
                 conflicts in these files (e.g. in VS Code), then open the mission again. Or \
                 undo the import.",
                c.conflicts.join(", ")
            );
        }
        view.changed = c.changed;
        view.conflicts = c.conflicts;
        view.can_undo = n > 0;
        if n > 0 {
            *state.last_import.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((root.clone(), c.undo));
        }
    }
    match open_mission(state, root.to_string_lossy().into_owned()) {
        Ok(m) => view.mission = Some(m),
        Err(e) => {
            // Conflict markers: the mission cannot be read until resolved.
            *state.doc.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if view.conflicts.is_empty() {
                view.message = format!("{} The mission cannot be opened: {e}", view.message);
            }
        }
    }
    Ok(view)
}

/// Takes back the last import and reopens the mission.
pub fn undo_import(state: &AppState) -> Result<MissionView, String> {
    let (root, undo) = state
        .last_import
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or("there is no import to undo")?;
    let open_here = with_doc(state, |doc| {
        Ok(matches!(&doc.source, Source::Repo(r) if *r == root) && doc.dirty())
    })
    .unwrap_or(false);
    if open_here {
        return Err(
            "the mission has unsaved changes since the import: save or undo them first".to_owned(),
        );
    }
    dcs_git::undo_import(&root, &undo).map_err(|e| format!("{e:#}"))?;
    *state.last_import.lock().unwrap_or_else(|e| e.into_inner()) = None;
    open_mission(state, root.to_string_lossy().into_owned())
}

/// Discards the mission's uncommitted changes (and unsaved edits): its
/// files go back to the last commit. Reopens it.
pub fn discard_changes(state: &AppState) -> Result<MissionView, String> {
    let root = repo_root(state)?;
    dcs_git::discard_changes(&root).map_err(|e| format!("{e:#}"))?;
    open_mission(state, root.to_string_lossy().into_owned())
}

/// Builds a `.miz` from the saved repository, as `dcsm build` does, and
/// records the commit it came from (see dcs-git). With `external_scripts`
/// the `.miz` runs the scripts from the repository's `scripts/` folder.
pub fn build_miz(
    state: &AppState,
    to: String,
    external_scripts: Option<bool>,
) -> Result<BuildView, String> {
    let dirty = with_doc(state, |doc| Ok(doc.dirty()))?;
    if dirty {
        return Err("save the mission first".to_owned());
    }
    let root = repo_root(state)?;
    let repo = dcs_repo::RepoFiles::load(&root).map_err(|e| e.to_string())?;
    let local = dcs_repo::LocalState::load(&root).map_err(|e| e.to_string())?;
    let options = dcs_repo::BuildOptions {
        external_scripts: external_scripts
            .unwrap_or(false)
            .then(|| std::path::absolute(&root).map(|r| r.join("scripts")))
            .transpose()
            .map_err(|e| e.to_string())?,
    };
    let built = dcs_repo::build_with(&repo, &local, &options).map_err(|e| e.to_string())?;
    let path = PathBuf::from(&to);
    built
        .miz
        .save(&path)
        .map_err(|e| format!("writing {to}: {e}"))?;
    let mut warnings = built.warnings.clone();
    match dcs_git::record_build(&root, &path) {
        Ok(Some(note)) => warnings.push(note),
        Ok(None) => {}
        Err(e) => warnings.push(format!("could not record the build in git: {e}")),
    }
    Ok(BuildView {
        modified: file_modified(to.clone()),
        path: to,
        warnings,
    })
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScriptView {
    pub name: String,
    pub size: usize,
    /// Indexes of the trigger rules that load it.
    pub loaded_by: Vec<usize>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RuleView {
    pub index: usize,
    pub comment: String,
    /// Plain words: "mission start", "once", "on event dead", ...
    pub when: String,
    pub conditions: bool,
    pub scripts: Vec<String>,
    pub other_actions: usize,
    /// Framework key for rules dcsm manages.
    pub framework: Option<String>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FrameworkView {
    pub key: String,
    pub title: String,
    pub summary: String,
    pub homepage: String,
    /// Rule label (`MOOSE 2.9.19`) when installed.
    pub installed: Option<String>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScriptsView {
    /// The repository's scripts folder; None for a mission from a `.miz`
    /// that has not been saved as a repository yet.
    pub folder: Option<String>,
    pub scripts: Vec<ScriptView>,
    pub rules: Vec<RuleView>,
    pub rule_count: usize,
    pub frameworks: Vec<FrameworkView>,
    pub state: DocState,
}

fn rule_when(kind: &str, event: &str) -> String {
    match (kind, event) {
        (_, e) if !e.is_empty() => format!("on event {e}"),
        ("triggerStart", _) => "mission start".to_owned(),
        ("triggerOnce", _) => "once".to_owned(),
        ("triggerContinious", _) => "repeatedly".to_owned(),
        ("triggerFront", _) => "when switched on".to_owned(),
        (k, _) => k.to_owned(),
    }
}

fn scripts_view(doc: &mut Document) -> Result<ScriptsView, String> {
    doc.refresh_scripts();
    let repo = doc.repo();
    let s = dcs_repo::scripts::list(repo).map_err(|e| e.to_string())?;
    let frameworks = dcs_frameworks::installed(repo).map_err(|e| e.to_string())?;
    Ok(ScriptsView {
        folder: match &doc.source {
            Source::Repo(root) => Some(root.join("scripts").to_string_lossy().into_owned()),
            Source::Miz(_) => None,
        },
        scripts: s
            .scripts
            .iter()
            .map(|sc| ScriptView {
                size: repo
                    .get(&format!("scripts/{}", sc.name))
                    .or_else(|| repo.get(&format!("files/l10n/DEFAULT/{}", sc.name)))
                    .map_or(0, <[u8]>::len),
                name: sc.name.clone(),
                loaded_by: sc.loaded_by.clone(),
            })
            .collect(),
        rules: s
            .rules
            .iter()
            .map(|r| RuleView {
                index: r.index,
                comment: r.comment.clone(),
                when: rule_when(&r.kind, &r.event),
                conditions: r.conditions,
                scripts: r.scripts.clone(),
                other_actions: r.other_actions,
                framework: r.managed().map(str::to_owned),
            })
            .collect(),
        rule_count: s.rule_count,
        frameworks: dcs_frameworks::ALL
            .iter()
            .map(|f| FrameworkView {
                key: f.key.to_owned(),
                title: f.title.to_owned(),
                summary: f.summary.to_owned(),
                homepage: f.homepage.to_owned(),
                installed: frameworks
                    .iter()
                    .find(|(k, _)| k == f.key)
                    .map(|(_, l)| l.clone()),
            })
            .collect(),
        state: doc_state(doc),
    })
}

/// The mission's scripts, the trigger rules that load them and the frameworks.
pub fn mission_scripts(state: &AppState) -> Result<ScriptsView, String> {
    with_doc(state, scripts_view)
}

/// Downloads a framework's current release and adds it (or updates it).
pub fn add_framework(state: &AppState, key: String) -> Result<ScriptsView, String> {
    let framework = dcs_frameworks::find(&key).ok_or_else(|| format!("unknown framework {key}"))?;
    // Off the lock: the download takes seconds.
    let download = dcs_frameworks::download(framework)?;
    with_doc(state, |doc| {
        let verb = if dcs_frameworks::installed(doc.repo())
            .map_err(|e| e.to_string())?
            .iter()
            .any(|(k, _)| k == framework.key)
        {
            "Update"
        } else {
            "Add"
        };
        doc.edit_files(format!("{verb} {}", download.label), |repo| {
            dcs_frameworks::install(repo, &download).map_err(|e| e.to_string())
        })?;
        scripts_view(doc)
    })
}

/// Removes a framework: its trigger rule and its files.
pub fn remove_framework(state: &AppState, key: String) -> Result<ScriptsView, String> {
    let framework = dcs_frameworks::find(&key).ok_or_else(|| format!("unknown framework {key}"))?;
    with_doc(state, |doc| {
        doc.edit_files(format!("Remove {}", framework.title), |repo| {
            dcs_frameworks::remove(repo, framework).map_err(|e| e.to_string())
        })?;
        scripts_view(doc)
    })
}

/// Creates `scripts/<name>.lua`, loaded at mission start after all other rules.
/// The text of a script file (`scripts/<name>`).
pub fn script_text(state: &AppState, name: String) -> Result<String, String> {
    with_doc(state, |doc| {
        doc.refresh_scripts();
        let path = script_path(&name)?;
        doc.repo()
            .text(&path)
            .map(str::to_owned)
            .map_err(|_| format!("no script {name}"))
    })
}

/// Writes a script file (`scripts/<name>`), as an undoable edit. A new file
/// is not loaded by the mission until a trigger rule loads it (see
/// [`new_script`]).
pub fn set_script_text(
    state: &AppState,
    name: String,
    text: String,
) -> Result<ScriptsView, String> {
    let path = script_path(&name)?;
    with_doc(state, |doc| {
        doc.edit_files(format!("Edit {name}"), |repo| {
            repo.insert(path, text.into_bytes());
            Ok(())
        })?;
        scripts_view(doc)
    })
}

/// `scripts/<name>` for a relative path without `..`.
fn script_path(name: &str) -> Result<String, String> {
    let name = name
        .trim()
        .trim_start_matches("scripts/")
        .replace('\\', "/");
    if name.is_empty()
        || name.starts_with('/')
        || name.contains(':')
        || name
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(format!("'{name}' is not a script path in scripts/"));
    }
    Ok(format!("scripts/{name}"))
}

pub fn new_script(state: &AppState, name: String) -> Result<ScriptsView, String> {
    let name = name.trim();
    let name = if name.to_ascii_lowercase().ends_with(".lua") {
        name.to_owned()
    } else {
        format!("{name}.lua")
    };
    if name.len() <= 4 || name.contains(['/', '\\', ':', '"', '*', '?', '<', '>', '|']) {
        return Err(format!("'{name}' is not a valid file name"));
    }
    with_doc(state, |doc| {
        let text = format!(
            "-- {name}: runs at mission start (DCS trigger \"{}\").\n\
             -- Build with external scripts to run it from the repository while you edit\n\
             -- it: restart the mission in DCS to load your changes.\n\n\
             env.info(\"{name} loaded\")\n",
            &name[..name.len() - 4]
        );
        doc.edit_files(format!("New script {name}"), |repo| {
            dcs_repo::scripts::new_script(repo, &name, &text).map_err(|e| e.to_string())
        })?;
        scripts_view(doc)
    })
}

/// Removes trigger rule `index` (1-based); the script files stay.
pub fn remove_script_rule(state: &AppState, index: usize) -> Result<ScriptsView, String> {
    with_doc(state, |doc| {
        let label = dcs_repo::scripts::list(doc.repo())
            .ok()
            .and_then(|s| s.rules.into_iter().find(|r| r.index == index))
            .map_or_else(|| format!("rule {index}"), |r| r.comment);
        doc.edit_files(format!("Remove trigger {label}"), |repo| {
            dcs_repo::scripts::remove_rule(repo, index).map_err(|e| e.to_string())
        })?;
        scripts_view(doc)
    })
}

/// Opens the mission repository in VS Code (`code`), or with `file` that
/// script in it. Falls back to the file manager without VS Code.
pub fn open_in_vscode(state: &AppState, file: Option<String>) -> Result<(), String> {
    let root = repo_root(state)?;
    let mut args = vec![root.to_string_lossy().into_owned()];
    if let Some(f) = file {
        if f.contains(['/', '\\']) || f.contains("..") {
            return Err(format!("not a script name: {f}"));
        }
        args.push(root.join("scripts").join(f).to_string_lossy().into_owned());
    }
    // `code` is a .cmd script on Windows: run it through cmd, if it exists.
    let found = if cfg!(windows) {
        dcs_git::quiet("where").arg("code").output()
    } else {
        dcs_git::quiet("which").arg("code").output()
    }
    .is_ok_and(|o| o.status.success());
    let spawned = if !found {
        Err(std::io::Error::other("VS Code not found"))
    } else if cfg!(windows) {
        dcs_git::quiet("cmd")
            .args(["/C", "code"])
            .args(&args)
            .spawn()
    } else {
        dcs_git::quiet("code").args(&args).spawn()
    };
    match spawned {
        Ok(_) => Ok(()),
        Err(_) => {
            let opener = if cfg!(windows) {
                "explorer"
            } else {
                "xdg-open"
            };
            std::process::Command::new(opener)
                .arg(root.join("scripts"))
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("VS Code (code) not found, and no file manager: {e}"))
        }
    }
}

/// A Lua value as JSON: sequences as arrays, other tables as objects.
fn lua_to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Nil => serde_json::Value::Null,
        Value::Bool(b) => (*b).into(),
        Value::Int(i) => (*i).into(),
        Value::Float(f) => {
            serde_json::Number::from_f64(*f).map_or(serde_json::Value::Null, Into::into)
        }
        Value::Str(s) => s.clone().into(),
        Value::Table(t) if t.is_sequence() && !t.is_empty() => {
            serde_json::Value::Array(t.sequence().map(lua_to_json).collect())
        }
        Value::Table(t) => serde_json::Value::Object(
            t.iter()
                .map(|(k, v)| {
                    let key = match k {
                        dcs_lua::Key::Str(s) => s.clone(),
                        dcs_lua::Key::Int(i) => i.to_string(),
                    };
                    (key, lua_to_json(v))
                })
                .collect(),
        ),
    }
}

/// JSON as a Lua value; numbers that are whole stay integers.
fn json_to_lua(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => n
            .as_i64()
            .map(Value::Int)
            .unwrap_or_else(|| Value::number(n.as_f64().unwrap_or(0.0))),
        serde_json::Value::String(s) => Value::Str(s.clone()),
        serde_json::Value::Array(a) => {
            Value::Table(Table::from_sequence(a.iter().map(json_to_lua)))
        }
        serde_json::Value::Object(o) => {
            let mut t = Table::new();
            for (k, v) in o {
                match k.parse::<i64>() {
                    Ok(i) => t.insert(i, json_to_lua(v)),
                    Err(_) => t.insert(k.as_str(), json_to_lua(v)),
                };
            }
            Value::Table(t)
        }
    }
}

/// Multiplayer places without an aircraft (Combined Arms), by DCS's names:
/// tactical commander, game master, forward observer, observer.
pub const ROLES: [&str; 4] = [
    "artillery_commander",
    "instructor",
    "forward_observer",
    "observer",
];
const SIDES: [&str; 3] = ["blue", "red", "neutrals"];

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GroundControl {
    /// Pilots can also control ground vehicles.
    pub is_pilot_control_vehicles: bool,
    /// Number of places by role and side.
    pub roles: HashMap<&'static str, HashMap<&'static str, i64>>,
    /// The sides whose places need a password, by role. The passwords
    /// themselves are stored as hashes and not shown.
    pub locked: HashMap<&'static str, Vec<&'static str>>,
}

fn ground_control(m: &Table) -> GroundControl {
    let g = m.get("groundControl").and_then(Value::as_table);
    let at = |part: &str, role: &str, side: &str| -> Option<Value> {
        let t = g?.get(part)?.as_table()?.get(role)?.as_table()?;
        t.get(side).cloned()
    };
    let places = |r| {
        let n = |s| at("roles", r, s).and_then(|v| v.as_i64()).unwrap_or(0);
        SIDES.map(|s| (s, n(s))).into()
    };
    let locked = |r| {
        let has = |s: &&str| at("passwords", r, s).is_some();
        SIDES.into_iter().filter(has).collect()
    };
    GroundControl {
        is_pilot_control_vehicles: g.is_some_and(|g| flag(g, "isPilotControlVehicles")),
        roles: ROLES.map(|r| (r, places(r))).into(),
        locked: ROLES.map(|r| (r, locked(r))).into(),
    }
}

/// Whether a change below `groundControl` is one DCS's editor could make.
fn check_ground_control(path: &[&str], value: Option<&Value>) -> Result<(), String> {
    let known = |r: &str, s: &str| ROLES.contains(&r) && SIDES.contains(&s);
    match (path, value) {
        ([_, "isPilotControlVehicles"], Some(Value::Bool(_))) => Ok(()),
        ([_, "roles", r, s], Some(Value::Int(0..=100))) if known(r, s) => Ok(()),
        ([_, "passwords", r, s], None) if known(r, s) => Ok(()),
        ([_, "passwords", ..], Some(_)) => {
            Err("passwords can only be removed here: set them in the DCS mission editor".to_owned())
        }
        _ => Err(format!(
            "groundControl: set isPilotControlVehicles to true or false, or roles.<role>.<side> \
             to 0 to 100 places (roles: {}; sides: {})",
            ROLES.join(", "),
            SIDES.join(", ")
        )),
    }
}

/// Puts the missing parts of `groundControl` in: DCS writes them all.
fn complete_ground_control(repo: &mut dcs_repo::RepoFiles) -> Result<(), String> {
    use dcs_repo::settings::{get, set};
    let mut add = |path: &[&str], v: Value| -> Result<(), String> {
        match get(repo, path).map_err(|e| e.to_string())? {
            Some(_) => Ok(()),
            None => set(repo, path, Some(v)).map_err(|e| e.to_string()),
        }
    };
    let top = "groundControl";
    add(&[top, "isPilotControlVehicles"], Value::Bool(false))?;
    for r in ROLES {
        add(&[top, "passwords", r], Value::Table(Table::new()))?;
        for s in SIDES {
            add(&[top, "roles", r, s], Value::Int(0))?;
        }
    }
    Ok(())
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    /// The mission table's settings, as stored (DCS units: metres, m/s,
    /// mmHg, seconds since midnight).
    pub date: serde_json::Value,
    pub start_time: serde_json::Value,
    pub weather: serde_json::Value,
    pub forced_options: serde_json::Value,
    /// Per side: `{ x, y }` (x north, y east).
    pub bullseye: serde_json::Value,
    pub ground_control: GroundControl,
    /// Texts from the dictionary, by field.
    pub texts: HashMap<String, String>,
    /// The countries of each side, by name.
    pub coalitions: HashMap<String, Vec<SideCountry>>,
    pub version: serde_json::Value,
    pub state: DocState,
}

/// A country on a side.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct SideCountry {
    pub id: i64,
    pub name: String,
    pub groups: usize,
}

fn country_name(catalog: &catalog::Catalog, id: i64) -> String {
    let known = catalog.countries.iter().find(|c| c.id == id);
    known.map_or_else(|| format!("country {id}"), |c| c.name.clone())
}

fn settings_view(doc: &Document, catalog: &catalog::Catalog) -> Result<SettingsView, String> {
    let repo = doc.repo();
    let m = dcs_repo::settings::mission(repo).map_err(|e| e.to_string())?;
    let json = |k: &str| m.get(k).map_or(serde_json::Value::Null, lua_to_json);
    let mut texts = HashMap::new();
    for f in dcs_repo::settings::TEXT_FIELDS {
        texts.insert(
            f.to_owned(),
            dcs_repo::settings::text(repo, f).map_err(|e| e.to_string())?,
        );
    }
    let mut bullseye = serde_json::Map::new();
    let mut coalitions = HashMap::new();
    for side in ["blue", "red", "neutrals"] {
        if let Some(b) = m
            .get("coalition")
            .and_then(Value::as_table)
            .and_then(|c| c.get(side)?.as_table()?.get("bullseye"))
        {
            bullseye.insert(side.to_owned(), lua_to_json(b));
        }
        let list = |path: &[&str]| -> Vec<Value> {
            let mut t = Some(&m);
            for k in path {
                t = t.and_then(|t| t.get(*k)?.as_table());
            }
            t.map_or_else(Vec::new, |t| t.sequence().cloned().collect())
        };
        // Those with groups carry their name; the others are only ids.
        let mut names: Vec<SideCountry> = list(&["coalition", side, "country"])
            .iter()
            .filter_map(|c| {
                let c = c.as_table()?;
                let name = c.get("name")?.as_str()?.to_owned();
                let key = dcs_repo::collision_key(&dcs_repo::sanitize(&name));
                let own = doc
                    .groups()
                    .filter(|g| g.side == side && dcs_repo::collision_key(&g.country) == key);
                Some(SideCountry {
                    id: c.get("id")?.as_i64()?,
                    groups: own.count(),
                    name,
                })
            })
            .collect();
        for id in list(&["coalitions", side]).iter().filter_map(Value::as_i64) {
            if !names.iter().any(|c| c.id == id) {
                names.push(SideCountry {
                    id,
                    name: country_name(catalog, id),
                    groups: 0,
                });
            }
        }
        names.sort_by(|a, b| a.name.cmp(&b.name));
        coalitions.insert(side.to_owned(), names);
    }
    Ok(SettingsView {
        date: json("date"),
        start_time: json("start_time"),
        weather: json("weather"),
        forced_options: json("forcedOptions"),
        bullseye: serde_json::Value::Object(bullseye),
        ground_control: ground_control(&m),
        texts,
        coalitions,
        version: json("version"),
        state: doc_state(doc),
    })
}

/// The mission's settings: date and time, weather, texts, enforced
/// options, bullseyes, coalitions.
pub fn mission_settings(state: &AppState) -> Result<SettingsView, String> {
    let catalog = state.catalog()?;
    with_doc(state, |doc| settings_view(doc, &catalog))
}

#[derive(Deserialize, Debug)]
pub struct CountryMove {
    pub id: i64,
    /// `blue`, `red` or `neutrals`.
    pub side: String,
}

/// Moves countries with their groups to another side, as one undoable edit.
pub fn move_countries(state: &AppState, moves: Vec<CountryMove>) -> Result<EditResult, String> {
    let catalog = state.catalog()?;
    with_doc(state, |doc| {
        let moves: Vec<(i64, String)> = moves.into_iter().map(|m| (m.id, m.side)).collect();
        let files = doc.move_countries(&moves, |id| country_name(&catalog, id))?;
        Ok(edit_result(doc, &files))
    })
}

#[derive(Deserialize, Debug)]
pub struct SettingChange {
    /// Keys from the mission table down, e.g. `["weather", "qnh"]`.
    pub path: Vec<String>,
    /// None (null) removes the value.
    pub value: Option<serde_json::Value>,
}

/// Changes mission settings, as one undoable edit.
pub fn set_mission_settings(
    state: &AppState,
    label: String,
    changes: Vec<SettingChange>,
    texts: Option<HashMap<String, String>>,
) -> Result<SettingsView, String> {
    const ALLOWED: [&str; 7] = [
        "groundControl",
        "date",
        "start_time",
        "weather",
        "forcedOptions",
        "coalition",
        "maxDictId",
    ];
    let catalog = state.catalog()?;
    with_doc(state, |doc| {
        doc.edit_files(label, |repo| {
            for c in &changes {
                let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
                if !path.first().is_some_and(|k| ALLOWED.contains(k))
                    || (path[0] == "coalition" && path.get(2) != Some(&"bullseye"))
                {
                    return Err(format!("{} is not a mission setting", c.path.join(".")));
                }
                let value = c
                    .value
                    .as_ref()
                    .map(json_to_lua)
                    .filter(|v| *v != Value::Nil);
                let places = path[0] == "groundControl";
                if places {
                    check_ground_control(&path, value.as_ref())?;
                }
                dcs_repo::settings::set(repo, &path, value).map_err(|e| e.to_string())?;
                if places {
                    complete_ground_control(repo)?;
                }
            }
            for (field, text) in texts.iter().flatten() {
                dcs_repo::settings::set_text(repo, field, text).map_err(|e| e.to_string())?;
            }
            Ok(())
        })?;
        settings_view(doc, &catalog)
    })
}

#[derive(Serialize, Debug)]
pub struct TriggersView {
    /// `trigrules`, with dictionary texts in place of their keys.
    pub rules: Vec<serde_json::Value>,
    /// What conditions and actions can choose from: groups, units, zones,
    /// drawings, countries, AI tasks, resource files.
    pub lists: serde_json::Value,
    pub state: DocState,
}

/// Choices for trigger fields from the mission.
fn trigger_lists(
    m: &Table,
    repo: &dcs_repo::RepoFiles,
    catalog: &catalog::Catalog,
) -> serde_json::Value {
    use serde_json::json;
    let mut groups = Vec::new();
    let mut units = Vec::new();
    let mut tasks = Vec::new();
    let seq = |v: Option<&Value>| -> Vec<Table> {
        v.and_then(Value::as_table)
            .map(|t| t.sequence().filter_map(|v| v.as_table().cloned()).collect())
            .unwrap_or_default()
    };
    for side in ["blue", "red", "neutrals"] {
        let countries = m
            .get("coalition")
            .and_then(Value::as_table)
            .and_then(|c| c.get(side)?.as_table()?.get("country").cloned());
        for country in seq(countries.as_ref()) {
            for category in ["plane", "helicopter", "vehicle", "ship", "static"] {
                let groups_of = country
                    .get(category)
                    .and_then(Value::as_table)
                    .and_then(|c| c.get("group").cloned());
                for g in seq(groups_of.as_ref()) {
                    let gid = g.get("groupId").and_then(Value::as_i64).unwrap_or(-1);
                    let gname = text(&g, "name");
                    groups.push(
                        json!({ "id": gid, "name": gname, "category": category, "side": side }),
                    );
                    for (i, t) in seq(g.get("tasks")).iter().enumerate() {
                        let what = t.get("id").and_then(Value::as_str).unwrap_or("task");
                        let detail = t.get("params").and_then(Value::as_table).and_then(|p| {
                            p.get("action")?
                                .as_table()?
                                .get("id")?
                                .as_str()
                                .map(str::to_owned)
                        });
                        let label = match detail {
                            Some(d) => format!("{gname} / {} {what} {d}", i + 1),
                            None => format!("{gname} / {} {what}", i + 1),
                        };
                        tasks.push(json!({ "id": [gid, i + 1], "name": label }));
                    }
                    for u in seq(g.get("units")) {
                        units.push(json!({
                            "id": u.get("unitId").and_then(Value::as_i64).unwrap_or(-1),
                            "name": text(&u, "name"),
                            "type": text(&u, "type"),
                            "category": category,
                            "side": side,
                            "canCargo": u.get("canCargo").and_then(Value::as_bool).unwrap_or(false),
                        }));
                    }
                }
            }
        }
    }
    let zones: Vec<serde_json::Value> = m
        .get("triggers")
        .and_then(Value::as_table)
        .map(|t| seq(t.get("zones")))
        .unwrap_or_default()
        .iter()
        .map(|z| json!({ "id": z.get("zoneId").and_then(Value::as_i64).unwrap_or(-1), "name": text(z, "name") }))
        .collect();
    let mut drawings = Vec::new();
    if let Some(d) = m.get("drawings").and_then(Value::as_table) {
        for layer in seq(d.get("layers")) {
            for o in seq(layer.get("objects")) {
                let name = text(&o, "name");
                drawings.push(json!({ "id": name, "name": name }));
            }
        }
    }
    let countries: Vec<serde_json::Value> = catalog
        .countries
        .iter()
        .map(|c| json!({ "id": c.id, "name": c.name }))
        .collect();
    let resources: Vec<serde_json::Value> = dcs_repo::triggers::resources(repo)
        .unwrap_or_default()
        .into_iter()
        .map(|(k, f)| json!({ "id": k, "name": f }))
        .collect();
    json!({
        "groups": groups, "units": units, "zones": zones, "drawings": drawings,
        "countries": countries, "ai_tasks": tasks, "resources": resources,
    })
}

fn triggers_view(doc: &Document, catalog: &catalog::Catalog) -> Result<TriggersView, String> {
    let repo = doc.repo();
    let rules = dcs_repo::triggers::list(repo).map_err(|e| e.to_string())?;
    let m = dcs_repo::settings::mission(repo).map_err(|e| e.to_string())?;
    Ok(TriggersView {
        rules: rules
            .into_iter()
            .map(|t| lua_to_json(&Value::Table(t)))
            .collect(),
        lists: trigger_lists(&m, repo, catalog),
        state: doc_state(doc),
    })
}

/// The rule types, events, conditions and actions the DCS editor offers.
pub fn trigger_catalog() -> &'static dcs_repo::triggers::Catalog {
    dcs_repo::triggers::catalog()
}

/// The mission's trigger rules.
pub fn mission_triggers(state: &AppState) -> Result<TriggersView, String> {
    let catalog = state.catalog()?;
    with_doc(state, |doc| triggers_view(doc, &catalog))
}

#[derive(Deserialize, Debug)]
pub struct RuleEditArg {
    /// 1-based index the rule has now; null for a new rule.
    pub from: Option<usize>,
    /// The changed rule; null keeps rule `from` unchanged.
    pub rule: Option<serde_json::Value>,
}

/// Replaces the trigger rules with `rules` (the new list, in order), as one
/// undoable edit.
pub fn set_triggers(
    state: &AppState,
    label: String,
    rules: Vec<RuleEditArg>,
) -> Result<TriggersView, String> {
    let catalog = state.catalog()?;
    let edits = rules
        .iter()
        .map(|r| {
            let rule = match r.rule.as_ref().map(json_to_lua) {
                None => None,
                Some(Value::Table(t)) => Some(t),
                Some(_) => return Err("a trigger rule must be an object".to_owned()),
            };
            Ok(dcs_repo::triggers::RuleEdit { from: r.from, rule })
        })
        .collect::<Result<Vec<_>, String>>()?;
    with_doc(state, |doc| {
        doc.edit_files(label, |repo| {
            dcs_repo::triggers::update(repo, &edits).map_err(|e| e.to_string())
        })?;
        triggers_view(doc, &catalog)
    })
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TemplateView {
    /// `repo` or `library`.
    pub source: String,
    /// Repository path, or the file's path in the library.
    pub path: String,
    pub name: String,
    pub description: String,
    pub side: String,
    pub country: String,
    pub groups: Vec<TemplateGroupView>,
    /// Why the file cannot be used.
    pub error: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct TemplateGroupView {
    pub name: String,
    pub category: String,
    /// Unit types and their positions relative to the origin: east, north.
    pub units: Vec<(String, f64, f64)>,
    /// The route relative to the origin: east, north.
    pub route: Vec<(f64, f64)>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TemplatesView {
    pub templates: Vec<TemplateView>,
    /// Where the personal library is.
    pub library: Option<String>,
    pub state: Option<DocState>,
}

fn template_view(
    source: &str,
    path: String,
    t: std::result::Result<dcs_repo::templates::Template, String>,
) -> TemplateView {
    match t {
        Ok(t) => TemplateView {
            source: source.to_owned(),
            path,
            name: t.name.clone(),
            description: t.description.clone(),
            side: t.side.clone(),
            country: t.country.clone(),
            groups: t
                .groups
                .iter()
                .map(|(c, g)| TemplateGroupView {
                    name: g.name.clone(),
                    category: c.key().to_owned(),
                    units: g
                        .units
                        .iter()
                        .map(|u| (u.type_name.clone(), u.y, u.x))
                        .collect(),
                    route: g
                        .route
                        .as_ref()
                        .map(|r| r.points.iter().map(|p| (p.y, p.x)).collect())
                        .unwrap_or_default(),
                })
                .collect(),
            error: None,
        },
        Err(e) => TemplateView {
            source: source.to_owned(),
            name: path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned(),
            path,
            description: String::new(),
            side: String::new(),
            country: String::new(),
            groups: Vec::new(),
            error: Some(e),
        },
    }
}

pub fn templates_view(state: &AppState) -> TemplatesView {
    let mut templates = Vec::new();
    let doc_state = with_doc(state, |doc| {
        for (path, t) in dcs_repo::templates::in_repo(doc.repo()) {
            templates.push(template_view("repo", path, t));
        }
        Ok(doc_state(doc))
    })
    .ok();
    let dir = dcs_repo::templates::library_dir();
    if let Some(dir) = &dir {
        for (path, t) in dcs_repo::templates::in_dir(dir) {
            templates.push(template_view(
                "library",
                path.to_string_lossy().into_owned(),
                t,
            ));
        }
    }
    TemplatesView {
        templates,
        library: dir.map(|d| d.to_string_lossy().into_owned()),
        state: doc_state,
    }
}

/// Reads a template from the repository or the library.
pub fn load_template(
    state: &AppState,
    source: &str,
    path: &str,
) -> Result<dcs_repo::templates::Template, String> {
    let text = match source {
        "repo" => with_doc(state, |doc| {
            Ok(doc.repo().text(path).map_err(|e| e.to_string())?.to_owned())
        })?,
        "library" => {
            let dir =
                dcs_repo::templates::library_dir().ok_or("no folder for the template library")?;
            let p = PathBuf::from(path);
            if !p.starts_with(&dir) {
                return Err(format!("{path} is not in the template library"));
            }
            std::fs::read_to_string(&p).map_err(|e| format!("{path}: {e}"))?
        }
        other => return Err(format!("unknown template place {other}")),
    };
    dcs_repo::templates::Template::parse(&text).map_err(|e| format!("{path}: {e}"))
}

/// Writes a template to the repository (an undoable edit) or the library.
pub fn store_template(
    state: &AppState,
    t: &dcs_repo::templates::Template,
    to: &str,
    replace: bool,
) -> Result<(), String> {
    let file = dcs_repo::templates::file_name(&t.name);
    let exists = |taken: bool| {
        if taken && !replace {
            Err(format!(
                "EXISTS: a template named {} exists already",
                t.name
            ))
        } else {
            Ok(())
        }
    };
    match to {
        "repo" => with_doc(state, |doc| {
            let path = format!("{}/{file}", dcs_repo::templates::DIR);
            exists(doc.repo().get(&path).is_some())?;
            doc.edit_files(format!("Save template {}", t.name), |repo| {
                repo.insert(path, t.to_text().into_bytes());
                Ok(())
            })
        }),
        "library" => {
            let dir =
                dcs_repo::templates::library_dir().ok_or("no folder for the template library")?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let path = dir.join(file);
            exists(path.exists())?;
            std::fs::write(&path, t.to_text()).map_err(|e| format!("{}: {e}", path.display()))
        }
        other => Err(format!("unknown template place {other}")),
    }
}

/// The templates of the mission's repository and of the personal library.
pub fn templates(state: &AppState) -> TemplatesView {
    templates_view(state)
}

/// Saves group `file` (with the groups of its side within `radius` metres)
/// as template `name`, in the repository or the library.
#[allow(clippy::too_many_arguments)]
pub fn save_template(
    state: &AppState,
    file: String,
    radius: f64,
    name: String,
    description: String,
    to: String,
    replace: bool,
) -> Result<TemplatesView, String> {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err("a template needs a name".to_owned());
    }
    let (side, dir, origin, groups) = with_doc(state, |doc| doc.template_groups(&file, radius))?;
    // The country's own name, not its folder.
    let country = with_doc(state, |doc| {
        Ok(doc
            .countries()
            .into_iter()
            .find(|(s, c)| {
                *s == side
                    && dcs_repo::collision_key(&dcs_repo::sanitize(c))
                        == dcs_repo::collision_key(&dir)
            })
            .map(|(_, c)| c)
            .unwrap_or(dir.clone()))
    })?;
    let t =
        dcs_repo::templates::Template::new(&name, &description, &side, &country, &groups, origin);
    store_template(state, &t, &to, replace)?;
    Ok(templates_view(state))
}

/// Deletes a template: from the repository as an undoable edit, from the
/// library for good.
pub fn delete_template(
    state: &AppState,
    source: String,
    path: String,
) -> Result<TemplatesView, String> {
    let t = load_template(state, &source, &path).ok();
    let label = format!(
        "Delete template {}",
        t.as_ref().map_or(path.as_str(), |t| t.name.as_str())
    );
    match source.as_str() {
        "repo" => with_doc(state, |doc| {
            doc.edit_files(label, |repo| {
                repo.remove(&path)
                    .ok_or_else(|| format!("no template {path}"))?;
                Ok(())
            })
        })?,
        "library" => {
            load_template(state, &source, &path)?;
            std::fs::remove_file(&path).map_err(|e| format!("{path}: {e}"))?;
        }
        other => return Err(format!("unknown template place {other}")),
    }
    Ok(templates_view(state))
}

/// Copies a template from the repository to the library or back.
pub fn copy_template(
    state: &AppState,
    source: String,
    path: String,
    to: String,
    replace: bool,
) -> Result<TemplatesView, String> {
    let t = load_template(state, &source, &path)?;
    store_template(state, &t, &to, replace)?;
    Ok(templates_view(state))
}

/// Places a template with its origin at (`east`, `north`) for `country` of
/// `side`.
#[allow(clippy::too_many_arguments)]
pub fn place_template(
    state: &AppState,
    source: String,
    path: String,
    side: String,
    country: String,
    east: f64,
    north: f64,
    turn: f64,
) -> Result<EditResult, String> {
    let t = load_template(state, &source, &path)?;
    let c = state.catalog()?;
    let missing: Vec<String> = t
        .groups
        .iter()
        .flat_map(|(_, g)| g.units.iter())
        .filter(|u| c.has(&country, &u.type_name) == Some(false))
        .map(|u| u.type_name.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{country} does not have {} (DCS would leave them out)",
            missing.join(", ")
        ));
    }
    let theatre = with_doc(state, |doc| Ok(doc.theatre.clone()))?;
    let ground = state
        .terrain(&theatre)
        .ok()
        .and_then(|t| t.height(north, east).ok().flatten());
    with_doc(state, |doc| {
        let id = c.countries.iter().find(|k| k.name == country).map(|k| k.id);
        let files = doc.place_template(&t, &side, &country, id, north, east, turn, ground)?;
        Ok(edit_result(doc, &files))
    })
}

/// Most cells along one side of a viewshed.
const MAX_VIEWSHED_CELLS: f64 = 1201.0;
/// The smallest cells of the grid for the whole radius, metres.
const MIN_VIEWSHED_CELL: f64 = 10.0;
/// Single trees per 100 m cell that block the view like a forest: with
/// crowns 5 to 6 m wide one sees less than 100 m between them.
const DENSE_TREES: f64 = 20.0;

/// Line of sight from a point (`east`, `north`): which terrain within
/// `radius` can be seen from `eye` metres above the ground, for targets
/// `target` metres above the ground. `curvature`: refraction factor (1, or
/// 4/3 for radar), or none for a flat earth. Buildings block the view (from
/// the map's files in the DCS install, `dcs` or the registry's), with
/// `forest` also forests.
///
/// Binary, little-endian: f64 eye height above sea level, u32 buildings
/// around (`u32::MAX`: not known, no DCS), u32 1 if the map's forests are
/// known, u32 number of grids; then per grid, from the whole radius to the
/// finest one around the point: u32 n, f64 step, f64 north and f64 east of
/// cell (0, 0) (the north-west corner), n x n u8 visibility (0 hidden, 1
/// visible, 2 outside), rows from north to south.
#[allow(clippy::too_many_arguments)]
pub fn line_of_sight(
    state: &AppState,
    theatre: String,
    east: f64,
    north: f64,
    eye: f64,
    target: f64,
    radius: f64,
    curvature: Option<f64>,
    forest: bool,
    dcs: Option<String>,
) -> Result<Vec<u8>, String> {
    let terrain = state.terrain(&theatre)?;
    {
        let radius = radius.clamp(500.0, 150_000.0);
        terrain
            .index_at(north, east, 0.0)
            .ok_or("no terrain data here")?;
        let step = (2.0 * radius / MAX_VIEWSHED_CELLS)
            .max(MIN_VIEWSHED_CELL)
            .ceil();
        let boxes = view3d::solids(state, &theatre, dcs, (north, east), radius);
        let buildings = boxes.as_ref().map_or(u32::MAX, |b| b.len() as u32);
        let boxes = boxes.unwrap_or_default();
        let woods = state.forest(&theatre)?;
        let has_forest = woods.cover.is_some() || !woods.trees.is_empty();
        let is_forest = |x: f64, z: f64| {
            woods
                .cover
                .as_ref()
                .is_some_and(|c| c.forest(x, z, 0.0) >= 0.5)
                || woods.trees.density(x, z, 0.0) >= DENSE_TREES
        };
        let grids = dcs_terrain::los::nested(
            &terrain,
            &dcs_terrain::los::Params {
                x: north,
                z: east,
                eye,
                target,
                radius,
                step,
                curvature,
                square: false,
            },
            &dcs_terrain::los::Cover {
                boxes: &boxes,
                forest: if forest { Some(&is_forest) } else { None },
            },
            MAX_VIEWSHED_CELLS as usize,
        )
        .map_err(|e| e.to_string())?;
        let size: usize = grids.iter().map(|v| 28 + v.n * v.n).sum();
        let mut out = Vec::with_capacity(20 + size);
        out.extend(grids[0].eye.to_le_bytes());
        for u in [buildings, u32::from(has_forest), grids.len() as u32] {
            out.extend(u.to_le_bytes());
        }
        for v in &grids {
            out.extend((v.n as u32).to_le_bytes());
            for f in [v.step, v.x0, v.z0] {
                out.extend(f.to_le_bytes());
            }
            out.extend(&v.visible);
        }
        Ok(out)
    }
}

/// A road or railway: points `[east, north]`.
#[derive(Serialize, Debug)]
pub struct LineView {
    pub rail: bool,
    pub path: Vec<[f64; 2]>,
}

/// A map object: footprint corners `[east, north]` (a small square if DCS
/// gives no size).
#[derive(Serialize, Debug)]
pub struct MapObjectView {
    pub id: u64,
    #[serde(rename = "type")]
    pub type_name: String,
    pub east: f64,
    pub north: f64,
    pub life: f32,
    pub outline: Vec<[f64; 2]>,
}

#[derive(Serialize, Debug, Default)]
pub struct FeaturesView {
    pub lines: Vec<LineView>,
    pub objects: Vec<MapObjectView>,
    /// More objects in the area than were sent.
    pub truncated: bool,
    /// The map has feature data at all.
    pub available: bool,
}

/// Smaller roads are left out with a tolerance (metres) above this.
const MINOR_ROADS: f64 = 60.0;

/// Most map objects per query.
const MAX_OBJECTS: usize = 60_000;

/// Roads and railways in an area (simplified to `tolerance` metres), and
/// with `objects` its map objects.
#[allow(clippy::too_many_arguments)]
// Async: off the UI thread (the first query of a map loads its features).
pub fn map_features(
    state: &AppState,
    theatre: String,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    tolerance: f64,
    objects: bool,
) -> Result<FeaturesView, String> {
    let f = state.features(&theatre)?;
    let mut view = FeaturesView {
        available: !f.features.lines.is_empty() || !f.features.objects.is_empty(),
        ..Default::default()
    };
    for (l, b) in f.features.lines.iter().zip(&f.bounds) {
        if b[2] < south || b[0] > north || b[3] < west || b[1] > east {
            continue;
        }
        // Farm tracks and ramps only from about 60 m per pixel.
        if l.minor && tolerance > MINOR_ROADS {
            continue;
        }
        // Pieces shorter than about two pixels cannot be seen.
        if (b[2] - b[0]).max(b[3] - b[1]) < 2.0 * tolerance {
            continue;
        }
        let pts = dcs_terrain::features::simplify(&l.points, tolerance.max(0.0));
        view.lines.push(LineView {
            rail: l.kind == dcs_terrain::features::LineKind::Railway,
            path: pts.iter().map(|&(x, z)| [z, x]).collect(),
        });
    }
    if objects {
        let mut inside: Vec<&dcs_terrain::features::MapObject> = f
            .features
            .objects
            .iter()
            .filter(|o| o.x >= south && o.x <= north && o.z >= west && o.z <= east)
            .collect();
        if inside.len() > MAX_OBJECTS {
            // Too many: the ones nearest the middle of the area.
            view.truncated = true;
            let (mx, mz) = ((south + north) / 2.0, (west + east) / 2.0);
            let d = |o: &&dcs_terrain::features::MapObject| (o.x - mx).powi(2) + (o.z - mz).powi(2);
            inside.select_nth_unstable_by(MAX_OBJECTS, |a, b| d(a).total_cmp(&d(b)));
            inside.truncate(MAX_OBJECTS);
        }
        for o in inside {
            let t = &f.features.types[o.kind];
            let [x0, z0, x1, z1] = t.footprint().unwrap_or([-2.0, -2.0, 2.0, 2.0]);
            let (s, c) = (o.heading as f64).sin_cos();
            // Corners in the object's axes (x forward, z right) onto the map.
            let corner = |fx: f32, rz: f32| {
                let (fx, rz) = (fx as f64, rz as f64);
                [o.z + fx * s + rz * c, o.x + fx * c - rz * s]
            };
            view.objects.push(MapObjectView {
                id: o.id,
                type_name: t.name.clone(),
                east: o.z,
                north: o.x,
                life: t.life,
                outline: vec![
                    corner(x0, z0),
                    corner(x1, z0),
                    corner(x1, z1),
                    corner(x0, z1),
                ],
            });
        }
    }
    Ok(view)
}

/// [`map_features`] in a compact binary form for the editor (JSON of a city
/// view is several MB). Coordinates are `f32` offsets from the middle of
/// the area. Little endian, every section a multiple of 4 bytes:
///
/// - header: `u32` version (1), flags (1 available, 2 truncated), lines,
///   points, objects, length of the type names, 0, 0; then `f64` origin east,
///   north;
/// - lines: `u32` first point of each line, and the end (lines + 1); `u8`
///   railway per line, padded; `f32` east, north per point;
/// - objects: `u32` id low bits, high bits, type index; `f32` life; `f32`
///   east, north; `f32` 4 outline corners east, north;
/// - the type names as a JSON array (UTF-8).
#[allow(clippy::too_many_arguments)]
pub fn map_features_bin(
    state: &AppState,
    theatre: String,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    tolerance: f64,
    objects: bool,
) -> Result<Vec<u8>, String> {
    let v = map_features(state, theatre, west, south, east, north, tolerance, objects)?;
    Ok(encode_features(
        &v,
        [(west + east) / 2.0, (south + north) / 2.0],
    ))
}

fn encode_features(v: &FeaturesView, origin: [f64; 2]) -> Vec<u8> {
    let mut types: Vec<&str> = Vec::new();
    let mut type_index: HashMap<&str, u32> = HashMap::new();
    let kinds: Vec<u32> = v
        .objects
        .iter()
        .map(|o| {
            *type_index.entry(o.type_name.as_str()).or_insert_with(|| {
                types.push(o.type_name.as_str());
                types.len() as u32 - 1
            })
        })
        .collect();
    let names = serde_json::to_vec(&types).unwrap_or_default();
    let points: usize = v.lines.iter().map(|l| l.path.len()).sum();
    let mut out = Vec::with_capacity(
        48 + v.lines.len() * 9 + points * 8 + v.objects.len() * 64 + names.len(),
    );
    let u32s = |out: &mut Vec<u8>, x: u32| out.extend_from_slice(&x.to_le_bytes());
    let f32s = |out: &mut Vec<u8>, x: f64| out.extend_from_slice(&(x as f32).to_le_bytes());
    let flags = u32::from(v.available) | (u32::from(v.truncated) << 1);
    for x in [
        1,
        flags,
        v.lines.len() as u32,
        points as u32,
        v.objects.len() as u32,
        names.len() as u32,
        0,
        0,
    ] {
        u32s(&mut out, x);
    }
    out.extend_from_slice(&origin[0].to_le_bytes());
    out.extend_from_slice(&origin[1].to_le_bytes());
    let mut start = 0u32;
    for l in &v.lines {
        u32s(&mut out, start);
        start += l.path.len() as u32;
    }
    u32s(&mut out, start);
    out.extend(v.lines.iter().map(|l| u8::from(l.rail)));
    while out.len() % 4 != 0 {
        out.push(0);
    }
    for l in &v.lines {
        for p in &l.path {
            f32s(&mut out, p[0] - origin[0]);
            f32s(&mut out, p[1] - origin[1]);
        }
    }
    for o in &v.objects {
        u32s(&mut out, o.id as u32);
    }
    for o in &v.objects {
        u32s(&mut out, (o.id >> 32) as u32);
    }
    for k in &kinds {
        u32s(&mut out, *k);
    }
    for o in &v.objects {
        out.extend_from_slice(&o.life.to_le_bytes());
    }
    for o in &v.objects {
        f32s(&mut out, o.east - origin[0]);
        f32s(&mut out, o.north - origin[1]);
    }
    for o in &v.objects {
        for i in 0..4 {
            let c = o.outline.get(i).copied().unwrap_or([o.east, o.north]);
            f32s(&mut out, c[0] - origin[0]);
            f32s(&mut out, c[1] - origin[1]);
        }
    }
    out.extend_from_slice(&names);
    out
}

pub fn terrain_info(state: &AppState, theatre: String) -> Result<TerrainView, String> {
    let mut view = terrain_view(&*state.terrain(&theatre)?);
    if let Some(root) = &state.cache_root {
        let sizes = dcs_terrain::cache::Cache::new(root)
            .aircraft()
            .map_err(|e| e.to_string())?;
        view.aircraft = aircraft_sizes(&sizes);
        view.own_forest = dcs_terrain::cache::Cache::new(root).has_dcs_forest(&theatre);
    }
    Ok(view)
}

/// Whether a map's files in the DCS install are in the cache.
#[derive(Serialize, Debug)]
pub struct MapStatusView {
    /// `current`, `unread`, `changed` (by a DCS update), `old_reader` (this
    /// dcsm reads more), `partial`, `not_installed` (the map)
    /// or `no_dcs` (the install was not found).
    pub state: &'static str,
}

/// Compares a map in the DCS install (`dcs`, or the registry's) with the cache.
pub fn map_status(
    state: &AppState,
    theatre: String,
    dcs: Option<String>,
) -> Result<MapStatusView, String> {
    use dcs_terrain::read::{self, State};
    let view = |state| Ok(MapStatusView { state });
    let Some(root) = &state.cache_root else {
        return Err("no cache folder".to_owned());
    };
    let Ok(install) = read::dcs_install(dcs.as_deref().map(Path::new)) else {
        return view("no_dcs");
    };
    let Ok(dir) = read::terrain_dir(Some(&install), &theatre) else {
        return view("not_installed");
    };
    let cache = dcs_terrain::cache::Cache::new(root);
    view(
        match read::state(&cache, &theatre, &dir).map_err(|e| e.to_string())? {
            State::Unread => "unread",
            State::Changed => "changed",
            State::OldReader => "old_reader",
            State::Partial => "partial",
            State::Current => "current",
        },
    )
}

/// How far reading a map is, or how it ended.
#[derive(Serialize, Debug, Clone)]
pub struct MapReadView {
    pub theatre: String,
    pub running: bool,
    /// What is read now.
    pub text: String,
    /// The share of the time that is over, 0 to 1.
    pub share: f64,
    /// Parts that could not be read.
    pub problems: Vec<String>,
    /// Why reading failed.
    pub error: Option<String>,
}

/// A map about to be read from the DCS install; only one at a time.
pub struct MapRead {
    state: Arc<AppState>,
    root: PathBuf,
    dir: PathBuf,
    theatre: String,
    ended: AtomicBool,
}

/// Prepares reading map `theatre` from the DCS install (`dcs`, or the
/// registry's): [`MapRead::run`] does it.
pub fn begin_read_map(
    state: &Arc<AppState>,
    theatre: String,
    dcs: Option<String>,
) -> Result<MapRead, String> {
    let root = state.cache_root.clone().ok_or("no cache folder")?;
    let dir = dcs_terrain::read::terrain_dir(dcs.as_deref().map(Path::new), &theatre)
        .map_err(|e| e.to_string())?;
    if state.reading.swap(true, Ordering::SeqCst) {
        return Err("a map is being read already".to_owned());
    }
    let read = MapRead {
        state: state.clone(),
        root,
        dir,
        theatre,
        ended: AtomicBool::new(false),
    };
    read.tell(true, "", 0.0, Vec::new(), None);
    Ok(read)
}

impl MapRead {
    /// Reads the map into the cache (about a minute). [`map_read`] and the
    /// listener ([`AppState::on_map_read`]) tell how far it is and how it ended.
    pub fn run(self) {
        use dcs_terrain::read::{self, Event};
        let cache = dcs_terrain::cache::Cache::new(&self.root);
        let on = &mut |e: Event| {
            if let Event::Step { name, share } = e {
                self.tell(true, name, share, Vec::new(), None);
            }
        };
        let result = read::read(&cache, &self.theatre, &self.dir, read::DEFAULT_STEP, on);
        // Also after an error: some of it may be new.
        self.state.forget_map(&self.theatre);
        match result {
            Ok(problems) => self.tell(false, "", 1.0, problems, None),
            Err(e) => self.tell(false, "", 1.0, Vec::new(), Some(e.to_string())),
        }
    }

    fn tell(
        &self,
        running: bool,
        text: &str,
        share: f64,
        problems: Vec<String>,
        error: Option<String>,
    ) {
        let view = MapReadView {
            theatre: self.theatre.clone(),
            running,
            text: text.to_owned(),
            share,
            problems,
            error,
        };
        *self
            .state
            .map_read
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(view.clone());
        if let Some(f) = self.state.on_map_read.get() {
            f(&view);
        }
        // Last: from here on another map can be read.
        if !running {
            self.ended.store(true, Ordering::SeqCst);
            self.state.reading.store(false, Ordering::SeqCst);
        }
    }
}

impl Drop for MapRead {
    /// Not run to the end (a panic): the next one may start.
    fn drop(&mut self) {
        if !self.ended.load(Ordering::SeqCst) {
            let error = "reading stopped (internal error)".to_owned();
            self.tell(false, "", 1.0, Vec::new(), Some(error));
        }
    }
}

/// The map being read, or read last.
pub fn map_read(state: &AppState) -> Option<MapReadView> {
    state
        .map_read
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Maps with cached terrain and those of the DCS install, which can be read.
pub fn maps(state: &AppState, dcs: Option<String>) -> Result<Vec<String>, String> {
    let mut maps = theatres(state)?;
    maps.extend(installed_maps(dcs));
    maps.sort();
    maps.dedup();
    Ok(maps)
}

/// The maps in the DCS install (`dcs`, or the registry's); none without one.
pub fn installed_maps(dcs: Option<String>) -> Vec<String> {
    dcs_terrain::read::dcs_install(dcs.as_deref().map(Path::new))
        .and_then(|d| dcs_terrain::landscape::installed(&d))
        .unwrap_or_default()
}

pub fn terrain_height(
    state: &AppState,
    theatre: String,
    east: f64,
    north: f64,
) -> Result<Option<HeightView>, String> {
    let t = state.terrain(&theatre)?;
    let grid = t.grid_at(north, east).map_err(|e| e.to_string())?;
    Ok(grid.and_then(|g| {
        Some(HeightView {
            height: g.height(north, east)?,
            surface: format!("{:?}", g.surface(north, east)?),
            step: g.spec.step,
        })
    }))
}

/// Parses `/<theatre>/<west>/<south>/<east>/<north>/<width>/<height>`.
pub fn parse_tile_path(path: &str) -> Option<(String, [f64; 4], usize, usize)> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let [theatre, w, s, e, n, width, height] = parts[..] else {
        return None;
    };
    let f = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite());
    let bbox = [f(w)?, f(s)?, f(e)?, f(n)?];
    let size = |v: &str| {
        v.parse::<usize>()
            .ok()
            .filter(|&v| (1..=render::MAX_SIZE).contains(&v))
    };
    if bbox[2] <= bbox[0] || bbox[3] <= bbox[1] {
        return None;
    }
    Some((theatre.to_owned(), bbox, size(width)?, size(height)?))
}

/// A map image for a tile path: HTTP status, content type, body.
pub fn tile_response(state: &AppState, path: &str) -> (u16, &'static str, Vec<u8>) {
    let respond = |status: u16, mime: &'static str, body: Vec<u8>| (status, mime, body);
    // `/ground/<tile>`, `/things/<tile>`: for the 3D view.
    if let Some(r) = view3d::response(state, path) {
        return r;
    }
    // `/forest/<tile>`, `/roads/<tile>`, `/towns/<tile>`, `/contours/<tile>`:
    // overlays; else the terrain.
    let (layer, path) = if let Some(rest) = path.strip_prefix("/contours") {
        ("contours", rest)
    } else if let Some(rest) = path.strip_prefix("/forest") {
        ("forest", rest)
    } else if let Some(rest) = path.strip_prefix("/roads") {
        ("roads", rest)
    } else if let Some(rest) = path.strip_prefix("/towns") {
        ("towns", rest)
    } else {
        ("terrain", path)
    };
    let Some((theatre, bbox, w, h)) = parse_tile_path(path) else {
        return respond(400, "text/plain", b"bad tile path".to_vec());
    };
    let result = if layer == "forest" {
        state
            .forest(&theatre)
            .and_then(|f| view3d::forest_image(state, &theatre, &f, bbox, w, h))
    } else if layer == "contours" {
        state
            .terrain(&theatre)
            .and_then(|t| render::render_contours(&t, bbox, w, h).map_err(|e| e.to_string()))
    } else if layer == "roads" {
        state
            .roads(&theatre)
            .and_then(|r| render::render_roads(r.as_deref(), bbox, w, h).map_err(|e| e.to_string()))
    } else if layer == "towns" {
        view3d::town_image(state, &theatre, bbox, w, h)
    } else {
        state
            .terrain(&theatre)
            .and_then(|t| render::render(&t, bbox, w, h).map_err(|e| e.to_string()))
    };
    match result {
        Ok(rgba) => respond(200, "image/png", render::png(&rgba, w, h)),
        Err(e) => respond(500, "text/plain", e.into_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_new_mission() {
        let top = std::env::temp_dir().join(format!("dcsm-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let map = top.join("cache").join("Test");
        std::fs::create_dir_all(&map).unwrap();
        std::fs::write(
            map.join("airbases.lua"),
            "airbases = { { id = 5, category = 0, name = \"A\", x = 100, y = 0, z = 200 }, \
             { id = 6, category = 1, name = \"FARP\", x = 0, y = 0, z = 0 } }\n",
        )
        .unwrap();
        let state = AppState::new(Some(top.join("cache")));
        let new = |name: &str, theatre: &str| {
            let folder = top.to_string_lossy().into_owned();
            new_mission(&state, name.to_owned(), folder, theatre.to_owned())
        };
        assert!(new(" ", "Test").unwrap_err().contains("name"));
        assert!(new("a/b", "Test").unwrap_err().contains("folder name"));
        assert!(new("cache", "Test").unwrap_err().contains("exists"));
        let e = new("Other", "Nowhere").unwrap_err();
        assert!(e.contains("airfields"), "{e}");
        assert!(!top.join("Other").exists());

        let view = new(" My Mission ", "Test").unwrap();
        assert_eq!(view.theatre, "Test");
        assert!(view.groups.is_empty() && !view.state.dirty && !view.state.from_miz);
        let root = top.join("My Mission");
        assert!(root.join(".git").is_dir() && root.join(".gitignore").is_file());
        let text = |f: &str| std::fs::read_to_string(root.join(f)).unwrap();
        let warehouses = text("data/warehouses.lua");
        assert!(warehouses.contains("[5]") && !warehouses.contains("[6]"));
        assert!(text("data/mission.lua").contains("y = 200"), "bullseye");
        assert!(text("data/l10n/DEFAULT/dictionary.lua").contains("\"My Mission\""));
        let s = git_status(&state).unwrap();
        assert!(s.repo && s.log.is_empty() && !s.changes.is_empty());
        assert!(new("My Mission", "Test").unwrap_err().contains("exists"));
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn commander_slots() {
        let mut repo = dcs_repo::RepoFiles::default();
        let file = "data/mission.lua";
        repo.insert(
            file,
            "mission = {\n    groundControl = {\n        passwords = { instructor = { blue = \"x:y\" } },\n        roles = { instructor = { blue = 2 } },\n    },\n}\n",
        );
        let look =
            |r: &dcs_repo::RepoFiles| ground_control(&dcs_repo::settings::mission(r).unwrap());
        let g = look(&repo);
        assert_eq!(
            (g.roles["instructor"]["blue"], g.roles["observer"]["red"]),
            (2, 0)
        );
        assert_eq!(g.locked["instructor"], ["blue"]);
        complete_ground_control(&mut repo).unwrap();
        let g = look(&repo);
        assert_eq!(g.roles["instructor"]["blue"], 2, "what is there stays");
        assert_eq!(g.locked["instructor"], ["blue"]);
        assert_eq!(repo.text(file).unwrap().matches("neutrals = 0").count(), 4);

        let ok = |p: &[&str], v: Option<Value>| check_ground_control(p, v.as_ref()).is_ok();
        let roles = |r, s, n| ok(&["groundControl", "roles", r, s], Some(Value::Int(n)));
        assert!(roles("artillery_commander", "red", 3) && roles("instructor", "neutrals", 0));
        assert!(!roles("instructor", "blue", 101) && !roles("instructor", "blue", -1));
        assert!(!roles("commander", "blue", 1) && !roles("instructor", "green", 1));
        let password = ["groundControl", "passwords", "instructor", "blue"];
        assert!(ok(&password, None));
        assert!(!ok(&password, Some(Value::Str("secret".into()))));
        assert!(!ok(&["groundControl"], None), "not all at once");
    }

    #[test]
    fn settings_json_round_trip() {
        let lua = dcs_lua::parse_value(
            r#"{ qnh = 760.5, season = { temperature = 20 }, fog2 = { mode = 4, manual = { { time = 0, visibility = 1000, thickness = 100 } } }, enable_dust = false, halo = { preset = "off" } }"#,
        )
        .unwrap();
        let json = lua_to_json(&lua);
        assert_eq!(json["fog2"]["manual"][0]["visibility"], 1000);
        assert!(json_to_lua(&json).semantic_eq(&lua));
    }

    #[test]
    fn tile_paths() {
        assert_eq!(
            parse_tile_path("/Caucasus/-10/20.5/30/40/256/128"),
            Some(("Caucasus".to_owned(), [-10.0, 20.5, 30.0, 40.0], 256, 128))
        );
        assert_eq!(parse_tile_path("/Caucasus/0/0/10/10/5000/10"), None);
        assert_eq!(parse_tile_path("/Caucasus/10/0/0/10/256/256"), None);
        assert_eq!(parse_tile_path("/Caucasus/0/0/10"), None);
    }
}

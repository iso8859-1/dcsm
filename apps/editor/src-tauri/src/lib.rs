//! dcsm editor backend: the Tauri commands over [`dcs_api`].
//!
//! The open mission lives in [`AppState`]; the UI gets it as plain data
//! (`open_mission`), sends edits (`move_group`, `undo`, `redo`, `save`) and
//! gets back the changed groups. Terrain images come from the `terrain` URI
//! scheme:
//! `terrain://localhost/<theatre>/<west>/<south>/<east>/<north>/<width>/<height>`
//! (`http://terrain.localhost/...` on Windows), in map metres: east is DCS
//! `z` (mission `y`), north is DCS `x`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dcs_api as api;
use dcs_api::{
    AppState, BuildView, CountryView, EditResult, FeaturesView, HeightView, MissionView,
    ParkingArg, RuleEditArg, ScriptsView, SettingChange, SettingsView, StandArg, TemplatesView,
    TerrainView, TriggersView,
};
pub use dcs_api::{catalog, doc, git, mission_view, render};
use tauri::http::Response;

/// Tauri commands that pass their arguments on to the API function of the
/// same name, run off the main thread.
macro_rules! commands {
    ($(fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty;)*) => {$(
        #[tauri::command(async)]
        #[allow(clippy::too_many_arguments)]
        fn $name(state: tauri::State<'_, Arc<AppState>>, $($arg: $ty),*) -> $ret {
            api::$name(&state, $($arg),*)
        }
    )*};
}

type R<T> = Result<T, String>;

commands! {
    fn maps(dcs: Option<String>) -> R<Vec<String>>;
    fn current_mission() -> R<Option<MissionView>>;
    fn import_miz(miz: String) -> R<api::ImportView>;
    fn undo_import() -> R<MissionView>;
    fn discard_changes() -> R<MissionView>;
    fn open_mission(path: String) -> R<MissionView>;
    fn new_mission(name: String, folder: String, theatre: String) -> R<MissionView>;
    fn move_group(file: String, east: f64, north: f64, whole_route: bool) -> R<EditResult>;
    fn move_waypoint(file: String, index: usize, east: f64, north: f64) -> R<EditResult>;
    fn insert_waypoint(file: String, index: usize, east: f64, north: f64) -> R<EditResult>;
    fn delete_waypoint(file: String, index: usize) -> R<EditResult>;
    fn set_group_props(file: String, props: doc::GroupProps) -> R<EditResult>;
    fn set_unit_props(file: String, index: usize, props: doc::UnitProps) -> R<EditResult>;
    fn set_waypoint_props(file: String, index: usize, props: doc::WaypointProps) -> R<EditResult>;
    fn set_waypoint_type(
        file: String,
        index: usize,
        kind: doc::WaypointKind,
        airbase: Option<i64>,
    ) -> R<EditResult>;
    fn set_movement(file: String, index: usize, action: String) -> R<EditResult>;
    fn set_waypoint_option(
        file: String,
        index: usize,
        key: String,
        value: Option<api::options::OptionValue>,
        entry: Option<usize>,
    ) -> R<EditResult>;
    fn set_orbit(file: String, index: usize, orbit: Option<api::orbit::Orbit>) -> R<EditResult>;
    fn attack_options(file: String) -> R<api::attack::AttackOptions>;
    fn set_attack(
        file: String,
        index: usize,
        entry: Option<usize>,
        attack: Option<api::attack::Attack>,
    ) -> R<EditResult>;
    fn loadout_options(type_name: String) -> R<api::loadout::LoadoutOptions>;
    fn loadout_weight(file: String, index: usize) -> R<Option<api::loadout::Weight>>;
    fn set_payload(
        file: String,
        units: Vec<usize>,
        change: api::loadout::PayloadChange,
    ) -> R<EditResult>;
    fn radio_channels(file: String, index: usize) -> R<api::radio::Radios>;
    fn set_radio(
        file: String,
        units: Vec<usize>,
        change: api::radio::RadioChange,
    ) -> R<EditResult>;
    fn set_start(file: String, start: doc::Start, airbase: Option<i64>) -> R<EditResult>;
    fn mission_countries() -> R<Vec<CountryView>>;
    fn unit_types(country: String, category: String) -> R<Vec<catalog::TypeInfo>>;
    fn set_unit_type(file: String, index: usize, type_name: String) -> R<EditResult>;
    fn new_group(
        side: String,
        country: String,
        type_name: String,
        east: f64,
        north: f64,
        parking: Option<StandArg>,
    ) -> R<EditResult>;
    fn set_parking(file: String, airbase: i64, stands: Vec<doc::Stand>) -> R<EditResult>;
    fn duplicate_group(file: String, east: f64, north: f64, parking: Option<ParkingArg>) -> R<EditResult>;
    fn delete_group(file: String) -> R<EditResult>;
    fn add_unit(file: String, parking: Option<ParkingArg>, type_name: Option<String>) -> R<EditResult>;
    fn move_unit(file: String, index: usize, east: f64, north: f64) -> R<EditResult>;
    fn unit_modules() -> R<HashMap<String, String>>;
    fn remove_unit(file: String, index: usize) -> R<EditResult>;
    fn undo() -> R<EditResult>;
    fn redo() -> R<EditResult>;
    fn git_status() -> R<git::GitStatus>;
    fn git_init() -> R<git::GitStatus>;
    fn git_commit(message: String) -> R<(EditResult, git::GitStatus)>;
    fn save(to: Option<String>) -> R<EditResult>;
    fn build_miz(to: String, external_scripts: Option<bool>) -> R<BuildView>;
    fn mission_scripts() -> R<ScriptsView>;
    fn add_framework(key: String) -> R<ScriptsView>;
    fn remove_framework(key: String) -> R<ScriptsView>;
    fn new_script(name: String) -> R<ScriptsView>;
    fn remove_script_rule(index: usize) -> R<ScriptsView>;
    fn open_in_vscode(file: Option<String>) -> R<()>;
    fn mission_settings() -> R<SettingsView>;
    fn set_mission_settings(
        label: String,
        changes: Vec<SettingChange>,
        texts: Option<HashMap<String, String>>,
    ) -> R<SettingsView>;
    fn move_countries(moves: Vec<api::CountryMove>) -> R<EditResult>;
    fn mission_triggers() -> R<TriggersView>;
    fn mission_drawings() -> R<api::DrawingsView>;
    fn edit_drawings(label: String, ops: Vec<api::DrawingOp>) -> R<api::DrawingsView>;
    fn mission_zones() -> R<api::ZonesView>;
    fn edit_zones(label: String, ops: Vec<api::ZoneOp>) -> R<api::ZonesView>;
    fn drawing_icons(dcs: Option<String>) -> R<Vec<api::IconView>>;
    fn set_triggers(label: String, rules: Vec<RuleEditArg>) -> R<TriggersView>;
    fn templates() -> TemplatesView;
    fn save_template(
        file: String,
        radius: f64,
        name: String,
        description: String,
        to: String,
        replace: bool,
    ) -> R<TemplatesView>;
    fn delete_template(source: String, path: String) -> R<TemplatesView>;
    fn copy_template(source: String, path: String, to: String, replace: bool) -> R<TemplatesView>;
    fn place_template(
        source: String,
        path: String,
        side: String,
        country: String,
        east: f64,
        north: f64,
        turn: f64,
    ) -> R<EditResult>;
    fn map_features(
        theatre: String,
        west: f64,
        south: f64,
        east: f64,
        north: f64,
        tolerance: f64,
        objects: bool,
    ) -> R<FeaturesView>;
    fn terrain_info(theatre: String) -> R<TerrainView>;
    fn map_status(theatre: String, dcs: Option<String>) -> R<api::MapStatusView>;
    fn open_3d(theatre: String, dcs: Option<String>) -> R<api::View3d>;
    fn exports_status(dcs: Option<String>, saved: Option<String>) -> R<api::ExportsView>;
    fn set_hook(install: bool, saved: Option<String>) -> R<()>;
    fn export_mission(
        theatre: String,
        kind: String,
        saved: Option<String>,
    ) -> R<Option<api::ExportMissionView>>;
    fn import_exports(saved: Option<String>) -> R<Vec<String>>;
    fn terrain_height(theatre: String, east: f64, north: f64) -> R<Option<HeightView>>;
}

/// The editor's MCP server, once started.
#[derive(Default)]
struct Mcp(Mutex<Option<Arc<dcs_mcp::Server>>>);

/// The address of the editor's MCP server: `DCSM_MCP_PORT` or 7457.
fn mcp_addr() -> String {
    let port = std::env::var("DCSM_MCP_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(7457);
    format!("127.0.0.1:{port}")
}

/// Roads, railways and map objects of an area, in binary (see
/// `api::map_features_bin`): it arrives as an ArrayBuffer.
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn map_features_bin(
    state: tauri::State<'_, Arc<AppState>>,
    theatre: String,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    tolerance: f64,
    objects: bool,
) -> Result<tauri::ipc::Response, String> {
    api::map_features_bin(
        &state, theatre, west, south, east, north, tolerance, objects,
    )
    .map(tauri::ipc::Response::new)
}

#[tauri::command(async)]
fn file_modified(path: String) -> Option<u64> {
    api::file_modified(path)
}

/// Switches the MCP server on or off: its address, or `None` when off. It
/// starts when first switched on, which the UI does unless the user
/// switched it off.
#[tauri::command(async)]
fn set_mcp(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    mcp: tauri::State<'_, Mcp>,
    on: bool,
) -> Result<Option<String>, String> {
    let mut server = mcp.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = &*server {
        s.pause(!on);
    } else if on {
        *server = Some(start_mcp(&app, state.inner().clone())?);
    }
    Ok(on.then(|| format!("http://{}/mcp", mcp_addr())))
}

/// Starts the MCP server on the editor's open mission. After each edit an
/// LLM makes, the UI gets `mcp-edit` (the tool's name) and reloads.
fn start_mcp(app: &tauri::AppHandle, state: Arc<AppState>) -> Result<Arc<dcs_mcp::Server>, String> {
    use tauri::Emitter;
    let addr = mcp_addr();
    // Bind first, to report a taken port.
    std::net::TcpListener::bind(&addr)
        .map_err(|e| format!("MCP server not started: {addr} is in use ({e})"))?;
    let emitter = app.clone();
    let server = Arc::new(dcs_mcp::Server::new(state).live().on_edit(move |tool| {
        let _ = emitter.emit("mcp-edit", tool.to_owned());
    }));
    let serving = server.clone();
    std::thread::spawn(move || {
        if let Err(e) = dcs_mcp::serve_http(serving, &addr) {
            eprintln!("MCP server stopped: {e}");
        }
    });
    Ok(server)
}

#[tauri::command(async)]
fn waypoint_options(category: String) -> R<Vec<api::options::OptionInfo>> {
    api::waypoint_options(&category)
}

#[tauri::command(async)]
fn trigger_catalog() -> &'static api::triggers::Catalog {
    api::trigger_catalog()
}

/// Reads a map from the DCS install; `read-map` events tell how far it is
/// and how it ended. An error only if it could not start.
#[tauri::command(async)]
fn read_map(state: tauri::State<'_, Arc<AppState>>, theatre: String, dcs: Option<String>) -> R<()> {
    api::begin_read_map(&state, theatre, dcs)?.run();
    Ok(())
}

/// The viewshed as bytes (see [`api::line_of_sight`]).
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn line_of_sight(
    state: tauri::State<'_, Arc<AppState>>,
    theatre: String,
    east: f64,
    north: f64,
    eye: f64,
    target: f64,
    radius: f64,
    curvature: Option<f64>,
    forest: bool,
    dcs: Option<String>,
) -> R<tauri::ipc::Response> {
    api::line_of_sight(
        &state, theatre, east, north, eye, target, radius, curvature, forest, dcs,
    )
    .map(tauri::ipc::Response::new)
}

/// An icon or the font of the DCS install, as bytes.
#[tauri::command(async)]
fn drawing_file(kind: String, name: String, dcs: Option<String>) -> R<tauri::ipc::Response> {
    api::drawing_file(&kind, &name, dcs).map(tauri::ipc::Response::new)
}

pub fn run() {
    use tauri::Manager;
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::new(AppState::new(dcs_terrain::cache::default_root())))
        .manage(Mcp::default())
        .setup(|app| {
            let state = app.state::<Arc<AppState>>().inner().clone();
            // The button's and an LLM's.
            let emitter = app.handle().clone();
            state.on_map_read(move |view| {
                use tauri::Emitter;
                let _ = emitter.emit("read-map", view);
            });
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("terrain", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let path = request.uri().path().to_owned();
            std::thread::spawn(move || {
                let state = app.state::<Arc<AppState>>();
                let (status, mime, body) = api::tile_response(&state, &path);
                responder.respond(
                    Response::builder()
                        .status(status)
                        .header("Content-Type", mime)
                        .header("Access-Control-Allow-Origin", "*")
                        .body(body)
                        .unwrap(),
                );
            });
        })
        .invoke_handler(tauri::generate_handler![
            maps,
            open_3d,
            exports_status,
            set_hook,
            export_mission,
            import_exports,
            current_mission,
            import_miz,
            undo_import,
            discard_changes,
            file_modified,
            set_mcp,
            open_mission,
            new_mission,
            move_group,
            move_waypoint,
            insert_waypoint,
            delete_waypoint,
            set_group_props,
            set_unit_props,
            set_waypoint_props,
            waypoint_options,
            set_waypoint_option,
            set_orbit,
            set_waypoint_type,
            set_movement,
            attack_options,
            set_attack,
            loadout_options,
            loadout_weight,
            set_payload,
            radio_channels,
            set_radio,
            set_start,
            set_parking,
            build_miz,
            mission_scripts,
            mission_settings,
            trigger_catalog,
            templates,
            save_template,
            delete_template,
            copy_template,
            place_template,
            mission_triggers,
            mission_drawings,
            edit_drawings,
            mission_zones,
            edit_zones,
            drawing_icons,
            drawing_file,
            set_triggers,
            set_mission_settings,
            move_countries,
            line_of_sight,
            add_framework,
            remove_framework,
            new_script,
            remove_script_rule,
            open_in_vscode,
            map_features,
            map_features_bin,
            move_unit,
            unit_modules,
            mission_countries,
            unit_types,
            set_unit_type,
            new_group,
            duplicate_group,
            delete_group,
            add_unit,
            remove_unit,
            undo,
            redo,
            save,
            git_status,
            git_init,
            git_commit,
            terrain_info,
            map_status,
            read_map,
            terrain_height
        ])
        .run(tauri::generate_context!())
        .expect("error while running the dcsm editor");
}

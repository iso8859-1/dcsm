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
        fn $name(state: tauri::State<'_, AppState>, $($arg: $ty),*) -> $ret {
            api::$name(&state, $($arg),*)
        }
    )*};
}

type R<T> = Result<T, String>;

commands! {
    fn theatres() -> R<Vec<String>>;
    fn open_mission(path: String) -> R<MissionView>;
    fn move_group(file: String, east: f64, north: f64, whole_route: bool) -> R<EditResult>;
    fn move_waypoint(file: String, index: usize, east: f64, north: f64) -> R<EditResult>;
    fn insert_waypoint(file: String, index: usize, east: f64, north: f64) -> R<EditResult>;
    fn delete_waypoint(file: String, index: usize) -> R<EditResult>;
    fn set_group_props(file: String, props: doc::GroupProps) -> R<EditResult>;
    fn set_unit_props(file: String, index: usize, props: doc::UnitProps) -> R<EditResult>;
    fn set_waypoint_props(file: String, index: usize, props: doc::WaypointProps) -> R<EditResult>;
    fn set_start(file: String, start: doc::Start) -> R<EditResult>;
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
    fn mission_triggers() -> R<TriggersView>;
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
    fn terrain_height(theatre: String, east: f64, north: f64) -> R<Option<HeightView>>;
}

#[tauri::command(async)]
fn trigger_catalog() -> &'static api::triggers::Catalog {
    api::trigger_catalog()
}

/// The viewshed as bytes (see [`api::line_of_sight`]).
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn line_of_sight(
    state: tauri::State<'_, AppState>,
    theatre: String,
    east: f64,
    north: f64,
    eye: f64,
    target: f64,
    radius: f64,
    curvature: Option<f64>,
) -> R<tauri::ipc::Response> {
    api::line_of_sight(&state, theatre, east, north, eye, target, radius, curvature)
        .map(tauri::ipc::Response::new)
}

pub fn run() {
    use tauri::Manager;
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new(dcs_terrain::cache::default_root()))
        .register_asynchronous_uri_scheme_protocol("terrain", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let path = request.uri().path().to_owned();
            std::thread::spawn(move || {
                let state = app.state::<AppState>();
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
            theatres,
            open_mission,
            move_group,
            move_waypoint,
            insert_waypoint,
            delete_waypoint,
            set_group_props,
            set_unit_props,
            set_waypoint_props,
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
            set_triggers,
            set_mission_settings,
            line_of_sight,
            add_framework,
            remove_framework,
            new_script,
            remove_script_rule,
            open_in_vscode,
            map_features,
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
            terrain_height
        ])
        .run(tauri::generate_context!())
        .expect("error while running the dcsm editor");
}

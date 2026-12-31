//! The export missions and the hook, for what a map's files do not tell
//! (see [`dcs_terrain::jobs`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use dcs_terrain::cache::Cache;
use dcs_terrain::jobs::{self, HookState};
use serde::Serialize;

use crate::AppState;

#[derive(Serialize, Debug)]
pub struct ExportsView {
    /// DCS's folder in Saved Games; without it nothing else works.
    pub saved_games: Option<String>,
    /// `missing`, `old` or `current`.
    pub hook: &'static str,
    /// Whether mission scripts may write files, which the missions must; not
    /// known if DCS was not found.
    pub io: Option<bool>,
    /// The file that decides that.
    pub scripting: Option<String>,
    /// Export files to import.
    pub waiting: usize,
}

/// An export mission written for DCS.
#[derive(Serialize, Debug)]
pub struct ExportMissionView {
    pub path: String,
    /// About how long it runs, if that can be told.
    pub seconds: Option<f64>,
}

fn saved_games(given: Option<String>) -> Result<PathBuf, String> {
    match given.map(PathBuf::from) {
        Some(p) if !p.is_dir() => Err(format!("{} is not a folder", p.display())),
        given => jobs::saved_games(given)
            .map_err(|_| "DCS's folder in Saved Games was not found".to_owned()),
    }
}

/// How things stand; `dcs` and `saved` are the DCS folders, if not the usual ones.
pub fn exports_status(
    _: &AppState,
    dcs: Option<String>,
    saved: Option<String>,
) -> Result<ExportsView, String> {
    let saved = saved_games(saved).ok();
    let dcs = dcs_terrain::read::dcs_install(dcs.as_deref().map(Path::new)).ok();
    Ok(ExportsView {
        hook: match saved.as_deref().map(jobs::hook_state) {
            None | Some(HookState::Missing) => "missing",
            Some(HookState::Old) => "old",
            Some(HookState::Current) => "current",
        },
        waiting: saved.as_deref().map_or(0, jobs::waiting),
        saved_games: saved.map(|p| p.display().to_string()),
        io: dcs.as_deref().and_then(|d| jobs::io_allowed(d).ok()),
        scripting: dcs.map(|d| {
            let file = d.join("Scripts").join("MissionScripting.lua");
            file.display().to_string()
        }),
    })
}

/// Installs (or updates) or removes the hook.
pub fn set_hook(_: &AppState, install: bool, saved: Option<String>) -> Result<(), String> {
    jobs::hook(&saved_games(saved)?, !install, &mut |_| {}).map_err(|e| e.to_string())
}

/// Writes an export mission of a map: its `overview` (airfields, helipads and,
/// with the hook, unit types), `everything` else not known yet, or `geo`
/// (latitude and longitude). `None` if there is nothing left to export.
pub fn export_mission(
    state: &AppState,
    theatre: String,
    kind: String,
    saved: Option<String>,
) -> Result<Option<ExportMissionView>, String> {
    let root = state.cache_root.as_ref().ok_or("no cache folder")?;
    let (cache, saved) = (Cache::new(root), saved_games(saved)?);
    // Also refuses names that are no folder names.
    cache.grid_files(&theatre).map_err(|e| e.to_string())?;
    let quiet = &mut |_| {};
    let written = match kind.as_str() {
        "overview" => jobs::overview_mission(&saved, &theatre, None).map(Some),
        "everything" => jobs::everything_mission(&cache, &saved, &theatre, false, None, quiet),
        "geo" => jobs::geo_mission(&cache, &saved, &theatre, None, quiet).map(Some),
        _ => return Err(format!("no export mission {kind}")),
    };
    let written = written.map_err(|e| e.to_string())?;
    Ok(written.map(|w| ExportMissionView {
        path: w.path.display().to_string(),
        seconds: w.seconds,
    }))
}

/// Moves finished exports into the cache: what was imported or skipped.
pub fn import_exports(state: &AppState, saved: Option<String>) -> Result<Vec<String>, String> {
    let root = state.cache_root.as_ref().ok_or("no cache folder")?;
    let saved = saved_games(saved)?;
    // Not while a map is read into the same files.
    if state.reading.swap(true, Ordering::SeqCst) {
        return Err("a map is being read: import when that is done".to_owned());
    }
    let mut said = Vec::new();
    let result = jobs::import(&Cache::new(root), &saved, &mut |t| said.push(t));
    // Also after an error: some of it may be new.
    state.forget_all();
    state.reading.store(false, Ordering::SeqCst);
    if let Err(e) = result {
        said.push(format!("stopped: {e}"));
        return Err(said.join("\n"));
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_mission_import() {
        let top = std::env::temp_dir().join(format!("dcsm-exports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let saved = top.join("saved");
        std::fs::create_dir_all(&saved).unwrap();
        let state = AppState::new(Some(top.join("cache")));
        let at = || Some(saved.display().to_string());
        let status = || exports_status(&state, Some("nowhere".to_owned()), at()).unwrap();
        assert_eq!((status().hook, status().io), ("missing", None));
        set_hook(&state, true, at()).unwrap();
        assert_eq!(status().hook, "current");
        set_hook(&state, false, at()).unwrap();
        assert_eq!(status().hook, "missing");

        let mission = |map: &str, kind: &str| export_mission(&state, map.into(), kind.into(), at());
        let w = mission("Test", "overview").unwrap().unwrap();
        assert!(Path::new(&w.path).is_file());
        assert!(mission("Test", "geo").unwrap_err().contains("read the map"));
        assert!(mission("../Test", "overview").is_err());

        // The unit list of the hook is used at once.
        assert!(state.catalog().unwrap().countries.is_empty());
        std::fs::write(
            saved.join("dcsm-terrain/units.lua"),
            "units = { types = {}, countries = { { id = 2, name = \"USA\" } } }",
        )
        .unwrap();
        assert_eq!(status().waiting, 1);
        let said = import_exports(&state, at()).unwrap();
        assert!(said.len() == 1 && said[0].starts_with("imported units.lua"));
        assert_eq!(state.catalog().unwrap().countries.len(), 1);
        assert_eq!(status().waiting, 0);

        // So is what aircraft carry.
        assert!(!state.weapons().unwrap().options("F-16C_50").known);
        std::fs::write(
            saved.join("dcsm-terrain/weapons.lua"),
            "-- a note\nweapons = { types = { [\"F-16C_50\"] = { data = {}, pylons = {} } } }",
        )
        .unwrap();
        assert_eq!(status().waiting, 1);
        let said = import_exports(&state, at()).unwrap();
        assert_eq!(
            said,
            ["imported weapons.lua: 0 weapons for 1 aircraft types"]
        );
        assert!(state.weapons().unwrap().options("F-16C_50").known);
        std::fs::remove_dir_all(&top).unwrap();
    }
}

//! The open mission: its repository files, its groups, and the undo/redo
//! history of edits.
//!
//! An edit stores the groups it changed before and after, not how to reverse
//! it: undo restores the exact earlier values, so a file that is edited and
//! then undone saves byte for byte as before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use dcs_model::{Category, Group, Waypoint};
use dcs_repo::{LocalState, RepoFiles, RepoGroup};

/// Where the mission came from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A mission repository folder: saving writes back to it.
    Repo(PathBuf),
    /// A `.miz` file: saving needs a folder for a new repository.
    Miz(PathBuf),
}

#[derive(Debug, Clone)]
struct Edit {
    id: u64,
    label: String,
    /// `(file, before, after)` per changed group.
    changes: Vec<(String, Group, Group)>,
}

pub struct Document {
    pub source: Source,
    pub theatre: String,
    repo: RepoFiles,
    /// Only for a mission imported from a `.miz`: its local editor state.
    local: Option<LocalState>,
    /// Groups by repository file.
    groups: BTreeMap<String, RepoGroup>,
    /// Groups as last saved (or loaded), to write only what changed.
    saved: BTreeMap<String, Group>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    next_id: u64,
    /// Id of the newest applied edit at the last save (0: none).
    saved_edit: u64,
}

/// A waypoint at an airfield, FARP or ship: moving it would break the link.
pub fn waypoint_linked(p: &Waypoint) -> bool {
    let linked = ["airdromeId", "helipadId", "linkUnit"]
        .iter()
        .any(|k| p.extra.get(*k).is_some());
    let kind = p.kind.as_deref().unwrap_or("");
    let at_base = kind.starts_with("TakeOff") && !kind.starts_with("TakeOffGround");
    linked || at_base
}

/// Why a group cannot be moved, if it cannot.
pub fn locked(group: &Group) -> Option<String> {
    let first = group.route.as_ref()?.points.first()?;
    waypoint_linked(first).then(|| {
        "starts at an airfield, FARP or ship: moving it would detach it from its parking spot \
         (not supported yet)"
            .to_owned()
    })
}

/// Movement actions of ground units and ships, kept for new waypoints.
const MOVE_ACTIONS: &[&str] = &[
    "Off Road",
    "On Road",
    "Cone",
    "Rank",
    "Diamond",
    "Vee",
    "EchelonL",
    "EchelonR",
    "Custom",
    "On Railroads",
];

/// A new waypoint at `(x, y)` (mission coordinates), with altitude and speed
/// from `like`: what the DCS editor writes for a new turning point, with an
/// empty task list. Names, tasks and links of `like` are not copied.
fn new_waypoint(category: Category, like: &Waypoint, x: f64, y: f64) -> Waypoint {
    let action = match category {
        Category::Plane | Category::Helicopter => "Turning Point",
        _ => like
            .action
            .as_deref()
            .filter(|a| MOVE_ACTIONS.contains(a))
            .unwrap_or("Off Road"),
    };
    let mut extra = Table::default();
    extra.insert("ETA", Value::Int(0));
    extra.insert("ETA_locked", Value::Bool(false));
    extra.insert("speed_locked", Value::Bool(true));
    extra.insert("formation_template", Value::Str(String::new()));
    let mut combo = Table::default();
    combo.insert("id", Value::Str("ComboTask".to_owned()));
    let mut params = Table::default();
    params.insert("tasks", Value::Table(Table::default()));
    combo.insert("params", Value::Table(params));
    extra.insert("task", Value::Table(combo));
    Waypoint {
        x,
        y,
        alt: like.alt,
        alt_type: like.alt_type.clone(),
        speed: like.speed,
        kind: Some("Turning Point".to_owned()),
        action: Some(action.to_owned()),
        name: None,
        extra,
    }
}

fn move_group(group: &Group, de: f64, dn: f64, whole_route: bool) -> Group {
    let mut g = group.clone();
    for u in &mut g.units {
        u.x += dn;
        u.y += de;
    }
    if let Some(x) = &mut g.x {
        *x += dn;
    }
    if let Some(y) = &mut g.y {
        *y += de;
    }
    if let Some(route) = &mut g.route {
        let n = if whole_route { route.points.len() } else { 1 };
        for p in route.points.iter_mut().take(n) {
            p.x += dn;
            p.y += de;
        }
    }
    g
}

impl Document {
    /// Opens a mission repository folder or a `.miz` file.
    pub fn open(path: &Path) -> Result<Document, String> {
        let (source, repo, local) = if path.is_dir() {
            let repo = RepoFiles::load(path).map_err(|e| e.to_string())?;
            (Source::Repo(path.to_owned()), repo, None)
        } else {
            let miz = dcs_miz::Miz::open(path).map_err(|e| e.to_string())?;
            let (repo, local) = dcs_repo::import(&miz, None).map_err(|e| e.to_string())?;
            (Source::Miz(path.to_owned()), repo, Some(local))
        };
        let theatre = repo.theatre().unwrap_or("Caucasus").to_owned();
        let groups: BTreeMap<String, RepoGroup> = dcs_repo::groups(&repo)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|g| (g.path.clone(), g))
            .collect();
        let saved = groups
            .iter()
            .map(|(f, g)| (f.clone(), g.group.clone()))
            .collect();
        Ok(Document {
            source,
            theatre,
            repo,
            local,
            groups,
            saved,
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            saved_edit: 0,
        })
    }

    pub fn groups(&self) -> impl Iterator<Item = &RepoGroup> {
        self.groups.values()
    }

    pub fn group(&self, file: &str) -> Option<&RepoGroup> {
        self.groups.get(file)
    }

    /// Moves a group by `de` metres east and `dn` north: its units, its
    /// position and its first waypoint, or its whole route.
    /// Returns the changed file.
    pub fn move_group(
        &mut self,
        file: &str,
        de: f64,
        dn: f64,
        whole_route: bool,
    ) -> Result<String, String> {
        let g = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?;
        if let Some(reason) = locked(&g.group) {
            return Err(format!("{}: {reason}", g.group.name));
        }
        let before = g.group.clone();
        let after = move_group(&before, de, dn, whole_route);
        let label = format!("Move {}", before.name);
        self.apply(label, vec![(file.to_owned(), before, after)]);
        Ok(file.to_owned())
    }

    /// Changes a group's route with `f`, as one edit.
    fn edit_route(
        &mut self,
        file: &str,
        label: impl FnOnce(&Group) -> String,
        f: impl FnOnce(Category, &mut Vec<Waypoint>) -> Result<(), String>,
    ) -> Result<String, String> {
        let g = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?;
        let before = g.group.clone();
        let mut after = before.clone();
        let route = after
            .route
            .as_mut()
            .ok_or_else(|| format!("{} has no route", before.name))?;
        f(g.category, &mut route.points).map_err(|e| format!("{}: {e}", before.name))?;
        let label = label(&before);
        self.apply(label, vec![(file.to_owned(), before, after)]);
        Ok(file.to_owned())
    }

    /// Moves waypoint `index` (not the first: that moves the group) to
    /// `(east, north)`.
    pub fn move_waypoint(
        &mut self,
        file: &str,
        index: usize,
        east: f64,
        north: f64,
    ) -> Result<String, String> {
        self.edit_route(
            file,
            |g| format!("Move waypoint {index} of {}", g.name),
            |_, points| {
                if index == 0 {
                    return Err("the first waypoint moves with the group".to_owned());
                }
                let p = points
                    .get_mut(index)
                    .ok_or(format!("no waypoint {index}"))?;
                if waypoint_linked(p) {
                    return Err(format!(
                        "waypoint {index} is at an airfield, FARP or ship (not supported yet)"
                    ));
                }
                p.x = north;
                p.y = east;
                Ok(())
            },
        )
    }

    /// Inserts a new waypoint at `index` (1 to the number of waypoints:
    /// that many is at the end) at `(east, north)`.
    pub fn insert_waypoint(
        &mut self,
        file: &str,
        index: usize,
        east: f64,
        north: f64,
    ) -> Result<String, String> {
        self.edit_route(
            file,
            |g| format!("Add waypoint {index} to {}", g.name),
            |category, points| {
                if index == 0 || index > points.len() {
                    return Err(format!("cannot insert a waypoint at {index}"));
                }
                // Altitude and speed from the waypoint before, unless that is
                // a take-off: then from the one after, if any.
                let before = &points[index - 1];
                let like = match points.get(index) {
                    Some(after) if waypoint_linked(before) => after,
                    _ => before,
                };
                let p = new_waypoint(category, like, north, east);
                points.insert(index, p);
                Ok(())
            },
        )
    }

    /// Deletes waypoint `index` (not the first).
    pub fn delete_waypoint(&mut self, file: &str, index: usize) -> Result<String, String> {
        self.edit_route(
            file,
            |g| format!("Delete waypoint {index} of {}", g.name),
            |_, points| {
                if index == 0 {
                    return Err("the first waypoint cannot be deleted".to_owned());
                }
                if index >= points.len() {
                    return Err(format!("no waypoint {index}"));
                }
                points.remove(index);
                Ok(())
            },
        )
    }

    fn apply(&mut self, label: String, changes: Vec<(String, Group, Group)>) {
        for (file, _, after) in &changes {
            if let Some(g) = self.groups.get_mut(file) {
                g.group = after.clone();
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Edit { id, label, changes });
        self.redo.clear();
    }

    /// Undoes the newest edit; returns the changed files.
    pub fn undo(&mut self) -> Vec<String> {
        let Some(edit) = self.undo.pop() else {
            return Vec::new();
        };
        let files = self.set(edit.changes.iter().map(|(f, before, _)| (f, before)));
        self.redo.push(edit);
        files
    }

    /// Redoes the newest undone edit; returns the changed files.
    pub fn redo(&mut self) -> Vec<String> {
        let Some(edit) = self.redo.pop() else {
            return Vec::new();
        };
        let files = self.set(edit.changes.iter().map(|(f, _, after)| (f, after)));
        self.undo.push(edit);
        files
    }

    fn set<'a>(&mut self, values: impl Iterator<Item = (&'a String, &'a Group)>) -> Vec<String> {
        values
            .map(|(file, group)| {
                if let Some(g) = self.groups.get_mut(file) {
                    g.group = group.clone();
                }
                file.clone()
            })
            .collect()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// Unsaved changes?
    pub fn dirty(&self) -> bool {
        self.undo.last().map_or(0, |e| e.id) != self.saved_edit
    }

    /// Saves to the repository folder it came from, or for a `.miz` to `to`
    /// (a new or empty folder). Writes only the group files that changed.
    /// Returns the number of files written.
    pub fn save(&mut self, to: Option<&Path>) -> Result<usize, String> {
        let root = match (&self.source, to) {
            (_, Some(to)) => {
                let empty = std::fs::read_dir(to).map_or(true, |mut d| d.next().is_none());
                if !empty && !RepoFiles::is_repo(to) {
                    return Err(format!(
                        "{} is not empty and not a mission repository",
                        to.display()
                    ));
                }
                to.to_owned()
            }
            (Source::Repo(root), None) => root.clone(),
            (Source::Miz(_), None) => {
                return Err("a mission from a .miz needs a folder to save to".to_owned());
            }
        };
        let mut written = 0;
        for (file, g) in &self.groups {
            if self.saved.get(file) != Some(&g.group) || to.is_some() {
                self.repo
                    .insert(file.clone(), dcs_repo::group_file(&g.group));
                written += 1;
            }
        }
        let new_repo = to.is_some() && !RepoFiles::is_repo(&root);
        if new_repo || written > 0 {
            self.repo.save(&root).map_err(|e| e.to_string())?;
        }
        if let Some(local) = &self.local
            && to.is_some()
        {
            local.save(&root).map_err(|e| e.to_string())?;
        }
        if new_repo {
            // Keeps the local state (.dcsm/) out of git, also when the folder
            // is inside a git repository already.
            dcs_repo::ensure_git_files(&root).map_err(|e| e.to_string())?;
        }
        self.saved = self
            .groups
            .iter()
            .map(|(f, g)| (f.clone(), g.group.clone()))
            .collect();
        self.saved_edit = self.undo.last().map_or(0, |e| e.id);
        self.source = Source::Repo(root);
        self.local = None;
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with one plane group in the air and one at an airfield.
    fn repo_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dcsm-editor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut repo = RepoFiles::default();
        repo.insert(dcs_repo::MANIFEST, "format = 1\n");
        repo.insert("files/theatre", "Caucasus");
        let air = dcs_lua::parse_value(
            r#"{ name = "Air", groupId = 1, x = 100, y = 200,
                 units = { { name = "Air-1", unitId = 1, type = "F-16C_50", x = 100, y = 200 } },
                 route = { points = {
                   { x = 100, y = 200, alt = 3000, type = "Turning Point" },
                   { x = 5000, y = 6000, alt = 3000, type = "Turning Point" } } } }"#,
        )
        .unwrap();
        let parked = dcs_lua::parse_value(
            r#"{ name = "Parked", groupId = 2, x = 0, y = 0,
                 units = { { name = "Parked-1", unitId = 2, type = "F-16C_50", x = 0, y = 0 } },
                 route = { points = {
                   { x = 0, y = 0, alt = 30, type = "TakeOffParking", airdromeId = 25 } } } }"#,
        )
        .unwrap();
        for (file, v) in [("Air", air), ("Parked", parked)] {
            let g = Group::from_table(v.as_table().unwrap().clone()).unwrap();
            repo.insert(
                format!("groups/blue/usa/plane/{file}.lua"),
                dcs_repo::group_file(&g),
            );
        }
        repo.save(&dir).unwrap();
        dir
    }

    const AIR: &str = "groups/blue/usa/plane/Air.lua";
    const PARKED: &str = "groups/blue/usa/plane/Parked.lua";

    #[test]
    fn move_undo_redo_save() {
        let dir = repo_dir("move");
        let original = std::fs::read(dir.join(AIR)).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        assert!(!doc.dirty());

        doc.move_group(AIR, 0.1, 0.2, false).unwrap();
        let g = &doc.group(AIR).unwrap().group;
        assert_eq!((g.units[0].x, g.units[0].y), (100.2, 200.1));
        assert_eq!((g.x, g.y), (Some(100.2), Some(200.1)));
        let points = &g.route.as_ref().unwrap().points;
        assert_eq!((points[0].x, points[0].y), (100.2, 200.1));
        assert_eq!(
            (points[1].x, points[1].y),
            (5000.0, 6000.0),
            "later waypoints stay"
        );
        assert!(doc.dirty());
        assert_eq!(doc.undo_label(), Some("Move Air"));

        // Undo restores the exact values: nothing to write.
        assert_eq!(doc.undo(), vec![AIR.to_owned()]);
        assert!(!doc.dirty());
        assert_eq!(doc.save(None).unwrap(), 0);
        assert_eq!(std::fs::read(dir.join(AIR)).unwrap(), original);

        // Redo and save: only the moved group's file changes.
        let parked = std::fs::read(dir.join(PARKED)).unwrap();
        doc.redo();
        assert!(doc.dirty());
        assert_eq!(doc.save(None).unwrap(), 1);
        assert!(!doc.dirty());
        assert_ne!(std::fs::read(dir.join(AIR)).unwrap(), original);
        assert_eq!(std::fs::read(dir.join(PARKED)).unwrap(), parked);
        let reopened = Document::open(&dir).unwrap();
        assert_eq!(reopened.group(AIR).unwrap().group.units[0].x, 100.2);

        // Undo after saving makes it dirty again, and saving restores the file.
        doc.undo();
        assert!(doc.dirty());
        assert_eq!(doc.save(None).unwrap(), 1);
        assert_eq!(std::fs::read(dir.join(AIR)).unwrap(), original);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn whole_route_and_new_edits_clear_redo() {
        let dir = repo_dir("route");
        let mut doc = Document::open(&dir).unwrap();
        doc.move_group(AIR, 10.0, 0.0, true).unwrap();
        let points = &doc.group(AIR).unwrap().group.route.as_ref().unwrap().points;
        assert_eq!(points[1].y, 6010.0);
        doc.undo();
        assert_eq!(doc.redo_label(), Some("Move Air"));
        doc.move_group(AIR, 0.0, 5.0, false).unwrap();
        assert_eq!(doc.redo_label(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn waypoints_move_insert_delete() {
        let dir = repo_dir("waypoints");
        let original = std::fs::read(dir.join(AIR)).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        let points = |doc: &Document| doc.group(AIR).unwrap().group.route.clone().unwrap().points;

        assert!(doc.move_waypoint(AIR, 0, 1.0, 1.0).is_err());
        doc.move_waypoint(AIR, 1, 7000.0, 8000.0).unwrap();
        assert_eq!((points(&doc)[1].x, points(&doc)[1].y), (8000.0, 7000.0));
        assert_eq!(doc.undo_label(), Some("Move waypoint 1 of Air"));

        // Insert between 0 and 1: altitude and speed of waypoint 0, no name.
        doc.insert_waypoint(AIR, 1, 300.0, 400.0).unwrap();
        let p = points(&doc);
        assert_eq!(p.len(), 3);
        assert_eq!((p[1].x, p[1].y, p[1].alt), (400.0, 300.0, Some(3000.0)));
        assert_eq!(p[1].kind.as_deref(), Some("Turning Point"));
        assert_eq!(p[1].action.as_deref(), Some("Turning Point"));
        assert!(p[1].extra.get("task").is_some());
        assert_eq!(p[2].x, 8000.0);
        // Append at the end.
        doc.insert_waypoint(AIR, 3, 0.0, 0.0).unwrap();
        assert_eq!(points(&doc).len(), 4);
        assert!(doc.insert_waypoint(AIR, 5, 0.0, 0.0).is_err());
        assert!(doc.insert_waypoint(AIR, 0, 0.0, 0.0).is_err());

        assert!(doc.delete_waypoint(AIR, 0).is_err());
        doc.delete_waypoint(AIR, 1).unwrap();
        assert_eq!(points(&doc).len(), 3);
        assert_eq!(points(&doc)[1].x, 8000.0);

        // All undone: the file is as before.
        while doc.undo_label().is_some() {
            doc.undo();
        }
        assert_eq!(doc.save(None).unwrap(), 0);
        assert_eq!(std::fs::read(dir.join(AIR)).unwrap(), original);
        // A saved new waypoint survives a reload.
        doc.insert_waypoint(AIR, 2, 10.0, 20.0).unwrap();
        doc.save(None).unwrap();
        let again = Document::open(&dir).unwrap();
        assert_eq!(points(&again).len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn take_off_waypoints_take_altitude_from_the_next() {
        let dir = repo_dir("takeoff");
        let mut doc = Document::open(&dir).unwrap();
        // Parked has a single take-off waypoint (alt 30): append copies it,
        // there is nothing after it.
        doc.insert_waypoint(PARKED, 1, 5000.0, 5000.0).unwrap();
        let p = doc
            .group(PARKED)
            .unwrap()
            .group
            .route
            .clone()
            .unwrap()
            .points;
        assert_eq!(p[1].alt, Some(30.0));
        // Inserting before that one takes its altitude, not the take-off's.
        doc.move_waypoint(PARKED, 1, 5000.0, 5000.0).unwrap();
        let mut g = doc.group(PARKED).unwrap().group.clone();
        g.route.as_mut().unwrap().points[1].alt = Some(2000.0);
        doc.groups.get_mut(PARKED).unwrap().group = g;
        doc.insert_waypoint(PARKED, 1, 100.0, 100.0).unwrap();
        let p = doc
            .group(PARKED)
            .unwrap()
            .group
            .route
            .clone()
            .unwrap()
            .points;
        assert_eq!(p[1].alt, Some(2000.0));
        // The take-off waypoint itself is linked.
        assert!(doc.move_waypoint(PARKED, 0, 1.0, 1.0).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn groups_at_airfields_are_locked() {
        let dir = repo_dir("locked");
        let mut doc = Document::open(&dir).unwrap();
        let err = doc.move_group(PARKED, 10.0, 0.0, false).unwrap_err();
        assert!(err.contains("airfield"), "{err}");
        assert!(!doc.dirty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn miz_missions_save_as_a_new_repository() {
        let dir = repo_dir("miz");
        let mut doc = Document::open(&dir).unwrap();
        // Pretend it came from a .miz.
        doc.source = Source::Miz(dir.join("x.miz"));
        assert!(doc.save(None).is_err());
        let target = dir.with_extension("saved");
        let _ = std::fs::remove_dir_all(&target);
        doc.save(Some(&target)).unwrap();
        assert!(RepoFiles::is_repo(&target));
        assert_eq!(doc.source, Source::Repo(target.clone()));
        let again = Document::open(&target).unwrap();
        assert_eq!(again.groups().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&target).unwrap();
    }
}

//! The open mission: its repository files, its groups, and the undo/redo
//! history of edits.
//!
//! An edit stores the groups it changed before and after (with their files:
//! a rename changes the file), not how to reverse it: undo restores the exact
//! earlier values, so a file that is edited and then undone saves byte for
//! byte as before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use dcs_model::{Category, Group, Waypoint};
use dcs_repo::{LocalState, RepoFiles, RepoGroup};
use serde::Deserialize;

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
    /// `(before, after)` per changed group; the file may differ.
    changes: Vec<(RepoGroup, RepoGroup)>,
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

/// Skills of aircraft, and of ground units and ships.
const AIR_SKILLS: &[&str] = &[
    "Average",
    "Good",
    "High",
    "Excellent",
    "Random",
    "Player",
    "Client",
];
const GROUND_SKILLS: &[&str] = &["Average", "Good", "High", "Excellent", "Random"];

/// Group properties to change (unset fields stay).
#[derive(Deserialize, Debug, Default)]
pub struct GroupProps {
    pub name: Option<String>,
    pub hidden: Option<bool>,
    pub late_activation: Option<bool>,
    pub uncontrolled: Option<bool>,
    /// MHz.
    pub frequency: Option<f64>,
    /// 0 AM, 1 FM.
    pub modulation: Option<i64>,
}

/// Unit properties to change.
#[derive(Deserialize, Debug, Default)]
pub struct UnitProps {
    pub name: Option<String>,
    pub skill: Option<String>,
    /// Degrees, clockwise from north.
    pub heading: Option<f64>,
}

/// Waypoint properties to change.
#[derive(Deserialize, Debug, Default)]
pub struct WaypointProps {
    /// Empty removes the name.
    pub name: Option<String>,
    /// Metres.
    pub alt: Option<f64>,
    /// `BARO` or `RADIO`.
    pub alt_type: Option<String>,
    /// Metres per second.
    pub speed: Option<f64>,
}

/// Sets a field of `extra`. A field the group does not have yet is only
/// added for a value other than DCS's default, so no-op edits leave no trace.
fn set_extra(extra: &mut Table, key: &str, value: Value, default: Value) {
    if extra.get(key).is_some() || !value.semantic_eq(&default) {
        extra.insert(key, value);
    }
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
        self.change(file, |_, g| {
            if let Some(reason) = locked(&g.group) {
                return Err(reason);
            }
            let mut after = g.clone();
            after.group = move_group(&g.group, de, dn, whole_route);
            Ok((format!("Move {}", g.group.name), after))
        })
        .map(|_| file.to_owned())
    }

    /// Changes a group's route with `f`, as one edit.
    fn edit_route(
        &mut self,
        file: &str,
        label: impl FnOnce(&Group) -> String,
        f: impl FnOnce(Category, &mut Vec<Waypoint>) -> Result<(), String>,
    ) -> Result<String, String> {
        self.change(file, |_, g| {
            let mut after = g.clone();
            let route = after.group.route.as_mut().ok_or("it has no route")?;
            f(g.category, &mut route.points)?;
            Ok((label(&g.group), after))
        })
        .map(|_| file.to_owned())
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

    /// One edit of one group: `f` gets the document and the group, and
    /// returns the label and the group after the edit (its `path` may
    /// differ: a rename). Errors name the group. Returns the affected files.
    fn change(
        &mut self,
        file: &str,
        f: impl FnOnce(&Document, &RepoGroup) -> Result<(String, RepoGroup), String>,
    ) -> Result<Vec<String>, String> {
        let before = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?
            .clone();
        let (label, after) = f(self, &before).map_err(|e| format!("{}: {e}", before.group.name))?;
        if after.path == before.path && after.group == before.group {
            return Ok(Vec::new());
        }
        let files = self.set_groups([(&before, &after)]);
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Edit {
            id,
            label,
            changes: vec![(before, after)],
        });
        self.redo.clear();
        Ok(files)
    }

    /// Replaces groups (`from` by `to`, possibly under another file);
    /// returns the affected files.
    fn set_groups<'a>(
        &mut self,
        changes: impl IntoIterator<Item = (&'a RepoGroup, &'a RepoGroup)>,
    ) -> Vec<String> {
        let mut files = Vec::new();
        for (from, to) in changes {
            self.groups.remove(&from.path);
            self.groups.insert(to.path.clone(), to.clone());
            files.push(from.path.clone());
            if to.path != from.path {
                files.push(to.path.clone());
            }
        }
        files
    }

    /// Undoes the newest edit; returns the affected files.
    pub fn undo(&mut self) -> Vec<String> {
        let Some(edit) = self.undo.pop() else {
            return Vec::new();
        };
        let files = self.set_groups(edit.changes.iter().rev().map(|(b, a)| (a, b)));
        self.redo.push(edit);
        files
    }

    /// Redoes the newest undone edit; returns the affected files.
    pub fn redo(&mut self) -> Vec<String> {
        let Some(edit) = self.redo.pop() else {
            return Vec::new();
        };
        let files = self.set_groups(edit.changes.iter().map(|(b, a)| (b, a)));
        self.undo.push(edit);
        files
    }

    /// Changes group properties; returns the affected files (two for a
    /// rename: the old and the new file).
    pub fn set_group_props(
        &mut self,
        file: &str,
        props: &GroupProps,
    ) -> Result<Vec<String>, String> {
        self.change(file, |doc, g| {
            let mut after = g.clone();
            let mut label = format!("Change {}", g.group.name);
            if let Some(name) = &props.name {
                let name = name.trim();
                if name.is_empty() {
                    return Err("a group name cannot be empty".to_owned());
                }
                if name != g.group.name {
                    if doc
                        .groups
                        .values()
                        .any(|o| o.path != g.path && o.group.name == name)
                    {
                        return Err(format!("there is already a group named \"{name}\""));
                    }
                    after.group.name = name.to_owned();
                    after.path = doc.file_for(g, name);
                    label = format!("Rename {} to {name}", g.group.name);
                }
            }
            let air = matches!(g.category, Category::Plane | Category::Helicopter);
            let x = &mut after.group.extra;
            if let Some(v) = props.hidden {
                set_extra(x, "hidden", Value::Bool(v), Value::Bool(false));
            }
            if let Some(v) = props.late_activation {
                set_extra(x, "lateActivation", Value::Bool(v), Value::Bool(false));
            }
            if air {
                if let Some(v) = props.uncontrolled {
                    set_extra(x, "uncontrolled", Value::Bool(v), Value::Bool(false));
                }
                if let Some(v) = props.frequency {
                    if !(v > 0.0 && v < 1000.0) {
                        return Err(format!("{v} MHz is not a radio frequency"));
                    }
                    set_extra(x, "frequency", Value::number(v), Value::Bool(false));
                }
                if let Some(v) = props.modulation {
                    if !(0..=1).contains(&v) {
                        return Err("modulation is 0 (AM) or 1 (FM)".to_owned());
                    }
                    set_extra(x, "modulation", Value::Int(v), Value::Int(0));
                }
            }
            Ok((label, after))
        })
    }

    /// Changes properties of unit `index` of a group.
    pub fn set_unit_props(
        &mut self,
        file: &str,
        index: usize,
        props: &UnitProps,
    ) -> Result<Vec<String>, String> {
        self.change(file, |doc, g| {
            let mut after = g.clone();
            let unit = after
                .group
                .units
                .get_mut(index)
                .ok_or(format!("no unit {index}"))?;
            if let Some(name) = &props.name {
                let name = name.trim();
                if name.is_empty() {
                    return Err("a unit name cannot be empty".to_owned());
                }
                if name != unit.name {
                    let taken = doc.groups.values().any(|o| {
                        o.group
                            .units
                            .iter()
                            .enumerate()
                            .any(|(i, u)| u.name == name && !(o.path == g.path && i == index))
                    });
                    if taken {
                        return Err(format!("there is already a unit named \"{name}\""));
                    }
                    unit.name = name.to_owned();
                }
            }
            if let Some(skill) = &props.skill {
                let air = matches!(g.category, Category::Plane | Category::Helicopter);
                let allowed: &[&str] = if air { AIR_SKILLS } else { GROUND_SKILLS };
                if !allowed.contains(&skill.as_str()) {
                    return Err(format!("skill {skill} is not possible here"));
                }
                if skill == "Player" {
                    let other = doc.groups.values().any(|o| {
                        o.group.units.iter().enumerate().any(|(i, u)| {
                            u.skill.as_deref() == Some("Player")
                                && !(o.path == g.path && i == index)
                        })
                    });
                    if other {
                        return Err(
                            "another unit is already the player (use Client for more)".to_owned()
                        );
                    }
                }
                unit.skill = Some(skill.clone());
            }
            if let Some(deg) = props.heading {
                if !deg.is_finite() {
                    return Err("invalid heading".to_owned());
                }
                let rad = deg.rem_euclid(360.0).to_radians();
                unit.heading = Some(rad);
                // Aircraft also store the heading as `psi`, counter-clockwise.
                if unit.extra.get("psi").is_some() {
                    unit.extra.insert("psi", Value::number(-rad));
                }
            }
            let label = format!("Change {}", g.group.units[index].name);
            Ok((label, after))
        })
    }

    /// Changes properties of waypoint `index`. The altitude of waypoint 0
    /// is the units' altitude, as in the DCS editor.
    pub fn set_waypoint_props(
        &mut self,
        file: &str,
        index: usize,
        props: &WaypointProps,
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            let mut after = g.clone();
            let air = matches!(g.category, Category::Plane | Category::Helicopter);
            let route = after.group.route.as_mut().ok_or("it has no route")?;
            let p = route
                .points
                .get_mut(index)
                .ok_or(format!("no waypoint {index}"))?;
            if let Some(name) = &props.name {
                let name = name.trim();
                p.name = (!name.is_empty()).then(|| name.to_owned());
            }
            if let Some(alt) = props.alt {
                if !(-500.0..=30_000.0).contains(&alt) {
                    return Err(format!("{alt} m is not a usable altitude"));
                }
                p.alt = Some(alt);
            }
            if let Some(t) = &props.alt_type {
                if t != "BARO" && t != "RADIO" {
                    return Err(format!("altitude type {t} is neither BARO nor RADIO"));
                }
                p.alt_type = Some(t.clone());
            }
            if let Some(v) = props.speed {
                if !(0.0..=1500.0).contains(&v) {
                    return Err(format!("{v} m/s is not a usable speed"));
                }
                p.speed = Some(v);
            }
            let (alt, alt_type) = (p.alt, p.alt_type.clone());
            if index == 0 && air {
                for u in &mut after.group.units {
                    if props.alt.is_some() {
                        u.alt = alt;
                    }
                    if props.alt_type.is_some() {
                        u.alt_type = alt_type.clone();
                    }
                }
            }
            Ok((
                format!("Change waypoint {index} of {}", g.group.name),
                after,
            ))
        })
    }

    /// The file for group `g` named `name`: in the same folder, named as
    /// `dcsm import` names files (`~<groupId>` if the name is taken).
    fn file_for(&self, g: &RepoGroup, name: &str) -> String {
        let dir = g.path.rsplit_once('/').map_or("", |(d, _)| d);
        let taken = |file: &str| {
            let key = dcs_repo::collision_key(file);
            self.groups.keys().any(|p| {
                p != &g.path
                    && p.rsplit_once('/').is_some_and(|(d, f)| {
                        d == dir && dcs_repo::collision_key(f.trim_end_matches(".lua")) == key
                    })
            })
        };
        let base = dcs_repo::sanitize(name);
        let file = if taken(&base) {
            format!("{base}~{}", g.group.group_id)
        } else {
            base
        };
        format!("{dir}/{file}.lua")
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
        // Files of renamed groups.
        for file in self.saved.keys() {
            if !self.groups.contains_key(file) {
                self.repo.remove(file);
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
    fn rename_moves_the_file() {
        let dir = repo_dir("rename");
        let mut doc = Document::open(&dir).unwrap();
        let new = "groups/blue/usa/plane/Viper.lua";
        let props = GroupProps {
            name: Some(" Viper ".into()),
            ..GroupProps::default()
        };
        assert_eq!(
            doc.set_group_props(AIR, &props).unwrap(),
            vec![AIR.to_owned(), new.to_owned()]
        );
        assert!(doc.group(AIR).is_none());
        assert_eq!(doc.group(new).unwrap().group.name, "Viper");
        assert_eq!(doc.undo_label(), Some("Rename Air to Viper"));
        doc.save(None).unwrap();
        assert!(!dir.join(AIR).exists());
        assert!(dir.join(new).exists());

        // Undo brings the old file back.
        doc.undo();
        assert!(doc.group(AIR).is_some() && doc.group(new).is_none());
        doc.save(None).unwrap();
        assert!(dir.join(AIR).exists() && !dir.join(new).exists());

        // Names must be unique; a name taken case-insensitively by a file
        // gets the group id appended.
        let taken = GroupProps {
            name: Some("Parked".into()),
            ..GroupProps::default()
        };
        assert!(
            doc.set_group_props(AIR, &taken)
                .unwrap_err()
                .contains("already")
        );
        let similar = GroupProps {
            name: Some("PARKED".into()),
            ..GroupProps::default()
        };
        let files = doc.set_group_props(AIR, &similar).unwrap();
        assert_eq!(files[1], "groups/blue/usa/plane/PARKED~1.lua");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn group_unit_and_waypoint_props() {
        let dir = repo_dir("props");
        let original = std::fs::read(dir.join(AIR)).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        let g = |doc: &Document| doc.group(AIR).unwrap().group.clone();

        // Setting the default of an absent field changes nothing.
        let none = GroupProps {
            hidden: Some(false),
            ..GroupProps::default()
        };
        assert!(doc.set_group_props(AIR, &none).unwrap().is_empty());
        assert!(!doc.dirty());
        let props = GroupProps {
            hidden: Some(true),
            late_activation: Some(true),
            frequency: Some(251.0),
            modulation: Some(0),
            ..GroupProps::default()
        };
        doc.set_group_props(AIR, &props).unwrap();
        let x = g(&doc).extra;
        assert_eq!(x.get("hidden").and_then(Value::as_bool), Some(true));
        assert_eq!(x.get("lateActivation").and_then(Value::as_bool), Some(true));
        assert_eq!(x.get("frequency").and_then(Value::as_f64), Some(251.0));
        assert!(x.get("modulation").is_none(), "0 is the default");
        let bad = GroupProps {
            frequency: Some(-1.0),
            ..GroupProps::default()
        };
        assert!(doc.set_group_props(AIR, &bad).is_err());

        let unit = UnitProps {
            name: Some("Air-lead".into()),
            skill: Some("Player".into()),
            heading: Some(90.0),
        };
        doc.set_unit_props(AIR, 0, &unit).unwrap();
        let u = &g(&doc).units[0];
        assert_eq!(
            (u.name.as_str(), u.skill.as_deref()),
            ("Air-lead", Some("Player"))
        );
        assert!((u.heading.unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        // Only one player; unit names are unique.
        let player = UnitProps {
            skill: Some("Player".into()),
            ..UnitProps::default()
        };
        assert!(
            doc.set_unit_props(PARKED, 0, &player)
                .unwrap_err()
                .contains("player")
        );
        let dup = UnitProps {
            name: Some("Air-lead".into()),
            ..UnitProps::default()
        };
        assert!(
            doc.set_unit_props(PARKED, 0, &dup)
                .unwrap_err()
                .contains("already")
        );

        let wp = WaypointProps {
            name: Some("IP".into()),
            alt: Some(4500.0),
            alt_type: Some("RADIO".into()),
            speed: Some(200.0),
        };
        doc.set_waypoint_props(AIR, 0, &wp).unwrap();
        let after = g(&doc);
        let p = &after.route.as_ref().unwrap().points[0];
        assert_eq!(
            (p.name.as_deref(), p.alt, p.speed),
            (Some("IP"), Some(4500.0), Some(200.0))
        );
        assert_eq!(
            after.units[0].alt,
            Some(4500.0),
            "waypoint 0 sets the units' altitude"
        );
        assert_eq!(after.units[0].alt_type.as_deref(), Some("RADIO"));
        let clear = WaypointProps {
            name: Some(String::new()),
            ..WaypointProps::default()
        };
        doc.set_waypoint_props(AIR, 0, &clear).unwrap();
        assert_eq!(g(&doc).route.unwrap().points[0].name, None);

        while doc.undo_label().is_some() {
            doc.undo();
        }
        assert!(!doc.dirty());
        doc.save(None).unwrap();
        assert_eq!(std::fs::read(dir.join(AIR)).unwrap(), original);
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

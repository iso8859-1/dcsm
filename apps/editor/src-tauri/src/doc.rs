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
use dcs_model::{Category, Group, Unit, Waypoint};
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

type Change = (Option<RepoGroup>, Option<RepoGroup>);

#[derive(Debug, Clone)]
struct Edit {
    id: u64,
    label: String,
    /// `(before, after)` per changed group; the file may differ. A new
    /// group has no before, a deleted one no after.
    changes: Vec<Change>,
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
        "starts at an airfield, FARP or ship. To move it, change its start (e.g. to \
         \"in the air\") in the properties panel."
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

/// The airfield a group starts at (`airdromeId` of its first waypoint).
pub fn airfield_of(group: &Group) -> Option<i64> {
    let p = group.route.as_ref()?.points.first()?;
    p.extra.get("airdromeId")?.as_i64()
}

/// A unit's parking spot number; DCS writes it as a number or a string.
pub fn parking_of(unit: &Unit) -> Option<i64> {
    match unit.extra.get("parking")? {
        Value::Str(s) => s.trim().parse().ok(),
        v => v.as_i64(),
    }
}

/// A parking stand to put a unit on, as the terrain cache knows it.
#[derive(Deserialize, Debug, Clone)]
pub struct Stand {
    /// Spot number (`parking`).
    pub index: i64,
    /// Stand name (`parking_id`), e.g. `36`.
    pub name: String,
    /// North, east and height of the stand.
    pub x: f64,
    pub y: f64,
    pub alt: f64,
}

/// Folder part of a repository path.
fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Part `i` of a table callsign `{ name index, flight, member, name = "Colt11" }`.
fn callsign_part(u: &Unit, i: i64) -> Option<i64> {
    u.extra.get("callsign")?.as_table()?.get(i)?.as_i64()
}

/// Sets the flight and/or member number of a table callsign, and its name
/// (`Colt11` -> `Colt21`). Number callsigns stay.
fn set_callsign(u: &mut Unit, flight: Option<i64>, member: Option<i64>) {
    let Some(Value::Table(c)) = u.extra.get_mut("callsign") else {
        return;
    };
    for (i, v) in [(2, flight), (3, member)] {
        if let Some(v) = v
            && c.get(i).is_some()
        {
            c.insert(i, Value::Int(v));
        }
    }
    let (Some(f), Some(m)) = (
        c.get(2).and_then(Value::as_i64),
        c.get(3).and_then(Value::as_i64),
    ) else {
        return;
    };
    if let Some(Value::Str(name)) = c.get("name").cloned() {
        let base = name.trim_end_matches(|ch: char| ch.is_ascii_digit());
        c.insert("name", Value::Str(format!("{base}{f}{m}")));
    }
}

/// Removes a waypoint's link to an airfield, FARP or ship.
fn detach(p: &mut Waypoint) {
    for key in ["airdromeId", "helipadId", "linkUnit"] {
        p.extra.remove(key);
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

/// How an aircraft group starts.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    Parking,
    ParkingHot,
    Ground,
    GroundHot,
    Air,
}

impl Start {
    /// Waypoint `type` and `action` for this start.
    fn kind_action(self) -> (&'static str, &'static str) {
        match self {
            Start::Parking => ("TakeOffParking", "From Parking Area"),
            Start::ParkingHot => ("TakeOffParkingHot", "From Parking Area Hot"),
            Start::Ground => ("TakeOffGround", "From Ground Area"),
            Start::GroundHot => ("TakeOffGroundHot", "From Ground Area Hot"),
            Start::Air => ("Turning Point", "Turning Point"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Start::Parking => "parking, cold",
            Start::ParkingHot => "parking, hot",
            Start::Ground => "ground, cold",
            Start::GroundHot => "ground, hot",
            Start::Air => "in the air",
        }
    }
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
        Ok(self.record(label, vec![(Some(before), Some(after))]))
    }

    /// Applies changes as one new edit; returns the affected files.
    fn record(&mut self, label: String, changes: Vec<Change>) -> Vec<String> {
        let files = self.set_groups(changes.iter().map(|(b, a)| (b.as_ref(), a.as_ref())));
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Edit { id, label, changes });
        self.redo.clear();
        files
    }

    /// Replaces groups (`from` by `to`, possibly under another file; either
    /// may be missing: a group added or removed); returns the affected files.
    fn set_groups<'a>(
        &mut self,
        changes: impl IntoIterator<Item = (Option<&'a RepoGroup>, Option<&'a RepoGroup>)>,
    ) -> Vec<String> {
        let mut files = Vec::new();
        for (from, to) in changes {
            if let Some(from) = from {
                self.groups.remove(&from.path);
                files.push(from.path.clone());
            }
            if let Some(to) = to {
                self.groups.insert(to.path.clone(), to.clone());
                if !files.contains(&to.path) {
                    files.push(to.path.clone());
                }
            }
        }
        files
    }

    /// Undoes the newest edit; returns the affected files.
    pub fn undo(&mut self) -> Vec<String> {
        let Some(edit) = self.undo.pop() else {
            return Vec::new();
        };
        let files = self.set_groups(
            edit.changes
                .iter()
                .rev()
                .map(|(b, a)| (a.as_ref(), b.as_ref())),
        );
        self.redo.push(edit);
        files
    }

    /// Redoes the newest undone edit; returns the affected files.
    pub fn redo(&mut self) -> Vec<String> {
        let Some(edit) = self.redo.pop() else {
            return Vec::new();
        };
        let files = self.set_groups(edit.changes.iter().map(|(b, a)| (b.as_ref(), a.as_ref())));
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

    /// Changes how an aircraft group starts. Switching between cold and hot
    /// keeps everything else. Leaving an airfield, FARP or ship (to the air,
    /// or for helicopters to a ground start) removes the link and the units'
    /// parking spots; the group stays where it is. `ground` is the terrain
    /// height there, if known. Starting at a parking spot from elsewhere is
    /// not supported yet.
    pub fn set_start(
        &mut self,
        file: &str,
        start: Start,
        ground: Option<f64>,
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            let heli = g.category == Category::Helicopter;
            if !matches!(g.category, Category::Plane | Category::Helicopter) {
                return Err("only aircraft have a start type".to_owned());
            }
            if matches!(start, Start::Ground | Start::GroundHot) && !heli {
                return Err("ground starts are for helicopters".to_owned());
            }
            let mut after = g.clone();
            let route = after.group.route.as_mut().ok_or("it has no route")?;
            let p = route.points.first_mut().ok_or("it has no waypoints")?;
            let current = p.kind.clone().unwrap_or_default();
            let parked = current.starts_with("TakeOffParking");
            let on_ground = current.starts_with("TakeOffGround");
            let (kind, action) = start.kind_action();
            let label = format!("Start {} {}", g.group.name, start.label());
            match start {
                Start::Parking | Start::ParkingHot if !parked => {
                    return Err("putting a group on a parking spot is not supported yet".to_owned());
                }
                Start::Parking | Start::ParkingHot => {}
                Start::Ground | Start::GroundHot if on_ground => {}
                Start::Ground | Start::GroundHot => {
                    detach(p);
                    if let Some(h) = ground {
                        p.alt = Some(h);
                    }
                    p.alt_type = Some("BARO".to_owned());
                }
                Start::Air => {
                    detach(p);
                    let floor = ground.unwrap_or(0.0) + 300.0;
                    let wanted = if heli { 500.0 } else { 2000.0 };
                    p.alt = Some(f64::max(wanted, floor));
                    p.alt_type = Some("BARO".to_owned());
                }
            }
            p.kind = Some(kind.to_owned());
            p.action = Some(action.to_owned());
            let (alt, alt_type, detached) = (p.alt, p.alt_type.clone(), !waypoint_linked(p));
            for u in &mut after.group.units {
                if detached {
                    u.extra.remove("parking");
                    u.extra.remove("parking_id");
                }
                if start != Start::Parking && start != Start::ParkingHot {
                    u.alt = alt;
                    u.alt_type = alt_type.clone();
                }
            }
            Ok((label, after))
        })
    }

    /// Puts an aircraft group on parking stands of airfield `airbase`, one
    /// stand per unit in order: the units move onto them, the first waypoint
    /// becomes a parking start there (hot stays hot). Stands taken by other
    /// groups are refused. Units already on their stand are left as they
    /// are; at the same airfield altitudes are kept, at another one they
    /// become the stand height in whole metres, as the DCS editor writes.
    pub fn set_parking(
        &mut self,
        file: &str,
        airbase: i64,
        stands: &[Stand],
    ) -> Result<Vec<String>, String> {
        self.change(file, |doc, g| {
            let after = doc.parked(g, airbase, stands)?;
            let names: Vec<&str> = stands.iter().map(|s| s.name.as_str()).collect();
            let label = format!("Park {} on {}", g.group.name, names.join(", "));
            Ok((label, after))
        })
    }

    /// `g` put on parking stands (see `set_parking`), checked against the
    /// stands of all other groups.
    fn parked(&self, g: &RepoGroup, airbase: i64, stands: &[Stand]) -> Result<RepoGroup, String> {
        if !matches!(g.category, Category::Plane | Category::Helicopter) {
            return Err("only aircraft can park".to_owned());
        }
        if stands.len() != g.group.units.len() {
            return Err(format!(
                "{} units need {} parking spots, got {}",
                g.group.units.len(),
                g.group.units.len(),
                stands.len()
            ));
        }
        let mut wanted = BTreeMap::new();
        for s in stands {
            if wanted.insert(s.index, &s.name).is_some() {
                return Err(format!("parking spot {} is given twice", s.name));
            }
        }
        for other in self.groups() {
            if other.path == g.path || airfield_of(&other.group) != Some(airbase) {
                continue;
            }
            for u in &other.group.units {
                if let Some(name) = parking_of(u).and_then(|i| wanted.get(&i)) {
                    return Err(format!(
                        "parking spot {name} is taken by {}",
                        other.group.name
                    ));
                }
            }
        }

        let same_airfield = airfield_of(&g.group) == Some(airbase);
        let alt = |s: &Stand| s.alt.round();
        // DCS writes `parking` as a number or a string; keep the group's way.
        let as_text = g
            .group
            .units
            .iter()
            .find_map(|u| u.extra.get("parking"))
            .is_some_and(|v| matches!(v, Value::Str(_)));
        let mut after = g.clone();
        let first = &stands[0];
        let route = after.group.route.as_mut().ok_or("it has no route")?;
        let p = route.points.first_mut().ok_or("it has no waypoints")?;
        let hot = p.kind.as_deref() == Some("TakeOffParkingHot");
        let (kind, action) = if hot {
            Start::ParkingHot
        } else {
            Start::Parking
        }
        .kind_action();
        detach(p);
        p.extra.insert("airdromeId", Value::Int(airbase));
        p.kind = Some(kind.to_owned());
        p.action = Some(action.to_owned());
        p.x = first.x;
        p.y = first.y;
        if !same_airfield {
            p.alt = Some(alt(first));
            p.alt_type = Some("BARO".to_owned());
        }
        if after.group.x.is_some() {
            after.group.x = Some(first.x);
        }
        if after.group.y.is_some() {
            after.group.y = Some(first.y);
        }
        for (u, s) in after.group.units.iter_mut().zip(stands) {
            let on_it = same_airfield
                && parking_of(u) == Some(s.index)
                && u.extra.get("parking_id").and_then(Value::as_str) == Some(s.name.as_str());
            if on_it {
                continue;
            }
            u.x = s.x;
            u.y = s.y;
            if !same_airfield {
                u.alt = Some(alt(s));
                u.alt_type = Some("BARO".to_owned());
            }
            let index = if as_text {
                Value::Str(s.index.to_string())
            } else {
                Value::Int(s.index)
            };
            u.extra.insert("parking", index);
            u.extra.insert("parking_id", Value::Str(s.name.clone()));
        }
        Ok(after)
    }

    /// Copies a group: new group and unit ids, unique names, the next free
    /// flight number in table callsigns, `Client` instead of `Player`. It is
    /// moved by (`de`, `dn`) metres (east, north), with its whole route; a
    /// parked group's copy goes on `parking` (airfield and one stand per
    /// unit) instead. Returns the affected files; the new one is last.
    pub fn duplicate_group(
        &mut self,
        file: &str,
        de: f64,
        dn: f64,
        parking: Option<(i64, Vec<Stand>)>,
    ) -> Result<Vec<String>, String> {
        let src = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?
            .clone();
        let err = |e: String| format!("{}: {e}", src.group.name);
        let parked = airfield_of(&src.group).is_some();
        let first = src.group.route.as_ref().and_then(|r| r.points.first());
        if !parked && first.is_some_and(waypoint_linked) {
            return Err(err(
                "groups at FARPs or ships cannot be duplicated yet".to_owned()
            ));
        }
        if parked && parking.is_none() {
            return Err(err(
                "the copy of a parked group needs parking spots".to_owned()
            ));
        }

        let mut copy = src.clone();
        if !parked {
            copy.group = move_group(&src.group, de, dn, true);
        }
        let name = self.unique_name(&src.group.name, |n| self.group_named(n));
        let old_name = std::mem::replace(&mut copy.group.name, name.clone());
        copy.group.group_id = self.next_group_id();
        let flight = self.next_flight(&src);
        let mut new_names: Vec<String> = Vec::new();
        for (unit_id, u) in (self.next_unit_id()..).zip(copy.group.units.iter_mut()) {
            u.unit_id = unit_id;
            let wanted = match u.name.strip_prefix(&old_name) {
                Some(rest) => format!("{name}{rest}"),
                None => u.name.clone(),
            };
            u.name = self.unique_name(&wanted, |n| {
                self.unit_named(n) || new_names.iter().any(|m| m == n)
            });
            new_names.push(u.name.clone());
            if u.skill.as_deref() == Some("Player") {
                u.skill = Some("Client".to_owned());
            }
            if let Some(f) = flight {
                set_callsign(u, Some(f), None);
            }
        }
        copy.path = format!("{}/", dir_of(&src.path));
        copy.path = self.file_for(&copy, &name);
        if let Some((airbase, stands)) = parking {
            copy = self.parked(&copy, airbase, &stands).map_err(err)?;
        }
        let label = format!("Duplicate {}", src.group.name);
        let mut files = self.record(label, vec![(None, Some(copy.clone()))]);
        files.retain(|f| f != &copy.path);
        files.push(copy.path);
        Ok(files)
    }

    /// Deletes a group.
    pub fn delete_group(&mut self, file: &str) -> Result<Vec<String>, String> {
        let g = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?
            .clone();
        let label = format!("Delete {}", g.group.name);
        Ok(self.record(label, vec![(Some(g), None)]))
    }

    /// Adds a unit to a group, copied from its last one: the next unit id, a
    /// unique name, the next member number in a table callsign, the next
    /// board number, `Client` instead of `Player`. It stands beside and
    /// behind the last unit, or for a parked group on the stands given (one
    /// per unit, the new one last).
    pub fn add_unit(
        &mut self,
        file: &str,
        parking: Option<(i64, Vec<Stand>)>,
    ) -> Result<Vec<String>, String> {
        self.change(file, |doc, g| {
            let air = matches!(g.category, Category::Plane | Category::Helicopter);
            if air && g.group.units.len() >= 4 {
                return Err("an aircraft group has at most 4 units".to_owned());
            }
            let last = g.group.units.last().ok_or("it has no units")?;
            let mut u = last.clone();
            u.unit_id = doc.next_unit_id();
            u.name = doc.unique_name(&last.name, |n| doc.unit_named(n));
            if u.skill.as_deref() == Some("Player") {
                u.skill = Some("Client".to_owned());
            }
            let member = callsign_part(last, 3).map(|m| m + 1);
            set_callsign(&mut u, None, member);
            if let Some(Value::Str(board)) = u.extra.get("onboard_num").cloned()
                && let Ok(n) = board.parse::<u64>()
            {
                let next = format!("{:0width$}", n + 1, width = board.len());
                u.extra.insert("onboard_num", Value::Str(next));
            }
            // Beside and behind: right of and behind the last unit's heading.
            let spacing = if air { 40.0 } else { 15.0 };
            let h = last.heading.unwrap_or(0.0);
            let (fe, f_n) = (h.sin(), h.cos());
            u.y += (f_n - fe) * spacing; // east: right (cos) minus forward (sin)
            u.x += (-fe - f_n) * spacing; // north: right (-sin) minus forward (cos)
            let mut after = g.clone();
            after.group.units.push(u);
            if let Some((airbase, stands)) = &parking {
                after = doc.parked(&after, *airbase, stands)?;
            } else if airfield_of(&g.group).is_some() {
                return Err("a parked group's new unit needs a parking spot".to_owned());
            }
            Ok((format!("Add a unit to {}", g.group.name), after))
        })
    }

    /// Removes unit `index` of a group (not its only one). Without its first
    /// unit, the group and its first waypoint move to the new first unit if
    /// they were at the old one.
    pub fn remove_unit(&mut self, file: &str, index: usize) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            if g.group.units.len() < 2 {
                return Err("a group needs at least one unit; delete the group instead".to_owned());
            }
            if index >= g.group.units.len() {
                return Err(format!("it has no unit {}", index + 1));
            }
            let mut after = g.clone();
            let removed = after.group.units.remove(index);
            if index == 0 {
                let lead = &after.group.units[0];
                let at = |x: f64, y: f64| (x - removed.x).hypot(y - removed.y) < 1.0;
                if let (Some(x), Some(y)) = (after.group.x, after.group.y)
                    && at(x, y)
                {
                    after.group.x = Some(lead.x);
                    after.group.y = Some(lead.y);
                }
                let (lx, ly) = (lead.x, lead.y);
                if let Some(p) = after
                    .group
                    .route
                    .as_mut()
                    .and_then(|r| r.points.first_mut())
                    && at(p.x, p.y)
                {
                    p.x = lx;
                    p.y = ly;
                }
            }
            Ok((
                format!("Remove {} from {}", removed.name, g.group.name),
                after,
            ))
        })
    }

    fn next_group_id(&self) -> i64 {
        self.groups
            .values()
            .map(|g| g.group.group_id)
            .max()
            .unwrap_or(0)
            + 1
    }

    fn next_unit_id(&self) -> i64 {
        self.groups
            .values()
            .flat_map(|g| g.group.units.iter().map(|u| u.unit_id))
            .max()
            .unwrap_or(0)
            + 1
    }

    fn group_named(&self, name: &str) -> bool {
        self.groups.values().any(|g| g.group.name == name)
    }

    fn unit_named(&self, name: &str) -> bool {
        self.groups
            .values()
            .any(|g| g.group.units.iter().any(|u| u.name == name))
    }

    /// `name` if free, else with its trailing number counted up (`#1` to
    /// `#2`, `Aerial-1` to `Aerial-2`), or `-2`, `-3`, ... appended.
    fn unique_name(&self, name: &str, taken: impl Fn(&str) -> bool) -> String {
        if !taken(name) {
            return name.to_owned();
        }
        let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (prefix, start) = match name[name.len() - digits..].parse::<u64>() {
            Ok(n) if digits > 0 => (name[..name.len() - digits].to_owned(), n + 1),
            _ => (format!("{name}-"), 2),
        };
        (start..)
            .map(|n| format!("{prefix}{n}"))
            .find(|c| !taken(c))
            .expect("some number is free")
    }

    /// The next free flight number for a copy of `g`'s table callsign
    /// (callsign name index and flight number), among groups of its side;
    /// `None` without a table callsign or above 9.
    fn next_flight(&self, g: &RepoGroup) -> Option<i64> {
        let u = g.group.units.first()?;
        let name_index = callsign_part(u, 1)?;
        let used = self
            .groups
            .values()
            .filter(|o| o.side == g.side)
            .flat_map(|o| o.group.units.iter())
            .filter(|u| callsign_part(u, 1) == Some(name_index))
            .filter_map(|u| callsign_part(u, 2))
            .max()
            .unwrap_or(0);
        (used < 9).then_some(used + 1)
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
                 units = { { name = "Parked-1", unitId = 2, type = "F-16C_50", x = 0, y = 0,
                             parking = 3, parking_id = "12" } },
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
    fn start_types() {
        let dir = repo_dir("start");
        let original = std::fs::read(dir.join(PARKED)).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        let first = |doc: &Document| {
            doc.group(PARKED)
                .unwrap()
                .group
                .route
                .clone()
                .unwrap()
                .points[0]
                .clone()
        };

        // Cold to hot keeps the link.
        doc.set_start(PARKED, Start::ParkingHot, None).unwrap();
        let p = first(&doc);
        assert_eq!(p.kind.as_deref(), Some("TakeOffParkingHot"));
        assert_eq!(p.action.as_deref(), Some("From Parking Area Hot"));
        assert!(p.extra.get("airdromeId").is_some());
        let unit = |doc: &Document| doc.group(PARKED).unwrap().group.units[0].clone();
        assert!(unit(&doc).extra.get("parking").is_some());
        assert!(unit(&doc).extra.get("parking_id").is_some());

        // Planes have no ground start.
        assert!(
            doc.set_start(PARKED, Start::Ground, None)
                .unwrap_err()
                .contains("helicopters")
        );

        // To the air: detached, at least 300 m above the ground, movable.
        doc.set_start(PARKED, Start::Air, Some(1900.0)).unwrap();
        let p = first(&doc);
        assert_eq!(p.kind.as_deref(), Some("Turning Point"));
        assert!(p.extra.get("airdromeId").is_none());
        assert_eq!(p.alt, Some(2200.0));
        let g = doc.group(PARKED).unwrap().group.clone();
        assert_eq!(g.units[0].alt, Some(2200.0));
        assert!(g.units[0].extra.get("parking").is_none());
        assert!(g.units[0].extra.get("parking_id").is_none());
        assert!(locked(&g).is_none());
        doc.move_group(PARKED, 100.0, 0.0, false).unwrap();

        // Back onto a parking spot is not possible yet.
        assert!(
            doc.set_start(PARKED, Start::Parking, None)
                .unwrap_err()
                .contains("not supported")
        );

        while doc.undo_label().is_some() {
            doc.undo();
        }
        doc.save(None).unwrap();
        assert_eq!(std::fs::read(dir.join(PARKED)).unwrap(), original);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parking() {
        let dir = repo_dir("parking");
        let original = std::fs::read(dir.join(PARKED)).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        let stand = |index: i64, name: &str, x: f64| Stand {
            index,
            name: name.to_owned(),
            x,
            y: 500.0,
            alt: 44.8,
        };

        assert!(
            doc.set_parking(PARKED, 25, &[])
                .unwrap_err()
                .contains("need 1")
        );
        assert!(
            doc.set_parking(AIR, 25, &[stand(1, "1", 0.0), stand(1, "1", 0.0)])
                .is_err()
        );

        // Leave for the air, then park again on another stand.
        doc.set_start(PARKED, Start::ParkingHot, None).unwrap();
        doc.set_start(PARKED, Start::Air, None).unwrap();
        doc.set_parking(PARKED, 25, &[stand(7, "34", 100.0)])
            .unwrap();
        let g = doc.group(PARKED).unwrap().group.clone();
        let p = &g.route.as_ref().unwrap().points[0];
        assert_eq!(airfield_of(&g), Some(25));
        assert_eq!(p.kind.as_deref(), Some("TakeOffParking"));
        // It came back from the air (no airfield): stand height in whole metres.
        assert_eq!((p.x, p.y, p.alt), (100.0, 500.0, Some(45.0)));
        let u = &g.units[0];
        assert_eq!((u.x, u.y, u.alt), (100.0, 500.0, Some(45.0)));
        assert_eq!(parking_of(u), Some(7));
        assert_eq!(
            u.extra.get("parking_id").and_then(Value::as_str),
            Some("34")
        );
        assert_eq!(doc.undo_label(), Some("Park Parked on 34"));

        // Another stand at the same airfield keeps the altitude.
        doc.set_parking(PARKED, 25, &[stand(8, "35", 150.0)])
            .unwrap();
        let g = doc.group(PARKED).unwrap().group.clone();
        assert_eq!(g.units[0].alt, Some(45.0));
        assert_eq!(g.units[0].x, 150.0);
        // The same stand again changes nothing.
        let label = doc.undo_label().map(str::to_owned);
        doc.set_parking(PARKED, 25, &[stand(8, "35", 150.0)])
            .unwrap();
        assert_eq!(doc.undo_label().map(str::to_owned), label);

        while doc.undo_label().is_some() {
            doc.undo();
        }
        doc.save(None).unwrap();
        assert_eq!(std::fs::read(dir.join(PARKED)).unwrap(), original);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parking_written_as_text_stays_text() {
        let dir = repo_dir("parking-text");
        let mut doc = Document::open(&dir).unwrap();
        let g = doc.groups.get_mut(PARKED).unwrap();
        g.group.units[0]
            .extra
            .insert("parking", Value::Str("3".to_owned()));
        assert_eq!(
            parking_of(&doc.group(PARKED).unwrap().group.units[0]),
            Some(3)
        );
        let stand = Stand {
            index: 41,
            name: "14".to_owned(),
            x: 1.0,
            y: 2.0,
            alt: 18.01,
        };
        doc.set_parking(PARKED, 25, &[stand]).unwrap();
        let u = &doc.group(PARKED).unwrap().group.units[0];
        assert_eq!(u.extra.get("parking"), Some(&Value::Str("41".to_owned())));
        // Same airfield: the altitude is left alone.
        assert_eq!(u.alt, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Gives the Air group's unit a table callsign, a board number and the
    /// Player skill, as the DCS editor writes them.
    fn with_callsign(doc: &mut Document) {
        let u = &mut doc.groups.get_mut(AIR).unwrap().group.units[0];
        u.extra.insert(
            "callsign",
            dcs_lua::parse_value(r#"{ 3, 1, 1, name = "Colt11" }"#).unwrap(),
        );
        u.extra.insert("onboard_num", Value::Str("010".to_owned()));
        u.skill = Some("Player".to_owned());
        u.heading = Some(0.0);
    }

    fn callsign_name(u: &Unit) -> String {
        u.extra
            .get("callsign")
            .unwrap()
            .as_table()
            .unwrap()
            .get("name")
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn duplicate_and_delete_groups() {
        let dir = repo_dir("duplicate");
        let mut doc = Document::open(&dir).unwrap();
        with_callsign(&mut doc);

        let files = doc.duplicate_group(AIR, 1000.0, 0.0, None).unwrap();
        let new = files.last().unwrap().clone();
        assert_eq!(new, "groups/blue/usa/plane/Air-2.lua");
        let copy = doc.group(&new).unwrap().group.clone();
        assert_eq!(copy.name, "Air-2");
        assert_eq!(copy.group_id, 3);
        let u = &copy.units[0];
        assert_eq!((u.name.as_str(), u.unit_id), ("Air-2-1", 3));
        assert_eq!(u.skill.as_deref(), Some("Client"));
        assert_eq!(callsign_name(u), "Colt21");
        // The whole route moved 1 km east.
        let r = &copy.route.as_ref().unwrap().points;
        assert_eq!((r[0].y, r[1].y), (1200.0, 7000.0));
        assert_eq!(doc.undo_label(), Some("Duplicate Air"));

        // A parked group's copy needs stands, and gets them.
        assert!(
            doc.duplicate_group(PARKED, 0.0, 0.0, None)
                .unwrap_err()
                .contains("parking")
        );
        let taken = Stand {
            index: 3,
            name: "12".into(),
            x: 0.0,
            y: 0.0,
            alt: 30.0,
        };
        assert!(
            doc.duplicate_group(PARKED, 0.0, 0.0, Some((25, vec![taken])))
                .unwrap_err()
                .contains("taken")
        );
        let free = Stand {
            index: 4,
            name: "13".into(),
            x: 30.0,
            y: 0.0,
            alt: 30.0,
        };
        let files = doc
            .duplicate_group(PARKED, 0.0, 0.0, Some((25, vec![free])))
            .unwrap();
        let parked = doc.group(files.last().unwrap()).unwrap().group.clone();
        assert_eq!(parking_of(&parked.units[0]), Some(4));
        assert_eq!(parked.units[0].x, 30.0);

        // Saving writes the new files; undoing and saving removes them again.
        doc.save(None).unwrap();
        assert!(dir.join(&new).exists());
        doc.delete_group(AIR).unwrap();
        assert!(doc.group(AIR).is_none());
        doc.save(None).unwrap();
        assert!(!dir.join(AIR).exists());
        doc.undo(); // delete
        doc.undo(); // parked copy
        doc.undo(); // air copy
        assert!(doc.group(AIR).is_some() && doc.group(&new).is_none());
        doc.save(None).unwrap();
        assert!(dir.join(AIR).exists() && !dir.join(&new).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn add_and_remove_units() {
        let dir = repo_dir("units");
        let mut doc = Document::open(&dir).unwrap();
        with_callsign(&mut doc);

        doc.add_unit(AIR, None).unwrap();
        let g = doc.group(AIR).unwrap().group.clone();
        let u = &g.units[1];
        assert_eq!((u.name.as_str(), u.unit_id), ("Air-2", 3));
        assert_eq!(callsign_name(u), "Colt12");
        assert_eq!(
            u.extra.get("onboard_num").and_then(Value::as_str),
            Some("011")
        );
        assert_eq!(u.skill.as_deref(), Some("Client"));
        // Heading north: 40 m east (right) and 40 m south (behind).
        assert_eq!((u.y, u.x), (240.0, 60.0));
        for _ in 0..2 {
            doc.add_unit(AIR, None).unwrap();
        }
        assert!(doc.add_unit(AIR, None).unwrap_err().contains("at most 4"));

        // A parked group's new unit needs a stand.
        assert!(
            doc.add_unit(PARKED, None)
                .unwrap_err()
                .contains("parking spot")
        );
        let stands = vec![
            Stand {
                index: 3,
                name: "12".into(),
                x: 0.0,
                y: 0.0,
                alt: 30.0,
            },
            Stand {
                index: 4,
                name: "13".into(),
                x: 30.0,
                y: 0.0,
                alt: 30.0,
            },
        ];
        doc.add_unit(PARKED, Some((25, stands))).unwrap();
        assert_eq!(
            parking_of(&doc.group(PARKED).unwrap().group.units[1]),
            Some(4)
        );

        // Removing the lead moves the group and its first waypoint to the new lead.
        doc.remove_unit(AIR, 0).unwrap();
        let g = doc.group(AIR).unwrap().group.clone();
        assert_eq!(g.units.len(), 3);
        assert_eq!((g.x, g.y), (Some(60.0), Some(240.0)));
        let p = &g.route.as_ref().unwrap().points[0];
        assert_eq!((p.x, p.y), (60.0, 240.0));
        assert!(doc.remove_unit(PARKED, 5).is_err());
        doc.remove_unit(PARKED, 1).unwrap();
        assert!(
            doc.remove_unit(PARKED, 0)
                .unwrap_err()
                .contains("at least one")
        );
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

//! The open mission: its repository files, its groups, and the undo/redo
//! history of edits.
//!
//! An edit stores the groups it changed before and after (with their files:
//! a rename changes the file), not how to reverse it: undo restores the exact
//! earlier values, so a file that is edited and then undone saves byte for
//! byte as before.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::catalog::Catalog;
use crate::options::{self, OptionValue};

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
    /// Other repository files changed with it (e.g. `data/mission.lua` for a
    /// country's first group): path, before, after (None: no such file).
    data: Vec<FileChange>,
}

type FileChange = (String, Option<Vec<u8>>, Option<Vec<u8>>);

pub struct Document {
    pub source: Source,
    pub theatre: String,
    repo: RepoFiles,
    /// The repository as last loaded or saved: saving writes only what the
    /// editor changed since, so files changed outside the editor meanwhile
    /// (scripts in VS Code, a git pull) are kept.
    base: RepoFiles,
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
    /// DCS's unit types, for data derived from them (`requiredModules`).
    catalog: Option<Arc<Catalog>>,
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
    extra.insert("task", crate::options::empty_combo_task());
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

/// From an airfield's height to a usual one above it.
fn climb(category: Category, p: &mut Waypoint) {
    let up = if category == Category::Helicopter {
        500.0
    } else {
        2000.0
    };
    p.alt = Some(p.alt.unwrap_or(0.0) + up);
    p.alt_type = Some("BARO".to_owned());
}

/// Empties the paths DCS stores for the legs (`spans`) if the route changed
/// and they did not: they would show the old one. The DCS mission editor
/// works them out again when it opens the mission and finds none.
fn drop_old_spans(before: &Group, after: &mut Group) {
    let (Some(b), Some(a)) = (&before.route, &mut after.route) else {
        return;
    };
    let legs = |r: &dcs_model::Route| -> Vec<_> {
        let leg = |p: &Waypoint| (p.x, p.y, p.action.clone());
        r.points.iter().map(leg).collect()
    };
    let Some(spans) = a.extra.get("spans") else {
        return;
    };
    let empty = Value::Table(Table::default());
    if !spans.semantic_eq(&empty)
        && b.extra.get("spans").is_some_and(|s| s.semantic_eq(spans))
        && legs(b) != legs(a)
    {
        a.extra.insert("spans", empty);
    }
}

/// The airfield a group starts at (`airdromeId` of its first waypoint).
pub fn airfield_of(group: &Group) -> Option<i64> {
    let p = group.route.as_ref()?.points.first()?;
    p.extra.get("airdromeId")?.as_i64()
}

/// Whether a group starts on a runway.
fn on_runway(group: &Group) -> bool {
    let first = group.route.as_ref().and_then(|r| r.points.first());
    first.is_some_and(|p| p.kind.as_deref() == Some("TakeOff"))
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

/// Removes the tasks DCS adds by itself for a group's main task
/// (`auto = true` in a waypoint's ComboTask).
fn remove_auto_tasks(p: &mut Waypoint) {
    let Some(tasks) = p
        .extra
        .get_mut("task")
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("params"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("tasks"))
        .and_then(Value::as_table_mut)
    else {
        return;
    };
    let keep: Vec<Value> = tasks
        .sequence()
        .filter(|t| {
            t.as_table()
                .and_then(|t| t.get("auto"))
                .and_then(Value::as_bool)
                != Some(true)
        })
        .cloned()
        .collect();
    if keep.len() != tasks.sequence().count() {
        // DCS numbers the entries 1, 2, ...
        let keep: Vec<Value> = keep
            .into_iter()
            .enumerate()
            .map(|(i, mut t)| {
                if let Some(t) = t.as_table_mut()
                    && t.get("number").is_some()
                {
                    t.insert("number", Value::Int(i as i64 + 1));
                }
                t
            })
            .collect();
        *tasks = Table::from_sequence(keep);
    }
}

impl Document {
    /// Repository files to rewrite after `changes` (already applied to the
    /// groups), as the DCS editor would on saving:
    /// - a warehouse for each ship unit (`data/warehouses.lua`);
    /// - trigger zones linked to units that turned or are gone, and
    ///   `requiredModules` when unit types changed and the catalog knows the
    ///   modules (`data/mission.lua`).
    fn derived(&self, changes: &[Change]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        // Ship units added and removed.
        let ships = |g: &Option<RepoGroup>| -> BTreeSet<i64> {
            g.iter()
                .filter(|g| g.category == Category::Ship)
                .flat_map(|g| g.group.units.iter().map(|u| u.unit_id))
                .collect()
        };
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for (before, after) in changes {
            let (b, a) = (ships(before), ships(after));
            let side = after
                .as_ref()
                .or(before.as_ref())
                .map(|g| g.side.clone())
                .unwrap_or_default();
            added.extend(a.difference(&b).map(|id| (*id, side.clone())));
            removed.extend(b.difference(&a).copied());
        }
        if !added.is_empty() || !removed.is_empty() {
            match self.with_ship_warehouses(&added, &removed) {
                Ok(Some(text)) => out.push((WAREHOUSES.to_owned(), text)),
                Ok(None) => {}
                Err(e) => eprintln!("warehouses not updated: {e}"),
            }
        }
        let units = |of: fn(&Change) -> &Option<RepoGroup>| -> HashMap<i64, &Unit> {
            let groups = changes.iter().filter_map(|c| of(c).as_ref());
            groups
                .flat_map(|g| g.group.units.iter().map(|u| (u.unit_id, u)))
                .collect()
        };
        let (before, after) = (units(|c| &c.0), units(|c| &c.1));
        let mut moved = crate::zones::UnitChanges::default();
        for (id, b) in &before {
            match after.get(id) {
                None => {
                    moved.gone.insert(*id, (b.x, b.y));
                }
                Some(a) if a.heading != b.heading => {
                    moved.turned.insert(*id, a.heading.unwrap_or(0.0));
                }
                Some(_) => {}
            }
        }
        let zones = crate::zones::follow_units(&self.repo, &moved).unwrap_or_else(|e| {
            eprintln!("trigger zones not updated: {e}");
            None
        });
        let types = |g: &Option<RepoGroup>| -> Vec<String> {
            let mut t: Vec<String> = g.iter().flat_map(|g| group_types(&g.group)).collect();
            t.sort();
            t
        };
        if changes.iter().any(|(b, a)| types(b) != types(a)) {
            match self.with_required_modules(zones.as_deref()) {
                Ok(Some(text)) => {
                    out.push((MISSION.to_owned(), text));
                    return out;
                }
                Ok(None) => {}
                Err(e) => eprintln!("requiredModules not updated: {e}"),
            }
        }
        out.extend(zones.map(|text| (MISSION.to_owned(), text)));
        out
    }

    /// `data/warehouses.lua` with warehouses for the `added` ship units
    /// (id, side) and without those of the `removed` ones; `None` if unchanged.
    fn with_ship_warehouses(
        &self,
        added: &[(i64, String)],
        removed: &[i64],
    ) -> Result<Option<String>, String> {
        let Ok(text) = self.repo.text(WAREHOUSES) else {
            return Ok(None);
        };
        let mut chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
        let root = chunk
            .iter_mut()
            .find(|(n, _)| n == "warehouses")
            .and_then(|(_, v)| v.as_table_mut())
            .ok_or("no warehouses table")?;
        if root.get("warehouses").is_none() {
            root.insert("warehouses", Value::Table(Table::new()));
        }
        let list = root
            .get_mut("warehouses")
            .and_then(Value::as_table_mut)
            .ok_or("warehouses.warehouses is not a table")?;
        for id in removed {
            list.remove(*id);
        }
        for (id, side) in added {
            if list.get(*id).is_none() {
                let mut w = Table::new();
                w.insert("coalition", Value::Str(side.clone()));
                list.insert(*id, Value::Table(w));
            }
        }
        let after = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        Ok((after != text).then_some(after))
    }

    /// `data/mission.lua` with `requiredModules` for the unit types of the
    /// mission (`None` if unchanged or the catalog cannot tell). Modules of
    /// types the catalog does not know (statics, mods not installed) stay.
    /// `text`: the file, if it has just been changed.
    fn with_required_modules(&self, text: Option<&str>) -> Result<Option<String>, String> {
        let Some(catalog) = self.catalog.as_ref().filter(|c| c.origins) else {
            return Ok(None);
        };
        let text = match text {
            Some(t) => t,
            None => self.repo.text(MISSION).map_err(|e| e.to_string())?,
        };
        let mut chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
        let mission = chunk
            .iter_mut()
            .find_map(|(_, v)| v.as_table_mut().filter(|t| t.get("coalition").is_some()))
            .ok_or("no mission table")?;
        let old: BTreeSet<String> = mission
            .get("requiredModules")
            .and_then(Value::as_table)
            .map(|t| {
                t.iter()
                    .filter_map(|(_, v)| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut unknown = false;
        let mut new = BTreeSet::new();
        for t in self.groups.values().flat_map(|g| group_types(&g.group)) {
            match catalog.types.get(&t) {
                Some(info) => new.extend(info.required.clone()),
                None => unknown = true,
            }
        }
        if unknown {
            new.extend(old.iter().cloned());
        }
        if new == old {
            return Ok(None);
        }
        let mut table = Table::new();
        for m in &new {
            table.insert(m.as_str(), Value::Str(m.clone()));
        }
        mission.insert("requiredModules", Value::Table(table));
        Ok(Some(dcs_lua::write_chunk_repo(
            chunk.iter().map(|(n, v)| (n.as_str(), v)),
        )))
    }
}

/// Unit types of a group, train wagons included.
fn group_types(g: &Group) -> Vec<String> {
    let mut out = Vec::new();
    for u in &g.units {
        out.push(u.type_name.clone());
        if let Some(w) = u.extra.get("wagons").and_then(Value::as_table) {
            out.extend(w.sequence().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    out
}

/// The mission's warehouses in a repository.
const WAREHOUSES: &str = "data/warehouses.lua";

/// `f` as the DCS editor writes numbers: 14 significant digits.
fn dcs_digits(f: f64) -> f64 {
    format!("{f:.13e}").parse().unwrap_or(f)
}

/// Rounds the positions and altitudes of `after` that are new (not in
/// `before`) as the DCS editor would write them, so saving the mission there
/// does not change them again. Values already in the group stay as they are.
fn dcs_positions(after: &mut Group, before: Option<&Group>) {
    let mut known: Vec<u64> = Vec::new();
    if let Some(b) = before {
        let mut add = |v: Option<f64>| known.extend(v.map(f64::to_bits));
        add(b.x);
        add(b.y);
        for u in &b.units {
            add(Some(u.x));
            add(Some(u.y));
            add(u.alt);
        }
        for p in b.route.iter().flat_map(|r| &r.points) {
            add(Some(p.x));
            add(Some(p.y));
            add(p.alt);
        }
    }
    let fix = |v: &mut f64| {
        if !known.contains(&v.to_bits()) {
            *v = dcs_digits(*v);
        }
    };
    after.x.iter_mut().for_each(fix);
    after.y.iter_mut().for_each(fix);
    for u in &mut after.units {
        fix(&mut u.x);
        fix(&mut u.y);
        u.alt.iter_mut().for_each(fix);
    }
    for p in after.route.iter_mut().flat_map(|r| &mut r.points) {
        fix(&mut p.x);
        fix(&mut p.y);
        p.alt.iter_mut().for_each(fix);
    }
}

/// The mission's settings and coalitions in a repository.
const MISSION: &str = "data/mission.lua";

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
/// Group and unit ids in tasks (`groupId`, `unitId`, `linkUnit`, at any
/// depth) that refer to the template's own groups and units, renumbered.
fn renumber(t: &mut Table, groups: &HashMap<i64, i64>, units: &HashMap<i64, i64>) {
    let keys: Vec<dcs_lua::Key> = t.iter().map(|(k, _)| k.clone()).collect();
    for k in keys {
        let map = match &k {
            dcs_lua::Key::Str(s) if s == "groupId" => Some(groups),
            dcs_lua::Key::Str(s) if s == "unitId" || s == "linkUnit" => Some(units),
            _ => None,
        };
        let Some(v) = t.get_mut(k.clone()) else {
            continue;
        };
        match (map, &mut *v) {
            (Some(map), Value::Int(id)) => {
                if let Some(n) = map.get(id) {
                    *id = *n;
                }
            }
            (_, Value::Table(inner)) => renumber(inner, groups, units),
            _ => {}
        }
    }
}

/// An aircraft group that starts at an airfield, FARP or ship starts in
/// the air instead: 2000 m (helicopters 500 m), at least 300 m above
/// `ground`.
fn air_start(g: &mut RepoGroup, ground: Option<f64>) {
    if !matches!(g.category, Category::Plane | Category::Helicopter) {
        return;
    }
    let heli = g.category == Category::Helicopter;
    let Some(p) = g.group.route.as_mut().and_then(|r| r.points.first_mut()) else {
        return;
    };
    let kind = p.kind.clone().unwrap_or_default();
    if !(waypoint_linked(p) || kind.starts_with("TakeOff")) {
        return;
    }
    detach(p);
    let floor = ground.unwrap_or(0.0) + 300.0;
    p.alt = Some(f64::max(if heli { 500.0 } else { 2000.0 }, floor));
    p.alt_type = Some("BARO".to_owned());
    p.kind = Some("Turning Point".to_owned());
    p.action = Some("Turning Point".to_owned());
    let alt = p.alt;
    for u in &mut g.group.units {
        u.extra.remove("parking");
        u.extra.remove("parking_id");
        u.alt = alt;
        u.alt_type = Some("BARO".to_owned());
    }
}

fn detach(p: &mut Waypoint) {
    for key in ["airdromeId", "helipadId", "linkUnit", "grassAirfieldId"] {
        p.extra.remove(key);
    }
}

/// Puts the units of a ground group on `units` (east, north, heading in
/// degrees), and its first waypoint under the first one.
fn line_up(group: &mut Group, units: &[(f64, f64, f64)]) -> Result<(), String> {
    if let Some(reason) = locked(group) {
        return Err(reason);
    }
    if units.len() != group.units.len() {
        return Err(format!("it has {} units", group.units.len()));
    }
    for (u, &(east, north, heading)) in group.units.iter_mut().zip(units) {
        (u.x, u.y) = (north, east);
        u.heading = Some(heading.to_radians());
    }
    let &(east, north, _) = units.first().ok_or("it has no units")?;
    (group.x, group.y) = (Some(north), Some(east));
    if let Some(p) = group.route.as_mut().and_then(|r| r.points.first_mut()) {
        (p.x, p.y) = (north, east);
    }
    Ok(())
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

/// An airfield as start or end of a flight: DCS puts the waypoint, and all
/// aircraft of a runway start, on its reference point.
#[derive(Debug, Clone, Copy)]
pub struct Airfield {
    pub id: i64,
    pub east: f64,
    pub north: f64,
    pub height: f64,
}

/// Puts a waypoint at an airfield, with what DCS's editor writes there.
fn attach(p: &mut Waypoint, f: &Airfield, heli: bool) {
    detach(p);
    p.extra.insert("airdromeId", Value::Int(f.id));
    (p.x, p.y) = (f.north, f.east);
    p.alt = Some(f.height.round());
    p.alt_type = Some("BARO".to_owned());
    p.speed = Some(if heli { 150.0 } else { 500.0 } / 3.6);
}

/// The kinds of waypoint of an aircraft group that can be chosen; starts
/// are [`Start`]s.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaypointKind {
    TurningPoint,
    FlyOver,
    Landing,
}

/// How an aircraft group starts.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    Parking,
    ParkingHot,
    Runway,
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
            Start::Runway => ("TakeOff", "From Runway"),
            Start::Ground => ("TakeOffGround", "From Ground Area"),
            Start::GroundHot => ("TakeOffGroundHot", "From Ground Area Hot"),
            Start::Air => ("Turning Point", "Turning Point"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Start::Parking => "parking, cold",
            Start::ParkingHot => "parking, hot",
            Start::Runway => "on the runway",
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
    /// Aircraft: main task, e.g. `Ground Attack`.
    #[serde(default)]
    pub task: Option<String>,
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
    /// How ground units move: one of [`GROUND_ACTIONS`].
    #[serde(default)]
    pub action: Option<String>,
}

/// Movement of ground units that can be set at a waypoint.
pub const GROUND_ACTIONS: &[&str] = &[
    "Off Road", "On Road", "Cone", "Rank", "Diamond", "Vee", "EchelonL", "EchelonR",
];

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
            base: repo.clone(),
            repo,
            local,
            groups,
            saved,
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            saved_edit: 0,
            catalog: None,
        })
    }

    /// Unit data from DCS: with it, edits keep `requiredModules` up to date.
    pub fn set_catalog(&mut self, catalog: Arc<Catalog>) {
        self.catalog = Some(catalog);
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
                if index == points.len() && index > 1 && before.kind.as_deref() == Some("Land") {
                    return Err(format!(
                        "it lands at waypoint {}, the last one: add waypoints before that",
                        index - 1
                    ));
                }
                let like = match points.get(index) {
                    Some(after) if waypoint_linked(before) => after,
                    _ => before,
                };
                let mut p = new_waypoint(category, like, north, east);
                if waypoint_linked(like) {
                    climb(category, &mut p);
                }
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
        self.record_with_data(label, changes, Vec::new())
    }

    /// Like `record`, also changing other repository files.
    fn record_with_data(
        &mut self,
        label: String,
        changes: Vec<Change>,
        data: Vec<FileChange>,
    ) -> Vec<String> {
        let mut changes = changes;
        for (before, after) in &mut changes {
            if let Some(a) = after {
                dcs_positions(&mut a.group, before.as_ref().map(|b| &b.group));
                if let Some(b) = before {
                    drop_old_spans(&b.group, &mut a.group);
                }
            }
        }
        let files = self.set_groups(changes.iter().map(|(b, a)| (b.as_ref(), a.as_ref())));
        let mut data = data;
        for (path, _, after) in &data {
            self.set_file(path, after.as_ref());
        }
        // Data the DCS editor derives from the groups when saving.
        for (path, text) in self.derived(&changes) {
            let old = self.repo.get(&path).map(<[u8]>::to_vec);
            match data.iter_mut().find(|(p, ..)| *p == path) {
                Some(entry) => entry.2 = Some(text.clone().into_bytes()),
                None => data.push((path.clone(), old, Some(text.clone().into_bytes()))),
            }
            self.repo.insert(path, text.into_bytes());
        }
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Edit {
            id,
            label,
            changes,
            data,
        });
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

    fn set_file(&mut self, path: &str, data: Option<&Vec<u8>>) {
        match data {
            Some(d) => self.repo.insert(path, d.clone()),
            None => {
                self.repo.remove(path);
            }
        }
    }

    /// The repository content (groups as last saved; see `groups`).
    pub fn repo(&self) -> &RepoFiles {
        &self.repo
    }

    /// Takes in script files changed outside the editor (new, edited or
    /// deleted in `scripts/`) that the editor itself has not changed.
    pub fn refresh_scripts(&mut self) {
        let Source::Repo(root) = &self.source else {
            return;
        };
        let Ok(disk) = RepoFiles::load(root) else {
            return;
        };
        let paths: BTreeSet<String> = disk
            .under("scripts")
            .chain(self.base.under("scripts"))
            .map(|(rel, _)| format!("scripts/{rel}"))
            .collect();
        for path in paths {
            if self.repo.get(&path) != self.base.get(&path) {
                continue; // changed in the editor
            }
            match disk.get(&path) {
                Some(d) => {
                    self.repo.insert(path.clone(), d.to_vec());
                    self.base.insert(path, d.to_vec());
                }
                None => {
                    self.repo.remove(&path);
                    self.base.remove(&path);
                }
            }
        }
    }

    /// An undoable change of repository files other than groups (scripts,
    /// triggers): `f` changes a copy of the repository.
    pub fn edit_files<T>(
        &mut self,
        label: String,
        f: impl FnOnce(&mut RepoFiles) -> Result<T, String>,
    ) -> Result<T, String> {
        self.refresh_scripts();
        let mut after = self.repo.clone();
        let out = f(&mut after)?;
        let paths: BTreeSet<&String> = self.repo.files.keys().chain(after.files.keys()).collect();
        let data: Vec<FileChange> = paths
            .into_iter()
            .filter(|p| !p.starts_with("groups/"))
            .filter(|p| self.repo.get(p) != after.get(p))
            .map(|p| {
                (
                    p.clone(),
                    self.repo.get(p).map(<[u8]>::to_vec),
                    after.get(p).map(<[u8]>::to_vec),
                )
            })
            .collect();
        if !data.is_empty() {
            self.record_with_data(label, Vec::new(), data);
        }
        Ok(out)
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
        for (path, before, _) in &edit.data {
            self.set_file(path, before.as_ref());
        }
        self.redo.push(edit);
        files
    }

    /// Redoes the newest undone edit; returns the affected files.
    pub fn redo(&mut self) -> Vec<String> {
        let Some(edit) = self.redo.pop() else {
            return Vec::new();
        };
        let files = self.set_groups(edit.changes.iter().map(|(b, a)| (b.as_ref(), a.as_ref())));
        for (path, _, after) in &edit.data {
            self.set_file(path, after.as_ref());
        }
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
        self.set_group_props_with(file, props, &Default::default())
    }

    /// The same; a new frequency goes to the channels of `radios` that
    /// follow the group's.
    pub fn set_group_props_with(
        &mut self,
        file: &str,
        props: &GroupProps,
        radios: &crate::radio::Definitions,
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
                if let Some(task) = &props.task {
                    let old = x.get("task").and_then(Value::as_str).map(str::to_owned);
                    x.insert("task", Value::Str(task.clone()));
                    if let Some(r) = &mut after.group.route {
                        // DCS's own tasks for the old one go, those for the
                        // new one come.
                        if old.as_ref() != Some(task) {
                            r.points.iter_mut().for_each(remove_auto_tasks);
                        }
                        crate::attack::add_role(Some(task), &mut r.points)?;
                    }
                }
                if props.frequency.is_some() || props.modulation.is_some() {
                    crate::radio::follow_group(&mut after.group, radios);
                }
            } else if props.task.is_some() {
                return Err("only aircraft have a main task".to_owned());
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
            if let Some(action) = &props.action {
                if g.category != Category::Vehicle {
                    return Err("only ground units have a movement type".to_owned());
                }
                if !GROUND_ACTIONS.contains(&action.as_str()) {
                    return Err(format!(
                        "movement {action} is none of {}",
                        GROUND_ACTIONS.join(", ")
                    ));
                }
                p.action = Some(action.clone());
            }
            crate::orbit::follow_waypoint(p);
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

    /// Makes waypoint `index` of an aircraft group a turning point, one to
    /// fly over, or a landing at `field` (the last waypoint only, as in DCS).
    pub fn set_waypoint_type(
        &mut self,
        file: &str,
        index: usize,
        kind: WaypointKind,
        field: Option<&Airfield>,
    ) -> Result<String, String> {
        self.edit_route(
            file,
            |g| format!("Change the type of waypoint {index} of {}", g.name),
            |category, points| {
                let heli = category == Category::Helicopter;
                if !heli && category != Category::Plane {
                    return Err("only aircraft have waypoint types".to_owned());
                }
                let last = index + 1 >= points.len();
                // Altitude and speed to go back to from a landing.
                let flown = points[..index.min(points.len())]
                    .iter()
                    .rev()
                    .find(|p| !waypoint_linked(p))
                    .map(|p| (p.alt, p.alt_type.clone(), p.speed));
                let p = points
                    .get_mut(index)
                    .ok_or(format!("no waypoint {index}"))?;
                let old = p.kind.clone().unwrap_or_default();
                if old.starts_with("TakeOff") {
                    return Err("the group starts there: change its start instead".to_owned());
                }
                p.extra.remove("timeReFuAr");
                let action = match kind {
                    WaypointKind::Landing => {
                        if index == 0 || !last {
                            return Err("a group lands at its last waypoint".to_owned());
                        }
                        attach(p, field.ok_or("at which airfield?")?, heli);
                        p.kind = Some("Land".to_owned());
                        p.action = Some("Landing".to_owned());
                        crate::orbit::follow_waypoint(p);
                        return Ok(());
                    }
                    WaypointKind::TurningPoint => "Turning Point",
                    WaypointKind::FlyOver => "Fly Over Point",
                };
                if waypoint_linked(p) {
                    detach(p);
                    match flown {
                        Some((alt, alt_type, speed)) => {
                            (p.alt, p.alt_type, p.speed) = (alt, alt_type, speed);
                        }
                        None => climb(category, p),
                    }
                    crate::orbit::follow_waypoint(p);
                }
                p.kind = Some("Turning Point".to_owned());
                p.action = Some(action.to_owned());
                Ok(())
            },
        )
    }

    /// Sets how a ground group moves from waypoint `index` on (one of
    /// [`GROUND_ACTIONS`]), and with it, as one step, where the waypoint goes
    /// (`to`, not for the first) or where the units stand (`units`, as in
    /// `place_units`).
    pub fn set_movement(
        &mut self,
        file: &str,
        index: usize,
        action: &str,
        to: Option<(f64, f64)>,
        units: Option<&[(f64, f64, f64)]>,
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            if g.category != Category::Vehicle {
                return Err("only ground units have a movement type".to_owned());
            }
            if !GROUND_ACTIONS.contains(&action) {
                return Err(format!(
                    "movement {action} is none of {}",
                    GROUND_ACTIONS.join(", ")
                ));
            }
            let mut after = g.clone();
            if let Some(units) = units {
                line_up(&mut after.group, units)?;
            }
            let route = after.group.route.as_mut().ok_or("it has no route")?;
            let p = route.points.get_mut(index);
            let p = p.ok_or(format!("no waypoint {index}"))?;
            p.action = Some(action.to_owned());
            if let Some((east, north)) = to.filter(|_| index > 0) {
                (p.x, p.y) = (north, east);
            }
            let label = format!("Waypoint {index} of {}: {action}", g.group.name);
            Ok((label, after))
        })
    }

    /// Sets an option (ROE, alarm state, ...; see [`crate::options`]) at
    /// waypoint `index`, or removes it (no value). `entry` picks one of
    /// several entries of the same option.
    pub fn set_waypoint_option(
        &mut self,
        file: &str,
        index: usize,
        key: &str,
        value: Option<&OptionValue>,
        entry: Option<usize>,
    ) -> Result<String, String> {
        self.edit_route(
            file,
            |g| format!("Change options at waypoint {index} of {}", g.name),
            |category, points| {
                let p = points
                    .get_mut(index)
                    .ok_or(format!("no waypoint {index}"))?;
                match value {
                    Some(v) => options::set(category, p, key, v, entry),
                    None => options::remove(p, key, entry),
                }
            },
        )
    }

    /// Adds an attack to waypoint `index` (no `entry`), changes the one at
    /// `entry` of its task list, or removes that (no `attack`).
    pub fn set_attack(
        &mut self,
        file: &str,
        index: usize,
        entry: Option<usize>,
        attack: Option<&crate::attack::Attack>,
    ) -> Result<String, String> {
        use crate::attack::Target;
        let own = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?;
        let task = own.group.extra.get("task").and_then(Value::as_str);
        let task = task.map(str::to_owned);
        let mut target = Target::Point;
        if let Some(a) = attack {
            let found = match a.kind.as_str() {
                "bombing_runway" => {
                    target = Target::Runway;
                    None
                }
                "attack_group" => {
                    let id = a.target_group.ok_or("the target group is missing")?;
                    let g = self.groups.values().find(|g| g.group.group_id == id);
                    Some(g.ok_or_else(|| format!("there is no group with id {id}"))?)
                }
                "attack_unit" => {
                    let id = a.target_unit.ok_or("the target unit is missing")?;
                    let has = |g: &&RepoGroup| g.group.units.iter().any(|u| u.unit_id == id);
                    let g = self.groups.values().find(has);
                    Some(g.ok_or_else(|| format!("there is no unit with id {id}"))?)
                }
                _ => None,
            };
            if let Some(g) = found {
                if g.side == own.side {
                    return Err(format!(
                        "{} is on the same side as {}",
                        g.group.name, own.group.name
                    ));
                }
                if a.kind == "attack_group" && g.category == Category::Static {
                    return Err("for a static object use attack_unit".to_owned());
                }
                target = Target::Of(g.category);
            }
        }
        self.edit_route(
            file,
            |g| format!("Change the attacks at waypoint {index} of {}", g.name),
            |category, points| {
                let p = points
                    .get_mut(index)
                    .ok_or(format!("no waypoint {index}"))?;
                crate::attack::set(category, task.as_deref(), p, entry, attack, target)
            },
        )
    }

    /// Sets the orbit at waypoint `index`, or removes it.
    pub fn set_orbit(
        &mut self,
        file: &str,
        index: usize,
        orbit: Option<&crate::orbit::Orbit>,
    ) -> Result<String, String> {
        self.edit_route(
            file,
            |g| format!("Change the orbit at waypoint {index} of {}", g.name),
            |category, points| {
                let last = index + 1 >= points.len();
                let p = points
                    .get_mut(index)
                    .ok_or(format!("no waypoint {index}"))?;
                crate::orbit::set(category, p, orbit, last)
            },
        )
    }

    /// The radio channels of a unit of a player.
    pub fn radio_channels(
        &self,
        file: &str,
        index: usize,
        defs: &crate::radio::Definitions,
    ) -> Result<crate::radio::Radios, String> {
        let g = self.group(file).ok_or("no such group")?;
        let u = g.group.units.get(index).ok_or("no such unit")?;
        if !crate::radio::is_player(u) {
            return Err(format!(
                "{}: only aircraft of players have channels (skill Player or Client)",
                u.name
            ));
        }
        let mut others = self.groups().flat_map(|g| &g.group.units);
        let (known, radios) =
            crate::radio::radios_of(defs, u, &mut others).unwrap_or((false, Vec::new()));
        Ok(crate::radio::view(known, &radios, &g.group, u))
    }

    /// Changes radio channels of `units` of a group (empty: all players of
    /// the type of the first one, or of the one copied from).
    pub fn set_radio(
        &mut self,
        file: &str,
        units: &[usize],
        change: &crate::radio::RadioChange,
        defs: &crate::radio::Definitions,
    ) -> Result<Vec<String>, String> {
        use crate::radio;
        self.change(file, |doc, g| {
            if !matches!(g.category, Category::Plane | Category::Helicopter) {
                return Err("only aircraft have radio channels".to_owned());
            }
            let all = &g.group.units;
            let from = match change.copy_from {
                Some(from) => Some(all.get(from).ok_or(format!("no unit {from}"))?),
                None => None,
            };
            let first = from.or_else(|| all.iter().find(|u| radio::is_player(u)));
            let first = first.ok_or("no aircraft of the group is flown by a player")?;
            let players: Vec<usize> = (all.iter().enumerate())
                .filter(|(_, u)| radio::is_player(u) && u.type_name == first.type_name)
                .map(|(i, _)| i)
                .collect();
            let mut after = g.clone();
            for &i in if units.is_empty() { &players } else { units } {
                let u = all.get(i).ok_or(format!("no unit {i}"))?;
                let mut others = doc.groups().flat_map(|g| &g.group.units);
                let radios = match radio::radios_of(defs, u, &mut others) {
                    Some((_, radios)) => radios,
                    None if change.channels.is_empty() => Vec::new(),
                    None => return Err(format!("the radios of {} are not known", u.type_name)),
                };
                radio::change(&mut after.group, i, &radios, change, from, defs)?;
            }
            let label = match units {
                [i] => format!("Change the radios of {}", all[*i].name),
                _ => format!("Change the radios of {}", g.group.name),
            };
            Ok((label, after))
        })
    }

    /// Changes the payload of `units` of a group (empty: all).
    pub fn set_payload(
        &mut self,
        file: &str,
        units: &[usize],
        change: &crate::loadout::PayloadChange,
        weapons: &crate::loadout::Weapons,
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            if !matches!(g.category, Category::Plane | Category::Helicopter) {
                return Err("only aircraft have a loadout".to_owned());
            }
            let mut after = g.clone();
            let all: Vec<usize> = (0..after.group.units.len()).collect();
            for &i in if units.is_empty() { &all } else { units } {
                let from = match change.copy_from {
                    Some(from) => Some(g.group.units.get(from).ok_or(format!("no unit {from}"))?),
                    None => None,
                };
                let unit = after.group.units.get_mut(i).ok_or(format!("no unit {i}"))?;
                crate::loadout::change(unit, change, from, weapons)?;
            }
            let label = match units {
                [i] => format!("Change the loadout of {}", g.group.units[*i].name),
                _ => format!("Change the loadout of {}", g.group.name),
            };
            Ok((label, after))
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
        field: Option<&Airfield>,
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
                Start::Runway => {
                    attach(p, field.ok_or("which airfield's runway?")?, heli);
                }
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
            let (x, y) = (p.x, p.y);
            if start == Start::Runway {
                (after.group.x, after.group.y) = (Some(x), Some(y));
            }
            for (k, u) in after.group.units.iter_mut().enumerate() {
                if start == Start::Runway {
                    (u.x, u.y) = (x, y);
                } else if current == "TakeOff" && detached {
                    // On the runway they were all in one place.
                    let k = k as f64 * 40.0;
                    (u.x, u.y) = (x - k, y + k);
                }
                if detached || start == Start::Runway {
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
        let first = src.group.route.as_ref().and_then(|r| r.points.first());
        let at_field = airfield_of(&src.group).is_some();
        // The copy takes off from the same runway.
        let runway = at_field && on_runway(&src.group);
        let parked = at_field && !runway;
        if !at_field && first.is_some_and(waypoint_linked) {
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
        if !at_field {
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
    /// Adds a unit like the group's last one, of type `of_type` if given
    /// (ground units and ships only: a flight has one type), with whether
    /// the country has that type.
    pub fn add_unit(
        &mut self,
        file: &str,
        parking: Option<(i64, Vec<Stand>)>,
        of_type: Option<(&crate::catalog::TypeInfo, Option<bool>)>,
    ) -> Result<Vec<String>, String> {
        self.change(file, |doc, g| {
            let air = matches!(g.category, Category::Plane | Category::Helicopter);
            if air && g.group.units.len() >= 4 {
                return Err("an aircraft group has at most 4 units".to_owned());
            }
            if let Some((info, has)) = of_type {
                if air {
                    return Err("the units of a flight have one type".to_owned());
                }
                if info.category != g.category.key() {
                    return Err(format!("{} is not a {}", info.name, g.category.key()));
                }
                if has == Some(false) {
                    return Err(format!(
                        "{} does not have {} (DCS would leave it out)",
                        g.country, info.name
                    ));
                }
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
            if !on_runway(&g.group) {
                u.y += (f_n - fe) * spacing; // east: right (cos) minus forward (sin)
                u.x += (-fe - f_n) * spacing; // north: right (-sin) minus forward (cos)
            }
            if let Some((info, _)) = of_type
                && u.type_name != info.type_name
            {
                u.type_name = info.type_name.clone();
                u.extra.remove("livery_id");
            }
            let mut after = g.clone();
            after.group.units.push(u);
            if let Some((airbase, stands)) = &parking {
                after = doc.parked(&after, *airbase, stands)?;
            } else if airfield_of(&g.group).is_some() && !on_runway(&g.group) {
                return Err("a parked group's new unit needs a parking spot".to_owned());
            }
            Ok((format!("Add a unit to {}", g.group.name), after))
        })
    }

    /// Moves unit `index` alone to (`east`, `north`); the group's position
    /// and route stay (in the DCS editor: dragging a wingman, or the leader
    /// with Ctrl).
    pub fn move_unit(
        &mut self,
        file: &str,
        index: usize,
        east: f64,
        north: f64,
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            if let Some(reason) = locked(&g.group) {
                return Err(reason);
            }
            if index >= g.group.units.len() {
                return Err(format!("it has no unit {}", index + 1));
            }
            let mut after = g.clone();
            let u = &mut after.group.units[index];
            u.x = north;
            u.y = east;
            Ok((format!("Move {}", u.name), after))
        })
    }

    /// Puts all units of a ground group somewhere: per unit east, north and
    /// heading in degrees. The group and its first waypoint go to the first.
    pub fn place_units(
        &mut self,
        file: &str,
        units: &[(f64, f64, f64)],
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            if g.category != Category::Vehicle {
                return Err("only ground groups can be lined up".to_owned());
            }
            let mut after = g.clone();
            line_up(&mut after.group, units)?;
            Ok((format!("Line up {}", g.group.name), after))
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

    /// Changes the type of unit `index`, or for aircraft of the whole flight.
    /// Type-specific fields go: aircraft get DCS's default payload (fuel,
    /// chaff, flares, gun, no stores) and no livery, radio presets or
    /// aircraft options; a flight whose task the new type cannot do gets
    /// its default task (and loses the tasks DCS added for the old one).
    /// Players and clients become `High` on a type players cannot fly.
    /// `country_has`: whether the group's country has the type, if known.
    pub fn set_unit_type(
        &mut self,
        file: &str,
        index: usize,
        info: &crate::catalog::TypeInfo,
        country_has: Option<bool>,
    ) -> Result<Vec<String>, String> {
        self.change(file, |_, g| {
            if info.category != g.category.key() {
                return Err(format!("{} is not a {}", info.name, g.category.key()));
            }
            if country_has == Some(false) {
                return Err(format!(
                    "{} does not have {} (DCS would leave it out)",
                    g.country, info.name
                ));
            }
            if index >= g.group.units.len() {
                return Err(format!("it has no unit {}", index + 1));
            }
            let air = matches!(g.category, Category::Plane | Category::Helicopter);
            let mut after = g.clone();
            let units: Vec<usize> = if air {
                (0..after.group.units.len()).collect()
            } else {
                vec![index]
            };
            for i in units {
                let u = &mut after.group.units[i];
                if u.type_name == info.type_name {
                    continue;
                }
                u.type_name = info.type_name.clone();
                for key in [
                    "livery_id",
                    "AddPropAircraft",
                    "Radio",
                    "dataCartridge",
                    "datalinks",
                    "hardpoint_racks",
                ] {
                    u.extra.remove(key);
                }
                if air {
                    let payload = format!(
                        "{{ fuel = {}, flare = {}, chaff = {}, gun = 100, pylons = {{}} }}",
                        info.fuel.unwrap_or(0.0),
                        info.flare.unwrap_or(0),
                        info.chaff.unwrap_or(0)
                    );
                    u.extra.insert(
                        "payload",
                        dcs_lua::parse_value(&payload).map_err(|e| e.to_string())?,
                    );
                    let flies = matches!(u.skill.as_deref(), Some("Player" | "Client"));
                    if flies && !info.player {
                        u.skill = Some("High".to_owned());
                    }
                }
            }
            if air {
                let task = after.group.extra.get("task").and_then(Value::as_str);
                let can = task.is_some_and(|t| info.tasks.iter().any(|x| x == t));
                if !info.tasks.is_empty()
                    && !can
                    && let Some(default) = &info.default_task
                {
                    after
                        .group
                        .extra
                        .insert("task", Value::Str(default.clone()));
                    for p in after
                        .group
                        .route
                        .iter_mut()
                        .flat_map(|r| r.points.iter_mut())
                    {
                        remove_auto_tasks(p);
                    }
                    if let Some(r) = &mut after.group.route {
                        crate::attack::add_role(Some(default), &mut r.points)?;
                    }
                }
            }
            let what = if air {
                g.group.name.clone()
            } else {
                g.group.units[index].name.clone()
            };
            Ok((format!("Change {what} to {}", info.name), after))
        })
    }

    /// Country ids of each side (`coalitions` in `data/mission.lua`): the
    /// countries a side may have, with groups or not.
    pub fn coalition_ids(&self) -> Vec<(String, i64)> {
        let Some(m) = self.mission_table() else {
            return Vec::new();
        };
        let Some(c) = m.get("coalitions").and_then(Value::as_table) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for side in ["blue", "red", "neutrals"] {
            let ids = c.get(side).and_then(Value::as_table);
            for id in ids
                .into_iter()
                .flat_map(|t| t.sequence())
                .filter_map(Value::as_i64)
            {
                out.push((side.to_owned(), id));
            }
        }
        out
    }

    /// The `mission` table of `data/mission.lua`.
    fn mission_table(&self) -> Option<Table> {
        let text = self.repo.text(MISSION).ok()?;
        let chunk = dcs_lua::parse_chunk(text).ok()?;
        chunk.into_iter().find_map(|(_, v)| {
            v.as_table()
                .filter(|t| t.get("coalition").is_some())
                .cloned()
        })
    }

    /// `data/mission.lua` with country `id` `name` added to `side`'s
    /// coalition (as the DCS editor lists a country once it has units).
    fn with_country(&self, side: &str, id: i64, name: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
        let text = self.repo.text(MISSION).map_err(|e| e.to_string())?;
        let mut chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
        let mission = chunk
            .iter_mut()
            .find_map(|(_, v)| v.as_table_mut().filter(|t| t.get("coalition").is_some()))
            .ok_or("data/mission.lua has no coalitions")?;
        let side_table = mission
            .get_mut("coalition")
            .and_then(Value::as_table_mut)
            .and_then(|c| c.get_mut(side))
            .and_then(Value::as_table_mut)
            .ok_or_else(|| format!("data/mission.lua has no coalition {side}"))?;
        if side_table.get("country").is_none() {
            side_table.insert("country", Value::Table(Table::new()));
        }
        let list = side_table
            .get_mut("country")
            .and_then(Value::as_table_mut)
            .ok_or("coalition country is not a list")?;
        let mut entry = Table::new();
        entry.insert("id", Value::Int(id));
        entry.insert("name", Value::Str(name.to_owned()));
        let next = list.sequence().count() as i64 + 1;
        list.insert(next, Value::Table(entry));
        let after = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        Ok((text.as_bytes().to_vec(), after.into_bytes()))
    }

    /// Moves countries (by id, `name` for the edit's label) to another side,
    /// with their groups and the warehouses of those, as the DCS editor does.
    /// Airfields keep their side: they belong to no country. Returns the
    /// affected files.
    pub fn move_countries(
        &mut self,
        moves: &[(i64, String)],
        name: impl Fn(i64) -> String,
    ) -> Result<Vec<String>, String> {
        const SIDES: [&str; 3] = ["blue", "red", "neutrals"];
        let text = self.repo.text(MISSION).map_err(|e| e.to_string())?;
        let mut chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
        let mission = chunk
            .iter_mut()
            .find_map(|(_, v)| v.as_table_mut().filter(|t| t.get("coalition").is_some()))
            .ok_or("data/mission.lua has no coalitions")?;
        let mut groups: Vec<Change> = Vec::new();
        let mut units: HashMap<i64, &str> = HashMap::new();
        let mut names = Vec::new();
        for (id, side) in moves {
            let side = SIDES
                .into_iter()
                .find(|s| s == side)
                .ok_or_else(|| format!("no side {side}"))?;
            let of = |c: &Value| c.as_table()?.get("id")?.as_i64();
            // The ids of each side's countries, and those it has used.
            let old = mission.clone();
            let ids = take_from_lists(mission, &["coalitions"], &[], |v| v.as_i64() == Some(*id));
            let entries = take_from_lists(mission, &["coalition"], &["country"], |v| {
                of(v) == Some(*id)
            });
            if ids.is_empty() && entries.is_empty() {
                return Err(format!("{} is not in this mission", name(*id)));
            }
            if entries.len() > 1 {
                return Err(format!("{} is on several sides in this mission", name(*id)));
            }
            if ids.iter().chain(&entries).all(|(from, _)| *from == side) {
                *mission = old; // there already
                continue;
            }
            add_to_list(mission, &["coalitions", side], Value::Int(*id))?;
            for (from, entry) in entries {
                let country = entry
                    .as_table()
                    .and_then(|c| c.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let key = dcs_repo::collision_key(&dcs_repo::sanitize(country));
                for g in self.groups.values() {
                    if g.side != from || from == side || dcs_repo::collision_key(&g.country) != key
                    {
                        continue;
                    }
                    let mut to = g.clone();
                    to.side = side.to_owned();
                    let rest = g.path.strip_prefix(&format!("groups/{from}/"));
                    let rest = rest.ok_or_else(|| format!("{}: unexpected place", g.path))?;
                    to.path = format!("groups/{side}/{rest}");
                    units.extend(g.group.units.iter().map(|u| (u.unit_id, side)));
                    groups.push((Some(g.clone()), Some(to)));
                }
                add_to_list(mission, &["coalition", side, "country"], entry)?;
            }
            names.push(format!("{} to {side}", name(*id)));
        }
        let empty = |side: &str| {
            let list = mission.get("coalitions").and_then(Value::as_table);
            let list = list.and_then(|c| c.get(side)?.as_table());
            list.is_none_or(Table::is_empty)
        };
        if empty("blue") && empty("red") {
            return Err("blue and red cannot both be without a country".to_owned());
        }
        let after = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        let mut data = Vec::new();
        if after != text {
            let before = text.as_bytes().to_vec();
            data.push((MISSION.to_owned(), Some(before), Some(after.into_bytes())));
        }
        if let Some((before, after)) = self.warehouses_to_sides(&units)? {
            data.push((WAREHOUSES.to_owned(), Some(before), Some(after)));
        }
        if data.is_empty() && groups.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.record_with_data(format!("Move {}", names.join(", ")), groups, data))
    }

    /// `data/warehouses.lua`, before and after the warehouses of units
    /// (ships, helipads) go to the unit's new side; none if unchanged.
    #[allow(clippy::type_complexity)]
    fn warehouses_to_sides(
        &self,
        units: &HashMap<i64, &str>,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>, String> {
        let Ok(text) = self.repo.text(WAREHOUSES) else {
            return Ok(None);
        };
        let mut chunk = dcs_lua::parse_chunk(text).map_err(|e| e.to_string())?;
        let list = chunk
            .iter_mut()
            .find(|(n, _)| n == "warehouses")
            .and_then(|(_, v)| v.as_table_mut()?.get_mut("warehouses")?.as_table_mut());
        let mut changed = false;
        if let Some(list) = list {
            for (id, side) in units {
                let w = list.get_mut(*id).and_then(Value::as_table_mut);
                let Some(w) = w else { continue };
                if w.get("coalition").and_then(Value::as_str).is_some() {
                    w.insert("coalition", Value::Str((*side).to_owned()));
                    changed = true;
                }
            }
        }
        if !changed {
            return Ok(None);
        }
        let after = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        Ok(Some((text.as_bytes().to_vec(), after.into_bytes())))
    }

    /// Countries of the mission by side (`blue`, `red`, `neutrals`), as
    /// `data/mission.lua` lists them: new groups can use these.
    pub fn countries(&self) -> Vec<(String, String)> {
        let Ok(text) = self.repo.text("data/mission.lua") else {
            return Vec::new();
        };
        let Ok(chunk) = dcs_lua::parse_chunk(text) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (_, v) in &chunk {
            let Some(coalition) = v
                .as_table()
                .and_then(|m| m.get("coalition"))
                .and_then(Value::as_table)
            else {
                continue;
            };
            for side in ["blue", "red", "neutrals"] {
                let list = coalition
                    .get(side)
                    .and_then(Value::as_table)
                    .and_then(|s| s.get("country"))
                    .and_then(Value::as_table);
                for c in list.into_iter().flat_map(|l| l.sequence()) {
                    if let Some(name) = c
                        .as_table()
                        .and_then(|c| c.get("name"))
                        .and_then(Value::as_str)
                    {
                        out.push((side.to_owned(), name.to_owned()));
                    }
                }
            }
        }
        out
    }

    /// A new group of one unit of type `info` for `country` at (`north`,
    /// `east`). A country the mission does not list yet is added to `side`
    /// with `country_id` (in the same edit). Aircraft start in the air (2000 m, or 500 m
    /// for helicopters, at least 300 m above `ground`) or, with `parking`,
    /// parked cold on that stand; ground units and ships on the ground.
    /// Returns the affected files; the new one is last.
    #[allow(clippy::too_many_arguments)]
    pub fn new_group(
        &mut self,
        side: &str,
        country: &str,
        info: &crate::catalog::TypeInfo,
        north: f64,
        east: f64,
        ground: Option<f64>,
        parking: Option<(i64, Stand)>,
        country_id: Option<i64>,
    ) -> Result<Vec<String>, String> {
        let category = match info.category.as_str() {
            "plane" => Category::Plane,
            "helicopter" => Category::Helicopter,
            "vehicle" => Category::Vehicle,
            "ship" => Category::Ship,
            other => return Err(format!("cannot make a group of {other} units")),
        };
        let (dir, data) = self.country_dir(side, country, country_id)?;
        let (x, y) = (north, east);
        let ground = ground.unwrap_or(0.0);
        let combo = r#"task = { id = "ComboTask", params = { tasks = {} } }"#;
        let point = |alt: f64, kind: &str, action: &str, speed: f64| {
            format!(
                r#"{{ alt = {alt}, alt_type = "BARO", type = "{kind}", action = "{action}", speed = {speed},
                     x = {x}, y = {y}, ETA = 0, ETA_locked = true, speed_locked = true,
                     formation_template = "", name = "", {combo} }}"#
            )
        };
        let (prefix, text) = match category {
            Category::Plane | Category::Helicopter => {
                let heli = category == Category::Helicopter;
                let alt = f64::max(if heli { 500.0 } else { 2000.0 }, ground + 300.0).round();
                let speed = if heli {
                    55.0
                } else {
                    info.speed.unwrap_or(200.0).clamp(100.0, 300.0)
                };
                let task = info
                    .default_task
                    .clone()
                    .unwrap_or_else(|| "Nothing".to_owned());
                let callsign = self.new_callsign(side, &dir);
                (
                    if heli { "Rotary" } else { "Aerial" },
                    format!(
                        r#"{{ name = "", groupId = 0, task = {task:?}, modulation = 0,
                             frequency = {freq}, communication = true, start_time = 0,
                             radioSet = false,
                             uncontrolled = false, hidden = false, tasks = {{}}, x = {x}, y = {y},
                             route = {{ points = {{ {point} }} }},
                             units = {{ {{ name = "", unitId = 0, type = "", x = {x}, y = {y},
                               alt = {alt}, alt_type = "BARO", heading = 0, psi = 0,
                               skill = "Average", speed = {speed}, onboard_num = "010",
                               payload = {{ fuel = {fuel}, flare = {flare}, chaff = {chaff},
                                            gun = 100, pylons = {{}} }},
                               callsign = {callsign} }} }} }}"#,
                        freq = if heli { 127.5 } else { 251.0 },
                        point = point(alt, "Turning Point", "Turning Point", speed),
                        fuel = info.fuel.unwrap_or(0.0),
                        flare = info.flare.unwrap_or(0),
                        chaff = info.chaff.unwrap_or(0),
                    ),
                )
            }
            Category::Vehicle => (
                "Ground",
                format!(
                    r#"{{ name = "", groupId = 0, task = "Ground Nothing", taskSelected = true,
                         visible = false, hidden = false, tasks = {{}},
                         start_time = 0, x = {x}, y = {y},
                         route = {{ spans = {{}}, points = {{ {point} }} }},
                         units = {{ {{ name = "", unitId = 0, type = "", x = {x}, y = {y},
                           heading = 0, skill = "Average", playerCanDrive = true,
                           coldAtStart = false }} }} }}"#,
                    point = point(ground.round(), "Turning Point", "Off Road", 0.0),
                ),
            ),
            _ => (
                "Naval",
                format!(
                    r#"{{ name = "", groupId = 0, visible = false, hidden = false, tasks = {{}},
                         start_time = 0, x = {x}, y = {y},
                         route = {{ points = {{ {point} }} }},
                         units = {{ {{ name = "", unitId = 0, type = "", x = {x}, y = {y},
                           heading = 0, skill = "Average" }} }} }}"#,
                    point = point(0.0, "Turning Point", "Turning Point", 0.0),
                ),
            ),
        };
        let value = dcs_lua::parse_value(&text).map_err(|e| format!("group template: {e}"))?;
        let table = value.as_table().cloned().ok_or("group template")?;
        let mut group = Group::from_table(table).map_err(|e| format!("group template: {e}"))?;
        let name = self.unique_name(&format!("{prefix}-1"), |n| self.group_named(n));
        group.name = name.clone();
        let task = group.extra.get("task").and_then(Value::as_str);
        let task = task.map(str::to_owned);
        if let Some(r) = &mut group.route {
            crate::attack::add_role(task.as_deref(), &mut r.points)?;
        }
        group.group_id = self.next_group_id();
        let u = &mut group.units[0];
        u.unit_id = self.next_unit_id();
        u.type_name = info.type_name.clone();
        u.name = self.unique_name(&format!("{name}-1"), |n| self.unit_named(n));
        let mut g = RepoGroup {
            path: format!("groups/{side}/{dir}/{}/", category.key()),
            side: side.to_owned(),
            country: dir,
            category,
            group,
        };
        g.path = self.file_for(&g, &name);
        if let Some((airbase, stand)) = parking {
            g = self.parked(&g, airbase, &[stand])?;
        }
        let label = format!("New group {name} ({})", info.name);
        let path = g.path.clone();
        let mut files = self.record_with_data(label, vec![(None, Some(g))], data);
        files.retain(|f| f != &path);
        files.push(path);
        Ok(files)
    }

    /// The folder of `country` of `side`, and the change to the mission
    /// that adds the country to `side` (with `country_id`) if it is not
    /// listed yet.
    fn country_dir(
        &self,
        side: &str,
        country: &str,
        country_id: Option<i64>,
    ) -> Result<(String, Vec<FileChange>), String> {
        let key = dcs_repo::collision_key(&dcs_repo::sanitize(country));
        let listed = self
            .countries()
            .iter()
            .any(|(s, c)| s == side && dcs_repo::collision_key(&dcs_repo::sanitize(c)) == key);
        let mut data = Vec::new();
        if !listed {
            let id = country_id
                .filter(|id| self.coalition_ids().contains(&(side.to_owned(), *id)))
                .ok_or_else(|| format!("{country} is not a country of {side} in this mission"))?;
            let (before, after) = self.with_country(side, id, country)?;
            data.push((MISSION.to_owned(), Some(before), Some(after)));
        }
        // The country's folder as the repository has it, else as import names it.
        let dir = self
            .groups
            .values()
            .find(|g| g.side == side && dcs_repo::collision_key(&g.country) == key)
            .map(|g| g.country.clone())
            .unwrap_or_else(|| dcs_repo::sanitize(country));
        Ok((dir, data))
    }

    /// The groups for a template from group `file`: it and the groups of its
    /// side with a unit within `radius` metres of its first unit (the
    /// template's origin). Returns the side, country folder, origin (x
    /// north, y east) and the groups, `file` first.
    #[allow(clippy::type_complexity)]
    pub fn template_groups(
        &self,
        file: &str,
        radius: f64,
    ) -> Result<(String, String, (f64, f64), Vec<(Category, Group)>), String> {
        let g = self
            .groups
            .get(file)
            .ok_or_else(|| format!("no group in {file}"))?;
        let u = g.group.units.first().ok_or("the group has no units")?;
        let origin = (u.x, u.y);
        let mut out = vec![(g.category, g.group.clone())];
        if radius > 0.0 {
            for o in self.groups.values() {
                if o.path == g.path || o.side != g.side {
                    continue;
                }
                let near = o
                    .group
                    .units
                    .iter()
                    .any(|u| (u.x - origin.0).hypot(u.y - origin.1) <= radius);
                if near {
                    out.push((o.category, o.group.clone()));
                }
            }
        }
        Ok((g.side.clone(), g.country.clone(), origin, out))
    }

    /// Places template `t`, turned by `turn` radians clockwise around its
    /// origin, with the origin at (`north`, `east`) for `country`
    /// of `side` (added to the mission with `country_id` if needed), as one
    /// edit: new group and unit ids (references between its groups follow),
    /// unique names, the next free flight numbers, `Client` for `Player`.
    /// Aircraft that start at an airfield, FARP or ship start in the air
    /// instead (`ground`: terrain height at the origin). Returns the affected
    /// files; the new ones last.
    #[allow(clippy::too_many_arguments)]
    pub fn place_template(
        &mut self,
        t: &dcs_repo::templates::Template,
        side: &str,
        country: &str,
        country_id: Option<i64>,
        north: f64,
        east: f64,
        turn: f64,
        ground: Option<f64>,
    ) -> Result<Vec<String>, String> {
        let (dir, data) = self.country_dir(side, country, country_id)?;
        let placed = t.placed(north, east, turn);
        let mut next_unit = self.next_unit_id();
        // Old ids to new ones, for tasks that refer to another group or unit
        // of the template.
        let mut group_ids = HashMap::new();
        let mut unit_ids = HashMap::new();
        for (next_group, (_, g)) in (self.next_group_id()..).zip(&placed) {
            group_ids.insert(g.group_id, next_group);
            for u in &g.units {
                unit_ids.insert(u.unit_id, next_unit);
                next_unit += 1;
            }
        }
        let mut names: Vec<String> = Vec::new();
        let mut unit_names: Vec<String> = Vec::new();
        let mut flights: HashMap<i64, i64> = HashMap::new();
        let mut new_groups = Vec::new();
        for (category, mut group) in placed {
            let old_name = group.name.clone();
            let name = self.unique_name(&old_name, |n| {
                self.group_named(n) || names.iter().any(|m| m == n)
            });
            names.push(name.clone());
            group.name = name.clone();
            group.group_id = group_ids[&group.group_id];
            // Callsign flight: the next free one of its name, counting the
            // groups placed before.
            let mut rg = RepoGroup {
                path: format!("groups/{side}/{dir}/{}/", category.key()),
                side: side.to_owned(),
                country: dir.clone(),
                category,
                group,
            };
            let index = rg.group.units.first().and_then(|u| callsign_part(u, 1));
            let flight = index.and_then(|i| {
                let f = flights
                    .get(&i)
                    .map(|f| f + 1)
                    .or_else(|| self.next_flight(&rg))?;
                (f <= 9).then(|| {
                    flights.insert(i, f);
                    f
                })
            });
            for u in &mut rg.group.units {
                u.unit_id = unit_ids[&u.unit_id];
                let wanted = match u.name.strip_prefix(&old_name) {
                    Some(rest) => format!("{name}{rest}"),
                    None => u.name.clone(),
                };
                u.name = self.unique_name(&wanted, |n| {
                    self.unit_named(n) || unit_names.iter().any(|m| m == n)
                });
                unit_names.push(u.name.clone());
                if u.skill.as_deref() == Some("Player") {
                    u.skill = Some("Client".to_owned());
                }
                if let Some(f) = flight {
                    set_callsign(u, Some(f), None);
                }
            }
            renumber(&mut rg.group.extra, &group_ids, &unit_ids);
            if let Some(route) = &mut rg.group.route {
                for p in &mut route.points {
                    renumber(&mut p.extra, &group_ids, &unit_ids);
                }
            }
            air_start(&mut rg, ground);
            rg.path = self.file_for(&rg, &name);
            // Two new groups of the same file name in one folder.
            while new_groups.iter().any(|o: &RepoGroup| {
                dcs_repo::collision_key(&o.path) == dcs_repo::collision_key(&rg.path)
            }) {
                rg.path = format!(
                    "{}/{}~{}.lua",
                    dir_of(&rg.path),
                    dcs_repo::sanitize(&name),
                    rg.group.group_id
                );
            }
            new_groups.push(rg);
        }
        let label = format!("Place template {}", t.name);
        let paths: Vec<String> = new_groups.iter().map(|g| g.path.clone()).collect();
        let changes = new_groups.into_iter().map(|g| (None, Some(g))).collect();
        let mut files = self.record_with_data(label, changes, data);
        files.retain(|f| !paths.contains(f));
        files.extend(paths);
        Ok(files)
    }

    /// A callsign for a new aircraft group of `country_dir`: a number if the
    /// country's aircraft use numbers (the next free one), else the next
    /// free `Enfield` flight.
    fn new_callsign(&self, side: &str, country_dir: &str) -> String {
        let aircraft = || {
            self.groups
                .values()
                .filter(|g| matches!(g.category, Category::Plane | Category::Helicopter))
                .flat_map(|g| g.group.units.iter().map(move |u| (g, u)))
        };
        let numbers = aircraft()
            .filter(|(g, _)| g.side == side && g.country == country_dir)
            .any(|(_, u)| matches!(u.extra.get("callsign"), Some(Value::Int(_))));
        if numbers {
            let max = aircraft()
                .filter_map(|(_, u)| u.extra.get("callsign").and_then(Value::as_i64))
                .max()
                .unwrap_or(100);
            return (max + 1).to_string();
        }
        let flight = aircraft()
            .filter(|(g, u)| g.side == side && callsign_part(u, 1) == Some(1))
            .filter_map(|(_, u)| callsign_part(u, 2))
            .max()
            .unwrap_or(0)
            + 1;
        let flight = flight.min(9);
        format!(r#"{{ 1, {flight}, 1, name = "Enfield{flight}1" }}"#)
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
        if to.is_some() {
            if new_repo || written > 0 {
                self.repo.save(&root).map_err(|e| e.to_string())?;
            }
        } else {
            // Only what the editor changed, on top of the folder as it is now.
            let paths: BTreeSet<String> = self
                .repo
                .files
                .keys()
                .chain(self.base.files.keys())
                .filter(|p| self.repo.get(p) != self.base.get(p))
                .cloned()
                .collect();
            written = paths.len();
            if written > 0 {
                let mut disk = RepoFiles::load(&root).map_err(|e| e.to_string())?;
                for p in &paths {
                    match self.repo.get(p) {
                        Some(d) => disk.insert(p.clone(), d.to_vec()),
                        None => {
                            disk.remove(p);
                        }
                    }
                }
                disk.save(&root).map_err(|e| e.to_string())?;
                self.repo = disk;
            }
        }
        self.base = self.repo.clone();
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

/// Takes the values for which `f` holds out of the list of each side, at
/// `top`, side, `below` in the mission; returns them with their side.
fn take_from_lists(
    mission: &mut Table,
    top: &[&str],
    below: &[&str],
    f: impl Fn(&Value) -> bool,
) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    for side in ["blue", "red", "neutrals"] {
        let mut t = Some(&mut *mission);
        for k in top.iter().chain(&[side]).chain(below) {
            t = t.and_then(|t| t.get_mut(*k)?.as_table_mut());
        }
        let Some(list) = t.filter(|t| t.sequence().any(&f)) else {
            continue;
        };
        let (taken, kept): (Vec<Value>, Vec<Value>) = list.sequence().cloned().partition(&f);
        *list = Table::from_sequence(kept);
        out.extend(taken.into_iter().map(|v| (side, v)));
    }
    out
}

/// Adds a value to the list at a path in the mission, made if missing.
fn add_to_list(mission: &mut Table, path: &[&str], value: Value) -> Result<(), String> {
    let mut t = mission;
    for k in path {
        if t.get(*k).is_none() {
            t.insert(*k, Value::Table(Table::new()));
        }
        t = t
            .get_mut(*k)
            .and_then(Value::as_table_mut)
            .ok_or_else(|| format!("{k} in data/mission.lua is not a table"))?;
    }
    let next = t.sequence().count() as i64 + 1;
    t.insert(next, value);
    Ok(())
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
        assert_eq!(p[1].alt, Some(2030.0));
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
    fn waypoint_options_undo_exactly() {
        let dir = repo_dir("options");
        let original = std::fs::read(dir.join(AIR)).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        let hold = OptionValue::Number(4.0);
        doc.set_waypoint_option(AIR, 1, "ROE", Some(&hold), None)
            .unwrap();
        assert!(doc.dirty());
        let label = doc.undo_label().map(str::to_owned);
        // The same value again is no edit; a missing waypoint an error.
        doc.set_waypoint_option(AIR, 1, "ROE", Some(&hold), None)
            .unwrap();
        doc.undo();
        assert_eq!(
            label.as_deref(),
            Some("Change options at waypoint 1 of Air")
        );
        assert!(!doc.dirty());
        assert!(
            doc.set_waypoint_option(AIR, 9, "ROE", Some(&hold), None)
                .is_err()
        );
        // Saved and read again, it is still there.
        doc.redo();
        doc.save(None).unwrap();
        assert_ne!(std::fs::read(dir.join(AIR)).unwrap(), original);
        let doc = Document::open(&dir).unwrap();
        let g = doc.group(AIR).unwrap();
        let p = &g.group.route.as_ref().unwrap().points[1];
        assert_eq!(options::at_waypoint(g.category, p).0[0].text, "Weapon hold");
        let _ = std::fs::remove_dir_all(&dir);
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
            action: None,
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
    fn runways_and_landings() {
        let dir = repo_dir("runway");
        let mut doc = Document::open(&dir).unwrap();
        let field = Airfield {
            id: 22,
            east: 617_386.0,
            north: -355_810.0,
            height: 10.4,
        };
        let get = |doc: &Document, f: &str| doc.group(f).unwrap().group.clone();
        let point =
            |doc: &Document, f: &str, i: usize| get(doc, f).route.unwrap().points[i].clone();

        // As DCS writes it: everything on the airfield's reference point.
        assert!(doc.set_start(AIR, Start::Runway, None, None).is_err());
        doc.set_start(AIR, Start::Runway, None, Some(&field))
            .unwrap();
        let g = get(&doc, AIR);
        let p = &g.route.as_ref().unwrap().points[0];
        let kind = (p.kind.as_deref(), p.action.as_deref());
        assert_eq!(kind, (Some("TakeOff"), Some("From Runway")));
        assert_eq!((p.x, p.y, p.alt), (-355_810.0, 617_386.0, Some(10.0)));
        assert_eq!(airfield_of(&g), Some(22));
        assert!(
            g.units
                .iter()
                .all(|u| (u.x, u.y, u.alt) == (p.x, p.y, Some(10.0)))
        );
        // More aircraft and copies stay on the runway.
        if g.units.len() < 4 {
            doc.add_unit(AIR, None, None).unwrap();
            let u = get(&doc, AIR).units.pop().unwrap();
            assert_eq!((u.x, u.y), (field.north, field.east));
        }
        let copy = doc
            .duplicate_group(AIR, 500.0, 500.0, None)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(get(&doc, &copy).units[0].x, field.north);
        // Parked before: no spot any more.
        doc.set_start(PARKED, Start::Runway, None, Some(&field))
            .unwrap();
        assert!(parking_of(&get(&doc, PARKED).units[0]).is_none());
        // In the air again they are apart.
        doc.set_start(AIR, Start::Air, None, None).unwrap();
        let g = get(&doc, AIR);
        assert!(airfield_of(&g).is_none());
        assert_eq!(g.units[1].x, g.units[0].x - 40.0);

        let last = g.route.unwrap().points.len() - 1;
        assert!(last > 0);
        let set = |doc: &mut Document, i, k| doc.set_waypoint_type(AIR, i, k, Some(&field));
        use WaypointKind::*;
        assert!(set(&mut doc, 0, Landing).is_err());
        set(&mut doc, 0, FlyOver).unwrap();
        assert_eq!(
            point(&doc, AIR, 0).action.as_deref(),
            Some("Fly Over Point")
        );
        set(&mut doc, last, Landing).unwrap();
        let p = point(&doc, AIR, last);
        assert_eq!(
            (p.kind.as_deref(), p.action.as_deref(), p.x, p.alt),
            (Some("Land"), Some("Landing"), field.north, Some(10.0))
        );
        assert!((p.speed.unwrap() - 138.888_888).abs() < 1e-3);
        assert_eq!(p.extra.get("airdromeId").and_then(Value::as_i64), Some(22));
        assert!(doc.insert_waypoint(AIR, last + 1, 0.0, 0.0).is_err());
        set(&mut doc, last, TurningPoint).unwrap();
        let p = point(&doc, AIR, last);
        assert!(!waypoint_linked(&p));
        assert!(p.alt.unwrap() > 400.0);
        // A take-off is not changed this way.
        assert!(doc.set_waypoint_type(PARKED, 0, FlyOver, None).is_err());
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
        doc.set_start(PARKED, Start::ParkingHot, None, None)
            .unwrap();
        let p = first(&doc);
        assert_eq!(p.kind.as_deref(), Some("TakeOffParkingHot"));
        assert_eq!(p.action.as_deref(), Some("From Parking Area Hot"));
        assert!(p.extra.get("airdromeId").is_some());
        let unit = |doc: &Document| doc.group(PARKED).unwrap().group.units[0].clone();
        assert!(unit(&doc).extra.get("parking").is_some());
        assert!(unit(&doc).extra.get("parking_id").is_some());

        // Planes have no ground start.
        assert!(
            doc.set_start(PARKED, Start::Ground, None, None)
                .unwrap_err()
                .contains("helicopters")
        );

        // To the air: detached, at least 300 m above the ground, movable.
        doc.set_start(PARKED, Start::Air, Some(1900.0), None)
            .unwrap();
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
            doc.set_start(PARKED, Start::Parking, None, None)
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
        doc.set_start(PARKED, Start::ParkingHot, None, None)
            .unwrap();
        doc.set_start(PARKED, Start::Air, None, None).unwrap();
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

        doc.add_unit(AIR, None, None).unwrap();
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
            doc.add_unit(AIR, None, None).unwrap();
        }
        assert!(
            doc.add_unit(AIR, None, None)
                .unwrap_err()
                .contains("at most 4")
        );

        // A parked group's new unit needs a stand.
        assert!(
            doc.add_unit(PARKED, None, None)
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
        doc.add_unit(PARKED, Some((25, stands)), None).unwrap();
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

    fn type_info(type_name: &str, category: &str) -> crate::catalog::TypeInfo {
        crate::catalog::TypeInfo {
            type_name: type_name.to_owned(),
            category: category.to_owned(),
            name: type_name.to_owned(),
            group: None,
            fuel: Some(6103.0),
            chaff: Some(120),
            flare: Some(60),
            tasks: vec!["CAP".to_owned(), "Escort".to_owned()],
            default_task: Some("CAP".to_owned()),
            speed: Some(220.0),
            player: false,
            required: None,
        }
    }

    #[test]
    fn unit_types() {
        let dir = repo_dir("types");
        let mut doc = Document::open(&dir).unwrap();
        with_callsign(&mut doc);
        doc.add_unit(AIR, None, None).unwrap();
        // A task DCS added for the old type, and one of the mission maker.
        let p = &mut doc
            .groups
            .get_mut(AIR)
            .unwrap()
            .group
            .route
            .as_mut()
            .unwrap()
            .points[0];
        p.extra.insert(
            "task",
            dcs_lua::parse_value(
                r#"{ id = "ComboTask", params = { tasks = {
                     { auto = true, enabled = true, id = "EngageTargets", number = 1 },
                     { auto = false, enabled = true, id = "Orbit", number = 2 } } } }"#,
            )
            .unwrap(),
        );

        let f15 = type_info("F-15C", "plane");
        assert!(
            doc.set_unit_type(AIR, 0, &type_info("M-1", "vehicle"), None)
                .is_err()
        );
        assert!(
            doc.set_unit_type(AIR, 0, &f15, Some(false))
                .unwrap_err()
                .contains("does not have")
        );
        doc.set_unit_type(AIR, 0, &f15, Some(true)).unwrap();
        let g = doc.group(AIR).unwrap().group.clone();
        // The whole flight, with the default payload; no player on an AI type.
        for u in &g.units {
            assert_eq!(u.type_name, "F-15C");
            let payload = u.extra.get("payload").unwrap().as_table().unwrap();
            assert_eq!(payload.get("fuel").and_then(Value::as_f64), Some(6103.0));
            assert_eq!(payload.get("chaff").and_then(Value::as_i64), Some(120));
        }
        assert_eq!(g.units[0].skill.as_deref(), Some("High"));
        // No task before: the default task, without the old automatic tasks.
        assert_eq!(g.extra.get("task").and_then(Value::as_str), Some("CAP"));
        let tasks = g.route.as_ref().unwrap().points[0]
            .extra
            .get("task")
            .unwrap()
            .as_table()
            .unwrap()
            .get("params")
            .unwrap()
            .as_table()
            .unwrap()
            .get("tasks")
            .unwrap()
            .as_table()
            .unwrap()
            .clone();
        let left: Vec<_> = tasks
            .sequence()
            .map(|t| {
                t.as_table()
                    .unwrap()
                    .get("id")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(left, ["EngageTargets", "Orbit"]);
        assert_eq!(
            tasks
                .sequence()
                .next()
                .unwrap()
                .as_table()
                .unwrap()
                .get("number")
                .and_then(Value::as_i64),
            Some(1)
        );
        assert_eq!(doc.undo_label(), Some("Change Air to F-15C"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_groups() {
        let dir = repo_dir("new");
        let mut doc = Document::open(&dir).unwrap();
        doc.repo.insert(
            "data/mission.lua",
            r#"mission = { coalition = { blue = { country = { { id = 2, name = "USA" }, { id = 16, name = "Georgia" } } } } }"#,
        );
        assert_eq!(doc.countries().len(), 2);
        let f15 = type_info("F-15C", "plane");
        assert!(
            doc.new_group("red", "USA", &f15, 0.0, 0.0, None, None, None)
                .unwrap_err()
                .contains("not a country")
        );

        // In the air, 300 m above high ground; in the country's existing folder.
        let files = doc
            .new_group(
                "blue",
                "USA",
                &f15,
                1000.0,
                2000.0,
                Some(1900.0),
                None,
                None,
            )
            .unwrap();
        let path = files.last().unwrap().clone();
        assert_eq!(path, "groups/blue/usa/plane/Aerial-1.lua");
        let g = doc.group(&path).unwrap().group.clone();
        assert_eq!((g.name.as_str(), g.group_id), ("Aerial-1", 3));
        let u = &g.units[0];
        assert_eq!(
            (u.name.as_str(), u.unit_id, u.type_name.as_str()),
            ("Aerial-1-1", 3, "F-15C")
        );
        assert_eq!(u.alt, Some(2200.0));
        assert_eq!(callsign_name(u), "Enfield11");
        assert_eq!(g.extra.get("task").and_then(Value::as_str), Some("CAP"));

        // Parked on a stand; a ground unit in a country without groups yet.
        let stand = Stand {
            index: 9,
            name: "20".into(),
            x: 50.0,
            y: 60.0,
            alt: 44.6,
        };
        let files = doc
            .new_group("blue", "USA", &f15, 0.0, 0.0, None, Some((25, stand)), None)
            .unwrap();
        let g = doc.group(files.last().unwrap()).unwrap().group.clone();
        assert_eq!(g.name, "Aerial-2");
        assert_eq!(airfield_of(&g), Some(25));
        assert_eq!(parking_of(&g.units[0]), Some(9));
        assert_eq!(callsign_name(&g.units[0]), "Enfield21");
        let files = doc
            .new_group(
                "blue",
                "Georgia",
                &type_info("T-72B", "vehicle"),
                5.0,
                6.0,
                Some(120.4),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            files.last().unwrap(),
            "groups/blue/Georgia/vehicle/Ground-1.lua"
        );
        let g = doc.group(files.last().unwrap()).unwrap().group.clone();
        assert_eq!(g.route.as_ref().unwrap().points[0].alt, Some(120.0));

        // They save as files and build into the mission like any other.
        doc.save(None).unwrap();
        let reopened = Document::open(&dir).unwrap();
        assert_eq!(reopened.groups().count(), 5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mixed_ground_groups() {
        let dir = repo_dir("mixed");
        let mut doc = Document::open(&dir).unwrap();
        doc.repo.insert(
            MISSION,
            r#"mission = { coalition = { blue = { country = { { id = 2, name = "USA" } } } } }"#,
        );
        let launcher = type_info("Hawk ln", "vehicle");
        let files = doc
            .new_group(
                "blue",
                "USA",
                &launcher,
                1000.0,
                2000.0,
                Some(100.0),
                None,
                None,
            )
            .unwrap();
        let site = files.last().unwrap().clone();
        // A radar in the same group.
        let radar = type_info("Hawk sr", "vehicle");
        doc.add_unit(&site, None, Some((&radar, Some(true))))
            .unwrap();
        let g = doc.group(&site).unwrap();
        let types: Vec<&str> = g.group.units.iter().map(|u| u.type_name.as_str()).collect();
        assert_eq!(types, ["Hawk ln", "Hawk sr"]);
        // Not a type of the country, or of another category: refused.
        assert!(
            doc.add_unit(&site, None, Some((&radar, Some(false))))
                .is_err()
        );
        assert!(
            doc.add_unit(&site, None, Some((&type_info("F-15C", "plane"), None)))
                .is_err()
        );
        // Aircraft keep one type per flight.
        assert!(
            doc.add_unit(AIR, None, Some((&type_info("F-15C", "plane"), None)))
                .is_err()
        );

        // Moving the radar alone leaves the group where it is.
        doc.move_unit(&site, 1, 2100.0, 1100.0).unwrap();
        let g = doc.group(&site).unwrap();
        assert_eq!((g.group.units[1].y, g.group.units[1].x), (2100.0, 1100.0));
        assert_eq!((g.group.y, g.group.x), (Some(2000.0), Some(1000.0)));
        // The first unit alone (Ctrl in the DCS editor): the route stays.
        doc.move_unit(&site, 0, 2050.0, 950.0).unwrap();
        let g = doc.group(&site).unwrap();
        assert_eq!((g.group.units[0].y, g.group.units[0].x), (2050.0, 950.0));
        assert_eq!((g.group.y, g.group.x), (Some(2000.0), Some(1000.0)));
        let p = &g.group.route.as_ref().unwrap().points[0];
        assert_eq!((p.y, p.x), (2000.0, 1000.0));
        // A parked unit is moved by its parking spot, not freely.
        assert!(doc.move_unit(PARKED, 0, 0.0, 0.0).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn data_derived_from_groups() {
        let dir = repo_dir("derived");
        let mut doc = Document::open(&dir).unwrap();
        let mission = "mission = {\n    coalition = {\n        blue = {\n            country = {\n                {\n                    id = 2,\n                    name = \"USA\",\n                },\n            },\n            name = \"blue\",\n        },\n    },\n    requiredModules = {},\n}\n";
        let warehouses = "warehouses = {\n    airports = {},\n    warehouses = {},\n}\n";
        doc.repo.insert(MISSION, mission);
        doc.repo.insert(WAREHOUSES, warehouses);
        let mut types = BTreeMap::new();
        let mut modded = type_info("CH_Mod", "vehicle");
        modded.required = Some("Some Mod".to_owned());
        types.insert("CH_Mod".to_owned(), modded.clone());
        for (t, c) in [("T-72B", "vehicle"), ("Ship", "ship"), ("F-15C", "plane")] {
            types.insert(t.to_owned(), type_info(t, c));
        }
        // Types of the test repository's groups.
        for g in doc.groups.values() {
            for u in &g.group.units {
                types
                    .entry(u.type_name.clone())
                    .or_insert_with(|| type_info(&u.type_name, "plane"));
            }
        }
        doc.set_catalog(Arc::new(Catalog {
            types,
            countries: Vec::new(),
            origins: true,
        }));

        // A new ship gets a warehouse; positions get DCS's 14 digits.
        let ship = type_info("Ship", "ship");
        let files = doc
            .new_group(
                "blue",
                "USA",
                &ship,
                -318649.2388589552,
                636038.9507913466,
                None,
                None,
                None,
            )
            .unwrap();
        let g = doc.group(files.last().unwrap()).unwrap().clone();
        assert_eq!(g.group.units[0].x, -318649.23885896);
        assert_eq!(g.group.units[0].y, 636038.95079135);
        let id = g.group.units[0].unit_id;
        let w = doc.repo.text(WAREHOUSES).unwrap();
        assert!(
            w.contains(&format!("[{id}] = {{\n            coalition = \"blue\"")),
            "{w}"
        );
        // A trigger zone moves with it.
        doc.edit_files("Zone".to_owned(), |repo| {
            let zones =
                format!("z = {{ {{ zoneId = 1, type = 0, linkUnit = {id}, x = 10, y = 20 }} }}");
            let zones = dcs_lua::parse_chunk(&zones).unwrap().remove(0).1;
            dcs_repo::settings::set(repo, &["triggers", "zones"], Some(zones)).unwrap();
            Ok(())
        })
        .unwrap();
        let linked = doc.repo.text(MISSION).unwrap().to_owned();
        // Deleting it removes the warehouse again; the zone stays there.
        doc.delete_group(&g.path).unwrap();
        assert_eq!(doc.repo.text(WAREHOUSES).unwrap(), warehouses);
        let m = doc.repo.text(MISSION).unwrap();
        assert!(
            !m.contains("linkUnit") && m.contains("x = -318639.24"),
            "{m}"
        );
        doc.undo();
        assert_eq!(doc.repo.text(MISSION).unwrap(), linked);
        assert!(
            doc.repo
                .text(WAREHOUSES)
                .unwrap()
                .contains(&format!("[{id}]"))
        );

        // A mod's unit requires its module; changing the type away drops it.
        let files = doc
            .new_group("blue", "USA", &modded, 0.0, 0.0, None, None, None)
            .unwrap();
        let m = doc.repo.text(MISSION).unwrap();
        assert!(m.contains("[\"Some Mod\"] = \"Some Mod\""), "{m}");
        let path = files.last().unwrap().clone();
        doc.set_unit_type(&path, 0, &type_info("T-72B", "vehicle"), None)
            .unwrap();
        assert!(
            doc.repo
                .text(MISSION)
                .unwrap()
                .contains("requiredModules = {},")
        );
        doc.undo();
        assert!(doc.repo.text(MISSION).unwrap().contains("Some Mod"));
        // A move changes no types: mission.lua stays as it is.
        let before = doc.repo.text(MISSION).unwrap().to_owned();
        doc.move_group(&path, 10.0, 10.0, true).unwrap();
        assert_eq!(doc.repo.text(MISSION).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn templates_save_and_place() {
        let dir = repo_dir("templates");
        let mut doc = Document::open(&dir).unwrap();
        with_callsign(&mut doc);
        doc.repo.insert(
            "data/mission.lua",
            r#"mission = { coalition = { blue = { country = { { id = 2, name = "USA" } } } } }"#,
        );
        // The parked group escorts the air group: the reference follows.
        doc.change(PARKED, |_, g| {
            let mut after = g.clone();
            let p = &mut after.group.route.as_mut().unwrap().points[0];
            p.extra.insert(
                "task",
                dcs_lua::parse_value(r#"{ id = "ComboTask", params = { tasks = { { id = "Escort", params = { groupId = 1 } } } } }"#).unwrap(),
            );
            Ok(("escort".to_owned(), after))
        })
        .unwrap();
        // Within 1 km of Parked's first unit (0, 0): Air at (100, 200) too.
        let (side, country, origin, groups) = doc.template_groups(PARKED, 1000.0).unwrap();
        assert_eq!(
            (side.as_str(), country.as_str(), origin),
            ("blue", "usa", (0.0, 0.0))
        );
        assert_eq!(groups.len(), 2);
        let t = dcs_repo::templates::Template::new("Pair", "", "blue", "USA", &groups, origin);

        let files = doc
            .place_template(&t, "blue", "USA", None, 10000.0, 20000.0, 0.0, Some(100.0))
            .unwrap();
        let new: Vec<&RepoGroup> = files[files.len() - 2..]
            .iter()
            .map(|f| doc.group(f).unwrap())
            .collect();
        let parked = new
            .iter()
            .find(|g| g.group.name.starts_with("Parked"))
            .unwrap();
        let air = new
            .iter()
            .find(|g| g.group.name.starts_with("Air"))
            .unwrap();
        assert_eq!(parked.group.name, "Parked-2");
        assert_eq!(air.group.name, "Air-2");
        assert_eq!(
            (air.group.units[0].x, air.group.units[0].y),
            (10100.0, 20200.0)
        );
        // New ids; the escort now refers to the new air group.
        assert_eq!((parked.group.group_id, air.group.group_id), (3, 4));
        let p = &parked.group.route.as_ref().unwrap().points[0];
        let escort = p.extra.get("task").and_then(Value::as_table).and_then(|t| {
            t.get("params")?
                .as_table()?
                .get("tasks")?
                .as_table()?
                .get(1)?
                .as_table()?
                .get("params")?
                .as_table()?
                .get("groupId")
                .cloned()
        });
        assert_eq!(escort, Some(Value::Int(4)));
        // Not at an airfield any more: in the air.
        assert_eq!(p.kind.as_deref(), Some("Turning Point"));
        assert!(p.extra.get("airdromeId").is_none());
        assert_eq!(p.alt, Some(2000.0));
        assert!(parked.group.units[0].extra.get("parking").is_none());
        assert_eq!(doc.undo_label(), Some("Place template Pair"));
        doc.undo();
        assert_eq!(doc.groups().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn first_group_of_a_country_adds_it() {
        let dir = repo_dir("country");
        let mut doc = Document::open(&dir).unwrap();
        let mission = "mission = {\n    coalition = {\n        blue = {\n            country = {},\n            name = \"blue\",\n        },\n    },\n    coalitions = {\n        blue = {\n            2,\n            16,\n        },\n    },\n}\n";
        doc.repo.insert(MISSION, mission);
        assert_eq!(
            doc.coalition_ids(),
            [("blue".to_owned(), 2), ("blue".to_owned(), 16)]
        );
        let tank = type_info("T-72B", "vehicle");
        // Not a country of the side: refused.
        assert!(
            doc.new_group("blue", "Russia", &tank, 0.0, 0.0, None, None, Some(0))
                .is_err()
        );
        doc.new_group("blue", "Georgia", &tank, 0.0, 0.0, None, None, Some(16))
            .unwrap();
        assert_eq!(doc.countries(), [("blue".to_owned(), "Georgia".to_owned())]);
        // The second group of the country does not add it again.
        doc.new_group("blue", "Georgia", &tank, 10.0, 0.0, None, None, Some(16))
            .unwrap();
        assert_eq!(doc.countries().len(), 1);
        // Undo takes the country out again, byte for byte.
        doc.undo();
        doc.undo();
        assert_eq!(doc.repo.text(MISSION).unwrap(), mission);
        doc.redo();
        doc.save(None).unwrap();
        let saved = std::fs::read_to_string(dir.join(MISSION)).unwrap();
        assert!(saved.contains("name = \"Georgia\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn countries_change_sides_with_their_groups() {
        let dir = repo_dir("sides");
        let mission = "mission = {\n    coalition = {\n        blue = {\n            country = {\n                {\n                    id = 2,\n                    name = \"USA\",\n                    plane = {},\n                },\n            },\n        },\n        neutrals = {\n            country = {},\n        },\n        red = {\n            country = {},\n        },\n    },\n    coalitions = {\n        blue = {\n            2,\n            16,\n        },\n        neutrals = {},\n        red = {},\n    },\n}\n";
        let stores = "warehouses = {\n    airports = {},\n    warehouses = {\n        [2] = {\n            coalition = \"blue\",\n        },\n        [7] = {\n            coalition = \"blue\",\n        },\n    },\n}\n";
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join(MISSION), mission).unwrap();
        std::fs::write(dir.join(WAREHOUSES), stores).unwrap();
        // The folder of the country, as import names it.
        std::fs::rename(dir.join("groups/blue/usa"), dir.join("groups/blue/USA")).unwrap();
        let mut doc = Document::open(&dir).unwrap();
        let name = |id: i64| format!("C{id}");
        let to = |id: i64, side: &str| vec![(id, side.to_owned())];
        assert!(doc.move_countries(&to(99, "red"), name).is_err());
        assert!(doc.move_countries(&to(2, "green"), name).is_err());
        // Nothing to do is no edit.
        assert!(doc.move_countries(&to(2, "blue"), name).unwrap().is_empty());
        assert!(doc.undo().is_empty());
        // Blue and red both empty: DCS cannot use that.
        let all = [to(2, "neutrals"), to(16, "neutrals")].concat();
        assert!(doc.move_countries(&all, name).is_err());

        let files = doc.move_countries(&to(2, "red"), name).unwrap();
        assert_eq!(files.len(), 4, "{files:?}");
        assert!(doc.groups().all(|g| g.side == "red"));
        assert!(doc.group("groups/red/USA/plane/Air.lua").is_some());
        let ids = [("blue".to_owned(), 16), ("red".to_owned(), 2)];
        assert_eq!(doc.coalition_ids(), ids);
        assert_eq!(doc.countries(), [("red".to_owned(), "USA".to_owned())]);
        let w = doc.repo.text(WAREHOUSES).unwrap();
        assert!(w.contains("coalition = \"red\"") && w.contains("coalition = \"blue\""));
        doc.save(None).unwrap();
        assert!(dir.join("groups/red/USA/plane/Air.lua").is_file());
        assert!(!dir.join("groups/blue/USA/plane/Air.lua").exists());
        // Undo puts everything back, byte for byte.
        doc.undo();
        assert_eq!(doc.repo.text(MISSION).unwrap(), mission);
        assert_eq!(doc.repo.text(WAREHOUSES).unwrap(), stores);
        assert!(doc.groups().all(|g| g.side == "blue"));
        doc.save(None).unwrap();
        assert!(dir.join("groups/blue/USA/plane/Air.lua").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scripts_edited_outside_survive_saving() {
        let dir = repo_dir("scripts");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(
            dir.join("data/mission.lua"),
            "mission = {\n    maxDictId = 0,\n}\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts/a.lua"), "-- a").unwrap();
        let mut doc = Document::open(&dir).unwrap();
        // Edited and added in VS Code after opening.
        std::fs::write(dir.join("scripts/a.lua"), "-- a, edited").unwrap();
        std::fs::write(dir.join("scripts/b.lua"), "-- b").unwrap();
        doc.edit_files("New script".into(), |repo| {
            dcs_repo::scripts::new_script(repo, "c.lua", "-- c").map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(doc.dirty());
        doc.save(None).unwrap();
        let read = |f: &str| std::fs::read_to_string(dir.join("scripts").join(f)).unwrap();
        assert_eq!(read("a.lua"), "-- a, edited");
        assert_eq!(read("b.lua"), "-- b");
        assert_eq!(read("c.lua"), "-- c");
        let mission = std::fs::read_to_string(dir.join("data/mission.lua")).unwrap();
        assert!(mission.contains("ResKey_Action_1"), "{mission}");
        // Undo removes the new script again.
        doc.undo();
        doc.save(None).unwrap();
        assert!(!dir.join("scripts/c.lua").exists());
        assert_eq!(read("a.lua"), "-- a, edited");
        let _ = std::fs::remove_dir_all(&dir);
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

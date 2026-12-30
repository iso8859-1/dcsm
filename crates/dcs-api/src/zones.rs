//! The mission's trigger zones (`mission.triggers.zones`): circles and
//! four-cornered areas, as the DCS editor's trigger zone panel makes them.
//!
//! A zone linked to a unit moves along with it in the mission; DCS stores
//! its position and corners relative to the unit. Here they are always map
//! positions.

use std::collections::HashMap;

use dcs_lua::{Table, Value};
use dcs_repo::RepoFiles;
use serde::{Deserialize, Serialize};

use crate::doc::Document;
use crate::{AppState, DocState, doc_state, with_doc};

const PATH: [&str; 2] = ["triggers", "zones"];
/// DCS's zone types.
const CIRCLE: i64 = 0;
const QUAD: i64 = 2;
/// The radius the DCS editor starts with, and the least it takes.
const RADIUS: f64 = 3000.0;
const MIN_RADIUS: f64 = 5.0;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Circle,
    Quad,
}

/// What scripts can read of a zone: names and values.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Property {
    pub key: String,
    pub value: String,
}

#[derive(Serialize, Debug)]
pub struct ZoneView {
    pub id: i64,
    pub name: String,
    pub shape: Shape,
    /// The centre.
    pub east: f64,
    pub north: f64,
    /// Of a circle.
    pub radius: f64,
    /// Corners of a quad, `[east, north]`.
    pub points: Vec<[f64; 2]>,
    /// Red, green, blue, opacity: 0 to 1.
    pub color: [f64; 4],
    /// Not shown on the mission editor's map.
    pub hidden: bool,
    pub properties: Vec<Property>,
    /// The unit it moves with.
    pub link: Option<i64>,
    pub link_name: Option<String>,
    /// The trigger rules that use it (their names).
    pub triggers: Vec<String>,
    /// Script files that name it.
    pub scripts: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct ZonesView {
    pub zones: Vec<ZoneView>,
    /// The zones an edit changed or made.
    pub touched: Vec<i64>,
    pub state: DocState,
}

/// Fields of a zone to set; the others stay, or get DCS's defaults.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ZoneValues {
    pub name: Option<String>,
    pub shape: Option<Shape>,
    /// The centre; a quad's corners move along.
    pub east: Option<f64>,
    pub north: Option<f64>,
    pub radius: Option<f64>,
    /// The four corners, `[east, north]`: the centre is in their middle.
    pub points: Option<Vec<[f64; 2]>>,
    pub color: Option<[f64; 4]>,
    pub hidden: Option<bool>,
    pub properties: Option<Vec<Property>>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ZoneOp {
    Add {
        values: ZoneValues,
    },
    Set {
        id: i64,
        values: ZoneValues,
    },
    /// Makes a zone move with a unit, or (none) stay where it is.
    Link {
        id: i64,
        unit: Option<i64>,
    },
    /// Only a zone no trigger uses.
    Delete {
        id: i64,
    },
}

/// A unit zones can be linked to.
struct Anchor {
    name: String,
    x: f64,
    y: f64,
    heading: f64,
}
type Anchors = HashMap<i64, Anchor>;

fn anchors(doc: &Document) -> Anchors {
    let units = doc.groups().flat_map(|g| &g.group.units);
    units
        .map(|u| {
            let heading = u.heading.unwrap_or(0.0);
            let (name, x, y) = (u.name.clone(), u.x, u.y);
            (
                u.unit_id,
                Anchor {
                    name,
                    x,
                    y,
                    heading,
                },
            )
        })
        .collect()
}

/// Where a zone is, x north and y east.
#[derive(Clone)]
struct Place {
    x: f64,
    y: f64,
    corners: Vec<(f64, f64)>,
}

impl Place {
    fn shift(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        for c in &mut self.corners {
            *c = (c.0 + dx, c.1 + dy);
        }
    }

    fn turn(&mut self, by: f64) {
        let (s, c) = by.sin_cos();
        let turned = |x: f64, y: f64| (x * c - y * s, x * s + y * c);
        (self.x, self.y) = turned(self.x, self.y);
        for p in &mut self.corners {
            *p = turned(p.0, p.1);
        }
    }

    fn centre(&mut self) {
        let n = self.corners.len() as f64;
        self.x = self.corners.iter().map(|c| c.0).sum::<f64>() / n;
        self.y = self.corners.iter().map(|c| c.1).sum::<f64>() / n;
    }
}

fn number(t: &Table, k: &str) -> Option<f64> {
    t.get(k).and_then(Value::as_f64).filter(|f| f.is_finite())
}

fn name_of(t: &Table) -> &str {
    t.get("name").and_then(Value::as_str).unwrap_or_default()
}

fn id_of(t: &Table) -> i64 {
    t.get("zoneId").and_then(Value::as_i64).unwrap_or(-1)
}

fn link_of(t: &Table) -> Option<i64> {
    t.get("linkUnit").and_then(Value::as_i64)
}

fn is_quad(t: &Table) -> bool {
    t.get("type").and_then(Value::as_i64) == Some(QUAD)
}

/// As stored: relative to the unit if linked.
fn stored_place(t: &Table) -> Place {
    // DCS's spelling.
    let corners = t.get("verticies").and_then(Value::as_table);
    Place {
        x: number(t, "x").unwrap_or(0.0),
        y: number(t, "y").unwrap_or(0.0),
        corners: corners
            .iter()
            .flat_map(|c| c.sequence())
            .filter_map(Value::as_table)
            .filter_map(|p| Some((number(p, "x")?, number(p, "y")?)))
            .collect(),
    }
}

fn store_place(t: &mut Table, p: &Place) {
    // Centimetres.
    let round = |v: f64| Value::number((v * 100.0).round() / 100.0);
    t.insert("x", round(p.x));
    t.insert("y", round(p.y));
    if !is_quad(t) {
        t.remove("verticies");
        return;
    }
    let corners = p.corners.iter().map(|c| {
        let mut p = Table::new();
        p.insert("x", round(c.0));
        p.insert("y", round(c.1));
        Value::Table(p)
    });
    t.insert("verticies", Value::Table(Table::from_sequence(corners)));
}

/// On the map. Like DCS, a zone whose unit is missing counts as not linked.
fn place(t: &Table, units: &Anchors) -> Place {
    let mut p = stored_place(t);
    if let Some(u) = link_of(t).and_then(|id| units.get(&id)) {
        p.shift(u.x, u.y);
    }
    p
}

fn set_place(t: &mut Table, mut p: Place, units: &Anchors) {
    match link_of(t).and_then(|id| units.get(&id)) {
        Some(u) => p.shift(-u.x, -u.y),
        None => {
            t.remove("linkUnit");
        }
    }
    store_place(t, &p);
}

/// Whether the outline crosses itself: the DCS editor allows no such zone.
fn crossed(c: &[(f64, f64)]) -> bool {
    let side = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| {
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    let n = c.len();
    let edge = |i: usize| (c[i], c[(i + 1) % n]);
    (0..n).any(|i| {
        (i + 2..n).filter(|j| (j + 1) % n != i).any(|j| {
            let ((a, b), (p, q)) = (edge(i), edge(j));
            side(a, b, p) * side(a, b, q) < 0.0 && side(p, q, a) * side(p, q, b) < 0.0
        })
    })
}

fn read(repo: &RepoFiles) -> Result<Vec<Table>, String> {
    let stored = dcs_repo::settings::get(repo, &PATH).map_err(|e| e.to_string())?;
    let list = stored.as_ref().and_then(Value::as_table);
    Ok(list
        .iter()
        .flat_map(|t| t.iter())
        .filter_map(|(_, z)| z.as_table().cloned())
        .collect())
}

fn store(repo: &mut RepoFiles, zones: Vec<Table>) -> Result<(), String> {
    let list = Table::from_sequence(zones.into_iter().map(Value::Table));
    dcs_repo::settings::set(repo, &PATH, Some(Value::Table(list))).map_err(|e| e.to_string())
}

/// The names of the trigger rules that use each zone.
fn used(repo: &RepoFiles) -> Result<HashMap<i64, Vec<String>>, String> {
    let catalog = dcs_repo::triggers::catalog();
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    let rules = dcs_repo::triggers::list(repo).map_err(|e| e.to_string())?;
    for (i, rule) in rules.iter().enumerate() {
        let name = match rule.get("comment").and_then(Value::as_str) {
            Some(c) if !c.trim().is_empty() => c.trim().to_owned(),
            _ => format!("Rule {}", i + 1),
        };
        for part in ["rules", "actions"] {
            let items = rule.get(part).and_then(Value::as_table);
            for item in items.iter().flat_map(|t| t.sequence()) {
                let Some(item) = item.as_table() else {
                    continue;
                };
                let predicate = item.get("predicate").and_then(Value::as_str);
                let known = predicate.and_then(|p| match part {
                    "rules" => catalog.condition(p),
                    _ => catalog.action(p),
                });
                let fields: Vec<&str> = match known {
                    Some(k) => {
                        let zones = k
                            .fields
                            .iter()
                            .filter(|f| f.list.as_deref() == Some("zones"));
                        zones.map(|f| f.id.as_str()).collect()
                    }
                    None => vec!["zone"],
                };
                for f in fields {
                    let id = item.get(f).and_then(|v| match v {
                        Value::Str(s) => s.parse().ok(),
                        v => v.as_i64(),
                    });
                    if let Some(id) = id {
                        let names = out.entry(id).or_default();
                        if !names.contains(&name) {
                            names.push(name.clone());
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// One more than any zone's id, and than those of navigation points, which
/// DCS counts together with them.
fn new_id(repo: &RepoFiles, zones: &[Table]) -> Result<i64, String> {
    let sides = dcs_repo::settings::get(repo, &["coalition"]).map_err(|e| e.to_string())?;
    let sides = sides.as_ref().and_then(Value::as_table);
    let points = sides
        .iter()
        .flat_map(|t| t.iter())
        .filter_map(|(_, s)| s.as_table()?.get("nav_points")?.as_table())
        .flat_map(|t| t.iter())
        .filter_map(|(_, p)| p.as_table()?.get("id")?.as_i64());
    Ok(zones
        .iter()
        .map(id_of)
        .chain(points)
        .max()
        .unwrap_or(0)
        .max(0)
        + 1)
}

/// `name`, or as DCS does if another zone has it, `name-1`, ...
fn free_name(zones: &[Table], name: &str) -> String {
    let taken = |n: &str| zones.iter().any(|z| name_of(z) == n);
    if !taken(name) {
        return name.to_owned();
    }
    let base = match name.rsplit_once('-') {
        Some((b, n)) if !b.is_empty() && n.parse::<u32>().is_ok() => b,
        _ => name,
    };
    let mut names = (1..).map(|i| format!("{base}-{i}"));
    names.find(|n| !taken(n)).unwrap()
}

fn find(zones: &[Table], id: i64) -> Result<usize, String> {
    let found = zones.iter().position(|z| id_of(z) == id);
    found.ok_or_else(|| "that zone is no longer there: the zones have changed".to_owned())
}

/// Sets `v` in the zone `t` (not in the list `others`).
fn set(t: &mut Table, v: &ZoneValues, others: &[Table], units: &Anchors) -> Result<(), String> {
    if let Some(name) = &v.name {
        let name = name.trim();
        if name.is_empty() {
            return Err("a zone needs a name".to_owned());
        }
        t.insert("name", Value::Str(free_name(others, name)));
    }
    let name = name_of(t).to_owned();
    let fail = |what: &str| Err(format!("zone {name}: {what}"));
    if let Some(r) = v.radius {
        if !r.is_finite() || r < MIN_RADIUS {
            return fail(&format!("the radius must be at least {MIN_RADIUS} m"));
        }
        t.insert("radius", Value::number(r));
    }
    if let Some(c) = v.color {
        if !c.iter().all(|x| (0.0..=1.0).contains(x)) {
            return fail("colours go from 0 to 1");
        }
        let c = c.map(Value::number);
        t.insert("color", Value::Table(Table::from_sequence(c)));
    }
    if let Some(h) = v.hidden {
        t.insert("hidden", Value::Bool(h));
    }
    if let Some(p) = &v.properties {
        let list = p.iter().map(|p| {
            let mut t = Table::new();
            t.insert("key", Value::Str(p.key.clone()));
            t.insert("value", Value::Str(p.value.clone()));
            Value::Table(t)
        });
        t.insert("properties", Value::Table(Table::from_sequence(list)));
    }

    let numbers = [v.east, v.north].into_iter().flatten();
    let corners = v.points.iter().flatten().flatten().copied();
    if !numbers.chain(corners).all(f64::is_finite) {
        return fail("a position is not a number");
    }
    let was_quad = is_quad(t);
    let quad = v.shape.map_or(was_quad, |s| s == Shape::Quad);
    if v.points.is_some() && !quad {
        return fail("a circle has no corners");
    }
    if quad == was_quad && v.points.is_none() && v.east.is_none() && v.north.is_none() {
        return Ok(());
    }
    let mut p = place(t, units);
    if quad != was_quad {
        t.insert("type", Value::Int(if quad { QUAD } else { CIRCLE }));
        if quad {
            // A square around the circle, as DCS makes it.
            let r = number(t, "radius").unwrap_or(RADIUS);
            let (x, y) = (p.x, p.y);
            p.corners = [(-r, -r), (-r, r), (r, r), (r, -r)]
                .map(|(a, b)| (x + a, y + b))
                .to_vec();
        } else if v.radius.is_none() && !p.corners.is_empty() {
            // About as large as it was.
            let far = |c: &(f64, f64)| (c.0 - p.x).hypot(c.1 - p.y);
            let r = p.corners.iter().map(far).sum::<f64>() / p.corners.len() as f64;
            t.insert("radius", Value::number(r.round().max(MIN_RADIUS)));
        }
    }
    if let Some(points) = &v.points {
        // DCS makes four; another program's zone keeps its number.
        if points.len() != 4 && (points.len() < 3 || points.len() != p.corners.len()) {
            return fail("needs four corners");
        }
        p.corners = points.iter().map(|c| (c[1], c[0])).collect();
        if crossed(&p.corners) {
            return fail("its sides would cross: DCS allows no such zone");
        }
        p.centre();
    }
    let (dx, dy) = (
        v.north.map_or(0.0, |x| x - p.x),
        v.east.map_or(0.0, |y| y - p.y),
    );
    p.shift(dx, dy);
    set_place(t, p, units);
    Ok(())
}

/// Does `op`; returns the zone changed or made.
fn apply(
    zones: &mut Vec<Table>,
    op: &ZoneOp,
    units: &Anchors,
    repo: &RepoFiles,
) -> Result<Option<i64>, String> {
    Ok(match op {
        ZoneOp::Add { values } => {
            if values.points.is_none() && (values.east.is_none() || values.north.is_none()) {
                return Err("a new zone needs a position".to_owned());
            }
            let id = new_id(repo, zones)?;
            let mut t = Table::new();
            t.insert("zoneId", Value::Int(id));
            t.insert("type", Value::Int(CIRCLE));
            t.insert("radius", Value::number(RADIUS));
            t.insert("heading", Value::Int(0));
            t.insert("hidden", Value::Bool(false));
            t.insert("properties", Value::Table(Table::new()));
            let mut values = values.clone();
            values.name.get_or_insert("New Trigger Zone".to_owned());
            values.color.get_or_insert([1.0, 1.0, 1.0, 0.15]);
            if values.points.is_some() {
                values.shape.get_or_insert(Shape::Quad);
            }
            // The square around a position is around that position.
            let at = Place {
                x: values.north.unwrap_or(0.0),
                y: values.east.unwrap_or(0.0),
                corners: Vec::new(),
            };
            store_place(&mut t, &at);
            set(&mut t, &values, zones, units)?;
            zones.push(t);
            Some(id)
        }
        ZoneOp::Set { id, values } => {
            let i = find(zones, *id)?;
            let old = zones.remove(i);
            let mut t = old.clone();
            let done = set(&mut t, values, zones, units);
            zones.insert(i, if done.is_ok() { t } else { old });
            done?;
            Some(*id)
        }
        ZoneOp::Link { id, unit } => {
            let i = find(zones, *id)?;
            let t = &mut zones[i];
            let p = place(t, units);
            let heading = match unit {
                Some(u) => {
                    let a = units.get(u).ok_or("that unit is no longer there")?;
                    t.insert("linkUnit", Value::Int(*u));
                    a.heading
                }
                None => {
                    t.remove("linkUnit");
                    0.0
                }
            };
            t.insert("heading", Value::number(heading));
            set_place(t, p, units);
            Some(*id)
        }
        ZoneOp::Delete { id } => {
            let i = find(zones, *id)?;
            if let Some(rules) = used(repo)?.get(id) {
                return Err(format!(
                    "zone {} is used by the triggers {}: change those first",
                    name_of(&zones[i]),
                    rules.join(", ")
                ));
            }
            zones.remove(i);
            None
        }
    })
}

/// What a change of groups does to units: `gone` ones (where they were) and
/// `turned` ones (their new heading).
#[derive(Default)]
pub(crate) struct UnitChanges {
    pub gone: HashMap<i64, (f64, f64)>,
    pub turned: HashMap<i64, f64>,
}

/// `data/mission.lua` after `changes`, as the DCS editor does it: zones
/// linked to a unit that is gone stay where they are, those of a turned unit
/// turn about it. None if nothing changes.
pub(crate) fn follow_units(
    repo: &RepoFiles,
    changes: &UnitChanges,
) -> Result<Option<String>, String> {
    const MISSION: &str = "data/mission.lua";
    let text = repo.text(MISSION).map_err(|e| e.to_string())?;
    if (changes.gone.is_empty() && changes.turned.is_empty()) || !text.contains("linkUnit") {
        return Ok(None);
    }
    let mut zones = read(repo)?;
    let mut changed = false;
    for t in &mut zones {
        let Some(unit) = link_of(t) else { continue };
        let mut p = stored_place(t);
        if let Some((x, y)) = changes.gone.get(&unit) {
            p.shift(*x, *y);
            t.remove("linkUnit");
            t.insert("heading", Value::Int(0));
        } else if let Some(h) = changes.turned.get(&unit) {
            p.turn(h - number(t, "heading").unwrap_or(0.0));
            t.insert("heading", Value::number(*h));
        } else {
            continue;
        }
        store_place(t, &p);
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    let mut after = RepoFiles::default();
    after.insert(MISSION, text.as_bytes().to_vec());
    store(&mut after, zones)?;
    Ok(Some(
        after.text(MISSION).map_err(|e| e.to_string())?.to_owned(),
    ))
}

fn view(doc: &Document, touched: Vec<i64>) -> Result<ZonesView, String> {
    let (repo, units) = (doc.repo(), anchors(doc));
    let mut used = used(repo)?;
    let scripts: Vec<(&str, &str)> = repo
        .under("scripts")
        .filter(|(p, _)| p.ends_with(".lua"))
        .filter_map(|(p, d)| Some((p, std::str::from_utf8(d).ok()?)))
        .collect();
    let zones = read(repo)?
        .iter()
        .map(|t| {
            let (id, name) = (id_of(t), name_of(t));
            let p = place(t, &units);
            let link = link_of(t).filter(|u| units.contains_key(u));
            let mut color = [1.0, 1.0, 1.0, 0.15];
            let stored = t.get("color").and_then(Value::as_table);
            for (c, v) in color
                .iter_mut()
                .zip(stored.iter().flat_map(|t| t.sequence()))
            {
                *c = v.as_f64().unwrap_or(*c);
            }
            let text = |p: &Table, k: &str| match p.get(k) {
                Some(Value::Str(s)) => s.clone(),
                Some(v) => v.as_f64().map(|f| f.to_string()).unwrap_or_default(),
                None => String::new(),
            };
            let properties = t.get("properties").and_then(Value::as_table);
            let quoted = [format!("\"{name}\""), format!("'{name}'")];
            ZoneView {
                id,
                name: name.to_owned(),
                shape: if is_quad(t) {
                    Shape::Quad
                } else {
                    Shape::Circle
                },
                east: p.y,
                north: p.x,
                radius: number(t, "radius").unwrap_or(RADIUS),
                points: if is_quad(t) {
                    p.corners.iter().map(|c| [c.1, c.0]).collect()
                } else {
                    Vec::new()
                },
                color,
                hidden: t.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                properties: properties
                    .iter()
                    .flat_map(|t| t.sequence())
                    .filter_map(Value::as_table)
                    .map(|p| Property {
                        key: text(p, "key"),
                        value: text(p, "value"),
                    })
                    .collect(),
                link,
                link_name: link.map(|u| units[&u].name.clone()),
                triggers: used.remove(&id).unwrap_or_default(),
                scripts: scripts
                    .iter()
                    .filter(|(_, s)| quoted.iter().any(|q| s.contains(q)))
                    .map(|(p, _)| (*p).to_owned())
                    .collect(),
            }
        })
        .collect();
    Ok(ZonesView {
        zones,
        touched,
        state: doc_state(doc),
    })
}

/// The mission's trigger zones.
pub fn mission_zones(state: &AppState) -> Result<ZonesView, String> {
    with_doc(state, |doc| view(doc, Vec::new()))
}

/// Changes trigger zones, as one undoable edit.
pub fn edit_zones(state: &AppState, label: String, ops: Vec<ZoneOp>) -> Result<ZonesView, String> {
    with_doc(state, |doc| {
        let units = anchors(doc);
        let touched = doc.edit_files(label, |repo| {
            let mut zones = read(repo)?;
            let mut touched = Vec::new();
            for op in &ops {
                touched.extend(apply(&mut zones, op, &units, repo)?);
            }
            store(repo, zones)?;
            Ok(touched)
        })?;
        view(doc, touched)
    })
}

/// Adds zones, each moving with the unit in `links` (none: with no unit), as
/// one undoable edit.
pub fn add_zones(
    state: &AppState,
    label: String,
    ops: Vec<ZoneOp>,
    links: Vec<Option<i64>>,
) -> Result<ZonesView, String> {
    with_doc(state, |doc| {
        let units = anchors(doc);
        let touched = doc.edit_files(label, |repo| {
            let mut zones = read(repo)?;
            let mut touched = Vec::new();
            for (op, unit) in ops.iter().zip(links) {
                let made = apply(&mut zones, op, &units, repo)?;
                if let (Some(id), Some(_)) = (made, unit) {
                    apply(&mut zones, &ZoneOp::Link { id, unit }, &units, repo)?;
                }
                touched.extend(made);
            }
            store(repo, zones)?;
            Ok(touched)
        })?;
        view(doc, touched)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn repo() -> RepoFiles {
        dcs_repo::new_mission(&dcs_repo::NewMission {
            name: "Test",
            theatre: "Caucasus",
            airfields: &[],
            countries: &[],
            bullseye: [[0.0; 2]; 2],
        })
        .unwrap()
    }

    fn unit(x: f64, y: f64, heading: f64) -> Anchors {
        let name = "Truck".to_owned();
        HashMap::from([(
            7,
            Anchor {
                name,
                x,
                y,
                heading,
            },
        )])
    }

    fn run(
        zones: &mut Vec<Table>,
        units: &Anchors,
        op: serde_json::Value,
    ) -> Result<Option<i64>, String> {
        apply(zones, &serde_json::from_value(op).unwrap(), units, &repo())
    }

    #[test]
    fn makes_what_dcs_loads() {
        let (mut z, u) = (Vec::new(), Anchors::new());
        let add = |z: &mut Vec<Table>, v| run(z, &u, json!({ "op": "add", "values": v }));
        assert_eq!(add(&mut z, json!({ "east": 20, "north": 10 })), Ok(Some(1)));
        let quad = json!({ "name": "Q", "points": [[0, 0], [100, 0], [100, 50], [0, 50]] });
        assert_eq!(add(&mut z, quad.clone()), Ok(Some(2)));
        assert_eq!(add(&mut z, quad), Ok(Some(3)));
        for k in [
            "x",
            "y",
            "radius",
            "type",
            "heading",
            "hidden",
            "color",
            "properties",
        ] {
            assert!(z.iter().all(|t| t.get(k).is_some()), "{k}");
        }
        assert_eq!(
            (name_of(&z[0]), name_of(&z[2])),
            ("New Trigger Zone", "Q-1")
        );
        assert!(z[0].get("verticies").is_none());
        // Absolute corners, the centre in their middle.
        let p = stored_place(&z[1]);
        assert_eq!((p.x, p.y, p.corners[2]), (25.0, 50.0, (50.0, 100.0)));

        // Moved with its corners.
        let set =
            |z: &mut Vec<Table>, id, v| run(z, &u, json!({ "op": "set", "id": id, "values": v }));
        set(&mut z, 2, json!({ "north": 125 })).unwrap();
        assert_eq!(stored_place(&z[1]).corners[0], (100.0, 0.0));
        // To a square around it, and back.
        set(&mut z, 1, json!({ "shape": "quad", "radius": 100 })).unwrap();
        assert_eq!(stored_place(&z[0]).corners[0], (-90.0, -80.0));
        set(&mut z, 1, json!({ "shape": "circle" })).unwrap();
        assert!(z[0].get("verticies").is_none());
        assert_eq!(number(&z[0], "radius"), Some(141.0));

        let bow = json!({ "points": [[0, 0], [100, 50], [100, 0], [0, 50]] });
        assert!(set(&mut z, 2, bow).unwrap_err().contains("cross"));
        let three = json!({ "points": [[0, 0], [100, 50], [100, 0]] });
        assert!(set(&mut z, 2, three).unwrap_err().contains("four"));
        assert!(set(&mut z, 1, json!({ "radius": 0 })).is_err());
        assert!(set(&mut z, 9, json!({ "hidden": true })).is_err());
        run(&mut z, &u, json!({ "op": "delete", "id": 2 })).unwrap();
        assert_eq!(z.len(), 2);
    }

    #[test]
    fn linked_zones_are_relative_to_their_unit() {
        let (mut z, u) = (Vec::new(), unit(1000.0, 2000.0, 0.0));
        let values = json!({ "name": "Z", "points": [[2100, 1000], [2200, 1000], [2200, 1100], [2100, 1100]] });
        run(&mut z, &u, json!({ "op": "add", "values": values })).unwrap();
        run(&mut z, &u, json!({ "op": "link", "id": 1, "unit": 7 })).unwrap();
        let p = stored_place(&z[0]);
        assert_eq!((p.x, p.y, p.corners[0]), (50.0, 150.0, (0.0, 100.0)));
        assert_eq!(place(&z[0], &u).corners[0], (1000.0, 2100.0));
        // Set in map positions.
        run(
            &mut z,
            &u,
            json!({ "op": "set", "id": 1, "values": { "east": 2100 } }),
        )
        .unwrap();
        assert_eq!(number(&z[0], "y"), Some(100.0));

        let mut r = repo();
        store(&mut r, z).unwrap();
        // The unit turns by 90 degrees: north of it becomes east.
        let turn = UnitChanges {
            turned: HashMap::from([(7, std::f64::consts::FRAC_PI_2)]),
            ..Default::default()
        };
        let text = follow_units(&r, &turn).unwrap().unwrap();
        r.insert("data/mission.lua", text.into_bytes());
        let p = stored_place(&read(&r).unwrap()[0]);
        assert_eq!((p.x, p.y), (-100.0, 50.0));
        // The unit is deleted: the zone stays on the map.
        let gone = UnitChanges {
            gone: HashMap::from([(7, (1000.0, 2000.0))]),
            ..Default::default()
        };
        let text = follow_units(&r, &gone).unwrap().unwrap();
        r.insert("data/mission.lua", text.into_bytes());
        let t = &read(&r).unwrap()[0];
        assert_eq!(
            (number(t, "x"), number(t, "y")),
            (Some(900.0), Some(2050.0))
        );
        assert_eq!(link_of(t), None);
        assert_eq!(follow_units(&r, &gone).unwrap(), None);
    }
}

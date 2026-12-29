//! The mission's drawings: lines, shapes, texts and icons on the map, in
//! five layers, as the DCS editor's draw panel makes them
//! (`mission.drawings`).
//!
//! Objects keep DCS's own fields. Positions are `mapX` (north) and `mapY`
//! (east); `points` are relative to them, `angle` is degrees clockwise.

use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use dcs_repo::RepoFiles;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::{AppState, DocState, doc_state, json_to_lua, lua_to_json, with_doc};

/// DCS's layers, the lowest first. It needs all of them.
pub const LAYERS: [&str; 5] = ["Red", "Blue", "Neutral", "Common", "Author"];

/// DCS's line styles, each with the thickness (pixels) it starts with. DCS
/// cannot load a mission with any other style.
pub const STYLES: [(&str, i64); 16] = [
    ("solid", 8),
    ("solid2", 16),
    ("dot", 16),
    ("dot2", 16),
    ("dotdash", 16),
    ("dash", 16),
    ("cross", 32),
    ("square", 15),
    ("strongpoint", 30),
    ("triangle", 32),
    ("wirefence", 32),
    ("boundry1", 32),
    ("boundry2", 32),
    ("boundry3", 32),
    ("boundry4", 32),
    ("boundry5", 32),
];

/// Whose F10 map can hide the sides' layers (DCS's spelling).
const ROLES: [&str; 6] = [
    "Instructor",
    "Pilot",
    "ForwardObserver",
    "ArtilleryCommander",
    "Observer",
    "Spectrator",
];
const SIDES: [&str; 3] = ["Red", "Blue", "Neutral"];

const FONT: &str = "DejaVuLGCSansCondensed.ttf";

#[derive(Serialize, Debug)]
pub struct LayerView {
    pub name: String,
    pub visible: bool,
    /// As stored, the lowest first.
    pub objects: Vec<Json>,
}

#[derive(Serialize, Debug)]
pub struct DrawingsView {
    /// The lowest first.
    pub layers: Vec<LayerView>,
    /// Per role and side: hidden on the F10 map.
    pub hidden: Json,
    /// The drawings an edit changed or made, where they are now.
    pub touched: Vec<At>,
    pub state: DocState,
}

/// A drawing: its place in its layer, and its name to notice that another
/// one is there by now.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct At {
    pub layer: String,
    pub index: usize,
    pub name: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DrawingOp {
    /// Adds an object on top of a layer; what it lacks gets DCS's defaults.
    Add {
        layer: String,
        object: Map<String, Json>,
    },
    /// Changes fields of an object.
    Set {
        at: At,
        values: Map<String, Json>,
    },
    Delete {
        at: At,
    },
    /// Moves an object to `to` in a layer (none: on top).
    Move {
        at: At,
        layer: String,
        to: Option<usize>,
    },
    /// Shows or hides a layer in the mission editor.
    Layer {
        layer: String,
        visible: bool,
    },
    /// Hides a side's layer on the F10 map of a role.
    Hide {
        role: String,
        side: String,
        hidden: bool,
    },
}

struct Layer {
    name: String,
    visible: bool,
    objects: Vec<Table>,
}

struct Drawings {
    layers: Vec<Layer>,
    /// `drawings.options`, with everything DCS stores there.
    options: Table,
}

fn read(repo: &RepoFiles) -> Result<Drawings, String> {
    let stored = dcs_repo::settings::get(repo, &["drawings"]).map_err(|e| e.to_string())?;
    let stored = stored.as_ref().and_then(Value::as_table);
    let mut layers: Vec<Layer> = Vec::new();
    let list = stored
        .and_then(|d| d.get("layers"))
        .and_then(Value::as_table);
    for (_, l) in list.iter().flat_map(|t| t.iter()) {
        let Some(l) = l.as_table() else { continue };
        layers.push(Layer {
            name: l
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            visible: l.get("visible").and_then(Value::as_bool).unwrap_or(true),
            objects: l
                .get("objects")
                .and_then(Value::as_table)
                .map(|o| {
                    o.iter()
                        .filter_map(|(_, v)| v.as_table().cloned())
                        .collect()
                })
                .unwrap_or_default(),
        });
    }
    for name in LAYERS {
        if !layers.iter().any(|l| l.name == name) {
            layers.push(Layer {
                name: name.to_owned(),
                visible: true,
                objects: Vec::new(),
            });
        }
    }
    let mut options = stored
        .and_then(|d| d.get("options"))
        .and_then(Value::as_table)
        .cloned()
        .unwrap_or_default();
    let hidden = sub(&mut options, "hiddenOnF10Map");
    for role in ROLES {
        let r = sub(hidden, role);
        for side in SIDES {
            if r.get(side).is_none() {
                r.insert(side, Value::Bool(false));
            }
        }
    }
    Ok(Drawings { layers, options })
}

/// The table at `key`, made if it is not there.
fn sub<'a>(t: &'a mut Table, key: &str) -> &'a mut Table {
    if t.get(key).and_then(Value::as_table).is_none() {
        t.insert(key, Value::Table(Table::new()));
    }
    t.get_mut(key).and_then(Value::as_table_mut).unwrap()
}

fn store(repo: &mut RepoFiles, d: Drawings) -> Result<(), String> {
    let layers = d.layers.into_iter().map(|l| {
        let mut t = Table::new();
        t.insert("name", Value::Str(l.name));
        t.insert("visible", Value::Bool(l.visible));
        let objects = l.objects.into_iter().map(Value::Table);
        t.insert("objects", Value::Table(Table::from_sequence(objects)));
        Value::Table(t)
    });
    let mut t = Table::new();
    t.insert("layers", Value::Table(Table::from_sequence(layers)));
    t.insert("options", Value::Table(d.options));
    dcs_repo::settings::set(repo, &["drawings"], Some(Value::Table(t))).map_err(|e| e.to_string())
}

fn name_of(o: &Table) -> &str {
    o.get("name").and_then(Value::as_str).unwrap_or_default()
}

impl Drawings {
    fn layer(&mut self, name: &str) -> Result<&mut Layer, String> {
        self.layers
            .iter_mut()
            .find(|l| l.name == name)
            .ok_or_else(|| format!("no layer {name} (there are {})", LAYERS.join(", ")))
    }

    fn take(&mut self, at: &At) -> Result<Table, String> {
        let l = self.layer(&at.layer)?;
        match l.objects.get(at.index) {
            Some(o) if name_of(o) == at.name => Ok(l.objects.remove(at.index)),
            _ => Err(format!(
                "drawing {} is no longer there: the drawings have changed",
                at.name
            )),
        }
    }

    fn put(&mut self, o: Table, layer: &str, to: Option<usize>) -> Result<At, String> {
        let name = name_of(&o).to_owned();
        let l = self.layer(layer)?;
        let index = to.unwrap_or(usize::MAX).min(l.objects.len());
        l.objects.insert(index, o);
        Ok(At {
            layer: layer.to_owned(),
            index,
            name,
        })
    }

    /// `name`, or as DCS does if another drawing has it, `name-1`, ...
    fn free_name(&self, name: &str) -> String {
        let taken = |n: &str| {
            self.layers
                .iter()
                .any(|l| l.objects.iter().any(|o| name_of(o) == n))
        };
        if !taken(name) {
            return name.to_owned();
        }
        let mut names = (1..).map(|i| format!("{name}-{i}"));
        names.find(|n| !taken(n)).unwrap()
    }

    fn apply(&mut self, op: &DrawingOp) -> Result<Option<At>, String> {
        Ok(match op {
            DrawingOp::Add { layer, object } => {
                let mut o = Table::new();
                merge(&mut o, object);
                let kind = o.get("primitiveType").and_then(Value::as_str);
                let name = match name_of(&o).trim() {
                    "" => {
                        let base = match kind {
                            Some("TextBox") => "Text Box",
                            Some(k) => k,
                            None => return Err("a drawing needs a primitiveType".to_owned()),
                        };
                        // Line-1, Line-2, ... as in DCS.
                        let mut names = (1..).map(|i| format!("{base}-{i}"));
                        names.find(|n| self.free_name(n) == *n).unwrap()
                    }
                    n => self.free_name(n),
                };
                o.insert("name", Value::Str(name));
                complete(&mut o, layer)?;
                Some(self.put(o, layer, None)?)
            }
            DrawingOp::Set { at, values } => {
                let mut o = self.take(at)?;
                if values.contains_key("length") {
                    // Made again from the length.
                    o.remove("points");
                }
                merge(&mut o, values);
                let name = name_of(&o).trim().to_owned();
                if name.is_empty() {
                    return Err("a drawing needs a name".to_owned());
                }
                if name != at.name {
                    o.insert("name", Value::Str(self.free_name(&name)));
                }
                complete(&mut o, &at.layer)?;
                Some(self.put(o, &at.layer, Some(at.index))?)
            }
            DrawingOp::Delete { at } => {
                self.take(at)?;
                None
            }
            DrawingOp::Move { at, layer, to } => {
                let mut o = self.take(at)?;
                o.insert("layerName", Value::Str(layer.clone()));
                Some(self.put(o, layer, *to)?)
            }
            DrawingOp::Layer { layer, visible } => {
                self.layer(layer)?.visible = *visible;
                None
            }
            DrawingOp::Hide { role, side, hidden } => {
                if !ROLES.contains(&role.as_str()) || !SIDES.contains(&side.as_str()) {
                    return Err(format!("no role {role} or side {side}"));
                }
                let t = sub(sub(&mut self.options, "hiddenOnF10Map"), role);
                t.insert(side.as_str(), Value::Bool(*hidden));
                None
            }
        })
    }
}

fn merge(o: &mut Table, values: &Map<String, Json>) {
    for (k, v) in values {
        match json_to_lua(v) {
            Value::Nil => o.remove(k.as_str()),
            v => o.insert(k.as_str(), v),
        };
    }
}

/// Fills in what DCS needs of an object (its defaults) and checks the rest:
/// the DCS editor fails on a mission with an incomplete or unknown one.
fn complete(o: &mut Table, layer: &str) -> Result<(), String> {
    let name = name_of(o).to_owned();
    let fail = |what: &str| Err(format!("drawing {name}: {what}"));
    let text = |o: &Table, k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
    fn default(o: &mut Table, k: &str, v: impl Into<Value>) {
        if o.get(k).is_none() {
            o.insert(k, v.into());
        }
    }
    let string = |s: &str| Value::Str(s.to_owned());
    o.insert("layerName", string(layer));
    default(o, "visible", Value::Bool(true));

    let kind = text(o, "primitiveType").unwrap_or_default();
    let mut positive: &[&str] = &[];
    let mut colors: &[&str] = &["colorString", "fillColorString"];
    match kind.as_str() {
        "Line" => {
            default(o, "lineMode", string("segments"));
            default(o, "closed", Value::Bool(false));
            colors = &["colorString"];
            let mode = text(o, "lineMode").unwrap_or_default();
            if !["segments", "segment", "free"].contains(&mode.as_str()) {
                return fail(&format!("unknown lineMode {mode}"));
            }
            points(o, 2, false).or_else(|e| fail(&e))?;
        }
        "Polygon" => {
            default(o, "fillColorString", string("0xff000080"));
            match text(o, "polygonMode").unwrap_or_default().as_str() {
                "circle" => positive = &["radius"],
                "oval" => positive = &["r1", "r2"],
                "rect" => positive = &["width", "height"],
                "free" => points(o, 3, true).or_else(|e| fail(&e))?,
                "arrow" => {
                    positive = &["length"];
                    if o.get("points").is_none() {
                        let length = o.get("length").and_then(Value::as_f64).unwrap_or(0.0);
                        o.insert("points", arrow(length));
                    }
                }
                mode => return fail(&format!("unknown polygonMode {mode}")),
            }
            if !["circle", "free"].contains(&text(o, "polygonMode").unwrap_or_default().as_str()) {
                default(o, "angle", Value::Int(0));
            }
        }
        "TextBox" => {
            default(o, "text", string("New text box"));
            default(o, "font", string(FONT));
            default(o, "fontSize", Value::Int(24));
            default(o, "borderThickness", Value::Int(4));
            default(o, "colorString", string("0x00ff00ff"));
            default(o, "fillColorString", string("0xff000080"));
            default(o, "angle", Value::Int(0));
            positive = &["fontSize"];
            if text(o, "text").is_none() {
                return fail("the text must be text");
            }
        }
        "Icon" => {
            default(o, "colorString", string("0xffffffff"));
            default(o, "scale", Value::Int(1));
            default(o, "angle", Value::Int(0));
            colors = &["colorString"];
            positive = &["scale"];
            if text(o, "file").is_none_or(|f| f.is_empty()) {
                return fail("an icon needs its file");
            }
        }
        k => return fail(&format!("unknown primitiveType {k}")),
    }
    default(o, "colorString", string("0xff0000ff"));
    if kind == "Line" || kind == "Polygon" {
        default(o, "style", string("solid"));
        let style = text(o, "style").unwrap_or_default();
        let Some((_, thickness)) = STYLES.iter().find(|(s, _)| *s == style) else {
            return fail(&format!("unknown line style {style}"));
        };
        default(o, "thickness", Value::Int(*thickness));
    }
    for k in colors {
        let c = text(o, k).unwrap_or_default();
        let digits = c.strip_prefix("0x").unwrap_or_default();
        if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return fail(&format!("{k} {c} is not a colour (0xrrggbbaa)"));
        }
    }
    let number = |o: &Table, k: &str| o.get(k).and_then(Value::as_f64).filter(|f| f.is_finite());
    for k in ["mapX", "mapY"] {
        if number(o, k).is_none() {
            return fail(&format!("{k} is not a number"));
        }
    }
    for k in positive {
        if number(o, k).is_none_or(|v| v <= 0.0) {
            return fail(&format!("{k} must be more than 0"));
        }
    }
    for k in ["thickness", "borderThickness"] {
        if o.get(k).is_some() && number(o, k).is_none_or(|v| v < 0.0) {
            return fail(&format!("{k} must be 0 or more"));
        }
    }
    if o.get("angle").is_some() && number(o, "angle").is_none() {
        return fail("the angle is not a number");
    }
    Ok(())
}

/// Checks an object's points; a polygon's last one repeats the first.
fn points(o: &mut Table, least: usize, close: bool) -> Result<(), String> {
    let mut list: Vec<(f64, f64)> = Vec::new();
    let stored = o.get("points").and_then(Value::as_table);
    for p in stored.iter().flat_map(|t| t.sequence()) {
        let xy = p.as_table().and_then(|p| {
            let get = |k| p.get(k).and_then(Value::as_f64).filter(|f| f.is_finite());
            Some((get("x")?, get("y")?))
        });
        list.push(xy.ok_or("a point needs x and y")?);
    }
    let closed = list.len() > 1 && list.first() == list.last();
    if list.len() - usize::from(close && closed) < least {
        return Err(format!("needs at least {least} points"));
    }
    if close && !closed {
        let first = stored.and_then(|t| t.get(1)).cloned().unwrap();
        let mut all: Vec<Value> = stored.unwrap().sequence().cloned().collect();
        all.push(first);
        o.insert("points", Value::Table(Table::from_sequence(all)));
    }
    Ok(())
}

/// The outline of an arrow towards +y, as DCS makes it.
fn arrow(length: f64) -> Value {
    let (leg, head, neck) = (length / 8.0, length / 3.0, length - length / 3.0);
    let outline = [
        (leg, 0.0),
        (leg, neck),
        (head, neck),
        (0.0, length),
        (-head, neck),
        (-leg, neck),
        (-leg, 0.0),
        (leg, 0.0),
    ];
    Value::Table(Table::from_sequence(outline.map(|(x, y)| {
        let mut p = Table::new();
        p.insert("x", Value::number(x));
        p.insert("y", Value::number(y));
        Value::Table(p)
    })))
}

fn view(repo: &RepoFiles, state: DocState, touched: Vec<At>) -> Result<DrawingsView, String> {
    let d = read(repo)?;
    let hidden = d.options.get("hiddenOnF10Map").map(lua_to_json);
    Ok(DrawingsView {
        layers: d
            .layers
            .into_iter()
            .map(|l| LayerView {
                name: l.name,
                visible: l.visible,
                objects: l
                    .objects
                    .into_iter()
                    .map(|o| lua_to_json(&Value::Table(o)))
                    .collect(),
            })
            .collect(),
        hidden: hidden.unwrap_or(Json::Null),
        touched,
        state,
    })
}

/// The mission's drawings by layer.
pub fn mission_drawings(state: &AppState) -> Result<DrawingsView, String> {
    with_doc(state, |doc| view(doc.repo(), doc_state(doc), Vec::new()))
}

/// Changes drawings, as one undoable edit.
pub fn edit_drawings(
    state: &AppState,
    label: String,
    ops: Vec<DrawingOp>,
) -> Result<DrawingsView, String> {
    with_doc(state, |doc| {
        let touched = doc.edit_files(label, |repo| {
            let mut d = read(repo)?;
            let mut touched = Vec::new();
            for op in &ops {
                touched.extend(d.apply(op)?);
            }
            store(repo, d)?;
            Ok(touched)
        })?;
        view(doc.repo(), doc_state(doc), touched)
    })
}

#[derive(Serialize, Debug, PartialEq)]
pub struct IconView {
    pub file: String,
    pub hint: String,
}

fn install(dcs: Option<&str>) -> Result<PathBuf, String> {
    dcs_terrain::read::dcs_install(dcs.map(Path::new)).map_err(|e| e.to_string())
}

fn images(dcs: &Path) -> PathBuf {
    dcs.join("MissionEditor/data/NewMap/images")
}

/// The icons the DCS editor offers for drawings, from its install.
pub fn drawing_icons(_: &AppState, dcs: Option<String>) -> Result<Vec<IconView>, String> {
    let list = images(&install(dcs.as_deref())?).join("draw/icons.lua");
    let text = std::fs::read(&list).map_err(|e| format!("{}: {e}", list.display()))?;
    Ok(parse_icons(&String::from_utf8_lossy(&text)))
}

/// Lines like `{file = 'P91000001.png', hint = _('Armor')},`.
fn parse_icons(text: &str) -> Vec<IconView> {
    let quoted = |s: &str| -> Option<String> {
        let start = s.find(['\'', '"'])?;
        let quote = s[start..].chars().next()?;
        let rest = &s[start + 1..];
        Some(rest[..rest.find(quote)?].to_owned())
    };
    text.lines()
        .filter(|l| !l.trim_start().starts_with("--"))
        .filter_map(|l| {
            let file = quoted(l.split_once("file")?.1)?;
            let hint = l.split_once("hint").and_then(|(_, h)| quoted(h));
            Some(IconView {
                hint: hint.unwrap_or_else(|| file.clone()),
                file,
            })
        })
        .collect()
}

/// A file of the DCS install that drawings are shown with: an `icon` by its
/// file name, or the `font` of the texts.
pub fn drawing_file(kind: &str, name: &str, dcs: Option<String>) -> Result<Vec<u8>, String> {
    if name.contains(['/', '\\', ':']) || name.starts_with('.') {
        return Err(format!("{name} is not a file name"));
    }
    let dcs = install(dcs.as_deref())?;
    let places = match kind {
        "font" => vec![dcs.join("dxgui/skins/fonts").join(FONT)],
        // The NATO symbols, or the Russian ones for icons only they have.
        "icon" => ["nato", "russian"]
            .map(|theme| images(&dcs).join(theme).join(name))
            .to_vec(),
        _ => return Err(format!("no files of kind {kind}")),
    };
    places
        .iter()
        .find_map(|p| std::fs::read(p).ok())
        .ok_or_else(|| format!("{name} is not in the DCS install"))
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

    fn run(d: &mut Drawings, op: Json) -> Result<Option<At>, String> {
        d.apply(&serde_json::from_value(op).unwrap())
    }

    #[test]
    fn stores_what_dcs_loads() {
        let mut r = repo();
        let mut d = read(&r).unwrap();
        // All layers and roles, also for a mission without drawings.
        assert_eq!(
            d.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            LAYERS
        );
        let add = |d: &mut Drawings, o: Json| {
            run(d, json!({ "op": "add", "layer": "Common", "object": o }))
        };
        let at = add(
            &mut d,
            json!({ "primitiveType": "Polygon", "polygonMode": "free", "mapX": 10, "mapY": 20.5,
                    "points": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 0, "y": 100}] }),
        )
        .unwrap()
        .unwrap();
        assert_eq!((at.name.as_str(), at.index), ("Polygon-1", 0));
        add(
            &mut d,
            json!({ "primitiveType": "Polygon", "polygonMode": "arrow", "mapX": 0, "mapY": 0, "length": 2400 }),
        )
        .unwrap();
        for i in 1..=3 {
            let at = add(
                &mut d,
                json!({ "primitiveType": "TextBox", "mapX": 0, "mapY": 0 }),
            );
            assert_eq!(at.unwrap().unwrap().name, format!("Text Box-{i}"));
        }
        store(&mut r, d).unwrap();
        let stored = dcs_repo::settings::get(&r, &["drawings"]).unwrap().unwrap();
        let v = lua_to_json(&stored);
        let objects = &v["layers"][3]["objects"];
        // Closed, with DCS's defaults.
        assert_eq!(objects[0]["points"].as_array().unwrap().len(), 4);
        assert_eq!(objects[0]["points"][3], json!({ "x": 0, "y": 0 }));
        assert_eq!(objects[0]["style"], "solid");
        assert_eq!(objects[0]["thickness"], 8);
        assert_eq!(objects[0]["layerName"], "Common");
        assert!(objects[0].get("angle").is_none());
        assert_eq!(objects[1]["points"][0], json!({ "x": 300, "y": 0 }));
        assert_eq!(objects[1]["points"][3], json!({ "x": 0, "y": 2400 }));
        assert_eq!(objects[2]["font"], FONT);
        assert_eq!(v["options"]["hiddenOnF10Map"]["Spectrator"]["Red"], false);
        // Storing it again changes nothing.
        let before = r.clone();
        let d = read(&r).unwrap();
        store(&mut r, d).unwrap();
        assert!(before.get("data/mission.lua") == r.get("data/mission.lua"));
    }

    #[test]
    fn changes_moves_and_refuses() {
        let mut d = read(&repo()).unwrap();
        let circle = json!({ "primitiveType": "Polygon", "polygonMode": "circle", "name": "C",
                             "mapX": 0, "mapY": 0, "radius": 5 });
        for _ in 0..2 {
            run(
                &mut d,
                json!({ "op": "add", "layer": "Red", "object": circle }),
            )
            .unwrap();
        }
        let at = |layer: &str, index: usize, name: &str| json!({ "layer": layer, "index": index, "name": name });
        // Names stay unique.
        assert_eq!(name_of(&d.layers[0].objects[1]), "C-1");
        let t = run(
            &mut d,
            json!({ "op": "set", "at": at("Red", 1, "C-1"), "values": { "name": "C", "radius": 7 } }),
        );
        assert_eq!(t.unwrap().unwrap().name, "C-1");
        let t = run(
            &mut d,
            json!({ "op": "move", "at": at("Red", 0, "C"), "layer": "Blue", "to": null }),
        );
        assert_eq!(t.unwrap().unwrap().layer, "Blue");
        assert_eq!(
            d.layers[1].objects[0].get("layerName").unwrap().as_str(),
            Some("Blue")
        );
        // Another drawing is there by now.
        let gone = run(&mut d, json!({ "op": "delete", "at": at("Red", 0, "C") }));
        assert!(gone.unwrap_err().contains("changed"));
        for (values, why) in [
            (json!({ "style": "wavy" }), "style"),
            (json!({ "colorString": "red" }), "colour"),
            (json!({ "radius": 0 }), "radius"),
            (json!({ "mapX": null }), "mapX"),
        ] {
            let mut d = Drawings {
                layers: vec![Layer {
                    name: "Red".into(),
                    visible: true,
                    objects: vec![d.layers[0].objects[0].clone()],
                }],
                options: Table::new(),
            };
            let r = run(
                &mut d,
                json!({ "op": "set", "at": at("Red", 0, "C-1"), "values": values }),
            );
            assert!(r.unwrap_err().contains(why), "{why}");
        }
        run(
            &mut d,
            json!({ "op": "hide", "role": "Pilot", "side": "Red", "hidden": true }),
        )
        .unwrap();
        run(&mut d, json!({ "op": "delete", "at": at("Red", 0, "C-1") })).unwrap();
        assert!(d.layers[0].objects.is_empty());
    }

    #[test]
    fn icons_of_the_dcs_editor() {
        let icons = parse_icons(
            "-- {file = 'no.png', hint = _('no')},\nreturn {\n\t{file = 'a.png', hint = _('Armor')},\n\t{file = \"b.png\"},\n}",
        );
        let icon = |f: &str, h: &str| IconView {
            file: f.into(),
            hint: h.into(),
        };
        assert_eq!(icons, [icon("a.png", "Armor"), icon("b.png", "b.png")]);
    }
}

//! The drawing tools: DCS's drawings in map positions, headings and
//! `#rrggbb` colours, named instead of numbered.

use dcs_api::{self as api, AppState, At, DrawingOp, DrawingsView};
use serde_json::{Map, Value, json};

use crate::tools::{Args, R, deg, lat_lon, position_of};

pub const KINDS: &[&str] = &[
    "line", "polygon", "circle", "oval", "rect", "arrow", "text", "icon",
];
pub const LAYERS: &[&str] = &["Red", "Blue", "Neutral", "Common", "Author"];

/// The fields of a drawing, for `add_drawings` and `update_drawing`.
pub fn fields() -> Map<String, Value> {
    let styles: Vec<&str> = api::drawings::STYLES.iter().map(|(s, _)| *s).collect();
    let props = json!({
        "name": { "type": "string", "description": "Unique; triggers refer to it (default: Line-1, ...)" },
        "east": { "type": "number", "description": "Position with north, or lat and lon: centre of a circle, oval or rect, tail of an arrow, top left corner of a text, middle of an icon. Lines and polygons are placed by points" },
        "north": { "type": "number" },
        "lat": { "type": "number" },
        "lon": { "type": "number" },
        "points": { "type": "array", "description": "line, polygon: the corners, each {east, north} or {lat, lon}",
                    "items": { "type": "object" } },
        "closed": { "type": "boolean", "description": "line: joined to its start" },
        "radius": { "type": "number", "description": "circle, metres" },
        "half_height": { "type": "number", "description": "oval, metres (north before turning)" },
        "half_width": { "type": "number", "description": "oval, metres (east before turning)" },
        "width": { "type": "number", "description": "rect, metres (east before turning)" },
        "height": { "type": "number", "description": "rect, metres (north before turning)" },
        "length": { "type": "number", "description": "arrow, metres" },
        "heading": { "type": "number", "description": "arrow: where it points, degrees" },
        "angle": { "type": "number", "description": "oval, rect, text, icon: turned clockwise, degrees" },
        "text": { "type": "string", "description": "text: may have several lines" },
        "font_size": { "type": "number", "description": "text: pixels on the screen, at any zoom" },
        "border": { "type": "number", "description": "text: border, pixels" },
        "icon": { "type": "string", "description": "icon: a file of drawing_icons" },
        "scale": { "type": "integer", "description": "icon: 1 to 5" },
        "color": { "type": "string", "description": "Line, text or icon colour: #rrggbb or #rrggbbaa" },
        "fill": { "type": "string", "description": "Fill or text background: #rrggbbaa (aa 00: none)" },
        "style": { "type": "string", "enum": styles },
        "thickness": { "type": "number", "description": "Line thickness in pixels; patterned styles look right from about 16" },
        "visible": { "type": "boolean", "description": "Shown in the mission editor" },
    });
    match props {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// And of a new one.
pub fn new_fields() -> Map<String, Value> {
    let mut p = fields();
    p.insert("kind".into(), json!({ "type": "string", "enum": KINDS }));
    p.insert(
        "layer".into(),
        json!({ "type": "string", "enum": LAYERS, "description": "Default Common" }),
    );
    p
}

fn color(a: &Args, key: &str) -> Result<Option<Value>, String> {
    let Some(c) = a.opt_str(key) else {
        return Ok(None);
    };
    let digits = c.trim_start_matches("0x").trim_start_matches('#');
    if ![6, 8].contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("`{key}`: {c} is not #rrggbb or #rrggbbaa"));
    }
    let alpha = if digits.len() == 6 { "ff" } else { "" };
    Ok(Some(json!(format!(
        "0x{}{alpha}",
        digits.to_ascii_lowercase()
    ))))
}

/// DCS's fields for the given ones. `old`: the drawing they change.
fn dcs_fields(
    st: &AppState,
    a: &Args,
    kind: &str,
    old: Option<&Value>,
) -> Result<Map<String, Value>, String> {
    // What does not belong to the kind would be stored and do nothing.
    let own: &[&str] = match kind {
        "line" => &["points", "closed", "style", "thickness"],
        "polygon" => &["points", "fill", "style", "thickness"],
        "circle" => &["radius", "fill", "style", "thickness"],
        "oval" => &[
            "half_height",
            "half_width",
            "angle",
            "fill",
            "style",
            "thickness",
        ],
        "rect" => &["width", "height", "angle", "fill", "style", "thickness"],
        "arrow" => &["length", "heading", "fill", "style", "thickness"],
        "text" => &["text", "font_size", "border", "angle", "fill"],
        _ => &["icon", "scale", "angle"],
    };
    let any = [
        "name",
        "color",
        "visible",
        "east",
        "north",
        "lat",
        "lon",
        "kind",
        "layer",
        "drawing",
        "from_layer",
    ];
    if let Some(k) =
        a.0.keys()
            .find(|k| a.has(k) && !own.contains(&k.as_str()) && !any.contains(&k.as_str()))
    {
        return Err(format!("a drawing of kind {kind} has no `{k}`"));
    }
    let mut o = Map::new();
    for (from, to) in [
        ("name", "name"),
        ("closed", "closed"),
        ("radius", "radius"),
        ("half_height", "r1"),
        ("half_width", "r2"),
        ("width", "width"),
        ("height", "height"),
        ("length", "length"),
        ("angle", "angle"),
        ("text", "text"),
        ("font_size", "fontSize"),
        ("border", "borderThickness"),
        ("icon", "file"),
        ("scale", "scale"),
        ("style", "style"),
        ("thickness", "thickness"),
        ("visible", "visible"),
    ] {
        if let Some(v) = a.0.get(from).filter(|v| !v.is_null()) {
            o.insert(to.to_owned(), v.clone());
        }
    }
    if let Some(h) = a.opt_f64("heading")? {
        o.insert("angle".into(), json!((h - 90.0).rem_euclid(360.0)));
    }
    for (from, to) in [("color", "colorString"), ("fill", "fillColorString")] {
        if let Some(c) = color(a, from)? {
            o.insert(to.into(), c);
        }
    }
    let placed = ["east", "north", "lat", "lon"].iter().any(|k| a.has(k));
    if a.has("points") {
        if placed {
            return Err("give points or a position, not both".to_owned());
        }
        let list: Vec<Map<String, Value>> = a.parse("points")?;
        let points = list
            .iter()
            .map(|p| position_of(st, &Args(p)))
            .collect::<Result<Vec<_>, _>>()?;
        let &(e0, n0) = points.first().ok_or("`points` is empty")?;
        o.insert("mapX".into(), json!(n0));
        o.insert("mapY".into(), json!(e0));
        let relative = points
            .iter()
            .map(|(e, n)| json!({ "x": n - n0, "y": e - e0 }));
        o.insert("points".into(), relative.collect());
    } else if placed || (old.is_none() && !matches!(kind, "line" | "polygon")) {
        let (e, n) = position_of(st, a)?;
        o.insert("mapX".into(), json!(n));
        o.insert("mapY".into(), json!(e));
    } else if old.is_none() {
        return Err(format!("a {kind} needs `points`"));
    }
    if old.is_none() {
        let (primitive, mode) = match kind {
            "line" => ("Line", None),
            "text" => ("TextBox", None),
            "icon" => ("Icon", None),
            "polygon" => ("Polygon", Some("free")),
            k => ("Polygon", Some(k)),
        };
        o.insert("primitiveType".into(), json!(primitive));
        if let Some(m) = mode {
            o.insert("polygonMode".into(), json!(m));
        }
        if primitive == "Line" || primitive == "Polygon" {
            // DCS's own default is 8 pixels.
            if !o.contains_key("style") && !o.contains_key("thickness") {
                o.insert("thickness".into(), json!(4));
            }
        }
    }
    Ok(o)
}

fn kind_of(o: &Value) -> &str {
    match o["primitiveType"].as_str() {
        Some("Line") => "line",
        Some("TextBox") => "text",
        Some("Icon") => "icon",
        _ => match o["polygonMode"].as_str() {
            Some("free") | None => "polygon",
            Some(m) => m,
        },
    }
}

/// A drawing for the model; `full` with all corners.
fn describe(st: &AppState, layer: &str, o: &Value, full: bool) -> Value {
    let kind = kind_of(o);
    let num = |k: &str| o[k].as_f64().unwrap_or(0.0);
    let hex = |k: &str| o[k].as_str().map(|c| c.replacen("0x", "#", 1));
    let mut v = json!({
        "name": o["name"], "kind": kind, "layer": layer, "east": num("mapY"), "north": num("mapX"),
        "color": hex("colorString"),
    });
    for (from, to) in [
        ("radius", "radius"),
        ("r1", "half_height"),
        ("r2", "half_width"),
        ("width", "width"),
        ("height", "height"),
        ("length", "length"),
        ("text", "text"),
        ("file", "icon"),
    ] {
        if !o[from].is_null() {
            v[to] = o[from].clone();
        }
    }
    if o["visible"] == false {
        v["visible"] = json!(false);
    }
    if kind == "arrow" {
        v["heading"] = json!((num("angle") + 90.0).rem_euclid(360.0));
    } else if num("angle") != 0.0 {
        v["angle"] = o["angle"].clone();
    }
    let points = o["points"].as_array().filter(|_| kind != "arrow");
    if let Some(p) = points {
        v["corners"] = json!(p.len());
    }
    if full {
        if let Some((lat, lon)) = lat_lon(st, num("mapY"), num("mapX")) {
            v["lat"] = json!(deg(lat));
            v["lon"] = json!(deg(lon));
        }
        for (from, to) in [
            ("style", "style"),
            ("thickness", "thickness"),
            ("closed", "closed"),
            ("fontSize", "font_size"),
            ("borderThickness", "border"),
            ("scale", "scale"),
        ] {
            if !o[from].is_null() {
                v[to] = o[from].clone();
            }
        }
        if let Some(c) = hex("fillColorString") {
            v["fill"] = json!(c);
        }
        if let Some(p) = points {
            let at = |p: &Value| {
                json!({ "east": num("mapY") + p["y"].as_f64().unwrap_or(0.0),
                        "north": num("mapX") + p["x"].as_f64().unwrap_or(0.0) })
            };
            v["points"] = p.iter().map(at).collect();
        }
    }
    v
}

/// The drawing `name` (in `layer`, if given), its place and itself.
fn find<'a>(
    d: &'a DrawingsView,
    name: &str,
    layer: Option<&str>,
) -> Result<(At, &'a Value), String> {
    let all = d
        .layers
        .iter()
        .filter(|l| layer.is_none_or(|n| n == l.name))
        .flat_map(|l| l.objects.iter().enumerate().map(move |(i, o)| (l, i, o)));
    let found: Vec<_> = all
        .filter(|(_, _, o)| o["name"].as_str() == Some(name))
        .collect();
    match found[..] {
        [] => Err(format!("no drawing {name} (see list_drawings)")),
        [(l, index, o), ..] => {
            if found.iter().any(|(x, _, _)| x.name != l.name) {
                return Err(format!("{name} is in several layers: give from_layer"));
            }
            let at = At {
                layer: l.name.clone(),
                index,
                name: name.to_owned(),
            };
            Ok((at, o))
        }
    }
}

fn outcome(st: &AppState, d: &DrawingsView) -> R {
    let mut out = json!({ "unsaved": d.state.dirty, "undo": d.state.undo });
    let describe_at = |at: &At| {
        let l = d.layers.iter().find(|l| l.name == at.layer)?;
        Some(describe(st, &l.name, l.objects.get(at.index)?, false))
    };
    out["drawings"] = d.touched.iter().filter_map(describe_at).collect();
    Ok(out)
}

pub fn list(st: &AppState, a: &Args) -> R {
    let d = api::mission_drawings(st)?;
    let (layer, search) = (a.opt_str("layer"), a.opt_str("search"));
    if let Some(name) = a.opt_str("name") {
        let (at, o) = find(&d, &name, layer.as_deref())?;
        return Ok(describe(st, &at.layer, o, true));
    }
    let search = search.unwrap_or_default().to_lowercase();
    let matches = |o: &Value| {
        ["name", "text"].iter().any(|k| {
            o[*k]
                .as_str()
                .is_some_and(|s| s.to_lowercase().contains(&search))
        })
    };
    let layers = d.layers.iter();
    let layers = layers.filter(|l| layer.as_ref().is_none_or(|n| *n == l.name));
    Ok(json!({
        "drawings": layers
            .clone()
            .flat_map(|l| l.objects.iter().filter(|o| matches(o)).map(|o| describe(st, &l.name, o, false)))
            .collect::<Vec<_>>(),
        "hidden_layers": layers.filter(|l| !l.visible).map(|l| &l.name).collect::<Vec<_>>(),
    }))
}

pub fn icons(st: &AppState, a: &Args) -> R {
    let icons = api::drawing_icons(st, a.opt_str("dcs"))?;
    Ok(icons.iter().map(|i| json!([i.file, i.hint])).collect())
}

pub fn add(st: &AppState, a: &Args) -> R {
    let list: Vec<Map<String, Value>> = a.parse("drawings")?;
    let mut ops = Vec::new();
    for (i, d) in list.iter().enumerate() {
        let d = Args(d);
        let one = || -> Result<DrawingOp, String> {
            let kind = d.str("kind")?;
            if !KINDS.contains(&kind.as_str()) {
                return Err(format!("no kind {kind} (there are {})", KINDS.join(", ")));
            }
            Ok(DrawingOp::Add {
                layer: d.opt_str("layer").unwrap_or_else(|| "Common".to_owned()),
                object: dcs_fields(st, &d, &kind, None)?,
            })
        };
        ops.push(one().map_err(|e| format!("drawing {}: {e}", i + 1))?);
    }
    let label = match list.len() {
        0 => return Err("`drawings` is empty".to_owned()),
        1 => "New drawing".to_owned(),
        n => format!("{n} new drawings"),
    };
    outcome(st, &api::edit_drawings(st, label, ops)?)
}

pub fn update(st: &AppState, a: &Args) -> R {
    let name = a.str("drawing")?;
    let d = api::mission_drawings(st)?;
    let (at, o) = find(&d, &name, a.opt_str("from_layer").as_deref())?;
    let mut values = dcs_fields(st, a, kind_of(o), Some(o))?;
    if let Some(n) = values.get("name")
        && *n == o["name"]
    {
        values.remove("name");
    }
    let layer = a.opt_str("layer").filter(|l| *l != at.layer);
    if values.is_empty() && layer.is_none() {
        return Err("nothing to change".to_owned());
    }
    let mut ops = Vec::new();
    // To the other layer first: its name may change with the values.
    let mut place = at.clone();
    if let Some(layer) = layer {
        let target = d.layers.iter().find(|l| l.name == layer);
        place = At {
            index: target.map_or(0, |l| l.objects.len()),
            layer: layer.clone(),
            name: at.name.clone(),
        };
        ops.push(DrawingOp::Move {
            at,
            layer,
            to: None,
        });
    }
    if !values.is_empty() {
        ops.push(DrawingOp::Set { at: place, values });
    }
    let mut d = api::edit_drawings(st, format!("Change {name}"), ops)?;
    // Moved and changed: once is enough.
    d.touched.drain(..d.touched.len() - 1);
    outcome(st, &d)
}

pub fn delete(st: &AppState, a: &Args) -> R {
    let names: Vec<String> = a.parse("names")?;
    let layer = a.opt_str("layer");
    let d = api::mission_drawings(st)?;
    let mut places = names
        .iter()
        .map(|n| find(&d, n, layer.as_deref()).map(|(at, _)| at))
        .collect::<Result<Vec<_>, _>>()?;
    if places.is_empty() {
        return Err("`names` is empty".to_owned());
    }
    // The last first, so that the others keep their places.
    places.sort_by(|a, b| (&b.layer, b.index).cmp(&(&a.layer, a.index)));
    places.dedup();
    let label = match &places[..] {
        [one] => format!("Delete {}", one.name),
        all => format!("Delete {} drawings", all.len()),
    };
    let ops = places.into_iter().map(|at| DrawingOp::Delete { at });
    outcome(st, &api::edit_drawings(st, label, ops.collect())?)
}

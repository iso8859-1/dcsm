//! The trigger zone tools: zones by name, in map positions and `#rrggbbaa`
//! colours.

use dcs_api::zones::{Property, Shape, ZoneView};
use dcs_api::{self as api, AppState, ZoneOp, ZoneValues, ZonesView};
use serde_json::{Map, Value, json};

use crate::tools::{Args, R, deg, lat_lon, position_of};

/// The fields of a zone, for `add_zones` and `update_zone`.
pub fn fields() -> Map<String, Value> {
    let props = json!({
        "name": { "type": "string", "description": "Unique; scripts find a zone by it (default: New Trigger Zone)" },
        "east": { "type": "number", "description": "Its centre with north, or lat and lon; corners move along" },
        "north": { "type": "number" },
        "lat": { "type": "number" },
        "lon": { "type": "number" },
        "radius": { "type": "number", "description": "Of a circle, metres (default 3000)" },
        "points": { "type": "array", "description": "Instead of a circle: exactly four corners in order around the area, each {east, north} or {lat, lon}",
                    "items": { "type": "object" } },
        "color": { "type": "string", "description": "#rrggbbaa in the mission editor (players do not see zones)" },
        "hidden": { "type": "boolean", "description": "Not shown on the mission editor's map" },
        "properties": { "type": "object", "description": "Names and values for scripts to read (replaces all)",
                        "additionalProperties": { "type": "string" } },
        "unit": { "type": "string", "description": "The name of a unit the zone moves with; empty: none" },
    });
    match props {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn values(st: &AppState, a: &Args) -> Result<ZoneValues, String> {
    let mut v = ZoneValues {
        name: a.opt_str("name"),
        radius: a.opt_f64("radius")?,
        ..Default::default()
    };
    if a.has("hidden") {
        v.hidden = Some(a.parse("hidden")?);
    }
    if ["east", "north", "lat", "lon"].iter().any(|k| a.has(k)) {
        let (e, n) = position_of(st, a)?;
        (v.east, v.north) = (Some(e), Some(n));
    }
    if a.has("points") {
        if v.east.is_some() || v.radius.is_some() {
            return Err("give points, or a position and radius".to_owned());
        }
        let list: Vec<Map<String, Value>> = a.parse("points")?;
        let points = list
            .iter()
            .map(|p| position_of(st, &Args(p)).map(|(e, n)| [e, n]))
            .collect::<Result<Vec<_>, _>>()?;
        (v.shape, v.points) = (Some(Shape::Quad), Some(points));
    } else if v.radius.is_some() {
        v.shape = Some(Shape::Circle);
    }
    if let Some(c) = a.opt_str("color") {
        let digits = c.trim_start_matches('#');
        let byte = |i: usize| {
            let b = digits.get(2 * i..2 * i + 2)?;
            Some(f64::from(u8::from_str_radix(b, 16).ok()?) / 255.0)
        };
        v.color = match (digits.len(), byte(0), byte(1), byte(2)) {
            (6, Some(r), Some(g), Some(b)) => Some([r, g, b, 0.15]),
            (8, Some(r), Some(g), Some(b)) if byte(3).is_some() => {
                Some([r, g, b, byte(3).unwrap()])
            }
            _ => return Err(format!("`color`: {c} is not #rrggbb or #rrggbbaa")),
        };
    }
    if a.has("properties") {
        let p: Map<String, Value> = a.parse("properties")?;
        let text = |v: Value| match v {
            Value::String(s) => s,
            v => v.to_string(),
        };
        let list = p.into_iter().map(|(key, v)| Property {
            key,
            value: text(v),
        });
        v.properties = Some(list.collect());
    }
    Ok(v)
}

/// The unit to link to, if given: `Some(None)` for none.
fn unit(st: &AppState, a: &Args) -> Result<Option<Option<i64>>, String> {
    if !a.has("unit") {
        return Ok(None);
    }
    let name = a.str("unit")?;
    if name.is_empty() {
        return Ok(Some(None));
    }
    api::with_doc(st, |doc| {
        let mut units = doc.groups().flat_map(|g| &g.group.units);
        let found = units.find(|u| u.name == name);
        let u = found.ok_or_else(|| format!("no unit named {name}"))?;
        Ok(Some(Some(u.unit_id)))
    })
}

fn describe(st: &AppState, z: &ZoneView, full: bool) -> Value {
    let c = z.color.map(|c| (c * 255.0).round() as u8);
    let mut v = json!({
        "name": z.name, "id": z.id, "east": z.east, "north": z.north,
        "color": format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3]),
    });
    match z.shape {
        Shape::Circle => v["radius"] = json!(z.radius),
        Shape::Quad => {
            let at = |p: &[f64; 2]| json!({ "east": p[0], "north": p[1] });
            v["points"] = z.points.iter().map(at).collect();
        }
    }
    if z.hidden {
        v["hidden"] = json!(true);
    }
    if let Some(u) = &z.link_name {
        v["unit"] = json!(u);
    }
    if !z.properties.is_empty() {
        let p = z.properties.iter();
        v["properties"] = Value::Object(p.map(|p| (p.key.clone(), json!(p.value))).collect());
    }
    if !z.triggers.is_empty() {
        v["triggers"] = json!(z.triggers);
    }
    if full {
        if !z.scripts.is_empty() {
            v["scripts"] = json!(z.scripts);
        }
        if let Some((lat, lon)) = lat_lon(st, z.east, z.north) {
            (v["lat"], v["lon"]) = (json!(deg(lat)), json!(deg(lon)));
        }
    }
    v
}

fn find<'a>(d: &'a ZonesView, name: &str) -> Result<&'a ZoneView, String> {
    let found = d.zones.iter().find(|z| z.name == name);
    found.ok_or_else(|| format!("no zone {name} (see list_zones)"))
}

fn outcome(st: &AppState, d: &ZonesView, touched: &[i64]) -> R {
    let zones = d.zones.iter().filter(|z| touched.contains(&z.id));
    Ok(json!({
        "unsaved": d.state.dirty, "undo": d.state.undo,
        "zones": zones.map(|z| describe(st, z, false)).collect::<Vec<_>>(),
    }))
}

pub fn list(st: &AppState, a: &Args) -> R {
    let d = api::mission_zones(st)?;
    if let Some(name) = a.opt_str("name") {
        return Ok(describe(st, find(&d, &name)?, true));
    }
    let all = d.zones.iter().map(|z| describe(st, z, false));
    Ok(json!({ "zones": all.collect::<Vec<_>>() }))
}

pub fn add(st: &AppState, a: &Args) -> R {
    let list: Vec<Map<String, Value>> = a.parse("zones")?;
    let mut ops = Vec::new();
    // The ids new zones get, to link them in the same edit.
    let mut links = Vec::new();
    for (i, z) in list.iter().enumerate() {
        let z = Args(z);
        let fail = |e: String| format!("zone {}: {e}", i + 1);
        links.push(unit(st, &z).map_err(fail)?.flatten());
        let values = values(st, &z).map_err(fail)?;
        ops.push(ZoneOp::Add { values });
    }
    let label = match list.len() {
        0 => return Err("`zones` is empty".to_owned()),
        1 => "New zone".to_owned(),
        n => format!("{n} new zones"),
    };
    let d = api::zones::add_zones(st, label, ops, links)?;
    outcome(st, &d, &d.touched)
}

pub fn update(st: &AppState, a: &Args) -> R {
    let name = a.str("zone")?;
    let d = api::mission_zones(st)?;
    let id = find(&d, &name)?.id;
    let mut values = values(st, a)?;
    // The name it has is not taken.
    values.name = values.name.filter(|n| *n != name);
    let mut ops = vec![ZoneOp::Set { id, values }];
    if let Some(unit) = unit(st, a)? {
        ops.push(ZoneOp::Link { id, unit });
    }
    let d = api::edit_zones(st, format!("Change {name}"), ops)?;
    outcome(st, &d, &[id])
}

pub fn delete(st: &AppState, a: &Args) -> R {
    let names: Vec<String> = a.parse("names")?;
    let d = api::mission_zones(st)?;
    let ops = names
        .iter()
        .map(|n| find(&d, n).map(|z| ZoneOp::Delete { id: z.id }))
        .collect::<Result<Vec<_>, _>>()?;
    let label = match &names[..] {
        [] => return Err("`names` is empty".to_owned()),
        [one] => format!("Delete {one}"),
        all => format!("Delete {} zones", all.len()),
    };
    outcome(st, &api::edit_zones(st, label, ops)?, &[])
}

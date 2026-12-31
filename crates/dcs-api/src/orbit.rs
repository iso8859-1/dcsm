//! The orbit task of a waypoint: circles, a race-track to the next waypoint,
//! or an anchored pattern with its own bearing and size, as the DCS mission
//! editor writes them (`me_action_edit_panel.lua`). Without a duration the
//! group stays in the orbit until its fuel runs low or a script or trigger
//! gives it something else to do.

use dcs_lua::{Table, Value};
use dcs_model::{Category, Waypoint};
use serde::{Deserialize, Serialize};

use crate::options::{renumber, tasks, tasks_mut};

const PATTERNS: &[&str] = &["Circle", "Race-Track", "Anchored"];

/// An orbit, complete: what is not given takes its default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Orbit {
    /// `Circle`, `Race-Track` (to the next waypoint and back) or `Anchored`.
    pub pattern: String,
    /// Metres above sea level; none: the waypoint's.
    pub altitude: Option<f64>,
    /// Metres per second; none: the waypoint's.
    pub speed: Option<f64>,
    /// Seconds until the group flies on; none: no limit.
    pub duration: Option<f64>,
    /// Anchored: bearing of the hot leg in degrees.
    pub hot_leg: Option<f64>,
    /// Anchored: metres.
    pub leg_length: Option<f64>,
    pub width: Option<f64>,
    pub clockwise: Option<bool>,
}

/// An orbit as a waypoint has it.
#[derive(Debug, Clone, Serialize)]
pub struct OrbitView {
    #[serde(flatten)]
    pub orbit: Orbit,
    /// Altitude and speed in effect.
    pub flown_altitude: Option<f64>,
    pub flown_speed: Option<f64>,
    pub enabled: bool,
    /// Has start conditions, or stop conditions other than the duration.
    pub conditional: bool,
}

pub(crate) fn id(t: &Table) -> Option<&str> {
    t.get("id").and_then(Value::as_str)
}

pub(crate) fn table<'a>(t: &'a Table, key: &str) -> Option<&'a Table> {
    t.get(key).and_then(Value::as_table)
}

pub(crate) fn table_mut<'a>(t: &'a mut Table, key: &str) -> Option<&'a mut Table> {
    t.get_mut(key).and_then(Value::as_table_mut)
}

/// The orbit task itself, also inside one with conditions.
fn inner(task: &Table) -> Option<&Table> {
    match id(task)? {
        "Orbit" => Some(task),
        "ControlledTask" => {
            table(table(task, "params")?, "task").filter(|t| id(t) == Some("Orbit"))
        }
        _ => None,
    }
}

pub(crate) fn enabled(task: &Table) -> bool {
    task.get("enabled").and_then(Value::as_bool) != Some(false)
}

/// The entry of the task list that is the waypoint's orbit: the first one
/// that is on, else the first.
pub fn entry(p: &Waypoint) -> Option<usize> {
    let orbits: Vec<(usize, bool)> = tasks(p)?
        .sequence()
        .enumerate()
        .filter_map(|(i, t)| Some((i, t.as_table()?)))
        .filter(|(_, t)| inner(t).is_some())
        .map(|(i, t)| (i, enabled(t)))
        .collect();
    let on = orbits.iter().find(|o| o.1);
    on.or(orbits.first()).map(|o| o.0)
}

pub fn at_waypoint(p: &Waypoint) -> Option<OrbitView> {
    let task = tasks(p)?.sequence().nth(entry(p)?)?.as_table()?;
    let params = table(inner(task)?, "params")?;
    let num = |k: &str| params.get(k).and_then(Value::as_f64);
    let flag = |k: &str| params.get(k).and_then(Value::as_bool);
    let pattern = params.get("pattern").and_then(Value::as_str);
    let pattern = pattern.unwrap_or("Circle").to_owned();
    let anchored = pattern == "Anchored";
    // Without the mark, DCS's editor puts the waypoint's value back.
    let own = |key: &str, mark: &str| num(key).filter(|_| flag(mark) == Some(true));
    let wrap = table(task, "params").filter(|_| id(task) == Some("ControlledTask"));
    let stop = wrap.and_then(|w| table(w, "stopCondition"));
    let filled = |t: &Table| !t.is_empty();
    Some(OrbitView {
        orbit: Orbit {
            altitude: own("altitude", "altitudeEdited"),
            speed: own("speed", "speedEdited"),
            duration: stop.and_then(|s| s.get("duration")?.as_f64()),
            hot_leg: num("hotLegDir")
                .filter(|_| anchored)
                .map(|r| r.to_degrees().rem_euclid(360.0)),
            leg_length: num("legLength").filter(|_| anchored),
            width: num("width").filter(|_| anchored),
            clockwise: flag("clockWise").filter(|_| anchored),
            pattern,
        },
        flown_altitude: num("altitude").or(p.alt),
        flown_speed: num("speed").or(p.speed),
        enabled: enabled(task),
        conditional: wrap.and_then(|w| table(w, "condition")).is_some_and(filled)
            || stop.is_some_and(|s| s.iter().any(|(k, _)| *k != "duration".into())),
    })
}

fn check(o: &Orbit) -> Result<(), String> {
    if !PATTERNS.contains(&o.pattern.as_str()) {
        return Err(format!("the pattern is one of {}", PATTERNS.join(", ")));
    }
    let within = |v: Option<f64>, min: f64, max: f64, what: &str| match v {
        Some(v) if !(min..=max).contains(&v) => {
            Err(format!("{what} must be from {min} to {max}, not {v}"))
        }
        _ => Ok(()),
    };
    within(o.altitude, 0.0, 30_000.0, "the altitude (m)")?;
    within(o.speed, 1.0, 1500.0, "the speed (m/s)")?;
    within(o.duration, 1.0, 604_800.0, "the duration (s)")?;
    within(o.hot_leg, -360.0, 360.0, "the bearing of the hot leg")?;
    // The limits of the DCS editor.
    within(o.leg_length, 0.0, 148_000.0, "the leg length (m)")?;
    within(o.width, 9250.0, 92_500.0, "the width (m)")
}

/// The waypoint's altitude and speed, where the orbit has none of its own.
fn follow(params: &mut Table, alt: Option<f64>, speed: Option<f64>) {
    for (key, mark, v) in [
        ("altitude", "altitudeEdited", alt),
        ("speed", "speedEdited", speed),
    ] {
        if params.get(mark).and_then(Value::as_bool) != Some(true)
            && let Some(v) = v
        {
            params.insert(key, Value::number(v));
        }
    }
}

fn write(params: &mut Table, o: &Orbit, p: (Option<f64>, Option<f64>)) {
    params.insert("pattern", Value::Str(o.pattern.clone()));
    for (key, mark, v) in [
        ("altitude", "altitudeEdited", o.altitude),
        ("speed", "speedEdited", o.speed),
    ] {
        match v {
            Some(v) => {
                params.insert(key, Value::number(v));
                params.insert(mark, Value::Bool(true));
            }
            None => {
                params.remove(mark);
            }
        }
    }
    follow(params, p.0, p.1);
    if o.pattern == "Anchored" {
        let bearing = o.hot_leg.unwrap_or(0.0).rem_euclid(360.0).to_radians();
        params.insert("hotLegDir", Value::number(bearing));
        params.insert("legLength", Value::number(o.leg_length.unwrap_or(92_500.0)));
        params.insert("width", Value::number(o.width.unwrap_or(37_000.0)));
        params.insert("clockWise", Value::Bool(o.clockwise.unwrap_or(false)));
    } else {
        for key in ["hotLegDir", "legLength", "width", "clockWise"] {
            params.remove(key);
        }
    }
}

/// A task with conditions around `task`; its place and marks move outside.
fn wrapped(mut task: Table) -> Table {
    let mut outer = Table::default();
    outer.insert("id", Value::Str("ControlledTask".to_owned()));
    for key in ["number", "auto", "enabled", "name"] {
        if let Some(v) = task.remove(key) {
            outer.insert(key, v);
        }
    }
    let mut params = Table::default();
    params.insert("task", Value::Table(task));
    outer.insert("params", Value::Table(params));
    outer
}

fn set_duration(task: &mut Table, duration: Option<f64>) {
    if id(task) != Some("ControlledTask") {
        if duration.is_none() {
            return;
        }
        *task = wrapped(std::mem::take(task));
    }
    let Some(params) = table_mut(task, "params") else {
        return;
    };
    if let Some(d) = duration {
        if table(params, "stopCondition").is_none() {
            params.insert("stopCondition", Value::Table(Table::default()));
        }
        if let Some(stop) = table_mut(params, "stopCondition") {
            stop.insert("duration", Value::number(d));
        }
        return;
    }
    if let Some(stop) = table_mut(params, "stopCondition") {
        stop.remove("duration");
        if stop.is_empty() {
            params.remove("stopCondition");
        }
    }
    // Nothing left to control: the plain task again.
    let bare = ["condition", "stopCondition"]
        .iter()
        .all(|k| table(params, k).is_none_or(Table::is_empty));
    if bare && let Some(Value::Table(mut plain)) = params.remove("task") {
        for key in ["number", "auto", "enabled", "name"] {
            if let Some(v) = task.remove(key) {
                plain.insert(key, v);
            }
        }
        *task = plain;
    }
}

/// Sets the waypoint's orbit, or removes it. `last`: no waypoint follows.
pub fn set(
    category: Category,
    p: &mut Waypoint,
    orbit: Option<&Orbit>,
    last: bool,
) -> Result<(), String> {
    if !matches!(category, Category::Plane | Category::Helicopter) {
        return Err("only aircraft can orbit".to_owned());
    }
    let at = entry(p);
    let Some(orbit) = orbit else {
        let at = at.ok_or("there is no orbit at this waypoint")?;
        let list = tasks_mut(p)?;
        let mut all: Vec<Value> = list.sequence().cloned().collect();
        all.remove(at);
        *list = renumber(all);
        return Ok(());
    };
    check(orbit)?;
    if orbit.pattern == "Race-Track" && last {
        return Err(
            "a race-track runs to the next waypoint, and there is none: add one, or choose \
             Circle or Anchored"
                .to_owned(),
        );
    }
    let own = (p.alt, p.speed);
    let list = tasks_mut(p)?;
    if let Some(at) = at {
        let task = list
            .get_mut(at as i64 + 1)
            .and_then(Value::as_table_mut)
            .ok_or("no such entry")?;
        let plain = if id(task) == Some("ControlledTask") {
            table_mut(task, "params").and_then(|t| table_mut(t, "task"))
        } else {
            Some(&mut *task)
        }
        .ok_or("the orbit has an unusual form: change it in the DCS editor")?;
        if table(plain, "params").is_none() {
            plain.insert("params", Value::Table(Table::default()));
        }
        if let Some(params) = table_mut(plain, "params") {
            write(params, orbit, own);
        }
        set_duration(task, orbit.duration);
        return Ok(());
    }
    let mut params = Table::default();
    write(&mut params, orbit, own);
    let mut task = Table::default();
    task.insert("id", Value::Str("Orbit".to_owned()));
    task.insert("number", Value::Int(0));
    task.insert("auto", Value::Bool(false));
    task.insert("enabled", Value::Bool(true));
    task.insert("params", Value::Table(params));
    set_duration(&mut task, orbit.duration);
    // Last: what comes after an orbit waits for its end.
    let mut all: Vec<Value> = list.sequence().cloned().collect();
    all.push(Value::Table(task));
    *list = renumber(all);
    Ok(())
}

/// After a change of the waypoint's altitude or speed: its orbits without
/// their own take the new one.
pub fn follow_waypoint(p: &mut Waypoint) {
    if entry(p).is_none() {
        return;
    }
    let own = (p.alt, p.speed);
    let Ok(list) = tasks_mut(p) else {
        return;
    };
    for (_, task) in list.iter_mut() {
        let Some(task) = task.as_table_mut() else {
            continue;
        };
        if inner(task).is_none() {
            continue;
        }
        let plain = if id(task) == Some("ControlledTask") {
            table_mut(task, "params").and_then(|t| table_mut(t, "task"))
        } else {
            Some(task)
        };
        if let Some(params) = plain.and_then(|t| table_mut(t, "params")) {
            follow(params, own.0, own.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waypoint(tasks: &str) -> Waypoint {
        let src = format!(
            r#"{{ x = 0, y = 0, alt = 6000, speed = 200,
                 task = {{ id = "ComboTask", params = {{ tasks = {{ {tasks} }} }} }} }}"#
        );
        let v = dcs_lua::parse_value(&src).unwrap();
        Waypoint::from_table(v.as_table().unwrap().clone()).unwrap()
    }

    fn orbit(pattern: &str) -> Orbit {
        Orbit {
            pattern: pattern.to_owned(),
            altitude: None,
            speed: None,
            duration: None,
            hot_leg: None,
            leg_length: None,
            width: None,
            clockwise: None,
        }
    }

    fn lua(p: &Waypoint) -> Value {
        Value::Table(tasks(p).unwrap().clone())
    }

    fn same(p: &Waypoint, tasks: &str) {
        let want = dcs_lua::parse_value(&format!("{{ {tasks} }}")).unwrap();
        let got = lua(p);
        assert!(got.semantic_eq(&want), "{}", dcs_lua::write_value(&got));
    }

    const PLANE: Category = Category::Plane;

    #[test]
    fn adds_changes_and_removes() {
        let awacs = r#"{ number = 1, auto = true, enabled = true, id = "AWACS", params = {} },"#;
        let mut p = waypoint(awacs);
        assert!(at_waypoint(&p).is_none());
        assert!(set(Category::Vehicle, &mut p, Some(&orbit("Circle")), false).is_err());
        assert!(set(PLANE, &mut p, Some(&orbit("Race-Track")), true).is_err());
        assert!(set(PLANE, &mut p, Some(&orbit("Square")), false).is_err());
        assert!(set(PLANE, &mut p, None, false).is_err());

        set(PLANE, &mut p, Some(&orbit("Race-Track")), false).unwrap();
        same(
            &p,
            &format!(
                r#"{awacs} {{ number = 2, auto = false, enabled = true, id = "Orbit",
                    params = {{ pattern = "Race-Track", altitude = 6000, speed = 200 }} }}"#
            ),
        );
        // The waypoint's altitude counts until the orbit has its own.
        p.alt = Some(7000.0);
        follow_waypoint(&mut p);
        let v = at_waypoint(&p).unwrap();
        assert_eq!((v.orbit.altitude, v.flown_altitude), (None, Some(7000.0)));

        let mut o = orbit("Anchored");
        o.altitude = Some(5000.0);
        o.hot_leg = Some(90.0);
        o.duration = Some(1800.0);
        set(PLANE, &mut p, Some(&o), true).unwrap();
        p.alt = Some(8000.0);
        follow_waypoint(&mut p);
        same(
            &p,
            &format!(
                r#"{awacs} {{ number = 2, auto = false, enabled = true, id = "ControlledTask",
                    params = {{ stopCondition = {{ duration = 1800 }},
                      task = {{ id = "Orbit", params = {{ pattern = "Anchored", altitude = 5000,
                        altitudeEdited = true, speed = 200, hotLegDir = {}, legLength = 92500,
                        width = 37000, clockWise = false }} }} }} }}"#,
                90f64.to_radians()
            ),
        );
        let v = at_waypoint(&p).unwrap();
        assert!(!v.conditional && v.enabled);
        assert!((v.orbit.hot_leg.unwrap() - 90.0).abs() < 1e-9);
        assert_eq!(v.orbit.duration, Some(1800.0));

        // Back to a plain circle.
        set(PLANE, &mut p, Some(&orbit("Circle")), true).unwrap();
        same(
            &p,
            &format!(
                r#"{awacs} {{ number = 2, auto = false, enabled = true, id = "Orbit",
                    params = {{ pattern = "Circle", altitude = 8000, speed = 200 }} }}"#
            ),
        );
        set(PLANE, &mut p, None, false).unwrap();
        same(&p, awacs);
    }

    #[test]
    fn keeps_other_conditions() {
        let mut p = waypoint(
            r#"{ number = 1, auto = false, enabled = true, id = "ControlledTask", params = {
                 task = { id = "Orbit", params = { pattern = "Circle", altitude = 3000,
                   altitudeEdited = true, speed = 150, speedEdited = true } },
                 stopCondition = { duration = 60, userFlag = "5" } } }"#,
        );
        let v = at_waypoint(&p).unwrap();
        assert!(v.conditional);
        let mut o = v.orbit;
        o.duration = None;
        set(PLANE, &mut p, Some(&o), true).unwrap();
        same(
            &p,
            r#"{ number = 1, auto = false, enabled = true, id = "ControlledTask", params = {
                 task = { id = "Orbit", params = { pattern = "Circle", altitude = 3000,
                   altitudeEdited = true, speed = 150, speedEdited = true } },
                 stopCondition = { userFlag = "5" } } }"#,
        );
        o.width = Some(1.0);
        assert!(set(PLANE, &mut p, Some(&o), true).is_err());
    }
}

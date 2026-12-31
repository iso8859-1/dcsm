//! Waypoint options: how a group behaves from a waypoint on (rules of
//! engagement, reaction to threat, alarm state, ...), plus the switches
//! invisible, immortal and unlimited fuel.
//!
//! DCS keeps them in the waypoint's task list (`ComboTask`), as
//! `WrappedAction`s. Names, numbers, choices, limits and defaults are those
//! of the DCS mission editor (`MissionEditor/modules/me_action_db.lua`);
//! formation numbers (index * 65536 + side * 256 + variant) are the ones the
//! scripting documentation lists.

use dcs_lua::{Table, Value};
use dcs_model::{Category, Waypoint};
use serde::{Deserialize, Serialize};

/// The value of an option, as DCS stores it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl OptionValue {
    fn from_lua(v: &Value) -> Option<OptionValue> {
        match v {
            Value::Bool(b) => Some(OptionValue::Bool(*b)),
            Value::Str(s) => Some(OptionValue::Text(s.clone())),
            v => v.as_f64().map(OptionValue::Number),
        }
    }

    fn to_lua(&self) -> Value {
        match self {
            OptionValue::Bool(b) => Value::Bool(*b),
            OptionValue::Number(n) => Value::number(*n),
            OptionValue::Text(s) => Value::Str(s.clone()),
        }
    }
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Choice {
    pub value: OptionValue,
    pub label: &'static str,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    /// On or off.
    Flag,
    Choice {
        choices: Vec<Choice>,
    },
    Number {
        min: f64,
        max: f64,
        /// `s`, `m` (metres), `%` or nothing.
        unit: &'static str,
        /// `false` is a value too: DCS's "off".
        can_be_off: bool,
    },
}

/// An option a group can have.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct OptionInfo {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    #[serde(flatten)]
    pub kind: Kind,
    /// What the DCS editor starts with when the option is added.
    pub default: OptionValue,
}

/// An option set at a waypoint.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct WaypointOption {
    /// Position in the waypoint's task list, from 0.
    pub entry: usize,
    pub key: &'static str,
    pub label: &'static str,
    /// None if the entry has no value.
    pub value: Option<OptionValue>,
    /// The value in words.
    pub text: String,
    /// DCS added it by itself for the group's main task.
    pub auto: bool,
    pub enabled: bool,
    /// Has start or stop conditions (set in the DCS mission editor).
    pub conditional: bool,
}

/// How DCS identifies an option: `Option` with a number, or a command.
#[derive(Clone, Copy, PartialEq)]
enum Id {
    Option(i64),
    Command(&'static str),
}

const AIR: &[Category] = &[Category::Plane, Category::Helicopter];
const PLANE: &[Category] = &[Category::Plane];
const HELICOPTER: &[Category] = &[Category::Helicopter];
const VEHICLE: &[Category] = &[Category::Vehicle];
const SURFACE: &[Category] = &[Category::Vehicle, Category::Ship];
const ALL: &[Category] = &[
    Category::Plane,
    Category::Helicopter,
    Category::Vehicle,
    Category::Ship,
];

const FORMATION: &str = "FORMATION";

/// Key, DCS id, categories, label, description.
type Row = (
    &'static str,
    Id,
    &'static [Category],
    &'static str,
    &'static str,
);

#[rustfmt::skip]
const OPTIONS: &[Row] = &[
    ("ROE", Id::Option(0), ALL, "ROE", "Rules of engagement."),
    ("ALARM_STATE", Id::Option(9), SURFACE, "Alarm state", "Readiness of air defences: green keeps radars off and launchers stowed, red is ready to fire."),
    ("REACTION_ON_THREAT", Id::Option(1), AIR, "Reaction to threat", "What the group may do when threatened."),
    ("RADAR_USING", Id::Option(3), AIR, "Radar use", "When the group may use its radar."),
    ("ECM_USING", Id::Option(13), PLANE, "ECM use", "When the group may use its jammers."),
    ("FLARE_USING", Id::Option(4), AIR, "Flare use", "When the group may use flares."),
    (FORMATION, Id::Option(5), AIR, "Formation", "The formation the group flies."),
    ("MISSILE_ATTACK", Id::Option(18), PLANE, "AA missile range", "When to launch the first missile beyond visual range."),
    ("RTB_ON_BINGO", Id::Option(6), AIR, "RTB on bingo fuel", "Return to base when low on fuel."),
    ("RTB_ON_OUT_OF_AMMO", Id::Option(10), AIR, "RTB on out of ammo", "Return to base when this kind of weapon is used up."),
    ("PROHIBIT_AA", Id::Option(14), PLANE, "Restrict air-to-air attack", "No air-to-air attacks."),
    ("PROHIBIT_AG", Id::Option(17), PLANE, "Restrict air-to-ground attack", "No air-to-ground attacks."),
    ("PROHIBIT_JETT", Id::Option(15), PLANE, "Restrict jettison", "Do not jettison external stores."),
    ("PROHIBIT_AB", Id::Option(16), PLANE, "Restrict afterburner", "No afterburner en route."),
    ("JETT_TANKS_IF_EMPTY", Id::Option(25), AIR, "Jettison empty tanks", "Wingmen may drop empty fuel tanks."),
    ("FORCED_ATTACK", Id::Option(26), PLANE, "Override attack avoidance", "The AI does not avoid combat by its own decision."),
    ("SILENCE", Id::Option(7), AIR, "Silence", "No radio reports of events."),
    ("PROHIBIT_WP_PASS_REPORT", Id::Option(19), AIR, "No waypoint reports", "No radio report when passing a waypoint."),
    ("RADIO_USAGE_CONTACT", Id::Option(21), AIR, "Radio: contact", "Targets reported on contact."),
    ("RADIO_USAGE_ENGAGE", Id::Option(22), AIR, "Radio: engage", "Targets reported when engaging."),
    ("RADIO_USAGE_KILL", Id::Option(23), AIR, "Radio: kill", "Targets reported when killed."),
    ("ALLOW_FORMATION_SIDE_SWAP", Id::Option(35), PLANE, "Allow formation side swap", "Wingmen may change sides when the leader turns."),
    ("LANDING_OPTIONS", Id::Option(36), PLANE, "Landing", "How the group lands."),
    ("ALLOW_LINE_UP_RW", Id::Option(37), PLANE, "Line up on runway", "Line up on the runway after taxiing, before take-off."),
    ("DISENGAGE_AND_RTB", Id::Option(38), PLANE, "Disengage after losses", "Disengage and return to base after losing this many aircraft."),
    ("PREFER_VERTICAL", Id::Option(32), HELICOPTER, "Prefer vertical take-off/landing", "Take off and land vertically if possible."),
    ("DISPERSE_ON_ATTACK", Id::Option(8), VEHICLE, "Disperse under fire", "Disperse when attacked from the air, for this long; off: stay."),
    ("ENGAGE_AIR_WEAPONS", Id::Option(20), SURFACE, "Engage air weapons", "Shoot at missiles and bombs."),
    ("AIRCRAFT_INTERCEPT_RANGE", Id::Option(24), SURFACE, "Interception range", "Share of the weapons' range at which aircraft are engaged."),
    ("RESTRICT_TARGET", Id::Option(28), VEHICLE, "Restrict targets", "Which targets are engaged."),
    ("ALT_RESTRICTION_MIN", Id::Option(27), VEHICLE, "AAA minimum altitude", "Only for groups with anti-aircraft artillery (flak)."),
    ("ALT_RESTRICTION_MAX", Id::Option(29), VEHICLE, "AAA maximum altitude", "Only for groups with anti-aircraft artillery (flak)."),
    ("EVASION_OF_ARM", Id::Option(31), VEHICLE, "Evade anti-radiation missiles", "Only for groups with air defence units."),
    ("COLUMN_INTERVAL", Id::Option(30), VEHICLE, "Formation interval", "Distance between the vehicles."),
    ("INVISIBLE", Id::Command("SetInvisible"), ALL, "Invisible", "The AI does not see the group."),
    ("IMMORTAL", Id::Command("SetImmortal"), ALL, "Immortal", "The group cannot be destroyed."),
    ("UNLIMITED_FUEL", Id::Command("SetUnlimitedFuel"), AIR, "Unlimited fuel", "DCS wants this first in the waypoint's list."),
];

fn choices(list: &[(f64, &'static str)], default: f64) -> (Kind, OptionValue) {
    let choices = list
        .iter()
        .map(|&(value, label)| Choice {
            value: OptionValue::Number(value),
            label,
        })
        .collect();
    (Kind::Choice { choices }, OptionValue::Number(default))
}

fn number(
    min: f64,
    max: f64,
    unit: &'static str,
    can_be_off: bool,
    default: f64,
) -> (Kind, OptionValue) {
    let kind = Kind::Number {
        min,
        max,
        unit,
        can_be_off,
    };
    (kind, OptionValue::Number(default))
}

/// Values and default of an option.
fn kind_of(key: &str, category: Category) -> (Kind, OptionValue) {
    let air = AIR.contains(&category);
    match key {
        "ROE" if air => choices(
            &[
                (0.0, "Weapon free"),
                (1.0, "Priority designated"),
                (2.0, "Only designated"),
                (3.0, "Return fire"),
                (4.0, "Weapon hold"),
            ],
            2.0,
        ),
        "ROE" => choices(
            &[
                (0.0, "Weapon free"),
                (3.0, "Return fire"),
                (4.0, "Weapon hold"),
            ],
            0.0,
        ),
        "ALARM_STATE" => choices(&[(0.0, "Auto"), (1.0, "Green"), (2.0, "Red")], 0.0),
        "REACTION_ON_THREAT" => choices(
            &[
                (0.0, "No reaction"),
                (1.0, "Passive defence"),
                (2.0, "Evade fire"),
                (3.0, "Bypass and escape (N/A)"),
                (4.0, "Allow abort mission"),
                (5.0, "Horizontal AAA fire evade"),
            ],
            4.0,
        ),
        "RADAR_USING" => choices(
            &[
                (0.0, "Never"),
                (1.0, "For attack only"),
                (2.0, "For search if required"),
                (3.0, "For continuous search"),
            ],
            2.0,
        ),
        "ECM_USING" => choices(
            &[
                (0.0, "Never"),
                (1.0, "Only if locked by radar"),
                (2.0, "If detected or locked by radar"),
                (3.0, "Always"),
            ],
            1.0,
        ),
        "FLARE_USING" => choices(
            &[
                (0.0, "Never"),
                (1.0, "Against fired missile"),
                (2.0, "When flying in SAM range"),
                (3.0, "When flying near enemies (N/A)"),
            ],
            2.0,
        ),
        FORMATION if category == Category::Helicopter => choices(
            &[
                (524288.0, "Wedge"),
                (589825.0, "Echelon right, 70 m"),
                (589826.0, "Echelon right, 300 m"),
                (589827.0, "Echelon right, 600 m"),
                (590081.0, "Echelon left, 70 m"),
                (590082.0, "Echelon left, 300 m"),
                (590083.0, "Echelon left, 600 m"),
                (655361.0, "Front right, 300 m"),
                (655362.0, "Front right, 600 m"),
                (655617.0, "Front left, 300 m"),
                (655618.0, "Front left, 600 m"),
                (720896.0, "Column"),
            ],
            524288.0,
        ),
        FORMATION => choices(
            &[
                (65537.0, "Line abreast, close"),
                (65538.0, "Line abreast, open"),
                (65539.0, "Line abreast, group close"),
                (131073.0, "Trail, close"),
                (131074.0, "Trail, open"),
                (131075.0, "Trail, group close"),
                (196609.0, "Wedge, close"),
                (196610.0, "Wedge, open"),
                (196611.0, "Wedge, group close"),
                (262145.0, "Echelon right, close"),
                (262146.0, "Echelon right, open"),
                (262147.0, "Echelon right, group close"),
                (327681.0, "Echelon left, close"),
                (327682.0, "Echelon left, open"),
                (327683.0, "Echelon left, group close"),
                (393217.0, "Finger four, close"),
                (393218.0, "Finger four, open"),
                (393219.0, "Finger four, group close"),
                (458753.0, "Spread four, close"),
                (458754.0, "Spread four, open"),
                (458755.0, "Spread four, group close"),
                (786433.0, "Bomber element, close"),
                (786434.0, "Bomber element, open"),
                (786435.0, "Bomber element, group close"),
                (851968.0, "Bomber element, height separation"),
                (917505.0, "Fighter vic, close"),
                (917506.0, "Fighter vic, open"),
            ],
            393218.0,
        ),
        "MISSILE_ATTACK" => choices(
            &[
                (0.0, "Maximum range"),
                (1.0, "No escape zone"),
                (2.0, "Halfway between maximum range and no escape zone"),
                (3.0, "By target threat estimate"),
                (4.0, "Random between maximum range and no escape zone"),
            ],
            3.0,
        ),
        "RTB_ON_BINGO" => (
            Kind::Choice {
                choices: vec![
                    Choice {
                        value: OptionValue::Bool(false),
                        label: "No",
                    },
                    Choice {
                        value: OptionValue::Bool(true),
                        label: "Refuel in the air or RTB",
                    },
                    Choice {
                        value: OptionValue::Number(2.0),
                        label: "RTB, no air refuelling",
                    },
                ],
            },
            OptionValue::Bool(true),
        ),
        "RTB_ON_OUT_OF_AMMO" => choices(
            &[
                (0.0, "No weapon (never)"),
                (4294967295.0, "All"),
                (805339120.0, "Unguided"),
                (805306368.0, "Cannons"),
                (30720.0, "Rockets"),
                (2048.0, "Light rockets"),
                (16384.0, "Heavy rockets"),
                (2032.0, "Bombs"),
                (240.0, "Iron bombs"),
                (768.0, "Cluster bombs"),
                (1024.0, "Candle bombs"),
                (4294967296.0, "Torpedoes"),
                (268402702.0, "Guided"),
                (14.0, "Guided bombs"),
                (268402688.0, "Missiles"),
                (4161536.0, "ASM"),
                (131072.0, "ATGM"),
                (1835008.0, "Standard ASM"),
                (32768.0, "Anti-radiation missiles"),
                (65536.0, "Anti-ship missiles"),
                (2097152.0, "Cruise missiles"),
                (264241152.0, "AAM"),
                (4194304.0, "Short-range AAM"),
                (8388608.0, "Medium-range AAM"),
                (16777216.0, "Long-range AAM"),
            ],
            0.0,
        ),
        "LANDING_OPTIONS" => choices(
            &[
                (0.0, "Straight in"),
                (1.0, "Force pair landing"),
                (2.0, "Restrict pair landing"),
                (3.0, "Overhead break"),
            ],
            0.0,
        ),
        "RESTRICT_TARGET" => choices(
            &[
                (0.0, "Engage all"),
                (1.0, "Air units only"),
                (2.0, "Ground units only"),
            ],
            0.0,
        ),
        "RADIO_USAGE_CONTACT" | "RADIO_USAGE_ENGAGE" | "RADIO_USAGE_KILL" => {
            let choice = |value: &str, label| Choice {
                value: OptionValue::Text(value.to_owned()),
                label,
            };
            let choices = vec![
                choice("none;", "Nothing"),
                choice("All;", "All targets"),
                choice("Air Defence;", "Air defences only"),
            ];
            (
                Kind::Choice { choices },
                OptionValue::Text("none;".to_owned()),
            )
        }
        "DISENGAGE_AND_RTB" => number(1.0, 3.0, "", false, 1.0),
        "DISPERSE_ON_ATTACK" => number(0.0, 1_000_000.0, "s", true, 600.0),
        "AIRCRAFT_INTERCEPT_RANGE" => number(0.0, 100.0, "%", false, 100.0),
        "ALT_RESTRICTION_MIN" => number(0.0, 1_000_000.0, "m", true, 200.0),
        "ALT_RESTRICTION_MAX" => number(0.0, 1_000_000.0, "m", true, 3500.0),
        "COLUMN_INTERVAL" => number(0.0, 100.0, "m", false, 0.0),
        // Adding a switch is for turning it on.
        _ => (Kind::Flag, OptionValue::Bool(true)),
    }
}

fn info(row: &Row, category: Category) -> OptionInfo {
    let &(key, _, _, label, description) = row;
    let (kind, default) = kind_of(key, category);
    OptionInfo {
        key,
        label,
        description,
        kind,
        default,
    }
}

/// The options groups of a category can have.
pub fn available(category: Category) -> Vec<OptionInfo> {
    OPTIONS
        .iter()
        .filter(|r| r.2.contains(&category))
        .map(|r| info(r, category))
        .collect()
}

/// The action inside a task (`WrappedAction`, also with conditions around
/// it: `ControlledTask`), and whether it has conditions.
fn action(task: &Table) -> Option<(&Table, bool)> {
    let params = task.get("params")?.as_table()?;
    match task.get("id")?.as_str()? {
        "WrappedAction" => Some((params.get("action")?.as_table()?, false)),
        "ControlledTask" => {
            let (a, _) = action(params.get("task")?.as_table()?)?;
            Some((a, true))
        }
        _ => None,
    }
}

fn action_params_mut(task: &mut Table) -> Option<&mut Table> {
    let inner = match task.get("id")?.as_str()? {
        "WrappedAction" => "action",
        "ControlledTask" => "task",
        _ => return None,
    };
    let params = task.get_mut("params")?.as_table_mut()?;
    let t = params.get_mut(inner)?.as_table_mut()?;
    if inner == "task" {
        action_params_mut(t)
    } else {
        t.get_mut("params")?.as_table_mut()
    }
}

/// The option a task sets, and whether it has conditions.
fn option_of(task: &Table) -> Option<(&'static Row, &Table, bool)> {
    let (a, conditional) = action(task)?;
    let params = a.get("params")?.as_table()?;
    let id = a.get("id")?.as_str()?;
    let row = OPTIONS.iter().find(|r| match r.1 {
        Id::Option(n) => id == "Option" && params.get("name").and_then(Value::as_i64) == Some(n),
        Id::Command(c) => id == c,
    })?;
    Some((row, params, conditional))
}

/// The name of any other task, e.g. `Orbit`.
fn task_name(task: &Table) -> String {
    let id = |t: &Table| t.get("id").and_then(Value::as_str).map(str::to_owned);
    if let Some((a, _)) = action(task) {
        let n = a
            .get("params")
            .and_then(Value::as_table)
            .and_then(|p| p.get("name"))
            .and_then(Value::as_i64);
        return match (id(a), n) {
            (Some(i), Some(n)) if i == "Option" => format!("Option {n}"),
            (i, _) => i.unwrap_or_else(|| "?".to_owned()),
        };
    }
    let inner = task
        .get("params")
        .and_then(Value::as_table)
        .and_then(|p| p.get("task"))
        .and_then(Value::as_table);
    match (id(task), inner) {
        (Some(i), Some(t)) if i == "ControlledTask" => task_name(t),
        (i, _) => i.unwrap_or_else(|| "?".to_owned()),
    }
}

fn describe(info: &OptionInfo, value: Option<&OptionValue>) -> String {
    match (&info.kind, value) {
        (Kind::Choice { choices }, Some(v)) => {
            if let Some(c) = choices.iter().find(|c| c.value == *v) {
                return c.label.to_owned();
            }
        }
        (Kind::Number { unit, .. }, Some(OptionValue::Number(n))) => {
            return format!("{n} {unit}").trim_end().to_owned();
        }
        _ => {}
    }
    match value {
        None | Some(OptionValue::Bool(false)) => "off".to_owned(),
        Some(OptionValue::Bool(true)) => "on".to_owned(),
        Some(OptionValue::Number(n)) => n.to_string(),
        Some(OptionValue::Text(t)) => t.trim_end_matches(';').replace(';', ", "),
    }
}

pub(crate) fn tasks(p: &Waypoint) -> Option<&Table> {
    p.extra
        .get("task")?
        .as_table()?
        .get("params")?
        .as_table()?
        .get("tasks")?
        .as_table()
}

/// The options set at a waypoint, and the names of its other tasks (without
/// its orbit and attacks, see [`crate::orbit`] and [`crate::attack`]).
pub fn at_waypoint(category: Category, p: &Waypoint) -> (Vec<WaypointOption>, Vec<String>) {
    let mut options = Vec::new();
    let mut others = Vec::new();
    let orbit = crate::orbit::entry(p);
    let list = tasks(p).into_iter().flat_map(Table::sequence);
    for (entry, task) in list.enumerate() {
        let Some(task) = task.as_table() else {
            continue;
        };
        let Some((row, params, conditional)) = option_of(task) else {
            if orbit != Some(entry) && !crate::attack::is_attack(task) {
                others.push(task_name(task));
            }
            continue;
        };
        let value = params.get("value").and_then(OptionValue::from_lua);
        let flag = |k: &str| task.get(k).and_then(Value::as_bool);
        options.push(WaypointOption {
            entry,
            key: row.0,
            label: row.3,
            text: describe(&info(row, category), value.as_ref()),
            value,
            auto: flag("auto").unwrap_or(false),
            enabled: flag("enabled").unwrap_or(true),
            conditional,
        });
    }
    (options, others)
}

/// An empty task list, as the DCS editor writes it.
pub fn empty_combo_task() -> Value {
    let mut params = Table::default();
    params.insert("tasks", Value::Table(Table::default()));
    let mut combo = Table::default();
    combo.insert("id", Value::Str("ComboTask".to_owned()));
    combo.insert("params", Value::Table(params));
    Value::Table(combo)
}

pub(crate) fn tasks_mut(p: &mut Waypoint) -> Result<&mut Table, String> {
    if p.extra.get("task").is_none() {
        p.extra.insert("task", empty_combo_task());
    }
    p.extra
        .get_mut("task")
        .and_then(Value::as_table_mut)
        .filter(|t| t.get("id").and_then(Value::as_str) == Some("ComboTask"))
        .and_then(|t| t.get_mut("params"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("tasks"))
        .and_then(Value::as_table_mut)
        .filter(|t| t.is_sequence())
        .ok_or_else(|| "its task list has an unusual form: change it in the DCS editor".to_owned())
}

/// Writes the list back, numbered 1, 2, ... as DCS does.
pub(crate) fn renumber(list: Vec<Value>) -> Table {
    Table::from_sequence(list.into_iter().enumerate().map(|(i, mut t)| {
        if let Some(t) = t.as_table_mut()
            && t.get("number").is_some()
        {
            t.insert("number", Value::Int(i as i64 + 1));
        }
        t
    }))
}

/// Tasks that do not hold up the ones after them. Any other task (orbit,
/// attack, ...) runs until it is done; options after it apply only then.
fn passes(task: &Value) -> bool {
    const ENROUTE: &[&str] = &[
        "EngageTargets",
        "EngageTargetsInZone",
        "EngageGroup",
        "EngageUnit",
        "AWACS",
        "EWR",
        "FAC",
        "FAC_EngageGroup",
        "Tanker",
    ];
    let Some(t) = task.as_table() else {
        return true;
    };
    action(t).is_some() || ENROUTE.contains(&task_name(t).as_str())
}

/// The entry to change: the given one, or the one in effect (the last one
/// that is enabled and has no conditions).
fn find(list: &Table, key: &str, entry: Option<usize>) -> Result<Option<usize>, String> {
    let key_of = |t: &Value| t.as_table().and_then(option_of).map(|(r, _, c)| (r.0, c));
    if let Some(i) = entry {
        return match list.sequence().nth(i).and_then(key_of) {
            Some((k, _)) if k == key => Ok(Some(i)),
            _ => Err(format!("entry {i} does not set {key}")),
        };
    }
    let enabled = |t: &Value| {
        let e = t.as_table().and_then(|t| t.get("enabled"));
        e.and_then(Value::as_bool) != Some(false)
    };
    Ok(list
        .sequence()
        .enumerate()
        .filter(|(_, t)| enabled(t) && key_of(t) == Some((key, false)))
        .map(|(i, _)| i)
        .last())
}

fn row_for(category: Category, key: &str) -> Result<&'static Row, String> {
    let fits = |r: &&Row| r.2.contains(&category);
    OPTIONS
        .iter()
        .filter(fits)
        .find(|r| r.0 == key)
        .ok_or_else(|| {
            let keys: Vec<&str> = OPTIONS.iter().filter(fits).map(|r| r.0).collect();
            format!(
                "a {} group has no option {key}; it has: {}",
                category.key(),
                keys.join(", ")
            )
        })
}

fn check(info: &OptionInfo, value: &OptionValue) -> Result<(), String> {
    let key = info.key;
    match &info.kind {
        Kind::Flag => match value {
            OptionValue::Bool(_) => Ok(()),
            _ => Err(format!("{key} is true or false")),
        },
        Kind::Choice { choices } => {
            if choices.iter().any(|c| c.value == *value) {
                return Ok(());
            }
            let list: Vec<String> = choices
                .iter()
                .map(|c| {
                    let v = serde_json::to_string(&c.value.to_json()).unwrap_or_default();
                    format!("{v} ({})", c.label)
                })
                .collect();
            Err(format!("{key} is one of {}", list.join(", ")))
        }
        Kind::Number {
            min,
            max,
            can_be_off,
            ..
        } => match value {
            OptionValue::Number(n) if (*min..=*max).contains(n) => Ok(()),
            OptionValue::Bool(false) if *can_be_off => Ok(()),
            _ => Err(format!(
                "{key} is a number from {min} to {max}{}",
                if *can_be_off { ", or false (off)" } else { "" }
            )),
        },
    }
}

impl OptionValue {
    /// As JSON, whole numbers without a fraction.
    fn to_json(&self) -> serde_json::Value {
        match self {
            OptionValue::Number(n) if n.fract() == 0.0 => (*n as i64).into(),
            v => serde_json::json!(v),
        }
    }
}

/// The unit classes of DCS's target type tree. The DCS editor lists the ones
/// not chosen in `noTargetTypes`.
const TARGET_TYPES: &[&str] = &[
    "Fighters",
    "Multirole fighters",
    "Bombers",
    "Helicopters",
    "UAVs",
    "Infantry",
    "Fortifications",
    "Tanks",
    "IFV",
    "APC",
    "Artillery",
    "Unarmed vehicles",
    "AAA",
    "SR SAM",
    "MR SAM",
    "LR SAM",
    "Aircraft Carriers",
    "Cruisers",
    "Destroyers",
    "Frigates",
    "Corvettes",
    "Light armed ships",
    "Unarmed ships",
    "Submarines",
    "Cruise missiles",
    "Antiship Missiles",
    "AA Missiles",
    "AG Missiles",
    "SA Missiles",
];
const AIR_DEFENCE: &[&str] = &["AAA", "SR SAM", "MR SAM", "LR SAM"];

fn write_value(key: &str, params: &mut Table, value: &OptionValue) {
    match value {
        // A number option that is off has no value.
        OptionValue::Bool(false) if key_is_number(key) => {
            params.remove("value");
        }
        v => {
            params.insert("value", v.to_lua());
        }
    }
    if key == FORMATION {
        // Older missions repeat the value here, and DCS prefers these.
        params.remove("formationIndex");
        params.remove("variantIndex");
    }
    if let OptionValue::Text(v) = value {
        let list = |l: Vec<&str>| {
            let l = l.into_iter().map(|s| Value::Str(s.to_owned()));
            Value::Table(Table::from_sequence(l))
        };
        let (yes, no) = match v.as_str() {
            "All;" => (vec!["All"], vec![]),
            "Air Defence;" => (
                vec!["Air Defence"],
                TARGET_TYPES
                    .iter()
                    .copied()
                    .filter(|t| !AIR_DEFENCE.contains(t))
                    .collect(),
            ),
            _ => (vec![], TARGET_TYPES.to_vec()),
        };
        params.insert("targetTypes", list(yes));
        params.insert("noTargetTypes", list(no));
    }
}

fn key_is_number(key: &str) -> bool {
    // The kind of a number option is the same for all categories.
    matches!(kind_of(key, Category::Vehicle).0, Kind::Number { .. })
}

/// Sets an option at a waypoint: changes `entry`, else the entry in effect,
/// else adds one (before any task that would hold it up).
pub fn set(
    category: Category,
    p: &mut Waypoint,
    key: &str,
    value: &OptionValue,
    entry: Option<usize>,
) -> Result<(), String> {
    let row = row_for(category, key)?;
    check(&info(row, category), value)?;
    let list = tasks_mut(p)?;
    if let Some(i) = find(list, key, entry)? {
        let task = list
            .get_mut(i as i64 + 1)
            .and_then(Value::as_table_mut)
            .ok_or("no such entry")?;
        let params = action_params_mut(task).ok_or("the entry has no parameters")?;
        let old = params.get("value").and_then(OptionValue::from_lua);
        let off = OptionValue::Bool(false);
        if old.as_ref() == Some(value) || (old.is_none() && *value == off) {
            return Ok(());
        }
        write_value(key, params, value);
        // DCS replaces its own entries when the group's task changes.
        if task.get("auto").and_then(Value::as_bool) == Some(true) {
            task.insert("auto", Value::Bool(false));
        }
        return Ok(());
    }
    let mut params = Table::default();
    let id = match row.1 {
        Id::Option(n) => {
            params.insert("name", Value::Int(n));
            "Option"
        }
        Id::Command(c) => c,
    };
    write_value(key, &mut params, value);
    let mut action = Table::default();
    action.insert("id", Value::Str(id.to_owned()));
    action.insert("params", Value::Table(params));
    let mut outer = Table::default();
    outer.insert("action", Value::Table(action));
    let mut task = Table::default();
    task.insert("id", Value::Str("WrappedAction".to_owned()));
    task.insert("number", Value::Int(0));
    task.insert("auto", Value::Bool(false));
    task.insert("enabled", Value::Bool(true));
    task.insert("params", Value::Table(outer));

    let mut all: Vec<Value> = list.sequence().cloned().collect();
    let at = if key == "UNLIMITED_FUEL" {
        0
    } else {
        all.iter().position(|t| !passes(t)).unwrap_or(all.len())
    };
    all.insert(at, Value::Table(task));
    *list = renumber(all);
    Ok(())
}

/// Removes an option from a waypoint: `entry`, or every entry of the option
/// without conditions.
pub fn remove(p: &mut Waypoint, key: &str, entry: Option<usize>) -> Result<(), String> {
    let missing = || format!("{key} is not set at this waypoint");
    if tasks(p).is_none() {
        return Err(missing());
    }
    let list = tasks_mut(p)?;
    let entry = match entry {
        Some(_) => find(list, key, entry)?,
        None => None,
    };
    let before = list.len();
    let keep: Vec<Value> = list
        .sequence()
        .enumerate()
        .filter(|(i, t)| match entry {
            Some(e) => *i != e,
            None => !t
                .as_table()
                .and_then(option_of)
                .is_some_and(|(r, _, conditional)| r.0 == key && !conditional),
        })
        .map(|(_, t)| t.clone())
        .collect();
    if keep.len() == before {
        return Err(missing());
    }
    *list = renumber(keep);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waypoint(tasks: &str) -> Waypoint {
        let src = format!(
            r#"{{ x = 0, y = 0, task = {{ id = "ComboTask", params = {{ tasks = {{ {tasks} }} }} }} }}"#
        );
        let v = dcs_lua::parse_value(&src).unwrap();
        Waypoint::from_table(v.as_table().unwrap().clone()).unwrap()
    }

    fn option(number: i64, auto: bool, name: i64, value: &str) -> String {
        format!(
            r#"{{ number = {number}, auto = {auto}, enabled = true, id = "WrappedAction", params = {{
                action = {{ id = "Option", params = {{ name = {name}, {value} }} }} }} }},"#
        )
    }

    fn list(p: &Waypoint) -> Vec<Value> {
        tasks(p).unwrap().sequence().cloned().collect()
    }

    const N: fn(f64) -> OptionValue = OptionValue::Number;

    #[test]
    fn catalog_is_consistent() {
        for &c in ALL {
            for o in available(c) {
                check(&o, &o.default).unwrap_or_else(|e| panic!("{c:?}: {e}"));
                assert!(!o.description.is_empty());
                let mut p = waypoint("");
                set(c, &mut p, o.key, &o.default, None).unwrap();
                let (found, others) = at_waypoint(c, &p);
                assert!(others.is_empty());
                assert_eq!(found.len(), 1);
                assert_eq!(
                    (found[0].key, found[0].value.as_ref()),
                    (o.key, Some(&o.default))
                );
                remove(&mut p, o.key, None).unwrap();
                assert!(list(&p).is_empty());
            }
        }
    }

    #[test]
    fn writes_what_dcs_writes() {
        let mut p = waypoint("");
        set(Category::Plane, &mut p, "ROE", &N(4.0), None).unwrap();
        assert_eq!(list(&p), list(&waypoint(&option(1, false, 0, "value = 4"))));
        // Changing it keeps one entry.
        set(Category::Plane, &mut p, "ROE", &N(0.0), None).unwrap();
        assert_eq!(list(&p), list(&waypoint(&option(1, false, 0, "value = 0"))));
        // Ground units have fewer rules; ships no formation.
        assert!(set(Category::Vehicle, &mut p, "ROE", &N(1.0), None).is_err());
        assert!(set(Category::Ship, &mut p, FORMATION, &N(65537.0), None).is_err());
    }

    #[test]
    fn a_waypoint_without_tasks() {
        let v = dcs_lua::parse_value("{ x = 0, y = 0 }").unwrap();
        let mut p = Waypoint::from_table(v.as_table().unwrap().clone()).unwrap();
        assert!(remove(&mut p, "ROE", None).is_err());
        assert!(p.extra.get("task").is_none());
        set(Category::Ship, &mut p, "ALARM_STATE", &N(2.0), None).unwrap();
        assert_eq!(at_waypoint(Category::Ship, &p).0[0].text, "Red");
    }

    #[test]
    fn auto_entries_become_the_users() {
        let src = option(1, true, 1, "value = 1");
        let mut p = waypoint(&src);
        set(Category::Plane, &mut p, "REACTION_ON_THREAT", &N(1.0), None).unwrap();
        assert_eq!(list(&p), list(&waypoint(&src)), "same value: no change");
        set(Category::Plane, &mut p, "REACTION_ON_THREAT", &N(2.0), None).unwrap();
        assert_eq!(list(&p), list(&waypoint(&option(1, false, 1, "value = 2"))));
    }

    #[test]
    fn new_options_go_before_tasks_that_block() {
        let mut p = waypoint(
            r#"{ number = 1, auto = true, enabled = true, id = "EngageTargets", params = {} },
               { number = 2, auto = false, enabled = true, id = "Orbit", params = {} },"#,
        );
        set(Category::Plane, &mut p, "ROE", &N(4.0), None).unwrap();
        let (options, others) = at_waypoint(Category::Plane, &p);
        assert_eq!(options[0].entry, 1);
        assert_eq!(others, ["EngageTargets"]);
        let numbers: Vec<i64> = list(&p)
            .iter()
            .map(|t| {
                t.as_table()
                    .unwrap()
                    .get("number")
                    .unwrap()
                    .as_i64()
                    .unwrap()
            })
            .collect();
        assert_eq!(numbers, [1, 2, 3]);
        remove(&mut p, "ROE", None).unwrap();
        assert_eq!(list(&p).len(), 2);
    }

    #[test]
    fn conditions_are_kept() {
        let inner = option(1, false, 0, "value = 4");
        let inner = inner.trim_end_matches(',');
        let src = format!(
            r#"{{ number = 1, auto = false, enabled = true, id = "ControlledTask", params = {{
                task = {inner}, condition = {{ userFlag = "5" }} }} }},"#
        );
        let mut p = waypoint(&src);
        assert!(at_waypoint(Category::Plane, &p).0[0].conditional);
        // Without naming it, it is neither removed nor changed.
        assert!(remove(&mut p, "ROE", None).is_err());
        set(Category::Plane, &mut p, "ROE", &N(0.0), Some(0)).unwrap();
        assert_eq!(
            list(&p),
            list(&waypoint(&src.replace("value = 4", "value = 0")))
        );
        set(Category::Plane, &mut p, "ROE", &N(3.0), None).unwrap();
        assert_eq!(list(&p).len(), 2);
        assert!(remove(&mut p, "ALARM_STATE", Some(0)).is_err());
        remove(&mut p, "ROE", Some(0)).unwrap();
        assert!(!at_waypoint(Category::Plane, &p).0[0].conditional);
    }

    #[test]
    fn special_values() {
        // Off is an entry without a value.
        let mut p = waypoint(&option(1, false, 8, "value = 600"));
        let off = OptionValue::Bool(false);
        set(Category::Vehicle, &mut p, "DISPERSE_ON_ATTACK", &off, None).unwrap();
        assert_eq!(list(&p), list(&waypoint(&option(1, false, 8, ""))));
        assert_eq!(at_waypoint(Category::Vehicle, &p).0[0].text, "off");
        // The old way to store formations goes, or DCS would prefer it.
        let old = "value = 131074, formationIndex = 2, variantIndex = 2";
        let mut p = waypoint(&option(1, false, 5, old));
        set(Category::Plane, &mut p, FORMATION, &N(65537.0), None).unwrap();
        assert_eq!(
            list(&p),
            list(&waypoint(&option(1, false, 5, "value = 65537")))
        );
        // Radio reports carry the target types.
        let mut p = waypoint("");
        let ad = OptionValue::Text("Air Defence;".into());
        set(Category::Plane, &mut p, "RADIO_USAGE_CONTACT", &ad, None).unwrap();
        let task = &list(&p)[0];
        let (_, params, _) = option_of(task.as_table().unwrap()).unwrap();
        let count = |k: &str| params.get(k).unwrap().as_table().unwrap().len();
        assert_eq!((count("targetTypes"), count("noTargetTypes")), (1, 25));
    }
}

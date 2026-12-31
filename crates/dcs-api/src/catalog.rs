//! Unit types and countries from DCS's unit database, as the dcsm hook
//! exported them (`units.lua` in the terrain cache).

use std::collections::{BTreeMap, BTreeSet};

use dcs_lua::{Key, Table, Value};
use serde::Serialize;

/// One unit type.
#[derive(Debug, Clone, Serialize)]
pub struct TypeInfo {
    /// DCS type name, e.g. `F-15C`.
    #[serde(rename = "type")]
    pub type_name: String,
    /// `plane`, `helicopter`, `vehicle` or `ship`.
    pub category: String,
    /// Display name, e.g. `SAM Hawk LN M192`.
    pub name: String,
    /// DCS's sub-category of ground units: `Armor`, `Air Defence`, ...
    pub group: Option<String>,
    /// Aircraft: internal fuel in kg, chaff and flares, main tasks.
    #[serde(skip)]
    pub fuel: Option<f64>,
    #[serde(skip)]
    pub chaff: Option<i64>,
    #[serde(skip)]
    pub flare: Option<i64>,
    pub tasks: Vec<String>,
    pub default_task: Option<String>,
    /// Aircraft: cruise speed in m/s.
    #[serde(skip)]
    pub speed: Option<f64>,
    /// Flyable by players.
    pub player: bool,
    /// The module a mission with this type requires (`requiredModules`):
    /// a mod's, not a core one.
    #[serde(skip)]
    pub required: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Country {
    pub id: i64,
    pub name: String,
    /// Types this country has.
    pub types: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Catalog {
    pub types: BTreeMap<String, TypeInfo>,
    pub countries: Vec<Country>,
    /// The export knows each type's required module (newer hook).
    pub origins: bool,
}

fn num(t: &Table, key: &str) -> Option<f64> {
    match t.get(key)? {
        Value::Str(s) => s.trim().parse().ok(),
        v => v.as_f64(),
    }
}

fn text(t: &Table, key: &str) -> Option<String> {
    t.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn strings(t: &Table, key: &str) -> Vec<String> {
    t.get(key)
        .and_then(Value::as_table)
        .map(|l| {
            l.sequence()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// DCS lists one main task under another name than missions have it.
fn main_task(name: String) -> String {
    if name == "Anti-ship Strike" {
        return "Antiship Strike".to_owned();
    }
    name
}

impl Catalog {
    /// From the cache's `units` table (empty without one).
    pub fn from_table(units: &Table) -> Catalog {
        let mut types = BTreeMap::new();
        if let Some(t) = units.get("types").and_then(Value::as_table) {
            for (k, v) in t.iter() {
                let (Key::Str(type_name), Some(e)) = (k, v.as_table()) else {
                    continue;
                };
                let info = TypeInfo {
                    type_name: type_name.clone(),
                    category: text(e, "category").unwrap_or_default(),
                    name: text(e, "name").unwrap_or_else(|| type_name.clone()),
                    group: text(e, "group"),
                    fuel: num(e, "fuel"),
                    chaff: num(e, "chaff").map(|v| v as i64),
                    flare: num(e, "flare").map(|v| v as i64),
                    tasks: strings(e, "tasks").into_iter().map(main_task).collect(),
                    default_task: text(e, "default_task").map(main_task),
                    speed: num(e, "speed"),
                    player: e.get("player").and_then(Value::as_bool).unwrap_or(false),
                    required: text(e, "required"),
                };
                types.insert(type_name.clone(), info);
            }
        }
        let countries = units
            .get("countries")
            .and_then(Value::as_table)
            .map(|c| {
                c.sequence()
                    .filter_map(Value::as_table)
                    .map(|c| Country {
                        id: c.get("id").and_then(Value::as_i64).unwrap_or(-1),
                        name: text(c, "name").unwrap_or_default(),
                        types: strings(c, "types").into_iter().collect(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let origins = units.get("origins").and_then(Value::as_bool) == Some(true);
        Catalog {
            types,
            countries,
            origins,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// Whether `country` (a mission country name) has `type_name`; `None`
    /// if the country is not known.
    pub fn has(&self, country: &str, type_name: &str) -> Option<bool> {
        let key = dcs_repo::collision_key(&dcs_repo::sanitize(country));
        self.countries
            .iter()
            .find(|c| dcs_repo::collision_key(&dcs_repo::sanitize(&c.name)) == key)
            .map(|c| c.types.contains(type_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_hook_export() {
        let t = dcs_lua::parse_value(
            r#"{ types = {
                   ["F-15C"] = { category = "plane", name = "F-15C", fuel = "6103", chaff = 120,
                                 flare = 60, tasks = { "CAP", "Anti-ship Strike" }, default_task = "CAP",
                                 speed = 220, player = true },
                   ["M-1 Abrams"] = { category = "vehicle", name = "MBT M1A2 Abrams", group = "Armor" } },
                 countries = { { id = 2, name = "USA", types = { "F-15C", "M-1 Abrams" } },
                               { id = 0, name = "Russia", types = {} } } }"#,
        )
        .unwrap();
        let c = Catalog::from_table(t.as_table().unwrap());
        let f15 = &c.types["F-15C"];
        assert_eq!(
            (f15.fuel, f15.chaff, f15.player),
            (Some(6103.0), Some(120), true)
        );
        assert_eq!(f15.tasks, ["CAP", "Antiship Strike"]);
        assert_eq!(c.types["M-1 Abrams"].group.as_deref(), Some("Armor"));
        assert_eq!(c.has("USA", "F-15C"), Some(true));
        assert_eq!(c.has("Russia", "F-15C"), Some(false));
        assert_eq!(c.has("Atlantis", "F-15C"), None);
    }
}

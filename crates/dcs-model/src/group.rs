use dcs_lua::{Table, Value};

use crate::fields::{Builder, Fields};
use crate::{ModelError, Result};

/// Group category, i.e. the key under a country that holds the group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Plane,
    Helicopter,
    Vehicle,
    Ship,
    Static,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::Plane,
        Category::Helicopter,
        Category::Vehicle,
        Category::Ship,
        Category::Static,
    ];

    /// The key used in the mission table (`plane`, `helicopter`, ...).
    pub fn key(self) -> &'static str {
        match self {
            Category::Plane => "plane",
            Category::Helicopter => "helicopter",
            Category::Vehicle => "vehicle",
            Category::Ship => "ship",
            Category::Static => "static",
        }
    }

    pub fn from_key(key: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.key() == key)
    }
}

/// A group of units (or a static object, which DCS also stores as a group).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    /// Runtime id. Unique per mission; still referenced by id from tasks and triggers.
    pub group_id: i64,
    /// Group position; usually equal to the first unit. Missing in some generated missions.
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub units: Vec<Unit>,
    pub route: Option<Route>,
    pub extra: Table,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub name: String,
    pub unit_id: i64,
    /// DCS type name, e.g. `F-16C_50`.
    pub type_name: String,
    /// Map position: `x` is north, `y` is east (DCS mission coordinates, metres).
    pub x: f64,
    pub y: f64,
    /// Radians.
    pub heading: Option<f64>,
    /// Metres.
    pub alt: Option<f64>,
    /// `BARO` or `RADIO`.
    pub alt_type: Option<String>,
    /// `Average`, `Good`, `High`, `Excellent`, `Random`, `Player`, `Client`.
    pub skill: Option<String>,
    pub extra: Table,
}

/// A route. Only present if its `points` are a plain array; anything else
/// stays in the group's `extra`.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub points: Vec<Waypoint>,
    pub extra: Table,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Waypoint {
    pub x: f64,
    pub y: f64,
    pub alt: Option<f64>,
    pub alt_type: Option<String>,
    /// Metres per second.
    pub speed: Option<f64>,
    /// Waypoint type (`TakeOffParking`, `Turning Point`, `Land`, ...): Lua key `type`.
    pub kind: Option<String>,
    pub action: Option<String>,
    pub name: Option<String>,
    pub extra: Table,
}

impl Group {
    pub fn from_table(table: Table) -> Result<Group> {
        let label = group_label(&table);
        Self::from_table_inner(table).map_err(|e| e.within(label))
    }

    fn from_table_inner(table: Table) -> Result<Group> {
        let mut f = Fields::new(table);
        let name = f.req_string("name")?;
        let group_id = f.req_i64("groupId")?;
        let x = f.f64("x");
        let y = f.f64("y");
        let units = f
            .table_seq("units", "units", Unit::from_table)?
            .ok_or_else(|| ModelError::new("", "'units' must be an array of tables"))?;
        let route = take_route(&mut f)?;
        Ok(Group {
            name,
            group_id,
            x,
            y,
            units,
            route,
            extra: f.rest,
        })
    }

    pub fn to_table(&self) -> Table {
        let mut b = Builder::new(&self.extra);
        b.string("name", &self.name)
            .int("groupId", self.group_id)
            .opt_num("x", self.x)
            .opt_num("y", self.y)
            .seq("units", Some(&self.units), Unit::to_table);
        if let Some(route) = &self.route {
            b.table("route", route.to_table());
        }
        b.table
    }
}

fn group_label(table: &Table) -> String {
    match table.get("name").and_then(Value::as_str) {
        Some(name) => format!("group {name:?}"),
        None => "group".to_owned(),
    }
}

fn take_route(f: &mut Fields) -> Result<Option<Route>> {
    let Some(route_table) = f.rest.get("route").and_then(Value::as_table) else {
        return Ok(None);
    };
    let mut rf = Fields::new(route_table.clone());
    let Some(points) = rf.table_seq("points", "route.points", Waypoint::from_table)? else {
        return Ok(None); // unusual route: keep it verbatim in the group's extra
    };
    f.rest.remove("route");
    Ok(Some(Route {
        points,
        extra: rf.rest,
    }))
}

impl Unit {
    pub fn from_table(table: Table) -> Result<Unit> {
        let mut f = Fields::new(table);
        Ok(Unit {
            name: f.req_string("name")?,
            unit_id: f.req_i64("unitId")?,
            type_name: f.req_string("type")?,
            x: f.req_f64("x")?,
            y: f.req_f64("y")?,
            heading: f.f64("heading"),
            alt: f.f64("alt"),
            alt_type: f.string("alt_type"),
            skill: f.string("skill"),
            extra: f.rest,
        })
    }

    pub fn to_table(&self) -> Table {
        let mut b = Builder::new(&self.extra);
        b.string("name", &self.name)
            .int("unitId", self.unit_id)
            .string("type", &self.type_name)
            .num("x", self.x)
            .num("y", self.y)
            .opt_num("heading", self.heading)
            .opt_num("alt", self.alt)
            .opt_string("alt_type", self.alt_type.as_deref())
            .opt_string("skill", self.skill.as_deref());
        b.table
    }
}

impl Route {
    pub fn to_table(&self) -> Table {
        let mut b = Builder::new(&self.extra);
        b.seq("points", Some(&self.points), Waypoint::to_table);
        b.table
    }
}

impl Waypoint {
    pub fn from_table(table: Table) -> Result<Waypoint> {
        let mut f = Fields::new(table);
        Ok(Waypoint {
            x: f.req_f64("x")?,
            y: f.req_f64("y")?,
            alt: f.f64("alt"),
            alt_type: f.string("alt_type"),
            speed: f.f64("speed"),
            kind: f.string("type"),
            action: f.string("action"),
            name: f.string("name"),
            extra: f.rest,
        })
    }

    pub fn to_table(&self) -> Table {
        let mut b = Builder::new(&self.extra);
        b.num("x", self.x)
            .num("y", self.y)
            .opt_num("alt", self.alt)
            .opt_string("alt_type", self.alt_type.as_deref())
            .opt_num("speed", self.speed)
            .opt_string("type", self.kind.as_deref())
            .opt_string("action", self.action.as_deref())
            .opt_string("name", self.name.as_deref());
        b.table
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcs_lua::parse_value;

    const GROUP: &str = r#"{
        ["name"] = "Viper-1", ["groupId"] = 7, ["x"] = -100, ["y"] = 200.5, ["task"] = "CAS",
        ["units"] = {
            [1] = { ["name"] = "Viper-1-1", ["unitId"] = 11, ["type"] = "F-16C_50",
                    ["x"] = -100, ["y"] = 200.5, ["heading"] = 1.57, ["skill"] = "Client",
                    ["payload"] = { ["fuel"] = "3249" } },
        },
        ["route"] = {
            ["points"] = {
                [1] = { ["x"] = -100, ["y"] = 200.5, ["alt"] = 500, ["type"] = "TakeOffParking",
                        ["task"] = { ["id"] = "ComboTask" } },
            },
            ["routeRelativeTOT"] = true,
        },
    }"#;

    fn table(src: &str) -> Table {
        parse_value(src).unwrap().as_table().unwrap().clone()
    }

    #[test]
    fn typed_fields_and_round_trip() {
        let t = table(GROUP);
        let g = Group::from_table(t.clone()).unwrap();
        assert_eq!(g.name, "Viper-1");
        assert_eq!(g.group_id, 7);
        assert_eq!(g.units[0].type_name, "F-16C_50");
        assert_eq!(g.units[0].skill.as_deref(), Some("Client"));
        let route = g.route.as_ref().unwrap();
        assert_eq!(route.points[0].kind.as_deref(), Some("TakeOffParking"));
        assert!(g.extra.get("task").is_some());
        assert!(g.units[0].extra.get("payload").is_some());
        assert!(
            g.to_table().semantic_eq(&t),
            "{:?}",
            g.to_table().first_difference(&t)
        );
    }

    #[test]
    fn odd_route_is_kept_verbatim() {
        let t = table(
            r#"{ name = "S", groupId = 1, x = 0, y = 0, units = {}, route = { points = "?" } }"#,
        );
        let g = Group::from_table(t.clone()).unwrap();
        assert!(g.route.is_none());
        assert!(g.extra.get("route").is_some());
        assert!(g.to_table().semantic_eq(&t));
    }

    #[test]
    fn errors_name_the_place() {
        let t = table(
            r#"{ name = "G", groupId = 1, x = 0, y = 0, units = { { name = "U", type = "T", x = 0, y = 0 } } }"#,
        );
        let e = Group::from_table(t).unwrap_err();
        assert_eq!(
            e.to_string(),
            "group \"G\" units[1]: 'unitId' must be an integer, found nothing"
        );
    }
}

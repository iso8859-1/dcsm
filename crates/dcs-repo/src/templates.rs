//! Templates: groups of units with all their settings (types, skills,
//! loadouts, routes, tasks), saved to be placed again, in this mission or
//! another one. They live in the repository's `templates/` folder (shared
//! through git) or in the personal library on this computer.
//!
//! A template file holds `template = { name, description, side, country,
//! groups = { { category, group }, ... } }`; positions are relative to the
//! template's origin (x north, y east, metres), usually the first unit.

use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use dcs_model::{Category, Group};

use crate::files::RepoFiles;
use crate::{Result, invalid, sanitize};

/// The repository folder of templates.
pub const DIR: &str = "templates";

#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub name: String,
    pub description: String,
    /// Coalition and country it was saved from: the default when placing.
    pub side: String,
    pub country: String,
    /// Groups with positions relative to the origin.
    pub groups: Vec<(Category, Group)>,
}

impl Template {
    /// A template of `groups`, with `origin` (x north, y east) as its origin.
    pub fn new(
        name: &str,
        description: &str,
        side: &str,
        country: &str,
        groups: &[(Category, Group)],
        origin: (f64, f64),
    ) -> Template {
        Template {
            name: name.to_owned(),
            description: description.to_owned(),
            side: side.to_owned(),
            country: country.to_owned(),
            groups: groups
                .iter()
                .map(|(c, g)| (*c, shifted(g, -origin.0, -origin.1)))
                .collect(),
        }
    }

    /// Its groups turned by `turn` radians (clockwise, as headings) around
    /// the origin, with the origin at (x north, y east).
    pub fn placed(&self, x: f64, y: f64, turn: f64) -> Vec<(Category, Group)> {
        self.groups
            .iter()
            .map(|(c, g)| (*c, shifted(&turned(g, turn), x, y)))
            .collect()
    }

    pub fn unit_count(&self) -> usize {
        self.groups.iter().map(|(_, g)| g.units.len()).sum()
    }

    pub fn to_text(&self) -> String {
        let mut t = Table::new();
        t.insert("name", Value::Str(self.name.clone()));
        t.insert("description", Value::Str(self.description.clone()));
        t.insert("side", Value::Str(self.side.clone()));
        t.insert("country", Value::Str(self.country.clone()));
        let groups = self.groups.iter().map(|(c, g)| {
            let mut e = Table::new();
            e.insert("category", Value::Str(c.key().to_owned()));
            e.insert("group", Value::Table(g.to_table()));
            Value::Table(e)
        });
        t.insert("groups", Value::Table(Table::from_sequence(groups)));
        dcs_lua::write_chunk_repo([("template", &Value::Table(t))])
    }

    pub fn parse(text: &str) -> Result<Template> {
        let chunk = dcs_lua::parse_chunk(text).map_err(|e| invalid(e.to_string()))?;
        let t = chunk
            .iter()
            .find(|(n, _)| n == "template")
            .and_then(|(_, v)| v.as_table())
            .ok_or_else(|| invalid("no 'template' table"))?;
        let s = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let mut groups = Vec::new();
        for e in t
            .get("groups")
            .and_then(Value::as_table)
            .map(|g| g.sequence().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
        {
            let e = e
                .as_table()
                .ok_or_else(|| invalid("template group is not a table"))?;
            let key = e.get("category").and_then(Value::as_str).unwrap_or("");
            let category = Category::from_key(key)
                .ok_or_else(|| invalid(format!("unknown category {key:?}")))?;
            let g = e
                .get("group")
                .and_then(Value::as_table)
                .cloned()
                .ok_or_else(|| invalid("template group without 'group'"))?;
            groups.push((
                category,
                Group::from_table(g).map_err(|e| invalid(e.to_string()))?,
            ));
        }
        if groups.is_empty() {
            return Err(invalid("template without groups"));
        }
        Ok(Template {
            name: s("name"),
            description: s("description"),
            side: s("side"),
            country: s("country"),
            groups,
        })
    }
}

/// The file name for a template name.
pub fn file_name(name: &str) -> String {
    format!("{}.lua", sanitize(name))
}

/// The repository's templates: file path and template, by name. Files that
/// cannot be read are reported as errors in place.
pub fn in_repo(repo: &RepoFiles) -> Vec<(String, std::result::Result<Template, String>)> {
    let mut out: Vec<_> = repo
        .under(DIR)
        .filter(|(rel, _)| rel.ends_with(".lua"))
        .map(|(rel, data)| {
            let t = std::str::from_utf8(data)
                .map_err(|e| e.to_string())
                .and_then(|s| Template::parse(s).map_err(|e| e.to_string()));
            (format!("{DIR}/{rel}"), t)
        })
        .collect();
    out.sort_by_key(|(p, _)| p.to_lowercase());
    out
}

/// The personal library: `%LOCALAPPDATA%\dcsm\templates` on Windows,
/// `~/.local/share/dcsm/templates` elsewhere.
pub fn library_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("dcsm").join(DIR))
}

/// The templates in folder `dir`: file path and template.
pub fn in_dir(dir: &Path) -> Vec<(PathBuf, std::result::Result<Template, String>)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lua")))
        .map(|p| {
            let t = std::fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|s| Template::parse(&s).map_err(|e| e.to_string()));
            (p, t)
        })
        .collect();
    out.sort_by_key(|(p, _)| p.to_string_lossy().to_lowercase());
    out
}

/// A copy of `g` turned by `a` radians clockwise around (0, 0): positions,
/// the route and unit headings.
fn turned(g: &Group, a: f64) -> Group {
    let mut g = g.clone();
    if a == 0.0 {
        return g;
    }
    let (sin, cos) = a.sin_cos();
    let turn = |x: &mut f64, y: &mut f64| {
        let (n, e) = (*x, *y);
        *x = n * cos - e * sin;
        *y = n * sin + e * cos;
    };
    let wrap = |h: f64| h.rem_euclid(std::f64::consts::TAU);
    for u in &mut g.units {
        turn(&mut u.x, &mut u.y);
        u.heading = Some(wrap(u.heading.unwrap_or(0.0) + a));
        // Aircraft also have it counter-clockwise as `psi`.
        if let Some(psi) = u.extra.get("psi").and_then(Value::as_f64) {
            u.extra.insert("psi", Value::number(-wrap(-psi + a)));
        }
    }
    if let (Some(x), Some(y)) = (&mut g.x, &mut g.y) {
        turn(x, y);
    }
    if let Some(h) = g.extra.get("heading").and_then(Value::as_f64) {
        g.extra.insert("heading", Value::number(wrap(h + a)));
    }
    if let Some(route) = &mut g.route {
        for p in &mut route.points {
            turn(&mut p.x, &mut p.y);
        }
    }
    g
}

/// A copy of `g` moved by (dx north, dy east), with its whole route.
fn shifted(g: &Group, dx: f64, dy: f64) -> Group {
    let mut g = g.clone();
    for u in &mut g.units {
        u.x += dx;
        u.y += dy;
    }
    if let Some(x) = &mut g.x {
        *x += dx;
    }
    if let Some(y) = &mut g.y {
        *y += dy;
    }
    if let Some(route) = &mut g.route {
        for p in &mut route.points {
            p.x += dx;
            p.y += dy;
        }
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> Group {
        let t = dcs_lua::parse_value(
            r#"{ name = "SAM", groupId = 7, x = 1000, y = 2000,
                 units = { { name = "SAM-1", unitId = 11, type = "Kub 1S91 str", x = 1000, y = 2000, skill = "High", heading = 0.5 },
                           { name = "SAM-2", unitId = 12, type = "Kub 2P25 ln", x = 1050, y = 2030, skill = "High" } },
                 route = { points = { { x = 1000, y = 2000, alt = 100, type = "Turning Point", action = "Off Road" } } } }"#,
        )
        .unwrap();
        Group::from_table(t.as_table().unwrap().clone()).unwrap()
    }

    #[test]
    fn round_trip_and_placement() {
        let t = Template::new(
            "SA-6 site",
            "Kub battery",
            "red",
            "Russia",
            &[(Category::Vehicle, group())],
            (1000.0, 2000.0),
        );
        assert_eq!(t.groups[0].1.units[1].x, 50.0);
        let back = Template::parse(&t.to_text()).unwrap();
        assert_eq!(back, t);
        // A quarter turn clockwise: 50 m north, 30 m east becomes 30 m
        // south, 50 m east; headings turn too.
        let turned = t.placed(0.0, 0.0, std::f64::consts::FRAC_PI_2);
        let u = &turned[0].1.units;
        assert!((u[1].x + 30.0).abs() < 1e-9 && (u[1].y - 50.0).abs() < 1e-9);
        assert!((u[0].heading.unwrap() - 0.5 - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        let placed = t.placed(5000.0, 7000.0, 0.0);
        let g = &placed[0].1;
        assert_eq!((g.units[1].x, g.units[1].y), (5050.0, 7030.0));
        assert_eq!(g.route.as_ref().unwrap().points[0].x, 5000.0);
        assert_eq!(g.units[0].skill.as_deref(), Some("High"));
        assert_eq!(
            file_name("SA-6 site"),
            format!("{}.lua", sanitize("SA-6 site"))
        );
    }

    /// The templates that come with the editor (`templates/`).
    #[test]
    fn shipped_templates() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        let all = in_dir(&dir);
        assert!(!all.is_empty());
        for (path, t) in all {
            let t = t.unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(path.file_name().unwrap(), &*file_name(&t.name));
            assert!(t.unit_count() > 1, "{}", t.name);
        }
    }
}

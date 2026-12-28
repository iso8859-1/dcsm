//! What a map's own files say about its object types, read from the user's
//! DCS install: the class of each model (`Models/**/*.ref`) and its hit
//! points (`Models/**/*.sht`, readable tables).
//!
//! DCS's object search (`world.searchObjects`, and so the map features
//! export) returns a type always or never. It returns the ones with a part
//! of class `Building`; walls, lamps, wires, trees and small things have
//! others. Compared with the exports of Caucasus (402 types) and Cold War
//! Germany (1,043), this is right for all but one type.
//!
//! A part of a model in a `.ref` file:
//!
//! ```text
//! str type name   16 zero bytes   f32 x 6 box   u32 2   str material   str class
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::landscape::{Landscape, f32_at, str_at, u32_at};
use crate::{Result, invalid};

/// An object type, as the map's files describe it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Model {
    /// DCS's object search returns objects of this type.
    pub building: bool,
    /// Trees and shrubs.
    pub plant: bool,
    /// Hit points (0: not given).
    pub life: f32,
}

/// Object types by name in lower case.
pub type Models = HashMap<String, Model>;

/// The object types of a map, from its folder in the DCS install.
pub fn read(terrain: &Path) -> Result<Models> {
    let (mut refs, mut tables) = (Vec::new(), Vec::new());
    find(terrain, 0, &mut refs, &mut tables)?;
    let mut models = Models::new();
    for p in &refs {
        add_classes(
            &Landscape::open(p, "landscape4::lReferenceFile")?,
            &mut models,
        );
    }
    if !models.values().any(|m| m.building) {
        return Err(invalid(format!(
            "{}: the classes of the models are not stored as expected",
            terrain.display()
        )));
    }
    for p in &tables {
        // Not always UTF-8 (comments); only ASCII matters.
        for (name, life) in lives(&String::from_utf8_lossy(&std::fs::read(p)?)) {
            models.entry(name).or_default().life = life;
        }
    }
    Ok(models)
}

fn find(
    dir: &Path,
    depth: usize,
    refs: &mut Vec<PathBuf>,
    tables: &mut Vec<PathBuf>,
) -> Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let path = e.path();
        if e.file_type()?.is_dir() {
            if depth < 6 {
                find(&path, depth + 1, refs, tables)?;
            }
        } else if let Some(x) = path.extension() {
            if x.eq_ignore_ascii_case("ref") {
                refs.push(path);
            } else if x.eq_ignore_ascii_case("sht") {
                tables.push(path);
            }
        }
    }
    Ok(())
}

fn add_classes(f: &Landscape, models: &mut Models) {
    let b = &f.meta;
    let mut at = f.body;
    while at + 4 <= b.len() {
        match part_at(b, at) {
            Some((name, class, end)) => {
                let m = models.entry(name.to_lowercase()).or_default();
                m.building |= class.eq_ignore_ascii_case("building");
                m.plant |= class.eq_ignore_ascii_case("trees");
                at = end;
            }
            None => at += 1,
        }
    }
}

/// The part of a model described at `at`: its type, class and end.
fn part_at(b: &[u8], at: usize) -> Option<(&str, &str, usize)> {
    // Quick test first: this runs for every byte.
    if !(2..=96).contains(&b[at]) || b[at + 1..at + 4] != [0; 3] {
        return None;
    }
    let (name, p) = str_at(b, at, 96)?;
    if !name.bytes().all(|c| (0x20..0x7f).contains(&c)) || b.get(p..p + 16)? != [0; 16] {
        return None;
    }
    for k in 0..6 {
        if !f32_at(b, p + 16 + 4 * k)?.is_finite() {
            return None;
        }
    }
    if u32_at(b, p + 40)? != 2 {
        return None;
    }
    let (_, p) = str_at(b, p + 44, 64)?;
    let (class, end) = str_at(b, p, 64)?;
    Some((name, class, end))
}

/// Hit points by type (lower case) in a `.sht` table:
/// `X = { default = { life = 500; ... } { file = "a"; life = 20; } ... }`.
fn lives(text: &str) -> Vec<(String, f32)> {
    #[derive(Default)]
    struct Block {
        key: String,
        file: Option<String>,
        life: Option<f32>,
        default: Option<f32>,
    }
    let mut out = Vec::new();
    let mut open = vec![Block::default()];
    // The last word, and the key if an `=` followed one.
    let (mut word, mut key) = (String::new(), None::<String>);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("--") {
            rest = rest.find('\n').map_or("", |n| &rest[n..]);
            continue;
        }
        let mut len = c.len_utf8();
        let mut value = None;
        match c {
            '"' => {
                let end = rest[1..].find('"').map_or(rest.len(), |n| n + 2);
                value = Some(rest[1..end].trim_end_matches('"').to_owned());
                len = end;
            }
            '=' => key = Some(std::mem::take(&mut word)),
            '{' => {
                open.push(Block {
                    key: key.take().unwrap_or_default(),
                    ..Block::default()
                });
                word.clear();
            }
            '}' if open.len() > 1 => {
                let b = open.pop().unwrap();
                let parent = open.last_mut().unwrap();
                if b.key == "default" {
                    parent.default = b.life;
                } else if let (Some(f), Some(l)) = (b.file, b.life.or(parent.default)) {
                    out.push((f.to_lowercase(), l));
                }
                key = None;
                word.clear();
            }
            c if c.is_ascii_alphanumeric() || "_.+-".contains(c) => {
                len = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || "_.+-".contains(c)))
                    .unwrap_or(rest.len());
                // `life = 5--comment`
                if let Some(n) = rest[..len].find("--") {
                    len = n;
                }
                word = rest[..len].to_owned();
                if key.is_some() {
                    value = Some(std::mem::take(&mut word));
                }
            }
            _ => {}
        }
        if let Some(v) = value {
            let b = open.last_mut().unwrap();
            match key.take().as_deref() {
                Some("file") => b.file = Some(v),
                Some("life") => b.life = v.parse().ok(),
                _ => {}
            }
        }
        rest = &rest[len..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landscape::tests::{file, put_str};

    #[test]
    fn hit_points() {
        let text = "TerrainModelDeclaration = {\r\n default = {\r\n  classname = \"x\"; life = 500;\r\n\
            maxSlope = -1.5; }\r\n -- { file = \"no\"; life = 1; }\r\n\
            { file = \"Home1_A\"; desrt = {\"a\", \"b\"}; life = 20; }\r\n\
            { file = \"sklad\"; vis = true; };\r\n { file=\"wall\";life=1e38;--x\r\n } }";
        assert_eq!(
            lives(text),
            [("home1_a", 20.0), ("sklad", 500.0), ("wall", 1e38)].map(|(n, l)| (n.to_owned(), l))
        );
    }

    #[test]
    fn classes() {
        let mut meta = vec![6, 0, 0, 0, 9];
        for (name, class) in [
            ("House", "Building"),
            ("house", "Land"),
            ("oak", "Trees"),
            ("wall", "Construction"),
        ] {
            put_str(&mut meta, name);
            meta.extend_from_slice(&[0; 16]);
            for v in [-1f32, 0.0, -1.0, 1.0, 5.0, 1.0] {
                meta.extend_from_slice(&v.to_le_bytes());
            }
            meta.extend_from_slice(&2u32.to_le_bytes());
            put_str(&mut meta, "VaryHouse4.1");
            put_str(&mut meta, class);
        }
        let dir = std::env::temp_dir().join(format!("dcsm-models-{}", std::process::id()));
        let sub = dir.join("Models").join("A");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("A.ref"),
            file("landscape4::lReferenceFile", &meta, &[]),
        )
        .unwrap();
        std::fs::write(
            sub.join("StructTable.sht"),
            "t = { { file = \"HOUSE\"; life = 7; } }",
        )
        .unwrap();
        let m = read(&dir).unwrap();
        assert_eq!(
            m["house"],
            Model {
                building: true,
                plant: false,
                life: 7.0
            }
        );
        assert!(m["oak"].plant && !m["oak"].building);
        assert_eq!(m["wall"], Model::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Airfields from a map's files (`AirfieldsTaxiways/<airfield>.rn4`), read
//! from the user's own DCS install: runways, parking stands and taxiways.
//!
//! Each file is a road network (see [`crate::roadnet`]) of taxiways and
//! runways. After its segments:
//!
//! ```text
//! u32 count, crossings
//!     u32 5   u32 n, n x u32   u32 n, n x u8  segment ends that meet here
//!     u32 count, outlines
//!         u32 3   u32 end   u32 end   u32 n, n x 3 f64   f64   5 bytes
//!     u8 0   u8 type (see below)   u8 0
//!     str name                                a stand's or runway end's
//!     16 x f64                                matrix; the position is 12-14
//!     u32 count, (u32 runway end, f32 metres) distances
//! ... search trees (not read)
//! u32 count, names                            types, e.g. stand_24x26m
//! u32 count, runways
//!     u32 1   str name   str name             from both sides, e.g. 34, 16
//!     u32 n, n x u32   i32                    crossings from end to end
//! zeros up to a multiple of 8
//! ```
//!
//! The number of a crossing is DCS's spot number (`parking` in a mission,
//! `Term_Index` for scripts), its name the `parking_id`.
//!
//! The files do not have DCS's airfield ids, which missions refer to. The
//! map's `Radio.lua` has them, by the names of the files:
//!
//! ```text
//! -- Anapa                              the file, without `.rn4`
//! radioId = 'airfield12_0';             the id
//! ```
//!
//! So a map needs no export for its airfields ([`usable`]); only helipads
//! without a radio are missing, and names are those of the files, which
//! differ from DCS's here and there (Anapa: Anapa-Vityazevo).
//!
//! Where DCS exported the airfields, [`merge`] adds what is here to them,
//! found by the positions of their stands. It also puts right the runways of
//! airfields with several: DCS's `getRunways` mixes up their names and lengths.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

use dcs_lua::{Table, Value};

use crate::features::simplify;
use crate::landscape::{files_in, str_at, u32_at};
use crate::roadnet::{self, Stream};
use crate::{Result, invalid};

const FOLDER: &str = "AirfieldsTaxiways";
/// Taxiways are simplified to within this many metres.
const TOLERANCE: f64 = 0.5;
/// A stand in the files and an exported one are the same within this.
const SAME: f64 = 1.0;

/// An airfield as its file has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Airfield {
    /// DCS's id, if the map's radios tell it.
    pub id: Option<i64>,
    pub name: String,
    pub stands: Vec<Stand>,
    pub runways: Vec<Runway>,
    /// Centre lines (x, z).
    pub taxiways: Vec<Vec<(f64, f64)>>,
}

/// A parking stand (or a runway end, which has a spot number too).
#[derive(Clone, Debug, PartialEq)]
pub struct Stand {
    pub index: usize,
    pub name: String,
    pub position: [f64; 3],
    /// e.g. `stand_24x26m_shelter`.
    pub kind: String,
}

impl Stand {
    pub fn is_runway_end(&self) -> bool {
        self.kind.starts_with("rwy") || self.kind.starts_with("stand_vpp")
    }

    /// Caucasus's `stand_shelter` is none for DCS.
    fn is_shelter(&self) -> bool {
        self.kind.contains("shelter") && self.kind != "stand_shelter"
    }

    /// Whether helicopters and aeroplanes can park here. The same as DCS's
    /// `Term_Type` for all stands of four maps.
    fn takes(&self) -> Option<(bool, bool)> {
        let k = self.kind.as_str();
        if self.is_runway_end() || stand_size(k).is_none() {
            return None;
        }
        if k.starts_with("hellicopter") || k.contains("_heli") {
            return Some((true, false));
        }
        let open = matches!(k, "stand_12_5x18_5m_shelter" | "stand_14x20m_shelter");
        let airplanes_only = k.ends_with("_only_airplanes") || (k.contains("shelter") && !open);
        Some((!airplanes_only, true))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Runway {
    /// The first of the runway's names, e.g. `34R`.
    pub name: String,
    /// Where that name's direction starts, and the other end.
    pub ends: [[f64; 3]; 2],
    pub width: f64,
}

struct Crossing {
    kind: usize,
    name: String,
    position: [f64; 3],
}

/// All airfields of a map, from its folder in the DCS install.
pub fn read(terrain: &Path) -> Result<Vec<Airfield>> {
    let files = files_in(terrain, FOLDER, "rn4")?;
    if files.is_empty() {
        return Err(invalid(format!(
            "{}: no airfields in {FOLDER}",
            terrain.display()
        )));
    }
    let radios = radios(terrain)?;
    files
        .iter()
        .map(|p| {
            let mut a = read_file(p).map_err(|e| invalid(format!("{}: {e}", p.display())))?;
            let name = p.file_stem().unwrap_or_default().to_string_lossy();
            a.id = radios.get(name.as_ref()).copied();
            a.name = readable(&name);
            Ok(a)
        })
        .collect()
}

/// A file name for people: `KUTAISI`, `Al_Qusayr` as Kutaisi, Al Qusayr.
fn readable(file: &str) -> String {
    let name = file.replace('_', " ");
    if name.len() > 4 && name.chars().all(|c| c.is_ascii_uppercase()) {
        return name[..1].to_owned() + &name[1..].to_ascii_lowercase();
    }
    name
}

/// Airfield ids in the map's `Radio.lua`, by file name.
fn radios(terrain: &Path) -> Result<HashMap<String, i64>> {
    for e in std::fs::read_dir(terrain)? {
        let e = e?;
        if e.file_name().eq_ignore_ascii_case("radio.lua") {
            return Ok(parse_radios(&String::from_utf8_lossy(&std::fs::read(
                e.path(),
            )?)));
        }
    }
    Ok(HashMap::new())
}

fn parse_radios(text: &str) -> HashMap<String, i64> {
    let mut all: Vec<(String, i64)> = Vec::new();
    let mut name = None;
    for l in text.lines().map(str::trim) {
        if let Some(c) = l.strip_prefix("--") {
            name = Some(c.trim().to_owned());
        } else if l.starts_with("radioId") {
            let id = l
                .split_once("'airfield")
                .and_then(|(_, r)| r.split_once('_')?.0.parse().ok());
            if let (Some(n), Some(id)) = (name.take(), id) {
                all.push((n, id));
            }
        }
    }
    // An airfield may have several radios; a name or id that is not clear is
    // no use: a wrong id would send aircraft elsewhere.
    let clear = |a: &&(String, i64)| all.iter().all(|b| (a.0 == b.0) == (a.1 == b.1));
    all.iter().filter(clear).cloned().collect()
}

fn read_file(path: &Path) -> Result<Airfield> {
    let (mut s, names, count) = roadnet::open(path)?;
    let mut raw = Vec::new();
    let mut segments = Vec::new();
    for i in 0..count {
        let segment = roadnet::read_segment(&mut s, names.len(), &mut raw)
            .map_err(|e| invalid(format!("segment {i}: {e}")))?;
        segments.push(segment);
    }
    let mut crossings = Vec::new();
    for i in 0..s.count(1_000_000, "crossings")? {
        crossings.push(read_crossing(&mut s).map_err(|e| invalid(format!("crossing {i}: {e}")))?);
    }
    let mut rest = Vec::new();
    if s.r.stream_position()? > s.r.get_ref().metadata()?.len() {
        return Err(invalid("the file is cut short"));
    }
    s.r.read_to_end(&mut rest)?;
    let (kinds, ways) = (0..rest.len())
        .find_map(|at| tail_at(&rest, at))
        .ok_or_else(|| invalid("no runways found at the end"))?;

    let place = |i: usize| {
        crossings
            .get(i)
            .map(|c: &Crossing| c.position)
            .ok_or_else(|| invalid(format!("no crossing {i}")))
    };
    let mut stands = Vec::new();
    for (index, c) in crossings.iter().enumerate() {
        let kind = kinds
            .get(c.kind)
            .ok_or_else(|| invalid(format!("crossing {index}: unknown type {}", c.kind)))?;
        if !c.name.is_empty() {
            stands.push(Stand {
                index,
                name: c.name.clone(),
                position: c.position,
                kind: kind.clone(),
            });
        }
    }
    let is_runway = |class: usize| names[class].starts_with("runway") || names[class] == "vpp";
    let mut runways = Vec::new();
    for (name, path) in ways {
        let (Some(&a), Some(&b)) = (path.first(), path.last()) else {
            return Err(invalid(format!("runway {name} has no ends")));
        };
        let on = |c: i32| usize::try_from(c).is_ok_and(|c| path.contains(&c));
        let width = segments
            .iter()
            .filter(|s| is_runway(s.class) && s.ends.iter().all(|&c| on(c)))
            .find_map(|s| runway_width(&names[s.class]))
            .ok_or_else(|| invalid(format!("runway {name} has no width")))?;
        runways.push(Runway {
            name,
            ends: [place(a)?, place(b)?],
            width,
        });
    }
    let mut taxiways = Vec::new();
    for s in segments.iter().filter(|s| !is_runway(s.class)) {
        // Segments end some metres before a crossing.
        let end = |c: i32| usize::try_from(c).ok().map(place).transpose();
        let (a, b) = (end(s.ends[0])?, end(s.ends[1])?);
        let points: Vec<(f64, f64)> = (a.iter().map(|p| (p[0], p[2])))
            .chain(s.points.iter().copied())
            .chain(b.iter().map(|p| (p[0], p[2])))
            .collect();
        taxiways.push(simplify(&points, TOLERANCE));
    }
    Ok(Airfield {
        id: None,
        name: String::new(),
        stands,
        runways,
        taxiways,
    })
}

fn read_crossing(s: &mut Stream) -> Result<Crossing> {
    s.expect(5, "crossing")?;
    let n = s.count(10_000, "ends")?;
    s.skip(4 * n)?;
    s.expect(n, "ends")?;
    s.skip(n)?;
    for _ in 0..s.count(10_000, "outlines")? {
        s.expect(3, "outline")?;
        s.skip(8)?;
        let n = s.count(1_000_000, "outline points")?;
        s.skip(24 * n + 8 + 5)?;
    }
    let [a, kind, b] = s.bytes()?;
    if a != 0 || b != 0 {
        return Err(invalid("unknown type"));
    }
    let name = s.text()?;
    let mut m = [0f64; 16];
    for v in &mut m {
        *v = f64::from_le_bytes(s.bytes()?);
    }
    let position = [m[12], m[13], m[14]];
    if m[15] != 1.0 || !position.iter().all(|v| v.abs() < 1e7) {
        return Err(invalid("no position"));
    }
    let n = s.count(10_000, "distances")?;
    s.skip(8 * n)?;
    Ok(Crossing {
        kind: usize::from(kind),
        name,
        position,
    })
}

/// Type names, and runways: first name and crossings.
type Tail = (Vec<String>, Vec<(String, Vec<usize>)>);

/// The type names and runways, if they start at `at` and end the file.
/// What comes before them has no known length; this fits in one place only.
fn tail_at(b: &[u8], at: usize) -> Option<Tail> {
    let n = u32_at(b, at).filter(|n| (1..=255).contains(n))?;
    let mut p = at + 4;
    let mut kinds = Vec::new();
    for _ in 0..n {
        let (name, end) = str_at(b, p, 100)?;
        let ok = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if name.is_empty() || !name.chars().all(ok) {
            return None;
        }
        kinds.push(name.to_owned());
        p = end;
    }
    let n = u32_at(b, p).filter(|&n| n <= 100)?;
    p += 4;
    let mut runways = Vec::new();
    for _ in 0..n {
        if u32_at(b, p)? != 1 {
            return None;
        }
        let (name, end) = str_at(b, p + 4, 16)?;
        let (_, end) = str_at(b, end, 16)?;
        let n = u32_at(b, end)? as usize;
        let path = b.get(end + 4..(end + 4).checked_add(n.checked_mul(4)?)?)?;
        let path = path
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()) as usize)
            .collect();
        runways.push((name.to_owned(), path));
        p = end + 4 + 4 * n + 4;
    }
    let rest = b.get(p..)?;
    (rest.len() < 8 && rest.iter().all(|&v| v == 0)).then_some((kinds, runways))
}

/// Metres of `runway_45m`, `runway_45m_heli`; `vpp` (Caucasus) are 60 m.
fn runway_width(class: &str) -> Option<f64> {
    if class == "vpp" {
        return Some(60.0);
    }
    let w = class.strip_prefix("runway_")?;
    w[..w.find('m')?].replace('_', ".").parse().ok()
}

/// Width, length and height (0: no limit) of a stand type. Caucasus's are as
/// DCS gives them; the newer maps have the size in the name.
fn stand_size(kind: &str) -> Option<[f64; 3]> {
    Some(match kind {
        "stand_52x60m_end" => [67.096, 78.723, 18.0],
        "stand_40x40m_end" | "stand_40x40m_end_only_airplanes" => [40.0, 43.058, 0.0],
        "stand_end_24m" => [24.0, 26.0, 11.0],
        "stand_end_all" => [18.0, 20.5, 11.0],
        "stand_shelter" => [22.0, 26.0, 8.0],
        "hellicopter_no_taxiway" => [21.5, 28.51, 0.0],
        _ => {
            // stand_10_25x15_25m_shelter: 10.25 x 15.25 m; stand_10_8: 10.8 m.
            let size: String = kind
                .strip_prefix("stand_")?
                .chars()
                .take_while(|c| c.is_ascii_digit() || matches!(c, '_' | 'x'))
                .collect();
            let size = size.trim_end_matches('_').replace('_', ".");
            let (w, l) = size.split_once('x').unwrap_or((&size, &size));
            [w.parse().ok()?, l.parse().ok()?, 0.0]
        }
    })
}

/// The airfields as [`merge`] and the cache take them.
pub(crate) fn to_values(airfields: &[Airfield]) -> Vec<Value> {
    airfields.iter().map(Airfield::to_value).collect()
}

fn table<const N: usize>(fields: [(&str, Value); N]) -> Value {
    let mut t = Table::new();
    for (k, v) in fields {
        t.insert(k, v);
    }
    Value::Table(t)
}

/// To the centimetre, to keep the file small.
fn metres(v: f64) -> Value {
    Value::number((v * 100.0).round() / 100.0)
}

impl Airfield {
    fn to_value(&self) -> Value {
        let list = |v: Vec<Value>| Value::Table(Table::from_sequence(v));
        let stands = self.stands.iter().map(|s| {
            let [x, y, z] = s.position;
            let mut v = table([
                ("index", Value::number(s.index as f64)),
                ("name", Value::Str(s.name.clone())),
                ("x", metres(x)),
                ("y", metres(y)),
                ("z", metres(z)),
            ]);
            if let (Some([w, l, h]), Some(t)) = (stand_size(&s.kind), v.as_table_mut()) {
                t.insert("width", Value::number(w));
                t.insert("length", Value::number(l));
                t.insert("height", Value::number(h));
                t.insert("shelter", Value::Bool(s.is_shelter()));
            }
            if let (Some((helicopters, airplanes)), Some(t)) = (s.takes(), v.as_table_mut()) {
                t.insert("helicopters", Value::Bool(helicopters));
                t.insert("airplanes", Value::Bool(airplanes));
            }
            v
        });
        let runways = self.runways.iter().map(|r| {
            let [a, b] = r.ends;
            let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
            table([
                ("name", Value::Str(r.name.clone())),
                // Counter-clockwise, as DCS gives it.
                ("course", Value::number(-dz.atan2(dx))),
                ("length", metres(dx.hypot(dz))),
                ("width", Value::number(r.width)),
                ("x", metres((a[0] + b[0]) / 2.0)),
                ("y", metres((a[1] + b[1]) / 2.0)),
                ("z", metres((a[2] + b[2]) / 2.0)),
            ])
        });
        let taxiways = self.taxiways.iter().map(|line| {
            list(
                line.iter()
                    .flat_map(|p| [metres(p.0), metres(p.1)])
                    .collect(),
            )
        });
        let mut v = table([
            ("name", Value::Str(self.name.clone())),
            ("parking", list(stands.collect())),
            ("runways", list(runways.collect())),
            ("taxiways", list(taxiways.collect())),
        ]);
        // DCS has an airfield 30 m to the left of its first runway's start.
        let place = (self.runways.first())
            .map(|r| {
                let [[x, y, z], [x1, _, z1]] = r.ends;
                let (dx, dz) = (x1 - x, z1 - z);
                let l = dx.hypot(dz).max(1.0);
                [x + 30.0 * dz / l, y, z - 30.0 * dx / l]
            })
            .or_else(|| self.stands.first().map(|s| s.position));
        if let (Some(id), Some([x, y, z]), Some(t)) = (self.id, place, v.as_table_mut()) {
            t.insert("id", Value::Int(id));
            t.insert("category", Value::Int(0));
            for (k, v) in [("x", x), ("y", y), ("z", z)] {
                t.insert(k, metres(v));
            }
        }
        v
    }
}

fn sequence<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Table> {
    v.as_table()
        .and_then(|t| t.get(key))
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(|t| t.sequence())
        .filter_map(Value::as_table)
}

/// Spot number and position of a stand.
fn spot(s: &Table) -> Option<(i64, f64, f64)> {
    let get = |k: &str| s.get(k).and_then(Value::as_f64);
    Some((s.get("index")?.as_i64()?, get("x")?, get("z")?))
}

/// The airfields with ids, as if exported, for a map without an export.
pub(crate) fn usable(mut files: Vec<Value>) -> Vec<Value> {
    files.retain_mut(|a| {
        let Some(a) = a.as_table_mut().filter(|a| a.get("id").is_some()) else {
            return false;
        };
        // Runway ends and holding points have names too.
        let stands: Vec<Value> = (a.get("parking").and_then(Value::as_table).into_iter())
            .flat_map(|p| p.sequence())
            .filter(|s| s.as_table().is_some_and(|s| s.get("airplanes").is_some()))
            .cloned()
            .collect();
        a.insert("parking", Value::Table(Table::from_sequence(stands)));
        true
    });
    files
}

/// Adds to the exported airfields what the files have: taxiways, all
/// runways, and names and sizes of stands exported without them (no hook).
/// An airfield is the one in a file if all its stands are.
pub(crate) fn merge(exported: &mut [Value], mut files: Vec<Value>) {
    for airbase in exported {
        let spots: Vec<_> = sequence(airbase, "parking").filter_map(spot).collect();
        if spots.is_empty() {
            continue;
        }
        let same = |f: &Value| {
            let mut there = sequence(f, "parking").filter_map(spot).peekable();
            // Quick: most files are of other places.
            let Some(first) = there.peek() else {
                return false;
            };
            if (first.1 - spots[0].1).hypot(first.2 - spots[0].2) > 20_000.0 {
                return false;
            }
            let there: Vec<_> = there.collect();
            spots.iter().all(|s| {
                there
                    .iter()
                    .any(|t| t.0 == s.0 && (t.1 - s.1).hypot(t.2 - s.2) <= SAME)
            })
        };
        let Some(i) = files.iter().position(same) else {
            continue;
        };
        let file = files.swap_remove(i);
        let known: Vec<&Table> = sequence(&file, "parking").collect();
        let Some(airbase) = airbase.as_table_mut() else {
            continue;
        };
        if let Some(parking) = airbase.get_mut("parking").and_then(Value::as_table_mut) {
            for (_, s) in parking.iter_mut() {
                let Some(s) = s.as_table_mut().filter(|s| s.get("name").is_none()) else {
                    continue;
                };
                let index = s.get("index").and_then(Value::as_i64);
                // DCS's `Term_Type`: helicopters only, aeroplanes only, both;
                // else (16) a runway end.
                let (helicopters, airplanes) = match s.get("type").and_then(Value::as_i64) {
                    Some(40) => (true, false),
                    Some(68 | 72) => (false, true),
                    Some(100 | 104) => (true, true),
                    _ => continue,
                };
                let Some(from) = known
                    .iter()
                    .find(|k| k.get("index").and_then(Value::as_i64) == index)
                    .filter(|k| k.get("width").is_some())
                else {
                    continue;
                };
                for key in ["name", "width", "length", "height", "shelter"] {
                    if let Some(v) = from.get(key) {
                        s.insert(key, v.clone());
                    }
                }
                s.insert("helicopters", Value::Bool(helicopters));
                s.insert("airplanes", Value::Bool(airplanes));
            }
        }
        for key in ["runways", "taxiways"] {
            if let Some(v) = file.as_table().and_then(|t| t.get(key)) {
                airbase.insert(key, v.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landscape::tests::{file, put_str};
    use crate::roadnet::tests::{network, put_segment};

    fn u(m: &mut Vec<u8>, v: usize) {
        m.extend_from_slice(&(v as u32).to_le_bytes());
    }

    fn put_crossing(m: &mut Vec<u8>, kind: u8, name: &str, x: f64, z: f64) {
        u(m, 5);
        u(m, 1);
        u(m, 7);
        u(m, 1);
        m.push(1);
        u(m, 1);
        for v in [3, 0, 0, 2] {
            u(m, v);
        }
        m.resize(m.len() + 2 * 24 + 8 + 5, 0);
        m.extend_from_slice(&[0, kind, 0]);
        put_str(m, name);
        for i in 0..16 {
            let v = match i {
                12 => x,
                13 => 21.0,
                14 => z,
                15 => 1.0,
                _ => 0.0,
            };
            m.extend_from_slice(&f64::to_le_bytes(v));
        }
        u(m, 1);
        u(m, 0);
        m.extend_from_slice(&900f32.to_le_bytes());
    }

    /// A runway 09/27 (crossings 1, 2), a taxiway to a stand (0).
    fn airfield() -> Vec<u8> {
        let mut m = network(2);
        // The names of `network`: "primary", "track", "rw".
        let at = m.windows(7).position(|w| w == b"primary").unwrap();
        m.splice(at - 4..at + 7, {
            let mut s = Vec::new();
            put_str(&mut s, "runway_45m");
            s
        });
        put_segment(&mut m, 0, 0, [1, 2], &[(0.0, 5.0), (0.0, 995.0)]);
        put_segment(&mut m, 0, 1, [0, 1], &[(98.0, 0.0), (2.0, 0.0)]);
        u(&mut m, 3);
        put_crossing(&mut m, 1, "12", 100.0, 0.0);
        put_crossing(&mut m, 0, "09", 0.0, 0.0);
        put_crossing(&mut m, 0, "1#27", 0.0, 1000.0);
        m.extend_from_slice(&[3; 37]);
        u(&mut m, 2);
        put_str(&mut m, "rwy_point_takeoff");
        put_str(&mut m, "stand_12_5x18_5m_shelter");
        u(&mut m, 1);
        u(&mut m, 1);
        put_str(&mut m, "09");
        put_str(&mut m, "27");
        for v in [2, 1, 2, 1] {
            u(&mut m, v);
        }
        m.extend_from_slice(&[0; 3]);
        m
    }

    #[test]
    fn reads_and_merges() {
        let m = airfield();
        let dir = std::env::temp_dir().join(format!("dcsm-airfields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(FOLDER)).unwrap();
        let path = dir.join(FOLDER).join("a.rn4");
        std::fs::write(&path, file("landscape4::lRoadNetwork", &m, &[])).unwrap();
        let all = read(&dir).unwrap();
        let a = &all[0];
        assert_eq!(a.stands.len(), 3);
        assert_eq!((a.stands[0].index, a.stands[0].name.as_str()), (0, "12"));
        assert_eq!(a.runways[0].width, 45.0);
        assert_eq!(a.taxiways, [[(100.0, 0.0), (0.0, 0.0)]]);
        // Without a radio, no id.
        assert_eq!((a.id, a.name.as_str()), (None, "a"));
        assert!(usable(to_values(&all)).is_empty());
        std::fs::write(
            dir.join("radio.lua"),
            "radio = {\n{\n-- a\nradioId = 'airfield7_0';\n};\n}\n",
        )
        .unwrap();
        let known = usable(to_values(&read(&dir).unwrap()));
        let k = known[0].as_table().unwrap();
        assert_eq!(k.get("id").and_then(Value::as_i64), Some(7));
        assert_eq!(k.get("name").and_then(Value::as_str), Some("a"));
        // North of where runway 09 starts.
        let at = |key: &str| k.get(key).and_then(Value::as_f64).unwrap();
        assert_eq!((at("x"), at("z")), (30.0, 0.0));
        let stands: Vec<_> = sequence(&known[0], "parking").collect();
        assert_eq!(stands.len(), 1, "no runway ends");
        assert_eq!(stands[0].get("helicopters"), Some(&Value::Bool(true)));

        let export = |x: f64| {
            let text = format!(
                "a = {{ id = 7, runways = {{ {{ name = \"16\", length = 5 }} }}, parking = {{ \
                 {{ index = 0, type = 104, x = {x}, z = 0.3 }}, \
                 {{ index = 1, type = 16, x = 0, z = 0 }} }} }}"
            );
            dcs_lua::parse_chunk(&text).unwrap().remove(0).1
        };
        // Another place stays as it is.
        let mut list = [export(150.0), export(100.0)];
        merge(&mut list, to_values(&all));
        assert!(list[0].semantic_eq(&export(150.0)));
        let runway = sequence(&list[1], "runways").next().unwrap();
        let get = |t: &Table, k: &str| t.get(k).and_then(Value::as_f64).unwrap();
        assert_eq!(runway.get("name").and_then(Value::as_str), Some("09"));
        assert_eq!((get(runway, "length"), get(runway, "z")), (1000.0, 500.0));
        // East: 90 degrees clockwise from north.
        assert!((get(runway, "course") + std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        let stands: Vec<_> = sequence(&list[1], "parking").collect();
        assert_eq!(stands[0].get("name").and_then(Value::as_str), Some("12"));
        assert_eq!(
            (get(stands[0], "width"), get(stands[0], "length")),
            (12.5, 18.5)
        );
        assert_eq!(stands[0].get("shelter"), Some(&Value::Bool(true)));
        assert_eq!(stands[0].get("helicopters"), Some(&Value::Bool(true)));
        // Runway ends are not for parking.
        assert!(stands[1].get("name").is_none());

        // Cut short, or something after the end: an error.
        for bad in [m[..m.len() - 20].to_vec(), [&m[..], &[1; 4]].concat()] {
            std::fs::write(&path, file("landscape4::lRoadNetwork", &bad, &[])).unwrap();
            assert!(read(&dir).is_err());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unclear_radios_have_no_id() {
        let radio = |name: &str, id: &str| format!("-- {name}\nradioId = '{id}';\n");
        let text = [
            radio("A", "airfield1_0"),
            radio("A", "airfield1_1"),
            radio("B", "airfield2_0"),
            radio("C", "airfield2_1"),
            radio("D", "airfield3_0"),
            radio("D", "airfield4_0"),
            radio("E", "world_5"),
        ]
        .concat();
        let r = parse_radios(&text);
        assert_eq!(r.len(), 1);
        assert_eq!(r["A"], 1);
    }

    #[test]
    fn who_can_park() {
        let takes = |kind: &str| {
            Stand {
                index: 0,
                name: "1".to_owned(),
                position: [0.0; 3],
                kind: kind.to_owned(),
            }
            .takes()
        };
        assert_eq!(takes("stand_24x26m"), Some((true, true)));
        assert_eq!(takes("stand_24x26m_shelter"), Some((false, true)));
        assert_eq!(takes("stand_14x20m_shelter"), Some((true, true)));
        assert_eq!(
            takes("stand_40x40m_end_only_airplanes"),
            Some((false, true))
        );
        assert_eq!(takes("stand_34x42m_heli_na"), Some((true, false)));
        assert_eq!(takes("hellicopter_no_taxiway"), Some((true, false)));
        assert_eq!(takes("taxi_point_holding_position"), None);
        assert_eq!(takes("stand_vpp_through"), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(stand_size("stand_24x26m"), Some([24.0, 26.0, 0.0]));
        assert_eq!(stand_size("stand_10_25x15_25m"), Some([10.25, 15.25, 0.0]));
        assert_eq!(stand_size("stand_10_8_shelter"), Some([10.8, 10.8, 0.0]));
        assert_eq!(stand_size("stand_new"), None);
        assert_eq!(runway_width("runway_45m_heli"), Some(45.0));
        assert_eq!(readable("KUTAISI"), "Kutaisi");
        assert_eq!(readable("H4_Emergency"), "H4 Emergency");
    }
}

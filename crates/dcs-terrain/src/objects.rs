//! All map objects of a map by id: trees, shrubs, buildings, poles, ...,
//! counted per cell and type. Mission scripts cannot search for trees, but
//! every map object has an id, and the export mission (`lua/export.lua`,
//! `objects` jobs) looks up every id of a range.
//!
//! The export file:
//!
//! ```text
//! dcsm-terrain 1
//! theatre Caucasus
//! name Caucasus map objects
//! kind objects
//! cells <size>                               cell size in metres
//! ids <from> <to>                            the id range looked up
//! c <type> <ci> <cj> <count> <ci> <cj> <count> ...   objects of a type per cell
//! p <id>                                     progress: ids below this are done
//! done
//! ```
//!
//! Cell `(ci, cj)` spans x `ci * size .. (ci + 1) * size`, likewise z. A type
//! may come in several `c` lines (the script writes its counts in parts);
//! the counts add up.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;

use crate::{Result, invalid};

/// Objects of one type per cell.
pub type Counts = HashMap<(i32, i32), u32>;

/// A map's objects counted per cell and type.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectCounts {
    pub theatre: String,
    /// Cell size in metres.
    pub cell: f64,
    /// Type name to its counts.
    pub types: BTreeMap<String, Counts>,
}

impl ObjectCounts {
    /// Total objects of all types.
    pub fn total(&self) -> u64 {
        self.types
            .values()
            .map(|c| c.values().map(|&n| u64::from(n)).sum::<u64>())
            .sum()
    }

    /// Trees per cell (all tree types together).
    pub fn trees(&self) -> Counts {
        let mut out = Counts::new();
        for (t, counts) in &self.types {
            if is_tree(t) {
                for (&cell, &n) in counts {
                    *out.entry(cell).or_default() += n;
                }
            }
        }
        out
    }
}

/// Whether a type is a tree (by its name; DCS's tree models are named
/// after their species, e.g. `EUROPEAN_BEECH`, `CAUCASUS_FIR`, or
/// `TREES_<n>` for groups of trees). Short species names count only as
/// whole words (`ASH`, not the `BASH` of `BASHNJA`, a tower).
pub fn is_tree(name: &str) -> bool {
    const WORDS: [&str; 9] = [
        "ASH", "FIR", "OAK", "ELM", "LIME", "PINE", "PALM", "PLANE", "YEW",
    ];
    const PARTS: [&str; 19] = [
        "BEECH", "CYPRESS", "POPLAR", "MESQUITE", "SPRUCE", "BIRCH", "MAPLE", "WILLOW", "LINDEN",
        "CEDAR", "OLIVE", "ACACIA", "CHESTNUT", "ALDER", "LARCH", "JUNIPER", "EUCALYPT",
        "HORNBEAM", "WALNUT",
    ];
    let upper = name.to_ascii_uppercase();
    upper
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .any(|w| w.starts_with("TREE") || WORDS.contains(&w) || PARTS.iter().any(|p| w.contains(p)))
}

fn num<T: std::str::FromStr>(s: Option<&str>, what: &str, line: usize) -> Result<T> {
    s.and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid(format!("line {line}: bad {what}")))
}

/// Whether an export file is an objects export (by its `kind` line).
pub fn is_objects(text: &str) -> bool {
    text.lines().take(6).any(|l| l.trim() == "kind objects")
}

/// Reads an objects export file.
pub fn parse(text: &str) -> Result<ObjectCounts> {
    let mut out = ObjectCounts::default();
    let mut done = false;
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut w = rest.split_ascii_whitespace();
        match tag {
            "dcsm-terrain" => {
                if rest.trim() != "1" {
                    return Err(invalid(format!("unknown format {rest}")));
                }
            }
            "theatre" => out.theatre = rest.trim().to_owned(),
            "kind" => {
                if rest.trim() != "objects" {
                    return Err(invalid(format!("not an objects export: kind {rest}")));
                }
            }
            "cells" => out.cell = num(w.next(), "cell size", n)?,
            "name" | "ids" | "p" | "" => {}
            "c" => {
                let t: String = num(w.next(), "type", n)?;
                let v: Vec<i64> = w
                    .map(str::parse)
                    .collect::<std::result::Result<_, _>>()
                    .map_err(|_| invalid(format!("line {n}: bad count")))?;
                if !v.len().is_multiple_of(3) {
                    return Err(invalid(format!("line {n}: bad counts")));
                }
                let counts = out.types.entry(t).or_default();
                for c in v.chunks_exact(3) {
                    *counts.entry((c[0] as i32, c[1] as i32)).or_default() += c[2] as u32;
                }
            }
            "done" => done = true,
            "error" => return Err(invalid(format!("the export failed: {rest}"))),
            _ => return Err(invalid(format!("line {n}: unknown record {tag}"))),
        }
    }
    if out.cell <= 0.0 {
        return Err(invalid("no cells line"));
    }
    if !done {
        return Err(invalid(
            "incomplete (no 'done': DCS was closed before it finished)",
        ));
    }
    Ok(out)
}

pub(crate) const FILE: &str = "objects.bin.z";

/// Stores a map's counts (replacing earlier ones). Binary, zlib: the cell
/// size (f64), then per type its name (u16 length, bytes), the number of
/// cells (u32) and per cell ci, cj (i32) and count (u32), all little-endian.
pub fn store(dir: &Path, counts: &ObjectCounts) -> Result<()> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&counts.cell.to_le_bytes())?;
    for (t, cells) in &counts.types {
        z.write_all(&(t.len() as u16).to_le_bytes())?;
        z.write_all(t.as_bytes())?;
        z.write_all(&(cells.len() as u32).to_le_bytes())?;
        let mut sorted: Vec<_> = cells.iter().collect();
        sorted.sort();
        for (&(ci, cj), &n) in sorted {
            z.write_all(&ci.to_le_bytes())?;
            z.write_all(&cj.to_le_bytes())?;
            z.write_all(&n.to_le_bytes())?;
        }
    }
    std::fs::create_dir_all(dir)?;
    crate::write_file(&dir.join(FILE), &z.finish()?)?;
    Ok(())
}

/// A map's stored counts, if any.
pub fn load(dir: &Path, theatre: &str) -> Result<Option<ObjectCounts>> {
    let path = dir.join(FILE);
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(file).read_to_end(&mut data)?;
    let bad = || invalid(format!("{}: damaged", path.display()));
    let mut pos = 0;
    let mut take = |n: usize| -> Result<&[u8]> {
        let s = data.get(pos..pos + n).ok_or_else(bad)?;
        pos += n;
        Ok(s)
    };
    let mut out = ObjectCounts {
        theatre: theatre.to_owned(),
        cell: f64::from_le_bytes(take(8)?.try_into().unwrap()),
        types: BTreeMap::new(),
    };
    while let Ok(len) = take(2) {
        let len = u16::from_le_bytes(len.try_into().unwrap()) as usize;
        let name = String::from_utf8(take(len)?.to_vec()).map_err(|_| bad())?;
        let cells = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
        let mut counts = Counts::with_capacity(cells);
        for _ in 0..cells {
            let r = take(12)?;
            counts.insert(
                (
                    i32::from_le_bytes(r[0..4].try_into().unwrap()),
                    i32::from_le_bytes(r[4..8].try_into().unwrap()),
                ),
                u32::from_le_bytes(r[8..12].try_into().unwrap()),
            );
        }
        out.types.insert(name, counts);
    }
    Ok(Some(out))
}

/// A density map for drawing (e.g. trees per cell): values per cell, and
/// coarser levels (each level's cells 4 x 4 of the one before, averaged), so
/// that a zoomed-out image reads a few cells per pixel instead of thousands.
#[derive(Clone, Debug, Default)]
pub struct Density {
    /// Cell size of level 0 in metres.
    pub cell: f64,
    /// Per level: average value per level-0 cell, by cell of that level.
    levels: Vec<HashMap<(i32, i32), f32>>,
}

const LEVELS: usize = 4;
const FACTOR: i32 = 4;

impl Density {
    /// From values per cell of `cell` metres.
    pub fn new(cell: f64, base: HashMap<(i32, i32), f32>) -> Density {
        let mut levels = vec![base];
        for _ in 1..LEVELS {
            let mut next: HashMap<(i32, i32), f32> = HashMap::new();
            let area = (FACTOR * FACTOR) as f32;
            for (&(i, j), &v) in levels.last().unwrap() {
                *next
                    .entry((i.div_euclid(FACTOR), j.div_euclid(FACTOR)))
                    .or_default() += v / area;
            }
            levels.push(next);
        }
        Density { cell, levels }
    }

    /// Trees per cell of a map's object counts.
    pub fn trees(counts: &ObjectCounts) -> Density {
        let base = counts
            .trees()
            .into_iter()
            .map(|(c, n)| (c, n as f32))
            .collect();
        Density::new(counts.cell, base)
    }

    pub fn is_empty(&self) -> bool {
        self.levels.first().is_none_or(HashMap::is_empty)
    }

    /// Value per level-0 cell around `(x, z)`, interpolated bilinearly on
    /// the finest level whose cells are at least `resolution` metres.
    pub fn density(&self, x: f64, z: f64, resolution: f64) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        let mut level = 0;
        let mut size = self.cell;
        while level + 1 < self.levels.len() && size < resolution {
            level += 1;
            size *= FACTOR as f64;
        }
        let cells = &self.levels[level];
        let (fx, fz) = (x / size - 0.5, z / size - 0.5);
        let (i, j) = (fx.floor() as i32, fz.floor() as i32);
        let (ti, tj) = (fx - i as f64, fz - j as f64);
        let v = |i, j| f64::from(cells.get(&(i, j)).copied().unwrap_or(0.0));
        (v(i, j) * (1.0 - tj) + v(i, j + 1) * tj) * (1.0 - ti)
            + (v(i + 1, j) * (1.0 - tj) + v(i + 1, j + 1) * tj) * ti
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE_TEXT: &str = "dcsm-terrain 1\ntheatre Caucasus\nname test\nkind objects\n\
        cells 100\nids 0 1000\n\
        c EUROPEAN_BEECH 1 2 10 -1 -1 3\nc HOME1_A 1 2 1\np 500\n\
        c EUROPEAN_BEECH 1 2 5\nc TREES_1_NEW 0 0 2\ndone\n";

    #[test]
    fn reads_counts() {
        let c = parse(FILE_TEXT).unwrap();
        assert_eq!(c.theatre, "Caucasus");
        assert_eq!(c.cell, 100.0);
        assert_eq!(c.types["EUROPEAN_BEECH"][&(1, 2)], 15);
        assert_eq!(c.types["EUROPEAN_BEECH"][&(-1, -1)], 3);
        assert_eq!(c.total(), 21);
        let trees = c.trees();
        assert_eq!(trees[&(1, 2)], 15);
        assert_eq!(trees[&(0, 0)], 2);
        assert!(is_objects(FILE_TEXT));
        assert!(parse(&FILE_TEXT.replace("done\n", "")).is_err());
    }

    #[test]
    fn tree_names() {
        for t in [
            "EUROPEAN_BEECH",
            "GREEN_ASH",
            "ITALIANCYPRESS",
            "LOMBARDYPOPLAR",
            "TREES_6_NEW",
            "TREES_010_NEW",
            "CAUCASUS_FIR",
            "CYPRESS_OAK",
            "NORWAYSPRUCE",
            "HONEY_MESQUITE",
        ] {
            assert!(is_tree(t), "{t}");
        }
        for t in [
            "SHRUB",
            "HOME1_A",
            "BLK_LIGHT_POLE",
            "WIRE",
            "ANGAR_A_NEW",
            "MOST-FERMA",
            "KAMAZ-FIRE",
            "BASHNJA-STENA",
            "HOME16_BASH",
            "AVIASHTAB_NEW",
            "AIRBASE_AIRPORT_TBILISI_VISHKA_01_CRASH",
            "TELE_BASH_NEW",
            "KRAN_BASH",
        ] {
            assert!(!is_tree(t), "{t}");
        }
    }

    #[test]
    fn stores_and_loads() {
        let dir = std::env::temp_dir().join(format!("dcsm-objects-{}", std::process::id()));
        let c = parse(FILE_TEXT).unwrap();
        store(&dir, &c).unwrap();
        let back = load(&dir, "Caucasus").unwrap().unwrap();
        assert_eq!(back, c);
        assert!(load(&dir.join("none"), "Caucasus").unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn density_by_level() {
        let mut c = ObjectCounts {
            theatre: "T".into(),
            cell: 100.0,
            types: BTreeMap::new(),
        };
        let mut beech = Counts::new();
        for i in 0..4 {
            for j in 0..4 {
                beech.insert((i, j), 20);
            }
        }
        c.types.insert("EUROPEAN_BEECH".into(), beech);
        let f = Density::trees(&c);
        // Centre of a cell, fine resolution.
        assert_eq!(f.density(150.0, 150.0, 10.0), 20.0);
        // Far outside.
        assert_eq!(f.density(5000.0, 5000.0, 10.0), 0.0);
        // Level 1 (400 m cells): the 4 x 4 block averages to 20.
        assert_eq!(f.density(200.0, 200.0, 400.0), 20.0);
    }
}

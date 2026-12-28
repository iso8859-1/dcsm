//! Map features: the map objects (buildings, bridges, light poles, ...) and
//! the roads and railways of a map, exported tile by tile by the export
//! mission script (`lua/export.lua`, `features` jobs).
//!
//! The export file of a tile:
//!
//! ```text
//! dcsm-terrain 1
//! theatre Caucasus
//! name Caucasus features x-50 z+450
//! kind features
//! grid <step> <x0> <z0> <nx> <nz>          the tile: nx x nz cells of step metres
//! t <type> <life> [<min x y z> <max x y z>]  an object type, once per tile
//! o <id> <type> <x> <z> <heading>           a map object (heading in radians)
//! r <roads|railroads> <x> <z> <x> <z> ...   a route along roads or rails
//! w <ci> <cj> <bits>                        water at 10 m in a 100 m cell (see [`crate::water`])
//! done
//! ```
//!
//! Routes overlap (they are DCS's routes between neighbouring cells), so
//! [`Features::merge`] joins them into a network of lines without repeats.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;

use crate::{GridSpec, Result, invalid};

/// A type of map object.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectType {
    pub name: String,
    /// Hit points.
    pub life: f32,
    /// Bounding box relative to the object's position, in its own axes
    /// (x forward, y up, z right): min x, y, z, max x, y, z. Not every type has one.
    pub bounds: Option<[f32; 6]>,
    /// The box is DCS's own ([`crate::scene`]), not measured by the export.
    pub exact: bool,
}

impl ObjectType {
    /// A bridge (or a piece of one).
    pub fn is_bridge(&self) -> bool {
        self.name.starts_with("MOST") || self.name.starts_with("MSTIK")
    }

    /// Footprint for drawing, as [`ObjectType::bounds`] (min x, z, max x,
    /// z in the object's axes), if known.
    ///
    /// Bridges run along their z axis. Scripts get no box for them, and the
    /// measured one is far too wide (the search finds them metres off the
    /// deck). So: decks of usual widths (DCS has no figure), and spans from
    /// how far apart DCS places the pieces of long bridges (Caucasus: every
    /// 70 m, 55 m and 100 m), else the measured length less the search's
    /// overshoot (about 4 m there).
    pub fn footprint(&self) -> Option<[f32; 4]> {
        if self.exact || !self.is_bridge() {
            return self.bounds.map(|[x0, _, z0, x1, _, z1]| [x0, z0, x1, z1]);
        }
        let width: f32 = if self.name.starts_with("MOST-FERMA") {
            7.0
        } else {
            10.0
        };
        let length: f32 = match self.name.as_str() {
            "MOST(ROAD)BIG" | "MOST(ROAD)BIG_END" => 70.0,
            "MOSTIK" => 55.0,
            "MOST-FERMA" => 100.0,
            _ => match self.bounds {
                Some([_, _, z0, _, _, z1]) => (z1 - z0 - 4.0).clamp(10.0, 120.0),
                None => 30.0,
            },
        };
        Some([-width / 2.0, -length / 2.0, width / 2.0, length / 2.0])
    }
}

/// One map object.
#[derive(Clone, Debug, PartialEq)]
pub struct MapObject {
    /// DCS's id (what triggers use for map objects).
    pub id: u64,
    /// Index into [`Features::types`].
    pub kind: usize,
    pub x: f64,
    pub z: f64,
    /// Radians, clockwise from north.
    pub heading: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LineKind {
    Road,
    Railway,
}

impl LineKind {
    fn key(self) -> &'static str {
        match self {
            LineKind::Road => "roads",
            LineKind::Railway => "railroads",
        }
    }

    fn parse(s: &str) -> Option<LineKind> {
        match s {
            "roads" => Some(LineKind::Road),
            "railroads" => Some(LineKind::Railway),
            _ => None,
        }
    }
}

/// A road or railway: points (x, z).
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: LineKind,
    /// A farm track or ramp (known only from the map's files).
    pub minor: bool,
    pub points: Vec<(f64, f64)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Features {
    pub types: Vec<ObjectType>,
    pub objects: Vec<MapObject>,
    pub lines: Vec<Line>,
}

/// A complete export of one tile.
#[derive(Debug)]
pub struct FeatureExport {
    pub theatre: String,
    pub name: String,
    /// The tile: `nx` x `nz` cells.
    pub area: GridSpec,
    pub features: Features,
    /// Water at 10 m: cell `(ci, cj)` and its bits (stored apart, see
    /// [`crate::water`]).
    pub water: Vec<(i32, i32, u128)>,
}

fn num<T: std::str::FromStr>(s: Option<&str>, what: &str, line: usize) -> Result<T> {
    s.and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid(format!("line {line}: bad {what}")))
}

/// Reads a feature export file (or the cache's form of one, which has no header).
pub fn parse(text: &str) -> Result<FeatureExport> {
    let mut theatre = String::new();
    let mut name = String::new();
    let mut area = None;
    let mut done = false;
    let mut f = Features::default();
    let mut water = Vec::new();
    let mut type_index: HashMap<String, usize> = HashMap::new();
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
            "theatre" => theatre = rest.trim().to_owned(),
            "name" => name = rest.trim().to_owned(),
            "kind" => {
                if rest.trim() != "features" {
                    return Err(invalid(format!("not a features export: kind {rest}")));
                }
            }
            "grid" => {
                area = Some(GridSpec {
                    step: num(w.next(), "grid", n)?,
                    x0: num(w.next(), "grid", n)?,
                    z0: num(w.next(), "grid", n)?,
                    nx: num(w.next(), "grid", n)?,
                    nz: num(w.next(), "grid", n)?,
                })
            }
            "t" => {
                let t: String = num(w.next(), "type", n)?;
                let life = num(w.next(), "life", n)?;
                let rest: Vec<f32> = w.map(|v| v.parse().unwrap_or(0.0)).collect();
                let bounds = <[f32; 6]>::try_from(rest.as_slice()).ok();
                // The size may follow the type's first objects (measured
                // after their search box).
                match type_index.get(&t) {
                    Some(&k) => {
                        f.types[k].life = life;
                        f.types[k].bounds = f.types[k].bounds.or(bounds);
                    }
                    None => {
                        type_index.insert(t.clone(), f.types.len());
                        f.types.push(ObjectType {
                            name: t,
                            life,
                            bounds,
                            exact: false,
                        });
                    }
                }
            }
            "o" => {
                let id = num(w.next(), "object id", n)?;
                let t: String = num(w.next(), "object type", n)?;
                let kind = match type_index.get(&t) {
                    Some(k) => *k,
                    None => {
                        type_index.insert(t.clone(), f.types.len());
                        f.types.push(ObjectType {
                            name: t,
                            life: 0.0,
                            bounds: None,
                            exact: false,
                        });
                        f.types.len() - 1
                    }
                };
                f.objects.push(MapObject {
                    id,
                    kind,
                    x: num(w.next(), "object x", n)?,
                    z: num(w.next(), "object z", n)?,
                    heading: num(w.next(), "object heading", n)?,
                });
            }
            "r" => {
                let kind = w
                    .next()
                    .and_then(LineKind::parse)
                    .ok_or_else(|| invalid(format!("line {n}: bad route kind")))?;
                let v: Vec<f64> = w
                    .map(|v| v.parse())
                    .collect::<std::result::Result<_, _>>()
                    .map_err(|_| invalid(format!("line {n}: bad route point")))?;
                let points: Vec<(f64, f64)> = v.chunks_exact(2).map(|c| (c[0], c[1])).collect();
                if points.len() >= 2 {
                    f.lines.push(Line {
                        kind,
                        minor: false,
                        points,
                    });
                }
            }
            "w" => {
                let ci = num(w.next(), "water cell", n)?;
                let cj = num(w.next(), "water cell", n)?;
                let bits = w
                    .next()
                    .and_then(crate::water::parse_bits)
                    .ok_or_else(|| invalid(format!("line {n}: bad water bits")))?;
                water.push((ci, cj, bits));
            }
            "done" => done = true,
            "error" => return Err(invalid(format!("the export failed: {rest}"))),
            "" => {}
            _ => return Err(invalid(format!("line {n}: unknown record {tag}"))),
        }
    }
    let area = area.ok_or_else(|| invalid("no grid line"))?;
    if !done {
        return Err(invalid(
            "incomplete (no 'done': DCS was closed before it finished)",
        ));
    }
    Ok(FeatureExport {
        theatre,
        name,
        area,
        features: f,
        water,
    })
}

/// Whether an export file is a features export (by its `kind` line).
pub fn is_features(text: &str) -> bool {
    text.lines().take(6).any(|l| l.trim() == "kind features")
}

impl FeatureExport {
    /// The cache's form: the file without theatre and name.
    fn to_text(&self) -> String {
        let a = &self.area;
        let f = &self.features;
        let mut s = format!(
            "dcsm-terrain 1\nkind features\ngrid {} {} {} {} {}\n",
            a.step, a.x0, a.z0, a.nx, a.nz
        );
        for t in &f.types {
            s.push_str(&format!("t {} {}", t.name, t.life));
            if let Some(b) = t.bounds {
                for v in b {
                    s.push_str(&format!(" {v}"));
                }
            }
            s.push('\n');
        }
        for o in &f.objects {
            s.push_str(&format!(
                "o {} {} {:.1} {:.1} {:.4}\n",
                o.id, f.types[o.kind].name, o.x, o.z, o.heading
            ));
        }
        for l in &f.lines {
            s.push_str("r ");
            s.push_str(l.kind.key());
            for (x, z) in &l.points {
                s.push_str(&format!(" {x:.1} {z:.1}"));
            }
            s.push('\n');
        }
        s.push_str("done\n");
        s
    }
}

/// Cache file of a tile, in `<theatre>/features/`.
fn file_name(area: &GridSpec) -> String {
    format!("x{}_z{}_{}.txt.z", area.x0, area.z0, area.step)
}

/// Whether the tile of `area` is stored.
pub fn has_tile(dir: &Path, area: &GridSpec) -> bool {
    dir.join("features").join(file_name(area)).exists()
}

/// Stores a tile's features (replacing an earlier export of the same tile).
pub fn store(dir: &Path, export: &FeatureExport) -> Result<()> {
    let dir = dir.join("features");
    std::fs::create_dir_all(&dir)?;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(export.to_text().as_bytes())?;
    crate::write_file(&dir.join(file_name(&export.area)), &z.finish()?)?;
    Ok(())
}

/// All stored tiles of a map, merged (empty without any). Roads and
/// railways read from the map's files take the place of the exported ones.
pub fn load(dir: &Path) -> Result<Features> {
    let lines = load_network(&dir.join(LINES_FILE), LINES_VERSION);
    let dir = dir.join("features");
    let mut parts = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Features {
                lines: lines.unwrap_or_default(),
                ..Features::default()
            });
        }
        Err(e) => return Err(e.into()),
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".txt.z"))
        .collect();
    paths.sort();
    // The tiles as they are now: the stored network is for these.
    let mut stamp = format!("{NETWORK_VERSION}");
    for p in &paths {
        let m = std::fs::metadata(p)?;
        let modified = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        stamp.push_str(&format!(" {name}:{}:{modified}", m.len()));
    }
    for p in paths {
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(std::fs::File::open(&p)?).read_to_string(&mut text)?;
        let e = parse(&text).map_err(|e| invalid(format!("{}: {e}", p.display())))?;
        parts.push(e.features);
    }
    if let Some(lines) = lines {
        let mut f = Features::merge_objects(parts).0;
        f.lines = lines;
        return Ok(f);
    }
    let network_file = dir.join(NETWORK_FILE);
    if let Some(lines) = load_network(&network_file, &stamp) {
        let mut f = Features::merge_objects(parts).0;
        f.lines = lines;
        return Ok(f);
    }
    let f = Features::merge(parts);
    // Only a cache: if it cannot be written, the next load merges again.
    let _ = store_network(&network_file, &stamp, &f.lines);
    Ok(f)
}

/// The merged network of the tiles (merging takes seconds), with the
/// tiles it was made from.
const NETWORK_FILE: &str = "network.bin.z";
/// Changes when merging changes (so that stored networks are remade).
const NETWORK_VERSION: u32 = 2;

/// Roads and railways read from the map's files, in the map's folder.
const LINES_FILE: &str = "lines.bin.z";
const LINES_VERSION: &str = "rn4 1";

/// Stores a map's roads and railways, read from its files.
pub(crate) fn store_lines(dir: &Path, lines: &[Line]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    store_network(&dir.join(LINES_FILE), LINES_VERSION, lines)
}

/// Whether they are stored.
pub(crate) fn has_lines(dir: &Path) -> bool {
    dir.join(LINES_FILE).exists()
}

fn store_network(path: &Path, stamp: &str, lines: &[Line]) -> Result<()> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&(stamp.len() as u32).to_le_bytes())?;
    z.write_all(stamp.as_bytes())?;
    for l in lines {
        z.write_all(&[matches!(l.kind, LineKind::Railway) as u8 | (l.minor as u8) << 1])?;
        z.write_all(&(l.points.len() as u32).to_le_bytes())?;
        for &(x, zz) in &l.points {
            z.write_all(&x.to_le_bytes())?;
            z.write_all(&zz.to_le_bytes())?;
        }
    }
    crate::write_file(path, &z.finish()?)?;
    Ok(())
}

/// The stored network, if made from the tiles of `stamp`.
fn load_network(path: &Path, stamp: &str) -> Option<Vec<Line>> {
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(std::fs::File::open(path).ok()?)
        .read_to_end(&mut data)
        .ok()?;
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = data.get(at..at + n)?;
        at += n;
        Some(s)
    };
    let n = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    if take(n)? != stamp.as_bytes() {
        return None;
    }
    let mut lines = Vec::new();
    while let Some(k) = take(1) {
        let minor = k[0] & 2 != 0;
        let kind = if k[0] & 1 == 1 {
            LineKind::Railway
        } else {
            LineKind::Road
        };
        let n = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        let mut points = Vec::with_capacity(n);
        for _ in 0..n {
            let x = f64::from_le_bytes(take(8)?.try_into().ok()?);
            let z = f64::from_le_bytes(take(8)?.try_into().ok()?);
            points.push((x, z));
        }
        lines.push(Line {
            kind,
            minor,
            points,
        });
    }
    Some(lines)
}

/// Lines are simplified to within this many metres.
const TOLERANCE: f64 = 1.5;

impl Features {
    /// Joins tiles: object types by name, objects by id, and the routes into
    /// one network of lines (shared stretches once, simplified).
    pub fn merge(parts: Vec<Features>) -> Features {
        let (mut out, routes) = Features::merge_objects(parts);
        out.lines = network(&routes);
        out
    }

    /// Object types and objects joined; the routes of all parts.
    /// Takes the objects of the map's files, which are complete, in place
    /// of the exported ones. Only types the files do not have (DCS puts some
    /// vehicles and shelters on airfields itself) stay as exported.
    pub(crate) fn use_placed(&mut self, placed: Features) {
        let known: HashSet<String> = placed.types.iter().map(|t| t.name.to_lowercase()).collect();
        let mut out = placed;
        let mut kinds: HashMap<usize, usize> = HashMap::new();
        for o in &self.objects {
            let t = &self.types[o.kind];
            let kind = match kinds.get(&o.kind) {
                Some(&k) => k,
                None => {
                    let k = if known.contains(&t.name.to_lowercase()) {
                        usize::MAX
                    } else {
                        out.types.push(t.clone());
                        out.types.len() - 1
                    };
                    kinds.insert(o.kind, k);
                    k
                }
            };
            if kind != usize::MAX {
                out.objects.push(MapObject { kind, ..o.clone() });
            }
        }
        self.types = out.types;
        self.objects = out.objects;
    }

    fn merge_objects(parts: Vec<Features>) -> (Features, Vec<Line>) {
        let mut out = Features::default();
        let mut type_index: HashMap<String, usize> = HashMap::new();
        let mut ids = HashSet::new();
        let mut routes = Vec::new();
        for p in parts {
            for o in p.objects {
                if !ids.insert(o.id) {
                    continue;
                }
                let t = &p.types[o.kind];
                let kind = *type_index.entry(t.name.clone()).or_insert_with(|| {
                    out.types.push(t.clone());
                    out.types.len() - 1
                });
                out.objects.push(MapObject { kind, ..o });
            }
            routes.extend(p.lines);
        }
        (out, routes)
    }
}

/// Routes within this many metres of a line are the same road or railway.
/// DCS gives the same stretch with slightly different points in different
/// routes; and its road routes are driving paths, in the right-hand lane of
/// each direction (3 to 5 m apart). Double tracks are 4 to 5 m apart.
const SNAP_ROAD: f64 = 5.5;
const SNAP_RAIL: f64 = 1.5;
/// The largest of them (for the search cells).
const SNAP_MAX: f64 = 5.5;
/// Routes are split into steps of at most this many metres to be joined.
const STEP: f64 = 10.0;
/// A new point this close along a line to one of its points takes that one.
const NEAR_NODE: f64 = 4.0;

/// A network of lines being built: points, and which are joined.
struct Graph {
    snap: f64,
    at: Vec<(f64, f64)>,
    next: Vec<Vec<u32>>,
    /// Points by cell of STEP + SNAP_MAX metres.
    cells: HashMap<(i64, i64), Vec<u32>>,
}

impl Graph {
    const CELL: f64 = STEP + SNAP_MAX;

    fn new(snap: f64) -> Graph {
        Graph {
            snap,
            at: Vec::new(),
            next: Vec::new(),
            cells: HashMap::new(),
        }
    }

    fn cell(p: (f64, f64)) -> (i64, i64) {
        (
            (p.0 / Self::CELL).floor() as i64,
            (p.1 / Self::CELL).floor() as i64,
        )
    }

    fn add_point(&mut self, p: (f64, f64)) -> u32 {
        let n = self.at.len() as u32;
        self.at.push(p);
        self.next.push(Vec::new());
        self.cells.entry(Self::cell(p)).or_default().push(n);
        n
    }

    fn join(&mut self, a: u32, b: u32) {
        if a != b && !self.next[a as usize].contains(&b) {
            self.next[a as usize].push(b);
            self.next[b as usize].push(a);
        }
    }

    fn unjoin(&mut self, a: u32, b: u32) {
        self.next[a as usize].retain(|&n| n != b);
        self.next[b as usize].retain(|&n| n != a);
    }

    /// The point of the network for `p`: an existing one within the snap
    /// distance, or one on an existing line within it (splitting the line),
    /// or a new one.
    fn point(&mut self, p: (f64, f64)) -> u32 {
        let snap = self.snap;
        let (ci, cj) = Self::cell(p);
        let dist = |q: (f64, f64)| ((q.0 - p.0).powi(2) + (q.1 - p.1).powi(2)).sqrt();
        let mut best_node: Option<(f64, u32)> = None;
        // Lines: (distance, a, b, point on the line).
        let mut best_line: Option<(f64, u32, u32, (f64, f64))> = None;
        for di in -1..=1 {
            for dj in -1..=1 {
                let Some(list) = self.cells.get(&(ci + di, cj + dj)) else {
                    continue;
                };
                for &a in list {
                    let pa = self.at[a as usize];
                    let d = dist(pa);
                    if d <= snap && best_node.is_none_or(|b| d < b.0) {
                        best_node = Some((d, a));
                    }
                    // Lines are at most STEP long: one of their ends is in
                    // the cells searched.
                    for &b in &self.next[a as usize] {
                        if b < a && self.cells_near(ci, cj, self.at[b as usize]) {
                            continue; // seen from b
                        }
                        let pb = self.at[b as usize];
                        let (dx, dz) = (pb.0 - pa.0, pb.1 - pa.1);
                        let l2 = dx * dx + dz * dz;
                        if l2 == 0.0 {
                            continue;
                        }
                        let t = (((p.0 - pa.0) * dx + (p.1 - pa.1) * dz) / l2).clamp(0.0, 1.0);
                        let q = (pa.0 + t * dx, pa.1 + t * dz);
                        let d = dist(q);
                        if d <= snap && best_line.is_none_or(|l| d < l.0) {
                            best_line = Some((d, a, b, q));
                        }
                    }
                }
            }
        }
        if let Some((_, n)) = best_node {
            return n;
        }
        if let Some((_, a, b, q)) = best_line {
            let along = |n: u32| {
                let pn = self.at[n as usize];
                ((pn.0 - q.0).powi(2) + (pn.1 - q.1).powi(2)).sqrt()
            };
            let (da, db) = (along(a), along(b));
            if da.min(db) <= NEAR_NODE {
                return if da <= db { a } else { b };
            }
            let n = self.add_point(q);
            self.unjoin(a, b);
            self.join(a, n);
            self.join(n, b);
            return n;
        }
        self.add_point(p)
    }

    /// Whether `q` is in the cells searched around cell (ci, cj).
    fn cells_near(&self, ci: i64, cj: i64, q: (f64, f64)) -> bool {
        let (qi, qj) = Self::cell(q);
        (qi - ci).abs() <= 1 && (qj - cj).abs() <= 1
    }

    /// Whether `a` and `b` are already connected through a few points
    /// along the straight line between them (within the snap distance).
    fn connected(&self, a: u32, b: u32) -> bool {
        let (pa, pb) = (self.at[a as usize], self.at[b as usize]);
        let (dx, dz) = (pb.0 - pa.0, pb.1 - pa.1);
        let l2 = dx * dx + dz * dz;
        let beside = |n: u32| {
            let p = self.at[n as usize];
            let t = if l2 == 0.0 {
                0.0
            } else {
                ((p.0 - pa.0) * dx + (p.1 - pa.1) * dz) / l2
            };
            let (qx, qz) = (pa.0 + t.clamp(0.0, 1.0) * dx, pa.1 + t.clamp(0.0, 1.0) * dz);
            (-0.01..=1.01).contains(&t)
                && ((p.0 - qx).powi(2) + (p.1 - qz).powi(2)).sqrt() <= self.snap
        };
        let mut frontier = vec![a];
        let mut seen = vec![a];
        for _ in 0..6 {
            let mut next = Vec::new();
            for &n in &frontier {
                for &m in &self.next[n as usize] {
                    if m == b {
                        return true;
                    }
                    if !seen.contains(&m) && beside(m) {
                        seen.push(m);
                        next.push(m);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        false
    }

    /// Adds a route: its points every STEP metres or closer, each joined
    /// to the network (unless already connected).
    fn add_route(&mut self, points: &[(f64, f64)]) {
        let mut prev: Option<u32> = None;
        let mut visit = |g: &mut Graph, p: (f64, f64)| {
            let n = g.point(p);
            if let Some(m) = prev
                && m != n
                && !g.connected(m, n)
            {
                g.join(m, n);
            }
            prev = Some(n);
        };
        for (k, w) in points.windows(2).enumerate() {
            if k == 0 {
                visit(self, w[0]);
            }
            let len = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
            let steps = (len / STEP).ceil().max(1.0) as usize;
            for s in 1..=steps {
                let t = s as f64 / steps as f64;
                visit(
                    self,
                    (
                        w[0].0 + (w[1].0 - w[0].0) * t,
                        w[0].1 + (w[1].1 - w[0].1) * t,
                    ),
                );
            }
        }
    }

    /// The network as lines between ends and junctions (and loops), simplified.
    fn lines(&self, kind: LineKind) -> Vec<Line> {
        let key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
        let mut used: HashSet<(u32, u32)> = HashSet::new();
        let mut out = Vec::new();
        let walk = |start: u32, first: u32, used: &mut HashSet<(u32, u32)>| {
            let mut pts = vec![self.at[start as usize]];
            let (mut prev, mut cur) = (start, first);
            used.insert(key(prev, cur));
            loop {
                pts.push(self.at[cur as usize]);
                let ns = &self.next[cur as usize];
                if ns.len() != 2 {
                    break;
                }
                let n = if ns[0] == prev { ns[1] } else { ns[0] };
                if !used.insert(key(cur, n)) {
                    break;
                }
                (prev, cur) = (cur, n);
            }
            Line {
                kind,
                minor: false,
                points: simplify(&pts, TOLERANCE),
            }
        };
        let n = self.at.len() as u32;
        let starts = (0..n)
            .filter(|&a| !self.next[a as usize].is_empty() && self.next[a as usize].len() != 2);
        for s in starts.chain(0..n) {
            for &m in &self.next[s as usize] {
                if !used.contains(&key(s, m)) {
                    out.push(walk(s, m, &mut used));
                }
            }
        }
        out
    }
}

/// The routes as a network: every stretch once (routes within the snap
/// distance of each other joined), lines broken at junctions.
fn network(routes: &[Line]) -> Vec<Line> {
    let mut out = Vec::new();
    for kind in [LineKind::Road, LineKind::Railway] {
        let mut g = Graph::new(match kind {
            LineKind::Road => SNAP_ROAD,
            LineKind::Railway => SNAP_RAIL,
        });
        for r in routes.iter().filter(|r| r.kind == kind) {
            g.add_route(&r.points);
        }
        out.extend(g.lines(kind));
    }
    out
}

/// Douglas-Peucker: `points` within `tolerance` metres.
pub fn simplify(points: &[(f64, f64)], tolerance: f64) -> Vec<(f64, f64)> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (ax, az) = points[a];
        let (bx, bz) = points[b];
        let (dx, dz) = (bx - ax, bz - az);
        let len = (dx * dx + dz * dz).sqrt();
        let (mut worst, mut far) = (0, 0.0);
        for (i, &(px, pz)) in points.iter().enumerate().take(b).skip(a + 1) {
            let d = if len == 0.0 {
                ((px - ax).powi(2) + (pz - az).powi(2)).sqrt()
            } else {
                ((px - ax) * dz - (pz - az) * dx).abs() / len
            };
            if d > far {
                (worst, far) = (i, d);
            }
        }
        if far > tolerance {
            keep[worst] = true;
            stack.push((a, worst));
            stack.push((worst, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(p, _)| *p)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_footprints() {
        let t = |name: &str, bounds| ObjectType {
            name: name.into(),
            life: 1.0,
            bounds,
            exact: false,
        };
        // Long bridges: the pieces' spacing; across, a deck.
        assert_eq!(
            t("MOST(ROAD)BIG", Some([-38.0, 0.0, -64.0, 38.0, 0.0, 64.0])).footprint(),
            Some([-5.0, -35.0, 5.0, 35.0])
        );
        assert_eq!(
            t("MOST(ROAD)BIG_END", None).footprint(),
            Some([-5.0, -35.0, 5.0, 35.0])
        );
        // Others: the measured length less the overshoot.
        assert_eq!(
            t("MSTIK", Some([-11.0, 0.0, -29.0, 11.0, 0.0, 29.0])).footprint(),
            Some([-5.0, -27.0, 5.0, 27.0])
        );
        // Not bridges: the box.
        assert_eq!(
            t("HOUSE", Some([-4.0, 0.0, -6.0, 4.0, 5.0, 6.0])).footprint(),
            Some([-4.0, -6.0, 4.0, 6.0])
        );
        assert_eq!(t("POLE", None).footprint(), None);
        // DCS's own box needs no estimate.
        let mut exact = t("MSTIK", Some([-6.0, -32.6, -27.8, 6.0, 1.5, 27.7]));
        exact.exact = true;
        assert_eq!(exact.footprint(), Some([-6.0, -27.8, 6.0, 27.7]));
    }

    const TILE: &str = "dcsm-terrain 1\ntheatre Caucasus\nname test\nkind features\n\
        grid 1000 0 0 2 2\n\
        t HOME1_A 150 -5 0 -4 5 8 4\nt BLK_LIGHT_POLE 3\n\
        o 101 HOME1_A 100.0 200.0 0.5\no 102 BLK_LIGHT_POLE 110.0 210.0 0\n\
        o 104 MOST(ROAD)SMALL 120.0 220.0 0\nt MOST(ROAD)SMALL 500 -20 0 -4 20 0 4\n\
        r roads 0 0 0 500 0 1000\nr roads 0 500 0 1000 0 1500\n\
        r roads 0 1000 500 1000\nr railroads 10 0 10 2000\n\
        w -1 2 0\nw -1 3 008002000000000000000000000000\ndone\n";

    #[test]
    fn reads_a_tile() {
        let e = parse(TILE).unwrap();
        assert_eq!(e.theatre, "Caucasus");
        assert_eq!((e.area.nx, e.area.step), (2, 1000.0));
        let f = &e.features;
        assert_eq!(f.types.len(), 3);
        assert_eq!(f.types[0].bounds, Some([-5.0, 0.0, -4.0, 5.0, 8.0, 4.0]));
        assert_eq!(f.types[1].bounds, None);
        // A size after the type's first object.
        assert_eq!(f.types[2].bounds, Some([-20.0, 0.0, -4.0, 20.0, 0.0, 4.0]));
        assert_eq!(f.types[2].life, 500.0);
        assert_eq!(f.objects[0].id, 101);
        assert_eq!(f.lines.len(), 4);
        assert_eq!(e.water, vec![(-1, 2, 0), (-1, 3, 1 << 3 | 1 << 11)]);
        assert!(parse(&TILE.replace("done\n", "")).is_err());
        assert!(is_features(TILE));
    }

    #[test]
    fn routes_become_a_network() {
        let f = Features::merge(vec![parse(TILE).unwrap().features]);
        let roads: Vec<&Line> = f
            .lines
            .iter()
            .filter(|l| l.kind == LineKind::Road)
            .collect();
        // A straight road 0..1500 with a branch at 1000: three stretches
        // (the overlap 500..1000 once), straight ones simplified to their ends.
        assert_eq!(roads.len(), 3, "{roads:?}");
        let mut ends: Vec<Vec<(f64, f64)>> = roads.iter().map(|l| l.points.clone()).collect();
        for e in &mut ends {
            e.sort_by(|a, b| a.partial_cmp(b).unwrap());
        }
        ends.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(
            ends,
            [
                vec![(0.0, 0.0), (0.0, 1000.0)],
                vec![(0.0, 1000.0), (0.0, 1500.0)],
                vec![(0.0, 1000.0), (500.0, 1000.0)],
            ]
        );
        assert_eq!(
            f.lines
                .iter()
                .filter(|l| l.kind == LineKind::Railway)
                .count(),
            1
        );
    }

    #[test]
    fn close_routes_are_one_line() {
        let line = |kind, points: Vec<(f64, f64)>| Line {
            kind,
            minor: false,
            points,
        };
        // The same track from two routes, 0.4 m apart, with other points; a
        // second track 4.5 m beside it. And a road with a route in each lane
        // (3.5 m apart): one road.
        let rail = LineKind::Railway;
        let road = LineKind::Road;
        let lines = network(&[
            line(rail, vec![(0.0, 0.0), (300.0, 0.0)]),
            line(rail, vec![(17.0, 0.4), (151.0, 0.3), (280.0, -0.2)]),
            line(rail, vec![(50.0, 4.5), (250.0, 4.5)]),
            line(road, vec![(0.0, 100.0), (300.0, 100.0)]),
            line(road, vec![(300.0, 103.5), (0.0, 103.5)]),
        ]);
        let length: f64 = lines
            .iter()
            .map(|l| {
                l.points
                    .windows(2)
                    .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                    .sum::<f64>()
            })
            .sum();
        assert!((length - 800.0).abs() < 2.0, "{length} {lines:?}");
    }

    #[test]
    fn tiles_merge_without_repeats() {
        let a = parse(TILE).unwrap();
        let b = parse(&TILE.replace("o 102 BLK_LIGHT_POLE", "o 103 BLK_LIGHT_POLE")).unwrap();
        let f = Features::merge(vec![a.features, b.features]);
        // 101 and 104 are in both; 102 and 103 once each; types once.
        assert_eq!(f.objects.len(), 4);
        assert_eq!(f.types.len(), 3);
    }

    #[test]
    fn stores_and_loads() {
        let dir = std::env::temp_dir().join(format!("dcsm-features-{}", std::process::id()));
        let e = parse(TILE).unwrap();
        store(&dir, &e).unwrap();
        let f = load(&dir).unwrap();
        assert!(dir.join("features").join(NETWORK_FILE).exists());
        // Again: the stored network.
        let again = load(&dir).unwrap();
        assert_eq!(again.lines, f.lines);
        assert_eq!(again.objects, f.objects);
        assert_eq!(f.objects.len(), 3);
        assert_eq!(f.types[2].bounds, Some([-20.0, 0.0, -4.0, 20.0, 0.0, 4.0]));
        assert_eq!(f.types[0].name, "HOME1_A");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

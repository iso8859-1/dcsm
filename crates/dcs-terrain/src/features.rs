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

use std::collections::{BTreeMap, HashMap, HashSet};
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
                    f.lines.push(Line { kind, points });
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

/// Stores a tile's features (replacing an earlier export of the same tile).
pub fn store(dir: &Path, export: &FeatureExport) -> Result<()> {
    let dir = dir.join("features");
    std::fs::create_dir_all(&dir)?;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(export.to_text().as_bytes())?;
    std::fs::write(dir.join(file_name(&export.area)), z.finish()?)?;
    Ok(())
}

/// All stored tiles of a map, merged (empty without any).
pub fn load(dir: &Path) -> Result<Features> {
    let dir = dir.join("features");
    let mut parts = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Features::default()),
        Err(e) => return Err(e.into()),
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".txt.z"))
        .collect();
    paths.sort();
    for p in paths {
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(std::fs::File::open(&p)?).read_to_string(&mut text)?;
        let e = parse(&text).map_err(|e| invalid(format!("{}: {e}", p.display())))?;
        parts.push(e.features);
    }
    Ok(Features::merge(parts))
}

/// Points closer than this are the same point of the network.
const SNAP: f64 = 1.0;
/// Lines are simplified to within this many metres.
const TOLERANCE: f64 = 1.5;

impl Features {
    /// Joins tiles: object types by name, objects by id, and the routes into
    /// one network of lines (shared stretches once, simplified).
    pub fn merge(parts: Vec<Features>) -> Features {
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
        out.lines = network(&routes);
        out
    }
}

type Node = (i64, i64);

fn node(p: (f64, f64)) -> Node {
    ((p.0 / SNAP).round() as i64, (p.1 / SNAP).round() as i64)
}

/// The routes as a network: every stretch once, lines broken at junctions.
fn network(routes: &[Line]) -> Vec<Line> {
    let mut out = Vec::new();
    for kind in [LineKind::Road, LineKind::Railway] {
        // Undirected edges between snapped points, and where each point is.
        let mut edges: HashSet<(Node, Node)> = HashSet::new();
        let mut at: HashMap<Node, (f64, f64)> = HashMap::new();
        for r in routes.iter().filter(|r| r.kind == kind) {
            for w in r.points.windows(2) {
                let (a, b) = (node(w[0]), node(w[1]));
                at.entry(a).or_insert(w[0]);
                at.entry(b).or_insert(w[1]);
                if a != b {
                    edges.insert(if a < b { (a, b) } else { (b, a) });
                }
            }
        }
        let mut next: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
        for (a, b) in &edges {
            next.entry(*a).or_default().push(*b);
            next.entry(*b).or_default().push(*a);
        }
        let mut used: HashSet<(Node, Node)> = HashSet::new();
        let key = |a: Node, b: Node| if a < b { (a, b) } else { (b, a) };
        let walk = |start: Node, first: Node, used: &mut HashSet<(Node, Node)>| {
            let mut pts = vec![at[&start]];
            let (mut prev, mut cur) = (start, first);
            used.insert(key(prev, cur));
            loop {
                pts.push(at[&cur]);
                let ns = &next[&cur];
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
                points: simplify(&pts, TOLERANCE),
            }
        };
        // From ends and junctions, then what is left (loops).
        let starts: Vec<Node> = next
            .iter()
            .filter(|(_, ns)| ns.len() != 2)
            .map(|(n, _)| *n)
            .collect();
        for s in starts.iter().chain(next.keys().collect::<Vec<_>>()) {
            for n in next[s].clone() {
                if !used.contains(&key(*s, n)) {
                    out.push(walk(*s, n, &mut used));
                }
            }
        }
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
        assert_eq!(f.objects.len(), 3);
        assert_eq!(f.types[2].bounds, Some([-20.0, 0.0, -4.0, 20.0, 0.0, 4.0]));
        assert_eq!(f.types[0].name, "HOME1_A");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! A map's scene file (`Scenes/<map>.scn5`), read from the user's own DCS
//! install: the exact box of every object type, and every object placed.
//!
//! The sizes the map features export measures are estimates: DCS's object
//! search finds an object from metres away, and gives none for bridges.
//!
//! The metadata starts with a version (u32), the type names (count and
//! strings, in lower case) and one box per type: count, then min x, y, z,
//! max x, y, z (f32; x forward, y up, z right).
//!
//! The objects follow in groups of up to 8192, each with a placement matrix
//! (16 x f64, only moved), its box and streams: `P` (position, 3 x f32),
//! `TYPE_OPTIONS` (type index and options, u16 each) and `AXIS` (the forward
//! and up axes, 6 x u16 from -1 to 1). DCS's id of an object, which triggers
//! use, follows from where it is: see [`FIRST_ID`].

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;

use crate::features::{Features, MapObject, ObjectType};
use crate::landscape::{self, Landscape, Stream, f32_at, str_at, stream_at, u32_at};
use crate::models::Models;
use crate::objects::ObjectCounts;
use crate::{Result, invalid};

pub(crate) const SIZES: &str = "sizes.txt";
/// Object types a map can have, at most (Cold War Germany: 12,761).
const MAX_TYPES: usize = 1_000_000;

/// Boxes by type name in lower case, as [`crate::features::ObjectType::bounds`].
pub type Sizes = HashMap<String, [f32; 6]>;

/// DCS's id of object `i` of group `g`: `FIRST_ID + g * GROUP + i`.
const FIRST_ID: u64 = 0x430_0000;
const GROUP: usize = 8192;
/// Where a group's matrix and box start, before its first stream.
const MATRIX: usize = 172;
const BOX: usize = 40;

/// The type names (lower case) with their boxes, and where the objects start.
type Types = (Vec<(String, [f32; 6])>, usize);

/// An opened scene file.
pub struct Scene {
    file: Landscape,
    types: Vec<(String, [f32; 6])>,
    groups: Vec<GroupAt>,
}

/// Where a group's data is.
struct GroupAt {
    /// Position of the group (x, y, z).
    origin: [f64; 3],
    /// Box of its objects' positions: min x, y, z, max x, y, z.
    area: [f32; 6],
    points: Stream,
    kinds: Stream,
    axes: Stream,
}

impl Scene {
    /// Opens the scene of a map, from its folder in the DCS install.
    pub fn open(terrain: &Path) -> Result<Scene> {
        Scene::open_file(&landscape::file_in(terrain, "Scenes", "scn5")?)
    }

    fn open_file(path: &Path) -> Result<Scene> {
        let file = Landscape::open(path, "landscape5::Scene5File")?;
        let (types, end) = parse(&file.meta, file.body).ok_or_else(|| {
            invalid(format!(
                "{}: the object types are not stored as expected",
                path.display()
            ))
        })?;
        // Each group has the stream `P` of 12-byte positions first.
        let mark = [
            &1u32.to_le_bytes()[..],
            &1u32.to_le_bytes(),
            b"P\x02\0\x0c\0",
        ]
        .concat();
        let mut groups = Vec::new();
        for at in memchr::memmem::find_iter(&file.meta[end..], &mark) {
            let g = group_at(&file.meta, end + at).ok_or_else(|| {
                invalid(format!(
                    "{}: object group {} is not stored as expected",
                    path.display(),
                    groups.len()
                ))
            })?;
            groups.push(g);
        }
        Ok(Scene {
            file,
            types,
            groups,
        })
    }

    /// The sizes of the object types.
    pub fn sizes(&self) -> Sizes {
        // Unused types and lights have no size.
        self.types
            .iter()
            .filter(|(_, b)| b[3] - b[0] > 0.01 && b[5] - b[2] > 0.01)
            .cloned()
            .collect()
    }

    /// The scene for reading small areas of it: without the file's metadata.
    pub fn things(self, models: &Models) -> Things {
        let types = self
            .types
            .iter()
            .map(|(name, bounds)| {
                let model = models.get(name).copied().unwrap_or_default();
                Thing {
                    name: script_name(name),
                    life: model.life,
                    bounds: *bounds,
                    look: look(name, bounds, &model),
                }
            })
            .collect();
        Things {
            file: Landscape {
                meta: Vec::new(),
                ..self.file
            },
            groups: self.groups,
            types,
        }
    }

    /// The objects DCS's object search returns, and the trees per cell of
    /// `cell` metres.
    pub fn objects(&self, models: &Models, cell: f64) -> Result<(Features, ObjectCounts)> {
        let find = |keep: &dyn Fn(&str) -> bool| -> Vec<bool> {
            self.types.iter().map(|(n, _)| keep(n)).collect()
        };
        let model = |n: &str| models.get(n).copied().unwrap_or_default();
        let wanted = find(&|n| model(n).building);
        let trees = find(&|n| model(n).plant && is_tall(n));
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(8);
        let size = self.groups.len().div_ceil(threads).max(1);
        let parts = std::thread::scope(|s| {
            let jobs: Vec<_> = self
                .groups
                .chunks(size)
                .enumerate()
                .map(|(n, groups)| {
                    let (wanted, trees) = (&wanted, &trees);
                    s.spawn(move || self.read_groups(groups, n * size, wanted, trees, cell))
                })
                .collect();
            jobs.into_iter()
                .map(|j| j.join().expect("a reader stopped"))
                .collect::<Result<Vec<_>>>()
        })?;
        // The types that occur, by their index in the file.
        let mut kinds: HashMap<usize, usize> = HashMap::new();
        let mut out = Features::default();
        let mut cells: BTreeMap<String, crate::objects::Counts> = BTreeMap::new();
        for (objects, counts) in parts {
            for mut o in objects {
                o.kind = *kinds.entry(o.kind).or_insert_with(|| {
                    let (name, b) = &self.types[o.kind];
                    out.types.push(ObjectType {
                        name: script_name(name),
                        life: model(name).life,
                        bounds: Some(*b),
                        exact: true,
                    });
                    out.types.len() - 1
                });
                out.objects.push(o);
            }
            for ((kind, i, j), n) in counts {
                // The prefix makes every one count as a tree, whatever its name.
                let name = format!("TREES:{}", script_name(&self.types[kind].0));
                *cells.entry(name).or_default().entry((i, j)).or_default() += n;
            }
        }
        let counts = ObjectCounts {
            theatre: String::new(),
            cell,
            types: cells,
        };
        Ok((out, counts))
    }

    #[allow(clippy::type_complexity)]
    fn read_groups(
        &self,
        groups: &[GroupAt],
        first: usize,
        wanted: &[bool],
        trees: &[bool],
        cell: f64,
    ) -> Result<(Vec<MapObject>, HashMap<(usize, i32, i32), u32>)> {
        let mut file = std::fs::File::open(&self.file.path)?;
        let mut objects = Vec::new();
        let mut counts = HashMap::new();
        for (n, g) in groups.iter().enumerate() {
            let n = first + n;
            let bad = |what: &str| {
                invalid(format!(
                    "{}: object group {n}: {what}",
                    self.file.path.display()
                ))
            };
            let kinds = self.file.read(&mut file, &g.kinds)?;
            let kind = |c: &[u8]| usize::from(u16::from_le_bytes([c[0], c[1]]));
            let used = |k: usize| wanted.get(k).zip(trees.get(k)).map(|(a, b)| *a || *b);
            let mut any = false;
            for c in kinds.chunks_exact(4) {
                any |= used(kind(c)).ok_or_else(|| bad("unknown type"))?;
            }
            if !any {
                continue;
            }
            let points = self.file.read(&mut file, &g.points)?;
            let axes = self.file.read(&mut file, &g.axes)?;
            for (i, c) in kinds.chunks_exact(4).enumerate() {
                let kind = kind(c);
                if used(kind) != Some(true) {
                    continue;
                }
                let at = |k: usize| {
                    let v = f32_at(&points, 12 * i + 4 * k).unwrap_or(f32::NAN);
                    f64::from(v) + g.origin[k]
                };
                let (x, z) = (at(0), at(2));
                let inside = |v: f64, k: usize| {
                    v >= f64::from(g.area[k]) - 1.0 && v <= f64::from(g.area[k + 3]) + 1.0
                };
                if !inside(x, 0) || !inside(z, 2) {
                    return Err(bad("an object is outside its area"));
                }
                if trees[kind] {
                    let c = |v: f64| (v / cell).floor() as i32;
                    *counts.entry((kind, c(x), c(z))).or_default() += 1;
                }
                if wanted[kind] {
                    objects.push(MapObject {
                        id: FIRST_ID + (n * GROUP + i) as u64,
                        kind,
                        x,
                        z,
                        heading: heading(&axes, i),
                    });
                }
            }
        }
        Ok((objects, counts))
    }
}

/// What an object looks like, for showing or hiding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Building,
    Tree,
    /// Fences, walls, hedges.
    Fence,
    /// Poles, lamps, masts, signs.
    Mast,
    /// Vehicles, benches, crates, ...
    Small,
}

/// Everything placed on a map, for reading small areas of it.
pub struct Things {
    file: Landscape,
    groups: Vec<GroupAt>,
    types: Vec<Thing>,
}

/// An object type.
pub struct Thing {
    /// As mission scripts give it.
    pub name: String,
    pub life: f32,
    /// As [`crate::features::ObjectType::bounds`].
    pub bounds: [f32; 6],
    /// None: nothing to see (lights).
    pub look: Option<Look>,
}

/// An object with its height above sea level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub id: u64,
    /// Index into [`Things::types`].
    pub kind: usize,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// Radians, clockwise from north.
    pub heading: f32,
}

impl Things {
    pub fn types(&self) -> &[Thing] {
        &self.types
    }

    /// The objects of the looks `wanted` in an area (min x, min z, max x,
    /// max z; the last two not included).
    pub fn near(&self, area: [f64; 4], wanted: impl Fn(Look) -> bool) -> Result<Vec<Placed>> {
        let mut file = std::fs::File::open(&self.file.path)?;
        let mut out = Vec::new();
        let used: Vec<bool> = self
            .types
            .iter()
            .map(|t| t.look.is_some_and(&wanted))
            .collect();
        for (n, g) in self.groups.iter().enumerate() {
            let a = g.area.map(f64::from);
            if a[0] >= area[2] || a[3] < area[0] || a[2] >= area[3] || a[5] < area[1] {
                continue;
            }
            let kinds = self.file.read(&mut file, &g.kinds)?;
            let kind = |c: &[u8]| usize::from(u16::from_le_bytes([c[0], c[1]]));
            let used = |k: usize| used.get(k).copied().unwrap_or(false);
            if !kinds.chunks_exact(4).any(|c| used(kind(c))) {
                continue;
            }
            let points = self.file.read(&mut file, &g.points)?;
            let axes = self.file.read(&mut file, &g.axes)?;
            for (i, c) in kinds.chunks_exact(4).enumerate() {
                let kind = kind(c);
                if !used(kind) {
                    continue;
                }
                let at = |k: usize| {
                    let v = f32_at(&points, 12 * i + 4 * k).unwrap_or(f32::NAN);
                    f64::from(v) + g.origin[k]
                };
                let (x, z) = (at(0), at(2));
                if x >= area[0] && x < area[2] && z >= area[1] && z < area[3] {
                    out.push(Placed {
                        id: FIRST_ID + (n * GROUP + i) as u64,
                        kind,
                        x,
                        y: at(1),
                        z,
                        heading: heading(&axes, i),
                    });
                }
            }
        }
        Ok(out)
    }
}

/// The heading of object `i` of a group.
fn heading(axes: &[u8], i: usize) -> f32 {
    let axis = |k: usize| {
        let p = 12 * i + 2 * k;
        f32::from(u16::from_le_bytes([axes[p], axes[p + 1]])) / 32768.0 - 1.0
    };
    axis(2).atan2(axis(0))
}

/// The look of a type from its name (lower case), box and class.
fn look(name: &str, b: &[f32; 6], model: &crate::models::Model) -> Option<Look> {
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    let (lx, ly, lz) = (b[3] - b[0], b[4] - b[1], b[5] - b[2]);
    // Lights belonging to a model (`lamp@light_omni`), light spots on the
    // ground, and parts without a size.
    if name.contains('@')
        || ly < 0.1
        || (has(&["light", "spot", "omni", "halo", "direct_"]) && !has(&["pole", "lamp", "house"]))
        || matches!(name, "wire" | "wire_straight" | "tros")
    {
        return None;
    }
    if model.plant {
        return Some(if is_tall(name) {
            Look::Tree
        } else {
            Look::Fence
        });
    }
    if has(&[
        "wall", "fence", "fance", "barrier", "gate", "hedge", "ograd",
    ]) && lx.min(lz) < 4.0
    {
        return Some(Look::Fence);
    }
    if has(&[
        "pole",
        "lamp",
        "mast",
        "sign",
        "power_trans",
        "powertrans",
        "fanar",
        "antenna",
        "vyshka",
        "traffic_light",
        "bollard",
    ]) || (lx.max(lz) < 3.0 && ly > 4.0)
    {
        return Some(Look::Mast);
    }
    // Many buildings do not have the class (barns, sheds).
    if ly >= 2.5 && lx.min(lz) >= if model.building { 2.5 } else { 4.0 } {
        return Some(Look::Building);
    }
    Some(Look::Small)
}

/// Type names as mission scripts give them: capitals, no spaces.
fn script_name(name: &str) -> String {
    name.to_uppercase().replace(char::is_whitespace, "_")
}

/// Whether a plant is a tree, not a shrub, hedge or flower (by its name).
fn is_tall(name: &str) -> bool {
    ![
        "shrub",
        "hedge",
        "leaf_wall",
        "leafwall",
        "azalea",
        "salsola",
        "sumac",
        "grass",
        "flower",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// The group whose first stream is described at `at`.
fn group_at(b: &[u8], at: usize) -> Option<GroupAt> {
    let start = at.checked_sub(MATRIX)?;
    let mut m = [0f64; 16];
    for (k, v) in m.iter_mut().enumerate() {
        *v = f64::from_le_bytes(b.get(start + 8 * k..start + 8 * k + 8)?.try_into().ok()?);
    }
    // Only moved, not turned or scaled.
    let plain = (0..16).all(|k| match k {
        12..=14 => m[k].is_finite(),
        0 | 5 | 10 | 15 => m[k] == 1.0,
        _ => m[k] == 0.0,
    });
    if !plain {
        return None;
    }
    let mut area = [0f32; 6];
    for (k, v) in area.iter_mut().enumerate() {
        *v = f32_at(b, at - BOX + 4 * k)?;
    }
    let (_, points, mut p) = stream_at(b, at)?;
    let (mut kinds, mut axes) = (None, None);
    while let Some((name, s, end)) = stream_at(b, p) {
        match (name, s.size) {
            ("TYPE_OPTIONS", 4) => kinds = Some(s),
            ("AXIS", 12) => axes = Some(s),
            // The next group.
            ("P", _) => break,
            _ => {}
        }
        p = end;
    }
    let (kinds, axes) = (kinds?, axes?);
    let n = points.bytes / 12;
    let fits = n as usize <= GROUP
        && points.bytes == 12 * n
        && kinds.bytes == 4 * n
        && axes.bytes == 12 * n;
    fits.then_some(GroupAt {
        origin: [m[12], m[13], m[14]],
        area,
        points,
        kinds,
        axes,
    })
}

fn parse(meta: &[u8], body: usize) -> Option<Types> {
    let count = u32_at(meta, body + 4)? as usize;
    if count == 0 || count > MAX_TYPES {
        return None;
    }
    let mut at = body + 8;
    let mut names = Vec::with_capacity(count);
    for _ in 0..count {
        let (name, end) = str_at(meta, at, 256)?;
        names.push(name.to_lowercase());
        at = end;
    }
    if u32_at(meta, at)? as usize != count {
        return None;
    }
    at += 4;
    let mut types = Vec::with_capacity(count);
    for name in names {
        let mut b = [0f32; 6];
        for v in &mut b {
            *v = f32_at(meta, at)?;
            at += 4;
        }
        if b.iter().any(|v| !v.is_finite()) || (0..3).any(|k| b[k] > b[k + 3]) {
            return None;
        }
        types.push((name, b));
    }
    Some((types, at))
}

pub(crate) fn store(dir: &Path, sizes: &Sizes) -> Result<()> {
    let mut lines: Vec<String> = sizes
        .iter()
        .map(|(n, b)| {
            let b = b.map(|v| format!("{v:.2}")).join(" ");
            format!("{b} {n}\n")
        })
        .collect();
    lines.sort_unstable();
    std::fs::create_dir_all(dir)?;
    crate::write_file(&dir.join(SIZES), lines.concat().as_bytes())?;
    Ok(())
}

/// A map's stored sizes (empty without any).
pub(crate) fn load(dir: &Path) -> Result<Sizes> {
    let path = dir.join(SIZES);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Sizes::new()),
        Err(e) => return Err(e.into()),
    };
    text.lines()
        .map(|l| {
            let mut parts = l.splitn(7, ' ');
            let mut b = [0f32; 6];
            for v in &mut b {
                *v = parts.next()?.parse().ok()?;
            }
            Some((parts.next()?.to_owned(), b))
        })
        .collect::<Option<Sizes>>()
        .ok_or_else(|| invalid(format!("{}: damaged", path.display())))
}

const OBJECTS: &str = "placed.bin.z";
const MAGIC: &[u8; 8] = b"DCSMOBJ1";

/// Stores a map's objects (replacing earlier ones). Binary, zlib, little
/// endian: magic, types (u32 count, then name with u16 length and life as
/// f32), objects (u32 count), then all ids (u64), types (u16), x, z (i32,
/// decimetres) and headings (u16, 65536 for a full turn).
pub(crate) fn store_objects(dir: &Path, f: &Features) -> Result<()> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(MAGIC)?;
    z.write_all(&(f.types.len() as u32).to_le_bytes())?;
    for t in &f.types {
        z.write_all(&(t.name.len() as u16).to_le_bytes())?;
        z.write_all(t.name.as_bytes())?;
        z.write_all(&t.life.to_le_bytes())?;
    }
    z.write_all(&(f.objects.len() as u32).to_le_bytes())?;
    let dm = |v: f64| ((v * 10.0).round() as i32).to_le_bytes();
    let turn = |h: f32| (f64::from(h) / std::f64::consts::TAU * 65536.0).round() as i64 as u16;
    let mut raw = Vec::with_capacity(f.objects.len() * 8);
    type Column<'a> = &'a dyn Fn(&MapObject, &mut Vec<u8>);
    let columns: [Column; 5] = [
        &|o, r| r.extend_from_slice(&o.id.to_le_bytes()),
        &|o, r| r.extend_from_slice(&(o.kind as u16).to_le_bytes()),
        &|o, r| r.extend_from_slice(&dm(o.x)),
        &|o, r| r.extend_from_slice(&dm(o.z)),
        &|o, r| r.extend_from_slice(&turn(o.heading).to_le_bytes()),
    ];
    for column in columns {
        raw.clear();
        for o in &f.objects {
            column(o, &mut raw);
        }
        z.write_all(&raw)?;
    }
    std::fs::create_dir_all(dir)?;
    crate::write_file(&dir.join(OBJECTS), &z.finish()?)?;
    Ok(())
}

/// A map's stored objects, if read from its files. The types' sizes are
/// stored apart ([`load`]).
pub(crate) fn load_objects(dir: &Path) -> Result<Option<Features>> {
    let path = dir.join(OBJECTS);
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(std::io::BufReader::new(file)).read_to_end(&mut data)?;
    decode_objects(&data)
        .map(Some)
        .ok_or_else(|| invalid(format!("{}: damaged", path.display())))
}

fn decode_objects(data: &[u8]) -> Option<Features> {
    let mut at = 0;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = data.get(at..at + n)?;
        at += n;
        Some(s)
    };
    if take(8)? != MAGIC {
        return None;
    }
    let u32_ = |b: &[u8]| Some(u32::from_le_bytes(b.try_into().ok()?) as usize);
    let mut f = Features::default();
    for _ in 0..u32_(take(4)?)? {
        let n = u16::from_le_bytes(take(2)?.try_into().ok()?);
        f.types.push(ObjectType {
            name: String::from_utf8(take(n.into())?.to_vec()).ok()?,
            life: f32::from_le_bytes(take(4)?.try_into().ok()?),
            bounds: None,
            exact: false,
        });
    }
    let n = u32_(take(4)?)?;
    let (ids, kinds, xs, zs, turns) = (
        take(n * 8)?,
        take(n * 2)?,
        take(n * 4)?,
        take(n * 4)?,
        take(n * 2)?,
    );
    let u16_ = |b: &[u8], i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let metres = |b: &[u8], i: usize| {
        f64::from(i32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap())) / 10.0
    };
    f.objects.reserve_exact(n);
    for i in 0..n {
        let kind = usize::from(u16_(kinds, i));
        if kind >= f.types.len() {
            return None;
        }
        f.objects.push(MapObject {
            id: u64::from_le_bytes(ids[8 * i..8 * i + 8].try_into().ok()?),
            kind,
            x: metres(xs, i),
            z: metres(zs, i),
            // Signed: -half a turn to half a turn, as DCS gives it.
            heading: f32::from(u16_(turns, i) as i16) / 65536.0 * std::f32::consts::TAU,
        });
    }
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landscape::tests::{file, put_str, put_stream};
    use crate::models::Model;

    #[test]
    fn reads_and_stores_objects() {
        let mut meta = 9u32.to_le_bytes().to_vec();
        meta.extend_from_slice(&3u32.to_le_bytes());
        for n in ["Most(Road)Big", "wall", "mandal 2"] {
            put_str(&mut meta, n);
        }
        meta.extend_from_slice(&3u32.to_le_bytes());
        let bridge = [-7.6f32, -31.6, -70.3, 7.6, 1.3, 70.4];
        for v in [bridge, [0.0; 6], [-2.0, 0.0, -2.0, 2.0, 6.0, 2.0]].concat() {
            meta.extend_from_slice(&v.to_le_bytes());
        }
        let mut data = Vec::new();
        let mut group = |ox: f64, objects: &[([f32; 3], u16, [f32; 2])], turned: f64| {
            for k in 0..16 {
                let v = match k {
                    0 => turned,
                    5 | 10 | 15 => 1.0,
                    12 => ox,
                    _ => 0.0,
                };
                meta.extend_from_slice(&f64::to_le_bytes(v));
            }
            meta.extend_from_slice(&[0; MATRIX - BOX - 128]);
            let x = ox as f32;
            for v in [x - 50.0, 0.0, -50.0, x + 50.0, 0.0, 50.0] {
                meta.extend_from_slice(&v.to_le_bytes());
            }
            meta.extend_from_slice(&[0; BOX - 24]);
            let (mut p, mut t, mut a) = (Vec::new(), Vec::new(), Vec::new());
            for (pos, kind, [fx, fz]) in objects {
                pos.iter()
                    .for_each(|v| p.extend_from_slice(&v.to_le_bytes()));
                t.extend_from_slice(&kind.to_le_bytes());
                t.extend_from_slice(&0x30u16.to_le_bytes());
                for v in [*fx, 0.0, *fz, 0.0, 1.0, 0.0] {
                    let q = ((v + 1.0) * 32768.0).min(65535.0) as u16;
                    a.extend_from_slice(&q.to_le_bytes());
                }
            }
            put_stream(&mut meta, &mut data, "P", 2, 12, &p);
            put_stream(&mut meta, &mut data, "TYPE_OPTIONS", 5, 4, &t);
            put_stream(&mut meta, &mut data, "AXIS", 5, 12, &a);
        };
        group(1000.0, &[([1.0, 0.0, 2.0], 1, [1.0, 0.0])], 1.0);
        group(
            -1000.0,
            &[
                ([5.0, 0.0, 6.0], 2, [1.0, 0.0]),
                ([1.25, 0.0, -2.0], 0, [0.0, 1.0]),
            ],
            1.0,
        );
        let good = file("landscape5::Scene5File", &meta, &data);
        let dir = std::env::temp_dir().join(format!("dcsm-scene-o-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.scn5");
        std::fs::write(&path, &good).unwrap();
        let scene = Scene::open_file(&path).unwrap();
        let models = Models::from([
            (
                "most(road)big".to_owned(),
                Model {
                    building: true,
                    plant: false,
                    life: 500.0,
                },
            ),
            (
                "mandal 2".to_owned(),
                Model {
                    building: false,
                    plant: true,
                    life: 1.0,
                },
            ),
        ]);
        let (f, trees) = scene.objects(&models, 100.0).unwrap();
        assert_eq!(f.objects.len(), 1);
        let o = &f.objects[0];
        assert_eq!(o.id, FIRST_ID + 8192 + 1);
        assert_eq!((o.x, o.z), (-998.75, -2.0));
        assert!((o.heading - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
        assert_eq!(f.types[0].name, "MOST(ROAD)BIG");
        assert_eq!((f.types[0].life, f.types[0].bounds), (500.0, Some(bridge)));
        assert_eq!(trees.trees()[&(-10, 0)], 1);
        store_objects(&dir, &f).unwrap();
        let back = load_objects(&dir).unwrap().unwrap();
        assert_eq!(back.types[0].name, f.types[0].name);
        let b = &back.objects[0];
        assert_eq!((b.id, b.kind, b.z), (o.id, 0, -2.0));
        assert!((b.x - o.x).abs() <= 0.051 && (b.heading - o.heading).abs() < 1e-3);
        // The same by area, with heights; also what the search does not return.
        let things = Scene::open_file(&path).unwrap().things(&models);
        let near = |area| things.near(area, |_| true).unwrap();
        let all = near([-2000.0, -50.0, 2000.0, 50.0]);
        assert_eq!(all.len(), 2, "the wall has no size");
        let b = all.iter().find(|p| p.id == o.id).unwrap();
        assert_eq!((b.x, b.y, b.z, b.heading), (o.x, 0.0, o.z, o.heading));
        assert_eq!(near([-1000.0, -50.0, -998.0, 0.0]), [*b]);
        assert!(near([0.0, -50.0, 900.0, 50.0]).is_empty());
        let trees = things.near([-2000.0, -50.0, 2000.0, 50.0], |l| l == Look::Tree);
        assert_eq!(trees.unwrap().len(), 1);
        // A stream that points past the end of the file.
        std::fs::write(&path, &good[..good.len() - 1]).unwrap();
        assert!(
            Scene::open_file(&path)
                .unwrap()
                .objects(&models, 100.0)
                .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_and_stores_sizes() {
        let mut meta = 9u32.to_le_bytes().to_vec();
        meta.extend_from_slice(&3u32.to_le_bytes());
        for n in ["Most(Road)Big", "light", "big house"] {
            put_str(&mut meta, n);
        }
        meta.extend_from_slice(&3u32.to_le_bytes());
        let bridge = [-7.6f32, -31.6, -70.3, 7.6, 1.3, 70.4];
        let house = [-4f32, -1.0, -5.0, 4.0, 6.0, 5.0];
        for v in [bridge, [0.0; 6], house].concat() {
            meta.extend_from_slice(&v.to_le_bytes());
        }
        let dir = std::env::temp_dir().join(format!("dcsm-scene-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.scn5");
        std::fs::write(&path, file("landscape5::Scene5File", &meta, &[])).unwrap();
        let sizes = Scene::open_file(&path).unwrap().sizes();
        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes["most(road)big"], bridge);
        store(&dir, &sizes).unwrap();
        assert_eq!(load(&dir).unwrap(), sizes);
        // A box count that does not match the types.
        assert!(parse(&meta[..meta.len() - 1], 0).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn looks() {
        let see = |name: &str, x: f32, z: f32, y: f32, building: bool, plant: bool| {
            let m = Model {
                building,
                plant,
                life: 1.0,
            };
            look(name, &[0.0, 0.0, 0.0, x, y, z], &m)
        };
        let is = |n, x, z, y, b| see(n, x, z, y, b, false);
        assert_eq!(is("german_07", 20., 13., 10.8, true), Some(Look::Building));
        assert_eq!(
            is("barn_small_01", 6., 6., 4.5, false),
            Some(Look::Building)
        );
        assert_eq!(
            is("street_lamp_eu_03@light_fspot002", 20., 20., 20., false),
            None
        );
        assert_eq!(
            is("street_lamp_eu_03", 1., 1., 7.2, false),
            Some(Look::Mast)
        );
        assert_eq!(is("blk_light_pole", 3., 0., 12.7, true), Some(Look::Mast));
        assert_eq!(is("halo_omni_white", 8., 0., 7.9, false), None);
        assert_eq!(
            is("wooden_fence_block4", 11., 0., 3.6, false),
            Some(Look::Fence)
        );
        assert_eq!(is("bmw_21", 4., 2., 1.4, false), Some(Look::Small));
        assert_eq!(see("fir", 6., 6., 8.5, false, true), Some(Look::Tree));
        assert_eq!(
            see("hedgerow", 13., 13., 5.7, false, true),
            Some(Look::Fence)
        );
    }
}

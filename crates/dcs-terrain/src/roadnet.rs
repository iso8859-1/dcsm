//! The road and railway network of a map (`roads/<map>.rn4`), read from the
//! user's own DCS install: the lines DCS's own road routes follow.
//!
//! After the container's header and type name (see [`crate::landscape`]):
//!
//! ```text
//! u32 version (5)   u32 count, names          road types
//! u32 count, nodes                            two per segment
//!     u32 1   u32 crossing   u32 segment   u32 count, (u32 node, u32 length)
//! u32 count, segments
//!     u32 6   u8 kind (1 railway, 2 road, 0 taxiways ...)   u8 road type
//!     i32 crossing at the start, at the end (-1: none)
//!     u32 count, (str key, str value)         e.g. oneway = true
//!     u32 n   n x 3 f64                       points; the first and last lie
//!                                             beyond the segment's ends
//!     u32 n   n x 3 f64                       directions across
//!     u32 0   u32 n-2   f64                   distance along the segment
//!     u32 n-2   f32
//!     u32 n-3   16 x f32                      curves
//!     16 bytes   u32 n   n bytes   8 bytes   u32 n-2   20 bytes each   12 bytes
//! ... crossings (not read here; for airfields see [`crate::airfields`])
//! ```
//!
//! Segments end some metres before a crossing; [`read`] joins them there.
//! The files are up to 3 GB, so they are read as a stream.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::features::{Line, LineKind, simplify};
use crate::{Result, invalid, landscape};

const KIND: &str = "landscape4::lRoadNetwork";
/// Lines are simplified to within this many metres.
const TOLERANCE: f64 = 1.0;
/// Ends further than this from the middle of their crossing are not joined
/// (each map has one crossing that collects unconnected ends).
const REACH: f64 = 150.0;

/// A stretch between two crossings.
struct Segment {
    kind: LineKind,
    minor: bool,
    /// Crossing at the start and at the end (negative: none).
    ends: [i32; 2],
    points: Vec<(f64, f64)>,
}

/// The roads and railways of a map, from its folder in the DCS install.
pub fn read(terrain: &Path) -> Result<Vec<Line>> {
    let path = landscape::file_in(terrain, "roads", "rn4")?;
    let segments = read_segments(&path)
        .map_err(|e| invalid(format!("{}: the road network: {e}", path.display())))?;
    Ok(join(segments))
}

/// Smaller roads (farm tracks, ramps), hidden when zoomed out.
fn is_minor(name: &str) -> bool {
    name.starts_with("track") || name.starts_with("link")
}

pub(crate) struct Stream {
    pub r: BufReader<File>,
}

impl Stream {
    pub fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut b = [0; N];
        self.r.read_exact(&mut b)?;
        Ok(b)
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    /// A count of at most `max`.
    pub fn count(&mut self, max: u32, what: &str) -> Result<usize> {
        match self.u32()? {
            n if n <= max => Ok(n as usize),
            n => Err(invalid(format!("{n} {what}"))),
        }
    }

    /// A number that must be `n`.
    pub fn expect(&mut self, n: usize, what: &str) -> Result<()> {
        match self.u32()? as usize {
            v if v == n => Ok(()),
            v => Err(invalid(format!("{what}: {v}, expected {n}"))),
        }
    }

    pub fn text(&mut self) -> Result<String> {
        let mut b = vec![0; self.count(256, "bytes of text")?];
        self.r.read_exact(&mut b)?;
        String::from_utf8(b).map_err(|_| invalid("unreadable text"))
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        Ok(self.r.seek_relative(n as i64)?)
    }
}

/// A segment as stored: with its points, without what is not needed.
pub(crate) struct RawSegment {
    pub kind: u8,
    /// Index into the type names.
    pub class: usize,
    pub ends: [i32; 2],
    pub points: Vec<(f64, f64)>,
}

/// Opens a road network and reads up to its segments: the type names and the
/// number of segments, each to be read with [`read_segment`].
pub(crate) fn open(path: &Path) -> Result<(Stream, Vec<String>, usize)> {
    let mut s = Stream {
        r: BufReader::with_capacity(1 << 20, File::open(path)?),
    };
    s.expect(2, "container version")?;
    s.r.seek(SeekFrom::Start(0x20))?;
    let kind = s.text()?;
    if kind != KIND {
        return Err(invalid(format!("is a {kind:?}, not a {KIND:?}")));
    }
    s.expect(5, "version")?;
    let mut names = Vec::new();
    for _ in 0..s.count(256, "road types")? {
        names.push(s.text()?);
    }
    let nodes = s.count(100_000_000, "nodes")?;
    for _ in 0..nodes {
        s.expect(1, "node")?;
        s.skip(8)?;
        let links = s.count(10_000, "links of a node")?;
        s.skip(8 * links)?;
    }
    let count = s.count(50_000_000, "segments")?;
    if 2 * count != nodes {
        return Err(invalid(format!("{nodes} nodes for {count} segments")));
    }
    Ok((s, names, count))
}

fn read_segments(path: &Path) -> Result<Vec<Segment>> {
    let (mut s, names, count) = open(path)?;
    let mut out = Vec::new();
    let mut raw = Vec::new();
    for i in 0..count {
        let segment = read_segment(&mut s, names.len(), &mut raw)
            .map_err(|e| invalid(format!("segment {i}: {e}")))?;
        let kind = match segment.kind {
            1 => LineKind::Railway,
            2 => LineKind::Road,
            _ => continue,
        };
        out.push(Segment {
            kind,
            minor: is_minor(&names[segment.class]),
            ends: segment.ends,
            points: simplify(&segment.points, TOLERANCE),
        });
    }
    // Skipping does not notice the end of the file.
    if s.r.stream_position()? > s.r.get_ref().metadata()?.len() {
        return Err(invalid("the file is cut short"));
    }
    Ok(out)
}

/// The next segment, of one of `classes` types.
pub(crate) fn read_segment(
    s: &mut Stream,
    classes: usize,
    raw: &mut Vec<u8>,
) -> Result<RawSegment> {
    s.expect(6, "segment")?;
    let [kind, class] = s.bytes()?;
    if kind > 2 {
        return Err(invalid(format!("unknown kind {kind}")));
    }
    let class = usize::from(class);
    if class >= classes {
        return Err(invalid(format!("unknown road type {class}")));
    }
    let ends = [
        i32::from_le_bytes(s.bytes()?),
        i32::from_le_bytes(s.bytes()?),
    ];
    for _ in 0..s.count(100, "properties")? {
        s.text()?;
        s.text()?;
    }
    let n = s.count(10_000_000, "points")?;
    if n < 4 {
        return Err(invalid(format!("{n} points")));
    }
    raw.resize(24 * n, 0);
    s.r.read_exact(raw)?;
    let at = |p: &[u8]| f64::from_le_bytes(p.try_into().unwrap());
    let points: Vec<(f64, f64)> = raw[24..24 * (n - 1)]
        .chunks_exact(24)
        .map(|p| (at(&p[..8]), at(&p[16..])))
        .collect();
    // Also false for NaN.
    if !points.iter().all(|p| p.0.abs() < 1e7 && p.1.abs() < 1e7) {
        return Err(invalid("a point is outside the map"));
    }
    s.expect(n, "directions")?;
    s.skip(24 * n)?;
    s.expect(0, "distances")?;
    s.expect(n - 2, "distances")?;
    s.skip(8 * (n - 2))?;
    s.expect(n - 2, "values")?;
    s.skip(4 * (n - 2))?;
    s.expect(n - 3, "curves")?;
    s.skip(64 * (n - 3) + 16)?;
    s.expect(n, "marks")?;
    s.skip(n + 8)?;
    s.expect(n - 2, "steps")?;
    s.skip(20 * (n - 2) + 12)?;
    Ok(RawSegment {
        kind,
        class,
        ends,
        points,
    })
}

/// Joins segments into long lines: at each crossing, the two ends that go
/// on straightest become one line, and the others reach to it.
fn join(segments: Vec<Segment>) -> Vec<Line> {
    // End 2i is the start of segment i, 2i + 1 its end.
    let place = |e: usize| {
        let p = &segments[e / 2].points;
        if e.is_multiple_of(2) {
            p[0]
        } else {
            p[p.len() - 1]
        }
    };
    // Direction out of the segment.
    let out = |e: usize| {
        let p = &segments[e / 2].points;
        let (a, b) = if e.is_multiple_of(2) {
            (p[0], p[1])
        } else {
            (p[p.len() - 1], p[p.len() - 2])
        };
        let (dx, dz) = (a.0 - b.0, a.1 - b.1);
        let l = dx.hypot(dz).max(1e-9);
        (dx / l, dz / l)
    };
    let mut crossings: HashMap<(LineKind, i32), Vec<usize>> = HashMap::new();
    for (i, s) in segments.iter().enumerate() {
        for (k, &c) in s.ends.iter().enumerate() {
            if c >= 0 {
                crossings.entry((s.kind, c)).or_default().push(2 * i + k);
            }
        }
    }
    let mut partner: Vec<Option<usize>> = vec![None; 2 * segments.len()];
    let mut middle: Vec<Option<(f64, f64)>> = vec![None; 2 * segments.len()];
    for ends in crossings.values().filter(|e| (2..100).contains(&e.len())) {
        let n = ends.len() as f64;
        let sum = ends
            .iter()
            .map(|&e| place(e))
            .fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let mut mid = (sum.0 / n, sum.1 / n);
        let near = |e: usize| {
            let p = place(e);
            (p.0 - mid.0).hypot(p.1 - mid.1) <= REACH
        };
        if !ends.iter().all(|&e| near(e)) {
            continue;
        }
        let mut best: Option<(f64, usize, usize)> = None;
        for (k, &a) in ends.iter().enumerate() {
            for &b in &ends[k + 1..] {
                let (u, v) = (out(a), out(b));
                // -1: straight on. Same class first.
                let same = segments[a / 2].minor == segments[b / 2].minor;
                let turn = u.0 * v.0 + u.1 * v.1 + if same { 0.0 } else { 0.5 };
                if best.is_none_or(|(t, ..)| turn < t) {
                    best = Some((turn, a, b));
                }
            }
        }
        if let Some((turn, a, b)) = best {
            let same = segments[a / 2].minor == segments[b / 2].minor;
            if same && a / 2 != b / 2 && (ends.len() == 2 || turn < -0.5) {
                partner[a] = Some(b);
                partner[b] = Some(a);
                let (p, q) = (place(a), place(b));
                mid = ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
            }
        }
        for &e in ends {
            if ends.len() > 2 || partner[e].is_none() {
                middle[e] = Some(mid);
            }
        }
    }
    let mut lines = Vec::new();
    let mut used = vec![false; segments.len()];
    // From loose ends first; what is left then are rings.
    let loose = (0..partner.len()).filter(|&e| partner[e].is_none());
    let rest = (0..partner.len()).step_by(2);
    for start in loose.chain(rest) {
        if used[start / 2] {
            continue;
        }
        let first = &segments[start / 2];
        let mut points: Vec<(f64, f64)> = middle[start].into_iter().collect();
        let mut e = start;
        loop {
            let s = &segments[e / 2];
            used[e / 2] = true;
            if e.is_multiple_of(2) {
                points.extend(&s.points);
            } else {
                points.extend(s.points.iter().rev());
            }
            let end = e ^ 1;
            points.extend(middle[end]);
            match partner[end] {
                Some(next) if !used[next / 2] => e = next,
                Some(next) => {
                    // A ring closes at its start.
                    points.extend(points.first().copied().filter(|_| next == start));
                    break;
                }
                None => break,
            }
        }
        points.dedup();
        if points.len() >= 2 {
            lines.push(Line {
                kind: first.kind,
                minor: first.minor,
                points,
            });
        }
    }
    lines
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::landscape::tests::{file, put_str};

    pub fn put_segment(m: &mut Vec<u8>, kind: u8, class: u8, ends: [i32; 2], pts: &[(f64, f64)]) {
        let u = |m: &mut Vec<u8>, v: usize| m.extend_from_slice(&(v as u32).to_le_bytes());
        let n = pts.len() + 2;
        u(m, 6);
        m.extend_from_slice(&[kind, class]);
        ends.iter()
            .for_each(|e| m.extend_from_slice(&e.to_le_bytes()));
        u(m, 1);
        put_str(m, "oneway");
        put_str(m, "true");
        u(m, n);
        // The first and last point lie beyond the ends.
        let beyond = [(9e5, 9e5)];
        for p in beyond.iter().chain(pts).chain(&beyond) {
            for v in [p.0, 21.0, p.1] {
                m.extend_from_slice(&v.to_le_bytes());
            }
        }
        for (count, size, after) in [
            (n, 24, 0),
            (0, 0, 0),
            (n - 2, 8, 0),
            (n - 2, 4, 0),
            (n - 3, 64, 16),
            (n, 1, 8),
            (n - 2, 20, 12),
        ] {
            u(m, count);
            m.resize(m.len() + count * size + after, 0);
        }
    }

    pub fn network(segments: usize) -> Vec<u8> {
        let mut m = 5u32.to_le_bytes().to_vec();
        m.extend_from_slice(&3u32.to_le_bytes());
        for n in ["primary", "track", "rw"] {
            put_str(&mut m, n);
        }
        m.extend_from_slice(&(2 * segments as u32).to_le_bytes());
        for i in 0..2 * segments as u32 {
            for v in [1, i, i / 2, 1, i ^ 1, 50] {
                m.extend_from_slice(&v.to_le_bytes());
            }
        }
        m.extend_from_slice(&(segments as u32).to_le_bytes());
        m
    }

    #[test]
    fn reads_and_joins() {
        let mut m = network(5);
        // A road through crossing 0, stored in opposite directions, with a
        // track from the side; a taxiway; a railway over the same crossing.
        put_segment(&mut m, 2, 0, [7, 0], &[(-100.0, 0.0), (-5.0, 0.0)]);
        put_segment(&mut m, 2, 0, [-1, 0], &[(100.0, 0.0), (5.0, 0.0)]);
        put_segment(&mut m, 2, 1, [0, 8], &[(0.0, 5.0), (0.0, 100.0)]);
        put_segment(&mut m, 0, 0, [0, 0], &[(0.0, 50.0), (0.0, 60.0)]);
        put_segment(&mut m, 1, 2, [0, 9], &[(3.0, 3.0), (90.0, 90.0)]);
        let dir = std::env::temp_dir().join(format!("dcsm-roadnet-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Roads")).unwrap();
        let path = dir.join("Roads").join("x.rn4");
        std::fs::write(&path, file(KIND, &m, &[])).unwrap();
        let mut lines = read(&dir).unwrap();
        lines.sort_by_key(|l| (l.kind, l.minor));
        assert_eq!(lines.len(), 3);
        let road = &lines[0].points;
        assert_eq!(
            (road[0].0.abs(), road[road.len() - 1].0.abs()),
            (100.0, 100.0)
        );
        assert!(road.contains(&(0.0, 0.0)));
        assert!(lines[1].minor);
        assert_eq!(lines[1].points, [(0.0, 0.0), (0.0, 5.0), (0.0, 100.0)]);
        assert_eq!(lines[2].kind, LineKind::Railway);
        assert_eq!(lines[2].points.len(), 2);
        // Cut short, or not as expected: an error, not other roads.
        std::fs::write(&path, file(KIND, &m[..m.len() - 30], &[])).unwrap();
        assert!(read(&dir).is_err());
        let k = m.len() - 12 - 20 * 2 - 4;
        m[k] = 9;
        std::fs::write(&path, file(KIND, &m, &[])).unwrap();
        assert!(read(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rings_close() {
        let s = |ends, points: &[(f64, f64)]| Segment {
            kind: LineKind::Road,
            minor: false,
            ends,
            points: points.to_vec(),
        };
        let lines = join(vec![
            s([0, 1], &[(0.0, 0.0), (0.0, 50.0), (50.0, 50.0)]),
            s([1, 0], &[(52.0, 50.0), (50.0, 0.0), (2.0, 0.0)]),
        ]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].points.first(), lines[0].points.last());
        assert_eq!(lines[0].points.len(), 7);
    }
}

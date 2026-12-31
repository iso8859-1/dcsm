//! Finding roads: the nearest one to a point, the roads in an area, and the
//! shortest way along them.
//!
//! Lines meet where they share a point (see [`crate::roadnet`]): the lines
//! are cut into edges there. Points are (x, z), distances in metres on the
//! map, without the slopes.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::features::{Line, LineKind};

type Point = (f64, f64);

/// Farm tracks and ramps count this much longer when looking for a way.
const MINOR_COST: f64 = 2.0;

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The bounds of a line: min x, min z, max x, max z.
pub fn bounds(l: &Line) -> [f64; 4] {
    let none = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    l.points.iter().fold(none, |b, &(x, z)| {
        [b[0].min(x), b[1].min(z), b[2].max(x), b[3].max(z)]
    })
}

fn bounds_distance(b: &[f64; 4], p: Point) -> f64 {
    let dx = (b[0] - p.0).max(p.0 - b[2]).max(0.0);
    let dz = (b[1] - p.1).max(p.1 - b[3]).max(0.0);
    dx.hypot(dz)
}

/// A place on a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Index of the line.
    pub line: usize,
    /// Between this point of the line and the next.
    pub segment: usize,
    pub point: Point,
    /// From the point asked about.
    pub distance: f64,
}

impl Place {
    /// Direction of the line here, radians from north, one of its two ways.
    pub fn heading(&self, lines: &[Line]) -> f64 {
        let p = &lines[self.line].points;
        let (a, b) = (p[self.segment], p[self.segment + 1]);
        (b.1 - a.1).atan2(b.0 - a.0)
    }
}

/// The place on `l` nearest to `p`.
fn nearest_on(line: usize, l: &Line, p: Point) -> Option<Place> {
    let mut best: Option<Place> = None;
    for (segment, w) in l.points.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let d = (b.0 - a.0, b.1 - a.1);
        let len = d.0 * d.0 + d.1 * d.1;
        if len == 0.0 {
            continue;
        }
        let t = (((p.0 - a.0) * d.0 + (p.1 - a.1) * d.1) / len).clamp(0.0, 1.0);
        let point = (a.0 + t * d.0, a.1 + t * d.1);
        let distance = distance(point, p);
        if best.is_none_or(|b| distance < b.distance) {
            best = Some(Place {
                line,
                segment,
                point,
                distance,
            });
        }
    }
    best
}

/// The nearest place on a line `wanted` picks, at most `within` metres away.
/// `boxes` are the lines' [`bounds`].
pub fn nearest(
    lines: &[Line],
    boxes: &[[f64; 4]],
    p: Point,
    within: f64,
    wanted: impl Fn(&Line) -> bool,
) -> Option<Place> {
    let mut near: Vec<(f64, usize)> = boxes
        .iter()
        .enumerate()
        .map(|(i, b)| (bounds_distance(b, p), i))
        .filter(|&(d, i)| d <= within && wanted(&lines[i]))
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<Place> = None;
    for (d, i) in near {
        if best.is_some_and(|b| b.distance <= d) {
            break;
        }
        if let Some(n) = nearest_on(i, &lines[i], p)
            && n.distance <= within
            && best.is_none_or(|b| n.distance < b.distance)
        {
            best = Some(n);
        }
    }
    best
}

/// The stretches of a line inside a circle.
pub fn inside(l: &Line, centre: Point, radius: f64) -> Vec<Vec<Point>> {
    let mut out: Vec<Vec<Point>> = Vec::new();
    for w in l.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let d = (b.0 - a.0, b.1 - a.1);
        let f = (a.0 - centre.0, a.1 - centre.1);
        // |f + t d| = radius
        let (qa, qb, qc) = (
            d.0 * d.0 + d.1 * d.1,
            f.0 * d.0 + f.1 * d.1,
            f.0 * f.0 + f.1 * f.1 - radius * radius,
        );
        let disc = qb * qb - qa * qc;
        if qa == 0.0 || disc <= 0.0 {
            continue;
        }
        let t0 = ((-qb - disc.sqrt()) / qa).max(0.0);
        let t1 = ((-qb + disc.sqrt()) / qa).min(1.0);
        if t0 >= t1 {
            continue;
        }
        let at = |t: f64| match t {
            0.0 => a,
            1.0 => b,
            _ => (a.0 + t * d.0, a.1 + t * d.1),
        };
        match out.last_mut() {
            Some(s) if t0 == 0.0 && s.last() == Some(&a) => s.push(at(t1)),
            _ => out.push(vec![at(t0), at(t1)]),
        }
    }
    out
}

/// Metres along a line.
pub fn length(points: &[Point]) -> f64 {
    points.windows(2).map(|w| distance(w[0], w[1])).sum()
}

/// A stretch of a line between two nodes, `from` and `to` its points there.
struct Edge {
    line: u32,
    from: u32,
    to: u32,
    a: u32,
    b: u32,
    length: f64,
}

/// The roads as a network. Made from a map's lines, and only valid with them.
pub struct Network {
    nodes: Vec<Point>,
    /// Ordered by line, then along it.
    edges: Vec<Edge>,
    /// Edges at each node: `links[first[n]..first[n + 1]]`.
    first: Vec<u32>,
    links: Vec<u32>,
    /// Which connected part a node belongs to.
    part: Vec<u32>,
}

/// A way along the roads.
#[derive(Clone, Debug)]
pub struct Way {
    pub points: Vec<Point>,
    /// Metres, and how many of them on farm tracks and ramps.
    pub length: f64,
    pub minor: f64,
    /// Where it leaves the start and reaches the goal.
    pub start: Place,
    pub end: Place,
}

#[derive(PartialEq)]
struct Open {
    /// Cost so far plus the straight distance to the goal.
    total: f64,
    cost: f64,
    node: u32,
}
impl Eq for Open {}
impl Ord for Open {
    /// Cheapest first in a [`BinaryHeap`].
    fn cmp(&self, o: &Open) -> Ordering {
        o.total.total_cmp(&self.total)
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Open) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

fn find(part: &mut [u32], mut a: u32) -> u32 {
    while part[a as usize] != a {
        part[a as usize] = part[part[a as usize] as usize];
        a = part[a as usize];
    }
    a
}

impl Network {
    pub fn new(lines: &[Line]) -> Network {
        let key = |p: &Point| (p.0.to_bits(), p.1.to_bits());
        let road = |l: &&Line| l.kind == LineKind::Road && l.points.len() >= 2;
        let mut ids: HashMap<(u64, u64), u32> = HashMap::new();
        let mut nodes = Vec::new();
        // Where lines meet, at least one of them ends.
        for l in lines.iter().filter(road) {
            for p in [&l.points[0], &l.points[l.points.len() - 1]] {
                ids.entry(key(p)).or_insert_with(|| {
                    nodes.push(*p);
                    nodes.len() as u32 - 1
                });
            }
        }
        let mut edges = Vec::new();
        let mut part: Vec<u32> = (0..nodes.len() as u32).collect();
        for (i, l) in lines.iter().enumerate().filter(|(_, l)| road(l)) {
            let (mut from, mut a, mut along) = (0, ids[&key(&l.points[0])], 0.0);
            for k in 1..l.points.len() {
                along += distance(l.points[k - 1], l.points[k]);
                if let Some(&b) = ids.get(&key(&l.points[k])) {
                    edges.push(Edge {
                        line: i as u32,
                        from,
                        to: k as u32,
                        a,
                        b,
                        length: along,
                    });
                    let (x, y) = (find(&mut part, a), find(&mut part, b));
                    part[x as usize] = y;
                    (from, a, along) = (k as u32, b, 0.0);
                }
            }
        }
        for n in 0..part.len() as u32 {
            part[n as usize] = find(&mut part, n);
        }
        let mut first = vec![0u32; nodes.len() + 1];
        for e in &edges {
            first[e.a as usize + 1] += 1;
            first[e.b as usize + 1] += 1;
        }
        for n in 1..first.len() {
            first[n] += first[n - 1];
        }
        let mut next = first.clone();
        let mut links = vec![0u32; 2 * edges.len()];
        for (i, e) in edges.iter().enumerate() {
            for n in [e.a, e.b] {
                links[next[n as usize] as usize] = i as u32;
                next[n as usize] += 1;
            }
        }
        Network {
            nodes,
            edges,
            first,
            links,
            part,
        }
    }

    fn links(&self, node: u32) -> &[u32] {
        let n = node as usize;
        &self.links[self.first[n] as usize..self.first[n + 1] as usize]
    }

    /// Crossings in a circle, and how many roads leave each (3 or more).
    pub fn crossings(&self, centre: Point, radius: f64) -> Vec<(Point, usize)> {
        let near = |p: Point| distance(p, centre) <= radius;
        (0..self.nodes.len() as u32)
            .filter(|&n| near(self.nodes[n as usize]))
            .map(|n| (self.nodes[n as usize], self.links(n).len()))
            .filter(|&(_, roads)| roads >= 3)
            .collect()
    }

    fn edge_at(&self, p: &Place) -> usize {
        let key = (p.line as u32, p.segment as u32);
        self.edges.partition_point(|e| (e.line, e.from) <= key) - 1
    }

    /// The nearest place on each connected part of the network.
    fn places(
        &self,
        lines: &[Line],
        boxes: &[[f64; 4]],
        p: Point,
        within: f64,
    ) -> HashMap<u32, Place> {
        let mut out: HashMap<u32, Place> = HashMap::new();
        for (i, l) in lines.iter().enumerate() {
            if l.kind != LineKind::Road || bounds_distance(&boxes[i], p) > within {
                continue;
            }
            let Some(n) = nearest_on(i, l, p).filter(|n| n.distance <= within) else {
                continue;
            };
            let part = self.part[self.edges[self.edge_at(&n)].a as usize];
            let best = out.entry(part).or_insert(n);
            if n.distance < best.distance {
                *best = n;
            }
        }
        out
    }

    /// The shortest way from the road near `from` to the road near `to`
    /// (both at most `within` metres away), preferring real roads to tracks.
    pub fn way(
        &self,
        lines: &[Line],
        boxes: &[[f64; 4]],
        from: Point,
        to: Point,
        within: f64,
    ) -> Result<Way, NoWay> {
        let starts = self.places(lines, boxes, from, within);
        if starts.is_empty() {
            return Err(NoWay::NoRoadAtStart);
        }
        let ends = self.places(lines, boxes, to, within);
        if ends.is_empty() {
            return Err(NoWay::NoRoadAtEnd);
        }
        // Roads next to the points may not be connected: the part that is
        // nearest to both.
        let (start, end) = starts
            .iter()
            .filter_map(|(part, s)| Some((*s, *ends.get(part)?)))
            .min_by(|a, b| (a.0.distance + a.1.distance).total_cmp(&(b.0.distance + b.1.distance)))
            .ok_or(NoWay::NotConnected)?;
        Ok(self.between(lines, start, end))
    }

    /// The road from `start` on for `length` metres, along its line's
    /// direction or against it, straight on at crossings. Shorter where the
    /// road ends.
    pub fn follow(&self, lines: &[Line], start: &Place, along: bool, length: f64) -> Vec<Point> {
        let mut out = vec![start.point];
        let mut left = length;
        let (mut e, mut along) = (self.edge_at(start), along);
        let mut first = true;
        loop {
            let edge = &self.edges[e];
            let points = &lines[edge.line as usize].points;
            let (from, to) = match (first, along) {
                (true, true) => (start.segment + 1, edge.to as usize),
                (true, false) => (edge.from as usize, start.segment),
                _ => (edge.from as usize, edge.to as usize),
            };
            first = false;
            let stretch = &points[from..=to];
            for k in 0..stretch.len() {
                let p = stretch[if along { k } else { stretch.len() - 1 - k }];
                let last = out[out.len() - 1];
                let d = distance(last, p);
                if d == 0.0 {
                    continue;
                }
                if d >= left {
                    let t = left / d;
                    out.push((last.0 + t * (p.0 - last.0), last.1 + t * (p.1 - last.1)));
                    return out;
                }
                left -= d;
                out.push(p);
            }
            // On at the crossing: the way that turns least.
            let node = if along { edge.b } else { edge.a };
            let here = self.nodes[node as usize];
            let Some(before) = out.iter().rev().find(|p| **p != here) else {
                return out;
            };
            let dir = (here.0 - before.0, here.1 - before.1);
            let mut best: Option<(f64, usize, bool)> = None;
            for &n in self.links(node) {
                let next = &self.edges[n as usize];
                if n as usize == e {
                    continue;
                }
                let points = &lines[next.line as usize].points;
                let along = next.a == node;
                let p = if along {
                    points[next.from as usize + 1]
                } else {
                    points[next.to as usize - 1]
                };
                let d = (p.0 - here.0, p.1 - here.1);
                let size = dir.0.hypot(dir.1) * d.0.hypot(d.1);
                let straight = (dir.0 * d.0 + dir.1 * d.1) / size.max(1e-9);
                if best.is_none_or(|(s, ..)| straight > s) {
                    best = Some((straight, n as usize, along));
                }
            }
            // Not back into a road that comes from behind.
            match best {
                Some((straight, n, a)) if straight > -0.5 => (e, along) = (n, a),
                _ => return out,
            }
        }
    }

    /// The way between two places on the same part.
    fn between(&self, lines: &[Line], start: Place, end: Place) -> Way {
        let (es, ee) = (self.edge_at(&start), self.edge_at(&end));
        let rate = |e: usize| {
            if lines[self.edges[e].line as usize].minor {
                MINOR_COST
            } else {
                1.0
            }
        };
        // From the edge's first point to a place on it.
        let along = |e: usize, p: &Place| {
            let points = &lines[p.line].points[self.edges[e].from as usize..=p.segment];
            length(points) + distance(points[points.len() - 1], p.point)
        };
        let (s, t) = (along(es, &start), along(ee, &end));
        let mut best = if es == ee {
            ((s - t).abs() * rate(es), None)
        } else {
            (f64::INFINITY, None)
        };
        // How each node was reached: cost, edge, whether along the line.
        let mut seen: HashMap<u32, (f64, Option<(u32, bool)>)> = HashMap::new();
        let mut open = BinaryHeap::new();
        let first = &self.edges[es];
        for (node, d) in [(first.a, s), (first.b, first.length - s)] {
            let cost = d * rate(es);
            if seen.get(&node).is_none_or(|(c, _)| cost < *c) {
                seen.insert(node, (cost, None));
                let total = cost + distance(self.nodes[node as usize], end.point);
                open.push(Open { total, cost, node });
            }
        }
        let last = &self.edges[ee];
        while let Some(Open { total, cost, node }) = open.pop() {
            if total >= best.0 {
                break;
            }
            if cost > seen[&node].0 {
                continue;
            }
            for (n, d) in [(last.a, t), (last.b, last.length - t)] {
                let c = cost + d * rate(ee);
                if n == node && c < best.0 {
                    best = (c, Some(node));
                }
            }
            for &e in self.links(node) {
                let edge = &self.edges[e as usize];
                let (next, forward) = if edge.a == node {
                    (edge.b, true)
                } else {
                    (edge.a, false)
                };
                let cost = cost + edge.length * rate(e as usize);
                if seen.get(&next).is_none_or(|(c, _)| cost < *c) {
                    seen.insert(next, (cost, Some((e, forward))));
                    let total = cost + distance(self.nodes[next as usize], end.point);
                    open.push(Open {
                        total,
                        cost,
                        node: next,
                    });
                }
            }
        }
        // The edges from the last node back to the start.
        let mut path = Vec::new();
        let mut node = best.1;
        let mut entry = None;
        while let Some(n) = node {
            entry = Some(n);
            node = seen[&n].1.map(|(e, forward)| {
                path.push((e as usize, forward));
                let edge = &self.edges[e as usize];
                if forward { edge.a } else { edge.b }
            });
        }
        path.reverse();
        let mut way = Way {
            points: vec![start.point],
            length: 0.0,
            minor: 0.0,
            start,
            end,
        };
        let mut add = |line: usize, points: &mut dyn Iterator<Item = Point>| {
            for p in points {
                let d = distance(way.points[way.points.len() - 1], p);
                if d > 0.0 {
                    way.length += d;
                    if lines[line].minor {
                        way.minor += d;
                    }
                    way.points.push(p);
                }
            }
        };
        let stretch = |line: usize, from: usize, to: usize| lines[line].points[from..=to].iter();
        // From a place to the first (or last) point of its edge.
        let (sl, el) = (start.line, end.line);
        match (entry, best.1) {
            (Some(entry), Some(exit)) => {
                // Both ends of a ring are one node: the shorter way round.
                let back = entry == first.a && (entry != first.b || s <= first.length - s);
                if back {
                    let p = stretch(sl, first.from as usize, start.segment);
                    add(sl, &mut p.rev().copied());
                } else {
                    let p = stretch(sl, start.segment + 1, first.to as usize);
                    add(sl, &mut p.copied());
                }
                for (e, forward) in path {
                    let e = &self.edges[e];
                    let p = stretch(e.line as usize, e.from as usize, e.to as usize);
                    if forward {
                        add(e.line as usize, &mut p.copied());
                    } else {
                        add(e.line as usize, &mut p.rev().copied());
                    }
                }
                if exit == last.a && (exit != last.b || t <= last.length - t) {
                    let p = stretch(el, last.from as usize, end.segment);
                    add(el, &mut p.copied());
                } else {
                    let p = stretch(el, end.segment + 1, last.to as usize);
                    add(el, &mut p.rev().copied());
                }
            }
            _ if s <= t => {
                let p = lines[sl].points[start.segment + 1..].iter();
                add(sl, &mut p.take(end.segment - start.segment).copied());
            }
            _ => {
                let p = lines[sl].points[end.segment + 1..=start.segment].iter();
                add(sl, &mut p.rev().copied());
            }
        }
        add(el, &mut std::iter::once(end.point));
        way
    }
}

/// Why there is no way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoWay {
    NoRoadAtStart,
    NoRoadAtEnd,
    /// The roads at the two points do not meet.
    NotConnected,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(minor: bool, points: &[Point]) -> Line {
        Line {
            kind: LineKind::Road,
            minor,
            points: points.to_vec(),
        }
    }

    /// A road along x, one that leaves it at 1000 and comes back at 3000,
    /// a track straight across, an unconnected road and a railway.
    fn lines() -> Vec<Line> {
        let mut rail = line(false, &[(0.0, -50.0), (4000.0, -50.0)]);
        rail.kind = LineKind::Railway;
        vec![
            line(
                false,
                &[(0.0, 0.0), (1000.0, 0.0), (2000.0, 0.0), (4000.0, 0.0)],
            ),
            line(false, &[(1000.0, 0.0), (1000.0, 1000.0), (3000.0, 1000.0)]),
            line(true, &[(3000.0, 1000.0), (2000.0, 0.0)]),
            line(false, &[(0.0, 5000.0), (1000.0, 5000.0)]),
            rail,
        ]
    }

    fn setup() -> (Vec<Line>, Vec<[f64; 4]>, Network) {
        let l = lines();
        let b = l.iter().map(bounds).collect();
        let n = Network::new(&l);
        (l, b, n)
    }

    #[test]
    fn nearest_road_and_stretches() {
        let (l, b, n) = setup();
        let road = |l: &Line| l.kind == LineKind::Road;
        let p = nearest(&l, &b, (500.0, -40.0), 1000.0, road).unwrap();
        assert_eq!((p.point, p.distance), ((500.0, 0.0), 40.0));
        assert_eq!(p.heading(&l), 0.0);
        let p = nearest(&l, &b, (500.0, -40.0), 1000.0, |_| true).unwrap();
        assert_eq!((p.line, p.distance), (4, 10.0));
        assert!(nearest(&l, &b, (500.0, -400.0), 100.0, road).is_none());

        let s = inside(&l[0], (1000.0, 0.0), 500.0);
        assert_eq!(s, [[(500.0, 0.0), (1000.0, 0.0), (1500.0, 0.0)]]);
        assert!(inside(&l[0], (1000.0, 600.0), 500.0).is_empty());
        let mut c = n.crossings((1500.0, 0.0), 800.0);
        c.sort_by(|a, b| a.0.0.total_cmp(&b.0.0));
        assert_eq!(c, [((1000.0, 0.0), 3), ((2000.0, 0.0), 3)]);
    }

    #[test]
    fn ways() {
        let (l, b, n) = setup();
        let way = |f, t| n.way(&l, &b, f, t, 500.0);
        // Along one road, both ways, over nodes and within an edge.
        let w = way((100.0, 10.0), (3500.0, 0.0)).unwrap();
        assert_eq!((w.length, w.minor), (3400.0, 0.0));
        assert_eq!(w.points.first(), Some(&(100.0, 0.0)));
        assert_eq!(w.points.last(), Some(&(3500.0, 0.0)));
        assert_eq!(w.start.distance, 10.0);
        assert_eq!(way((3500.0, 0.0), (100.0, 0.0)).unwrap().length, 3400.0);
        assert_eq!(way((300.0, 0.0), (700.0, 0.0)).unwrap().length, 400.0);
        assert_eq!(way((700.0, 0.0), (300.0, 0.0)).unwrap().length, 400.0);
        // Round the corner of a line without a node there.
        let w = way((1000.0, 500.0), (1500.0, 1000.0)).unwrap();
        assert_eq!(
            w.points,
            [(1000.0, 500.0), (1000.0, 1000.0), (1500.0, 1000.0)]
        );
        let w = way((1500.0, 1000.0), (1000.0, 500.0)).unwrap();
        assert_eq!(w.length, 1000.0);
        // The track counts double: worth it from here, not from there.
        let w = way((2900.0, 1000.0), (2100.0, 0.0)).unwrap();
        assert_eq!(w.length.round(), 1614.0);
        assert_eq!(w.minor.round(), 1414.0);
        let w = way((1200.0, 1000.0), (1900.0, 0.0)).unwrap();
        assert_eq!((w.length, w.minor), (2100.0, 0.0));
    }

    #[test]
    fn follows() {
        let (l, b, n) = setup();
        let at = |p| nearest(&l, &b, p, 10.0, |l| l.kind == LineKind::Road).unwrap();
        // Straight on over the crossing at 1000, both ways.
        let f = n.follow(&l, &at((900.0, 0.0)), true, 300.0);
        assert_eq!(f, [(900.0, 0.0), (1000.0, 0.0), (1200.0, 0.0)]);
        let f = n.follow(&l, &at((1200.0, 0.0)), false, 300.0);
        assert_eq!(f, [(1200.0, 0.0), (1000.0, 0.0), (900.0, 0.0)]);
        // Where the road ends, and round a corner into another line.
        let f = n.follow(&l, &at((100.0, 0.0)), false, 300.0);
        assert_eq!(f, [(100.0, 0.0), (0.0, 0.0)]);
        let f = n.follow(&l, &at((1000.0, 50.0)), false, 100.0);
        assert_eq!(length(&f), 100.0);
        assert_eq!(f[1], (1000.0, 0.0));
    }

    #[test]
    fn no_way() {
        let (l, b, n) = setup();
        let way = |f, t| n.way(&l, &b, f, t, 500.0).unwrap_err();
        assert_eq!(way((0.0, 0.0), (0.0, 5000.0)), NoWay::NotConnected);
        assert_eq!(way((0.0, 9000.0), (0.0, 0.0)), NoWay::NoRoadAtStart);
        assert_eq!(way((0.0, 0.0), (0.0, 9000.0)), NoWay::NoRoadAtEnd);
    }

    #[test]
    fn ring() {
        let l = vec![
            line(
                false,
                &[
                    (0.0, 0.0),
                    (0.0, 100.0),
                    (100.0, 100.0),
                    (100.0, 0.0),
                    (0.0, 0.0),
                ],
            ),
            line(false, &[(0.0, 0.0), (-100.0, 0.0)]),
        ];
        let b: Vec<_> = l.iter().map(bounds).collect();
        let n = Network::new(&l);
        let len = |f, t| n.way(&l, &b, f, t, 10.0).unwrap().length;
        assert_eq!(len((0.0, 50.0), (50.0, 0.0)), 100.0);
        assert_eq!(len((50.0, 0.0), (-100.0, 0.0)), 150.0);
        assert_eq!(len((-100.0, 0.0), (0.0, 50.0)), 150.0);
    }
}

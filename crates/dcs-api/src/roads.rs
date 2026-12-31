//! Finding roads and ways along them (see [`dcs_terrain::routes`]). The
//! lines are DCS's own; the way is ours, so DCS may choose another.

use std::sync::Arc;

use dcs_terrain::features::{Line, LineKind, simplify};
use dcs_terrain::routes::{self, NoWay};
use serde::Serialize;

use crate::{AppState, MapFeatures};

/// How far from a road a route may start and end.
const REACH: f64 = 5_000.0;
/// `nearest_road` looks this far, as DCS's mission editor does.
const NEAREST: f64 = 40_000.0;
pub const MAX_RADIUS: f64 = 20_000.0;
/// Most points and crossings sent for an area, points for a route.
const AREA_POINTS: usize = 600;
const CROSSINGS: usize = 100;
const ROUTE_POINTS: usize = 150;

/// What to look for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoadFilter {
    /// Any road, also farm tracks and ramps.
    Any,
    /// No farm tracks and ramps.
    Main,
    Railway,
}

impl RoadFilter {
    fn takes(self, l: &Line) -> bool {
        match self {
            RoadFilter::Any => l.kind == LineKind::Road,
            RoadFilter::Main => l.kind == LineKind::Road && !l.minor,
            RoadFilter::Railway => l.kind == LineKind::Railway,
        }
    }
}

fn kind(l: &Line) -> &'static str {
    match (l.kind, l.minor) {
        (LineKind::Railway, _) => "railway",
        (_, true) => "track",
        _ => "road",
    }
}

#[derive(Serialize, Debug)]
pub struct RoadPlace {
    pub east: f64,
    pub north: f64,
    /// Metres from the point asked about.
    pub distance: f64,
    /// `road`, `track` (farm tracks, ramps) or `railway`.
    pub kind: &'static str,
    /// Degrees, one of the road's two directions there (0 to 180).
    pub heading: f64,
}

#[derive(Serialize, Debug)]
pub struct RoadLine {
    pub kind: &'static str,
    /// Metres inside the area.
    pub length: f64,
    /// `[east, north]`.
    pub points: Vec<[f64; 2]>,
}

#[derive(Serialize, Debug)]
pub struct Crossing {
    pub east: f64,
    pub north: f64,
    /// Roads that leave it.
    pub roads: usize,
}

#[derive(Serialize, Debug)]
pub struct RoadsNear {
    /// Longest first.
    pub lines: Vec<RoadLine>,
    /// Nearest first.
    pub crossings: Vec<Crossing>,
    /// Lines and crossings left out because there are too many.
    pub more_lines: usize,
    pub more_crossings: usize,
}

#[derive(Serialize, Debug)]
pub struct RoadRoute {
    /// Metres along the roads, and of those on tracks.
    pub length: f64,
    pub on_tracks: f64,
    /// Metres in a straight line between the points asked about.
    pub straight: f64,
    pub start: RoadPlace,
    pub end: RoadPlace,
    /// `[east, north]`, simplified.
    pub points: Vec<[f64; 2]>,
}

fn load(state: &AppState, theatre: &str) -> Result<Arc<MapFeatures>, String> {
    let f = state.features(theatre)?;
    if f.features.lines.is_empty() {
        return Err(format!(
            "the roads of {theatre} are not known yet: read the map first (Read map; MCP: read_map)"
        ));
    }
    Ok(f)
}

fn place(lines: &[Line], p: &routes::Place) -> RoadPlace {
    RoadPlace {
        east: p.point.1,
        north: p.point.0,
        distance: p.distance,
        kind: kind(&lines[p.line]),
        heading: p.heading(lines).to_degrees().rem_euclid(180.0),
    }
}

fn swap(points: &[(f64, f64)]) -> Vec<[f64; 2]> {
    points.iter().map(|&(x, z)| [z, x]).collect()
}

/// The nearest road to a point.
pub fn nearest_road(
    state: &AppState,
    theatre: &str,
    east: f64,
    north: f64,
    filter: RoadFilter,
) -> Result<RoadPlace, String> {
    let f = load(state, theatre)?;
    let lines = &f.features.lines;
    routes::nearest(lines, &f.bounds, (north, east), NEAREST, |l| {
        filter.takes(l)
    })
    .map(|p| place(lines, &p))
    .ok_or_else(|| format!("there is none within {} km", NEAREST / 1000.0))
}

/// The roads in a circle, and where they cross (not for railways).
pub fn roads_near(
    state: &AppState,
    theatre: &str,
    east: f64,
    north: f64,
    radius: f64,
    filter: RoadFilter,
) -> Result<RoadsNear, String> {
    if !(radius > 0.0 && radius <= MAX_RADIUS) {
        return Err(format!("the radius must be up to {MAX_RADIUS} m"));
    }
    let f = load(state, theatre)?;
    let centre = (north, east);
    // Coarser for larger areas.
    let tolerance = (radius / 200.0).max(2.0);
    let mut lines = Vec::new();
    for (l, b) in f.features.lines.iter().zip(&f.bounds) {
        if !filter.takes(l)
            || b[0] > north + radius
            || b[2] < north - radius
            || b[1] > east + radius
            || b[3] < east - radius
        {
            continue;
        }
        for s in routes::inside(l, centre, radius) {
            lines.push(RoadLine {
                kind: kind(l),
                length: routes::length(&s),
                points: swap(&simplify(&s, tolerance)),
            });
        }
    }
    lines.sort_by(|a, b| b.length.total_cmp(&a.length));
    let all = lines.len();
    let mut points = 0;
    lines.retain(|l| {
        points += l.points.len();
        points <= AREA_POINTS
    });
    let mut crossings: Vec<Crossing> = Vec::new();
    // Crossings count tracks too: left out where only real roads are wanted.
    if filter == RoadFilter::Any {
        crossings = network(&f)
            .crossings(centre, radius)
            .into_iter()
            .map(|((x, z), roads)| Crossing {
                east: z,
                north: x,
                roads,
            })
            .collect();
        let d = |c: &Crossing| (c.east - east).hypot(c.north - north);
        crossings.sort_by(|a, b| d(a).total_cmp(&d(b)));
    }
    let crossed = crossings.len();
    crossings.truncate(CROSSINGS);
    Ok(RoadsNear {
        more_lines: all - lines.len(),
        more_crossings: crossed - crossings.len(),
        lines,
        crossings,
    })
}

fn network(f: &MapFeatures) -> &routes::Network {
    f.network
        .get_or_init(|| routes::Network::new(&f.features.lines))
}

/// The way along the roads between two points (east, north).
pub fn road_route(
    state: &AppState,
    theatre: &str,
    from: (f64, f64),
    to: (f64, f64),
) -> Result<RoadRoute, String> {
    let f = load(state, theatre)?;
    let lines = &f.features.lines;
    let km = REACH / 1000.0;
    let w = network(&f)
        .way(lines, &f.bounds, (from.1, from.0), (to.1, to.0), REACH)
        .map_err(|e| match e {
            NoWay::NoRoadAtStart => format!("there is no road within {km} km of the start"),
            NoWay::NoRoadAtEnd => format!("there is no road within {km} km of the end"),
            NoWay::NotConnected => "the roads at the two points are not connected".to_owned(),
        })?;
    let mut tolerance = 10.0;
    let mut points = simplify(&w.points, tolerance);
    while points.len() > ROUTE_POINTS {
        tolerance *= 1.5;
        points = simplify(&w.points, tolerance);
    }
    Ok(RoadRoute {
        length: w.length,
        on_tracks: w.minor,
        straight: (from.0 - to.0).hypot(from.1 - to.1),
        start: place(lines, &w.start),
        end: place(lines, &w.end),
        points: swap(&points),
    })
}

/// Where the vehicles of a column stand.
#[derive(Debug)]
pub struct Column {
    /// East, north, heading in degrees; the lead first.
    pub units: Vec<(f64, f64, f64)>,
    /// How many of them stand beyond the end of the road, in line with it.
    pub off_road: usize,
}

/// A column of `count` vehicles on the road nearest to `lead` (east, north),
/// `spacing` metres apart along the road, the others behind the lead. It
/// faces the way to `next`, or without one the road's direction nearer to
/// `heading` (degrees).
pub fn column(
    state: &AppState,
    theatre: &str,
    lead: (f64, f64),
    next: Option<(f64, f64)>,
    heading: f64,
    count: usize,
    spacing: f64,
) -> Result<Column, String> {
    let f = load(state, theatre)?;
    let lines = &f.features.lines;
    let start = routes::nearest(lines, &f.bounds, (lead.1, lead.0), NEAREST, |l| {
        RoadFilter::Any.takes(l)
    })
    .ok_or_else(|| format!("there is no road within {} km", NEAREST / 1000.0))?;
    let net = network(&f);
    let by_heading = heading.to_radians().sin_cos();
    let mut facing = (by_heading.1, by_heading.0);
    if let Some(next) = next {
        let to = (next.1, next.0);
        let away = (to.0 - start.point.0, to.1 - start.point.1);
        if away.0.hypot(away.1) > 1.0 {
            facing = away;
        }
        if let Ok(w) = net.way(lines, &f.bounds, start.point, to, REACH)
            && w.start.distance < 1.0
            && w.points.len() > 1
        {
            let (a, b) = (w.points[0], w.points[1]);
            facing = (b.0 - a.0, b.1 - a.1);
        }
    }
    let road = start.heading(lines).sin_cos();
    let along = facing.0 * road.1 + facing.1 * road.0 >= 0.0;
    let length = spacing * count.saturating_sub(1) as f64;
    // Behind the lead: against the direction it faces.
    let behind = net.follow(lines, &start, !along, length);
    let mut units = Vec::new();
    let mut off_road = 0;
    let sign = if along { 1.0 } else { -1.0 };
    // Direction of travel, towards the lead.
    let mut dir = (road.1 * sign, road.0 * sign);
    let (mut k, mut walked) = (0, 0.0);
    for i in 0..count {
        let want = spacing * i as f64;
        while k + 1 < behind.len() {
            let (a, b) = (behind[k], behind[k + 1]);
            let d = (a.0 - b.0).hypot(a.1 - b.1);
            if d > 0.0 {
                dir = ((a.0 - b.0) / d, (a.1 - b.1) / d);
            }
            // A little over, for sums of many short stretches.
            if walked + d + 0.01 >= want {
                break;
            }
            walked += d;
            k += 1;
        }
        let rest = want - walked;
        if k + 1 >= behind.len() && rest > 0.01 {
            off_road += 1;
        }
        let p = behind[k];
        units.push((
            p.1 - dir.1 * rest,
            p.0 - dir.0 * rest,
            dir.1.atan2(dir.0).to_degrees().rem_euclid(360.0),
        ));
    }
    Ok(Column { units, off_road })
}

// Parking stands: which are taken, which suit a group, and which stands a
// group gets when it is put on one.
import type { Airbase, Group, Stand, StandParam } from "./api";

export const isAircraft = (g: Group) => g.category === "plane" || g.category === "helicopter";

/// Whether a stand takes this group's aircraft. The aircraft's own size is
/// not known yet; only helicopter or aeroplane stands are told apart.
export const fits = (s: Stand, g: Group) => (g.category === "helicopter" ? s.helicopters : s.airplanes);

/// Stands of airfield `airbase` taken by units, by spot number.
export function taken(groups: Group[], airbase: number): Map<number, { group: Group; unit: number }> {
  const map = new Map<number, { group: Group; unit: number }>();
  for (const group of groups) {
    if (group.airbase !== airbase) continue;
    group.units.forEach((u, unit) => {
      if (u.parking != null) map.set(u.parking, { group, unit });
    });
  }
  return map;
}

/// The stands a parked group's units are on, or a message if one is unknown.
export function unitStands(g: Group, airbase: Airbase): Stand[] | string {
  const out: Stand[] = [];
  for (const u of g.units) {
    const s = airbase.parking.find((s) => s.index === u.parking);
    if (!s) return `the parking spot of ${u.name} is not known; choose parking on the map for the whole group`;
    out.push(s);
  }
  return out;
}

/// Stands for a whole group put on `first`: the first unit there, the others
/// on the nearest free stands that suit them.
export function groupStands(g: Group, airbase: Airbase, first: Stand, groups: Group[]): Stand[] | string {
  const busy = taken(groups, airbase.id);
  const free = (s: Stand) => {
    const t = busy.get(s.index);
    return !t || t.group.file === g.file;
  };
  if (!fits(first, g)) return `stand ${first.name} is not for ${g.category === "helicopter" ? "helicopters" : "aeroplanes"}`;
  if (!free(first)) return `stand ${first.name} is taken by ${busy.get(first.index)!.group.name}`;
  const others = airbase.parking
    .filter((s) => s !== first && fits(s, g) && free(s))
    .sort((a, b) => dist(a, first) - dist(b, first));
  if (others.length < g.units.length - 1) return `not enough free parking spots at ${airbase.name}`;
  return [first, ...others.slice(0, g.units.length - 1)];
}

/// Stands with one unit moved to `to`, or a message why not.
export function moveUnit(g: Group, airbase: Airbase, unit: number, to: Stand, groups: Group[]): Stand[] | string {
  const current = unitStands(g, airbase);
  if (typeof current === "string") return current;
  if (!fits(to, g)) return `stand ${to.name} is not for ${g.category === "helicopter" ? "helicopters" : "aeroplanes"}`;
  const t = taken(groups, airbase.id).get(to.index);
  if (t && !(t.group.file === g.file && t.unit === unit)) return `stand ${to.name} is taken by ${t.group.name}`;
  return current.map((s, i) => (i === unit ? to : s));
}

const dist = (a: Stand, b: Stand) => Math.hypot(a.east - b.east, a.north - b.north);

/// The stand nearest to a point within `maxDistance` metres (at least its own size).
export function standAt(airbases: Airbase[], east: number, north: number, maxDistance: number) {
  let best: { airbase: Airbase; stand: Stand; d: number } | null = null;
  for (const airbase of airbases) {
    for (const stand of airbase.parking) {
      const d = Math.hypot(stand.east - east, stand.north - north);
      if (d <= Math.max(maxDistance, Math.min(stand.width, stand.length) / 2) && (!best || d < best.d))
        best = { airbase, stand, d };
    }
  }
  return best;
}

export const toParam = (s: Stand): StandParam => ({ index: s.index, name: s.name, x: s.north, y: s.east, alt: s.height });

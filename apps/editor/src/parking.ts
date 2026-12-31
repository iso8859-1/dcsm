// Parking stands: which are taken, which suit a group, and which stands a
// group gets when it is put on one.
import type { AircraftSize, Airbase, Group, Stand, StandParam } from "./api";

export type Sizes = Record<string, AircraftSize>;

export const isAircraft = (g: Group) => g.category === "plane" || g.category === "helicopter";

/// The airfields a group can start from or land at, by name; planes need a
/// runway.
export function airfieldsFor(category: string, all: Airbase[]): Airbase[] {
  return all
    .filter((b) => b.category === 0 && (category === "helicopter" || b.runways.length > 0))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/// Why a unit's aircraft does not fit a stand, or null if it does. Uses the
/// aircraft's size from DCS (span, length, height; a stand height of 0 has
/// no limit) when known, and the stand's helicopter/aeroplane flag.
export function misfit(s: Stand, g: Group, unit: number, sizes: Sizes): string | null {
  if (g.category === "helicopter" ? !s.helicopters : !s.airplanes)
    return g.category === "helicopter" ? "not for helicopters" : "not for aeroplanes";
  const type = g.units[unit]?.type;
  const size = type ? sizes[type] : undefined;
  if (!size) return null;
  const too = (what: string, a: number | null, b: number) => (a != null && b > 0 && a > b + 0.01 ? what : null);
  const r = [too("span", size.span, s.width), too("length", size.length, s.length), too("height", size.height, s.height)].filter(
    (x) => x,
  );
  return r.length ? `too small for ${type} (${r.join(", ")})` : null;
}

/// Whether a stand takes one unit (or, without `unit`, every unit) of a group.
export function fits(s: Stand, g: Group, sizes: Sizes, unit?: number): boolean {
  if (unit != null) return misfit(s, g, unit, sizes) == null;
  return g.units.every((_, i) => misfit(s, g, i, sizes) == null);
}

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
export function groupStands(g: Group, airbase: Airbase, first: Stand, groups: Group[], sizes: Sizes): Stand[] | string {
  const busy = taken(groups, airbase.id);
  const free = (s: Stand) => {
    const t = busy.get(s.index);
    return !t || t.group.file === g.file;
  };
  const why = misfit(first, g, 0, sizes);
  if (why) return `stand ${first.name} is ${why}`;
  if (!free(first)) return `stand ${first.name} is taken by ${busy.get(first.index)!.group.name}`;
  // Each further unit takes the nearest free stand that fits its aircraft.
  const used = new Set([first.index]);
  const out = [first];
  for (let i = 1; i < g.units.length; i++) {
    const next = airbase.parking
      .filter((s) => !used.has(s.index) && free(s) && misfit(s, g, i, sizes) == null)
      .sort((a, b) => dist(a, first) - dist(b, first))[0];
    if (!next) return `not enough free parking spots for ${g.units[i].type} at ${airbase.name}`;
    used.add(next.index);
    out.push(next);
  }
  return out;
}

/// Stands with one unit moved to `to`, or a message why not.
export function moveUnit(
  g: Group,
  airbase: Airbase,
  unit: number,
  to: Stand,
  groups: Group[],
  sizes: Sizes,
): Stand[] | string {
  const current = unitStands(g, airbase);
  if (typeof current === "string") return current;
  const why = misfit(to, g, unit, sizes);
  if (why) return `stand ${to.name} is ${why}`;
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

/// Free stands for a copy of a parked group, as near to it as possible.
export function copyStands(g: Group, airbase: Airbase, groups: Group[], sizes: Sizes): Stand[] | string {
  const copy: Group = { ...g, file: "" };
  const lead = g.units[0];
  const near = [...airbase.parking].sort(
    (a, b) => Math.hypot(a.east - lead.east, a.north - lead.north) - Math.hypot(b.east - lead.east, b.north - lead.north),
  );
  const busy = taken(groups, airbase.id);
  for (const first of near) {
    if (busy.has(first.index) || misfit(first, copy, 0, sizes)) continue;
    const r = groupStands(copy, airbase, first, groups, sizes);
    if (typeof r !== "string") return r;
  }
  return `not enough free parking spots at ${airbase.name} for a copy`;
}

/// The group's stands plus a free one for a new unit (a copy of its last),
/// as near to the last unit as possible.
export function addedUnitStands(g: Group, airbase: Airbase, groups: Group[], sizes: Sizes): Stand[] | string {
  const current = unitStands(g, airbase);
  if (typeof current === "string") return current;
  const last = current[current.length - 1];
  const grown: Group = { ...g, units: [...g.units, g.units[g.units.length - 1]] };
  const busy = taken(groups, airbase.id);
  const next = airbase.parking
    .filter((s) => !busy.has(s.index) && misfit(s, grown, g.units.length, sizes) == null)
    .sort((a, b) => dist(a, last) - dist(b, last))[0];
  if (!next) return `no free parking spot at ${airbase.name} for another ${g.units[g.units.length - 1].type}`;
  return [...current, next];
}

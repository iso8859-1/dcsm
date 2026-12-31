// Where the attacks of a group go, for the map.
import type { Airbase, Attack, Group } from "./api";

export interface AttackMark {
  from: [number, number];
  east: number;
  north: number;
  /// Zone or spread, metres.
  radius: number;
  waypoint: number;
}

/// The target and what it is (a key of the weapon lists), if it exists.
export function attackTarget(a: Attack, groups: Group[], airbases: Airbase[]) {
  if (a.kind === "bombing_runway") {
    const b = airbases.find((x) => x.id === a.airbase);
    return b && { what: "runway", east: b.east, north: b.north };
  }
  if (a.kind === "attack_group") {
    const g = groups.find((x) => x.id === a.target_group);
    const u = g?.units[0];
    return g && u && { what: g.category, east: u.east, north: u.north };
  }
  if (a.kind === "attack_unit") {
    for (const g of groups) {
      const u = g.units.find((x) => x.id === a.target_unit);
      if (u) return { what: g.category, east: u.east, north: u.north };
    }
    return undefined;
  }
  return a.east == null || a.north == null ? undefined : { what: "point", east: a.east, north: a.north };
}

export function attackMarks(g: Group, groups: Group[], airbases: Airbase[]): AttackMark[] {
  return g.route.flatMap((p, waypoint) =>
    p.attacks.flatMap((a) => {
      const t = a.enabled && attackTarget(a, groups, airbases);
      if (!t) return [];
      return [{ from: [p.east, p.north] as [number, number], east: t.east, north: t.north, radius: a.radius ?? 0, waypoint }];
    }),
  );
}

export function circle(east: number, north: number, r: number): [number, number][] {
  return Array.from({ length: 73 }, (_, k) => {
    const a = (k / 72) * 2 * Math.PI;
    return [east + r * Math.sin(a), north + r * Math.cos(a)];
  });
}

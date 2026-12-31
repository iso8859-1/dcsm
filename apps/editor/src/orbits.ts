// About where a group orbits, for the map. DCS does not say how exactly it
// flies a pattern: turns are drawn as in a 25° bank, a race-track to the
// left, an anchored orbit from the waypoint along its hot leg.
import type { Group } from "./api";

type Point = [number, number];

const turnRadius = (speed: number) => Math.min(20_000, Math.max(300, speed ** 2 / (9.81 * Math.tan((25 * Math.PI) / 180))));

/// Two legs with half circles between them; `side`: 1 right, -1 left.
function oval(from: Point, bearing: number, length: number, width: number, side: 1 | -1): Point[] {
  const along: Point = [Math.sin(bearing), Math.cos(bearing)];
  const across: Point = [Math.cos(bearing) * side, -Math.sin(bearing) * side];
  const r = width / 2;
  const at = (a: number, c: number): Point => [
    from[0] + along[0] * a + across[0] * c,
    from[1] + along[1] * a + across[1] * c,
  ];
  const out: Point[] = [at(0, 0)];
  const steps = 24;
  for (let i = 0; i <= steps; i++) {
    const t = (i / steps) * Math.PI;
    out.push(at(length + r * Math.sin(t), r - r * Math.cos(t)));
  }
  for (let i = 0; i <= steps; i++) {
    const t = (i / steps) * Math.PI;
    out.push(at(-r * Math.sin(t), r + r * Math.cos(t)));
  }
  return out;
}

export function orbitPaths(g: Group): { points: Point[]; z: number | null }[] {
  return g.route.flatMap((p, i) => {
    const o = p.orbit;
    if (!o || !o.enabled) return [];
    const here: Point = [p.east, p.north];
    const r = turnRadius(o.flown_speed ?? 150);
    const z = o.flown_altitude;
    if (o.pattern === "Anchored") {
      const bearing = ((o.hot_leg ?? 0) * Math.PI) / 180;
      return [{ points: oval(here, bearing, o.leg_length ?? 92_500, o.width ?? 37_000, o.clockwise ? 1 : -1), z }];
    }
    const next = g.route[i + 1];
    if (o.pattern === "Race-Track" && next) {
      const [de, dn] = [next.east - p.east, next.north - p.north];
      return [{ points: oval(here, Math.atan2(de, dn), Math.hypot(de, dn), 2 * r, -1), z }];
    }
    const points = Array.from({ length: 73 }, (_, k): Point => {
      const a = (k / 72) * 2 * Math.PI;
      return [here[0] + r * Math.sin(a), here[1] + r * Math.cos(a)];
    });
    return [{ points, z }];
  });
}

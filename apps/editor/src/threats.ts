// Threat circles: how far air defences and ships see and shoot. The ranges
// (threats.json) are made by the threat guide's ranges.py from DCS's data.
import { LayerExtension, type Layer } from "@deck.gl/core";
import type { Group } from "./api";
import data from "./threats.json";

/// Metres; what is not known is left out.
interface Ranges {
  /// Maximum engagement range against aircraft, and its ceiling.
  threat?: number;
  top?: number;
  /// Detection range, and the highest altitude it works at.
  detect?: number;
  seen?: number;
}
const RANGES = data as Record<string, Ranges>;

export interface ThreatSettings {
  red: boolean;
  blue: boolean;
  detect: boolean;
  engage: boolean;
  /// Of the full range.
  percent: number;
}
const DEFAULTS: ThreatSettings = { red: true, blue: false, detect: false, engage: true, percent: 100 };
const KEY = "dcsm.threats";

export function loadThreats(): ThreatSettings {
  try {
    return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) ?? "{}") };
  } catch {
    return DEFAULTS;
  }
}
export const saveThreats = (s: ThreatSettings) => localStorage.setItem(KEY, JSON.stringify(s));

export const THREAT_COLORS = {
  red: { detect: [240, 200, 0], engage: [225, 30, 30] },
  blue: { detect: [130, 235, 130], engage: [40, 110, 255] },
} as const;

export interface Threat {
  side: "red" | "blue";
  kind: "detect" | "engage";
  east: number;
  north: number;
  radius: number;
  /// Of the dome, above the unit.
  height: number;
}

/// Ceiling where none is known (most ships).
const CEILING = 20_000;

/// The circles of the units of the chosen sides, largest first. Units of a
/// group with the same range close together, as the launchers of a site,
/// share one.
export function threatsOf(groups: Group[], s: ThreatSettings): Threat[] {
  const out: Threat[] = [];
  const scale = s.percent / 100;
  for (const g of groups) {
    const side = g.side;
    if ((side !== "red" && side !== "blue") || !s[side]) continue;
    // Statics neither look nor shoot.
    if (g.category !== "vehicle" && g.category !== "ship") continue;
    const own: Threat[] = [];
    for (const u of g.units) {
      const r = RANGES[u.type];
      if (!r) continue;
      const add = (kind: Threat["kind"], range: number | undefined, ceiling = CEILING) => {
        if (!range) return;
        const radius = range * scale;
        if (own.some((o) => o.kind === kind && o.radius === radius && Math.hypot(o.east - u.east, o.north - u.north) < range / 10)) return;
        // Straight up it reaches no farther than to the side.
        own.push({ side, kind, east: u.east, north: u.north, radius, height: Math.min(radius, ceiling) });
      };
      if (s.detect) add("detect", r.detect, r.seen);
      if (s.engage) add("engage", r.threat, r.top);
    }
    out.push(...own);
  }
  return out.sort((a, b) => b.radius - a.radius);
}

/// Half an ellipsoid, one metre in radius and height, with a short wall
/// below it where the ground falls away.
export const DOME = (() => {
  const [sides, rings, wall] = [96, 24, 0.06];
  const positions: number[] = [];
  const indices: number[] = [];
  for (let i = 0; i <= rings + 1; i++) {
    const a = (Math.max(0, i - 1) / rings) * (Math.PI / 2);
    for (let k = 0; k <= sides; k++) {
      const b = (k / sides) * 2 * Math.PI;
      positions.push(Math.cos(a) * Math.cos(b), Math.cos(a) * Math.sin(b), i ? Math.sin(a) : -wall);
      if (i <= rings && k < sides) {
        const p = i * (sides + 1) + k;
        indices.push(p, p + 1, p + sides + 2, p, p + sides + 2, p + sides + 1);
      }
    }
  }
  const p = new Float32Array(positions);
  return {
    attributes: { positions: { value: p, size: 3 }, normals: { value: p, size: 3 } },
    indices: { value: new Uint32Array(indices), size: 1 },
  };
})();

/// Domes as if of thin glass: clear where one looks straight through, denser
/// at the rim, fainter from inside, so that many of them do not hide the map.
export class Glass extends LayerExtension {
  static extensionName = "Glass";
  static defaultProps = {};
  getShaders(this: Layer) {
    return {
      inject: {
        "fs:#main-end": `
  vec3 across = normalize(cross(dFdx(position_commonspace.xyz), dFdy(position_commonspace.xyz)));
  float facing = abs(dot(across, normalize(cameraPosition - position_commonspace.xyz)));
  float side = gl_FrontFacing ? 1.0 : 0.3;
  fragColor = vec4(vColor.rgb, vColor.a * side * (0.12 + 0.88 * pow(1.0 - facing, 3.0)));
`,
      },
    };
  }
}

/// The domes to draw: of several of a side about as large at about the same place, only
/// the largest.
export function domesOf(threats: Threat[]): Threat[] {
  const out: Threat[] = [];
  for (const t of threats) {
    const same = (o: Threat) =>
      o.side === t.side && o.kind === t.kind && t.radius > o.radius * 0.8 && Math.hypot(o.east - t.east, o.north - t.north) < o.radius * 0.3;
    if (!out.some(same)) out.push(t);
  }
  return out;
}

/// Points around a circle, closed.
export function ring(t: Threat, points = 180): [number, number][] {
  return Array.from({ length: points + 1 }, (_, i) => {
    const a = (i / points) * 2 * Math.PI;
    return [t.east + t.radius * Math.sin(a), t.north + t.radius * Math.cos(a)];
  });
}

// Drawings of the DCS editor: their geometry, what dragging a handle does,
// and DCS's line styles as strokes. Positions are map metres [east, north];
// DCS's fields have x north and y east, `angle` clockwise.
import type { Drawing } from "./api";

export type Point = [number, number];
export type Tool = "line" | "freehand" | "polygon" | "circle" | "oval" | "rect" | "arrow" | "text" | "icon";

/// Tools whose points are clicked; the others are dragged or placed.
export const POINT_TOOLS: Tool[] = ["line", "polygon"];
export const DRAG_TOOLS: Tool[] = ["freehand", "circle", "oval", "rect", "arrow"];

export const LAYERS = ["Author", "Common", "Neutral", "Blue", "Red"];

const rad = (deg: number) => (deg * Math.PI) / 180;

/// Which tool makes a drawing like this one.
export function kindOf(o: Drawing): Tool {
  if (o.primitiveType === "Line") return o.lineMode === "free" ? "freehand" : "line";
  if (o.primitiveType === "TextBox") return "text";
  if (o.primitiveType === "Icon") return "icon";
  return o.polygonMode === "free" ? "polygon" : (o.polygonMode ?? "polygon");
}

export const KIND_LABELS: Record<Tool, string> = {
  line: "Line",
  freehand: "Freehand",
  polygon: "Polygon",
  circle: "Circle",
  oval: "Oval",
  rect: "Rectangle",
  arrow: "Arrow",
  text: "Text",
  icon: "Icon",
};

/// DCS's lines.lua: style, name, thickness it starts with.
export const STYLES: [string, string, number][] = [
  ["solid", "Solid", 8],
  ["solid2", "Solid 2", 16],
  ["dot", "Dot", 16],
  ["dot2", "Dot 2", 16],
  ["dotdash", "Dot Dash", 16],
  ["dash", "Dash", 16],
  ["cross", "Cross", 32],
  ["square", "Square", 15],
  ["strongpoint", "Strong Point", 30],
  ["triangle", "Triangle", 32],
  ["wirefence", "Wire Fence", 32],
  ["boundry1", "Boundary 1", 32],
  ["boundry2", "Boundary 2", 32],
  ["boundry3", "Boundary 3", 32],
  ["boundry4", "Boundary 4", 32],
  ["boundry5", "Boundary 5", 32],
];

export type Color = [number, number, number, number];

/// "0xrrggbbaa"
export function parseColor(s: string | undefined): Color {
  const n = Number.parseInt((s ?? "").replace(/^0x/, ""), 16);
  if (!Number.isFinite(n)) return [255, 0, 0, 255];
  return [Math.floor(n / 2 ** 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255];
}
export const colorString = (c: Color) =>
  "0x" + c.map((v) => Math.round(Math.min(255, Math.max(0, v))).toString(16).padStart(2, "0")).join("");

/// From a drawing's own axes (x up, y right, before turning) to the map.
export function toMap(o: Drawing, x: number, y: number): Point {
  const a = rad(o.angle ?? 0);
  return [o.mapY + x * Math.sin(a) + y * Math.cos(a), o.mapX + x * Math.cos(a) - y * Math.sin(a)];
}
function toOwn(o: Drawing, [east, north]: Point): [number, number] {
  const a = rad(o.angle ?? 0);
  const [n, e] = [north - o.mapX, east - o.mapY];
  return [n * Math.cos(a) + e * Math.sin(a), e * Math.cos(a) - n * Math.sin(a)];
}

/// The corners a drawing is edited by: a polygon's without the last one,
/// which repeats the first.
export function vertices(o: Drawing): Point[] {
  const pts = (o.points ?? []).map((p): Point => [o.mapY + p.y, o.mapX + p.x]);
  if (o.primitiveType === "Polygon" && pts.length > 1) {
    const [a, b] = [pts[0], pts[pts.length - 1]];
    if (a[0] === b[0] && a[1] === b[1]) pts.pop();
  }
  return pts;
}

/// A drawing's line on the map; closed shapes end where they start.
export function outline(o: Drawing): Point[] {
  const kind = kindOf(o);
  const ring = (n: number, f: (i: number) => [number, number]) =>
    Array.from({ length: n + 1 }, (_, i) => toMap(o, ...f(i % n)));
  switch (kind) {
    case "circle":
    case "oval": {
      const [r1, r2] = kind === "circle" ? [o.radius ?? 0, o.radius ?? 0] : [o.r1 ?? 0, o.r2 ?? 0];
      return ring(72, (i) => [r1 * Math.cos((i / 72) * 2 * Math.PI), r2 * Math.sin((i / 72) * 2 * Math.PI)]);
    }
    case "rect": {
      const [h, w] = [(o.height ?? 0) / 2, (o.width ?? 0) / 2];
      return ring(4, (i) => ([[h, -w], [h, w], [-h, w], [-h, -w]] as [number, number][])[i]);
    }
    case "arrow": {
      const l = o.length ?? 0;
      const outline: [number, number][] = [
        [l / 8, 0], [l / 8, (l * 2) / 3], [l / 3, (l * 2) / 3], [0, l],
        [-l / 3, (l * 2) / 3], [-l / 8, (l * 2) / 3], [-l / 8, 0],
      ];
      return ring(7, (i) => outline[i]);
    }
    case "text":
    case "icon":
      return [[o.mapY, o.mapX]];
    default: {
      const v = vertices(o);
      if (v.length > 2 && (o.primitiveType === "Polygon" || o.closed)) v.push(v[0]);
      return v;
    }
  }
}

/// The middle of a drawing, to centre the map on it, and its size in metres.
export function extent(o: Drawing): { centre: Point; size: number } {
  const p = outline(o);
  const [es, ns] = [p.map((q) => q[0]), p.map((q) => q[1])];
  const [w, e, s, n] = [Math.min(...es), Math.max(...es), Math.min(...ns), Math.max(...ns)];
  return { centre: [(w + e) / 2, (s + n) / 2], size: Math.max(e - w, n - s) };
}

// --- Editing by handles.

export interface Handle {
  kind: "vertex" | "insert" | "size" | "rotate";
  index: number;
  position: Point;
}

/// The handles of a selected drawing; `mpp`: metres per pixel.
export function handles(o: Drawing, mpp: number): Handle[] {
  const size = (index: number, x: number, y: number): Handle => ({ kind: "size", index, position: toMap(o, x, y) });
  const rotate = (x: number): Handle => ({ kind: "rotate", index: 0, position: toMap(o, x + 26 * mpp, 0) });
  switch (kindOf(o)) {
    case "circle": {
      const r = o.radius ?? 0;
      return [size(0, r, 0), size(1, 0, r), size(2, -r, 0), size(3, 0, -r)];
    }
    case "oval": {
      const [r1, r2] = [o.r1 ?? 0, o.r2 ?? 0];
      return [size(0, r1, 0), size(1, 0, r2), size(2, -r1, 0), size(3, 0, -r2), rotate(r1)];
    }
    case "rect": {
      const [h, w] = [(o.height ?? 0) / 2, (o.width ?? 0) / 2];
      return [size(0, h, -w), size(1, h, w), size(2, -h, w), size(3, -h, -w), rotate(h)];
    }
    case "arrow":
      return [size(0, 0, o.length ?? 0)];
    case "text":
    case "icon":
      return [rotate(0)];
    default: {
      const v = vertices(o);
      const out = v.map((position, index): Handle => ({ kind: "vertex", index, position }));
      const loop = o.primitiveType === "Polygon" || o.closed;
      // In the middle of an edge, where there is room for it.
      for (let i = 0; i < v.length - (loop ? 0 : 1); i++) {
        const [a, b] = [v[i], v[(i + 1) % v.length]];
        if (Math.hypot(b[0] - a[0], b[1] - a[1]) > 40 * mpp)
          out.push({ kind: "insert", index: i + 1, position: [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2] });
      }
      return out;
    }
  }
}

export type Values = Partial<Drawing>;

/// Corners as DCS stores them, relative to the drawing's position.
export const pointValues = (o: { mapX: number; mapY: number }, v: Point[]) =>
  v.map(([e, n]) => ({ x: n - o.mapX, y: e - o.mapY }));

const turn = (deg: number) => Math.round((((deg % 360) + 360) % 360) * 10) / 10;

/// What dragging changes: the whole drawing (no handle), or by a handle,
/// from `from` to `to`. `snap`: turn in steps of 15 degrees.
export function dragged(o: Drawing, h: Handle | null, from: Point, to: Point, snap = false): Values {
  const [de, dn] = [to[0] - from[0], to[1] - from[1]];
  if (!h) return { mapX: o.mapX + dn, mapY: o.mapY + de };
  const at: Point = [h.position[0] + de, h.position[1] + dn];
  if (h.kind === "vertex" || h.kind === "insert") {
    const v = vertices(o);
    v.splice(h.index, h.kind === "vertex" ? 1 : 0, at);
    return { points: pointValues(o, v) };
  }
  const [e, n] = [at[0] - o.mapY, at[1] - o.mapX];
  if (h.kind === "rotate") {
    const deg = (Math.atan2(e, n) * 180) / Math.PI;
    return { angle: turn(snap ? Math.round(deg / 15) * 15 : deg) };
  }
  const least = 1;
  const [x, y] = toOwn(o, at);
  switch (kindOf(o)) {
    case "circle":
      return { radius: Math.max(least, Math.hypot(e, n)) };
    case "oval":
      return h.index % 2 === 0 ? { r1: Math.max(least, Math.abs(x)) } : { r2: Math.max(least, Math.abs(y)) };
    case "rect": {
      // The opposite corner stays.
      const [hh, ww] = [(o.height ?? 0) / 2, (o.width ?? 0) / 2];
      const [ox, oy] = ([[-hh, ww], [-hh, -ww], [hh, -ww], [hh, ww]] as [number, number][])[h.index];
      const [east, north] = toMap(o, (x + ox) / 2, (y + oy) / 2);
      return {
        mapX: north,
        mapY: east,
        height: Math.max(least, Math.abs(x - ox)),
        width: Math.max(least, Math.abs(y - oy)),
      };
    }
    case "arrow": {
      const deg = (Math.atan2(e, n) * 180) / Math.PI - 90;
      return { length: Math.max(least, Math.hypot(e, n)), angle: turn(snap ? Math.round(deg / 15) * 15 : deg) };
    }
    default:
      return {};
  }
}

/// Without corner `index`; null if too few would be left.
export function withoutVertex(o: Drawing, index: number): Values | null {
  const v = vertices(o);
  if (v.length <= (o.primitiveType === "Polygon" ? 3 : 2)) return null;
  v.splice(index, 1);
  return { points: pointValues(o, v) };
}

/// A new drawing from the points clicked or dragged so far (the last one is
/// at the pointer); null while there are too few. `look`: colours, style, ...
export function make(tool: Tool, pts: Point[], look: Values): Drawing | null {
  const [a, b] = [pts[0], pts[pts.length - 1]];
  if (!a) return null;
  const base = { ...look, name: "", mapX: a[1], mapY: a[0], visible: true } as Drawing;
  const [de, dn] = [b[0] - a[0], b[1] - a[1]];
  const dist = Math.hypot(de, dn);
  const polygon = (polygonMode: Drawing["polygonMode"], v: Values): Drawing => ({
    ...base,
    primitiveType: "Polygon",
    polygonMode,
    ...v,
  });
  switch (tool) {
    case "text":
      return { ...base, primitiveType: "TextBox", text: "New text", angle: 0 };
    case "icon":
      return look.file ? { ...base, primitiveType: "Icon", angle: 0 } : null;
    case "circle":
      return dist > 0 ? polygon("circle", { radius: dist }) : null;
    case "oval":
      return de && dn ? polygon("oval", { r1: Math.abs(dn), r2: Math.abs(de), angle: 0 }) : null;
    case "rect":
      return de && dn
        ? polygon("rect", { mapX: a[1] + dn / 2, mapY: a[0] + de / 2, height: Math.abs(dn), width: Math.abs(de), angle: 0 })
        : null;
    case "arrow":
      return dist > 0 ? polygon("arrow", { length: dist, angle: turn((Math.atan2(de, dn) * 180) / Math.PI - 90) }) : null;
    case "polygon":
      return pts.length > 2 ? polygon("free", { points: pointValues(base, pts) }) : null;
    default:
      return pts.length > 1
        ? {
            ...base,
            primitiveType: "Line",
            lineMode: tool === "freehand" ? "free" : "segments",
            closed: false,
            points: pointValues(base, pts),
          }
        : null;
  }
}

/// Fields the next drawing of a kind takes over from the last one changed.
export function look(o: Drawing): Values {
  const keep = ["colorString", "fillColorString", "style", "thickness", "fontSize", "borderThickness", "file", "scale"] as const;
  return Object.fromEntries(keep.filter((k) => o[k] != null).map((k) => [k, o[k]]));
}
export const DEFAULT_LOOK: Record<"Line" | "Polygon" | "TextBox" | "Icon", Values> = {
  Line: { colorString: "0xff0000ff", style: "solid", thickness: 4 },
  Polygon: { colorString: "0xff0000ff", fillColorString: "0xff000080", style: "solid", thickness: 4 },
  TextBox: { colorString: "0x000000ff", fillColorString: "0xffffffc0", fontSize: 16, borderThickness: 1 },
  Icon: { colorString: "0xffffffff", scale: 1 },
};
export function primitiveOf(tool: Tool): keyof typeof DEFAULT_LOOK {
  if (tool === "line" || tool === "freehand") return "Line";
  return tool === "text" ? "TextBox" : tool === "icon" ? "Icon" : "Polygon";
}

// --- Line styles. DCS repeats a strip along the line, as high as the line
// is thick. These are strips of the same look, made of strokes: `size` is
// width and height, coordinates start at the top left.

interface Pattern {
  size: [number, number];
  /// Lines along the whole strip: y, width.
  full?: [number, number][];
  /// Strokes: x0, y0, x1, y1, width.
  strokes?: [number, number, number, number, number][];
}

const crossed = (x: number, y0: number, y1: number, half: number): [number, number, number, number, number][] => [
  [x - half, y0, x + half, y1, 3],
  [x + half, y0, x - half, y1, 3],
];

/// n crosses in the middle of a line.
function boundary(n: number): Pattern {
  const gap = 13.5 + (n - 1) * 10.75;
  const xs = Array.from({ length: n }, (_, i) => 127.5 + (i - (n - 1) / 2) * 21.5);
  return {
    size: [256, 32],
    strokes: [
      [0, 16, 127.5 - gap, 16, 4],
      [127.5 + gap, 16, 256, 16, 4],
      ...xs.flatMap((x) => crossed(x, 2, 30, 7.5)),
    ],
  };
}

const PATTERNS: Record<string, Pattern> = {
  solid2: { size: [32, 16], full: [[4, 4], [12, 4]] },
  dot: { size: [8, 16], strokes: [[0, 8, 4, 8, 4]] },
  dot2: { size: [8, 16], strokes: [[0, 4, 4, 4, 4], [0, 12, 4, 12, 4]] },
  dotdash: { size: [8, 16], full: [[12, 4]], strokes: [[0, 4, 4, 4, 4]] },
  dash: { size: [16, 16], strokes: [[0, 8, 8, 8, 4]] },
  cross: { size: [64, 32], strokes: [10, 31.5, 53].flatMap((x) => crossed(x, 2, 30, 7.5)) },
  square: { size: [30, 15], strokes: [[0, 2, 14, 2, 2], [14, 1, 14, 14, 2], [14, 13, 29, 13, 2], [29, 1, 29, 14, 2]] },
  strongpoint: { size: [16, 30], full: [[18, 2]], strokes: [[12, 1, 12, 18, 2]] },
  triangle: {
    size: [32, 32],
    full: [[27, 6]],
    // Filled by strokes across.
    strokes: Array.from({ length: 11 }, (_, i): [number, number, number, number, number] => {
      const y = 4 + i * 2;
      const half = ((y - 3) / 21) * 16;
      return [16 - half, y, 16 + half, y, 2.2];
    }),
  },
  wirefence: { size: [128, 32], full: [[17, 2]], strokes: crossed(15, 1, 31, 7.5) },
  boundry1: boundary(1),
  boundry2: boundary(2),
  boundry3: boundary(3),
  boundry4: boundary(4),
  boundry5: boundary(5),
};

export interface Stroke {
  path: Point[];
  /// Metres.
  width: number;
  color: Color;
}

/// Most strokes drawn at once; beyond, lines are shown plain.
const MAX_STROKES = 30_000;

/// The strokes of a line in a style other than solid, within `box` (west,
/// south, east, north), at `mpp` metres per pixel.
export function strokes(path: Point[], o: Drawing, mpp: number, box: number[], out: Stroke[]) {
  const p = PATTERNS[o.style ?? ""];
  const color = parseColor(o.colorString);
  if (!p) return;
  const [w, h] = p.size;
  const scale = ((o.thickness ?? h) / h) * mpp;
  const period = w * scale;
  if (!(period > 0)) return;
  // Too fine to tell apart: a plain line, thinner.
  const fine = period < 3 * mpp;
  let start = 0;
  for (let i = 0; i + 1 < path.length; i++) {
    const [a, b] = [path[i], path[i + 1]];
    const length = Math.hypot(b[0] - a[0], b[1] - a[1]);
    if (length === 0) continue;
    const [ue, un] = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
    const visible = clip(a, b, box);
    if (visible) {
      // `d` along this edge, `y` in the strip (its top is left of the line).
      const at = (d: number, y: number): Point => {
        const side = (h / 2 - y) * scale;
        return [a[0] + ue * d - un * side, a[1] + un * d + ue * side];
      };
      const [from, to] = [visible[0] * length, visible[1] * length];
      for (const [y, width] of p.full ?? []) out.push({ path: [at(from, y), at(to, y)], width: width * scale, color });
      if (fine || out.length > MAX_STROKES) {
        if (!p.full) out.push({ path: [at(from, h / 2), at(to, h / 2)], width: 3 * scale, color });
      } else {
        const last = Math.floor((start + to) / period);
        for (let k = Math.floor((start + from) / period); k <= last; k++) {
          const offset = k * period - start;
          for (const [x0, y0, x1, y1, width] of p.strokes ?? []) {
            let [d0, d1] = [offset + x0 * scale, offset + x1 * scale];
            // Strokes along the line end at the corner, others are left out there.
            if (y0 === y1) {
              [d0, d1] = [Math.max(d0, 0), Math.min(d1, length)];
              if (d1 <= d0) continue;
            } else if (Math.min(d0, d1) < 0 || Math.max(d0, d1) > length) continue;
            out.push({ path: [at(d0, y0), at(d1, y1)], width: width * scale, color });
          }
        }
      }
    }
    start += length;
  }
}

/// The part of a-b within the box, as shares of it; null if none is.
function clip(a: Point, b: Point, [w, s, e, n]: number[]): [number, number] | null {
  let [t0, t1] = [0, 1];
  for (const [p, d, lo, hi] of [
    [a[0], b[0] - a[0], w, e],
    [a[1], b[1] - a[1], s, n],
  ]) {
    if (d === 0) {
      if (p < lo || p > hi) return null;
      continue;
    }
    const [x, y] = [(lo - p) / d, (hi - p) / d];
    t0 = Math.max(t0, Math.min(x, y));
    t1 = Math.min(t1, Math.max(x, y));
  }
  return t0 < t1 ? [t0, t1] : null;
}

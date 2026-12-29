// The objects of the 3D view as boxes and simple trees.
import { SimpleMeshLayer } from "@deck.gl/mesh-layers";
import type { LayerExtension } from "@deck.gl/core";
import type { Look, ThingsTile } from "./ground3d";

type Rgb = [number, number, number];

/// A mesh of flat triangles; `color` per triangle, as a factor.
function mesh(triangles: [number[], number[], number[]][], color: (t: number) => Rgb) {
  const positions = new Float32Array(triangles.length * 9);
  const normals = new Float32Array(triangles.length * 9);
  const colors = new Float32Array(triangles.length * 9);
  triangles.forEach(([a, b, c], t) => {
    const [u, v] = [b.map((x, k) => x - a[k]), c.map((x, k) => x - a[k])];
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    // Outwards from the middle axis.
    const mid = [0, 1, 2].map((k) => (a[k] + b[k] + c[k]) / 3);
    if (n[0] * mid[0] + n[1] * mid[1] + n[2] * (mid[2] - 0.5) < 0) n = n.map((x) => -x);
    const len = Math.hypot(n[0], n[1], n[2]) || 1;
    [a, b, c].forEach((p, k) => {
      positions.set(p, t * 9 + k * 3);
      normals.set(n.map((x) => x / len), t * 9 + k * 3);
      colors.set(color(t), t * 9 + k * 3);
    });
  });
  return {
    attributes: {
      positions: { value: positions, size: 3 },
      normals: { value: normals, size: 3 },
      colors: { value: colors, size: 3 },
    },
  };
}

/// Rings around the z axis (radius, height) joined to a body.
function turned(rings: [number, number][], sides: number): [number[], number[], number[]][] {
  const at = ([r, z]: [number, number], k: number) => {
    const a = (k / sides) * 2 * Math.PI;
    return [r * Math.cos(a), r * Math.sin(a), z];
  };
  const out: [number[], number[], number[]][] = [];
  for (let i = 1; i < rings.length; i++)
    for (let k = 0; k < sides; k++) {
      const [a, b, c, d] = [at(rings[i - 1], k), at(rings[i - 1], k + 1), at(rings[i], k), at(rings[i], k + 1)];
      if (rings[i - 1][0] > 0) out.push([a, b, d]);
      if (rings[i][0] > 0) out.push([a, d, c]);
      else if (rings[i - 1][0] > 0) out[out.length - 1] = [a, b, c];
    }
  return out;
}

/// One metre each way, standing on z = 0; y is its front.
export const BOX = (() => {
  const c = (x: number, y: number, z: number) => [x - 0.5, y - 0.5, z];
  const quad = (a: number[], b: number[], d: number[], e: number[]): [number[], number[], number[]][] => [
    [a, b, d],
    [a, d, e],
  ];
  return mesh(
    [
      ...quad(c(0, 0, 1), c(1, 0, 1), c(1, 1, 1), c(0, 1, 1)),
      ...quad(c(0, 0, 0), c(1, 0, 0), c(1, 0, 1), c(0, 0, 1)),
      ...quad(c(1, 0, 0), c(1, 1, 0), c(1, 1, 1), c(1, 0, 1)),
      ...quad(c(1, 1, 0), c(0, 1, 0), c(0, 1, 1), c(1, 1, 1)),
      ...quad(c(0, 1, 0), c(0, 0, 0), c(0, 0, 1), c(0, 1, 1)),
    ],
    () => [1, 1, 1],
  );
})();

function tree(crown: [number, number][]) {
  const trunk = turned([[0.045, 0], [0.045, 0.3]], 5);
  return mesh([...trunk, ...turned(crown, 7)], (t) => (t < trunk.length ? [1.1, 0.62, 0.45] : [1, 1, 1]));
}
const ROUND = tree([[0, 0.18], [0.36, 0.28], [0.5, 0.55], [0.36, 0.85], [0, 1]]);
const POINTED = tree([[0, 0.12], [0.5, 0.14], [0, 1]]);

const POINTED_TREES = /FIR|SPRUCE|PINE(?!ITALIAN|APPLE)|CYPRESS|POPLAR(?!KATSURA)|JUNIPER|CEDAR/;
const BRIDGE = /^MOST|^MSTIK|BRIDGE|VIADUCT/;

const COLORS: Record<Look, Rgb> = {
  buildings: [205, 138, 116],
  trees: [88, 150, 78],
  fences: [140, 128, 105],
  masts: [92, 94, 102],
  small: [150, 152, 165],
};

/// Per object what the layer needs, made once per tile.
interface Prepared {
  length: number;
  /// East, north, height above the sea.
  at: Float64Array;
  /// Metres above that where it starts.
  base: Float32Array;
  scale: Float32Array;
  yaw: Float32Array;
  color: Uint8Array;
  /// Index in the tile.
  of: Uint32Array;
}

const prepared = new WeakMap<ThingsTile, { data: Prepared; mesh: unknown }[]>();

function prepare(t: ThingsTile) {
  const old = prepared.get(t);
  if (old) return old;
  const groups = new Map<unknown, number[]>();
  const meshOf = t.types.map(([name]) => (t.look !== "trees" ? BOX : POINTED_TREES.test(name) ? POINTED : ROUND));
  for (let i = 0; i < t.count; i++) {
    const m = meshOf[t.kinds[i]];
    const list = groups.get(m);
    if (list) list.push(i);
    else groups.set(m, [i]);
  }
  const out = [...groups].map(([mesh, list]) => {
    const n = list.length;
    const p: Prepared = {
      length: n,
      at: new Float64Array(n * 3),
      base: new Float32Array(n),
      scale: new Float32Array(n * 3),
      yaw: new Float32Array(n),
      color: new Uint8Array(n * 3),
      of: new Uint32Array(list),
    };
    list.forEach((i, k) => {
      const [name, , , [x0, y0, z0, x1, y1, z1]] = t.types[t.kinds[i]];
      const [e, north, h, heading] = t.places.subarray(i * 4, i * 4 + 4);
      const [sin, cos] = [Math.sin(heading), Math.cos(heading)];
      let [ahead, right] = [(x0 + x1) / 2, (z0 + z1) / 2];
      let [length, width, low] = [x1 - x0, z1 - z0, y0];
      const rgb = COLORS[t.look];
      let shade = 1;
      if (t.look === "trees") {
        [ahead, right, low] = [0, 0, 0];
        // The boxes hold the widest branches.
        length = width = Math.min(length, width) * 0.7;
        shade = 0.85 + 0.3 * ((i * 0.618) % 1);
      } else if (t.look === "masts") {
        // Boxes with their arms, wires and lattice would look like towers.
        const most = 0.25 + (y1 - Math.max(y0, 0)) * 0.03;
        [length, width] = [Math.min(length, most), Math.min(width, most)];
      } else if (BRIDGE.test(name)) {
        // Only the deck, not down to the feet of its piers.
        low = Math.max(y0, y1 - 2.5);
      } else {
        length = Math.max(length, 0.15);
        width = Math.max(width, 0.15);
      }
      p.at.set([t.west + e + ahead * sin + right * cos, t.south + north + ahead * cos - right * sin, h], k * 3);
      p.base[k] = low;
      p.scale.set([width, length, Math.max(y1 - low, 0.1)], k * 3);
      p.yaw[k] = (-heading * 180) / Math.PI;
      p.color.set(rgb.map((v) => Math.min(255, v * shade)), k * 3);
    });
    return { data: p, mesh };
  });
  prepared.set(t, out);
  return out;
}

export const MATERIAL = { ambient: 0.5, diffuse: 0.55, shininess: 1, specularColor: [0, 0, 0] as Rgb };

type At = { index: number; data: Prepared };

export function thingsLayers(tiles: ThingsTile[], exaggeration: number, extensions: LayerExtension[]) {
  return tiles.flatMap((t) =>
    prepare(t).map(
      ({ data, mesh }, k) =>
        new SimpleMeshLayer({
          id: `things-${t.key}-${k}`,
          data: data as never,
          mesh: mesh as never,
          getPosition: (_: unknown, { index: i, data: d }: At) => [
            d.at[i * 3],
            d.at[i * 3 + 1],
            d.at[i * 3 + 2] * exaggeration + d.base[i],
          ],
          getScale: (_: unknown, { index: i, data: d }: At) => [d.scale[i * 3], d.scale[i * 3 + 1], d.scale[i * 3 + 2]],
          getOrientation: (_: unknown, { index: i, data: d }: At) => [0, d.yaw[i], 0],
          getColor: (_: unknown, { index: i, data: d }: At) => [d.color[i * 3], d.color[i * 3 + 1], d.color[i * 3 + 2]],
          material: MATERIAL,
          pickable: t.look !== "trees",
          extensions,
          updateTriggers: { getPosition: exaggeration },
          // For the tooltip.
          tile: t,
        } as never),
    ),
  );
}

/// What to say about a picked object.
export function thingText(props: unknown, index: number): string | null {
  const { tile, data } = props as { tile?: ThingsTile; data: Prepared };
  if (!tile || index < 0 || index >= data.length) return null;
  const i = data.of[index];
  const [name, life, , b] = tile.types[tile.kinds[i]];
  const high = Math.round(b[4]);
  return `${name}\nMap object ${tile.ids[i]}${life ? ` · ${life} hit points` : ""}${high > 0 ? ` · ${high} m high` : ""}`;
}

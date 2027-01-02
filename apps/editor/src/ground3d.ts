// The ground and objects of the 3D view: which tiles of them are needed
// around the camera, fetching them, and the height of the ground.
import type { Vec3 } from "./camera3d";
import { add } from "./camera3d";

const BASE = navigator.userAgent.includes("Windows") ? "http://terrain.localhost" : "terrain://localhost";

/// Side of the finest ground tiles, metres; each level is twice as large.
const TILE = 4000;
const LEVELS = 7;
/// Cells along a side of a coarse tile.
const CELLS = 64;
/// A tile is split when closer than this many times its side.
const SPLIT = 1.5;
const MAX_REQUESTS = 6;
/// Tiles kept that are not shown.
const KEEP_GROUND = 200;
const KEEP_THINGS = 300;
const KEEP_IMAGES = 100;
/// Most pixels along a side of a tile's satellite image: 4 m each for the
/// finest tiles, as fine as DCS has it with roads and fields.
const IMAGE = 1024;

/// Side of the object tiles, and how far away each kind is shown.
const THINGS_TILE = 2000;
export const LOOKS = { buildings: 1, trees: 2, fences: 4, masts: 8, small: 16 } as const;
export type Look = keyof typeof LOOKS;
const REACH: Record<Look, number> = { buildings: 9000, trees: 5000, fences: 3000, masts: 4000, small: 1500 };

/// Cells along a side of the index for heights.
const INDEX = 64;

interface Tile {
  key: string;
  used: number;
}

export class GroundTile implements Tile {
  used = 0;
  /// The vertices as sent (16 bytes each), without the forests'.
  readonly vertices: Uint8Array;
  readonly indices: Uint32Array;
  readonly forest: { vertices: Uint8Array; indices: Uint32Array } | null;
  private readonly f32: Float32Array;
  private readonly ground: number;
  private index: { start: Uint32Array; list: Uint32Array } | null = null;

  constructor(
    readonly key: string,
    readonly west: number,
    readonly south: number,
    readonly size: number,
    buffer: ArrayBuffer,
  ) {
    const [n, ground, skirt, trees] = new Uint32Array(buffer, 0, 4);
    const at = 16 + n * 16;
    const all = new Uint32Array(buffer, at + (ground + skirt) * 4, trees);
    // The forests' vertices come last.
    let first = n;
    for (const i of all) if (i < first) first = i;
    this.vertices = new Uint8Array(buffer, 16, first * 16);
    this.f32 = new Float32Array(buffer, 16, first * 4);
    this.indices = new Uint32Array(buffer, at, ground + skirt);
    this.ground = ground;
    this.forest = trees
      ? { vertices: new Uint8Array(buffer, 16 + first * 16, (n - first) * 16), indices: all.map((i) => i - first) }
      : null;
  }

  /// The triangles in each cell of a grid over the tile.
  private cells() {
    if (this.index) return this.index;
    const { indices, f32, ground } = this;
    const cell = this.size / INDEX;
    const clamp = (v: number) => Math.min(INDEX - 1, Math.max(0, Math.floor(v / cell)));
    const each = (f: (cell: number, triangle: number) => void) => {
      for (let t = 0; t < ground; t += 3) {
        const [a, b, c] = [indices[t] * 4, indices[t + 1] * 4, indices[t + 2] * 4];
        const x0 = clamp(Math.min(f32[a], f32[b], f32[c]));
        const x1 = clamp(Math.max(f32[a], f32[b], f32[c]));
        const y0 = clamp(Math.min(f32[a + 1], f32[b + 1], f32[c + 1]));
        const y1 = clamp(Math.max(f32[a + 1], f32[b + 1], f32[c + 1]));
        for (let y = y0; y <= y1; y++) for (let x = x0; x <= x1; x++) f(y * INDEX + x, t);
      }
    };
    const start = new Uint32Array(INDEX * INDEX + 1);
    each((c) => start[c + 1]++);
    for (let k = 0; k < INDEX * INDEX; k++) start[k + 1] += start[k];
    const list = new Uint32Array(start[INDEX * INDEX]);
    const next = start.slice();
    each((c, t) => (list[next[c]++] = t));
    this.index = { start, list };
    return this.index;
  }

  /// The ground's height; of several above each other (bridges) the lowest,
  /// as for DCS.
  height(east: number, north: number): number | null {
    const { start, list } = this.cells();
    const { indices, f32 } = this;
    const [x, y] = [east - this.west, north - this.south];
    const cell = this.size / INDEX;
    const at = (v: number) => Math.min(INDEX - 1, Math.max(0, Math.floor(v / cell)));
    const c = at(y) * INDEX + at(x);
    let best: number | null = null;
    for (let k = start[c]; k < start[c + 1]; k++) {
      const t = list[k];
      const [a, b, d] = [indices[t] * 4, indices[t + 1] * 4, indices[t + 2] * 4];
      const [cx, cy] = [f32[d], f32[d + 1]];
      const [ux, uy, vx, vy] = [f32[a] - cx, f32[a + 1] - cy, f32[b] - cx, f32[b + 1] - cy];
      const det = ux * vy - vx * uy;
      if (Math.abs(det) < 1e-6) continue;
      const u = ((x - cx) * vy - vx * (y - cy)) / det;
      const v = (ux * (y - cy) - (x - cx) * uy) / det;
      if (u < -1e-4 || v < -1e-4 || u + v > 1.0001) continue;
      const h = f32[a + 2] * u + f32[b + 2] * v + f32[d + 2] * (1 - u - v);
      if (best == null || h < best) best = h;
    }
    return best;
  }
}

/// The satellite image of a ground tile, a BC1 texture with its halves.
export class Satellite implements Tile {
  used = 0;
  /// Pixels along a side.
  readonly size: number;
  /// Metres per pixel of the image in DCS.
  readonly pixel: number;
  /// From the whole image down to one pixel.
  readonly levels: Uint8Array[] = [];
  constructor(
    readonly key: string,
    readonly west: number,
    readonly south: number,
    /// Metres along a side.
    readonly side: number,
    buffer: ArrayBuffer,
  ) {
    this.size = new Uint32Array(buffer, 0, 1)[0];
    this.pixel = new Float32Array(buffer, 4, 1)[0];
    let at = 8;
    for (let n = this.size; n >= 1; n /= 2) {
      const bytes = Math.ceil(n / 4) ** 2 * 8;
      this.levels.push(new Uint8Array(buffer, at, bytes));
      at += bytes;
    }
  }
}

/// An object type: name, hit points, look, box (x forward, y up, z right:
/// min x, y, z, max x, y, z).
export type ThingType = [string, number, number, [number, number, number, number, number, number]];

/// The objects of one look in an area.
export class ThingsTile implements Tile {
  used = 0;
  readonly count: number;
  readonly ids: Float64Array;
  /// East and north from the tile's corner, height, heading.
  readonly places: Float32Array;
  readonly kinds: Uint32Array;
  readonly types: ThingType[];
  constructor(
    readonly key: string,
    readonly look: Look,
    readonly west: number,
    readonly south: number,
    buffer: ArrayBuffer,
  ) {
    const [n, text] = new Uint32Array(buffer, 0, 2);
    this.count = n;
    this.ids = new Float64Array(buffer, 8, n);
    this.places = new Float32Array(buffer, 8 + n * 8, n * 4);
    this.kinds = new Uint32Array(buffer, 8 + n * 24, n);
    this.types = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 8 + n * 28, text)));
  }
}

interface Job {
  key: string;
  url: string;
  near: number;
  done: (b: ArrayBuffer) => Tile;
}

export interface Shown {
  ground: GroundTile[];
  things: ThingsTile[];
  /// The satellite image to put on a ground tile, by its key: its own, or
  /// until that is there one of a larger tile.
  images: Map<string, Satellite>;
}

export class Ground3d {
  private readonly tiles = new Map<string, GroundTile>();
  private readonly things = new Map<string, ThingsTile>();
  private readonly images = new Map<string, Satellite>();
  private readonly failed = new Map<string, number>();
  private readonly running = new Map<string, AbortController>();
  private wanted: Job[] = [];
  private tick = 0;
  private last: GroundTile | null = null;
  private closed = false;
  shown: Shown = { ground: [], things: [], images: new Map() };
  /// Counts the ground tiles that came: heights may be others.
  heights = 0;
  /// Something is still being fetched.
  busy = false;

  constructor(
    readonly theatre: string,
    readonly version: number,
    /// The map's own files are open: exact ground, forests and objects.
    readonly detailed: boolean,
    /// west, south, east, north of the map.
    readonly extent: number[],
    private readonly changed: () => void,
  ) {}

  close() {
    this.closed = true;
    for (const c of this.running.values()) c.abort();
  }

  private url(kind: string, west: number, south: number, size: number, a: number, b: number) {
    return `${BASE}/${kind}/${encodeURIComponent(this.theatre)}/${west}/${south}/${west + size}/${south + size}/${a}/${b}?v=${this.version}`;
  }

  /// Chooses the tiles for a camera and fetches the missing ones.
  /// `eye` is in metres as they are, not exaggerated.
  update(eye: Vec3, ahead: Vec3, looks: Look[], satellite: boolean) {
    this.tick++;
    const jobs: Job[] = [];
    // What the camera looks at first: the middle of the near view.
    const focus = add(eye, ahead, Math.min(3000, Math.max(200, eye[2])));
    const above = Math.max(0, eye[2] - this.height(eye[0], eye[1]));
    const distance = (w: number, s: number, size: number) =>
      Math.hypot(
        Math.max(w - eye[0], 0, eye[0] - w - size),
        Math.max(s - eye[1], 0, eye[1] - s - size),
        above,
      );
    const rank = (w: number, s: number, size: number) =>
      distance(w, s, size) + Math.hypot(w + size / 2 - focus[0], s + size / 2 - focus[1]) * 0.5;

    const ground: GroundTile[] = [];
    const get = (level: number, i: number, j: number) => {
      const key = `${level}/${i}/${j}`;
      const size = TILE * 2 ** level;
      const t = this.tiles.get(key);
      if (t) {
        t.used = this.tick;
        return t;
      }
      const [w, s] = [i * size, j * size];
      jobs.push({
        key: `g${key}`,
        url: this.url("ground", w, s, size, CELLS, level === 0 && this.detailed ? 2 : 1),
        // Coarse ones first: something to see everywhere.
        near: rank(w, s, size) - (level > 2 ? 1e7 * level : 0),
        done: (b) => {
          const t = new GroundTile(key, w, s, size, b);
          this.tiles.set(key, t);
          this.heights++;
          return t;
        },
      });
      return null;
    };
    const [west, south, east, north] = this.extent;
    /// The tiles to draw for one tile; none if they are not there yet.
    const choose = (level: number, i: number, j: number): GroundTile[] | null => {
      const size = TILE * 2 ** level;
      const [w, s] = [i * size, j * size];
      if (w >= east || s >= north || w + size <= west || s + size <= south) return [];
      const own = get(level, i, j);
      if (level > 0 && distance(w, s, size) < SPLIT * size) {
        const parts = [
          choose(level - 1, 2 * i, 2 * j),
          choose(level - 1, 2 * i + 1, 2 * j),
          choose(level - 1, 2 * i, 2 * j + 1),
          choose(level - 1, 2 * i + 1, 2 * j + 1),
        ];
        if (parts.every((p) => p)) return parts.flat() as GroundTile[];
      }
      return own && [own];
    };
    const top = TILE * 2 ** (LEVELS - 1);
    for (let i = Math.floor(west / top); i * top < east; i++)
      for (let j = Math.floor(south / top); j * top < north; j++) ground.push(...(choose(LEVELS - 1, i, j) ?? []));

    const images = new Map<string, Satellite>();
    if (satellite && this.detailed)
      for (const { key, west: w, south: s, size } of ground) {
        const [level, i, j] = key.split("/").map(Number);
        const own = this.images.get(key);
        if (!own)
          jobs.push({
            key: `s${key}`,
            url: this.url("satellite", w, s, size, IMAGE, 1),
            near: rank(w, s, size) - (level > 2 ? 1e7 * level : 0),
            done: (b) => {
              const t = new Satellite(key, w, s, size, b);
              this.images.set(key, t);
              return t;
            },
          });
        let image = own;
        for (let l = level + 1; !image && l < LEVELS; l++) {
          const up = 2 ** (l - level);
          image = this.images.get(`${l}/${Math.floor(i / up)}/${Math.floor(j / up)}`);
        }
        if (!image) continue;
        image.used = this.tick;
        images.set(key, image);
      }

    const things: ThingsTile[] = [];
    if (this.detailed)
      for (const look of looks) {
        const reach = REACH[look];
        const r = Math.sqrt(Math.max(0, reach * reach - above * above));
        if (!r) continue;
        const at = (v: number) => Math.floor(v / THINGS_TILE);
        for (let i = at(eye[0] - r); i <= at(eye[0] + r); i++)
          for (let j = at(eye[1] - r); j <= at(eye[1] + r); j++) {
            const [w, s] = [i * THINGS_TILE, j * THINGS_TILE];
            if (distance(w, s, THINGS_TILE) > reach) continue;
            const key = `${look}/${i}/${j}`;
            const t = this.things.get(key);
            if (t) {
              t.used = this.tick;
              if (t.count) things.push(t);
              continue;
            }
            jobs.push({
              key: `t${key}`,
              url: this.url("things", w, s, THINGS_TILE, LOOKS[look], 1),
              near: rank(w, s, THINGS_TILE),
              done: (b) => {
                const t = new ThingsTile(key, look, w, s, b);
                this.things.set(key, t);
                return t;
              },
            });
          }
      }
    this.wanted = jobs.sort((a, b) => a.near - b.near);
    const keys = new Set(jobs.map((j) => j.key));
    for (const [key, c] of this.running)
      if (!keys.has(key)) {
        c.abort();
        this.running.delete(key);
      }
    this.pump();
    const same = <T,>(a: T[], b: T[]) => a.length === b.length && a.every((x, k) => x === b[k]);
    const old = this.shown;
    if (
      !same(ground, old.ground) ||
      !same(things, old.things) ||
      !same([...images.values()], [...old.images.values()]) ||
      !same([...images.keys()], [...old.images.keys()])
    )
      this.shown = { ground, things, images };
    this.tidy(this.tiles, KEEP_GROUND);
    this.tidy(this.things, KEEP_THINGS);
    this.tidy(this.images, satellite ? KEEP_IMAGES : 0);
  }

  /// Drops the tiles unused for longest.
  private tidy(all: Map<string, Tile>, keep: number) {
    const old = [...all.values()].filter((t) => t.used < this.tick);
    if (old.length <= keep) return;
    old.sort((a, b) => a.used - b.used);
    for (const t of old.slice(0, old.length - keep)) {
      all.delete(t.key);
      if (this.last === t) this.last = null;
    }
  }

  private pump() {
    if (this.closed) return;
    for (const job of this.wanted) {
      if (this.running.size >= MAX_REQUESTS) break;
      if (this.running.has(job.key) || (this.failed.get(job.key) ?? 0) > 2) continue;
      const c = new AbortController();
      this.running.set(job.key, c);
      this.fetch(job, c);
    }
    this.busy = this.running.size > 0;
  }

  private async fetch(job: Job, c: AbortController) {
    try {
      const r = await fetch(job.url, { signal: c.signal });
      if (!r.ok) throw new Error(await r.text());
      const b = await r.arrayBuffer();
      if (this.closed) return;
      job.done(b).used = this.tick;
    } catch (e) {
      if (c.signal.aborted) return;
      this.failed.set(job.key, (this.failed.get(job.key) ?? 0) + 1);
      console.warn(`3D view: ${job.key}: ${e}`);
    }
    if (this.running.get(job.key) === c) this.running.delete(job.key);
    this.wanted = this.wanted.filter((j) => j !== job && j.key !== job.key);
    this.pump();
    this.changed();
  }

  /// The ground's height from the finest tile there is (0 without any).
  height = (east: number, north: number): number => {
    const l = this.last;
    if (l && l.size === TILE && east >= l.west && north >= l.south && east < l.west + l.size && north < l.south + l.size) {
      const h = l.height(east, north);
      if (h != null) return h;
    }
    for (let level = 0; level < LEVELS; level++) {
      const size = TILE * 2 ** level;
      const t = this.tiles.get(`${level}/${Math.floor(east / size)}/${Math.floor(north / size)}`);
      const h = t?.height(east, north);
      if (t && h != null) {
        this.last = t;
        return h;
      }
    }
    return 0;
  };
}

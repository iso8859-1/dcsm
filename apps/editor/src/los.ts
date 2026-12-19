// Line of sight: viewsheds from the backend, and the map overlay image.
import { invoke } from "@tauri-apps/api/core";

export interface LosParams {
  east: number;
  north: number;
  /// Eye height above the ground, metres.
  eye: number;
  /// Height above the ground of what is looked for.
  target: number;
  /// Metres.
  radius: number;
  /// Refraction factor (1 earth, 4/3 radar), or null for a flat earth.
  curvature: number | null;
}

export const HIDDEN = 0;
export const VISIBLE = 1;
export const OUTSIDE = 2;

/// Surface codes (land.SurfaceType).
export const SURFACE_WATER = new Set([2, 3]);

export interface Viewshed {
  params: LosParams;
  n: number;
  step: number;
  /// North and east of cell (0, 0), the north-west corner; rows run south.
  north0: number;
  east0: number;
  /// Eye height above sea level.
  eye: number;
  /// Ground height at the observer.
  ground: number;
  heights: Float32Array;
  visible: Uint8Array;
  surface: Uint8Array;
}

export async function viewshed(theatre: string, p: LosParams): Promise<Viewshed> {
  const buf = await invoke<ArrayBuffer>("line_of_sight", { theatre, ...p });
  const view = new DataView(buf);
  const n = view.getUint32(0, true);
  const f = (i: number) => view.getFloat64(4 + i * 8, true);
  const cells = n * n;
  const at = 44;
  return {
    params: p,
    n,
    step: f(0),
    north0: f(1),
    east0: f(2),
    eye: f(3),
    ground: f(4),
    heights: new Float32Array(buf, at, cells),
    visible: new Uint8Array(buf, at + cells * 4, cells),
    surface: new Uint8Array(buf, at + cells * 5, cells),
  };
}

/// Map bounds of the overlay: [west, south, east, north] (cell edges).
export function bounds(v: Viewshed): [number, number, number, number] {
  const h = v.step / 2;
  const size = (v.n - 1) * v.step;
  return [v.east0 - h, v.north0 - size - h, v.east0 + size + h, v.north0 + h];
}

/// The overlay: visible ground green, hidden ground red, one pixel per cell.
export function overlay(v: Viewshed): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = v.n;
  const ctx = canvas.getContext("2d")!;
  const img = ctx.createImageData(v.n, v.n);
  const d = img.data;
  for (let i = 0; i < v.n * v.n; i++) {
    const s = v.visible[i];
    if (s === VISIBLE) d.set([40, 200, 70, 105], i * 4);
    else if (s === HIDDEN) d.set([200, 40, 40, 115], i * 4);
  }
  ctx.putImageData(img, 0, 0);
  return canvas;
}

/// Share of the cells within the radius that can be seen.
export function visibleShare(v: Viewshed): number {
  let seen = 0;
  let all = 0;
  for (const s of v.visible) {
    if (s === OUTSIDE) continue;
    all++;
    if (s === VISIBLE) seen++;
  }
  return all ? seen / all : 0;
}

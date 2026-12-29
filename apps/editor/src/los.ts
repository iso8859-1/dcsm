// Line of sight: viewsheds from the backend, and the map overlay image.
import { invoke } from "@tauri-apps/api/core";
import { DCS_FOLDER } from "./drawingFiles";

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
  /// Forests block the view (they do not for DCS's AI).
  forest: boolean;
}

export const HIDDEN = 0;
export const VISIBLE = 1;
export const OUTSIDE = 2;

/// Visibility on a grid of n x n cells.
export interface Grid {
  n: number;
  step: number;
  /// North and east of cell (0, 0), the north-west corner; rows run south.
  north0: number;
  east0: number;
  visible: Uint8Array;
}

export interface Viewshed {
  params: LosParams;
  /// From the whole radius to the finest cells around the point, all centred
  /// on it. The edges of a finer grid lie on cell edges of the one before.
  grids: Grid[];
  /// Eye height above sea level.
  eye: number;
  /// Buildings around, or null if the DCS install with them was not found.
  buildings: number | null;
  /// Whether the map's forests are known.
  hasForest: boolean;
}

export async function viewshed(theatre: string, p: LosParams): Promise<Viewshed> {
  const buf = await invoke<ArrayBuffer>("line_of_sight", { theatre, ...p, dcs: localStorage.getItem(DCS_FOLDER) });
  const view = new DataView(buf);
  const buildings = view.getUint32(8, true);
  const grids: Grid[] = [];
  let at = 20;
  for (let i = view.getUint32(16, true); i > 0; i--) {
    const n = view.getUint32(at, true);
    const f = (k: number) => view.getFloat64(at + 4 + k * 8, true);
    grids.push({ n, step: f(0), north0: f(1), east0: f(2), visible: new Uint8Array(buf, at + 28, n * n) });
    at += 28 + n * n;
  }
  return {
    params: p,
    grids,
    eye: view.getFloat64(0, true),
    buildings: buildings === 0xffffffff ? null : buildings,
    hasForest: view.getUint32(12, true) === 1,
  };
}

type Box = [number, number, number, number];
/// Map bounds of a grid: [west, south, east, north] (cell edges).
function bounds(g: Grid): Box {
  const h = g.step / 2;
  const size = (g.n - 1) * g.step;
  return [g.east0 - h, g.north0 - size - h, g.east0 + size + h, g.north0 + h];
}

type Rgba = [number, number, number, number];
/// Colours of the overlay. Blue and orange stay far apart for red-green
/// blind people on all grounds of the map (checked by simulating it).
export const COLORS = {
  "green-red": { label: "Green / red", visible: [40, 200, 70, 105] as Rgba, hidden: [200, 40, 40, 115] as Rgba },
  "blue-orange": { label: "Blue / orange (colour-blind)", visible: [0, 90, 255, 140] as Rgba, hidden: [255, 140, 0, 150] as Rgba },
};
export type Colors = keyof typeof COLORS;

/// An image on the map, one pixel per cell.
export interface Overlay {
  canvas: HTMLCanvasElement;
  bounds: Box;
}

/// The overlay: visible and hidden ground coloured. An image per grid,
/// each empty where the next, finer one lies.
export function overlay(v: Viewshed, colors: Colors): Overlay[] {
  const { visible, hidden } = COLORS[colors];
  return v.grids.map((g, k) => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = g.n;
    const ctx = canvas.getContext("2d")!;
    const img = ctx.createImageData(g.n, g.n);
    const d = img.data;
    for (let i = 0; i < g.n * g.n; i++) {
      const s = g.visible[i];
      if (s === VISIBLE) d.set(visible, i * 4);
      else if (s === HIDDEN) d.set(hidden, i * 4);
    }
    ctx.putImageData(img, 0, 0);
    const finer = v.grids[k + 1];
    if (finer) {
      const size = Math.round((finer.n * finer.step) / g.step);
      ctx.clearRect((g.n - size) / 2, (g.n - size) / 2, size, size);
    }
    return { canvas, bounds: bounds(g) };
  });
}

/// Share of the cells within the radius that can be seen.
export function visibleShare(v: Viewshed): number {
  let seen = 0;
  let all = 0;
  for (const s of v.grids[0].visible) {
    if (s === OUTSIDE) continue;
    all++;
    if (s === VISIBLE) seen++;
  }
  return all ? seen / all : 0;
}

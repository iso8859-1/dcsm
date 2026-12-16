// Calls into the Rust backend (src-tauri/src/lib.rs). Map coordinates are
// metres: east is the mission's `y`, north is the mission's `x`.
import { invoke } from "@tauri-apps/api/core";

export type Side = "blue" | "red" | "neutrals" | string;

export interface Unit {
  name: string;
  type: string;
  east: number;
  north: number;
  heading: number;
}

export interface Group {
  name: string;
  side: Side;
  country: string;
  category: string;
  file: string;
  units: Unit[];
  route: [number, number][];
}

export interface Mission {
  path: string;
  theatre: string;
  groups: Group[];
}

export interface Runway {
  name: string;
  east: number;
  north: number;
  heading: number;
  length: number;
  width: number;
}

export interface Airbase {
  name: string;
  category: number;
  east: number;
  north: number;
  height: number;
  runways: Runway[];
}

export interface GridInfo {
  step: number;
  west: number;
  south: number;
  east: number;
  north: number;
}

export interface TerrainInfo {
  theatre: string;
  grids: GridInfo[];
  airbases: Airbase[];
}

export interface Height {
  height: number;
  surface: string;
  step: number;
}

export const theatres = () => invoke<string[]>("theatres");
export const openMission = (path: string) => invoke<Mission>("open_mission", { path });
export const terrainInfo = (theatre: string) => invoke<TerrainInfo>("terrain_info", { theatre });
export const terrainHeight = (theatre: string, east: number, north: number) =>
  invoke<Height | null>("terrain_height", { theatre, east, north });

/// URL of a terrain image (the `terrain` URI scheme of the backend).
export function terrainImageUrl(
  theatre: string,
  [west, south, east, north]: number[],
  width: number,
  height: number,
): string {
  const base = navigator.userAgent.includes("Windows")
    ? "http://terrain.localhost"
    : "terrain://localhost";
  const r = (v: number) => Math.round(v * 100) / 100;
  return `${base}/${encodeURIComponent(theatre)}/${r(west)}/${r(south)}/${r(east)}/${r(north)}/${width}/${height}`;
}

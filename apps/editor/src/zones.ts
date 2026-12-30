// Trigger zones on the map: shown and edited as drawings are, a circle or a
// polygon with four corners.
import type { Drawing, DrawingAt, DrawingsView, Zone, ZoneValues } from "./api";
import { colorString, extent, parseColor, vertices, type Values } from "./drawings";

/// The layer zones have as drawings.
export const ZONES = "Trigger zones";

export const isZone = (at: DrawingAt | null) => at?.layer === ZONES;

export const zoneColor = (c: Zone["color"]) => colorString([c[0] * 255, c[1] * 255, c[2] * 255, c[3] * 255]);
export const zoneRgba = (s: string): Zone["color"] => {
  const c = parseColor(s);
  return [c[0] / 255, c[1] / 255, c[2] / 255, c[3] / 255];
};

/// How a new zone looks while it is drawn.
export const ZONE_LOOK: Values = { colorString: "0xffffffff", fillColorString: "0xffffff26", style: "solid", thickness: 2 };

export function zoneDrawing(z: Zone): Drawing {
  const color = zoneColor(z.color);
  return {
    ...ZONE_LOOK,
    primitiveType: "Polygon",
    polygonMode: z.shape === "circle" ? "circle" : "free",
    name: z.name,
    mapX: z.north,
    mapY: z.east,
    visible: !z.hidden,
    colorString: color.slice(0, 8) + "ff",
    fillColorString: color,
    ...(z.shape === "circle" ? { radius: z.radius } : { points: z.points.map(([e, n]) => ({ x: n - z.north, y: e - z.east })) }),
  };
}

/// All zones as one layer of drawings, small ones on top; and the zone at
/// each place in it.
export function zoneLayer(zones: Zone[], state: DrawingsView["state"], selected: number | null): { view: DrawingsView; order: Zone[] } {
  const all = zones.map((z) => ({ z, o: zoneDrawing(z) }));
  // A hidden zone shows while it is selected.
  for (const a of all) if (a.z.id === selected) a.o.visible = true;
  const size = new Map(all.map((a) => [a.z, extent(a.o).size]));
  all.sort((a, b) => size.get(b.z)! - size.get(a.z)!);
  return {
    order: all.map((a) => a.z),
    view: { layers: [{ name: ZONES, visible: true, objects: all.map((a) => a.o) }], hidden: {}, touched: [], state },
  };
}

/// What a change of a zone's drawing (`o`) means for the zone.
export function zoneValues(o: Drawing, v: Values): ZoneValues {
  const out: ZoneValues = {};
  if (v.points) out.points = vertices({ ...o, ...v });
  else if (v.mapX != null && v.mapY != null) [out.north, out.east] = [v.mapX, v.mapY];
  if (v.radius != null) out.radius = Math.max(5, Math.round(v.radius));
  return out;
}

/// A zone just drawn.
export function newZone(o: Drawing): ZoneValues {
  if (o.polygonMode === "circle") return { shape: "circle", east: o.mapY, north: o.mapX, radius: Math.max(5, Math.round(o.radius ?? 0)) };
  return { shape: "quad", points: vertices(o) };
}

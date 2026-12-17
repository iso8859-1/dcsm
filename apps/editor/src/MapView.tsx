// The map: terrain images, airfields, groups and routes, in flat map metres
// (east, north) as DCS uses them.
import { useMemo, useRef, useState } from "react";
import DeckGL from "@deck.gl/react";
import { OrthographicView, type OrthographicViewState, type PickingInfo } from "@deck.gl/core";
import { BitmapLayer, PathLayer, ScatterplotLayer, TextLayer } from "@deck.gl/layers";
import { TileLayer } from "@deck.gl/geo-layers";
import { terrainImageUrl, type Airbase, type Group, type Mission, type TerrainInfo, type Unit } from "./api";

export type ViewState = OrthographicViewState & { target: [number, number, number]; zoom: number };

const VIEW = new OrthographicView({ id: "map", flipY: false, controller: true });

export const SIDE_COLORS: Record<string, [number, number, number]> = {
  blue: [40, 110, 240],
  red: [220, 45, 45],
  neutrals: [120, 120, 120],
};
const sideColor = (side: string) => SIDE_COLORS[side] ?? [120, 120, 120];

interface Label {
  text: string;
  position: [number, number];
  color: [number, number, number];
  /// Pixels below (positive) or above (negative) the point.
  dy: number;
  bold: boolean;
}

/// Labels that fit without overlapping, in priority order (first wins), at
/// `zoom` (pixels per metre = 2^zoom). Width is estimated from the length.
function placeLabels(candidates: Label[], zoom: number): Label[] {
  const scale = 2 ** zoom;
  const CELL = 64;
  const cells = new Map<string, [number, number, number, number][]>();
  const placed: Label[] = [];
  for (const l of candidates) {
    const w = l.text.length * (l.bold ? 7.2 : 6.4) + 8;
    const h = 17;
    const cx = l.position[0] * scale;
    const cy = -l.position[1] * scale + l.dy;
    const box: [number, number, number, number] = [cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2];
    const keys: string[] = [];
    for (let gx = Math.floor(box[0] / CELL); gx <= Math.floor(box[2] / CELL); gx++)
      for (let gy = Math.floor(box[1] / CELL); gy <= Math.floor(box[3] / CELL); gy++) keys.push(`${gx},${gy}`);
    const hit = keys.some((k) =>
      (cells.get(k) ?? []).some((o) => box[0] < o[2] && o[0] < box[2] && box[1] < o[3] && o[1] < box[3]),
    );
    if (hit) continue;
    for (const k of keys) {
      const list = cells.get(k) ?? [];
      list.push(box);
      cells.set(k, list);
    }
    placed.push(l);
  }
  return placed;
}

interface UnitPoint {
  group: Group;
  unit: Unit;
}

interface RunwayLine {
  airbase: Airbase;
  path: [number, number][];
  width: number;
}

/// A group being dragged: the offset so far, in metres.
interface Drag {
  file: string;
  start: [number, number];
  offset: [number, number];
  wholeRoute: boolean;
}

/// The group as it looks while dragged: units and start waypoint (or the
/// whole route) shifted, as the backend will move it.
function shifted(g: Group, d: Drag): Group {
  const [de, dn] = d.offset;
  return {
    ...g,
    units: g.units.map((u) => ({ ...u, east: u.east + de, north: u.north + dn })),
    route: g.route.map((p, i) => (i === 0 || d.wholeRoute ? [p[0] + de, p[1] + dn] : p)),
  };
}

/// Ends of a runway from its centre, heading and length.
function runwayPath(r: { east: number; north: number; heading: number; length: number }): [number, number][] {
  const a = (r.heading * Math.PI) / 180;
  const de = (Math.sin(a) * r.length) / 2;
  const dn = (Math.cos(a) * r.length) / 2;
  return [
    [r.east - de, r.north - dn],
    [r.east + de, r.north + dn],
  ];
}

export function MapView(props: {
  theatre: string;
  terrain: TerrainInfo | null;
  mission: Mission | null;
  selectedFile: string | null;
  viewState: ViewState;
  onViewState: (v: ViewState) => void;
  onHover: (coordinate: [number, number] | null) => void;
  onSelect: (file: string | null) => void;
  /// Moves a group; resolves when the backend has done it.
  onMove: (file: string, east: number, north: number, wholeRoute: boolean) => Promise<unknown>;
  onError: (message: string) => void;
}) {
  const { theatre, terrain, mission, selectedFile, viewState } = props;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const [drag, setDrag] = useState<Drag | null>(null);
  const dragRef = useRef<Drag | null>(null);
  // A movable unit under the pointer: dragging moves it instead of the map.
  const [hoverMovable, setHoverMovable] = useState(false);

  const groups = useMemo(
    () => (mission?.groups ?? []).map((g) => (drag && g.file === drag.file ? shifted(g, drag) : g)),
    [mission, drag],
  );
  const selected = useMemo(() => groups.find((g) => g.file === selectedFile) ?? null, [groups, selectedFile]);

  // Only request images where there is terrain data.
  const extent = useMemo(() => {
    const g = terrain?.grids ?? [];
    if (g.length === 0) return undefined;
    return [
      Math.min(...g.map((x) => x.west)),
      Math.min(...g.map((x) => x.south)),
      Math.max(...g.map((x) => x.east)),
      Math.max(...g.map((x) => x.north)),
    ];
  }, [terrain]);

  const units = useMemo<UnitPoint[]>(
    () => groups.flatMap((group) => group.units.map((unit) => ({ group, unit }))),
    [groups],
  );
  const runways = useMemo<RunwayLine[]>(
    () =>
      (terrain?.airbases ?? []).flatMap((airbase) =>
        airbase.runways.map((r) => ({ airbase, path: runwayPath(r), width: r.width })),
      ),
    [terrain],
  );
  const airfields = useMemo(() => (terrain?.airbases ?? []).filter((a) => a.category === 0), [terrain]);
  const pads = useMemo(() => (terrain?.airbases ?? []).filter((a) => a.category !== 0), [terrain]);
  const zoom = viewState.zoom;
  // Recompute placement in steps of a quarter zoom level, not on every pan.
  const zoomStep = Math.round(zoom * 4) / 4;
  const labels = useMemo(() => {
    const named = groups.filter((g) => g.units.length > 0);
    const groupLabel = (g: Group): Label => ({
      text: g.name,
      position: [g.units[0].east, g.units[0].north],
      color: sideColor(g.side),
      dy: -14,
      bold: false,
    });
    const candidates: Label[] = [
      ...(selected && selected.units.length > 0 ? [groupLabel(selected)] : []),
      ...airfields.map((a) => ({
        text: a.name,
        position: [a.east, a.north] as [number, number],
        color: [30, 30, 35] as [number, number, number],
        dy: 16,
        bold: true,
      })),
      ...(zoomStep > -8 ? named.filter((g) => g !== selected).map(groupLabel) : []),
    ];
    return placeLabels(candidates, zoomStep);
  }, [groups, airfields, selected, zoomStep]);

  const layers = [
    terrain &&
      extent &&
      new TileLayer<ImageBitmap | null>({
        id: `terrain-${theatre}`,
        tileSize: 256,
        minZoom: -16,
        maxZoom: 4,
        extent,
        maxCacheSize: 400,
        getTileData: async ({ bbox, signal }) => {
          const b = bbox as { left: number; top: number; right: number; bottom: number };
          const box = [
            Math.min(b.left, b.right),
            Math.min(b.top, b.bottom),
            Math.max(b.left, b.right),
            Math.max(b.top, b.bottom),
          ];
          const size = Math.round(256 * dpr);
          const res = await fetch(terrainImageUrl(theatre, box, size, size), { signal });
          if (!res.ok) return null;
          return createImageBitmap(await res.blob());
        },
        renderSubLayers: (p) => {
          const b = p.tile.bbox as { left: number; top: number; right: number; bottom: number };
          if (!p.data) return null;
          return new BitmapLayer({
            id: p.id,
            image: p.data,
            bounds: [
              Math.min(b.left, b.right),
              Math.min(b.top, b.bottom),
              Math.max(b.left, b.right),
              Math.max(b.top, b.bottom),
            ],
            textureParameters: { minFilter: "linear", magFilter: "linear" },
          });
        },
      }),
    new PathLayer<RunwayLine>({
      id: "runways",
      data: runways,
      getPath: (d) => d.path,
      getWidth: (d) => d.width,
      widthUnits: "common",
      widthMinPixels: 2,
      getColor: [45, 45, 50],
      capRounded: false,
    }),
    new ScatterplotLayer<Airbase>({
      id: "pads",
      data: zoom > -7 ? pads : [],
      getPosition: (d) => [d.east, d.north],
      getRadius: 3,
      radiusUnits: "pixels",
      getFillColor: [70, 70, 80, 160],
    }),
    // The route of the selected group only: all routes together hide the map.
    new PathLayer<Group>({
      id: "route",
      data: selected && selected.route.length > 1 ? [selected] : [],
      getPath: (g) => g.route,
      getColor: (g) => [...sideColor(g.side), 220] as [number, number, number, number],
      getWidth: 2.5,
      widthUnits: "pixels",
    }),
    new ScatterplotLayer<[number, number]>({
      id: "waypoints",
      data: selected ? selected.route : [],
      getPosition: (p) => p,
      getRadius: 4,
      radiusUnits: "pixels",
      getFillColor: [255, 255, 255],
      getLineColor: selected ? sideColor(selected.side) : [0, 0, 0],
      lineWidthUnits: "pixels",
      getLineWidth: 2,
      stroked: true,
    }),
    new ScatterplotLayer<UnitPoint>({
      id: "units",
      data: units,
      getPosition: (d) => [d.unit.east, d.unit.north],
      getRadius: (d) => (d.group.file === selectedFile ? 6 : 4.5),
      radiusUnits: "pixels",
      getFillColor: (d) => sideColor(d.group.side),
      getLineColor: (d) => (d.group.file === selectedFile ? [255, 220, 0] : [255, 255, 255]),
      lineWidthUnits: "pixels",
      getLineWidth: (d) => (d.group.file === selectedFile ? 2.5 : 1),
      stroked: true,
      pickable: true,
      updateTriggers: { getRadius: selectedFile, getLineColor: selectedFile, getLineWidth: selectedFile },
    }),
    new TextLayer<Label>({
      id: "labels",
      data: labels,
      getPosition: (l) => l.position,
      getText: (l) => l.text,
      getColor: (l) => l.color,
      getPixelOffset: (l) => [0, l.dy],
      getSize: (l) => (l.bold ? 12 : 11),
      fontWeight: 600,
      background: true,
      getBackgroundColor: [255, 255, 255, 200],
      backgroundPadding: [3, 1],
      fontFamily: "Segoe UI, system-ui, sans-serif",
      characterSet: "auto",
    }),
  ];

  const tooltip = (info: PickingInfo) => {
    if (dragRef.current) return null;
    const o = info.object as UnitPoint | undefined;
    if (!o || !("unit" in o)) return null;
    const lock = o.group.locked ? "\nCannot be moved: starts at an airfield, FARP or ship" : "";
    return `${o.group.name}\n${o.unit.name}: ${o.unit.type}${lock}`;
  };

  const unitAt = (info: PickingInfo) => {
    const o = info.object as UnitPoint | undefined;
    return o && "unit" in o ? o : null;
  };

  return (
    <DeckGL
      views={VIEW}
      viewState={viewState}
      controller={{ dragPan: !hoverMovable && !drag }}
      onViewStateChange={({ viewState: v }) => props.onViewState(v as ViewState)}
      layers={layers}
      getTooltip={tooltip}
      getCursor={({ isDragging }) => (drag ? "grabbing" : hoverMovable ? "grab" : isDragging ? "grabbing" : "default")}
      onHover={(info) => {
        const u = unitAt(info);
        setHoverMovable(!!u && !u.group.locked);
        props.onHover(info.coordinate ? [info.coordinate[0], info.coordinate[1]] : null);
      }}
      onClick={(info) => props.onSelect(unitAt(info)?.group.file ?? null)}
      onDragStart={(info, event) => {
        const u = unitAt(info);
        if (!u || !info.coordinate) return;
        props.onSelect(u.group.file);
        if (u.group.locked) {
          props.onError(`${u.group.name}: ${u.group.locked}`);
          return;
        }
        const d: Drag = {
          file: u.group.file,
          start: [info.coordinate[0], info.coordinate[1]],
          offset: [0, 0],
          wholeRoute: !!(event.srcEvent as PointerEvent | undefined)?.shiftKey,
        };
        dragRef.current = d;
        setDrag(d);
      }}
      onDrag={(info) => {
        const d = dragRef.current;
        if (!d || !info.coordinate) return;
        const next = { ...d, offset: [info.coordinate[0] - d.start[0], info.coordinate[1] - d.start[1]] as [number, number] };
        dragRef.current = next;
        setDrag(next);
      }}
      onDragEnd={() => {
        const d = dragRef.current;
        dragRef.current = null;
        if (!d) return;
        const [de, dn] = d.offset;
        if (de === 0 && dn === 0) {
          setDrag(null);
          return;
        }
        // Keep the preview until the backend has moved the group.
        props.onMove(d.file, de, dn, d.wholeRoute).finally(() => setDrag(null));
      }}
      style={{ background: "#d8dde3" }}
    />
  );
}

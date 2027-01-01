// The map: terrain images, airfields, groups and routes, in flat map metres
// (east, north) as DCS uses them.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import DeckGL from "@deck.gl/react";
import { OrthographicView, type OrthographicViewState, type PickingInfo } from "@deck.gl/core";
import { SimpleMeshLayer } from "@deck.gl/mesh-layers";
import { BitmapLayer, PathLayer, PolygonLayer, ScatterplotLayer, TextLayer } from "@deck.gl/layers";
import { TileLayer } from "@deck.gl/geo-layers";
import {
  terrainImageUrl,
  type Airbase,
  type Group,
  type Mission,
  type Stand,
  type TerrainInfo,
  type Unit,
  type Waypoint,
} from "./api";
import * as api from "./api";
import type { LosParams, Overlay } from "./los";
import { orbitPaths } from "./orbits";
import { attackMarks, circle, type AttackMark } from "./attacks";
import { DOME, Glass, THREAT_COLORS, domesOf, ring, threatsOf, type Threat, type ThreatSettings } from "./threats";
import { DRAG_TOOLS, POINT_TOOLS, dragged, make, type Handle, type Point, type Tool, type Values } from "./drawings";
import { useDrawingLayers, type DrawingItem } from "./drawingLayers";
import { DCS_FOLDER } from "./drawingFiles";
import { isZone } from "./zones";
import { View3dPanel } from "./View3dPanel";
import { OnGround, SKY } from "./groundLayer";
import { BOX, MATERIAL, thingText } from "./things3d";
import { useSettings3d, useView3d } from "./useView3d";
import { fits, groupStands, isAircraft, misfit, moveUnit, standAt, taken } from "./parking";

export type ViewState = OrthographicViewState & { target: [number, number, number]; zoom: number };

const VIEW = new OrthographicView({ id: "map", flipY: false, controller: true });

/// In the 3D view: markers and texts, lines, and flat shapes on the ground.
const NO_POINTS: Point[] = [];
const MARKS = [new OnGround({ closer: 0.03, marker: true })];
const LINES = [new OnGround({ closer: 0.01, marker: false })];
const GLASS = [new Glass()];

/// Sizes to draw units with where DCS's are not known: width, length,
/// height in metres.
const UNIT_SIZE: Record<string, [number, number, number]> = {
  plane: [12, 16, 4.5],
  helicopter: [12, 15, 4.5],
  ship: [20, 130, 22],
  static: [4, 7, 3],
};
const VEHICLE: [number, number, number] = [3.2, 7, 2.6];
const NO_IMAGES: Overlay[] = [];
const PERSON: [number, number, number] = [0.7, 0.5, 1.8];
const PEOPLE = /infantr|soldier|paratroop|insurg|human|stinger_?man|manpad|igla-s (?!comm)|pilot/i;

/// An aircraft that starts in the air.
const inAir = (g: Group) => (g.category === "plane" || g.category === "helicopter") && (g.start ?? "Turning Point") === "Turning Point";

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
  /// Its height in 3D, if not on the ground.
  z?: () => number | null;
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

/// A distance being measured: `done` once its end is set.
interface Measure {
  from: [number, number];
  to: [number, number];
  done: boolean;
}

/// "5.40 nm · 10.0 km", below a kilometre or mile to three places.
function distanceText({ from, to }: Measure): string {
  const metres = Math.hypot(to[0] - from[0], to[1] - from[1]);
  const text = (v: number) => v.toFixed(v < 1 ? 3 : v < 10 ? 2 : v < 1000 ? 1 : 0);
  return `${text(metres / 1852)} nm · ${text(metres / 1000)} km`;
}

interface UnitPoint {
  group: Group;
  unit: Unit;
}

/// A waypoint of the selected group, with its index.
interface WaypointPoint {
  index: number;
  point: Waypoint;
}

/// Handle in the middle of a route segment: dragging it inserts a waypoint
/// at `index`.
interface InsertHandle {
  index: number;
  position: [number, number];
}

interface StandPoint {
  airbase: Airbase;
  stand: Stand;
  /// Group and unit index on it, if taken.
  taken: { group: Group; unit: number } | undefined;
}

interface RunwayLine {
  airbase: Airbase;
  path: [number, number][];
  width: number;
}

/// What is being dragged, and the offset so far in metres.
type Drag = {
  file: string;
  start: [number, number];
  offset: [number, number];
} & (
  | { kind: "group"; wholeRoute: boolean }
  /// A parked unit (dropped on a stand) or, `free`, any unit moved alone.
  | { kind: "unit"; unit: number; free?: boolean }
  | { kind: "waypoint"; index: number }
  | { kind: "insert"; index: number; position: [number, number] }
);

/// A drawing being dragged from `from` to `to`, by a handle or whole.
interface DrawDrag {
  at: api.DrawingAt;
  o: api.Drawing;
  handle: Handle | null;
  from: Point;
  to: Point;
  snap: boolean;
}

/// The selected waypoint: `file` and index.
export interface WaypointRef {
  file: string;
  index: number;
}

const add = (p: [number, number], d: [number, number]): [number, number] => [p[0] + d[0], p[1] + d[1]];
const moved = (w: Waypoint, d: [number, number]): Waypoint => ({ ...w, east: w.east + d[0], north: w.north + d[1] });

/// The group as it looks while dragged, as the backend will change it.
function preview(g: Group, d: Drag): Group {
  switch (d.kind) {
    case "group":
      return {
        ...g,
        units: g.units.map((u) => ({ ...u, east: u.east + d.offset[0], north: u.north + d.offset[1] })),
        route: g.route.map((p, i) => (i === 0 || d.wholeRoute ? moved(p, d.offset) : p)),
      };
    case "unit":
      return {
        ...g,
        units: g.units.map((u, i) => (i === d.unit ? { ...u, east: u.east + d.offset[0], north: u.north + d.offset[1] } : u)),
      };
    case "waypoint":
      return { ...g, route: g.route.map((p, i) => (i === d.index ? moved(p, d.offset) : p)) };
    case "insert": {
      const [east, north] = add(d.position, d.offset);
      const route = [...g.route];
      route.splice(d.index, 0, { east, north, name: null, type: "Turning Point", alt: null, linked: false, airbase: null, alt_type: null, speed: null, action: null, options: [], orbit: null, attacks: [], other_tasks: [] });
      return { ...g, route };
    }
  }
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

export interface MapEdits {
  /// Each resolves when the backend has done it (or failed).
  moveGroup: (file: string, east: number, north: number, wholeRoute: boolean) => Promise<unknown>;
  moveWaypoint: (file: string, index: number, east: number, north: number) => Promise<unknown>;
  insertWaypoint: (file: string, index: number, east: number, north: number) => Promise<unknown>;
  /// Puts a group's units on these stands of airfield `airbase`.
  park: (file: string, airbase: number, stands: Stand[]) => Promise<unknown>;
  /// Moves one unit alone.
  moveUnit: (file: string, index: number, east: number, north: number) => Promise<unknown>;
  /// Degrees.
  turnUnit: (file: string, index: number, heading: number) => Promise<unknown>;
}

/// DCS's bridge types: MOST... ("bridge" in Russian), MSTIK (small bridge).
const isBridge = (type: string) => type.startsWith("MOST") || type.startsWith("MSTIK");

/// A parked unit that can be dragged to another stand.
const parkedUnit = (g: Group, u: Unit) => isAircraft(g) && g.airbase != null && u.parking != null;

/// Lines to targets: dark magenta, unlike routes and threat ranges.
const ATTACK_COLOR: [number, number, number, number] = [176, 0, 120, 230];

export function MapView(props: {
  theatre: string;
  terrain: TerrainInfo | null;
  /// Counts up when the map's data changed: everything is fetched again.
  mapVersion: number;
  mission: Mission | null;
  selectedFile: string | null;
  selectedWaypoint: WaypointRef | null;
  /// Where to move the view (a new object each time).
  goTo: ViewState;
  /// Tells where it is now.
  onViewState: (v: ViewState) => void;
  onHover: (coordinate: [number, number] | null) => void;
  onSelect: (file: string | null) => void;
  /// Index of the selected unit in the selected group.
  selectedUnit: number;
  onSelectUnit: (file: string, index: number) => void;
  onSelectWaypoint: (w: WaypointRef | null) => void;
  edits: MapEdits;
  onError: (message: string) => void;
  /// Choosing parking for the selected group: a click on a stand puts it there.
  parkingPick: boolean;
  onParkingPicked: () => void;
  /// Choosing a target: the next click, with the unit there.
  mapPick: api.MapPick | null;
  onMapPick: (east: number, north: number, hit: { group: Group; unit: Unit } | null) => void;
  /// Placing a new group of this category: a click puts it there (aircraft
  /// on a stand: parked there).
  placing: string | null;
  /// Map layers: roads and railways; map objects (buildings, ...).
  showRoads: boolean;
  showObjects: boolean;
  /// Overlays: forests (land cover and DCS's single trees), towns (buildings).
  showForest: boolean;
  showTowns: boolean;
  /// Units to highlight (others fade), e.g. those of one mod.
  highlight: ((u: Unit) => boolean) | null;
  onPlace: (east: number, north: number, at: { airbase: Airbase; stand: Stand } | null) => void;
  /// Line of sight overlay, coarse to fine.
  los: { params: LosParams; images: Overlay[] } | null;
  /// Threat ranges to show around the units, if any.
  threats: ThreatSettings | null;
  onThreatCount: (n: number) => void;
  /// Measuring distances: clicks set the ends.
  measuring: boolean;
  /// Picking the line of sight point: the next click.
  losPick: boolean;
  onLosPick: (east: number, north: number) => void;
  /// A template being placed: shown at the pointer, turned by `turn`
  /// degrees clockwise; the mouse wheel turns it instead of zooming.
  ghost: { groups: api.TemplateGroupView[]; side: string; turn: number } | null;
  onTurn: (degrees: number) => void;
  /// The mission's drawings, if shown.
  drawings: api.DrawingsView | null;
  /// The Drawings tab is open: they can be clicked and changed.
  drawingsActive: boolean;
  selectedDrawing: api.DrawingAt | null;
  selectedVertex: number | null;
  onSelectDrawing: (at: api.DrawingAt | null, vertex: number | null) => void;
  onEditDrawing: (at: api.DrawingAt, values: Values) => Promise<unknown>;
  /// The trigger zones as a layer of drawings, if shown; a zone is selected
  /// and changed as a drawing of that layer.
  zones: api.DrawingsView | null;
  /// The Zones tab is open.
  zonesActive: boolean;
  /// The new drawing gets exactly this many corners.
  drawCorners: number | null;
  /// Drawing something new, looking like `drawLook`.
  drawTool: Tool | null;
  drawLook: Values;
  onDraw: (o: api.Drawing) => void;
  showContours: boolean;
  /// The 3D view instead of the flat map.
  view3d: boolean;
  /// Look from here in 3D (a new object each time); `eye` above the ground.
  stand: { east: number; north: number; eye: number } | null;
  onStand: (east: number, north: number, eye: number) => void;
}) {
  const { theatre, terrain, mapVersion, mission, selectedFile, selectedWaypoint, edits } = props;
  const [viewState, setView] = useState(props.goTo);
  const tellView = props.onViewState;
  const onViewState = useCallback(
    (v: ViewState) => {
      setView(v);
      tellView(v);
    },
    [tellView],
  );
  useEffect(() => setView(props.goTo), [props.goTo]);
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const is3d = props.view3d;
  const [settings3d, setSettings3d] = useSettings3d();
  // Choosing where to stand in 3D: the next click.
  const [standPick, setStandPick] = useState(false);
  useEffect(() => setStandPick(false), [is3d]);
  const host = useRef<HTMLDivElement>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const dragRef = useRef<Drag | null>(null);
  // Something draggable under the pointer: dragging moves it, not the map.
  const [hoverDraggable, setHoverDraggable] = useState(false);
  // The pointer on the map, for the template preview.
  const [pointer, setPointer] = useState<[number, number] | null>(null);
  // Measuring distances: a click starts one, the next ends it.
  const [measure, setMeasure] = useState<Measure | null>(null);
  const { measuring } = props;
  const measures = useMemo(() => (measure ? [measure] : []), [measure]);
  useEffect(() => setMeasure(null), [theatre, measuring]);
  // A drawing being dragged, whole or by a handle.
  const [drawDrag, setDrawDrag] = useState<DrawDrag | null>(null);
  const drawDragRef = useRef<DrawDrag | null>(null);
  // The points of a new drawing so far.
  const [draft, setDraft] = useState<Point[]>([]);
  const draftRef = useRef<Point[]>([]);
  const updateDraft = (p: Point[]) => {
    draftRef.current = p;
    setDraft(p);
  };
  useEffect(() => updateDraft([]), [props.drawTool]);
  const finishDraft = (points: Point[]) => {
    if (props.drawCorners && props.drawTool === "polygon" && points.length !== props.drawCorners) return;
    const o = props.drawTool && make(props.drawTool, points, props.drawLook);
    updateDraft([]);
    if (o) props.onDraw(o);
  };
  const finishDraftRef = useRef(finishDraft);
  finishDraftRef.current = finishDraft;
  // While clicking corners: Enter ends, Backspace takes the last one back.
  const clicking = draft.length > 0 && !!props.drawTool && POINT_TOOLS.includes(props.drawTool);
  useEffect(() => {
    if (!clicking) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Enter") finishDraftRef.current(draftRef.current);
      else if (e.key === "Backspace") updateDraft(draftRef.current.slice(0, -1));
      else return;
      e.preventDefault();
      e.stopImmediatePropagation();
    };
    window.addEventListener("keydown", onKey, { capture: true });
    return () => window.removeEventListener("keydown", onKey, { capture: true });
  }, [clicking]);
  const draftPath = useMemo<Point[]>(
    () => (clicking && pointer ? [...draft, pointer] : draft),
    [clicking, pointer, draft],
  );
  const ghostRef = useRef(props.ghost);
  ghostRef.current = props.ghost;
  const onTurnRef = useRef(props.onTurn);
  onTurnRef.current = props.onTurn;
  // While placing a template the wheel turns it.
  useEffect(() => {
    if (!props.ghost) return;
    const onWheel = (e: WheelEvent) => {
      if (!ghostRef.current || (e.target as HTMLElement).tagName !== "CANVAS") return;
      e.preventDefault();
      const step = e.shiftKey ? 5 : 15;
      onTurnRef.current(Math.sign(e.deltaY || e.deltaX) * step);
    };
    window.addEventListener("wheel", onWheel, { passive: false });
    return () => window.removeEventListener("wheel", onWheel);
  }, [props.ghost != null]);
  const ghost = useMemo(() => {
    const g = props.ghost;
    if (!g || !pointer) return null;
    const a = (g.turn * Math.PI) / 180;
    const [sin, cos] = [Math.sin(a), Math.cos(a)];
    // Clockwise on the map: north towards east.
    const place = ([e, n]: [number, number]): [number, number] => [
      pointer[0] + n * sin + e * cos,
      pointer[1] + n * cos - e * sin,
    ];
    return {
      units: g.groups.flatMap((x) => x.units.map(([, e, n]) => place([e, n]))),
      routes: g.groups.filter((x) => x.route.length > 1).map((x) => x.route.map(place)),
      color: sideColor(g.side),
    };
  }, [props.ghost, pointer]);

  const groups = useMemo(
    () => (mission?.groups ?? []).map((g) => (drag && g.file === drag.file ? preview(g, drag) : g)),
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

  const { los } = props;
  const freeRef = useRef(true);
  freeRef.current = !hoverDraggable && !drag && !drawDrag && !(props.drawTool && DRAG_TOOLS.includes(props.drawTool));
  const v3d = useView3d({
    on: is3d,
    theatre,
    mapVersion,
    extent,
    viewState,
    onViewState,
    // Shown from the list: an aircraft in the air, not the ground under it.
    above: (e, n) => {
      const u = selected?.units[0];
      return u && Math.hypot(u.east - e, u.north - n) < 1 ? unitZ(selected!, u) : null;
    },
    host,
    settings: settings3d,
    style: {
      forest: props.showForest,
      contours: props.showContours,
      roads: props.showRoads,
      images: los?.images ?? NO_IMAGES,
    },
    buildings: props.showObjects,
    free: () => freeRef.current,
    wheelTaken: () => !!ghostRef.current,
    stand: props.stand,
  });
  /// Changes when things on the ground of the 3D view get other heights.
  const heights = v3d.version;
  const { ground: groundAt } = v3d;
  const stretch = settings3d.exaggeration;
  /// A map position for the layers: in 3D on the ground (or at `z`).
  const pos = (e: number, n: number, z?: number | null): [number, number] =>
    (is3d ? [e, n, z ?? groundAt(e, n) + 0.3] : [e, n]) as [number, number];
  /// A line along the ground: a point every 40 m, fewer far away.
  const drape = (path: [number, number][]): [number, number][] => {
    if (!is3d) return path;
    const [ce, cn] = viewState.target as number[];
    const wide = 1000 / 2 ** viewState.zoom;
    const out: [number, number][] = [];
    path.forEach((p, i) => {
      if (i > 0) {
        const q = path[i - 1];
        const [de, dn] = [p[0] - q[0], p[1] - q[1]];
        const length = Math.hypot(de, dn);
        for (let at = 0; ; ) {
          const [e, n] = [q[0] + (de * at) / length, q[1] + (dn * at) / length];
          const far = Math.max(0, Math.hypot(e - ce, n - cn) - wide);
          at += Math.max(40, far / 25);
          if (!(at < length)) break;
          out.push(pos(q[0] + (de * at) / length, q[1] + (dn * at) / length));
        }
      }
      out.push(pos(p[0], p[1]));
    });
    return out;
  };
  /// Height of an aircraft in the air; none for anything on the ground.
  const airZ = (g: Group, east: number, north: number, alt: number | null, type: string | null) =>
    !is3d || !isAircraft(g) || alt == null
      ? null
      : Math.max(groundAt(east, north) + 2, alt * stretch + (type === "RADIO" ? groundAt(east, north) : 0));
  const unitZ = (g: Group, u: Unit) => (inAir(g) ? airZ(g, u.east, u.north, u.alt, g.route[0]?.alt_type ?? null) : null);
  const waypointZ = (g: Group, p: Waypoint, i: number) =>
    p.linked || (i === 0 && !inAir(g)) ? null : airZ(g, p.east, p.north, p.alt, p.alt_type);
  const unitPos = (d: UnitPoint) => pos(d.unit.east, d.unit.north, unitZ(d.group, d.unit));
  const selectedPos = (u: Unit) => pos(u.east, u.north, selected && unitZ(selected, u));
  const waypointPos = (w: WaypointPoint) => pos(w.point.east, w.point.north, selected && waypointZ(selected, w.point, w.index));
  const handleZ = (h: InsertHandle) => {
    const [a, b] = selected ? [selected.route[h.index - 1], selected.route[h.index]] : [];
    const [za, zb] = [a && waypointZ(selected!, a, h.index - 1), b && waypointZ(selected!, b, h.index)];
    return za == null && zb == null
      ? null
      : ((za ?? groundAt(a!.east, a!.north)) + (zb ?? groundAt(b!.east, b!.north))) / 2;
  };
  const marks = is3d ? { extensions: MARKS, billboard: true } : {};
  const lines = is3d ? { extensions: LINES, billboard: true } : {};
  const texts = is3d ? { extensions: MARKS } : {};
  const flat = is3d ? { extensions: LINES } : {};

  const units = useMemo<UnitPoint[]>(
    () => groups.flatMap((group) => group.units.map((unit) => ({ group, unit }))),
    [groups],
  );
  const threats = useMemo<Threat[]>(() => (props.threats ? threatsOf(groups, props.threats) : []), [groups, props.threats]);
  const domes = useMemo(() => (is3d ? domesOf(threats) : []), [is3d, threats]);
  const tellThreats = props.onThreatCount;
  useEffect(() => tellThreats(threats.length), [threats.length, tellThreats]);
  const waypoints = useMemo<WaypointPoint[]>(
    () => (selected ? selected.route.map((point, index) => ({ point, index })) : []),
    [selected],
  );
  const handles = useMemo<InsertHandle[]>(() => {
    if (!selected || drag) return [];
    const r = selected.route;
    return r.slice(1).map((p, i) => ({
      index: i + 1,
      position: [(r[i].east + p.east) / 2, (r[i].north + p.north) / 2] as [number, number],
    }));
  }, [selected, drag]);
  const runways = useMemo<RunwayLine[]>(
    () =>
      (terrain?.airbases ?? []).flatMap((airbase) =>
        airbase.runways.map((r) => ({ airbase, path: runwayPath(r), width: r.width })),
      ),
    [terrain],
  );
  const taxiways = useMemo(() => (terrain?.airbases ?? []).flatMap((a) => a.taxiways), [terrain]);
  const airfields = useMemo(() => (terrain?.airbases ?? []).filter((a) => a.category === 0), [terrain]);
  const pads = useMemo(() => (terrain?.airbases ?? []).filter((a) => a.category !== 0), [terrain]);
  const stands = useMemo<StandPoint[]>(() => {
    const all = mission?.groups ?? [];
    return airfields.flatMap((airbase) => {
      const busy = taken(all, airbase.id);
      return airbase.parking.map((stand) => ({ airbase, stand, taken: busy.get(stand.index) }));
    });
  }, [airfields, mission]);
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
      z: () => unitZ(g, g.units[0]),
    });
    const zoneLabels = (props.zones?.layers[0].objects ?? [])
      .filter((o) => o.visible)
      .map((o): Label => ({ text: o.name, position: [o.mapY, o.mapX], color: [120, 60, 150], dy: 0, bold: props.zonesActive }));
    const candidates: Label[] = [
      ...(selected && selected.units.length > 0 ? [groupLabel(selected)] : []),
      ...(props.zonesActive ? zoneLabels : []),
      ...airfields.map((a) => ({
        text: a.name,
        position: [a.east, a.north] as [number, number],
        color: [30, 30, 35] as [number, number, number],
        dy: 16,
        bold: true,
      })),
      ...(zoomStep > -8 ? named.filter((g) => g !== selected).map(groupLabel) : []),
      ...(props.zonesActive ? [] : zoneLabels),
    ];
    if (is3d) return candidates;
    return placeLabels(candidates, zoomStep);
  // `heights`: the labels' own heights come from it.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [groups, airfields, selected, zoomStep, is3d, heights, props.zones, props.zonesActive]);
  // In 3D: those in view that fit, nearest first, a few times a second.
  const [labels3d, setLabels3d] = useState<Label[]>([]);
  const labelTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const labelsNow = useRef(() => {});
  labelsNow.current = () => setLabels3d(v3d.visibleLabels(labels, (l) => pos(...l.position, l.z?.()) as unknown as [number, number, number]));
  useEffect(() => {
    if (!is3d) return;
    labelTimer.current ??= setTimeout(() => {
      labelTimer.current = undefined;
      labelsNow.current();
    }, 150);
  }, [is3d, labels, viewState, heights]);
  useEffect(() => () => clearTimeout(labelTimer.current), []);

  const changed = useMemo(
    () =>
      drawDrag && {
        at: drawDrag.at,
        o: { ...drawDrag.o, ...dragged(drawDrag.o, drawDrag.handle, drawDrag.from, drawDrag.to, drawDrag.snap) },
      },
    [drawDrag],
  );
  const drawGround = is3d
    ? {
        at: (p: Point) => pos(p[0], p[1]) as unknown as [number, number, number],
        drape: (p: Point[]) => drape(p) as unknown as [number, number, number][],
        version: heights,
        lines: LINES,
        marks: MARKS,
      }
    : null;
  const zonesDrawn = useDrawingLayers({
    prefix: "zone",
    fixed: true,
    drawings: props.zones,
    changed,
    draft: null,
    draftPath: NO_POINTS,
    selected: props.selectedDrawing,
    selectedVertex: null,
    active: props.zonesActive,
    zoom: zoomStep,
    centre: [viewState.target[0], viewState.target[1]],
    ground: drawGround,
  });
  const drawn = useDrawingLayers({
    prefix: "draw",
    drawings: props.drawings,
    changed,
    draft: useMemo(
      () => (props.drawTool && draftPath.length > 1 ? make(props.drawTool, draftPath, props.drawLook) : null),
      [props.drawTool, draftPath, props.drawLook],
    ),
    draftPath,
    selected: props.selectedDrawing,
    selectedVertex: props.selectedVertex,
    active: props.drawingsActive,
    zoom: zoomStep,
    centre: [viewState.target[0], viewState.target[1]],
    ground: drawGround,
  });
  const selectedItem = zonesDrawn.selected ?? drawn.selected;

  const selColor = selected ? sideColor(selected.side) : ([0, 0, 0] as [number, number, number]);
  const selectedUnitIndex = selected ? Math.min(props.selectedUnit, selected.units.length - 1) : 0;
  const parkingFor = selected && isAircraft(selected) ? selected : null;
  const sizes = terrain?.aircraft ?? {};
  const standColor = (d: StandPoint): [number, number, number, number] => {
    if (d.taken) return d.taken.group.file === selectedFile ? [255, 220, 0, 230] : [130, 130, 135, 200];
    if (!parkingFor) return [250, 250, 250, 200];
    return fits(d.stand, parkingFor, sizes) ? [70, 175, 95, 220] : [215, 215, 215, 120];
  };
  // Roads, railways and map objects around the visible area, fetched as the
  // view settles: lines below a quarter-map view, objects closer in. A fetch
  // covers twice the view; panning within it and small zoom changes fetch
  // nothing new.
  const [features, setFeatures] = useState<api.FeaturesView | null>(null);
  const fetched = useRef<{ key: string; west: number; south: number; east: number; north: number; mpp: number } | null>(
    null,
  );
  const metresPerPixel = 1 / 2 ** zoom;
  const objectsClose = metresPerPixel < 10;
  const [cx, cy] = viewState.target as number[];
  useEffect(() => {
    if (is3d || (!props.showRoads && !props.showObjects) || metresPerPixel > 150) {
      fetched.current = null;
      return setFeatures(null);
    }
    const withObjects = props.showObjects && objectsClose;
    const key = `${theatre}|${mapVersion}|${withObjects}`;
    const vw = (window.innerWidth / 2) * metresPerPixel;
    const vh = (window.innerHeight / 2) * metresPerPixel;
    const f = fetched.current;
    if (
      f &&
      f.key === key &&
      metresPerPixel < f.mpp * 1.5 &&
      metresPerPixel > f.mpp / 1.5 &&
      cx - vw >= f.west &&
      cx + vw <= f.east &&
      cy - vh >= f.south &&
      cy + vh <= f.north
    )
      return;
    const t = setTimeout(() => {
      const area = { west: cx - 2 * vw, south: cy - 2 * vh, east: cx + 2 * vw, north: cy + 2 * vh };
      api.mapFeatures(theatre, area.west, area.south, area.east, area.north, metresPerPixel, withObjects).then(
        (r) => {
          fetched.current = { key, mpp: metresPerPixel, ...area };
          setFeatures(r);
        },
        () => setFeatures(null),
      );
    }, 200);
    return () => clearTimeout(t);
  }, [theatre, mapVersion, cx, cy, metresPerPixel, objectsClose, props.showRoads, props.showObjects, is3d]);

  const placingAir = props.placing === "plane" || props.placing === "helicopter";
  const showStands = zoom > -4 || props.parkingPick || placingAir;
  const isSelWp = (w: WaypointPoint) => selectedWaypoint?.file === selectedFile && selectedWaypoint?.index === w.index;

  // Close up, the exact outlines of forests and towns: the backend draws them once it has
  // opened the map's files (about a second), and until then, or without a DCS
  // install, the stored 50 m cells.
  const [outlines, setOutlines] = useState<string | null>(null);
  const filesKey = `${theatre}-${mapVersion}`;
  const wantOutlines = !is3d && (props.showForest || props.showTowns) && !!terrain?.own_forest && metresPerPixel < 40;
  // The backend has one map open at a time.
  useEffect(() => () => setOutlines(null), [filesKey]);
  useEffect(() => {
    if (!wantOutlines || outlines === filesKey) return;
    let live = true;
    api.open3d(theatre, localStorage.getItem(DCS_FOLDER)).then(
      (r) => live && r.detailed && setOutlines(filesKey),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [wantOutlines, outlines, filesKey, theatre]);

  // Map images in tiles: the terrain, and the overlays over it.
  const imageTiles = (layer: "terrain" | "forest" | "towns" | "roads" | "contours") =>
    new TileLayer<ImageBitmap | null>({
      id: `${layer}-${theatre}-${mapVersion}${(layer === "forest" || layer === "towns") && outlines === filesKey ? "-exact" : ""}`,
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
        const res = await fetch(terrainImageUrl(theatre, box, size, size, layer, mapVersion), { signal });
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
    });

  const flatMap = !is3d && [
    terrain && extent && imageTiles("terrain"),
    props.showForest && extent && imageTiles("forest"),
    props.showTowns && extent && imageTiles("towns"),
    // Road surfaces from the map's files, under the lines: also the small
    // roads the lines miss.
    props.showRoads && extent && imageTiles("roads"),
    props.showContours && extent && imageTiles("contours"),
    props.showRoads &&
      new PathLayer<api.FeatureLine>({
        id: "roads",
        data: features?.lines ?? [],
        getPath: (d) => d.path,
        getColor: (d) => (d.rail ? [90, 70, 60, 230] : [250, 245, 230, 235]),
        // In metres (DCS gives no widths: a two-lane road, a track bed), at
        // least 2 pixels when zoomed out.
        getWidth: (d) => (d.rail ? 4 : 7),
        widthUnits: "common",
        widthMinPixels: 2,
        jointRounded: true,
        capRounded: true,
      }),
    props.showObjects &&
      objectsClose &&
      new PolygonLayer<api.MapObject>({
        id: "map-objects",
        data: features?.objects ?? [],
        getPolygon: (d) => d.outline,
        getFillColor: (d) => (isBridge(d.type) ? [90, 120, 170, 230] : [190, 150, 110, 200]),
        getLineColor: (d) => (isBridge(d.type) ? [40, 60, 110, 255] : [110, 80, 55, 255]),
        lineWidthUnits: "pixels",
        getLineWidth: 1,
        stroked: true,
        pickable: true,
      }),
    new PathLayer<[number, number][]>({
      id: "taxiways",
      // Below a pixel wide when zoomed out further.
      data: zoom > -5 ? taxiways : [],
      getPath: (d) => d,
      // In metres; the files have the largest span allowed, not the width.
      getWidth: 15,
      widthUnits: "common",
      widthMinPixels: 1,
      getColor: [95, 95, 102],
      jointRounded: true,
      capRounded: true,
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
    (props.los?.images ?? NO_IMAGES).map(
      (o, i) =>
        new BitmapLayer({
          id: `los-${i}`,
          image: o.canvas,
          bounds: o.bounds,
          textureParameters: { minFilter: "nearest", magFilter: "nearest" },
        }),
    ),
  ];

  const attacks = selected ? attackMarks(selected, mission?.groups ?? [], terrain?.airbases ?? []) : [];
  const layers = [
    flatMap,
    // In 3D: the ground and what stands on it, then see-through forests.
    v3d.below,
    is3d &&
      new SimpleMeshLayer<UnitPoint>({
        id: "unit-boxes",
        data: units,
        mesh: BOX as never,
        getPosition: unitPos as never,
        getOrientation: (d) => [0, -d.unit.heading, 0],
        getScale: (d) => {
          const own = terrain?.aircraft[d.unit.type];
          const [w, l, h] = PEOPLE.test(d.unit.type) ? PERSON : (UNIT_SIZE[d.group.category] ?? VEHICLE);
          return [own?.span ?? w, own?.length ?? l, own?.height ?? h];
        },
        getColor: (d) => (d.group.file === selectedFile ? [255, 215, 0] : sideColor(d.group.side)),
        material: MATERIAL,
        // Not seen from inside: one can look out of a unit.
        parameters: { cullMode: "back" },
        pickable: true,
        updateTriggers: { getPosition: heights, getColor: selectedFile },
      }),
    v3d.forests,
    is3d &&
      new SimpleMeshLayer<Threat>({
        id: "threat-domes",
        data: domes,
        mesh: DOME as never,
        getPosition: (d) => pos(d.east, d.north),
        getScale: (d) => [d.radius, d.radius, d.height * stretch],
        getColor: (d) => [...THREAT_COLORS[d.side][d.kind], d.kind === "detect" ? 95 : 120],
        extensions: GLASS,
        // From inside as well.
        parameters: { cullMode: "none", depthWriteEnabled: false },
        updateTriggers: { getPosition: heights, getScale: stretch },
      }),
    is3d
      ? new PathLayer<Threat>({
          id: "threat-rings",
          data: threats,
          ...lines,
          getPath: (d) => ring(d).map((p) => pos(p[0], p[1])),
          getWidth: 2,
          widthUnits: "pixels",
          getColor: (d) => [...THREAT_COLORS[d.side][d.kind], 230],
          updateTriggers: { getPath: heights },
        })
      : new ScatterplotLayer<Threat>({
          id: "threat-circles",
          data: threats,
          getPosition: (d) => [d.east, d.north],
          getRadius: (d) => d.radius,
          radiusUnits: "common",
          getFillColor: (d) => [...THREAT_COLORS[d.side][d.kind], d.kind === "detect" ? 4 : 10],
          stroked: true,
          getLineColor: (d) => [...THREAT_COLORS[d.side][d.kind], 230],
          lineWidthUnits: "pixels",
          getLineWidth: 1.75,
        }),
    // From aircraft in the air down to the ground.
    is3d &&
      new PathLayer<UnitPoint>({
        id: "unit-heights",
        data: units.filter((d) => unitZ(d.group, d.unit) != null),
        ...lines,
        getPath: (d) => [unitPos(d), pos(d.unit.east, d.unit.north)],
        getColor: (d) => [...sideColor(d.group.side), 130] as [number, number, number, number],
        getWidth: 1,
        widthUnits: "pixels",
        updateTriggers: { getPath: heights },
      }),
    props.los &&
      new PathLayer<number>({
        id: "los-range",
        data: [0],
        ...lines,
        updateTriggers: { getPath: [heights, props.los] },
        getPath: () => {
          const p = props.los!.params;
          return drape(Array.from({ length: 129 }, (_, i) => {
            const a = (i / 128) * 2 * Math.PI;
            return [p.east + p.radius * Math.cos(a), p.north + p.radius * Math.sin(a)] as [number, number];
          }));
        },
        getWidth: 1.5,
        widthUnits: "pixels",
        getColor: [255, 212, 0, 220],
      }),
    props.los &&
      new ScatterplotLayer<number>({
        id: "los-eye",
        data: [0],
        ...marks,
        updateTriggers: { getPosition: [heights, props.los] },
        getPosition: () => {
          const p = props.los!.params;
          return pos(p.east, p.north, is3d ? groundAt(p.east, p.north) + p.eye : null);
        },
        getRadius: 6,
        radiusUnits: "pixels",
        getFillColor: [255, 212, 0],
        stroked: true,
        getLineColor: [30, 30, 30],
        lineWidthMinPixels: 1.5,
      }),
    ...zonesDrawn.below,
    ...drawn.below,
    new ScatterplotLayer<StandPoint>({
      id: "stands",
      data: showStands ? stands : [],
      ...flat,
      getPosition: (d) => pos(d.stand.east, d.stand.north),
      getRadius: (d) => Math.max(6, Math.min(d.stand.width, d.stand.length) / 2),
      radiusUnits: "common",
      radiusMinPixels: 2.5,
      getFillColor: standColor,
      getLineColor: [60, 60, 70, 200],
      lineWidthUnits: "pixels",
      getLineWidth: 1,
      stroked: true,
      pickable: true,
      updateTriggers: { getPosition: heights, getFillColor: [selectedFile, parkingFor, sizes] },
    }),
    new TextLayer<StandPoint>({
      id: "stand-names",
      data: showStands && zoom > -1.5 ? stands : [],
      ...texts,
      getPosition: (d) => pos(d.stand.east, d.stand.north),
      updateTriggers: { getPosition: heights },
      getText: (d) => d.stand.name,
      getSize: 10,
      getColor: [25, 25, 30],
      fontWeight: 600,
      fontFamily: "Segoe UI, system-ui, sans-serif",
    }),
    new ScatterplotLayer<Airbase>({
      id: "pads",
      data: zoom > -7 ? pads : [],
      ...marks,
      getPosition: (d) => pos(d.east, d.north),
      updateTriggers: { getPosition: heights },
      getRadius: 3,
      radiusUnits: "pixels",
      getFillColor: [70, 70, 80, 160],
    }),
    // The route of the selected group only: all routes together hide the map.
    new PathLayer<Group>({
      id: "route",
      data: selected && selected.route.length > 1 ? [selected] : [],
      ...lines,
      // In 3D aircraft fly straight at their altitude, the others drive
      // along the ground.
      getPath: (g) =>
        isAircraft(g)
          ? g.route.map((p, i) => pos(p.east, p.north, waypointZ(g, p, i)))
          : drape(g.route.map((p) => [p.east, p.north] as [number, number])),
      updateTriggers: { getPath: heights },
      getColor: [...selColor, 220] as [number, number, number, number],
      getWidth: 2.5,
      widthUnits: "pixels",
    }),
    // Where it orbits, about.
    new PathLayer<{ points: [number, number][]; z: number | null }>({
      id: "orbits",
      data: selected && isAircraft(selected) ? orbitPaths(selected) : [],
      ...lines,
      getPath: (o) => o.points.map((p) => pos(p[0], p[1], o.z)),
      updateTriggers: { getPath: heights },
      getColor: [...selColor, 200] as [number, number, number, number],
      getWidth: 1.5,
      widthUnits: "pixels",
    }),
    // What it attacks: a line from the waypoint, zones as circles.
    new PathLayer<[number, number][]>({
      id: "attacks",
      data: attacks.flatMap((a) => [
        [a.from, [a.east, a.north] as [number, number]],
        ...(a.radius > 0 ? [circle(a.east, a.north, a.radius)] : []),
      ]),
      ...lines,
      getPath: (l) => drape(l),
      updateTriggers: { getPath: heights },
      getColor: ATTACK_COLOR,
      getWidth: 1.5,
      widthUnits: "pixels",
    }),
    new ScatterplotLayer<AttackMark>({
      id: "attack-targets",
      data: attacks,
      ...marks,
      getPosition: (a) => pos(a.east, a.north),
      updateTriggers: { getPosition: heights },
      getRadius: 8,
      radiusUnits: "pixels",
      filled: false,
      stroked: true,
      getLineColor: ATTACK_COLOR,
      lineWidthUnits: "pixels",
      getLineWidth: 2,
    }),
    new ScatterplotLayer<InsertHandle>({
      id: "insert-handles",
      data: handles,
      ...marks,
      getPosition: (h) => pos(...h.position, handleZ(h)),
      updateTriggers: { getPosition: heights },
      getRadius: 3.5,
      radiusUnits: "pixels",
      getFillColor: [255, 255, 255, 170],
      getLineColor: [...selColor, 200] as [number, number, number, number],
      lineWidthUnits: "pixels",
      getLineWidth: 1,
      stroked: true,
      pickable: true,
    }),
    new ScatterplotLayer<WaypointPoint>({
      id: "waypoints",
      data: waypoints,
      ...marks,
      getPosition: waypointPos,
      getRadius: (w) => (isSelWp(w) ? 7 : 5.5),
      radiusUnits: "pixels",
      getFillColor: (w) => (isSelWp(w) ? [255, 220, 0] : w.point.linked ? [200, 200, 200] : [255, 255, 255]),
      getLineColor: selColor,
      lineWidthUnits: "pixels",
      getLineWidth: 2,
      stroked: true,
      pickable: true,
      updateTriggers: { getPosition: heights, getRadius: selectedWaypoint, getFillColor: selectedWaypoint },
    }),
    new TextLayer<WaypointPoint>({
      id: "waypoint-numbers",
      data: waypoints,
      ...texts,
      getPosition: waypointPos,
      updateTriggers: { getPosition: heights },
      getText: (w) => String(w.index),
      getSize: 10,
      getColor: [20, 20, 25],
      getPixelOffset: [12, -10],
      fontWeight: 700,
      background: true,
      getBackgroundColor: [255, 255, 255, 190],
      backgroundPadding: [2, 0],
      fontFamily: "Segoe UI, system-ui, sans-serif",
    }),
    // A ring around the selected unit of the selected group.
    new ScatterplotLayer<Unit>({
      id: "selected-unit",
      data: selected?.units[selectedUnitIndex] ? [selected.units[selectedUnitIndex]] : [],
      ...marks,
      getPosition: selectedPos,
      updateTriggers: { getPosition: heights },
      getRadius: 12,
      radiusUnits: "pixels",
      filled: false,
      stroked: true,
      getLineColor: [20, 20, 25, 230],
      lineWidthUnits: "pixels",
      getLineWidth: 2.5,
    }),
    // Where the selected group's units face: a short line, 22 px long.
    new PathLayer<UnitPoint>({
      id: "unit-headings",
      // The boxes show it in 3D.
      data: is3d ? [] : units.filter((d) => d.group.file === selectedFile),
      getPath: (d) => {
        const len = 22 / 2 ** (zoom as number);
        const a = (d.unit.heading * Math.PI) / 180;
        return [
          [d.unit.east, d.unit.north],
          [d.unit.east + Math.sin(a) * len, d.unit.north + Math.cos(a) * len],
        ];
      },
      getColor: [255, 220, 0],
      getWidth: 2.5,
      widthUnits: "pixels",
      capRounded: true,
      updateTriggers: { getPath: zoom },
    }),
    new ScatterplotLayer<UnitPoint>({
      id: "units",
      data: units,
      ...marks,
      getPosition: unitPos,
      getRadius: (d) => (d.group.file === selectedFile ? 6 : props.highlight?.(d.unit) ? 6.5 : 4.5),
      radiusUnits: "pixels",
      getFillColor: (d) => {
        const faded = props.highlight && !props.highlight(d.unit) && d.group.file !== selectedFile;
        return [...sideColor(d.group.side), faded ? 70 : 255] as [number, number, number, number];
      },
      getLineColor: (d) =>
        d.group.file === selectedFile
          ? [255, 220, 0]
          : props.highlight?.(d.unit)
            ? [230, 40, 200]
            : props.highlight
              ? [255, 255, 255, 70]
              : [255, 255, 255],
      lineWidthUnits: "pixels",
      getLineWidth: (d) => (d.group.file === selectedFile ? 2.5 : props.highlight?.(d.unit) ? 2.5 : 1),
      stroked: true,
      pickable: true,
      updateTriggers: {
        getPosition: heights,
        getRadius: [selectedFile, props.highlight],
        getFillColor: [selectedFile, props.highlight],
        getLineColor: [selectedFile, props.highlight],
        getLineWidth: [selectedFile, props.highlight],
      },
    }),
    // Numbers of the selected group's units, as in the properties panel.
    new TextLayer<{ unit: Unit; index: number }>({
      id: "unit-numbers",
      data: selected && selected.units.length > 1 ? selected.units.map((unit, index) => ({ unit, index })) : [],
      ...texts,
      getPosition: (d) => selectedPos(d.unit),
      getText: (d) => String(d.index + 1),
      getSize: (d) => (d.index === selectedUnitIndex ? 12 : 10),
      getColor: [20, 20, 25],
      getPixelOffset: [13, 11],
      fontWeight: 700,
      background: true,
      getBackgroundColor: (d) => (d.index === selectedUnitIndex ? [255, 220, 0, 240] : [255, 255, 255, 200]),
      backgroundPadding: [3, 1],
      fontFamily: "Segoe UI, system-ui, sans-serif",
      updateTriggers: { getPosition: heights, getSize: selectedUnitIndex, getBackgroundColor: selectedUnitIndex },
    }),
    new TextLayer<Label>({
      id: "labels",
      data: is3d ? labels3d : labels,
      ...texts,
      getPosition: (l) => pos(...l.position, l.z?.()),
      updateTriggers: { getPosition: heights },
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
    ghost &&
      new PathLayer<[number, number][]>({
        id: "template-routes",
        data: ghost.routes,
        ...lines,
        getPath: (r) => drape(r),
        getColor: [...ghost.color, 140],
        getWidth: 2,
        widthUnits: "pixels",
        pickable: false,
      }),
    ghost &&
      new ScatterplotLayer<[number, number]>({
        id: "template-units",
        data: ghost.units,
        ...marks,
        getPosition: (p) => pos(...p),
        getFillColor: [...ghost.color, 110],
        getLineColor: [...ghost.color, 230],
        stroked: true,
        lineWidthUnits: "pixels",
        getLineWidth: 1.5,
        radiusUnits: "pixels",
        getRadius: 5,
        pickable: false,
      }),
    ...zonesDrawn.above,
    ...drawn.above,
    ...[true, false].map(
      (under) =>
        new PathLayer<Measure>({
          id: under ? "measure-under" : "measure",
          data: measures,
          ...lines,
          getPath: (d) => drape([d.from, d.to]),
          getWidth: under ? 5 : 2,
          widthUnits: "pixels",
          capRounded: true,
          getColor: under ? [255, 255, 255, 220] : [150, 20, 170],
          updateTriggers: { getPath: heights },
        }),
    ),
    new ScatterplotLayer<[number, number]>({
      id: "measure-ends",
      data: measure ? [measure.from, measure.to] : [],
      ...marks,
      getPosition: (d) => pos(d[0], d[1]),
      getRadius: 4,
      radiusUnits: "pixels",
      getFillColor: [150, 20, 170],
      stroked: true,
      getLineColor: [255, 255, 255],
      lineWidthUnits: "pixels",
      getLineWidth: 1.5,
      updateTriggers: { getPosition: heights },
    }),
    new TextLayer<Measure>({
      id: "measure-text",
      data: measures,
      ...texts,
      getPosition: (d) => pos(d.to[0], d.to[1]),
      getText: distanceText,
      characterSet: "auto",
      getSize: 14,
      getColor: [255, 255, 255],
      getPixelOffset: [0, -22],
      fontWeight: 700,
      background: true,
      getBackgroundColor: [110, 15, 125, 235],
      backgroundPadding: [6, 3],
      fontFamily: "Segoe UI, system-ui, sans-serif",
      updateTriggers: { getPosition: heights },
    }),
  ];

  /// What is under the pointer, by layer.
  const picked = (info: PickingInfo) => {
    const id = info.layer?.id;
    if (!info.object) return null;
    if (id === "units" || id === "unit-boxes") return { kind: "unit" as const, u: info.object as UnitPoint };
    if (id === "waypoints") return { kind: "waypoint" as const, w: info.object as WaypointPoint };
    if (id === "insert-handles") return { kind: "insert" as const, h: info.object as InsertHandle };
    if (id === "stands") return { kind: "stand" as const, s: info.object as StandPoint };
    if (id === "draw-handles" || id === "zone-handles") return { kind: "drawHandle" as const, h: info.object as Handle };
    if ((id?.startsWith("draw-") || id?.startsWith("zone-")) && (info.object as DrawingItem).at)
      return { kind: "drawing" as const, at: (info.object as DrawingItem).at!, o: (info.object as DrawingItem).o };
    return null;
  };

  /// The height of what is picked, for dragging things in the air; none on
  /// the ground.
  const pickedZ = (info: PickingInfo) => {
    const p = is3d ? picked(info) : null;
    if (p?.kind === "unit") return unitZ(p.u.group, p.u.unit);
    if (p?.kind === "waypoint" && selected) return waypointZ(selected, p.w.point, p.w.index);
    return p?.kind === "insert" ? handleZ(p.h) : null;
  };
  /// The height of the thing being dragged.
  const dragLevel = useRef<number | null>(null);
  /// In 3D: the position on the ground under the pointer (or at the height
  /// `level`), and nothing that a hill hides.
  const real = <T extends PickingInfo>(info: T, level: number | null = null): T => {
    if (!is3d) return info;
    const at = v3d.at(info.x, info.y, level);
    const next = { ...info, coordinate: at ?? undefined } as T;
    const p = picked(info);
    if (!p || dragRef.current || drawDragRef.current) return next;
    const [e, n] =
      p.kind === "unit"
        ? [p.u.unit.east, p.u.unit.north]
        : p.kind === "waypoint"
          ? [p.w.point.east, p.w.point.north]
          : p.kind === "stand"
            ? [p.s.stand.east, p.s.stand.north]
            : p.kind === "insert"
              ? p.h.position
              : [null, null];
    if (e == null || n == null) return next;
    const z = pickedZ(info) ?? groundAt(e, n);
    return v3d.hidden([e, n, z], info.x, info.y) ? { ...next, object: undefined, layer: null } : next;
  };

  /// Where to measure from or to: exactly at a unit or waypoint, if on one.
  const measurePoint = (info: PickingInfo): [number, number] => {
    const p = picked(info);
    if (p?.kind === "unit") return [p.u.unit.east, p.u.unit.north];
    if (p?.kind === "waypoint") return [p.w.point.east, p.w.point.north];
    return [info.coordinate![0], info.coordinate![1]];
  };

  const isSelectedDrawing = (at: api.DrawingAt) =>
    props.selectedDrawing?.layer === at.layer && props.selectedDrawing.index === at.index;

  const draggable = (info: PickingInfo) => {
    const p = picked(info);
    if (!p || props.drawTool || measuring) return false;
    if (p.kind === "drawHandle") return true;
    if (p.kind === "drawing") return isSelectedDrawing(p.at);
    if (p.kind === "unit") return !p.u.group.locked || parkedUnit(p.u.group, p.u.unit);
    if (p.kind === "stand") return false;
    if (p.kind === "waypoint") return p.w.index === 0 ? !selected?.locked : !p.w.point.linked;
    return true;
  };

  const tooltip = (raw: PickingInfo) => {
    const info = real(raw);
    if (dragRef.current || drawDragRef.current || props.drawTool || measuring) return null;
    if (info.layer?.id === "map-objects" && info.object) {
      const o = info.object as api.MapObject;
      return `${isBridge(o.type) ? "Bridge: " : ""}${o.type}\nMap object ${o.id} · ${o.life} hit points`;
    }
    if (is3d && info.layer?.id.startsWith("things-")) return thingText(info.layer.props, info.index);
    const p = picked(info);
    if (!p) return null;
    if (p.kind === "drawing") return `${p.o.name}\n${isSelectedDrawing(p.at) ? "Drag to move it" : isZone(p.at) ? "Trigger zone: click to select" : `${p.at.layer} layer: click to select`}`;
    if (p.kind === "drawHandle")
      return p.h.kind === "rotate" ? "Drag to turn (Shift: 15° steps)" : p.h.kind === "insert" ? "Drag to add a corner here" : null;
    if (p.kind === "unit") {
      const u = p.u.unit;
      const lock = parkedUnit(p.u.group, u)
        ? `\nOn parking spot ${u.parking_id ?? u.parking}: drag onto another free spot`
        : p.u.group.locked
          ? "\nStarts at an airfield, FARP or ship: change its start to move it"
          : p.u.group.units.length < 2
            ? ""
            : p.u.group.units.indexOf(u) === 0
              ? "\nDrag: move the group (Shift: with its route) · Ctrl+drag: only this unit"
              : "\nDrag: move this unit";
      return `${p.u.group.name}\n${u.name}: ${u.type}${lock}`;
    }
    if (p.kind === "stand") {
      const s = p.s.stand;
      const kind = s.shelter ? "shelter" : s.airplanes && s.helicopters ? "" : s.helicopters ? "helicopters only" : "aeroplanes only";
      const by = p.s.taken ? `\ntaken by ${p.s.taken.group.name}` : "";
      const why = !p.s.taken && parkingFor ? misfit(s, parkingFor, 0, sizes) : null;
      const unfit = why ? `\n${why[0].toUpperCase()}${why.slice(1)}` : "";
      const pick = props.parkingPick && !p.s.taken ? "\nClick to park the group here" : "";
      return `Parking ${s.name}, ${p.s.airbase.name}\n${Math.round(s.length)} x ${Math.round(s.width)} m${kind ? `, ${kind}` : ""}${by}${unfit}${why ? "" : pick}`;
    }
    if (p.kind === "waypoint") {
      const w = p.w.point;
      const alt = w.alt != null ? `, ${Math.round(w.alt)} m` : "";
      const lock = w.linked ? w.airbase != null ? "\nAt an airfield: choose another one in the properties" : "\nAt a FARP or ship: cannot be moved yet" : "";
      const hint = p.w.index > 0 && !w.linked ? "\nDelete key removes the selected waypoint" : "";
      return `Waypoint ${p.w.index}${w.name ? ` "${w.name}"` : ""}: ${w.type ?? ""}${alt}${lock}${hint}`;
    }
    return "Drag to add a waypoint here";
  };

  const finish = (d: Drag) => {
    const [de, dn] = d.offset;
    const done = () => setDrag(null);
    if (d.kind === "group") {
      if (de === 0 && dn === 0) return done();
      edits.moveGroup(d.file, de, dn, d.wholeRoute).finally(done);
    } else if (d.kind === "unit" && d.free) {
      const u = mission?.groups.find((x) => x.file === d.file)?.units[d.unit];
      if (!u || (de === 0 && dn === 0)) return done();
      edits.moveUnit(d.file, d.unit, u.east + de, u.north + dn).finally(done);
    } else if (d.kind === "unit") {
      const g = mission?.groups.find((x) => x.file === d.file);
      const u = g?.units[d.unit];
      const airbase = airfields.find((a) => a.id === g?.airbase);
      if (!g || !u || !airbase || (de === 0 && dn === 0)) return done();
      const hit = standAt([airbase], u.east + de, u.north + dn, 12 / 2 ** zoom);
      if (!hit) {
        props.onError(`Drop ${u.name} on a parking spot of ${airbase.name}`);
        return done();
      }
      const result = moveUnit(g, airbase, d.unit, hit.stand, mission?.groups ?? [], sizes);
      if (typeof result === "string") {
        props.onError(result);
        return done();
      }
      edits.park(g.file, airbase.id, result).finally(done);
    } else if (d.kind === "waypoint") {
      if (de === 0 && dn === 0) return done();
      const g = mission?.groups.find((x) => x.file === d.file);
      const p = g?.route[d.index];
      if (!p) return done();
      if (d.index === 0) edits.moveGroup(d.file, de, dn, false).finally(done);
      else edits.moveWaypoint(d.file, d.index, p.east + de, p.north + dn).finally(done);
    } else {
      const [east, north] = add(d.position, d.offset);
      edits.insertWaypoint(d.file, d.index, east, north).finally(done);
      props.onSelectWaypoint({ file: d.file, index: d.index });
    }
  };

  return (
    <div className="map-view" ref={host}>
    <DeckGL
      // Another drawing context: nothing of the other view stays.
      key={is3d ? "3d" : "2d"}
      views={v3d.view ?? VIEW}
      viewState={viewState}
      controller={!is3d && { dragPan: !hoverDraggable && !drag && !drawDrag && !(props.drawTool && DRAG_TOOLS.includes(props.drawTool)), doubleClickZoom: false, scrollZoom: !props.ghost }}
      onViewStateChange={({ viewState: v }) => onViewState(v as ViewState)}
      layers={layers}
      getTooltip={tooltip}
      getCursor={({ isDragging }) =>
        props.drawTool || measuring ? "crosshair" : drag || drawDrag ? "grabbing" : hoverDraggable ? "grab" : isDragging ? "grabbing" : props.parkingPick || props.mapPick || props.placing || props.losPick || standPick ? "crosshair" : "default"
      }
      onHover={(raw) => {
        const info = real(raw);
        setHoverDraggable(draggable(info));
        if (props.ghost || props.drawTool) setPointer(info.coordinate ? [info.coordinate[0], info.coordinate[1]] : null);
        if (measure && !measure.done && info.coordinate) setMeasure({ ...measure, to: [info.coordinate[0], info.coordinate[1]] });
        props.onHover(info.coordinate ? [info.coordinate[0], info.coordinate[1]] : null);
      }}
      onClick={(raw, event) => {
        if ((event as { rightButton?: boolean }).rightButton) return;
        const info = real(raw);
        if (standPick) {
          setStandPick(false);
          if (info.coordinate) props.onStand(info.coordinate[0], info.coordinate[1], settings3d.eye);
          return;
        }
        if (measuring) {
          if (!info.coordinate) return;
          const at = measurePoint(info);
          return setMeasure(measure && !measure.done ? { ...measure, to: at, done: true } : { from: at, to: at, done: false });
        }
        if (props.drawTool) {
          if (!info.coordinate || DRAG_TOOLS.includes(props.drawTool)) return;
          const at: Point = [info.coordinate[0], info.coordinate[1]];
          if (!POINT_TOOLS.includes(props.drawTool)) return finishDraft([at]);
          const pts = draftRef.current;
          const near = (q: Point | undefined) => q && Math.hypot(q[0] - at[0], q[1] - at[1]) * 2 ** zoom < 7;
          // Again on the last corner (a double-click) or the first one: done.
          if (near(pts[pts.length - 1]) || (pts.length > 2 && near(pts[0]))) {
            if (pts.length > (props.drawTool === "polygon" ? 2 : 1)) finishDraft(pts);
            return;
          }
          if (pts.length + 1 === props.drawCorners) return finishDraft([...pts, at]);
          return updateDraft([...pts, at]);
        }
        const p = picked(info);
        if (props.mapPick) {
          const at = p?.kind === "unit" ? { group: p.u.group, unit: p.u.unit } : null;
          if (info.coordinate) props.onMapPick(info.coordinate[0], info.coordinate[1], at);
          return;
        }
        const ctrl = (event.srcEvent as PointerEvent | undefined)?.ctrlKey;
        if (!p && ctrl && selected && info.coordinate) {
          // Ctrl+click: add a waypoint at the end of the selected group's route.
          const index = selected.route.length;
          if (index === 0) return props.onError(`${selected.name} has no route`);
          edits.insertWaypoint(selected.file, index, info.coordinate[0], info.coordinate[1]);
          props.onSelectWaypoint({ file: selected.file, index });
          return;
        }
        if (p?.kind === "waypoint" && selected) {
          props.onSelectWaypoint({ file: selected.file, index: p.w.index });
          return;
        }
        if (p?.kind === "insert") return;
        if (p?.kind === "drawHandle") {
          if (props.selectedDrawing && p.h.kind === "vertex") props.onSelectDrawing(props.selectedDrawing, p.h.index);
          return;
        }
        if ((props.drawingsActive || props.zonesActive) && !props.losPick && !props.placing && !props.parkingPick && p?.kind !== "unit") {
          return props.onSelectDrawing(p?.kind === "drawing" ? p.at : null, null);
        }
        if (props.losPick && info.coordinate) return props.onLosPick(info.coordinate[0], info.coordinate[1]);
        if (props.placing) {
          const air = props.placing === "plane" || props.placing === "helicopter";
          if (air && p?.kind === "stand") {
            if (p.s.taken) return props.onError(`Parking spot ${p.s.stand.name} is taken by ${p.s.taken.group.name}`);
            props.onPlace(p.s.stand.east, p.s.stand.north, { airbase: p.s.airbase, stand: p.s.stand });
          } else if (info.coordinate) {
            props.onPlace(info.coordinate[0], info.coordinate[1], null);
          }
          return;
        }
        if (props.parkingPick) {
          if (p?.kind !== "stand" || !selected) return;
          const result = groupStands(selected, p.s.airbase, p.s.stand, mission?.groups ?? [], sizes);
          if (typeof result === "string") return props.onError(result);
          edits.park(selected.file, p.s.airbase.id, result).finally(props.onParkingPicked);
          return;
        }
        if (p?.kind === "stand") {
          if (p.s.taken) {
            props.onSelectWaypoint(null);
            props.onSelect(p.s.taken.group.file);
          }
          return;
        }
        props.onSelectWaypoint(null);
        props.onSelect(p?.kind === "unit" ? p.u.group.file : null);
        if (p?.kind === "unit") props.onSelectUnit(p.u.group.file, p.u.group.units.indexOf(p.u.unit));
      }}
      onDragStart={(raw, event) => {
        const src = event.srcEvent as PointerEvent | undefined;
        if (is3d && src && src.button !== 0 && !(src.buttons & 1)) return;
        dragLevel.current = pickedZ(real(raw));
        const info = real(raw, dragLevel.current);
        if (props.drawTool) {
          if (info.coordinate && DRAG_TOOLS.includes(props.drawTool)) {
            const at: Point = [info.coordinate[0], info.coordinate[1]];
            updateDraft([at, at]);
          }
          return;
        }
        const p = picked(info);
        if (!p || !info.coordinate || measuring || props.mapPick) return;
        const start: [number, number] = [info.coordinate[0], info.coordinate[1]];
        if (p.kind === "drawHandle" || p.kind === "drawing") {
          const at = props.selectedDrawing;
          if (!at || !selectedItem || (p.kind === "drawing" && !isSelectedDrawing(p.at))) return;
          const handle = p.kind === "drawHandle" ? p.h : null;
          const d = { at, o: selectedItem, handle, from: start, to: start, snap: false };
          drawDragRef.current = d;
          setDrawDrag(d);
          return;
        }
        let d: Drag;
        if (p.kind === "unit") {
          props.onSelect(p.u.group.file);
          props.onSelectUnit(p.u.group.file, p.u.group.units.indexOf(p.u.unit));
          if (parkedUnit(p.u.group, p.u.unit)) {
            const unit = p.u.group.units.indexOf(p.u.unit);
            d = { kind: "unit", file: p.u.group.file, start, offset: [0, 0], unit };
            dragRef.current = d;
            setDrag(d);
            return;
          }
          if (p.u.group.locked) return props.onError(`${p.u.group.name}: ${p.u.group.locked}`);
          // As in the DCS editor: the first unit moves the group (Ctrl: only
          // itself), any other unit only itself.
          const src = event.srcEvent as PointerEvent | undefined;
          const unit = p.u.group.units.indexOf(p.u.unit);
          if (unit > 0 || (src?.ctrlKey && p.u.group.units.length > 1)) {
            d = { kind: "unit", file: p.u.group.file, start, offset: [0, 0], unit, free: true };
            dragRef.current = d;
            setDrag(d);
            return;
          }
          const shift = !!src?.shiftKey;
          d = { kind: "group", file: p.u.group.file, start, offset: [0, 0], wholeRoute: shift };
        } else if (!selected) {
          return;
        } else if (p.kind === "waypoint") {
          props.onSelectWaypoint({ file: selected.file, index: p.w.index });
          if (!draggable(info)) {
            return props.onError(
              p.w.index === 0 ? `${selected.name}: ${selected.locked}` : `Waypoint ${p.w.index} is at an airfield, FARP or ship: cannot be moved yet`,
            );
          }
          d = { kind: "waypoint", file: selected.file, start, offset: [0, 0], index: p.w.index };
        } else if (p.kind === "insert") {
          d = { kind: "insert", file: selected.file, start, offset: [0, 0], index: p.h.index, position: p.h.position };
        } else {
          return;
        }
        dragRef.current = d;
        setDrag(d);
      }}
      onDrag={(raw, event) => {
        const info = real(raw, dragLevel.current);
        if (props.drawTool && draftRef.current.length > 1 && info.coordinate) {
          const at: Point = [info.coordinate[0], info.coordinate[1]];
          const pts = draftRef.current;
          if (props.drawTool === "freehand") {
            // A corner each 8 pixels; the last one follows the pointer.
            const q = pts[pts.length - 2];
            const far = Math.hypot(q[0] - at[0], q[1] - at[1]) * 2 ** zoom > 8;
            updateDraft(far ? [...pts, at] : [...pts.slice(0, -1), at]);
          } else if (DRAG_TOOLS.includes(props.drawTool)) updateDraft([pts[0], at]);
          return;
        }
        if (drawDragRef.current && info.coordinate) {
          const snap = !!(event.srcEvent as PointerEvent | undefined)?.shiftKey;
          const d = { ...drawDragRef.current, to: [info.coordinate[0], info.coordinate[1]] as Point, snap };
          drawDragRef.current = d;
          setDrawDrag(d);
          return;
        }
        const d = dragRef.current;
        if (!d || !info.coordinate) return;
        const next = { ...d, offset: [info.coordinate[0] - d.start[0], info.coordinate[1] - d.start[1]] as [number, number] };
        dragRef.current = next;
        setDrag(next);
      }}
      onDragEnd={() => {
        if (props.drawTool) {
          if (DRAG_TOOLS.includes(props.drawTool) && draftRef.current.length > 1) finishDraft(draftRef.current);
          return;
        }
        const dd = drawDragRef.current;
        drawDragRef.current = null;
        if (dd) {
          if (dd.handle?.kind === "vertex" || dd.handle?.kind === "insert") props.onSelectDrawing(dd.at, dd.handle.index);
          props
            .onEditDrawing(dd.at, dragged(dd.o, dd.handle, dd.from, dd.to, dd.snap))
            .finally(() => setDrawDrag(null));
          return;
        }
        const d = dragRef.current;
        dragRef.current = null;
        if (d) finish(d);
      }}
      style={{ background: is3d ? `rgb(${SKY.join()})` : "#d8dde3" }}
    />
    {is3d && (
      <View3dPanel
        settings={settings3d}
        onChange={setSettings3d}
        view={v3d}
        camera={viewState}
        onViewState={onViewState}
        picking={standPick}
        onPick={() => setStandPick((x) => !x)}
        forest={props.showForest}
        unit={selected?.units[selectedUnitIndex] ?? null}
        onFace={(heading) => selected && edits.turnUnit(selected.file, selectedUnitIndex, heading)}
      />
    )}
    </div>
  );
}

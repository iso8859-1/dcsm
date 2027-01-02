import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ask, open, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { homeDir, join } from "@tauri-apps/api/path";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import * as api from "./api";
import type { DocState, EditResult, GitStatus, Group, Height, Mission, TerrainInfo } from "./api";
import { GitPanel, STATUS_LABELS } from "./GitPanel";
import { ExportsMenu } from "./ExportsMenu";
import { NewMissionDialog } from "./NewMissionDialog";
import { ScriptsPanel } from "./ScriptsPanel";
import { SettingsPanel } from "./SettingsPanel";
import { TriggersPanel } from "./TriggersPanel";
import { TemplatesPanel, type TemplatePlacing } from "./TemplatesPanel";
import { LosPanel } from "./LosPanel";
import * as los from "./los";
import { ThreatPanel } from "./ThreatPanel";
import { loadThreats, saveThreats, type ThreatSettings } from "./threats";
import { PropertiesPanel, type Units } from "./PropertiesPanel";
import { RadioPanel } from "./RadioPanel";
import { LoadoutPanel, forgetLoadouts } from "./LoadoutPanel";
import { addedUnitStands, copyStands, isAircraft, misfit, toParam, unitStands } from "./parking";
import { DCS_FOLDER } from "./drawingFiles";
import { DrawingProperties, DrawingsPanel } from "./DrawingsPanel";
import { ZONES, ZONE_LOOK, isZone, newZone, zoneDrawing, zoneLayer, zoneValues } from "./zones";
import { ZoneProperties, ZonesPanel, type ZoneTool } from "./ZonesPanel";
import { DEFAULT_LOOK, extent, look, primitiveOf, withoutVertex, type Tool, type Values } from "./drawings";
import { NewGroupForm, type NewGroupSpec } from "./NewGroupForm";
import { MapView, SIDE_COLORS, type MapEdits, type ViewState, type WaypointRef } from "./MapView";

const LAST_PATH = "dcsm.lastPath";
const LOS_COLORS = "dcsm.losColors";
const LOS_FOREST = "dcsm.losForest";
const MCP_ON = "dcsm.mcp";
const LAST_THEATRE = "dcsm.lastTheatre";
/// The folder the last new mission was made in.
const NEW_FOLDER = "dcsm.newFolder";
const SIDEBAR_WIDTH = "dcsm.sidebarWidth";
const SIDEBAR_DEFAULT = 300;
const SIDEBAR_MIN = 160;
const PROPS_WIDTH = "dcsm.propsWidth";
const PROPS_DEFAULT = 270;
const PROPS_MIN = 200;

/// Current width of the group list, for fitting the map view.
let sidebarWidth = Number(localStorage.getItem(SIDEBAR_WIDTH)) || SIDEBAR_DEFAULT;

/// A view showing `[west, south, east, north]`.
function fit([w, s, e, n]: number[], margin = 1.15): ViewState {
  const width = Math.max(window.innerWidth - sidebarWidth, 200);
  const height = Math.max(window.innerHeight - 60, 200);
  const span = Math.max(e - w, 1) * margin;
  const spanN = Math.max(n - s, 1) * margin;
  return {
    target: [(w + e) / 2, (s + n) / 2, 0],
    zoom: Math.log2(Math.min(width / span, height / spanN)),
  };
}

function bounds(points: [number, number][]): number[] | null {
  if (points.length === 0) return null;
  const es = points.map((p) => p[0]);
  const ns = points.map((p) => p[1]);
  return [Math.min(...es), Math.min(...ns), Math.max(...es), Math.max(...ns)];
}

const CATEGORY_LABELS: Record<string, string> = {
  plane: "Planes",
  helicopter: "Helicopters",
  vehicle: "Ground",
  ship: "Ships",
  static: "Statics",
};

/// A bar beside a panel: drag to resize the panel, double-click for its
/// default width. `side` is where the panel is: dragging towards the map
/// makes it wider.
function Splitter(props: {
  side: "left" | "right";
  width: number;
  min: number;
  defaultWidth: number;
  onResize: (w: number) => void;
  onDone: (w: number) => void;
}) {
  const clamp = (w: number) => Math.round(Math.min(Math.max(w, props.min), window.innerWidth * 0.6));
  const sign = props.side === "left" ? 1 : -1;
  return (
    <div
      className={`splitter ${props.side}`}
      role="separator"
      aria-orientation="vertical"
      title="Drag to resize; double-click to reset"
      onPointerDown={(e) => {
        e.preventDefault();
        const bar = e.currentTarget;
        bar.setPointerCapture(e.pointerId);
        const startX = e.clientX;
        const startW = props.width;
        let last = startW;
        const move = (ev: PointerEvent) => {
          last = clamp(startW + sign * (ev.clientX - startX));
          props.onResize(last);
        };
        const up = () => {
          bar.removeEventListener("pointermove", move);
          bar.removeEventListener("pointerup", up);
          bar.classList.remove("active");
          props.onDone(last);
        };
        bar.classList.add("active");
        bar.addEventListener("pointermove", move);
        bar.addEventListener("pointerup", up);
      }}
      onDoubleClick={() => {
        props.onResize(props.defaultWidth);
        props.onDone(props.defaultWidth);
      }}
    />
  );
}

export function App() {
  const [theatres, setTheatres] = useState<string[]>([]);
  const [theatre, setTheatre] = useState(localStorage.getItem(LAST_THEATRE) ?? "Caucasus");
  const [mission, setMission] = useState<Mission | null>(null);
  const [terrain, setTerrain] = useState<TerrainInfo | null>(null);
  const [sidebar, setSidebar] = useState(sidebarWidth);
  const [tab, setTab] = useState<"groups" | "mission" | "triggers" | "templates" | "drawings" | "zones" | "scripts" | "changes">("groups");
  // Choosing parking on the map for the selected group.
  const [parkingPick, setParkingPick] = useState(false);
  // Choosing a target on the map for the selected waypoint.
  const [mapPick, setMapPick] = useState<api.MapPick | null>(null);
  // Placing a new group: the next click on the map.
  const [placing, setPlacing] = useState<NewGroupSpec | null>(null);
  // The template being placed with a click on the map.
  const [templatePlacing, setTemplatePlacing] = useState<TemplatePlacing | null>(null);
  // Its turn, degrees clockwise (the mouse wheel on the map).
  const [templateTurn, setTemplateTurn] = useState(0);
  const [countries, setCountries] = useState<api.CountryView[]>([]);
  // Map layers, remembered.
  const [showRoads, setShowRoads] = useState(() => localStorage.getItem("dcsm.roads") !== "0");
  const [showObjects, setShowObjects] = useState(() => localStorage.getItem("dcsm.objects") !== "0");
  const [showForest, setShowForest] = useState(() => localStorage.getItem("dcsm.forest") !== "0");
  const [showTowns, setShowTowns] = useState(() => localStorage.getItem("dcsm.towns") !== "0");
  // A message in the footer for a while, e.g. after a build.
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => {
    if (!notice) return;
    const t = setTimeout(() => setNotice(null), 12000);
    return () => clearTimeout(t);
  }, [notice]);
  const [propsWidth, setPropsWidth] = useState(Number(localStorage.getItem(PROPS_WIDTH)) || PROPS_DEFAULT);
  const [units, setUnits] = useState<Units>((localStorage.getItem("dcsm.units") as Units) ?? "metric");
  const [git, setGit] = useState<GitStatus | null>(null);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  // The selected unit of the selected group (its first unless chosen).
  const [unitChoice, setUnitChoice] = useState<{ file: string; index: number } | null>(null);
  const selectedUnit = unitChoice && unitChoice.file === selectedFile ? unitChoice.index : 0;
  const selectUnit = useCallback((file: string, index: number) => setUnitChoice({ file, index }), []);
  const [selectedWaypoint, setSelectedWaypoint] = useState<WaypointRef | null>(null);
  const [doc, setDoc] = useState<DocState | null>(null);
  // Counts opened missions: the view is fitted when a mission opens, not on edits.
  const [opened, setOpened] = useState(0);
  const [filter, setFilter] = useState("");
  // The mod each unit type comes from, and the mod whose units to show.
  const [modules, setModules] = useState<Record<string, string>>({});
  const [moduleFilter, setModuleFilter] = useState<string | null>(null);
  useEffect(() => {
    api.unitModules().then(setModules, () => setModules({}));
  }, []);
  const [error, setError] = useState<string | null>(null);
  // What is loading: shown over the map until it is there.
  const [loadingMission, setLoadingMission] = useState<string | null>(null);
  const [loadingTerrain, setLoadingTerrain] = useState<string | null>(null);
  const [showContours, setShowContours] = useState(() => localStorage.getItem("dcsm.contours") === "1");
  // The 3D view, and where to look from in it.
  const [view3d, setView3d] = useState(false);
  const [stand, setStand] = useState<{ east: number; north: number; eye: number } | null>(null);
  // The map keeps its view itself (redrawing all of this for each step of a
  // drag is slow); a new `goTo` moves it, `viewNow` is where it is.
  const [goTo, setGoTo] = useState<ViewState>({ target: [0, 0, 0], zoom: -12 });
  const viewNow = useRef(goTo);
  const setViewState = useCallback((v: ViewState | ((now: ViewState) => ViewState)) => {
    viewNow.current = typeof v === "function" ? v(viewNow.current) : v;
    setGoTo(viewNow.current);
  }, []);
  const onViewState = useCallback((v: ViewState) => {
    viewNow.current = v;
  }, []);
  const [cursor, setCursor] = useState<[number, number] | null>(null);
  const [height, setHeight] = useState<Height | null>(null);

  useEffect(() => {
    api.maps(localStorage.getItem(DCS_FOLDER)).then(setTheatres, (e) => setError(String(e)));
    const last = localStorage.getItem(LAST_PATH);
    if (last) load(last);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Terrain of the current map; fit the view to the mission, or to the map.
  useEffect(() => {
    let cancelled = false;
    setLoadingTerrain(theatre);
    api.terrainInfo(theatre).then(
      (t) => {
        if (cancelled) return;
        setLoadingTerrain(null);
        setTerrain(t);
        const groups = missionRef.current?.theatre === theatre ? missionRef.current.groups : [];
        const b =
          bounds(groups.flatMap((g) => g.units.map((u) => [u.east, u.north] as [number, number]))) ??
          bounds(t.grids.flatMap((g) => [[g.west, g.south], [g.east, g.north]] as [number, number][]));
        if (b) setViewState(fit(b, groups.length > 0 ? 1.4 : 1.05));
      },
      (e) => {
        if (cancelled) return;
        setLoadingTerrain(null);
        setError(String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [theatre, opened]);

  // The map's files in the DCS install: whether they are read, or changed.
  const [mapState, setMapState] = useState<api.MapState | null>(null);
  const [mapVersion, setMapVersion] = useState(0);
  const [reading, setReading] = useState<api.MapRead | null>(null);
  // Maps not to offer again until the next start.
  const [notNow, setNotNow] = useState<string[]>([]);
  useEffect(() => {
    let cancelled = false;
    setMapState(null);
    api.mapStatus(theatre, localStorage.getItem(DCS_FOLDER)).then(
      (s) => !cancelled && setMapState(s.state),
      () => {}, // then it is not offered
    );
    return () => {
      cancelled = true;
    };
  }, [theatre, mapVersion]);
  const theatreRef = useRef(theatre);
  theatreRef.current = theatre;
  // A map being read, by the button or by an LLM.
  useEffect(() => {
    const unlisten = listen<api.MapRead>("read-map", async ({ payload: r }) => {
      if (r.running) return setReading(r);
      if (r.error) setError(`Reading ${r.theatre}: ${r.error}`);
      else if (r.problems.length) setError(`${r.theatre}: not everything could be read. ${r.problems.join("; ")}`);
      else setNotice(`${r.theatre} was read from DCS`);
      // Also after an error: some of it may be new.
      if (theatreRef.current === r.theatre) {
        await api.terrainInfo(r.theatre).then(
          (t) => theatreRef.current === r.theatre && setTerrain(t),
          (e) => setError(String(e)),
        );
      }
      setMapVersion((v) => v + 1);
      setReading(null);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, []);
  /// Exports were imported: maps, airfields and unit types may be new.
  const onImported = useCallback(() => {
    forgetLoadouts();
    const at = theatreRef.current;
    api.terrainInfo(at).then(
      (t) => theatreRef.current === at && setTerrain(t),
      (e) => setError(String(e)),
    );
    api.unitModules().then(setModules, () => {});
    api.maps(localStorage.getItem(DCS_FOLDER)).then(setTheatres, () => {});
    setMapVersion((v) => v + 1);
  }, []);
  const readMap = useCallback(async () => {
    let dcs = localStorage.getItem(DCS_FOLDER);
    if (mapState === "no_dcs") {
      const picked = await open({ directory: true, title: "The DCS World folder (with Mods\\terrains in it)" });
      if (typeof picked !== "string") return;
      dcs = picked;
    }
    try {
      await api.readMap(theatre, dcs);
      if (dcs) localStorage.setItem(DCS_FOLDER, dcs);
      setTheatres(await api.maps(dcs));
    } catch (e) {
      setError(`Reading ${theatre}: ${e}`);
    }
  }, [theatre, mapState]);

  const missionRef = useRef<Mission | null>(null);
  missionRef.current = mission;
  const dirtyRef = useRef(false);
  dirtyRef.current = !!doc?.dirty;

  /// Asks before unsaved changes are lost; true to go on.
  const discardChanges = useCallback(async () => {
    if (!dirtyRef.current) return true;
    return ask("The mission has unsaved changes. Discard them?", {
      title: "Unsaved changes",
      kind: "warning",
      okLabel: "Discard",
      cancelLabel: "Cancel",
    });
  }, []);

  // Window title: mission file name, its folder, and a * for unsaved changes.
  useEffect(() => {
    let title = "dcsm editor";
    if (doc) {
      const parts = doc.path.split(/[\\/]/);
      const name = parts.pop() ?? doc.path;
      const folder = parts.join(doc.path.includes("\\") ? "\\" : "/");
      title = `${doc.dirty ? "* " : ""}${name} \u2013 ${folder} \u2013 dcsm editor`;
    }
    getCurrentWindow().setTitle(title).catch((e) => setError(String(e)));
  }, [doc]);

  // Ask before closing the window with unsaved changes.
  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested(async (event) => {
      if (!(await discardChanges())) event.preventDefault();
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, [discardChanges]);

  // The editor's MCP server: LLM clients edit the open mission through it.
  // It runs unless switched off, also the next time the editor starts.
  const [mcp, setMcp] = useState<{ url: string | null } | { error: string } | null>(null);
  const switchMcp = useCallback((on: boolean) => {
    localStorage.setItem(MCP_ON, on ? "1" : "0");
    api.setMcp(on).then(
      (url) => setMcp({ url }),
      (e) => setMcp({ error: String(e) }),
    );
  }, []);
  useEffect(() => switchMcp(localStorage.getItem(MCP_ON) !== "0"), [switchMcp]);
  // After an LLM's edit: the mission as it is now. Another mission it
  // opened replaces this one, as if opened here.
  useEffect(() => {
    const unlisten = listen<string>("mcp-edit", async (event) => {
      try {
        const m = await api.currentMission();
        if (!m) return;
        const other = m.state.path !== missionRef.current?.state.path;
        setMission(m);
        setDoc(m.state);
        setNotice(`LLM: ${event.payload.replace(/_/g, " ")}${m.state.undo ? ` (Ctrl+Z: undo ${m.state.undo})` : ""}`);
        if (other) {
          setSelectedFile(null);
          setSelectedWaypoint(null);
          setOpened((n) => n + 1);
          setTheatre(m.theatre);
          localStorage.setItem(LAST_PATH, m.state.path);
          localStorage.setItem(LAST_THEATRE, m.theatre);
        } else {
          // A group the LLM deleted is no longer selected.
          const files = new Set(m.groups.map((g) => g.file));
          setSelectedFile((f) => (f && !files.has(f) ? null : f));
          setSelectedWaypoint((w) => (w && !files.has(w.file) ? null : w));
        }
      } catch (e) {
        setError(String(e));
      }
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  /// Shows a mission that was just opened or made.
  const show = useCallback((m: Mission) => {
    setMission(m);
    setDoc(m.state);
    setSelectedFile(null);
    setSelectedWaypoint(null);
    setError(null);
    setOpened((n) => n + 1);
    setTheatre(m.theatre);
    localStorage.setItem(LAST_PATH, m.state.path);
    localStorage.setItem(LAST_THEATRE, m.theatre);
  }, []);
  const load = useCallback(async (path: string) => {
    setLoadingMission(path.split(/[\\/]/).filter(Boolean).pop() ?? path);
    setImportUndo(null);
    setPendingImport(null);
    try {
      show(await api.openMission(path));
    } catch (e) {
      setError(`${path}: ${e}`);
    } finally {
      setLoadingMission(null);
    }
  }, [show]);

  const [newMission, setNewMission] = useState(false);
  const createMission = async (name: string, folder: string, map: string) => {
    if (!(await discardChanges())) return "The open mission has unsaved changes.";
    try {
      const m = await api.newMission(name, folder, map);
      setImportUndo(null);
      setPendingImport(null);
      show(m);
      localStorage.setItem(NEW_FOLDER, folder);
      setNotice(`Created ${m.state.path}`);
      return null;
    } catch (e) {
      return String(e);
    }
  };

  const openRepo = async () => {
    if (!(await discardChanges())) return;
    const path = await open({ directory: true, title: "Open a mission repository" });
    if (typeof path === "string") load(path);
  };
  const openMiz = async () => {
    if (!(await discardChanges())) return;
    const path = await open({ filters: [{ name: "DCS mission", extensions: ["miz"] }], title: "Open a .miz" });
    if (typeof path === "string") load(path);
  };

  /// Reads the git status of the open repository (none for a .miz).
  const refreshGit = useCallback(() => {
    api.gitStatus().then(setGit, () => setGit(null));
  }, []);
  useEffect(() => {
    if (doc && !doc.from_miz) refreshGit();
    else setGit(null);
    // When the path changes (open, save as), not on every edit.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc?.path, doc?.from_miz]);
  // Countries new groups can use (a country's first group adds it to the mission).
  useEffect(() => {
    if (!doc) return setCountries([]);
    api.missionCountries().then(setCountries, (e) => setError(String(e)));
  }, [doc?.path, doc?.undo, doc?.redo, mapVersion]);
  // Commits from a terminal or another tool show up when the window is used again.
  useEffect(() => {
    const onFocus = () => {
      if (docRef.current && !docRef.current.from_miz) refreshGit();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshGit]);
  const docRef = useRef<DocState | null>(null);
  docRef.current = doc;

  const gitInit = useCallback(() => {
    api.gitInit().then(setGit, (e) => setError(String(e)));
  }, []);
  const gitCommit = useCallback(async (message: string) => {
    try {
      const [edit, status] = await api.gitCommit(message);
      setDoc(edit.state);
      setGit(status);
      setError(null);
      return true;
    } catch (e) {
      setError(String(e));
      refreshGit();
      return false;
    }
  }, [refreshGit]);
  const gitChanges = useMemo(() => new Map((git?.changes ?? []).map((c) => [c.path, c.status])), [git]);

  /// Puts the changed groups of an edit into the mission.
  const applyEdit = useCallback((r: EditResult) => {
    setDoc(r.state);
    if (r.groups.length === 0 && r.removed.length === 0) return;
    const changed = new Map(r.groups.map((g) => [g.file, g]));
    const removed = new Set(r.removed);
    setMission((m) => {
      if (!m) return m;
      const known = new Set(m.groups.map((g) => g.file));
      const groups = m.groups.filter((g) => !removed.has(g.file)).map((g) => changed.get(g.file) ?? g);
      groups.push(...r.groups.filter((g) => !known.has(g.file)));
      return { ...m, groups };
    });
    // A renamed group lives in a new file: the selection follows it. A
    // deleted group (also an undone copy) is no longer selected.
    if (removed.size > 0 && r.groups.length === 1) {
      const to = r.groups[0].file;
      setSelectedFile((f) => (f && removed.has(f) ? to : f));
      setSelectedWaypoint((w) => (w && removed.has(w.file) ? { ...w, file: to } : w));
    } else if (removed.size > 0) {
      setSelectedFile((f) => (f && removed.has(f) ? null : f));
      setSelectedWaypoint((w) => (w && removed.has(w.file) ? null : w));
    }
  }, []);
  const run = useCallback(
    (edit: Promise<EditResult>) =>
      edit.then(
        (r) => {
          applyEdit(r);
          setError(null);
        },
        (e) => setError(String(e)),
      ),
    [applyEdit],
  );
  const moveGroup = useCallback(
    (file: string, east: number, north: number, wholeRoute: boolean) =>
      run(api.moveGroup(file, east, north, wholeRoute)),
    [run],
  );
  const edits = useMemo<MapEdits>(
    () => ({
      moveGroup,
      moveWaypoint: (file, index, east, north) => run(api.moveWaypoint(file, index, east, north)),
      insertWaypoint: (file, index, east, north) => run(api.insertWaypoint(file, index, east, north)),
      park: (file, airbase, stands) => run(api.setParking(file, airbase, stands.map(toParam))),
      moveUnit: (file, index, east, north) => run(api.moveUnit(file, index, east, north)),
      turnUnit: (file, index, heading) => run(api.setUnitProps(file, index, { heading })),
    }),
    [moveGroup, run],
  );
  useEffect(() => setParkingPick(false), [selectedFile]);

  /// Parking for a parked group's copy or new unit; null if not parked,
  /// undefined (after showing why) if there is no room.
  const parkingFor = useCallback(
    (g: Group, stands: (a: api.Airbase) => api.Stand[] | string): api.ParkingArg | null | undefined => {
      if (g.airbase == null || g.start === "TakeOff" || !isAircraft(g)) return null;
      const airbase = terrain?.airbases.find((a) => a.id === g.airbase && a.parking.length > 0);
      if (!airbase) {
        setError(`${g.name}: no parking spots known for its airfield (read the map with Read map)`);
        return undefined;
      }
      const r = stands(airbase);
      if (typeof r === "string") {
        setError(`${g.name}: ${r}`);
        return undefined;
      }
      return { airbase: airbase.id, stands: r.map(toParam) };
    },
    [terrain],
  );
  /// Places the new group being placed at a map click (or on a stand).
  const placeGroup = useCallback(
    (east: number, north: number, at: { airbase: api.Airbase; stand: api.Stand } | null) => {
      const spec = placing;
      if (!spec) return;
      let parking: { airbase: number; stand: api.StandParam } | null = null;
      if (at) {
        const probe = { category: spec.category, units: [{ type: spec.type.type }] } as unknown as Group;
        const why = misfit(at.stand, probe, 0, terrain?.aircraft ?? {});
        if (why) return setError(`Parking spot ${at.stand.name} is ${why}`);
        parking = { airbase: at.airbase.id, stand: toParam(at.stand) };
      }
      api.newGroup(spec.side, spec.country, spec.type.type, east, north, parking).then(
        (r) => {
          applyEdit(r);
          setError(null);
          setPlacing(null);
          const g = r.groups[r.groups.length - 1];
          if (g) {
            setSelectedFile(g.file);
            setSelectedWaypoint(null);
          }
        },
        (e) => setError(String(e)),
      );
    },
    [placing, terrain, applyEdit],
  );
  /// Places the template being placed with its origin at a map click.
  const placeTemplateAt = useCallback(
    (east: number, north: number) => {
      const t = templatePlacing;
      if (!t) return;
      api.placeTemplate(t.source, t.path, t.side, t.country, east, north, (templateTurn * Math.PI) / 180).then(
        (r) => {
          applyEdit(r);
          setError(null);
          setTemplatePlacing(null);
          const g = r.groups[r.groups.length - 1];
          if (g) {
            setSelectedFile(g.file);
            setSelectedWaypoint(null);
          }
        },
        (e) => setError(String(e)),
      );
    },
    [templatePlacing, templateTurn, applyEdit],
  );
  const groupActions = useMemo(() => {
    const groups = mission?.groups ?? [];
    const sizes = terrain?.aircraft ?? {};
    return {
      duplicate: (g: Group) => {
        const parking = parkingFor(g, (a) => copyStands(g, a, groups, sizes));
        if (parking === undefined) return;
        // Beside the original: 1 km for aircraft, 200 m on the ground.
        const offset = isAircraft(g) ? 1000 : 200;
        api.duplicateGroup(g.file, offset, -offset, parking).then(
          (r) => {
            applyEdit(r);
            setError(null);
            const copy = r.groups[r.groups.length - 1];
            if (copy) {
              setSelectedFile(copy.file);
              setSelectedWaypoint(null);
            }
          },
          (e) => setError(String(e)),
        );
      },
      remove: (g: Group) => run(api.deleteGroup(g.file)),
      addUnit: (g: Group, type?: string) => {
        const parking = parkingFor(g, (a) => addedUnitStands(g, a, groups, sizes));
        if (parking === undefined) return Promise.resolve();
        return run(api.addUnit(g.file, parking, type ?? null));
      },
      removeUnit: (g: Group, index: number) => run(api.removeUnit(g.file, index)),
      setType: (g: Group, index: number, type: string) => {
        // A parked flight must still fit its stands.
        const airbase = terrain?.airbases.find((a) => a.id === g.airbase && a.parking.length > 0);
        if (airbase && isAircraft(g)) {
          const stands = unitStands(g, airbase);
          if (typeof stands !== "string") {
            const changed = { ...g, units: g.units.map((u) => ({ ...u, type })) };
            for (let i = 0; i < stands.length; i++) {
              const why = misfit(stands[i], changed, i, sizes);
              if (why) return setError(`${g.name}: parking spot ${stands[i].name} is ${why}; move the flight first`);
            }
          }
        }
        run(api.setUnitType(g.file, index, type));
      },
    };
  }, [mission, terrain, parkingFor, applyEdit, run]);
  const selectedGroup = useMemo(
    () => mission?.groups.find((g) => g.file === selectedFile) ?? null,
    [mission, selectedFile],
  );

  // The loadout of the selected aircraft, over the map.
  const [loadoutOpen, setLoadoutOpen] = useState(false);
  // Its radio channels, in the same place.
  const [radioOpen, setRadioOpen] = useState(false);
  // Threat ranges around the units.
  const [threatsOpen, setThreatsOpen] = useState(false);
  const [threats, setThreats] = useState(loadThreats);
  const [threatCount, setThreatCount] = useState(0);
  const changeThreats = (p: Partial<ThreatSettings>) => {
    const next = { ...threats, ...p };
    setThreats(next);
    saveThreats(next);
  };

  // Line of sight: settings, the computed viewshed and its overlay image.
  const [losOpen, setLosOpen] = useState(false);
  const [losPick, setLosPick] = useState(false);
  const [losParams, setLosParams] = useState<los.LosParams | null>(null);
  const [viewshed, setViewshed] = useState<los.Viewshed | null>(null);
  const [losColors, setLosColors] = useState<los.Colors>(() =>
    localStorage.getItem(LOS_COLORS) === "blue-orange" ? "blue-orange" : "green-red",
  );
  useEffect(() => localStorage.setItem(LOS_COLORS, losColors), [losColors]);
  const losView = useMemo(() => viewshed && { params: viewshed.params, images: los.overlay(viewshed, losColors) }, [viewshed, losColors]);
  const [losBusy, setLosBusy] = useState(false);
  useEffect(() => {
    if (!losParams) return setViewshed(null);
    let live = true;
    setLosBusy(true);
    const t = setTimeout(() => {
      los.viewshed(theatre, losParams).then(
        (v) => {
          if (!live) return;
          setViewshed(v);
          setLosBusy(false);
          setError(null);
        },
        (e) => {
          if (!live) return;
          setLosBusy(false);
          setError(`Line of sight: ${e}`);
        },
      );
    }, 200);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [losParams, theatre]);
  const losAt = useCallback((east: number, north: number, eye?: number) => {
    setLosPick(false);
    setLosParams((p) => ({
      east,
      north,
      eye: eye ?? p?.eye ?? 10,
      target: p?.target ?? 2,
      radius: p?.radius ?? 30_000,
      curvature: p ? p.curvature : null,
      forest: p?.forest ?? localStorage.getItem(LOS_FOREST) === "1",
    }));
  }, []);
  const losUnit = selectedGroup ? selectedGroup.units[Math.min(selectedUnit, selectedGroup.units.length - 1)] : null;
  const losFromUnit = useCallback(async () => {
    if (!selectedGroup || !losUnit) return;
    const air = selectedGroup.category === "plane" || selectedGroup.category === "helicopter";
    let eye: number | undefined;
    if (air && losUnit.alt != null && losUnit.parking == null) {
      const ground = await api.terrainHeight(theatre, losUnit.east, losUnit.north).catch(() => null);
      eye = Math.max(2, Math.round(losUnit.alt - (ground?.height ?? 0)));
    }
    losAt(losUnit.east, losUnit.north, eye);
  }, [selectedGroup, losUnit, theatre, losAt]);
  const closeLos = () => {
    setLosOpen(false);
    setLosPick(false);
    setLosParams(null);
  };
  // Drawings: read again whenever the mission file changed (also by undo, an
  // import or an LLM).
  const [drawings, setDrawings] = useState<api.DrawingsView | null>(null);
  const [showDrawings, setShowDrawings] = useState(() => localStorage.getItem("dcsm.drawings") !== "0");
  const [drawingChoice, setDrawingChoice] = useState<{ at: api.DrawingAt; vertex: number | null; fresh?: boolean } | null>(null);
  const [drawTool, setDrawTool] = useState<Tool | null>(null);
  const [drawLayer, setDrawLayer] = useState("Author");
  const [drawLooks, setDrawLooks] = useState(DEFAULT_LOOK);
  const drawingsRef = useRef(drawings);
  drawingsRef.current = drawings;
  useEffect(() => {
    if (!doc) return setDrawings(null);
    const now = drawingsRef.current?.state;
    if (now && now.path === doc.path && now.mission === doc.mission) return;
    let live = true;
    api.missionDrawings().then(
      (d) => live && setDrawings(d),
      (e) => live && setError(`Drawings: ${e}`),
    );
    return () => {
      live = false;
    };
  }, [doc?.path, doc?.mission]);
  /// The selected drawing, where it is now: others may have moved it.
  const selectedDrawing = useMemo(() => {
    if (!drawingChoice || !drawings) return null;
    const { at } = drawingChoice;
    const layer = drawings.layers.find((l) => l.name === at.layer);
    let place = layer?.objects[at.index]?.name === at.name ? at : null;
    if (!place)
      for (const l of drawings.layers) {
        const index = l.objects.findIndex((o) => o.name === at.name);
        if (index >= 0) place = { layer: l.name, index, name: at.name };
      }
    if (!place) return null;
    const objects = drawings.layers.find((l) => l.name === place.layer)!.objects;
    return { at: place, o: objects[place.index], count: objects.length };
  }, [drawingChoice, drawings]);
  const selectDrawing = useCallback((at: api.DrawingAt | null, vertex: number | null) => {
    setDrawingChoice(at && { at, vertex });
    if (at) {
      setSelectedFile(null);
      setSelectedWaypoint(null);
    }
  }, []);
  // One selection at a time; and none of drawings on the other tabs.
  useEffect(() => {
    if (selectedFile) setDrawingChoice(null);
  }, [selectedFile]);
  useEffect(() => {
    if (tab !== "drawings") {
      setDrawingChoice(null);
      setDrawTool(null);
    }
  }, [tab]);
  const editDrawings = useCallback(async (label: string, ops: api.DrawingOp[]) => {
    try {
      const d = await api.editDrawings(label, ops);
      setDrawings(d);
      setDoc(d.state);
      setError(null);
      const [op, at] = [ops[0], d.touched[0]];
      if (at) {
        setDrawingChoice((c) => ({ at, vertex: op.op === "set" ? (c?.vertex ?? null) : null, fresh: op.op === "add" }));
        const o = d.layers.find((l) => l.name === at.layer)!.objects[at.index];
        // What is drawn next looks like this.
        if (op.op === "set") setDrawLooks((s) => ({ ...s, [o.primitiveType]: { ...s[o.primitiveType], ...look(o) } }));
      }
    } catch (e) {
      setError(String(e));
    }
  }, []);
  const drawLook = useMemo<Values>(() => (drawTool ? drawLooks[primitiveOf(drawTool)] : {}), [drawTool, drawLooks]);
  const pickTool = (t: Tool | null) => {
    if (t) {
      setPlacing(null);
      setTemplatePlacing(null);
      setParkingPick(false);
      setLosPick(false);
      setDrawingChoice(null);
      setSelectedFile(null);
      if (!showDrawings) setShowDrawings(true);
    }
    setDrawTool(t);
  };
  const showDrawing = (at: api.DrawingAt) => {
    selectDrawing(at, null);
    const o = drawings?.layers.find((l) => l.name === at.layer)?.objects[at.index];
    if (o) centreOn(o);
  };
  const centreOn = (o: api.Drawing) => {
    const { centre, size } = extent(o);
    // Zoomed in only if it would be tiny.
    const fits = Math.log2(Math.min(window.innerWidth, window.innerHeight) / 3 / Math.max(size, 1000));
    setViewState((v) => ({ target: [...centre, 0], zoom: Math.max(v.zoom, Math.min(fits, -5)) }));
  };

  // Trigger zones: read again like the drawings; those linked to units also
  // when groups change.
  const [zones, setZones] = useState<api.ZonesView | null>(null);
  const [zonesError, setZonesError] = useState<string | null>(null);
  const [showZones, setShowZones] = useState(() => localStorage.getItem("dcsm.zones") !== "0");
  const [zoneChoice, setZoneChoice] = useState<number | null>(null);
  const [zoneTool, setZoneTool] = useState<ZoneTool | null>(null);
  const linkedZones = zones?.zones.some((z) => z.link != null) ? mission?.groups : null;
  useEffect(() => {
    if (!doc) return setZones(null);
    let live = true;
    api.missionZones().then(
      (z) => {
        if (!live) return;
        setZones(z);
        setZonesError(null);
      },
      (e) => live && (setZones(null), setZonesError(String(e))),
    );
    return () => {
      live = false;
    };
  }, [doc?.path, doc?.mission, linkedZones]);
  const selectedZone = zones?.zones.find((z) => z.id === zoneChoice) ?? null;
  const zoneMap = useMemo(() => zones && zoneLayer(zones.zones, zones.state, zoneChoice), [zones, zoneChoice]);
  const zoneAt = useMemo<api.DrawingAt | null>(
    () => (selectedZone && zoneMap ? { layer: ZONES, index: zoneMap.order.indexOf(selectedZone), name: selectedZone.name } : null),
    [selectedZone, zoneMap],
  );
  const selectZone = (id: number | null) => {
    setZoneChoice(id);
    if (id == null) return;
    setSelectedFile(null);
    setSelectedWaypoint(null);
  };
  useEffect(() => {
    if (selectedFile) setZoneChoice(null);
  }, [selectedFile]);
  useEffect(() => {
    if (tab === "zones") return;
    setZoneChoice(null);
    setZoneTool(null);
  }, [tab]);
  const editZones = useCallback(async (label: string, ops: api.ZoneOp[]) => {
    try {
      const z = await api.editZones(label, ops);
      setZones(z);
      setDoc(z.state);
      setError(null);
      if (ops[0].op === "add") setZoneChoice(z.touched[0] ?? null);
    } catch (e) {
      setError(String(e));
    }
  }, []);
  const pickZoneTool = (t: ZoneTool | null) => {
    if (t) {
      setPlacing(null);
      setTemplatePlacing(null);
      setParkingPick(false);
      setLosPick(false);
      setZoneChoice(null);
      setSelectedFile(null);
      if (!showZones) setShowZones(true);
    }
    setZoneTool(t);
  };

  const deleteWaypoint = useCallback(() => {
    const w = selectedWaypoint;
    if (!w) return;
    run(api.deleteWaypoint(w.file, w.index));
    setSelectedWaypoint(null);
  }, [selectedWaypoint, run]);
  const undo = useCallback(() => run(api.undo()), [run]);
  const redo = useCallback(() => run(api.redo()), [run]);
  const save = useCallback(async () => {
    if (!missionRef.current) return;
    let to: string | null = null;
    if (doc?.from_miz) {
      const picked = await open({
        directory: true,
        title: "Save as a mission repository (choose a new or empty folder)",
      });
      if (typeof picked !== "string") return;
      to = picked;
    }
    await run(api.save(to));
    if (to) localStorage.setItem(LAST_PATH, to);
    else refreshGit();
  }, [doc, run, refreshGit]);

  // Where each repository's .miz is built to (local to this computer).
  // The .miz last built and when it was written: a later write means it was
  // saved in the DCS mission editor, and the changes can be imported.
  const builtKey = doc ? `dcsm.built.${doc.path}` : null;
  const [savedInDcs, setSavedInDcs] = useState<string | null>(null);
  // The last import can be taken back (until the next build or mission).
  const [importUndo, setImportUndo] = useState<string | null>(null);
  // An import waiting for a decision about uncommitted changes: the .miz.
  const [pendingImport, setPendingImport] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const remember = useCallback(
    async (path: string) => {
      if (!builtKey) return;
      const modified = await api.fileModified(path).catch(() => null);
      localStorage.setItem(builtKey, JSON.stringify({ path, modified }));
      setSavedInDcs(null);
    },
    [builtKey],
  );
  useEffect(() => {
    setSavedInDcs(null);
    if (!builtKey || doc?.from_miz) return;
    let live = true;
    const check = async () => {
      const raw = localStorage.getItem(builtKey);
      if (!raw) return;
      const built = JSON.parse(raw) as { path: string; modified: number | null };
      const now = await api.fileModified(built.path).catch(() => null);
      if (live && now != null && built.modified != null && now > built.modified + 1000) setSavedInDcs(built.path);
    };
    check();
    const timer = window.setInterval(check, 5000);
    window.addEventListener("focus", check);
    return () => {
      live = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", check);
    };
  }, [builtKey, doc?.from_miz]);

  const buildKey = doc ? `dcsm.build.${doc.path}` : null;
  const buildTarget = buildKey ? localStorage.getItem(buildKey) : null;
  // Build with scripts from the repository (per repository, this computer).
  const externalKey = doc ? `dcsm.externalScripts.${doc.path}` : null;
  const [externalScripts, setExternalScriptsState] = useState(false);
  useEffect(() => setExternalScriptsState(!!externalKey && localStorage.getItem(externalKey) === "1"), [externalKey]);
  const setExternalScripts = (on: boolean) => {
    setExternalScriptsState(on);
    if (externalKey) localStorage.setItem(externalKey, on ? "1" : "0");
  };
  /// Saves if needed and builds the .miz; asks for the file the first time
  /// (or when `choose`, e.g. Shift+click).
  const buildMiz = useCallback(
    async (choose: boolean) => {
      if (!doc || !buildKey) return;
      if (doc.from_miz) return setError("Save the mission as a repository first");
      let to = localStorage.getItem(buildKey);
      if (!to || choose) {
        const name = doc.path.split(/[\\/]/).pop() || "mission";
        const fallback = await join(await homeDir(), "Saved Games", "DCS", "Missions", `${name}.miz`);
        const picked = await saveDialog({
          title: "Build the .miz to",
          defaultPath: to ?? fallback,
          filters: [{ name: "DCS mission", extensions: ["miz"] }],
        });
        if (!picked) return;
        to = picked;
        localStorage.setItem(buildKey, to);
      }
      if (doc.dirty) await run(api.save(null));
      try {
        const r = await api.buildMiz(to, externalScripts);
        if (builtKey) localStorage.setItem(builtKey, JSON.stringify({ path: r.path, modified: r.modified }));
        setSavedInDcs(null);
        setImportUndo(null);
        setError(null);
        const how = externalScripts ? " (scripts run from the repository: restart the mission in DCS after editing)" : "";
        setNotice([`Built ${r.path}${how}`, ...r.warnings].join(" · "));
        refreshGit();
      } catch (e) {
        setError(String(e));
      }
    },
    [doc, buildKey, builtKey, run, refreshGit, externalScripts],
  );

  // The mission as it is after an import, undo or discard.
  const showReopened = useCallback((m: Mission) => {
    setMission(m);
    setDoc(m.state);
    const files = new Set(m.groups.map((g) => g.file));
    setSelectedFile((f) => (f && !files.has(f) ? null : f));
    setSelectedWaypoint((w) => (w && !files.has(w.file) ? null : w));
  }, []);
  // Uncommitted changes of the mission's own files (git), or unsaved edits.
  const MANAGED = ["dcsm.lua", "data/", "files/", "groups/", "scripts/", "templates/"];
  const uncommitted = !!doc?.dirty || (git?.changes ?? []).some((c) => MANAGED.some((m) => c.path.startsWith(m)));

  // Import a .miz saved in the DCS mission editor: the one built last, or
  // (choose) another. With uncommitted changes, `how` says what to do.
  const importMiz = useCallback(
    async (choose: boolean, how?: { path: string; mode: "import" | "discard" }) => {
      if (!doc || doc.from_miz) return;
      let path =
        how?.path ??
        savedInDcs ??
        (builtKey ? (JSON.parse(localStorage.getItem(builtKey) ?? "null")?.path as string | undefined) : undefined) ??
        buildTarget;
      if (!how && (!path || choose)) {
        const picked = await open({
          title: "Import a .miz saved in the DCS mission editor",
          defaultPath: path ?? undefined,
          filters: [{ name: "DCS mission", extensions: ["miz"] }],
        });
        if (typeof picked !== "string") return;
        path = picked;
      }
      if (!path) return;
      const name = path.split(/[\\/]/).pop();
      if (git && !git.repo) {
        const ok = await ask(
          `This mission is not under git: importing replaces its files with ${name}, and changes made here since that .miz was built are lost. Import anyway?`,
          { title: "Import .miz", kind: "warning" },
        );
        if (!ok) return;
      } else if (git?.repo && uncommitted && !how) {
        // Ask in the bar: commit first, import into them, or discard them.
        setPendingImport(path);
        return;
      }
      setPendingImport(null);
      setImporting(true);
      try {
        if (how?.mode === "discard") {
          const sure = await ask("Discard all changes of the mission that are not committed? This cannot be undone.", {
            title: "Discard changes",
            kind: "warning",
          });
          if (!sure) return;
          showReopened(await api.discardChanges());
        } else if (doc.dirty) {
          await api.save(null).then((r) => setDoc(r.state));
        }
        const r = await api.importMiz(path);
        if (r.mission) {
          showReopened(r.mission);
          if (r.conflicts.length) setError(r.message);
          else {
            setError(null);
            setNotice(r.message);
          }
        } else {
          setMission(null);
          setDoc(null);
          setError(r.message);
        }
        setImportUndo(r.can_undo ? name ?? path : null);
        await remember(path);
        refreshGit();
      } catch (e) {
        setError(String(e));
      } finally {
        setImporting(false);
      }
    },
    [doc, git, uncommitted, savedInDcs, builtKey, buildTarget, remember, refreshGit, showReopened],
  );
  const undoImportNow = useCallback(async () => {
    try {
      showReopened(await api.undoImport());
      setImportUndo(null);
      setError(null);
      setNotice("Import undone");
      refreshGit();
    } catch (e) {
      setError(String(e));
    }
  }, [refreshGit, showReopened]);

  // Measuring distances: not together with other uses of a click on the map.
  const [measuring, setMeasuring] = useState(false);
  const picking = !!(placing || templatePlacing || parkingPick || mapPick || losPick || drawTool || zoneTool);
  useEffect(() => {
    if (picking) setMeasuring(false);
  }, [picking]);
  // A pick is for one waypoint of one group.
  useEffect(() => setMapPick(null), [selectedFile, selectedWaypoint?.index]);
  const otherPick = !!(placing || templatePlacing || parkingPick || losPick || drawTool || zoneTool);
  useEffect(() => {
    if (otherPick) setMapPick(null);
  }, [otherPick]);
  const toggleMeasuring = useCallback(() => {
    setZoneTool(null);
    setDrawTool(null);
    setPlacing(null);
    setTemplatePlacing(null);
    setParkingPick(false);
    setMapPick(null);
    setLosPick(false);
    setMeasuring((x) => !x);
  }, []);

  // Keyboard: Ctrl+Z undo, Ctrl+Y / Ctrl+Shift+Z redo, Ctrl+S save; Delete
  // removes the selected waypoint, or else the selected unit; Insert adds a
  // unit to the selected group; M measures.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Esc cancels picking on the map even from a list or field.
      if (e.key === "Escape" && (placing || templatePlacing || parkingPick || mapPick || losPick || drawTool || zoneTool)) {
        setDrawTool(null);
        setZoneTool(null);
        setPlacing(null);
        setTemplatePlacing(null);
        setParkingPick(false);
        setMapPick(null);
        setLosPick(false);
        return;
      }
      if (e.key === "Escape" && measuring) return setMeasuring(false);
      if (["INPUT", "TEXTAREA", "SELECT"].includes((e.target as HTMLElement).tagName)) return;
      if (e.key.toLowerCase() === "m" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.repeat) return toggleMeasuring();
      if (e.key === "Delete" || e.key === "Backspace") {
        e.preventDefault();
        if (selectedDrawing) {
          const { at, o } = selectedDrawing;
          const vertex = drawingChoice?.vertex;
          if (vertex == null) return void editDrawings(`Delete ${o.name}`, [{ op: "delete", at }]);
          const values = withoutVertex(o, vertex);
          if (!values) return setError(`${o.name} needs its corners: press Esc, then Delete to remove all of it`);
          setDrawingChoice({ at, vertex: null });
          return void editDrawings(`Remove a corner of ${o.name}`, [{ op: "set", at, values }]);
        }
        if (selectedZone) return void editZones(`Delete ${selectedZone.name}`, [{ op: "delete", id: selectedZone.id }]);
        if (selectedWaypoint && selectedWaypoint.file === selectedFile) return deleteWaypoint();
        const g = selectedGroup;
        if (!g) return;
        if (g.units.length < 2) {
          setError(`${g.name} has only one unit: use "Delete group" to remove the group`);
          return;
        }
        groupActions.removeUnit(g, selectedUnit);
        selectUnit(g.file, Math.max(0, selectedUnit - 1));
        return;
      }
      if (e.key === "Insert" && selectedGroup) {
        e.preventDefault();
        const g = selectedGroup;
        groupActions.addUnit(g).then(() => selectUnit(g.file, g.units.length));
        return;
      }
      if (e.key === "Escape") {
        setParkingPick(false);
        setPlacing(null);
        setSelectedWaypoint(null);
        setZoneChoice(null);
        setDrawingChoice((c) => (c?.vertex != null ? { ...c, vertex: null } : null));
        return;
      }
      if (!(e.ctrlKey || e.metaKey)) return;
      const k = e.key.toLowerCase();
      if (k === "z" && !e.shiftKey) undo();
      else if (k === "y" || (k === "z" && e.shiftKey)) redo();
      else if (k === "s") save();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [undo, redo, save, deleteWaypoint, selectedWaypoint, selectedFile, selectedGroup, selectedUnit, groupActions, selectUnit, placing, templatePlacing, parkingPick, mapPick, losPick, drawTool, selectedDrawing, drawingChoice, editDrawings, measuring, toggleMeasuring, zoneTool, selectedZone, editZones]);

  // Terrain height under the cursor, at most one request at a time.
  const pending = useRef(false);
  const next = useRef<[number, number] | null>(null);
  const query = useCallback(
    (c: [number, number]) => {
      if (pending.current) {
        next.current = c;
        return;
      }
      pending.current = true;
      api
        .terrainHeight(theatre, c[0], c[1])
        .then(setHeight, () => setHeight(null))
        .finally(() => {
          pending.current = false;
          const n = next.current;
          next.current = null;
          if (n) query(n);
        });
    },
    [theatre],
  );
  const onHover = useCallback(
    (c: [number, number] | null) => {
      setCursor(c);
      if (c) query(c);
      else setHeight(null);
    },
    [query],
  );

  /// Selects a group from the list and centres the map on it.
  const showGroup = (g: Group) => {
    setSelectedFile(g.file);
    setSelectedWaypoint(null);
    if (g.units.length > 0) {
      const u = g.units[0];
      setViewState((v) => ({ target: [u.east, u.north, 0], zoom: Math.max(v.zoom, -6) }));
    }
  };

  // Mods the mission's units come from, with their unit counts.
  const missionModules = useMemo(() => {
    const count = new Map<string, number>();
    for (const g of mission?.groups ?? [])
      for (const u of g.units) {
        const m = modules[u.type];
        if (m) count.set(m, (count.get(m) ?? 0) + 1);
      }
    return [...count].sort(([a], [b]) => a.localeCompare(b));
  }, [mission, modules]);
  useEffect(() => {
    if (moduleFilter && !missionModules.some(([m]) => m === moduleFilter)) setModuleFilter(null);
  }, [missionModules, moduleFilter]);
  /// Units of the chosen mod, highlighted on the map.
  const highlight = useMemo(
    () => (moduleFilter ? (u: api.Unit) => modules[u.type] === moduleFilter : null),
    [moduleFilter, modules],
  );

  // Groups by side and category, filtered (name, unit type or mod).
  const tree = useMemo(() => {
    const f = filter.trim().toLowerCase();
    const out = new Map<string, Map<string, Group[]>>();
    const matches = (u: api.Unit) =>
      u.type.toLowerCase().includes(f) || (modules[u.type] ?? "").toLowerCase().includes(f);
    for (const g of mission?.groups ?? []) {
      if (f && !g.name.toLowerCase().includes(f) && !g.units.some(matches)) continue;
      if (highlight && !g.units.some(highlight)) continue;
      const side = out.get(g.side) ?? new Map<string, Group[]>();
      out.set(g.side, side);
      const list = side.get(g.category) ?? [];
      side.set(g.category, list);
      list.push(g);
    }
    return out;
  }, [mission, filter, modules, highlight]);

  const missionName = doc?.path.split(/[\\/]/).pop();

  return (
    <div className="app">
      {newMission && (
        <NewMissionDialog
          theatres={[...new Set([...theatres, theatre])].sort()}
          theatre={theatre}
          // Beside the open mission, if none was made here yet.
          folder={
            localStorage.getItem(NEW_FOLDER) ?? (doc && !doc.from_miz ? doc.path.replace(/[\\/][^\\/]+[\\/]*$/, "") : "")
          }
          onCreate={createMission}
          onClose={() => setNewMission(false)}
        />
      )}
      <header>
        <button onClick={() => setNewMission(true)} title="An empty mission in a new folder, under git">
          New mission…
        </button>
        <button onClick={openRepo}>Open repository…</button>
        <button onClick={openMiz}>Open .miz…</button>
        <span className="title">
          {missionName ?? "No mission open"}
          {doc?.dirty && <span title="Unsaved changes"> •</span>}
        </span>
        {doc && (
          <>
            <button onClick={undo} disabled={!doc.undo} title={doc.undo ? `Undo: ${doc.undo} (Ctrl+Z)` : "Nothing to undo"}>
              Undo
            </button>
            <button onClick={redo} disabled={!doc.redo} title={doc.redo ? `Redo: ${doc.redo} (Ctrl+Y)` : "Nothing to redo"}>
              Redo
            </button>
            <button
              onClick={save}
              disabled={!doc.dirty && !doc.from_miz}
              title={doc.from_miz ? "Save as a new mission repository" : "Save changed group files (Ctrl+S)"}
            >
              {doc.from_miz ? "Save as repository…" : "Save"}
            </button>
            <button
              onClick={(e) => buildMiz(e.shiftKey)}
              disabled={doc.from_miz}
              title={
                doc.from_miz
                  ? "Save as a repository first"
                  : (buildTarget
                      ? `Save and build ${buildTarget} (Shift+click: another file)`
                      : "Save and build a .miz to load in DCS") +
                    (externalScripts ? "\nScripts run from the repository (Scripts tab)" : "")
              }
            >
              {externalScripts ? "Build .miz (live scripts)" : "Build .miz"}
            </button>
            <button
              onClick={(e) => importMiz(e.shiftKey)}
              disabled={doc.from_miz || importing}
              title={
                doc.from_miz
                  ? "Save as a repository first"
                  : "Import the changes of a .miz saved in the DCS mission editor (default: the .miz built last; Shift+click: another file)"
              }
            >
              {importing ? "Importing…" : "Import .miz"}
            </button>
          </>
        )}
        <span className="spacer" />
        <button
          className={view3d ? "active" : undefined}
          onClick={() => {
            setStand(null);
            setView3d(!view3d);
          }}
          title="Fly over the map in 3D; everything can be edited there too"
        >
          3D
        </button>
        <button
          className={losOpen ? "active" : undefined}
          onClick={() => (losOpen ? closeLos() : (setLosOpen(true), setLosPick(true)))}
          title="Line of sight: what can be seen from a point (click on the map)"
        >
          Line of sight
        </button>
        <button
          className={threatsOpen ? "active" : undefined}
          onClick={() => setThreatsOpen(!threatsOpen)}
          title="How far air defences and ships see and shoot"
        >
          Threats
        </button>
        <button
          className={measuring ? "active" : undefined}
          onClick={toggleMeasuring}
          title="Measure distances in nautical miles and kilometres (M): click the start, then the end; Esc closes"
        >
          Measure
        </button>
        <label title="Roads and railways (from dcsm terrain read)">
          <input
            type="checkbox"
            checked={showRoads}
            onChange={(e) => (setShowRoads(e.target.checked), localStorage.setItem("dcsm.roads", e.target.checked ? "1" : "0"))}
          />{" "}
          Roads
        </label>
        <label title="Buildings, bridges and other map objects, when zoomed in (from dcsm terrain read)">
          <input
            type="checkbox"
            checked={showObjects}
            onChange={(e) => (setShowObjects(e.target.checked), localStorage.setItem("dcsm.objects", e.target.checked ? "1" : "0"))}
          />{" "}
          Buildings
        </label>
        <label title="Built-up areas, from the buildings (dcsm terrain read)">
          <input
            type="checkbox"
            checked={showTowns}
            onChange={(e) => (setShowTowns(e.target.checked), localStorage.setItem("dcsm.towns", e.target.checked ? "1" : "0"))}
          />{" "}
          Towns
        </label>
        <label
          title={
            "Forests (dcsm terrain read, or dcsm terrain forest) and DCS's single trees (dcsm terrain missions --objects)." +
            (terrain?.own_forest
              ? "\nForests: from the map's own files"
              : "\nForests: © ESA WorldCover project 2021 / Contains modified Copernicus Sentinel data (2021) " +
                "processed by ESA WorldCover consortium (CC BY 4.0)")
          }
        >
          <input
            type="checkbox"
            checked={showForest}
            onChange={(e) => (setShowForest(e.target.checked), localStorage.setItem("dcsm.forest", e.target.checked ? "1" : "0"))}
          />{" "}
          Forest
        </label>
        <label title="Contour lines: every 10 m close up, each fifth one stronger">
          <input
            type="checkbox"
            checked={showContours}
            onChange={(e) => (setShowContours(e.target.checked), localStorage.setItem("dcsm.contours", e.target.checked ? "1" : "0"))}
          />{" "}
          Contours
        </label>
        <label>
          Map{" "}
          <select
            value={theatre}
            onChange={(e) => {
              setTheatre(e.target.value);
              localStorage.setItem(LAST_THEATRE, e.target.value);
            }}
          >
            {[...new Set([...theatres, theatre])].sort().map((t) => (
              <option key={t}>{t}</option>
            ))}
          </select>
        </label>
        <button
          onClick={readMap}
          disabled={reading != null || mapState == null || mapState === "not_installed"}
          title={
            mapState === "not_installed"
              ? `${theatre} is not installed in DCS`
              : mapState === "no_dcs"
                ? "DCS was not found: choose its folder, then its map files are read"
                : `Read ${theatre} from your DCS install (about a minute): heights, roads, forests, buildings, airfields.\n` +
                  (mapState === "current" ? "It is up to date." : mapState === "partial" ? "Parts of it could not be read." : "")
          }
        >
          Read map
        </button>
        <ExportsMenu theatre={theatre} onImported={onImported} />
      </header>
      <aside style={{ width: sidebar }}>
        <nav className="tabs">
          <button className={tab === "groups" ? "active" : undefined} onClick={() => setTab("groups")}>
            Groups
          </button>
          <button className={tab === "mission" ? "active" : undefined} onClick={() => setTab("mission")}>
            Mission
          </button>
          <button className={tab === "triggers" ? "active" : undefined} onClick={() => setTab("triggers")}>
            Triggers
          </button>
          <button className={tab === "templates" ? "active" : undefined} onClick={() => setTab("templates")}>
            Templates
          </button>
          <button className={tab === "drawings" ? "active" : undefined} onClick={() => setTab("drawings")}>
            Drawings
          </button>
          <button className={tab === "zones" ? "active" : undefined} onClick={() => setTab("zones")}>
            Zones
          </button>
          <button className={tab === "scripts" ? "active" : undefined} onClick={() => setTab("scripts")}>
            Scripts
          </button>
          <button className={tab === "changes" ? "active" : undefined} onClick={() => setTab("changes")}>
            Changes{git?.repo && git.changes.length > 0 ? ` (${git.changes.length})` : ""}
          </button>
        </nav>
        {tab === "mission" ? (
          <SettingsPanel doc={doc} onState={setDoc} onEdit={run} onError={setError} />
        ) : tab === "triggers" ? (
          <TriggersPanel doc={doc} airbases={terrain?.airbases ?? []} onState={setDoc} onError={setError} />
        ) : tab === "templates" ? (
          <TemplatesPanel
            doc={doc}
            countries={countries}
            selected={selectedGroup ? { file: selectedGroup.file, name: selectedGroup.name } : null}
            placing={templatePlacing}
            turn={templateTurn}
            onPlace={(p) => {
              setPlacing(null);
              setTemplateTurn(0);
              setTemplatePlacing(p);
            }}
            onState={setDoc}
            onError={setError}
          />
        ) : tab === "drawings" ? (
          <DrawingsPanel
            drawings={drawings}
            selected={selectedDrawing?.at ?? null}
            onShow={showDrawing}
            tool={drawTool}
            onTool={pickTool}
            layer={drawLayer}
            onLayer={setDrawLayer}
            icon={drawLooks.Icon.file ?? null}
            onIcon={(file) => setDrawLooks((s) => ({ ...s, Icon: { ...s.Icon, file } }))}
            shown={showDrawings}
            onShown={(on) => {
              setShowDrawings(on);
              localStorage.setItem("dcsm.drawings", on ? "1" : "0");
            }}
            edit={editDrawings}
          />
        ) : tab === "zones" ? (
          <ZonesPanel
            zones={zones}
            error={zonesError}
            selected={zoneChoice}
            onShow={(z) => {
              selectZone(z.id);
              centreOn(zoneDrawing(z));
            }}
            tool={zoneTool}
            onTool={pickZoneTool}
            shown={showZones}
            onShown={(on) => {
              setShowZones(on);
              localStorage.setItem("dcsm.zones", on ? "1" : "0");
            }}
          />
        ) : tab === "scripts" ? (
          <ScriptsPanel
            doc={doc}
            externalScripts={externalScripts}
            onExternalScripts={setExternalScripts}
            onState={setDoc}
            onError={setError}
            onNotice={setNotice}
          />
        ) : tab === "changes" ? (
          <GitPanel
            doc={doc}
            git={git}
            groups={mission?.groups ?? []}
            onInit={gitInit}
            onCommit={gitCommit}
            onShowGroup={(file) => {
              const g = mission?.groups.find((x) => x.file === file);
              if (g) showGroup(g);
            }}
          />
        ) : (
        <>
        <NewGroupForm
          countries={countries}
          placing={placing != null}
          onPlace={(spec) => {
            if (spec) setTemplatePlacing(null);
            setPlacing(spec);
          }}
          onError={setError}
        />
        <input placeholder="Filter groups, unit types or mods" value={filter} onChange={(e) => setFilter(e.target.value)} />
        {missionModules.length > 0 && (
          <select
            className={moduleFilter ? "module-filter active" : "module-filter"}
            value={moduleFilter ?? ""}
            onChange={(e) => setModuleFilter(e.target.value || null)}
            title="Show only groups with units of a mod, and highlight those units on the map"
          >
            <option value="">All units ({missionModules.length} mods used)</option>
            {missionModules.map(([m, n]) => (
              <option key={m} value={m}>
                {m} ({n} {n === 1 ? "unit" : "units"})
              </option>
            ))}
          </select>
        )}
        {mission && mission.theatre !== theatre && (
          <p className="note">The mission is on {mission.theatre}; you are looking at {theatre}.</p>
        )}
        {[...tree].map(([side, cats]) => (
          <section key={side}>
            <h3 style={{ color: `rgb(${(SIDE_COLORS[side] ?? [120, 120, 120]).join(",")})` }}>{side}</h3>
            {[...cats].map(([cat, groups]) => (
              <details key={cat} open>
                <summary>
                  {CATEGORY_LABELS[cat] ?? cat} ({groups.length})
                </summary>
                <ul>
                  {groups.map((g) => (
                    <li
                      key={g.file}
                      className={g.file === selectedFile ? "selected" : undefined}
                      onClick={() => showGroup(g)}
                      title={g.file}
                    >
                      <span className="name">
                        {gitChanges.has(g.file) && (
                          <span
                            className={`badge s${gitChanges.get(g.file)}`}
                            title={`${STATUS_LABELS[gitChanges.get(g.file)!] ?? ""} since the last commit`}
                          >
                            {gitChanges.get(g.file)}
                          </span>
                        )}
                        {g.name}
                      </span>
                      <span className="type">{g.units[0]?.type}{g.units.length > 1 ? ` ×${g.units.length}` : ""}</span>
                    </li>
                  ))}
                </ul>
              </details>
            ))}
          </section>
        ))}
        {!mission && <p className="note">Open a mission repository or a .miz to see its groups.</p>}
        {terrain && terrain.grids.length === 0 && (
          <p className="note">
            No terrain data for {theatre} yet: click Read map.
          </p>
        )}
        </>
        )}
      </aside>
      <Splitter
        side="left"
        min={SIDEBAR_MIN}
        defaultWidth={SIDEBAR_DEFAULT}
        width={sidebar}
        onResize={(w) => {
          sidebarWidth = w;
          setSidebar(w);
        }}
        onDone={(w) => localStorage.setItem(SIDEBAR_WIDTH, String(w))}
      />
      <main>
        {(savedInDcs || importUndo || pendingImport) && !importing && (
          <div className="import-banner">
            {pendingImport ? (
              <>
                <span>
                  The mission has changes that are not committed. Import <b>{pendingImport.split(/[\\/]/).pop()}</b>:
                </span>
                <button
                  onClick={() => {
                    setPendingImport(null);
                    setTab("changes");
                    setNotice("Commit your changes, then import again");
                  }}
                  title="Commit your changes in the Changes tab first, then import: the import is then a change of its own"
                >
                  Commit first
                </button>
                <button
                  className="primary"
                  onClick={() => importMiz(false, { path: pendingImport, mode: "import" })}
                  title="Merge the changes from the DCS editor into your uncommitted changes, to commit them together"
                >
                  Import anyway
                </button>
                <button
                  onClick={() => importMiz(false, { path: pendingImport, mode: "discard" })}
                  title="Throw away your uncommitted changes (and unsaved edits), then import"
                >
                  Discard them and import
                </button>
                <button onClick={() => setPendingImport(null)}>Cancel</button>
              </>
            ) : savedInDcs ? (
              <>
                <span>
                  <b>{savedInDcs.split(/[\\/]/).pop()}</b> was saved in the DCS mission editor.
                </span>
                <button className="primary" onClick={() => importMiz(false)}>
                  Import changes
                </button>
                <button onClick={() => savedInDcs && remember(savedInDcs)} title="Don't ask again until it is saved again">
                  Ignore
                </button>
              </>
            ) : (
              <>
                <span>Imported {importUndo}: the changes are not committed yet.</span>
                <button onClick={() => setTab("changes")}>Review and commit</button>
                <button onClick={undoImportNow} title="Put the files back as they were before the import">
                  Undo import
                </button>
                <button onClick={() => setImportUndo(null)}>OK</button>
              </>
            )}
          </div>
        )}
        {reading ? (
          <div className="read-map">
            <span className="spinner" />
            <span>
              Reading {reading.theatre} from DCS{reading.text && `: ${reading.text}`}…
            </span>
            <progress value={reading.share} />
          </div>
        ) : (
          (mapState === "unread" || mapState === "changed" || mapState === "old_reader") &&
          !notNow.includes(theatre) &&
          !(savedInDcs || importUndo || pendingImport) && (
            <div className="import-banner">
              <span>
                {mapState === "unread"
                  ? `${theatre} is not read from your DCS install yet.`
                  : mapState === "changed"
                    ? `The ${theatre} map in DCS has changed since it was read.`
                    : `dcsm can now read more of the ${theatre} map.`}
              </span>
              <button className="primary" onClick={readMap} title="About a minute; you can go on working">
                {mapState === "unread" ? "Read map" : "Read again"}
              </button>
              <button onClick={() => setNotNow((l) => [...l, theatre])} title="Don't ask again until the next start">
                Not now
              </button>
            </div>
          )
        )}
        {(loadingMission || loadingTerrain) && (
          <div className="loading">
            <span className="spinner" />
            {loadingMission ? `Opening ${loadingMission}…` : `Loading the ${loadingTerrain} map…`}
          </div>
        )}
        <MapView
          theatre={theatre}
          terrain={terrain}
          mapVersion={mapVersion}
          mission={mission?.theatre === theatre ? mission : null}
          selectedFile={selectedFile}
          selectedWaypoint={selectedWaypoint}
          goTo={goTo}
          onViewState={onViewState}
          onHover={onHover}
          onSelect={setSelectedFile}
          selectedUnit={selectedUnit}
          onSelectUnit={selectUnit}
          onSelectWaypoint={setSelectedWaypoint}
          edits={edits}
          onError={setError}
          highlight={highlight}
          showRoads={showRoads}
          showObjects={showObjects}
          showForest={showForest}
          showTowns={showTowns}
          placing={placing ? placing.category : templatePlacing ? "template" : null}
          onPlace={templatePlacing ? placeTemplateAt : placeGroup}
          ghost={templatePlacing ? { groups: templatePlacing.groups, side: templatePlacing.side, turn: templateTurn } : null}
          drawings={showDrawings && mission?.theatre === theatre ? drawings : null}
          drawingsActive={tab === "drawings"}
          zones={showZones && mission?.theatre === theatre ? (zoneMap?.view ?? null) : null}
          zonesActive={tab === "zones"}
          selectedDrawing={zoneAt ?? selectedDrawing?.at ?? null}
          selectedVertex={drawingChoice?.vertex ?? null}
          onSelectDrawing={(at, vertex) => {
            if (tab === "zones") selectZone(at && isZone(at) ? (zoneMap?.order[at.index]?.id ?? null) : null);
            else selectDrawing(at, vertex);
          }}
          onEditDrawing={(at, values) => {
            const z = isZone(at) ? zoneMap?.order[at.index] : null;
            return z
              ? editZones(`Change ${z.name}`, [{ op: "set", id: z.id, values: zoneValues(zoneDrawing(z), values) }])
              : editDrawings(`Change ${at.name}`, [{ op: "set", at, values }]);
          }}
          drawTool={mission?.theatre === theatre ? (zoneTool ?? drawTool) : null}
          drawCorners={zoneTool ? 4 : null}
          drawLook={zoneTool ? ZONE_LOOK : drawLook}
          onDraw={(object) => {
            if (zoneTool) {
              setZoneTool(null);
              return void editZones("New zone", [{ op: "add", values: newZone(object) }]);
            }
            setDrawTool(null);
            editDrawings("New drawing", [{ op: "add", layer: drawLayer, object }]);
          }}
          onTurn={(d) => setTemplateTurn((t) => (((t + d) % 360) + 360) % 360)}
          parkingPick={parkingPick && selectedGroup != null}
          mapPick={mapPick}
          onMapPick={(e, n, hit) => {
            const wrong = mapPick?.onClick(e, n, hit);
            if (wrong != null) return setError(wrong);
            setMapPick(null);
          }}
          onParkingPicked={() => setParkingPick(false)}
          los={losOpen ? losView : null}
          threats={threatsOpen ? threats : null}
          onThreatCount={setThreatCount}
          measuring={measuring}
          losPick={losPick}
          onLosPick={(e, n) => losAt(e, n)}
          showContours={showContours}
          view3d={view3d}
          stand={stand}
          onStand={(east, north, eye) => setStand({ east, north, eye })}
        />
        {loadoutOpen && selectedGroup && isAircraft(selectedGroup) && (
          <LoadoutPanel
            group={selectedGroup}
            unitIndex={selectedUnit}
            metric={units === "metric"}
            onSelectUnit={(i) => selectUnit(selectedGroup.file, i)}
            onChange={(list, change) => run(api.setPayload(selectedGroup.file, list, change))}
            onError={setError}
            onClose={() => setLoadoutOpen(false)}
          />
        )}
        {radioOpen && selectedGroup && isAircraft(selectedGroup) && (
          <RadioPanel
            group={selectedGroup}
            unitIndex={selectedUnit}
            onSelectUnit={(i) => selectUnit(selectedGroup.file, i)}
            onChange={(list, change) => run(api.setRadio(selectedGroup.file, list, change))}
            onError={setError}
            onClose={() => setRadioOpen(false)}
          />
        )}
        {threatsOpen && (
          <ThreatPanel
            settings={threats}
            onChange={changeThreats}
            count={threatCount}
            beside={losOpen}
            onClose={() => setThreatsOpen(false)}
          />
        )}
        {losOpen && (
          <LosPanel
            params={losParams}
            viewshed={viewshed}
            colors={losColors}
            onColors={setLosColors}
            busy={losBusy}
            picking={losPick}
            unitName={losUnit?.name ?? null}
            onChange={(p) => {
              if (p.forest != null) localStorage.setItem(LOS_FOREST, p.forest ? "1" : "0");
              setLosParams((old) => (old ? { ...old, ...p } : old));
            }}
            onPick={() => setLosPick((x) => !x)}
            onUseUnit={losFromUnit}
            on3d={() => {
              if (!losParams) return;
              setView3d(true);
              setStand({ east: losParams.east, north: losParams.north, eye: losParams.eye });
            }}
            onClose={closeLos}
          />
        )}
        {showForest && terrain && !terrain.own_forest && (
          <div className="map-credit">
            Forests: © ESA WorldCover project 2021 / Contains modified Copernicus Sentinel data (2021) processed
            by ESA WorldCover consortium (CC BY 4.0)
          </div>
        )}
      </main>
      {(selectedGroup || selectedDrawing || selectedZone) && (
        <Splitter
          side="right"
          min={PROPS_MIN}
          defaultWidth={PROPS_DEFAULT}
          width={propsWidth}
          onResize={setPropsWidth}
          onDone={(w) => localStorage.setItem(PROPS_WIDTH, String(w))}
        />
      )}
      {selectedZone && !selectedGroup && (
        <section className="props-panel" style={{ width: propsWidth }}>
          <ZoneProperties zone={selectedZone} groups={mission?.groups ?? []} edit={editZones} onError={setError} />
        </section>
      )}
      {selectedDrawing && !selectedGroup && (
        <section className="props-panel" style={{ width: propsWidth }}>
          <DrawingProperties
            at={selectedDrawing.at}
            drawing={selectedDrawing.o}
            count={selectedDrawing.count}
            fresh={!!drawingChoice?.fresh}
            edit={editDrawings}
            onError={setError}
          />
        </section>
      )}
      {selectedGroup && (
        <section className="props-panel" style={{ width: propsWidth }}>
          <PropertiesPanel
            group={selectedGroup}
            waypoint={selectedWaypoint?.file === selectedGroup.file ? selectedWaypoint.index : null}
            units={units}
            onUnits={(u) => {
              setUnits(u);
              localStorage.setItem("dcsm.units", u);
            }}
            onSelectWaypoint={(i) => setSelectedWaypoint(i == null ? null : { file: selectedGroup.file, index: i })}
            setGroup={(p) => run(api.setGroupProps(selectedGroup.file, p))}
            setStart={(st, airbase) => run(api.setStart(selectedGroup.file, st, airbase))}
            setWaypointType={(i, kind, airbase) => run(api.setWaypointType(selectedGroup.file, i, kind, airbase))}
            setMovement={(i, action) => run(api.setMovement(selectedGroup.file, i, action))}
            airbases={terrain?.airbases ?? []}
            sizes={terrain?.aircraft ?? {}}
            unitIndex={selectedUnit}
            onSelectUnit={(i) => selectUnit(selectedGroup.file, i)}
            setUnitType={(i, t) => groupActions.setType(selectedGroup, i, t)}
            country={selectedGroup.country}
            onDuplicate={() => groupActions.duplicate(selectedGroup)}
            onDelete={() => groupActions.remove(selectedGroup)}
            onAddUnit={(type) => groupActions.addUnit(selectedGroup, type)}
            onRemoveUnit={(i) => groupActions.removeUnit(selectedGroup, i)}
            groups={mission?.groups ?? []}
            parkingPick={parkingPick}
            onParkingPick={setParkingPick}
            park={(airbase, stands) => run(api.setParking(selectedGroup.file, airbase, stands.map(toParam)))}
            setUnit={(i, p) => run(api.setUnitProps(selectedGroup.file, i, p))}
            setWaypoint={(i, p) => run(api.setWaypointProps(selectedGroup.file, i, p))}
            setOrbit={(i, o) => run(api.setOrbit(selectedGroup.file, i, o))}
            setAttack={(i, entry, a) => run(api.setAttack(selectedGroup.file, i, entry, a))}
            mapPick={mapPick}
            onMapPick={setMapPick}
            setPayload={(list, change) => run(api.setPayload(selectedGroup.file, list, change))}
            onLoadout={() => {
              setLoadoutOpen(!loadoutOpen);
              setRadioOpen(false);
            }}
            onRadio={() => {
              setRadioOpen(!radioOpen);
              setLoadoutOpen(false);
            }}
            setOption={(i, key, value, entry) => run(api.setWaypointOption(selectedGroup.file, i, key, value, entry))}
            onError={setError}
          />
        </section>
      )}
      <footer>
        {error ? (
          <span className="error" onClick={() => setError(null)}>
            {error}
          </span>
        ) : notice ? (
          <span className="notice" onClick={() => setNotice(null)}>
            {notice}
          </span>
        ) : cursor ? (
          <span>
            x {Math.round(cursor[1]).toLocaleString("en-US")} y {Math.round(cursor[0]).toLocaleString("en-US")}
            {height && ` · ${height.height.toFixed(0)} m · ${height.surface} (${height.step} m grid)`}
          </span>
        ) : (
          <span>{terrain ? `${terrain.theatre}: ${terrain.airbases.length} airfields` : ""}</span>
        )}
        {mcp && (
          <span
            className="mcp-status"
            title={
              "error" in mcp
                ? mcp.error
                : mcp.url
                  ? `LLM clients can edit the open mission here (MCP). Claude Code: claude mcp add --transport http dcsm-editor ${mcp.url}`
                  : "LLM clients cannot reach the editor"
            }
          >
            {"error" in mcp ? "MCP not running" : mcp.url ? `MCP ${mcp.url}` : "MCP off"}
          </span>
        )}
        {mcp && (
          <button
            className="mcp-switch"
            onClick={() => switchMcp(!("url" in mcp && mcp.url))}
            title={
              "url" in mcp && mcp.url
                ? "Refuse LLM clients (MCP), until you switch it on again"
                : "Let LLM clients edit the open mission (MCP)"
            }
          >
            {"error" in mcp ? "Try again" : mcp.url ? "Turn off" : "Turn on"}
          </button>
        )}
      </footer>
    </div>
  );
}

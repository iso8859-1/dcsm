import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import * as api from "./api";
import type { Group, Height, Mission, TerrainInfo } from "./api";
import { MapView, SIDE_COLORS, type ViewState } from "./MapView";

const LAST_PATH = "dcsm.lastPath";
const LAST_THEATRE = "dcsm.lastTheatre";
const SIDEBAR = 300;

/// A view showing `[west, south, east, north]`.
function fit([w, s, e, n]: number[], margin = 1.15): ViewState {
  const width = Math.max(window.innerWidth - SIDEBAR, 200);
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

export function App() {
  const [theatres, setTheatres] = useState<string[]>([]);
  const [theatre, setTheatre] = useState(localStorage.getItem(LAST_THEATRE) ?? "Caucasus");
  const [mission, setMission] = useState<Mission | null>(null);
  const [terrain, setTerrain] = useState<TerrainInfo | null>(null);
  const [selected, setSelected] = useState<Group | null>(null);
  const [filter, setFilter] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [viewState, setViewState] = useState<ViewState>({ target: [0, 0, 0], zoom: -12 });
  const [cursor, setCursor] = useState<[number, number] | null>(null);
  const [height, setHeight] = useState<Height | null>(null);

  useEffect(() => {
    api.theatres().then(setTheatres, (e) => setError(String(e)));
    const last = localStorage.getItem(LAST_PATH);
    if (last) load(last);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Terrain of the current map; fit the view to the mission, or to the map.
  useEffect(() => {
    let cancelled = false;
    api.terrainInfo(theatre).then(
      (t) => {
        if (cancelled) return;
        setTerrain(t);
        const groups = mission?.theatre === theatre ? mission.groups : [];
        const b =
          bounds(groups.flatMap((g) => g.units.map((u) => [u.east, u.north] as [number, number]))) ??
          bounds(t.grids.flatMap((g) => [[g.west, g.south], [g.east, g.north]] as [number, number][]));
        if (b) setViewState(fit(b, groups.length > 0 ? 1.4 : 1.05));
      },
      (e) => setError(String(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [theatre, mission]);

  const load = useCallback(async (path: string) => {
    try {
      const m = await api.openMission(path);
      setMission(m);
      setSelected(null);
      setError(null);
      setTheatre(m.theatre);
      localStorage.setItem(LAST_PATH, path);
      localStorage.setItem(LAST_THEATRE, m.theatre);
    } catch (e) {
      setError(`${path}: ${e}`);
    }
  }, []);

  const openRepo = async () => {
    const path = await open({ directory: true, title: "Open a mission repository" });
    if (typeof path === "string") load(path);
  };
  const openMiz = async () => {
    const path = await open({ filters: [{ name: "DCS mission", extensions: ["miz"] }], title: "Open a .miz" });
    if (typeof path === "string") load(path);
  };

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

  const select = (g: Group | null) => {
    setSelected(g);
    if (g && g.units.length > 0) {
      const u = g.units[0];
      setViewState((v) => ({ target: [u.east, u.north, 0], zoom: Math.max(v.zoom, -6) }));
    }
  };

  // Groups by side and category, filtered.
  const tree = useMemo(() => {
    const f = filter.trim().toLowerCase();
    const out = new Map<string, Map<string, Group[]>>();
    for (const g of mission?.groups ?? []) {
      if (f && !g.name.toLowerCase().includes(f) && !g.units.some((u) => u.type.toLowerCase().includes(f))) continue;
      const side = out.get(g.side) ?? new Map<string, Group[]>();
      out.set(g.side, side);
      const list = side.get(g.category) ?? [];
      side.set(g.category, list);
      list.push(g);
    }
    return out;
  }, [mission, filter]);

  const missionName = mission?.path.split(/[\\/]/).pop();

  return (
    <div className="app">
      <header>
        <button onClick={openRepo}>Open repository…</button>
        <button onClick={openMiz}>Open .miz…</button>
        <span className="title">{missionName ?? "No mission open"}</span>
        <span className="spacer" />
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
      </header>
      <aside style={{ width: SIDEBAR }}>
        <input placeholder="Filter groups or unit types" value={filter} onChange={(e) => setFilter(e.target.value)} />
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
                      className={g === selected ? "selected" : undefined}
                      onClick={() => select(g)}
                      title={g.file}
                    >
                      {g.name}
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
            No terrain data for {theatre} yet: run <code>dcsm terrain missions {theatre}</code>.
          </p>
        )}
      </aside>
      <main>
        <MapView
          theatre={theatre}
          terrain={terrain}
          mission={mission?.theatre === theatre ? mission : null}
          selected={selected}
          viewState={viewState}
          onViewState={setViewState}
          onHover={onHover}
          onSelect={select}
        />
      </main>
      <footer>
        {error ? (
          <span className="error" onClick={() => setError(null)}>
            {error}
          </span>
        ) : cursor ? (
          <span>
            x {Math.round(cursor[1]).toLocaleString("en-US")} y {Math.round(cursor[0]).toLocaleString("en-US")}
            {height && ` · ${height.height.toFixed(0)} m · ${height.surface} (${height.step} m grid)`}
          </span>
        ) : (
          <span>{terrain ? `${terrain.theatre}: ${terrain.airbases.length} airfields` : ""}</span>
        )}
      </footer>
    </div>
  );
}

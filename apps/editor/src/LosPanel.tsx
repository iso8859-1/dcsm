// Settings of the line of sight overlay, over the map.
import type { Colors, LosParams, Viewshed } from "./los";
import { COLORS, visibleShare } from "./los";

const TARGETS: [string, number][] = [
  ["Ground vehicles (2 m)", 2],
  ["Helicopters (30 m)", 30],
  ["Low flying (100 m)", 100],
  ["500 m", 500],
  ["1500 m", 1500],
];

// DCS's own line of sight (land.isVisible) ignores the earth's curvature:
// flat agreed with it in 99% of 130,000 checks on Caucasus and Cold War
// Germany, the curved models in 95 to 97%.
const CURVATURES: [string, number | null][] = [
  ["Flat, as DCS", null],
  ["Earth curvature", 1],
  ["Radar horizon (4/3 earth)", 4 / 3],
];

const percent = (share: number) => (share > 0 && share < 0.01 ? "under 1%" : `${Math.round(share * 100)}%`);

/// "2 m cells nearby, 50 m far away".
function cells(v: Viewshed) {
  const metres = (g: { step: number }) => `${Number(g.step.toPrecision(2))} m`;
  const [far, near] = [v.grids[0], v.grids[v.grids.length - 1]];
  return far === near ? `${metres(far)} cells` : `${metres(near)} cells nearby, ${metres(far)} far away`;
}

export function LosPanel(props: {
  params: LosParams | null;
  viewshed: Viewshed | null;
  colors: Colors;
  onColors: (c: Colors) => void;
  busy: boolean;
  picking: boolean;
  /// A unit is selected: its position can be used.
  unitName: string | null;
  onChange: (p: Partial<LosParams>) => void;
  onPick: () => void;
  onUseUnit: () => void;
  on3d: () => void;
  onClose: () => void;
}) {
  const { params: p, viewshed: v } = props;
  const num = (value: string, f: (n: number) => void) => {
    const n = Number(value);
    if (Number.isFinite(n)) f(n);
  };
  return (
    <div className="los-panel">
      <div className="los-head">
        <strong>Line of sight</strong>
        <button onClick={props.onClose} title="Close and remove the overlay">
          ✕
        </button>
      </div>
      {!p ? (
        <p className="note">{props.picking ? "Click on the map to look from there." : "Pick a point."}</p>
      ) : (
        <>
          <div className="row">
            <span className="label">Eye height</span>
            <input type="number" value={p.eye} min={0} step={1} onChange={(e) => num(e.target.value, (eye) => props.onChange({ eye }))} />
            <span className="suffix">m above ground</span>
          </div>
          <div className="row">
            <span className="label">Looking for</span>
            <select
              value={TARGETS.some(([, h]) => h === p.target) ? p.target : "custom"}
              onChange={(e) => e.target.value !== "custom" && props.onChange({ target: Number(e.target.value) })}
            >
              {TARGETS.map(([label, h]) => (
                <option key={h} value={h}>
                  {label}
                </option>
              ))}
              {!TARGETS.some(([, h]) => h === p.target) && <option value="custom">{p.target} m</option>}
            </select>
          </div>
          <div className="row">
            <span className="label">Target height</span>
            <input type="number" value={p.target} min={0} step={1} onChange={(e) => num(e.target.value, (target) => props.onChange({ target }))} />
            <span className="suffix">m above ground</span>
          </div>
          <div className="row">
            <span className="label">Radius</span>
            <input
              type="number"
              value={p.radius / 1000}
              min={1}
              max={150}
              step={5}
              onChange={(e) => num(e.target.value, (km) => props.onChange({ radius: Math.min(150, Math.max(1, km)) * 1000 }))}
            />
            <span className="suffix">km</span>
          </div>
          <div className="row">
            <span className="label">Curvature</span>
            <select
              value={String(p.curvature)}
              onChange={(e) => props.onChange({ curvature: e.target.value === "null" ? null : Number(e.target.value) })}
            >
              {CURVATURES.map(([label, k]) => (
                <option key={label} value={String(k)}>
                  {label}
                </option>
              ))}
            </select>
          </div>
          <label className="row" title="On: what people see. Off: DCS's AI sees through trees.">
            <span className="label" />
            <input type="checkbox" checked={p.forest} onChange={(e) => props.onChange({ forest: e.target.checked })} />
            Forest blocks the view
          </label>
          <div className="row">
            <span className="label">Colours</span>
            <select value={props.colors} onChange={(e) => props.onColors(e.target.value as Colors)}>
              {Object.entries(COLORS).map(([key, c]) => (
                <option key={key} value={key}>
                  {c.label}
                </option>
              ))}
            </select>
          </div>
          <div className="row los-legend">
            <i style={{ background: `rgb(${COLORS[props.colors].visible.slice(0, 3)})` }} /> Visible
            <i style={{ background: `rgb(${COLORS[props.colors].hidden.slice(0, 3)})` }} /> Hidden
          </div>
          <p className="note">
            {props.busy
              ? "Computing…"
              : v
                ? `Eye at ${Math.round(v.eye)} m above sea level · ${percent(visibleShare(v))} of the area visible · ${cells(v)}`
                : ""}
          </p>
        </>
      )}
      <div className="los-buttons">
        <button className={props.picking ? "active" : undefined} onClick={props.onPick} title="Click on the map to look from there">
          {props.picking ? "Click on the map…" : "Pick point"}
        </button>
        <button disabled={!props.unitName} onClick={props.onUseUnit} title={props.unitName ? `From ${props.unitName} (aircraft: at its altitude)` : "Select a unit first"}>
          From unit
        </button>
        <button disabled={!v} onClick={props.on3d} title="Look from there in 3D">
          Look from there
        </button>
      </div>
      <p className="note small">
        {v && v.buildings == null
          ? "Buildings are left out: this map was not found in a DCS install. "
          : "Buildings block the view (as boxes). "}
        {p?.forest && v && !v.hasForest ? "This map's forests are not known: use Read map. " : ""}
        Hills come from DCS's 100 m heights.
      </p>
    </div>
  );
}

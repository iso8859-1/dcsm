// Settings of the line of sight overlay, over the map.
import type { LosParams, Viewshed } from "./los";
import { visibleShare } from "./los";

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

export function LosPanel(props: {
  params: LosParams | null;
  viewshed: Viewshed | null;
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
          <p className="note">
            {props.busy
              ? "Computing…"
              : v
                ? `Eye at ${Math.round(v.eye)} m above sea level · ${Math.round(visibleShare(v) * 100)}% of the area visible · ${v.step} m cells`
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
        <button disabled={!v} onClick={props.on3d} title="Look around in 3D">
          3D view
        </button>
      </div>
      <p className="note small">Bare terrain from DCS's 100 m heights: trees and buildings do not block the view.</p>
    </div>
  );
}

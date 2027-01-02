// Settings of the 3D view, and the compass, over the map.
import { useState } from "react";
import { isCamera } from "./camera3d";
import type { Unit } from "./api";
import type { ViewState } from "./MapView";
import { FOREST_HEIGHT, type Settings3d, type View3d } from "./useView3d";

/// 0 to 359.
const degrees = (d: number) => ((Math.round(d) % 360) + 360) % 360;

/// The direction looked in as a number, on a ring that turns with the view:
/// what is at the top is ahead. A yellow mark shows where the unit points.
function Compass(props: { looking: number; unit: number | null; onNorth: () => void }) {
  const { looking, unit } = props;
  return (
    <button
      className="view3d-compass"
      title={
        `Looking towards ${degrees(looking)}°` +
        (unit == null ? "" : `\nYellow: the selected unit points to ${degrees(unit)}°`) +
        "\nClick: look north"
      }
      onClick={props.onNorth}
    >
      <svg viewBox="-50 -50 100 100">
        <g transform={`rotate(${-looking})`}>
          {Array.from({ length: 36 }, (_, i) => i * 10).map((a) => (
            <line key={a} y1={-46} y2={a % 30 === 0 ? -39 : -42} transform={`rotate(${a})`} stroke="#7b8590" />
          ))}
          {Array.from({ length: 12 }, (_, i) => i * 30).map((a) => (
            <text key={a} y={-28} transform={`rotate(${a})`} className={a % 90 === 0 ? (a === 0 ? "north" : "main") : undefined}>
              {a % 90 === 0 ? "NESW"[a / 90] : a}
            </text>
          ))}
          {unit != null && <polygon points="0,-38 6,-49 -6,-49" transform={`rotate(${unit})`} fill="#ffd400" stroke="#1d2228" />}
        </g>
        <line y1={-50} y2={-38} stroke="#2b6fd6" strokeWidth={2.5} />
        <text y={6} className="looking">
          {degrees(looking)}°
        </text>
      </svg>
    </button>
  );
}

export function View3dPanel(props: {
  settings: Settings3d;
  onChange: (p: Partial<Settings3d>) => void;
  view: View3d;
  camera: ViewState;
  onViewState: (v: ViewState) => void;
  /// Choosing where to stand.
  picking: boolean;
  onPick: () => void;
  forest: boolean;
  /// The selected unit.
  unit: Unit | null;
  /// Turns it to a heading, whole degrees.
  onFace: (heading: number) => void;
}) {
  const { settings: s, view, camera } = props;
  const [open, setOpen] = useState(() => localStorage.getItem("dcsm.3d.panel") !== "0");
  const toggle = () => {
    localStorage.setItem("dcsm.3d.panel", open ? "0" : "1");
    setOpen(!open);
  };
  const box = (key: "fences" | "masts" | "small", label: string, title: string) => (
    <label title={title}>
      <input type="checkbox" checked={s[key]} onChange={(e) => props.onChange({ [key]: e.target.checked })} /> {label}
    </label>
  );
  const turned = isCamera(camera) ? camera.rotationOrbit : 0;
  return (
    <>
      <div className="view3d-panel">
        <div className="view3d-head" onClick={toggle}>
          <strong>3D view</strong>
          {view.busy && <span className="spinner" title="Loading" />}
          <span className="spacer" />
          <span>{open ? "▾" : "▸"}</span>
        </div>
        {view.problem && (
          <p className="view3d-problem">
            Only the rough ground can be shown: forests, roads and buildings come from the map in the DCS install.
            <br />
            {view.problem}
          </p>
        )}
        {open && (
          <>
            <label
              title={
                view.hasSatellite
                  ? "The ground as in the map's satellite image in DCS"
                  : "There is no satellite image of this map to read in the DCS install"
              }
            >
              <input
                type="checkbox"
                disabled={!view.hasSatellite}
                checked={s.satellite && view.hasSatellite}
                onChange={(e) => props.onChange({ satellite: e.target.checked })}
              />{" "}
              Satellite image
            </label>
            {box("masts", "Masts, lamps, signs", "Shown up to 4 km away")}
            {box("fences", "Fences, walls, hedges", "Shown up to 3 km away")}
            {box("small", "Small things", "Cars, benches, crates, ... of the map, up to 1.5 km away")}
            <label className="slider" title={`DCS gives no height for its forests: ${FOREST_HEIGHT} m is typical, not measured`}>
              <span>Forest</span>
              <input
                type="range"
                min={0.2}
                max={1}
                step={0.05}
                disabled={!props.forest}
                value={s.forestOpacity}
                onChange={(e) => props.onChange({ forestOpacity: Number(e.target.value) })}
              />
              <span>{Math.round(s.forestOpacity * 100)}%</span>
            </label>
            <label className="slider" title="Exaggerate heights">
              <span>Heights</span>
              <input
                type="range"
                min={1}
                max={5}
                step={0.5}
                value={s.exaggeration}
                onChange={(e) => props.onChange({ exaggeration: Number(e.target.value) })}
              />
              <span>{s.exaggeration}×</span>
            </label>
            <div className="view3d-stand">
              <button className={props.picking ? "active" : undefined} onClick={props.onPick} title="Click on the map to look around from there">
                {props.picking ? "Click on the map…" : "Stand on the ground"}
              </button>
              <input
                type="number"
                min={1.5}
                step={1}
                value={s.eye}
                title="Eye height above the ground"
                onChange={(e) => Number(e.target.value) > 0 && props.onChange({ eye: Number(e.target.value) })}
              />
              m
            </div>
            <p className="note">
              Drag: move · right mouse button or Shift+drag: turn · wheel: closer · W A S D, arrow keys: fly, Q E: down, up
              (Shift: fast)
            </p>
          </>
        )}
      </div>
      <Compass
        looking={turned}
        unit={props.unit?.heading ?? null}
        onNorth={() => isCamera(camera) && props.onViewState({ ...camera, rotationOrbit: 0 } as ViewState)}
      />
      {props.unit && (
        <button
          className="view3d-face"
          title={`Turn ${props.unit.name} to ${degrees(turned)}°, the direction you look in`}
          disabled={degrees(props.unit.heading) === degrees(turned)}
          onClick={(e) => {
            // The keys go on flying the camera.
            e.currentTarget.blur();
            props.onFace(degrees(turned));
          }}
        >
          Face this way
        </button>
      )}
    </>
  );
}

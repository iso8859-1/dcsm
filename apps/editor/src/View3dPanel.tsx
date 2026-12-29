// Settings of the 3D view, and the compass, over the map.
import { useState } from "react";
import { isCamera } from "./camera3d";
import type { ViewState } from "./MapView";
import { FOREST_HEIGHT, type Settings3d, type View3d } from "./useView3d";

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
      <button
        className="view3d-compass"
        title="Look north"
        onClick={() => isCamera(camera) && props.onViewState({ ...camera, rotationOrbit: 0 } as ViewState)}
      >
        <svg viewBox="-20 -20 40 40" style={{ transform: `rotate(${-turned}deg)` }}>
          <polygon points="0,-16 5,0 -5,0" fill="#d42a35" />
          <polygon points="0,16 5,0 -5,0" fill="#8a929c" />
        </svg>
      </button>
    </>
  );
}

// The Drawings tab: tools for new drawings, the layers and their objects;
// and the properties of the selected drawing, shown on the right.
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Drawing, DrawingAt, DrawingOp, DrawingsView } from "./api";
import type * as api from "./api";
import { Field, Row, num } from "./PropertiesPanel";
import { listIcons, useIcons } from "./drawingFiles";
import { KIND_LABELS, LAYERS, STYLES, colorString, kindOf, parseColor, type Tool, type Values } from "./drawings";

const TOOLS: [Tool, string][] = [
  ["line", "Click each corner; double-click or Enter ends the line"],
  ["freehand", "Hold the mouse button and draw"],
  ["polygon", "Click each corner; double-click or Enter closes the shape"],
  ["circle", "Drag from the centre outwards"],
  ["oval", "Drag from the centre outwards"],
  ["rect", "Drag from corner to corner"],
  ["arrow", "Drag from the tail to the tip"],
  ["text", "Click where its top left corner goes"],
  ["icon", "Choose an icon, then click on the map"],
];

/// Names of the layers and sides as shown.
const LAYER_COLORS: Record<string, string> = { Red: "#dc2d2d", Blue: "#286ef0", Neutral: "#777" };
const ROLES: [string, string][] = [
  ["Pilot", "Pilots"],
  ["Instructor", "Instructors"],
  ["ForwardObserver", "JTACs / operators"],
  ["ArtilleryCommander", "Tactical commanders"],
  ["Observer", "Observers"],
  // DCS's spelling.
  ["Spectrator", "Spectators"],
];

export const sameDrawing = (a: DrawingAt | null, b: DrawingAt | null) =>
  a != null && b != null && a.layer === b.layer && a.index === b.index;

export function DrawingsPanel(props: {
  drawings: DrawingsView | null;
  selected: DrawingAt | null;
  /// Selects a drawing and centres the map on it.
  onShow: (at: DrawingAt) => void;
  tool: Tool | null;
  onTool: (t: Tool | null) => void;
  /// The layer new drawings go to.
  layer: string;
  onLayer: (l: string) => void;
  icon: string | null;
  onIcon: (file: string) => void;
  shown: boolean;
  onShown: (on: boolean) => void;
  edit: (label: string, ops: DrawingOp[]) => void;
}) {
  const { drawings, selected, tool } = props;
  const [filter, setFilter] = useState("");
  const list = useRef<HTMLDivElement>(null);
  // A drawing clicked on the map may be out of sight in the list.
  useEffect(() => {
    list.current?.querySelector("li.selected")?.scrollIntoView({ block: "nearest" });
  }, [selected?.layer, selected?.index]);
  if (!drawings) return <p className="note">Open a mission to see its drawings.</p>;
  const f = filter.trim().toLowerCase();
  const matches = (o: Drawing) => !f || o.name.toLowerCase().includes(f) || (o.text ?? "").toLowerCase().includes(f);
  return (
    <div className="drawings">
      <div className="draw-tools">
        {TOOLS.map(([t, hint]) => (
          <button key={t} className={tool === t ? "active" : undefined} title={hint} onClick={() => props.onTool(tool === t ? null : t)}>
            {KIND_LABELS[t]}
          </button>
        ))}
      </div>
      {tool && (
        <p className="draw-hint">
          {TOOLS.find(([t]) => t === tool)![1]}. Esc cancels.
        </p>
      )}
      {tool === "icon" && <IconPicker file={props.icon} onPick={props.onIcon} />}
      <label className="draw-row">
        New drawings on
        <select value={props.layer} onChange={(e) => props.onLayer(e.target.value)}>
          {LAYERS.map((l) => (
            <option key={l}>{l}</option>
          ))}
        </select>
      </label>
      <label className="draw-row" title="Only in this editor, on all tabs; nothing changes in the mission">
        <input type="checkbox" checked={props.shown} onChange={(e) => props.onShown(e.target.checked)} />
        Show drawings on the map
      </label>
      <input placeholder="Filter by name or text" value={filter} onChange={(e) => setFilter(e.target.value)} />
      <div ref={list}>
        {[...drawings.layers].reverse().map((l) => {
          // The top one first, as they lie on the map.
          const objects = l.objects.map((o, index) => ({ o, index })).filter(({ o }) => matches(o)).reverse();
          return (
            <details key={l.name} open>
              <summary>
                <input
                  type="checkbox"
                  checked={l.visible}
                  title="Show this layer in the mission editor (saved in the mission; players still see it)"
                  onClick={(e) => e.stopPropagation()}
                  onChange={(e) =>
                    props.edit(`${e.target.checked ? "Show" : "Hide"} layer ${l.name}`, [
                      { op: "layer", layer: l.name, visible: e.target.checked },
                    ])
                  }
                />{" "}
                <span style={{ color: LAYER_COLORS[l.name] }}>{l.name}</span> ({l.objects.length})
              </summary>
              <ul>
                {objects.map(({ o, index }) => {
                  const at = { layer: l.name, index, name: o.name };
                  return (
                    <li
                      key={index}
                      className={[sameDrawing(selected, at) ? "selected" : "", o.visible === false ? "off" : ""].join(" ")}
                      onClick={() => props.onShow(at)}
                      title={o.text ?? o.name}
                    >
                      <span className="name">{o.name}</span>
                      <span className="type">{KIND_LABELS[kindOf(o)]}</span>
                    </li>
                  );
                })}
              </ul>
            </details>
          );
        })}
      </div>
      <details>
        <summary title="Whose F10 map does not show the Red, Blue and Neutral layers">Hidden on the F10 map</summary>
        <table className="f10">
          <thead>
            <tr>
              <th />
              {["Red", "Blue", "Neutral"].map((s) => (
                <th key={s}>{s}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {ROLES.map(([role, label]) => (
              <tr key={role}>
                <td>{label}</td>
                {["Red", "Blue", "Neutral"].map((side) => (
                  <td key={side}>
                    <input
                      type="checkbox"
                      checked={!!drawings.hidden?.[role]?.[side]}
                      onChange={(e) =>
                        props.edit("Drawings on the F10 map", [{ op: "hide", role, side, hidden: e.target.checked }])
                      }
                    />
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </details>
    </div>
  );
}

function IconPicker(props: { file: string | null; onPick: (file: string) => void }) {
  const [icons, setIcons] = useState<api.DrawingIcon[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    listIcons().then(setIcons, (e) => setError(String(e)));
  }, []);
  const urls = useIcons(icons.map((i) => ({ file: i.file, color: "0xffffffff" })));
  if (error) return <p className="note">DCS's icons: {error}</p>;
  return (
    <div className="icon-grid">
      {icons.map((i) => (
        <button key={i.file} title={i.hint} className={i.file === props.file ? "active" : undefined} onClick={() => props.onPick(i.file)}>
          <img src={urls[`${i.file}|0xffffffff`]} alt={i.hint} />
        </button>
      ))}
    </div>
  );
}

/// An input that applies when a choice is made (the browser's `change`),
/// not on every step while the colour dialog or slider is used.
function Applied(props: { type: "color" | "range"; value: string; title: string; onApply: (v: string) => void; onStep?: (v: string) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  const apply = useRef(props.onApply);
  apply.current = props.onApply;
  useEffect(() => {
    const el = ref.current!;
    const done = () => apply.current(el.value);
    el.addEventListener("change", done);
    return () => el.removeEventListener("change", done);
  }, []);
  useEffect(() => {
    ref.current!.value = props.value;
  }, [props.value]);
  return <input ref={ref} type={props.type} min={0} max={100} defaultValue={props.value} title={props.title} />;
}

export function ColorRow(props: { label: string; value: string | undefined; onApply: (v: string) => void }) {
  const c = parseColor(props.value);
  const hex = "#" + colorString(c).slice(2, 8);
  return (
    <Row label={props.label}>
      <span className="color">
        <Applied
          type="color"
          value={hex}
          title="Colour"
          onApply={(v) => props.onApply(colorString([...parseColor("0x" + v.slice(1) + "00").slice(0, 3), c[3]] as typeof c))}
        />
        <Applied
          type="range"
          value={String(Math.round((c[3] / 255) * 100))}
          title="Opacity: left is see-through"
          onApply={(v) => props.onApply(colorString([c[0], c[1], c[2], (Number(v) / 100) * 255]))}
        />
        <span className="suffix">{Math.round((c[3] / 255) * 100)}%</span>
      </span>
    </Row>
  );
}

export function DrawingProperties(props: {
  at: DrawingAt;
  drawing: Drawing;
  /// Objects in its layer.
  count: number;
  /// Just made: a text is typed at once.
  fresh: boolean;
  edit: (label: string, ops: DrawingOp[]) => void;
  onError: (m: string) => void;
}) {
  const { at, drawing: o, edit } = props;
  const kind = kindOf(o);
  const set = (values: Values) => edit(`Change ${o.name}`, [{ op: "set", at, values }]);
  const number = (label: string, key: keyof Drawing, suffix?: string, digits = 0): ReactNode => (
    <Row label={label}>
      <Field
        number
        value={String(Math.round(Number(o[key] ?? 0) * 10 ** digits) / 10 ** digits)}
        suffix={suffix}
        onApply={(t) => {
          const v = num(t, props.onError);
          if (v != null) set({ [key]: v } as Values);
        }}
      />
    </Row>
  );
  const styled = o.primitiveType === "Line" || o.primitiveType === "Polygon";
  const move = (to: number | null, layer = at.layer) => edit(`Reorder ${o.name}`, [{ op: "move", at, layer, to }]);
  return (
    <div className="props drawing-props">
      <h3>{KIND_LABELS[kind]}</h3>
      <Row label="Name">
        <Field value={o.name} onApply={(name) => set({ name })} />
      </Row>
      {kind === "text" && <TextField key={`${at.layer}/${at.index}/${at.name}`} text={o.text ?? ""} fresh={props.fresh} onApply={(text) => set({ text })} />}
      <Row label="Layer">
        <select
          value={at.layer}
          onChange={(e) => edit(`Move ${o.name} to ${e.target.value}`, [{ op: "move", at, layer: e.target.value, to: null }])}
        >
          {LAYERS.map((l) => (
            <option key={l}>{l}</option>
          ))}
        </select>
      </Row>
      <Row label="Visible" title="Off: hidden in the mission editor">
        <input type="checkbox" checked={o.visible !== false} onChange={(e) => set({ visible: e.target.checked })} />
      </Row>
      <Row label="In the planner" title="Shown to players in DCS's mission planner">
        <input type="checkbox" checked={!o.hiddenOnPlanner} onChange={(e) => set({ hiddenOnPlanner: !e.target.checked })} />
      </Row>
      <ColorRow label={kind === "text" ? "Text" : kind === "icon" ? "Colour" : "Line"} value={o.colorString} onApply={(v) => set({ colorString: v })} />
      {(o.primitiveType === "Polygon" || kind === "text") && (
        <ColorRow label="Fill" value={o.fillColorString} onApply={(v) => set({ fillColorString: v })} />
      )}
      {styled && (
        <Row label="Style">
          <select
            value={o.style}
            onChange={(e) => {
              // DCS gives each style its own thickness: a thin pattern is a blur.
              const thickness = STYLES.find(([s]) => s === e.target.value)![2];
              const patterned = e.target.value !== "solid" && (o.thickness ?? 0) < thickness;
              set({ style: e.target.value, ...(patterned ? { thickness } : {}) });
            }}
          >
            {STYLES.map(([s, name]) => (
              <option key={s} value={s}>
                {name}
              </option>
            ))}
          </select>
        </Row>
      )}
      {styled && number("Thickness", "thickness", "px")}
      {kind === "text" && number("Font size", "fontSize", "px")}
      {kind === "text" && number("Border", "borderThickness", "px")}
      {kind === "circle" && number("Radius", "radius", "m")}
      {kind === "oval" && number("Half height", "r1", "m")}
      {kind === "oval" && number("Half width", "r2", "m")}
      {kind === "rect" && number("Height", "height", "m")}
      {kind === "rect" && number("Width", "width", "m")}
      {kind === "arrow" && number("Length", "length", "m")}
      {kind === "icon" && (
        <Row label="Size">
          <select value={o.scale ?? 1} onChange={(e) => set({ scale: Number(e.target.value) })}>
            {[...new Set([1, 2, 3, 4, 5, o.scale ?? 1])].sort().map((s) => (
              <option key={s} value={s}>
                {s}×
              </option>
            ))}
          </select>
        </Row>
      )}
      {kind === "arrow" ? (
        <Row label="Heading" title="Where it points">
          <Field
            number
            value={String(Math.round(((((o.angle ?? 0) + 90) % 360) + 360) % 360))}
            suffix="°"
            onApply={(t) => {
              const v = num(t, props.onError);
              if (v != null) set({ angle: (((v - 90) % 360) + 360) % 360 });
            }}
          />
        </Row>
      ) : (
        o.angle != null && number("Angle", "angle", "°", 1)
      )}
      {o.primitiveType === "Line" && (
        <Row label="Closed" title="Joins the end to the start">
          <input type="checkbox" checked={!!o.closed} onChange={(e) => set({ closed: e.target.checked })} />
        </Row>
      )}
      {number("North (x)", "mapX", "m")}
      {number("East (y)", "mapY", "m")}
      {kind === "icon" && <IconPicker file={o.file ?? null} onPick={(file) => set({ file })} />}
      <div className="actions">
        <button disabled={at.index >= props.count - 1} onClick={() => move(null)} title="In its layer">
          To front
        </button>
        <button disabled={at.index === 0} onClick={() => move(0)} title="In its layer">
          To back
        </button>
        <button disabled={at.index >= props.count - 1} onClick={() => move(at.index + 1)}>
          Up
        </button>
        <button disabled={at.index === 0} onClick={() => move(at.index - 1)}>
          Down
        </button>
      </div>
      <div className="actions">
        <button
          onClick={() => {
            const { mapX, mapY } = o;
            const step = Math.max(200, (o.radius ?? o.width ?? o.length ?? o.r2 ?? 0) / 4);
            edit(`Duplicate ${o.name}`, [{ op: "add", layer: at.layer, object: { ...o, mapX: mapX - step, mapY: mapY + step } }]);
          }}
        >
          Duplicate
        </button>
        <button onClick={() => edit(`Delete ${o.name}`, [{ op: "delete", at }])}>Delete</button>
      </div>
      {(kind === "line" || kind === "polygon" || kind === "freehand") && (
        <p className="note hint">Drag a corner to move it, a small dot to add one. Click a corner and press Delete to remove it.</p>
      )}
    </div>
  );
}

function TextField(props: { text: string; fresh: boolean; onApply: (t: string) => void }) {
  const [text, setText] = useState(props.text);
  useEffect(() => setText(props.text), [props.text]);
  const ref = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (props.fresh) ref.current?.select();
  }, [props.fresh]);
  return (
    <textarea
      ref={ref}
      value={text}
      rows={Math.min(8, Math.max(2, text.split("\n").length + 1))}
      title="Applied when you leave the field, or with Ctrl+Enter"
      onChange={(e) => setText(e.target.value)}
      onBlur={() => text !== props.text && props.onApply(text)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.ctrlKey) ref.current?.blur();
        if (e.key === "Escape") {
          setText(props.text);
          setTimeout(() => ref.current?.blur());
        }
      }}
    />
  );
}

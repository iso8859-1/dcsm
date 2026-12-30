// The Zones tab: the mission's trigger zones and tools for new ones; and the
// properties of the selected zone, shown on the right.
import { useEffect, useMemo, useRef, useState } from "react";
import type { Group, Zone, ZoneOp, ZoneValues, ZonesView } from "./api";
import { ColorRow } from "./DrawingsPanel";
import { Field, Row, num } from "./PropertiesPanel";
import { zoneColor, zoneRgba } from "./zones";

export type ZoneTool = "circle" | "polygon";
const TOOLS: [ZoneTool, string, string][] = [
  ["circle", "Circle", "Drag from the centre outwards"],
  ["polygon", "Four corners", "Click the four corners, in order around the area"],
];

export function ZonesPanel(props: {
  zones: ZonesView | null;
  error: string | null;
  selected: number | null;
  /// Selects a zone and centres the map on it.
  onShow: (z: Zone) => void;
  tool: ZoneTool | null;
  onTool: (t: ZoneTool | null) => void;
  shown: boolean;
  onShown: (on: boolean) => void;
}) {
  const { zones, selected, tool } = props;
  const [filter, setFilter] = useState("");
  const list = useRef<HTMLUListElement>(null);
  // A zone clicked on the map may be out of sight in the list.
  useEffect(() => {
    list.current?.querySelector("li.selected")?.scrollIntoView({ block: "nearest" });
  }, [selected]);
  if (props.error) return <p className="note">Trigger zones cannot be read: {props.error}</p>;
  if (!zones) return <p className="note">Open a mission to see its trigger zones.</p>;
  const f = filter.trim().toLowerCase();
  const matching = zones.zones.filter((z) => !f || z.name.toLowerCase().includes(f) || z.triggers.some((t) => t.toLowerCase().includes(f)));
  return (
    <div className="drawings zones">
      <div className="draw-tools two">
        {TOOLS.map(([t, label, hint]) => (
          <button key={t} className={tool === t ? "active" : undefined} title={hint} onClick={() => props.onTool(tool === t ? null : t)}>
            {label}
          </button>
        ))}
      </div>
      {tool && <p className="draw-hint">{TOOLS.find(([t]) => t === tool)![2]}. Esc cancels.</p>}
      <label className="draw-row" title="Only in this editor, on all tabs; nothing changes in the mission">
        <input type="checkbox" checked={props.shown} onChange={(e) => props.onShown(e.target.checked)} />
        Show zones on the map
      </label>
      <input placeholder="Filter by name or trigger" value={filter} onChange={(e) => setFilter(e.target.value)} />
      <ul ref={list}>
        {matching.map((z) => (
          <li
            key={z.id}
            className={[z.id === selected ? "selected" : "", z.hidden ? "off" : ""].join(" ")}
            onClick={() => props.onShow(z)}
            title={z.triggers.length ? `Used by ${z.triggers.join(", ")}` : "Not used by any trigger"}
          >
            <span className="name">{z.name}</span>
            <span className="type">{z.shape === "circle" ? distance(z.radius) : "4 corners"}</span>
          </li>
        ))}
      </ul>
      {zones.zones.length === 0 && <p className="note">No trigger zones yet.</p>}
    </div>
  );
}

const distance = (m: number) => (m < 1000 ? `${Math.round(m)} m` : `${Math.round(m / 100) / 10} km`);

export function ZoneProperties(props: {
  zone: Zone;
  groups: Group[];
  edit: (label: string, ops: ZoneOp[]) => void;
  onError: (m: string) => void;
}) {
  const { zone: z, edit } = props;
  const set = (values: ZoneValues) => edit(`Change ${z.name}`, [{ op: "set", id: z.id, values }]);
  const units = useMemo(
    () => props.groups.flatMap((g) => g.units.map((u) => ({ id: u.id, name: u.name }))).sort((a, b) => a.name.localeCompare(b.name)),
    [props.groups],
  );
  const number = (label: string, key: "radius" | "north" | "east", least?: number) => (
    <Row label={label}>
      <Field
        number
        value={String(Math.round(z[key]))}
        suffix="m"
        onApply={(t) => {
          const v = num(t, props.onError);
          if (v == null) return;
          if (least != null && v < least) return props.onError(`${label}: at least ${least} m`);
          set({ [key]: v });
        }}
      />
    </Row>
  );
  const properties = (change: (p: Zone["properties"]) => void) => {
    const p = z.properties.map((x) => ({ ...x }));
    change(p);
    set({ properties: p });
  };
  return (
    <div className="props drawing-props zone-props">
      <h3>Trigger zone</h3>
      <Row label="Name">
        <Field value={z.name} onApply={(name) => set({ name })} />
      </Row>
      <Row label="Shape">
        <select value={z.shape} onChange={(e) => set({ shape: e.target.value as Zone["shape"] })}>
          <option value="circle">Circle</option>
          <option value="quad">Four corners</option>
        </select>
      </Row>
      {z.shape === "circle" && number("Radius", "radius", 5)}
      {number("North (x)", "north")}
      {number("East (y)", "east")}
      <ColorRow label="Colour" value={zoneColor(z.color)} onApply={(v) => set({ color: zoneRgba(v) })} />
      <Row label="Hidden" title="Not shown on the mission editor's map; the zone still works">
        <input type="checkbox" checked={z.hidden} onChange={(e) => set({ hidden: e.target.checked })} />
      </Row>
      <Row label="Moves with" title="The zone keeps its place relative to this unit, in the mission too">
        <select
          value={z.link ?? ""}
          onChange={(e) =>
            edit(`Link ${z.name}`, [{ op: "link", id: z.id, unit: e.target.value === "" ? null : Number(e.target.value) }])
          }
        >
          <option value="">No unit</option>
          {units.map((u) => (
            <option key={u.id} value={u.id}>
              {u.name}
            </option>
          ))}
        </select>
      </Row>
      <h3 title="Names and values that scripts can read from the zone">Properties</h3>
      {z.properties.map((p, i) => (
        <div className="zone-property" key={i}>
          <Field value={p.key} placeholder="Name" onApply={(key) => properties((l) => (l[i].key = key))} />
          <Field value={p.value} placeholder="Value" onApply={(value) => properties((l) => (l[i].value = value))} />
          <button title="Remove" onClick={() => properties((l) => l.splice(i, 1))}>
            ×
          </button>
        </div>
      ))}
      <div className="actions">
        <button onClick={() => properties((l) => l.push({ key: `PROPERTY_${l.length + 1}`, value: "" }))}>Add property</button>
      </div>
      <h3>Used by</h3>
      {z.triggers.length + z.scripts.length === 0 && <p className="note">No trigger or script.</p>}
      <ul className="zone-users">
        {z.triggers.map((t) => (
          <li key={`t ${t}`}>Trigger: {t}</li>
        ))}
        {z.scripts.map((s) => (
          <li key={`s ${s}`}>Script: {s}</li>
        ))}
      </ul>
      {z.scripts.length > 0 && <p className="note hint">Scripts find a zone by its name: change it there too.</p>}
      <div className="actions">
        <button
          onClick={() => {
            const { name, shape, radius, color, hidden, properties } = z;
            const reach = shape === "circle" ? radius : Math.max(...z.points.map((p) => p[0])) - z.east;
            const by = Math.max(200, reach / 2);
            const at =
              shape === "circle"
                ? { east: z.east + by, north: z.north - by }
                : { points: z.points.map(([e, n]): [number, number] => [e + by, n - by]) };
            edit(`Duplicate ${name}`, [{ op: "add", values: { name, shape, radius, color, hidden, properties, ...at } }]);
          }}
        >
          Duplicate
        </button>
        <button
          disabled={z.triggers.length > 0}
          title={z.triggers.length > 0 ? "Triggers use this zone: change those first" : undefined}
          onClick={() => edit(`Delete ${z.name}`, [{ op: "delete", id: z.id }])}
        >
          Delete
        </button>
      </div>
      <p className="note hint">
        Drag the zone to move it, or a white handle to change {z.shape === "circle" ? "its radius" : "a corner"}. Players do not see zones.
      </p>
    </div>
  );
}

// Fuel, countermeasures and weapons of an aircraft: a summary for the
// properties panel, and the editor over the map.
import { useEffect, useMemo, useState } from "react";
import * as api from "./api";
import type { Group, LoadoutOptions, LoadoutWeight, Payload, PayloadChange, Store } from "./api";
import { Field, num } from "./PropertiesPanel";

const LB = 0.45359237;

/// What each type can carry: large, and the same until the next import.
const cache = new Map<string, Promise<LoadoutOptions>>();
export const forgetLoadouts = () => cache.clear();

function useOptions(type: string | undefined, onError: (m: string) => void): LoadoutOptions | null {
  const [loaded, setLoaded] = useState<{ type: string; options: LoadoutOptions } | null>(null);
  useEffect(() => {
    if (!type) return;
    let live = true;
    let p = cache.get(type);
    if (!p) {
      p = api.loadoutOptions(type);
      p.catch(() => cache.delete(type));
      cache.set(type, p);
    }
    p.then(
      (options) => live && setLoaded({ type, options }),
      (e) => live && onError(String(e)),
    );
    return () => {
      live = false;
    };
  }, [type]);
  return loaded && loaded.type === type ? loaded.options : null;
}

const same = (a: Payload | null, b: Payload | null) => JSON.stringify(a) === JSON.stringify(b);

/// Names of what hangs on the pylons, equal ones counted.
function carried(p: Payload, stores: Record<string, Store>): [string, number][] {
  const n = new Map<string, number>();
  for (const id of Object.values(p.pylons)) {
    if (stores[id]?.clean) continue;
    const name = stores[id]?.name ?? id;
    n.set(name, (n.get(name) ?? 0) + 1);
  }
  return [...n];
}

const mass = (kg: number, metric: boolean) =>
  `${Math.round(metric ? kg : kg / LB).toLocaleString("en-US")} ${metric ? "kg" : "lb"}`;

export function LoadoutSummary(props: {
  group: Group;
  unitIndex: number;
  metric: boolean;
  onOpen: () => void;
  onChange: (units: number[], change: PayloadChange) => void;
  onError: (m: string) => void;
}) {
  const { group: g, unitIndex } = props;
  const unit = g.units[unitIndex];
  const options = useOptions(unit?.type, props.onError);
  const p = unit?.payload;
  const list = p ? carried(p, options?.stores ?? {}) : [];
  const max = options?.data?.max_fuel;
  const others = g.units.some((u) => u.type === unit.type && !same(u.payload, p ?? null));
  return (
    <div className="loadout-summary">
      <div className="row">
        <span className="label">Loadout</span>
        <span className="value">
          {p?.fuel == null ? "" : max ? `${Math.round((p.fuel / max) * 100)}% fuel` : `${mass(p.fuel, props.metric)} fuel`}
        </span>
        <button className="pick" onClick={props.onOpen}>
          Edit…
        </button>
      </div>
      <ul>
        {list.map(([name, n]) => (
          <li key={name}>
            {n > 1 && `${n} × `}
            {name}
          </li>
        ))}
        {list.length === 0 && <li className="none">No weapons or pods</li>}
      </ul>
      {others && (
        <button className="copy" onClick={() => props.onChange([], { copy_from: unitIndex })} title="Fuel, countermeasures and weapons">
          Copy to the whole flight
        </button>
      )}
    </div>
  );
}

/// The choices of one pylon, by category.
function Stores(props: { ids: string[]; stores: Record<string, Store>; metric: boolean }) {
  const groups = useMemo(() => {
    const out = new Map<string, Store[]>();
    for (const id of props.ids) {
      const s = props.stores[id] ?? { id, name: id, category: "Other", weight: 0, fuel: 0, clean: false };
      const list = out.get(s.category) ?? [];
      list.push(s);
      out.set(s.category, list);
    }
    for (const l of out.values()) l.sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
    return [...out].sort(([a], [b]) => a.localeCompare(b));
  }, [props.ids, props.stores]);
  return groups.map(([category, list]) => (
    <optgroup key={category} label={category}>
      {list.map((s) => (
        <option key={s.id} value={s.id}>
          {s.name}
          {s.weight > 0 ? ` (${mass(s.weight, props.metric)})` : ""}
        </option>
      ))}
    </optgroup>
  ));
}

export function LoadoutPanel(props: {
  group: Group;
  unitIndex: number;
  metric: boolean;
  onSelectUnit: (i: number) => void;
  /// Changes some units; none: all.
  onChange: (units: number[], change: PayloadChange) => void;
  onError: (m: string) => void;
  onClose: () => void;
}) {
  const { group: g, metric } = props;
  const index = Math.max(0, Math.min(props.unitIndex, g.units.length - 1));
  const unit = g.units[index];
  const p = unit.payload;
  const options = useOptions(unit.type, props.onError);
  const equal = g.units.every((u) => u.type === unit.type && same(u.payload, p));
  const [whole, setWhole] = useState(equal);
  // Another group: flights with one loadout keep it.
  useEffect(() => setWhole(equal), [g.file]);
  const [weight, setWeight] = useState<LoadoutWeight | null>(null);
  const key = JSON.stringify(p);
  useEffect(() => {
    let live = true;
    api.loadoutWeight(g.file, index).then(
      (w) => live && setWeight(w),
      () => live && setWeight(null),
    );
    return () => {
      live = false;
    };
  }, [g.file, index, key, unit.type]);
  const [fuel, setFuel] = useState<number | null>(null);
  useEffect(() => setFuel(null), [key, index, g.file]);

  const change = (c: PayloadChange) => props.onChange(whole ? [] : [index], c);
  const data = options?.data;
  const max = data?.max_fuel ?? null;
  const percent = fuel ?? (max && p?.fuel != null ? Math.round((p.fuel / max) * 100) : 0);
  const applyFuel = () => fuel != null && max && change({ fuel: (max * fuel) / 100 });
  const presets = useMemo(() => {
    const fits = (t: string[]) => g.task != null && t.includes(g.task);
    const l = [...(options?.presets ?? [])].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
    return [
      { label: "Your own", list: l.filter((x) => x.own) },
      { label: `For ${g.task}`, list: l.filter((x) => !x.own && fits(x.tasks)) },
      { label: "Others", list: l.filter((x) => !x.own && !fits(x.tasks)) },
    ].filter((x) => x.list.length > 0);
  }, [options, g.task]);
  // The one that is loaded, if any.
  const pylonKey = (x: Record<string, string>) =>
    Object.entries(x)
      .sort(([a], [b]) => Number(a) - Number(b))
      .join();
  const current = p && options?.presets.find((x) => pylonKey(x.pylons) === pylonKey(p.pylons));
  const pylons = options?.known
    ? options.pylons
    : Object.keys(p?.pylons ?? {}).map((n) => ({ number: Number(n), name: n, stores: [] as string[] }));
  const heavy = weight?.max != null && weight.total > weight.max;

  const count = (k: "chaff" | "flare" | "gun", suffix?: string) => (
    <Field
      number
      value={String(p?.[k] ?? 0)}
      suffix={suffix}
      onApply={(t) => {
        const v = num(t, props.onError);
        if (v != null) change({ [k]: Math.round(v) });
      }}
    />
  );
  return (
    <div className="los-panel loadout-panel props">
      <div className="los-head">
        <strong>Loadout: {unit.type}</strong>
        <button onClick={props.onClose} title="Close">
          ✕
        </button>
      </div>
      {g.units.length > 1 && (
        <div className="row">
          <select value={index} onChange={(e) => props.onSelectUnit(Number(e.target.value))}>
            {g.units.map((u, i) => (
              <option key={i} value={i}>
                {i + 1}. {u.name}
              </option>
            ))}
          </select>
          <label title="Changes made here apply to all aircraft of the group">
            <input type="checkbox" checked={whole} onChange={(e) => setWhole(e.target.checked)} /> Change the whole flight
          </label>
        </div>
      )}
      {!options ? (
        <p className="note">Reading what it can carry…</p>
      ) : (
        <>
          {!options.known && (
            <p className="note warn">
              What each pylon takes is not known yet. In the DCS exports menu, install or update the dcsm hook, then make, fly and
              import an overview mission. Until then only ready-made loadouts can be chosen, and weapons show DCS's ids.
            </p>
          )}
          <div className="row">
            <span className="label">Ready-made</span>
            <select
              value={current?.name ?? ""}
              disabled={presets.length === 0}
              onChange={(e) => e.target.value && change({ preset: e.target.value })}
            >
              <option value="">{presets.length ? "Choose a loadout…" : "None for this type"}</option>
              {presets.map((x) => (
                <optgroup key={x.label} label={x.label}>
                  {x.list.map((l) => (
                    <option key={l.name}>{l.name}</option>
                  ))}
                </optgroup>
              ))}
            </select>
          </div>
          <div className="pylons">
            {pylons.map((y) => {
              const id = p?.pylons[y.number] ?? "";
              return (
                <div className={id ? "row" : "row empty"} key={y.number}>
                  <span className="label" title={`Pylon ${y.number}`}>
                    {y.name}
                  </span>
                  <select value={id} onChange={(e) => change({ pylons: { [y.number]: e.target.value || null } })}>
                    <option value="">—</option>
                    {id && !y.stores.includes(id) && <option value={id}>{options.stores[id]?.name ?? id}</option>}
                    <Stores ids={y.stores} stores={options.stores} metric={metric} />
                  </select>
                </div>
              );
            })}
            {pylons.length === 0 && <p className="note">It carries nothing on pylons.</p>}
          </div>
          <div className="actions">
            <button disabled={Object.keys(p?.pylons ?? {}).length === 0} onClick={() => change({ clear: true })}>
              Remove all weapons
            </button>
          </div>
          <div className="row">
            <span className="label">Fuel</span>
            {max ? (
              <>
                <input
                  type="range"
                  min={0}
                  max={100}
                  value={percent}
                  onChange={(e) => setFuel(Number(e.target.value))}
                  onPointerUp={applyFuel}
                  onKeyUp={applyFuel}
                  onBlur={applyFuel}
                />
                <span className="fuel">
                  {percent}% · {mass(fuel != null ? (max * fuel) / 100 : (p?.fuel ?? 0), metric)}
                </span>
              </>
            ) : (
              <Field
                number
                value={p?.fuel == null ? "" : String(Math.round(metric ? p.fuel : p.fuel / LB))}
                suffix={metric ? "kg" : "lb"}
                onApply={(t) => {
                  const v = num(t, props.onError);
                  if (v != null) change({ fuel: metric ? v : v * LB });
                }}
              />
            )}
          </div>
          <div className="row">
            <span className="label" title={data?.charges ? "They share the dispensers: more of one leaves less room for the other" : undefined}>
              Chaff, flares
            </span>
            {count("chaff")}
            {count("flare")}
          </div>
          {(data?.gun ?? true) && (
            <div className="row">
              <span className="label">Gun</span>
              {count("gun", "%")}
              {data && data.ammo_types.length > 1 && (
                <select
                  value={p?.ammo_type ?? ""}
                  onChange={(e) => e.target.value && change({ ammo_type: Number(e.target.value) })}
                >
                  {p?.ammo_type == null && <option value="">DCS's default ammunition</option>}
                  {data.ammo_types.map((a, i) => (
                    <option key={i} value={i + 1}>
                      {a}
                    </option>
                  ))}
                </select>
              )}
            </div>
          )}
          {weight && (
            <p className={heavy ? "note small warn" : "note small"}>
              Weight {mass(weight.total, metric)}
              {weight.max != null && ` of ${mass(weight.max, metric)}${heavy ? ": too heavy to take off" : ""}`} · stores{" "}
              {mass(weight.stores, metric)} · fuel with tanks {mass(weight.fuel, metric)}
            </p>
          )}
          <p className="note small">Fuzes and laser codes: DCS's defaults, or those of a ready-made loadout.</p>
        </>
      )}
    </div>
  );
}

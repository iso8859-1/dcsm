// The attacks at a waypoint: add, change, remove.
import { useEffect, useState } from "react";
import * as api from "./api";
import type { Airbase, Attack, AttackKind, AttackOptions, AttackView, Group, MapPick, Waypoint } from "./api";
import { attackTarget } from "./attacks";
import { Field, Row, num } from "./PropertiesPanel";

const FT = 0.3048;
const NM = 1852;

const EMPTY: Attack = {
  kind: "bombing",
  east: null,
  north: null,
  radius: null,
  airbase: null,
  target_group: null,
  target_unit: null,
  weapon: null,
  expend: null,
  passes: null,
  group_attack: false,
  direction: null,
  altitude: null,
  dive: false,
  targets: [],
  rounds: null,
};
const EXPEND = ["One", "Two", "Four", "Quarter", "Half", "All"];

/// What the group can attack with and what its main task allows; again when
/// that changes.
export function useAttackOptions(g: Group): AttackOptions | null {
  const [options, setOptions] = useState<{ key: string; value: AttackOptions } | null>(null);
  const key = [g.file, g.task, g.units[0]?.type].join("|");
  useEffect(() => {
    let live = true;
    api.attackOptions(g.file).then(
      (value) => live && setOptions({ key, value }),
      () => live && setOptions(null),
    );
    return () => {
      live = false;
    };
  }, [g.file, key]);
  return options?.key === key ? options.value : null;
}

const plain = (v: AttackView): Attack =>
  Object.fromEntries(Object.keys(EMPTY).map((k) => [k, v[k as keyof Attack]])) as unknown as Attack;

export function AttackEditor(props: {
  group: Group;
  waypoint: Waypoint;
  options: AttackOptions | null;
  groups: Group[];
  airbases: Airbase[];
  metric: boolean;
  onSet: (entry: number | null, a: Attack | null) => void;
  /// Choosing something on the map: what the next click does.
  pick: MapPick | null;
  onPick: (p: MapPick | null) => void;
  onError: (m: string) => void;
}) {
  const { group: g, waypoint: wp, options, metric } = props;
  const enemies = props.groups.filter((x) => x.side !== g.side && x.units.length > 0);
  const fields = airfields(props.airbases);

  if (!options || (options.kinds.length === 0 && wp.attacks.length === 0)) return null;
  const label = (k: string) => options.kinds.find((x) => x.key === k)?.label ?? k;

  /// Lets the user click a target; `save` gets the attack with it.
  const choose = (a: Attack, save: (a: Attack) => void) => {
    const unit = a.kind === "attack_group" || a.kind === "attack_unit";
    props.onPick({
      text: unit ? "Click an enemy unit on the map" : "Click the target on the map",
      onClick: (east, north, hit) => {
        if (!unit) save({ ...a, east, north });
        else if (!hit || hit.group.side === g.side) return "Click a unit of the other side";
        else if (a.kind === "attack_unit") save({ ...a, target_unit: hit.unit.id });
        else if (hit.group.category === "static") return "For a static object choose Attack a unit";
        else save({ ...a, target_group: hit.group.id });
        return null;
      },
    });
  };
  const add = (kind: AttackKind) => {
    const a = { ...EMPTY, kind };
    if (kind !== "bombing_runway") return choose(a, (x) => props.onSet(null, x));
    // The nearest airfield; another one can be chosen then.
    const far = (b: Airbase) => Math.hypot(b.east - wp.east, b.north - wp.north);
    const near = [...fields].sort((x, y) => far(x) - far(y))[0];
    if (!near) return props.onError("No airfields known for this map: read it with Read map");
    props.onSet(null, { ...a, airbase: near.id, group_attack: true });
  };

  return (
    <div className="wp-attacks">
      {wp.attacks.map((v) => {
        const a = plain(v);
        const set = (p: Partial<Attack>) => props.onSet(v.entry, { ...a, ...p });
        const point = a.kind === "bombing" || a.kind === "engage_in_zone" || a.kind === "fire_at_point";
        const bombs = a.kind !== "engage_in_zone" && a.kind !== "fire_at_point";
        const target = attackTarget(v, props.groups, props.airbases);
        const weapons = options.weapons[target?.what ?? "point"] ?? [];
        /// A number in display units; empty gives null.
        const number = (key: keyof Attack, unit: number, suffix: string, empty: string, digits = 0) => (
          <Field
            number
            value={a[key] == null ? "" : String(Number(((a[key] as number) / unit).toFixed(digits)))}
            placeholder={empty}
            suffix={suffix}
            onApply={(t) => {
              if (t.trim() === "") return set({ [key]: null });
              const n = num(t, props.onError);
              if (n != null) set({ [key]: n * unit });
            }}
          />
        );
        const pickButton = (
          <button
            className="pick"
            title="Choose the target on the map"
            onClick={(e) => {
              e.preventDefault();
              choose(a, (x) => props.onSet(v.entry, x));
            }}
          >
            {point && a.east != null && a.north != null ? `x ${Math.round(a.north)} y ${Math.round(a.east)}` : "Choose on map"}
          </button>
        );
        return (
          <div key={v.entry} className="attack">
            <div className="attack-head">
              <b>{label(a.kind)}</b>
              <button onClick={() => props.onSet(v.entry, null)} title="Remove this attack">
                Remove
              </button>
            </div>
            {v.unsuited && (
              <p className="note hint warn">
                DCS does not allow this with main task {g.task ?? "none"}
                {needs(options, a.kind)}. Change the group's main task.
              </p>
            )}
            {!v.enabled && <p className="note hint">Switched off in the DCS mission editor.</p>}
            {v.conditional && <p className="note hint">It has start or stop conditions; they stay as set in the DCS mission editor.</p>}
            {point && (
              <Row label="Target">
                {pickButton}
              </Row>
            )}
            {a.kind === "bombing_runway" && (
              <Row label="Airfield">
                <select value={a.airbase ?? ""} onChange={(e) => set({ airbase: Number(e.target.value) })}>
                  {!fields.some((b) => b.id === a.airbase) && <option value={a.airbase ?? ""}>unknown ({a.airbase ?? "none"})</option>}
                  {fields.map((b) => (
                    <option key={b.id} value={b.id}>
                      {b.name}
                    </option>
                  ))}
                </select>
              </Row>
            )}
            {a.kind === "attack_group" && (
              <Row label="Target">
                <select value={a.target_group ?? ""} onChange={(e) => set({ target_group: Number(e.target.value) })}>
                  {!target && <option value={a.target_group ?? ""}>missing (id {a.target_group ?? "none"})</option>}
                  {enemies
                    .filter((x) => x.category !== "static")
                    .map((x) => (
                      <option key={x.id} value={x.id}>
                        {x.name}
                      </option>
                    ))}
                </select>
                {pickButton}
              </Row>
            )}
            {a.kind === "attack_unit" && (
              <Row label="Target">
                <select value={a.target_unit ?? ""} onChange={(e) => set({ target_unit: Number(e.target.value) })}>
                  {!target && <option value={a.target_unit ?? ""}>missing (id {a.target_unit ?? "none"})</option>}
                  {enemies.map((x) => (
                    <optgroup key={x.file} label={x.name}>
                      {x.units.map((u) => (
                        <option key={u.id} value={u.id}>
                          {u.name}
                        </option>
                      ))}
                    </optgroup>
                  ))}
                </select>
                {pickButton}
              </Row>
            )}
            {a.kind === "engage_in_zone" && (
              <>
                <Row label="Radius">{number("radius", metric ? 1000 : NM, metric ? "km" : "nm", metric ? "5" : "2.7", 1)}</Row>
                <Classes options={options} chosen={a.targets} onChange={(targets) => set({ targets })} />
              </>
            )}
            {a.kind !== "engage_in_zone" && (
              <Row label="Weapon">
                <select
                  value={a.weapon ?? ""}
                  onChange={(e) => set({ weapon: e.target.value || null, ...(e.target.value ? {} : { expend: null }) })}
                >
                  <option value="">Auto: DCS chooses</option>
                  {a.weapon && !weapons.some((w) => w.key === a.weapon) && (
                    <option value={a.weapon} disabled>
                      {a.weapon === "other" ? "Set in the DCS mission editor" : a.weapon}
                    </option>
                  )}
                  {weapons.map((w) => (
                    <option key={w.key} value={w.key}>
                      {w.label}
                    </option>
                  ))}
                </select>
              </Row>
            )}
            {a.kind === "fire_at_point" && (
              <>
                <Row label="Spread" title="Radius around the point in which shells fall, up to 1000 m">
                  {number("radius", 1, "m", "0")}
                </Row>
                <Row label="Rounds" title="Empty: until the ammunition is used up">
                  {number("rounds", 1, "", "no limit")}
                </Row>
              </>
            )}
            {bombs && (
              <>
                <Row label="Per pass" title={a.weapon ? "How many to release in one pass" : "Choose a weapon first"}>
                  <select value={a.expend ?? ""} disabled={!a.weapon} onChange={(e) => set({ expend: e.target.value || null })}>
                    <option value="">Auto</option>
                    {EXPEND.map((x) => (
                      <option key={x}>{x}</option>
                    ))}
                  </select>
                </Row>
                <Row label="Passes" title="Attack passes at most. Empty: no limit">
                  {number("passes", 1, "", "no limit")}
                </Row>
                <Row label="All together" title="All aircraft of the group attack this target">
                  <input type="checkbox" checked={a.group_attack} onChange={(e) => set({ group_attack: e.target.checked })} />
                </Row>
                <Row label="Direction" title="DCS's “direction from”. Empty: DCS chooses">
                  {number("direction", 1, "°", "any")}
                </Row>
                {g.category === "plane" && (
                  <Row label="Altitude" title="Attack altitude above sea level. Empty: DCS chooses">
                    {number("altitude", metric ? 1 : FT, metric ? "m" : "ft", "any")}
                  </Row>
                )}
                {a.kind === "bombing" && (
                  <Row label="Dive attack">
                    <input type="checkbox" checked={a.dive} onChange={(e) => set({ dive: e.target.checked })} />
                  </Row>
                )}
              </>
            )}
          </div>
        );
      })}
      <select className="add-option" value="" onChange={(e) => e.target.value && add(e.target.value as AttackKind)}>
        <option value="">Add attack…</option>
        {options.kinds.map((k) => (
          <option key={k.key} value={k.key} disabled={!k.allowed}>
            {k.label}
            {k.allowed ? "" : needs(options, k.key)}
          </option>
        ))}
      </select>
      {props.pick && (
        <p className="note hint">
          {props.pick.text} (Esc cancels).{" "}
          <button className="pick" onClick={() => props.onPick(null)}>
            Cancel
          </button>
        </p>
      )}
    </div>
  );
}

const airfields = (all: Airbase[]) => all.filter((b) => b.category === 0).sort((x, y) => x.name.localeCompare(y.name));

/// The main tasks an attack needs, in words.
function needs(o: AttackOptions, kind: string): string {
  const list = o.kinds.find((k) => k.key === kind)?.needs ?? [];
  const can = o.main_tasks.length ? list.filter((t) => o.main_tasks.includes(t)) : list;
  return can.length ? ` (needs ${can.join(" / ")})` : list.length ? " (not for this aircraft)" : "";
}

/// Target classes as a tree of check boxes; a class includes those below it.
function Classes(props: { options: AttackOptions; chosen: string[]; onChange: (c: string[]) => void }) {
  const { targets } = props.options;
  const chosen = new Set(props.chosen);
  const above = (name: string): string[] => {
    const up = targets.find((t) => t.name === name)?.part_of;
    return up ? [up, ...above(up)] : [];
  };
  const below = (name: string): string[] => targets.filter((t) => above(t.name).includes(name)).map((t) => t.name);
  const has = (name: string) => chosen.has(name) || above(name).some((x) => chosen.has(x));
  const children = (name: string) => targets.filter((t) => t.part_of === name).map((t) => t.name);
  const toggle = (name: string) => {
    const next = new Set(props.chosen);
    if (!has(name)) {
      below(name).forEach((x) => next.delete(x));
      next.add(name);
    } else {
      // Without it, but still with everything beside it.
      const path = [name, ...above(name)];
      const top = path.findIndex((x) => chosen.has(x));
      for (let i = top; i > 0; i--) children(path[i]).forEach((x) => x !== path[i - 1] && next.add(x));
      path.forEach((x) => next.delete(x));
    }
    if (next.size > 0) props.onChange(targets.map((t) => t.name).filter((t) => next.has(t)));
  };
  return (
    <details className="classes">
      <summary>Targets: {props.chosen.join(", ") || "none"}</summary>
      {targets.map((t) => (
        <label key={t.name} style={{ paddingLeft: above(t.name).length * 14 }}>
          <input type="checkbox" checked={has(t.name)} onChange={() => toggle(t.name)} /> {t.name}
        </label>
      ))}
    </details>
  );
}

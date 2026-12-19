// The Triggers tab: the mission's trigger rules with their conditions and
// actions, as in the DCS editor. The backend compiles changed rules the way
// the DCS editor does.
import { useEffect, useMemo, useState } from "react";
import * as api from "./api";
import type {
  Airbase,
  DocState,
  ListItem,
  RuleEdit,
  TriggerCatalog,
  TriggerField,
  TriggerItem,
  TriggerPredicate,
  TriggerRule,
  TriggersView,
} from "./api";
import { Field } from "./PropertiesPanel";

const MANAGED = "dcsm: ";

/// A Lua list arrives as an array, an empty one as an object.
const arr = <T,>(x: T[] | Record<string, never> | undefined): T[] => (Array.isArray(x) ? x : []);
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/// A new condition or action with the DCS editor's defaults.
function newItem(p: TriggerPredicate, old?: TriggerItem): TriggerItem {
  const item: TriggerItem = { predicate: p.name };
  for (const f of p.fields) {
    const kept = old?.[f.id];
    item[f.id] = kept !== undefined && fits(f, kept) ? kept : (f.default ?? "");
    if (f.code === "airdrome") item.data = old?.data ?? { type: "airdromeId" };
  }
  return item;
}

/// Whether a value from another predicate's field of the same id fits.
function fits(f: TriggerField, v: unknown): boolean {
  if (f.options) return f.options.some(([o]) => same(o, v));
  if (f.default === undefined || f.default === "") return true;
  return typeof v === typeof f.default;
}

/// Choices for a field filled from the mission.
function listItems(kind: string, lists: Record<string, ListItem[]>, airbases: Airbase[]): ListItem[] {
  const groups = lists.groups ?? [];
  const units = lists.units ?? [];
  const byCat = <T extends ListItem>(xs: T[], cats: string[]) => xs.filter((x) => cats.includes(x.category ?? ""));
  const airfields = airbases.filter((a) => a.category === 0).map((a) => ({ id: a.id, name: a.name }));
  const sorted = (xs: ListItem[]) => [...xs].sort((a, b) => a.name.localeCompare(b.name));
  switch (kind) {
    case "groups":
      return sorted(groups);
    case "groups_nostatic":
      return sorted(groups.filter((g) => g.category !== "static"));
    case "statics":
      return sorted(byCat(groups, ["static"]));
    case "groups_vehicle_ship":
      return sorted(byCat(groups, ["vehicle", "ship"]));
    case "groups_air":
      return sorted(byCat(groups, ["plane", "helicopter"]));
    case "groups_vehicle":
      return sorted(byCat(groups, ["vehicle"]));
    case "units":
      return sorted(units);
    case "units_vehicle_ship":
      return sorted(byCat(units, ["vehicle", "ship"]));
    case "units_carrier":
      return sorted(byCat(units, ["ship"]));
    case "cargos":
      return [
        { id: "ANY_BLUE", name: "Any blue" },
        { id: "ANY_RED", name: "Any red" },
        { id: "ANY_NEUTRAL", name: "Any neutral" },
        ...sorted(units.filter((u) => u.canCargo)),
      ];
    case "airdromes":
      return sorted(airfields);
    case "helipads":
      return sorted(byCat(units, ["static"]));
    case "airdromes_helipads":
      return [
        ...sorted(airfields).map((a) => ({ ...a, type: "airdromeId" })),
        ...sorted(byCat(units, ["static", "ship"])).map((u) => ({ ...u, type: "helipadId" })),
      ];
    default:
      return lists[kind] ?? [];
  }
}

function FieldInput(props: {
  field: TriggerField;
  item: TriggerItem;
  lists: Record<string, ListItem[]>;
  airbases: Airbase[];
  disabled: boolean;
  onChange: (changes: Record<string, unknown>) => void;
  onError: (m: string) => void;
}) {
  const { field: f, item } = props;
  const value = item[f.id] ?? f.default;
  const set = (v: unknown) => props.onChange({ [f.id]: v });

  const select = (items: { value: unknown; label: string }[], extra?: (v: unknown) => Record<string, unknown>) => {
    const known = items.some((i) => same(i.value, value));
    return (
      <select
        disabled={props.disabled}
        value={JSON.stringify(value ?? "")}
        onChange={(e) => {
          const v = JSON.parse(e.target.value);
          props.onChange({ [f.id]: v, ...(extra ? extra(v) : {}) });
        }}
      >
        {!known && <option value={JSON.stringify(value ?? "")}>{value === "" || value == null ? "–" : `(${String(value)})`}</option>}
        {items.map((i) => (
          <option key={JSON.stringify(i.value)} value={JSON.stringify(i.value)}>
            {i.label}
          </option>
        ))}
      </select>
    );
  };

  if (f.options) return select(f.options.map(([v, label]) => ({ value: v, label })));
  if (f.type.startsWith("file_") && f.type !== "file_miz") {
    return select((props.lists.resources ?? []).map((r) => ({ value: r.id, label: r.name })));
  }
  if (f.list && !["failures", "templates", "bombs", "missiles", "mlrs"].includes(f.list)) {
    const items = listItems(f.list, props.lists, props.airbases);
    if (f.code === "airdrome") {
      return select(
        items.map((i) => ({ value: i.id, label: i.name })),
        (v) => ({ data: { type: items.find((i) => same(i.id, v))?.type ?? "airdromeId" } }),
      );
    }
    return select(items.map((i) => ({ value: i.id, label: i.name })));
  }
  if (f.code === "weapon") {
    const text = Array.isArray(value) ? value.join(".") : "";
    return (
      <Field
        value={text}
        placeholder="wsType a.b.c.d"
        onApply={(t) => {
          const parts = t.split(".").map(Number);
          if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n))) return props.onError(`Not a weapon type: ${t}`);
          set(parts);
        }}
      />
    );
  }
  if (f.type === "checkbox") {
    return <input type="checkbox" disabled={props.disabled} checked={!!value} onChange={(e) => set(e.target.checked)} />;
  }
  if (["spin", "number", "positive_number", "spinbearing", "dateTime"].includes(f.type)) {
    return (
      <Field
        value={String(value ?? "")}
        number
        onApply={(t) => {
          const n = Number(t.trim().replace(",", "."));
          if (!Number.isFinite(n)) return props.onError(`Not a number: ${t}`);
          if ((f.min !== undefined && n < f.min) || (f.max !== undefined && n > f.max)) {
            return props.onError(`${f.label}: ${f.min ?? "–"} to ${f.max ?? "–"}`);
          }
          set(n);
        }}
      />
    );
  }
  if (f.type === "medit") {
    return <TextArea value={String(value ?? "")} code={item.predicate === "a_do_script"} disabled={props.disabled} onApply={set} />;
  }
  return <Field value={String(value ?? "")} onApply={(t) => set(t)} />;
}

function TextArea(props: { value: string; code: boolean; disabled: boolean; onApply: (v: string) => void }) {
  const [text, setText] = useState(props.value);
  useEffect(() => setText(props.value), [props.value]);
  return (
    <textarea
      className={props.code ? "code" : undefined}
      rows={props.code ? 6 : 3}
      value={text}
      disabled={props.disabled}
      spellCheck={!props.code}
      onChange={(e) => setText(e.target.value)}
      onBlur={() => text !== props.value && props.onApply(text)}
      onKeyDown={(e) => {
        if (e.key === "Escape") setText(props.value);
        e.stopPropagation();
      }}
    />
  );
}

function ItemList(props: {
  title: string;
  items: TriggerItem[];
  predicates: TriggerPredicate[];
  lists: Record<string, ListItem[]>;
  airbases: Airbase[];
  disabled: boolean;
  onChange: (items: TriggerItem[], label: string) => void;
  onError: (m: string) => void;
  /// Conditions: the "or" separator.
  or?: TriggerPredicate;
}) {
  const byName = useMemo(() => new Map(props.predicates.map((p) => [p.name, p])), [props.predicates]);
  const choices = useMemo(
    () => props.predicates.filter((p) => !p.pseudo).sort((a, b) => a.label.localeCompare(b.label)),
    [props.predicates],
  );
  const { items } = props;
  const replace = (i: number, item: TriggerItem | null, label: string) => {
    const next = [...items];
    if (item) next[i] = item;
    else next.splice(i, 1);
    props.onChange(next, label);
  };
  const move = (i: number, d: number) => {
    const j = i + d;
    if (j < 0 || j >= items.length) return;
    const next = [...items];
    [next[i], next[j]] = [next[j], next[i]];
    props.onChange(next, `Move ${props.title.toLowerCase().replace(/s$/, "")}`);
  };
  return (
    <div className="trigger-items">
      <div className="props-head">
        <h3>{props.title}</h3>
        {!props.disabled && (
          <span className="buttons">
            {props.or && (
              <button title="Conditions after this are an alternative" onClick={() => props.onChange([...items, { predicate: "or" }], "Add OR")}>
                + Or
              </button>
            )}
            <button
              onClick={() => {
                const p = choices[0];
                props.onChange([...items, newItem(p)], `Add ${props.title.toLowerCase().replace(/s$/, "")}`);
              }}
            >
              + Add
            </button>
          </span>
        )}
      </div>
      {items.length === 0 && <p className="note">{props.or ? "None: always true." : "None."}</p>}
      {items.map((item, i) => {
        const p = byName.get(item.predicate);
        if (p?.pseudo) {
          return (
            <div key={i} className="trigger-or">
              <span>OR</span>
              {!props.disabled && (
                <button className="link" onClick={() => replace(i, null, "Remove OR")}>
                  remove
                </button>
              )}
            </div>
          );
        }
        return (
          <div key={i} className="trigger-item">
            <div className="row">
              <select
                disabled={props.disabled}
                value={item.predicate}
                onChange={(e) => {
                  const np = byName.get(e.target.value);
                  if (np) replace(i, newItem(np, item), `Change to ${np.label}`);
                }}
              >
                {!p && <option value={item.predicate}>{item.predicate} (unknown)</option>}
                {choices.map((c) => (
                  <option key={c.name} value={c.name}>
                    {c.label}
                  </option>
                ))}
              </select>
              {!props.disabled && (
                <span className="buttons">
                  <button title="Up" onClick={() => move(i, -1)} disabled={i === 0}>
                    ↑
                  </button>
                  <button title="Down" onClick={() => move(i, 1)} disabled={i === items.length - 1}>
                    ↓
                  </button>
                  <button title="Remove" onClick={() => replace(i, null, `Remove ${p?.label ?? item.predicate}`)}>
                    ✕
                  </button>
                </span>
              )}
            </div>
            {p?.fields.map((f) => (
              <div key={f.id} className={f.type === "medit" ? "text-row" : "row"}>
                <span className="label">{f.label}</span>
                <FieldInput
                  field={f}
                  item={item}
                  lists={props.lists}
                  airbases={props.airbases}
                  disabled={props.disabled}
                  onError={props.onError}
                  onChange={(changes) => replace(i, { ...item, ...changes }, `${p.label}: ${f.label.toLowerCase()}`)}
                />
              </div>
            ))}
          </div>
        );
      })}
    </div>
  );
}

export function TriggersPanel(props: {
  doc: DocState | null;
  airbases: Airbase[];
  onState: (state: DocState) => void;
  onError: (message: string | null) => void;
}) {
  const { doc } = props;
  const [catalog, setCatalog] = useState<TriggerCatalog | null>(null);
  const [view, setView] = useState<TriggersView | null>(null);
  const [selected, setSelected] = useState(0);
  const [filter, setFilter] = useState("");

  useEffect(() => {
    api.triggerCatalog().then(setCatalog, (e) => props.onError(String(e)));
  }, []);
  // Again after every edit, undo and save.
  useEffect(() => {
    if (!doc) return setView(null);
    let live = true;
    api.missionTriggers().then(
      (v) => live && setView(v),
      (e) => live && props.onError(String(e)),
    );
    return () => {
      live = false;
    };
  }, [doc]);

  if (!doc) return <p className="note">Open a mission to see its triggers.</p>;
  if (!view || !catalog) return <p className="note">Reading triggers…</p>;

  const rules = view.rules;
  const sel = Math.min(selected, rules.length - 1);
  const rule = rules[sel];
  const typeLabel = (n: string) => catalog.types.find((t) => t.name === n)?.label ?? n;
  const eventLabel = (e: string) => catalog.events.find(([id]) => id === e)?.[1] ?? e;

  const send = (label: string, edits: RuleEdit[], select?: number) =>
    api.setTriggers(label, edits).then(
      (v) => {
        setView(v);
        props.onState(v.state);
        props.onError(null);
        if (select !== undefined) setSelected(select);
      },
      (e) => props.onError(String(e)),
    );
  const unchanged = (): RuleEdit[] => rules.map((_, j) => ({ from: j + 1, rule: null }));
  const change = (label: string, r: TriggerRule) => {
    const edits = unchanged();
    edits[sel] = { from: sel + 1, rule: r };
    send(label, edits);
  };
  const insert = (label: string, r: TriggerRule) => {
    const edits = unchanged();
    const at = rules.length === 0 ? 0 : sel + 1;
    edits.splice(at, 0, { from: null, rule: r });
    send(label, edits, at);
  };
  const remove = () => send(`Remove trigger ${rule.comment || sel + 1}`, unchanged().filter((_, j) => j !== sel), Math.max(0, sel - 1));
  const move = (d: number) => {
    const j = sel + d;
    if (j < 0 || j >= rules.length) return;
    const edits = unchanged();
    [edits[sel], edits[j]] = [edits[j], edits[sel]];
    send("Move trigger", edits, j);
  };

  const managed = !!rule?.comment?.startsWith(MANAGED);
  const conditions = rule ? arr(rule.rules) : [];
  const actions = rule ? arr(rule.actions) : [];
  const orOnly = conditions.length > 0 && conditions.every((c) => c.predicate === "or");
  const shown = rules
    .map((r, i) => ({ r, i }))
    .filter(({ r }) => !filter || (r.comment ?? "").toLowerCase().includes(filter.toLowerCase()));

  return (
    <div className="triggers props">
      <div className="props-head">
        <h3>Rules ({rules.length})</h3>
        <span className="buttons">
          <button
            onClick={() =>
              insert("New trigger", {
                predicate: "triggerOnce",
                eventlist: "",
                comment: `Trigger ${rules.length + 1}`,
                colorItem: "0x00ff80ff",
                rules: [],
                actions: [],
              })
            }
          >
            New
          </button>
          <button disabled={!rule || managed} onClick={() => insert("Copy trigger", { ...rule, comment: `${rule.comment ?? ""} copy` })}>
            Copy
          </button>
          <button disabled={!rule} onClick={() => move(-1)} title="Up">
            ↑
          </button>
          <button disabled={!rule} onClick={() => move(1)} title="Down">
            ↓
          </button>
          <button disabled={!rule || managed} onClick={remove}>
            Delete
          </button>
        </span>
      </div>
      {rules.length > 8 && <input className="filter" placeholder="Filter by name" value={filter} onChange={(e) => setFilter(e.target.value)} />}
      <ul className="trigger-list">
        {shown.map(({ r, i }) => (
          <li key={i} className={i === sel ? "selected" : undefined} onClick={() => setSelected(i)}>
            <span className="name">{r.comment || "(no name)"}</span>
            <span className="kind">
              {typeLabel(r.predicate)}
              {r.eventlist ? ` · ${eventLabel(r.eventlist)}` : ""}
            </span>
          </li>
        ))}
      </ul>

      {rule && (
        <div className="trigger-rule">
          {managed && <p className="note">Loads a scripting framework: change it in the Scripts tab.</p>}
          {actions.length === 0 && <p className="warn">No actions: the DCS editor drops rules without actions when it opens the mission.</p>}
          {orOnly && <p className="warn">Only OR: the DCS editor drops rules without a real condition.</p>}
          <div className="row">
            <span className="label">Name</span>
            <Field value={rule.comment ?? ""} onApply={(t) => change("Rename trigger", { ...rule, comment: t })} />
          </div>
          <div className="row">
            <span className="label">Type</span>
            <select disabled={managed} value={rule.predicate} onChange={(e) => change("Trigger type", { ...rule, predicate: e.target.value })}>
              {catalog.types.map((t) => (
                <option key={t.name} value={t.name}>
                  {t.label}
                </option>
              ))}
            </select>
          </div>
          <div className="row" title="Check the conditions only when this happens">
            <span className="label">Event</span>
            <select disabled={managed} value={rule.eventlist ?? ""} onChange={(e) => change("Trigger event", { ...rule, eventlist: e.target.value })}>
              {catalog.events.map(([id, label]) => (
                <option key={id} value={id}>
                  {label}
                </option>
              ))}
            </select>
          </div>
          <ItemList
            title="Conditions"
            items={conditions}
            predicates={catalog.conditions}
            or={catalog.conditions.find((p) => p.pseudo)}
            lists={view.lists}
            airbases={props.airbases}
            disabled={managed}
            onError={props.onError}
            onChange={(items, label) => change(label, { ...rule, rules: items })}
          />
          <ItemList
            title="Actions"
            items={actions}
            predicates={catalog.actions}
            lists={view.lists}
            airbases={props.airbases}
            disabled={managed}
            onError={props.onError}
            onChange={(items, label) => change(label, { ...rule, actions: items })}
          />
        </div>
      )}
    </div>
  );
}

// Choosing a unit type: a filter field and a list of the types a country
// has in a category, from DCS's unit database.
import { useEffect, useMemo, useState } from "react";
import * as api from "./api";
import type { TypeInfo } from "./api";

const cache = new Map<string, Promise<TypeInfo[]>>();
/// Filters kept while a picker is not shown, by its `remember` key.
const filters = new Map<string, string>();

/// Types of a country and category (cached).
export function loadTypes(country: string, category: string): Promise<TypeInfo[]> {
  const key = `${country}|${category}`;
  let p = cache.get(key);
  if (!p) {
    p = api.unitTypes(country, category);
    p.catch(() => cache.delete(key));
    cache.set(key, p);
  }
  return p;
}

export function TypePicker(props: {
  country: string;
  category: string;
  value: string | null;
  onPick: (t: TypeInfo) => void;
  onError: (m: string) => void;
  /// A click on the chosen type picks it again.
  repick?: boolean;
  /// Keep the filter under this key while the picker is hidden.
  remember?: string;
}) {
  const [types, setTypes] = useState<TypeInfo[]>([]);
  const [filter, setFilterState] = useState(() => (props.remember ? (filters.get(props.remember) ?? "") : ""));
  const setFilter = (f: string) => {
    setFilterState(f);
    if (props.remember) filters.set(props.remember, f);
  };
  useEffect(() => {
    let live = true;
    loadTypes(props.country, props.category).then(
      (t) => live && setTypes(t),
      (e) => props.onError(String(e)),
    );
    return () => {
      live = false;
    };
  }, [props.country, props.category]);

  // By sub-category for ground units; matching name or type name.
  const groups = useMemo(() => {
    const f = filter.trim().toLowerCase();
    const out = new Map<string, TypeInfo[]>();
    for (const t of types) {
      if (f && !t.name.toLowerCase().includes(f) && !t.type.toLowerCase().includes(f)) continue;
      const g = t.group ?? "";
      out.set(g, [...(out.get(g) ?? []), t]);
    }
    return [...out].sort(([a], [b]) => a.localeCompare(b));
  }, [types, filter]);

  if (types.length === 0)
    return <p className="note">No unit types known: in the DCS exports menu, install the dcsm hook, then make, fly and import an overview mission.</p>;
  return (
    <div className="type-picker">
      <input placeholder={`Filter ${types.length} types…`} value={filter} onChange={(e) => setFilter(e.target.value)} />
      <select
        size={8}
        value={props.value ?? ""}
        onChange={(e) => {
          const t = types.find((x) => x.type === e.target.value);
          if (t) props.onPick(t);
        }}
        onClick={(e) => {
          // A click on an option that was chosen already (onChange does not fire).
          if (!props.repick || !(e.target instanceof HTMLOptionElement)) return;
          const t = types.find((x) => x.type === (e.target as HTMLOptionElement).value);
          if (t && t.type === props.value) props.onPick(t);
        }}
      >
        {groups.map(([g, list]) =>
          g ? (
            <optgroup key={g} label={g}>
              {list.map((t) => (
                <option key={t.type} value={t.type} title={t.type}>
                  {t.name}
                </option>
              ))}
            </optgroup>
          ) : (
            list.map((t) => (
              <option key={t.type} value={t.type} title={t.type}>
                {t.name}
                {t.player ? " · flyable" : ""}
              </option>
            ))
          ),
        )}
      </select>
    </div>
  );
}

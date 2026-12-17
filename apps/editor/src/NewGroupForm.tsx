// "New group": side, country, category and type, then a click on the map.
import { useEffect, useState } from "react";
import type { CountryView, TypeInfo } from "./api";
import { TypePicker } from "./TypePicker";

export interface NewGroupSpec {
  side: string;
  country: string;
  category: string;
  type: TypeInfo;
}

const CATEGORIES: [string, string][] = [
  ["plane", "Aeroplane"],
  ["helicopter", "Helicopter"],
  ["vehicle", "Ground unit"],
  ["ship", "Ship"],
];

export function NewGroupForm(props: {
  countries: CountryView[];
  placing: boolean;
  onPlace: (spec: NewGroupSpec | null) => void;
  onError: (m: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const sides = [...new Set(props.countries.map((c) => c.side))];
  const [side, setSide] = useState(sides[0] ?? "blue");
  const countries = props.countries.filter((c) => c.side === side);
  const [country, setCountry] = useState(countries[0]?.name ?? "");
  const [category, setCategory] = useState("plane");
  const [type, setType] = useState<TypeInfo | null>(null);

  // Keep the country valid for the side, and the type for both.
  useEffect(() => {
    if (!countries.some((c) => c.name === country)) setCountry(countries[0]?.name ?? "");
  }, [side, props.countries]);
  useEffect(() => {
    setType(null);
    props.onPlace(null);
  }, [country, category]);
  const air = category === "plane" || category === "helicopter";

  if (!open)
    return (
      <button className="new-group" onClick={() => setOpen(true)} disabled={props.countries.length === 0}
        title={props.countries.length === 0 ? "Open a mission first (and import unit types with the dcsm hook)" : "Add a group of one unit"}>
        New group…
      </button>
    );
  return (
    <div className="new-group-form">
      <div className="row">
        <select value={side} onChange={(e) => setSide(e.target.value)}>
          {sides.map((s) => (
            <option key={s}>{s}</option>
          ))}
        </select>
        <select value={country} onChange={(e) => setCountry(e.target.value)} title="Countries of this side">
          {countries.some((c) => c.used) && (
            <optgroup label="In the mission">
              {countries.filter((c) => c.used).map((c) => (
                <option key={c.name}>{c.name}</option>
              ))}
            </optgroup>
          )}
          {countries.some((c) => !c.used) && (
            <optgroup label="Other countries of this side">
              {countries.filter((c) => !c.used).map((c) => (
                <option key={c.name}>{c.name}</option>
              ))}
            </optgroup>
          )}
        </select>
        <select value={category} onChange={(e) => setCategory(e.target.value)}>
          {CATEGORIES.map(([k, label]) => (
            <option key={k} value={k}>
              {label}
            </option>
          ))}
        </select>
      </div>
      {country && (
        <TypePicker
          country={country}
          category={category}
          value={type?.type ?? null}
          repick
          onPick={(t) => {
            setType(t);
            props.onPlace({ side, country, category, type: t });
          }}
          onError={props.onError}
        />
      )}
      <div className="row">
        <span className={props.placing ? "place-hint active" : "place-hint"}>
          {props.placing && type
            ? `Click on the map to place ${type.name}${air ? " (on a parking spot: parked)" : ""} · Esc cancels`
            : type
              ? `Click ${type.name} again to place another`
              : "Choose a type, then click on the map"}
        </span>
        <button onClick={() => (props.onPlace(null), setOpen(false))}>Close</button>
      </div>
    </div>
  );
}

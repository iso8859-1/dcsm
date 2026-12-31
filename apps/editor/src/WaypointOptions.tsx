// The options set at a waypoint (ROE, alarm state, formation, ...): change,
// remove and add them.
import { useEffect, useState } from "react";
import { waypointOptions, type OptionInfo, type OptionValue, type Waypoint, type WaypointOption } from "./api";
import { Field, num } from "./PropertiesPanel";

const FT = 0.3048;

/// The options per category: fixed, so fetched once.
const cache = new Map<string, OptionInfo[]>();

function Editor(props: {
  info: OptionInfo;
  option: WaypointOption;
  metric: boolean;
  onSet: (v: OptionValue) => void;
  onError: (m: string) => void;
}) {
  const { info, option } = props;
  if (info.kind === "flag") {
    return <input type="checkbox" checked={option.value === true} onChange={(e) => props.onSet(e.target.checked)} />;
  }
  if (info.kind === "choice") {
    const at = info.choices.findIndex((c) => c.value === option.value);
    return (
      <select value={at} onChange={(e) => props.onSet(info.choices[Number(e.target.value)].value)}>
        {/* A value set in the DCS editor that is not offered here. */}
        {at < 0 && <option value={-1}>{option.text}</option>}
        {info.choices.map((c, i) => (
          <option key={i} value={i}>
            {c.label}
          </option>
        ))}
      </select>
    );
  }
  const feet = info.unit === "m" && !props.metric;
  const on = typeof option.value === "number";
  return (
    <>
      {info.can_be_off && (
        <input type="checkbox" checked={on} onChange={(e) => props.onSet(e.target.checked ? info.default : false)} />
      )}
      {(on || !info.can_be_off) && (
        <Field
          number
          value={on ? String(Math.round((option.value as number) / (feet ? FT : 1))) : ""}
          suffix={feet ? "ft" : info.unit}
          onApply={(t) => {
            const v = num(t, props.onError);
            if (v != null) props.onSet(feet ? v * FT : v);
          }}
        />
      )}
    </>
  );
}

export function WaypointOptions(props: {
  category: string;
  waypoint: Waypoint;
  metric: boolean;
  onSet: (key: string, value: OptionValue | null, entry: number | null) => void;
  onError: (m: string) => void;
}) {
  const { category, waypoint: wp, onError } = props;
  const [, setLoaded] = useState(0);
  const infos = cache.get(category);
  useEffect(() => {
    if (cache.has(category) || category === "static") return;
    let current = true;
    waypointOptions(category)
      .then((list) => {
        cache.set(category, list);
        if (current) setLoaded((n) => n + 1);
      })
      .catch((e) => current && onError(String(e)));
    return () => {
      current = false;
    };
  }, [category]);
  if (!infos) return null;
  // Options that only apply under conditions, or are off, can be set plainly too.
  const plain = new Set(wp.options.filter((o) => o.enabled && !o.conditional).map((o) => o.key));

  // The formation of aircraft has a field of its own.
  const formation = infos.find((i) => i.key === "FORMATION");
  const formed = wp.options.filter((o) => o.key === "FORMATION" && o.enabled && !o.conditional).pop();

  return (
    <div className="wp-options">
      {formation?.kind === "choice" && (
        <div className="row">
          <span className="label" title={formation.description}>
            Formation
          </span>
          <select
            value={formed ? formation.choices.findIndex((c) => c.value === formed.value) : ""}
            onChange={(e) => {
              const v = e.target.value;
              if (v === "") props.onSet("FORMATION", null, formed?.entry ?? null);
              else props.onSet("FORMATION", formation.choices[Number(v)].value, formed?.entry ?? null);
            }}
          >
            <option value="">As before</option>
            {formed && !formation.choices.some((c) => c.value === formed.value) && <option value={-1}>{formed.text}</option>}
            {formation.choices.map((c, i) => (
              <option key={i} value={i}>
                {c.label}
              </option>
            ))}
          </select>
        </div>
      )}
      <div className="props-subhead">Options from here on</div>
      {wp.options.filter((o) => o !== formed).map((o) => {
        const info = infos.find((i) => i.key === o.key);
        return (
          <div className={o.enabled ? "row" : "row disabled"} key={`${o.entry}-${o.key}`}>
            <span className="label" title={info?.description}>
              {o.label}
              {o.auto && (
                <span className="tag" title="Added by DCS for the group's main task">
                  auto
                </span>
              )}
              {o.conditional && (
                <span className="tag" title="Has start or stop conditions: change them in the DCS mission editor">
                  if
                </span>
              )}
              {!o.enabled && (
                <span className="tag" title="Switched off in the DCS mission editor">
                  disabled
                </span>
              )}
            </span>
            {info ? (
              <Editor
                info={info}
                option={o}
                metric={props.metric}
                onSet={(v) => props.onSet(o.key, v, o.entry)}
                onError={onError}
              />
            ) : (
              <span className="value">{o.text}</span>
            )}
            <button className="remove" title={`Remove ${o.label}`} onClick={() => props.onSet(o.key, null, o.entry)}>
              ×
            </button>
          </div>
        );
      })}
      <select
        value=""
        onChange={(e) => {
          const info = infos.find((i) => i.key === e.target.value);
          if (info) props.onSet(info.key, info.default, null);
        }}
      >
        <option value="">Add option…</option>
        {infos
          .filter((i) => !plain.has(i.key) && i.key !== "FORMATION")
          .map((i) => (
            <option key={i.key} value={i.key} title={i.description}>
              {i.label}
            </option>
          ))}
      </select>
      {wp.other_tasks.length > 0 && (
        <p className="note hint" title="Change them in the DCS mission editor">
          Other tasks here: {wp.other_tasks.join(", ")}
        </p>
      )}
    </div>
  );
}

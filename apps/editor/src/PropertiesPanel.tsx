// Properties of the selected group, one of its units, and the selected
// waypoint. Values apply on Enter or when a field is left (one undo step
// each); Esc reverts the input.
import { useEffect, useState, type ReactNode } from "react";
import type { Group, GroupProps, UnitProps, WaypointProps } from "./api";

export type Units = "metric" | "imperial";

const FT = 0.3048;
const KN = 1852 / 3600;

const AIR_SKILLS = ["Average", "Good", "High", "Excellent", "Random", "Player", "Client"];
const GROUND_SKILLS = ["Average", "Good", "High", "Excellent", "Random"];

const isAir = (g: Group) => g.category === "plane" || g.category === "helicopter";

/// A text or number field that applies its value on Enter or blur.
function Field(props: {
  value: string;
  onApply: (v: string) => void;
  number?: boolean;
  placeholder?: string;
  suffix?: string;
}) {
  const [text, setText] = useState(props.value);
  useEffect(() => setText(props.value), [props.value]);
  const apply = () => {
    if (text !== props.value) props.onApply(text);
  };
  return (
    <span className="field">
      <input
        value={text}
        inputMode={props.number ? "decimal" : undefined}
        placeholder={props.placeholder}
        onChange={(e) => setText(e.target.value)}
        onBlur={apply}
        onKeyDown={(e) => {
          if (e.key === "Enter") (e.target as HTMLInputElement).blur();
          if (e.key === "Escape") {
            setText(props.value);
            setTimeout(() => (e.target as HTMLInputElement).blur());
          }
          e.stopPropagation();
        }}
      />
      {props.suffix && <span className="suffix">{props.suffix}</span>}
    </span>
  );
}

function Row(props: { label: string; children: ReactNode; title?: string }) {
  return (
    <label className="row" title={props.title}>
      <span className="label">{props.label}</span>
      {props.children}
    </label>
  );
}

/// Parses a number field; reports an error for anything else.
function num(text: string, onError: (m: string) => void): number | null {
  const v = Number(text.trim().replace(",", "."));
  if (text.trim() === "" || !Number.isFinite(v)) {
    onError(`"${text}" is not a number`);
    return null;
  }
  return v;
}

const round = (v: number, digits = 0) => String(Math.round(v * 10 ** digits) / 10 ** digits);

export function PropertiesPanel(props: {
  group: Group;
  waypoint: number | null;
  units: Units;
  onUnits: (u: Units) => void;
  onSelectWaypoint: (index: number | null) => void;
  setGroup: (p: GroupProps) => void;
  setUnit: (index: number, p: UnitProps) => void;
  setWaypoint: (index: number, p: WaypointProps) => void;
  onError: (m: string) => void;
}) {
  const { group: g, units } = props;
  const [unitIndex, setUnitIndex] = useState(0);
  useEffect(() => setUnitIndex(0), [g.file]);
  const unit = g.units[Math.min(unitIndex, g.units.length - 1)];
  const air = isAir(g);
  const wp = props.waypoint != null ? g.route[props.waypoint] : undefined;

  const metric = units === "metric";
  const altText = (m: number | null) => (m == null ? "" : round(metric ? m : m / FT));
  const altFrom = (v: number) => (metric ? v : v * FT);
  const speedText = (ms: number | null) => (ms == null ? "" : round(metric ? ms * 3.6 : ms / KN));
  const speedFrom = (v: number) => (metric ? v / 3.6 : v * KN);

  return (
    <div className="props">
      <div className="props-head">
        <h3>Group</h3>
        <select value={units} onChange={(e) => props.onUnits(e.target.value as Units)} title="Units for altitude and speed">
          <option value="metric">m, km/h</option>
          <option value="imperial">ft, kn</option>
        </select>
      </div>
      <Row label="Name" title="Renaming does not update triggers or scripts that use the old name">
        <Field value={g.name} onApply={(name) => props.setGroup({ name })} />
      </Row>
      <Row label="Coalition">
        <span className="value">
          {g.side} · {g.country} · {g.category}
        </span>
      </Row>
      {g.task && (
        <Row label="Task">
          <span className="value">{g.task}</span>
        </Row>
      )}
      <Row label="Hidden on map">
        <input type="checkbox" checked={g.hidden} onChange={(e) => props.setGroup({ hidden: e.target.checked })} />
      </Row>
      <Row label="Late activation">
        <input
          type="checkbox"
          checked={g.late_activation}
          onChange={(e) => props.setGroup({ late_activation: e.target.checked })}
        />
      </Row>
      {air && (
        <>
          <Row label="Uncontrolled">
            <input
              type="checkbox"
              checked={g.uncontrolled}
              onChange={(e) => props.setGroup({ uncontrolled: e.target.checked })}
            />
          </Row>
          <Row label="Radio">
            <Field
              number
              value={g.frequency == null ? "" : String(g.frequency)}
              suffix="MHz"
              onApply={(t) => {
                const v = num(t, props.onError);
                if (v != null) props.setGroup({ frequency: v });
              }}
            />
            <select value={g.modulation ?? 0} onChange={(e) => props.setGroup({ modulation: Number(e.target.value) })}>
              <option value={0}>AM</option>
              <option value={1}>FM</option>
            </select>
          </Row>
        </>
      )}

      {unit && (
        <>
          <div className="props-head">
            <h3>Unit</h3>
            {g.units.length > 1 && (
              <select value={unitIndex} onChange={(e) => setUnitIndex(Number(e.target.value))}>
                {g.units.map((u, i) => (
                  <option key={i} value={i}>
                    {i + 1}. {u.name}
                  </option>
                ))}
              </select>
            )}
          </div>
          <Row label="Name">
            <Field value={unit.name} onApply={(name) => props.setUnit(unitIndex, { name })} />
          </Row>
          <Row label="Type">
            <span className="value">{unit.type}</span>
          </Row>
          <Row label="Skill">
            <select value={unit.skill ?? ""} onChange={(e) => props.setUnit(unitIndex, { skill: e.target.value })}>
              {unit.skill == null && <option value="">—</option>}
              {(air ? AIR_SKILLS : GROUND_SKILLS).map((s) => (
                <option key={s}>{s}</option>
              ))}
            </select>
          </Row>
          <Row label="Heading">
            <Field
              number
              value={round(unit.heading)}
              suffix="°"
              onApply={(t) => {
                const v = num(t, props.onError);
                if (v != null) props.setUnit(unitIndex, { heading: v });
              }}
            />
          </Row>
        </>
      )}

      {g.route.length > 0 && (
        <>
          <div className="props-head">
            <h3>Waypoint</h3>
          </div>
          <div className="chips">
            {g.route.map((_, i) => (
              <button
                key={i}
                className={i === props.waypoint ? "active" : undefined}
                onClick={() => props.onSelectWaypoint(i === props.waypoint ? null : i)}
              >
                {i}
              </button>
            ))}
          </div>
          {!wp && <p className="note">Select a waypoint here or on the map.</p>}
          {wp && props.waypoint != null && (
            <>
              <Row label="Name">
                <Field
                  value={wp.name ?? ""}
                  placeholder="(none)"
                  onApply={(name) => props.setWaypoint(props.waypoint!, { name })}
                />
              </Row>
              <Row label="Type">
                <span className="value">
                  {wp.type ?? "—"}
                  {wp.action && wp.action !== wp.type ? ` · ${wp.action}` : ""}
                </span>
              </Row>
              {air && (
                <Row label="Altitude" title={props.waypoint === 0 ? "Also the units' altitude" : undefined}>
                  <Field
                    number
                    value={altText(wp.alt)}
                    suffix={metric ? "m" : "ft"}
                    onApply={(t) => {
                      const v = num(t, props.onError);
                      if (v != null) props.setWaypoint(props.waypoint!, { alt: altFrom(v) });
                    }}
                  />
                  <select
                    value={wp.alt_type ?? "BARO"}
                    onChange={(e) => props.setWaypoint(props.waypoint!, { alt_type: e.target.value })}
                  >
                    <option value="BARO">MSL</option>
                    <option value="RADIO">AGL</option>
                  </select>
                </Row>
              )}
              <Row label="Speed">
                <Field
                  number
                  value={speedText(wp.speed)}
                  suffix={metric ? "km/h" : "kn"}
                  onApply={(t) => {
                    const v = num(t, props.onError);
                    if (v != null) props.setWaypoint(props.waypoint!, { speed: speedFrom(v) });
                  }}
                />
              </Row>
            </>
          )}
        </>
      )}
    </div>
  );
}

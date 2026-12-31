// The orbit at a waypoint of an aircraft group.
import type { Orbit, OrbitPattern, Waypoint } from "./api";
import { Field, Row, num } from "./PropertiesPanel";

const FT = 0.3048;
const KN = 1852 / 3600;
const NM = 1852;

const PATTERNS: { value: OrbitPattern; label: string }[] = [
  { value: "Circle", label: "Circle" },
  { value: "Race-Track", label: "Race-track to the next waypoint" },
  { value: "Anchored", label: "Anchored: own bearing and size" },
];
const EMPTY: Orbit = {
  pattern: "Circle",
  altitude: null,
  speed: null,
  duration: null,
  hot_leg: null,
  leg_length: null,
  width: null,
  clockwise: null,
};

export function OrbitEditor(props: {
  waypoint: Waypoint;
  /// No waypoint follows.
  last: boolean;
  metric: boolean;
  onSet: (o: Orbit | null) => void;
  onError: (m: string) => void;
}) {
  const { waypoint: wp, last, metric } = props;
  const o = wp.orbit;
  const set = (p: Partial<Orbit>) => {
    const { pattern, altitude, speed, duration, hot_leg, leg_length, width, clockwise } = { ...EMPTY, ...o, ...p };
    props.onSet({ pattern, altitude, speed, duration, hot_leg, leg_length, width, clockwise });
  };
  /// A number in display units; empty gives null (a default).
  const field = (value: number | null, unit: number, suffix: string, key: keyof Orbit, inherited?: number | null, digits = 0) => (
    <Field
      number
      value={value == null ? "" : String(Number((value / unit).toFixed(digits)))}
      placeholder={inherited == null ? "" : `${Math.round(inherited / unit)} (waypoint)`}
      suffix={suffix}
      onApply={(t) => {
        if (t.trim() === "") return set({ [key]: null });
        const v = num(t, props.onError);
        if (v != null) set({ [key]: v * unit });
      }}
    />
  );
  return (
    <div className="wp-orbit">
      <Row label="Orbit" title="The group flies this pattern when it reaches the waypoint">
        <select
          value={o?.pattern ?? ""}
          onChange={(e) => (e.target.value ? set({ pattern: e.target.value as OrbitPattern }) : props.onSet(null))}
        >
          <option value="">No orbit</option>
          {PATTERNS.map((p) => (
            <option key={p.value} value={p.value} disabled={p.value === "Race-Track" && last && o?.pattern !== p.value}>
              {p.label}
            </option>
          ))}
        </select>
      </Row>
      {o && (
        <div className="orbit-fields">
          {o.pattern === "Race-Track" && last && <p className="note hint warn">A race-track needs a waypoint after this one.</p>}
          {!o.enabled && <p className="note hint">Switched off in the DCS mission editor.</p>}
          <Row label="Altitude" title="Above sea level. Empty: the waypoint's">
            {field(o.altitude, metric ? 1 : FT, metric ? "m" : "ft", "altitude", o.flown_altitude ?? wp.alt)}
          </Row>
          <Row label="Speed" title="Empty: the waypoint's">
            {field(o.speed, metric ? 1 / 3.6 : KN, metric ? "km/h" : "kn", "speed", o.flown_speed ?? wp.speed)}
          </Row>
          <Row label="For" title="How long, then the group flies on. Empty: no limit">
            <Field
              number
              value={o.duration == null ? "" : String(Number((o.duration / 60).toFixed(2)))}
              placeholder="no limit"
              suffix="min"
              onApply={(t) => {
                if (t.trim() === "") return set({ duration: null });
                const v = num(t, props.onError);
                if (v != null) set({ duration: v > 0 ? v * 60 : null });
              }}
            />
          </Row>
          {o.pattern === "Anchored" && (
            <>
              <Row label="Hot leg" title="Bearing of the hot leg">
                {field(o.hot_leg, 1, "°", "hot_leg")}
              </Row>
              <Row label="Leg length">{field(o.leg_length, metric ? 1000 : NM, metric ? "km" : "nm", "leg_length", null, 1)}</Row>
              <Row label="Width" title="From 5 to 50 nm (9.25 to 92.5 km)">
                {field(o.width, metric ? 1000 : NM, metric ? "km" : "nm", "width", null, 1)}
              </Row>
              <Row label="Turns">
                <select value={o.clockwise ? "r" : "l"} onChange={(e) => set({ clockwise: e.target.value === "r" })}>
                  <option value="l">left (counter-clockwise)</option>
                  <option value="r">right (clockwise)</option>
                </select>
              </Row>
            </>
          )}
          {o.conditional && (
            <p className="note hint">It also has other start or stop conditions; they stay as set in the DCS mission editor.</p>
          )}
          <p className="note hint">The outline on the map is approximate.</p>
        </div>
      )}
    </div>
  );
}

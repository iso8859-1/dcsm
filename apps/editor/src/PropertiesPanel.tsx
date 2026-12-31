// Properties of the selected group, one of its units, and the selected
// waypoint. Values apply on Enter or when a field is left (one undo step
// each); Esc reverts the input.
import { useEffect, useState, type ReactNode } from "react";
import type { Airbase, Attack, Group, GroupProps, MapPick, OptionValue, Orbit, PayloadChange, Stand, Start, UnitProps, Waypoint, WaypointKind, WaypointProps } from "./api";
import { MOVEMENTS } from "./api";
import { airfieldsFor, fits, moveUnit, taken, type Sizes } from "./parking";
import { TypePicker } from "./TypePicker";
import { HeadingDial } from "./HeadingDial";
import { WaypointOptions } from "./WaypointOptions";
import { OrbitEditor } from "./OrbitEditor";
import { AttackEditor, useAttackOptions } from "./AttackEditor";
import { LoadoutSummary } from "./LoadoutPanel";
import { isPlayer } from "./RadioPanel";

export type Units = "metric" | "imperial";

const FT = 0.3048;
const KN = 1852 / 3600;

const AIR_SKILLS = ["Average", "Good", "High", "Excellent", "Random", "Player", "Client"];
const GROUND_SKILLS = ["Average", "Good", "High", "Excellent", "Random"];

const isAir = (g: Group) => g.category === "plane" || g.category === "helicopter";

/// The start of a group from its first waypoint's type.
function startOf(g: Group): Start | "runway" | "other" {
  switch (g.start) {
    case "TakeOffParking":
      return "parking";
    case "TakeOffParkingHot":
      return "parking_hot";
    case "TakeOffGround":
      return "ground";
    case "TakeOffGroundHot":
      return "ground_hot";
    case "TakeOff":
      return "runway";
    case null:
      return "other";
    default:
      return g.start.startsWith("TakeOff") || g.start === "Land" ? "other" : "air";
  }
}

/// A text or number field that applies its value on Enter or blur.
export function Field(props: {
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

export function Row(props: { label: string; children: ReactNode; title?: string }) {
  return (
    <label className="row" title={props.title}>
      <span className="label">{props.label}</span>
      {props.children}
    </label>
  );
}

/// Parses a number field; reports an error for anything else.
export function num(text: string, onError: (m: string) => void): number | null {
  const v = Number(text.trim().replace(",", "."));
  if (text.trim() === "" || !Number.isFinite(v)) {
    onError(`"${text}" is not a number`);
    return null;
  }
  return v;
}

const round = (v: number, digits = 0) => String(Math.round(v * 10 ** digits) / 10 ** digits);

/// Start type of an aircraft group. Choosing a parking start for a group not
/// yet parked starts choosing a spot on the map; ground starts are only for
/// helicopters.
function StartRow(props: { group: Group; onChange: (s: Start) => void; canPark: boolean; onPick: () => void }) {
  const g = props.group;
  const current = startOf(g);
  const parked = current === "parking" || current === "parking_hot";
  const heli = g.category === "helicopter";
  const options: { value: Start | "runway" | "other"; label: string; enabled: boolean }[] = [
    { value: "parking", label: parked ? "Parking, cold" : "Parking, cold…", enabled: parked || props.canPark },
    { value: "parking_hot", label: "Parking, hot", enabled: parked },
    { value: "runway", label: "Runway", enabled: true },
    { value: "ground", label: "Ground, cold", enabled: heli },
    { value: "ground_hot", label: "Ground, hot", enabled: heli },
    { value: "air", label: "In the air", enabled: true },
  ];
  return (
    <Row
      label="Start"
      title={
        parked || current === "runway"
          ? "Changing to the air or a ground start detaches the group from its airfield, FARP or ship"
          : props.canPark
            ? "Parking: then click a parking spot on the map"
            : "No parking spots known for this map: read it with Read map"
      }
    >
      <select
        value={current}
        onChange={(e) => {
          const v = e.target.value;
          if (v === current || v === "other") return;
          if (v === "parking" && !parked) props.onPick();
          else props.onChange(v as Start);
        }}
      >
        {current === "other" && <option value="other">{g.start ?? "—"}</option>}
        {options.map((o) => (
          <option key={o.value} value={o.value} disabled={!o.enabled && o.value !== current}>
            {o.label}
          </option>
        ))}
      </select>
    </Row>
  );
}

/// A list of airfields.
function FieldSelect(props: { fields: Airbase[]; value: number | null; onChange: (id: number) => void }) {
  const { fields, value } = props;
  return (
    <select className="fields" value={value ?? ""} onChange={(e) => props.onChange(Number(e.target.value))}>
      {!fields.some((b) => b.id === value) && <option value={value ?? ""}>unknown ({value ?? "none"})</option>}
      {fields.map((b) => (
        <option key={b.id} value={b.id}>
          {b.name}
        </option>
      ))}
    </select>
  );
}

/// What kind of waypoint it is: aircraft choose it, for ground units it is
/// how they move.
function TypeRows(props: {
  group: Group;
  waypoint: Waypoint;
  index: number;
  fields: Airbase[];
  onType: (kind: WaypointKind, airbase: number | null) => void;
  onMovement: (action: string) => void;
}) {
  const { group: g, waypoint: wp, index } = props;
  const text = (wp.type ?? "—") + (wp.action && wp.action !== wp.type ? ` · ${wp.action}` : "");
  if (g.category === "vehicle") {
    return (
      <Row label="Formation" title="How the units move to the next waypoint. On road puts the waypoint on the nearest road; legs between two such waypoints follow the roads">
        <select value={wp.action ?? ""} onChange={(e) => props.onMovement(e.target.value)}>
          {!MOVEMENTS.some((m) => m.value === wp.action) && <option value={wp.action ?? ""}>{wp.action ?? "—"}</option>}
          {MOVEMENTS.map((m) => (
            <option key={m.value} value={m.value}>
              {m.label}
            </option>
          ))}
        </select>
      </Row>
    );
  }
  if (!isAir(g) || wp.type?.startsWith("TakeOff")) {
    return (
      <Row label="Type" title={isAir(g) ? "The group starts here: change it under Start" : undefined}>
        <span className="value">{text}</span>
      </Row>
    );
  }
  const kind: WaypointKind | "" =
    wp.type === "Land" ? "landing" : wp.type !== "Turning Point" ? "" : wp.action === "Fly Over Point" ? "fly_over" : "turning_point";
  const last = index > 0 && index === g.route.length - 1;
  return (
    <>
      <Row label="Type">
        <select value={kind} onChange={(e) => props.onType(e.target.value as WaypointKind, null)}>
          {kind === "" && <option value="">{text}</option>}
          <option value="turning_point">Turning point</option>
          <option value="fly_over">Fly over point</option>
          <option value="landing" disabled={!last && kind !== "landing"}>
            {last || kind === "landing" ? "Landing" : "Landing (last waypoint only)"}
          </option>
        </select>
      </Row>
      {kind === "landing" && (
        <Row label="Airfield">
          {wp.linked && wp.airbase == null ? (
            <span className="value">FARP or ship</span>
          ) : (
            <FieldSelect fields={props.fields} value={wp.airbase} onChange={(id) => props.onType("landing", id)} />
          )}
        </Row>
      )}
    </>
  );
}

export function PropertiesPanel(props: {
  group: Group;
  waypoint: number | null;
  units: Units;
  onUnits: (u: Units) => void;
  onSelectWaypoint: (index: number | null) => void;
  setGroup: (p: GroupProps) => void;
  /// `airbase`: whose runway.
  setStart: (s: Start, airbase?: number) => void;
  /// `airbase`: where to land; null: the nearest airfield.
  setWaypointType: (index: number, kind: WaypointKind, airbase: number | null) => void;
  /// How ground units move from a waypoint on.
  setMovement: (index: number, action: string) => void;
  airbases: Airbase[];
  groups: Group[];
  parkingPick: boolean;
  onParkingPick: (on: boolean) => void;
  park: (airbase: number, stands: Stand[]) => void;
  sizes: Sizes;
  unitIndex: number;
  onSelectUnit: (index: number) => void;
  /// Changes a unit's type (an aircraft's: the whole flight's).
  setUnitType: (index: number, type: string) => void;
  /// The group's country as the mission names it.
  country: string;
  onDuplicate: () => void;
  onDelete: () => void;
  /// Adds a unit like the last one, or of `type` (ground units, ships).
  onAddUnit: (type?: string) => Promise<void>;
  onRemoveUnit: (index: number) => void;
  setUnit: (index: number, p: UnitProps) => void;
  setWaypoint: (index: number, p: WaypointProps) => void;
  /// Sets a waypoint option (null removes it); `entry` is its place in the task list.
  setOption: (index: number, key: string, value: OptionValue | null, entry: number | null) => void;
  /// Sets the orbit at a waypoint; null removes it.
  setOrbit: (index: number, orbit: Orbit | null) => void;
  /// Adds an attack at a waypoint (no entry), changes or removes it (null).
  setAttack: (index: number, entry: number | null, attack: Attack | null) => void;
  mapPick: MapPick | null;
  onMapPick: (p: MapPick | null) => void;
  /// Changes the payload of some units; none: of all.
  setPayload: (units: number[], change: PayloadChange) => void;
  /// Opens the radio channels of the selected unit.
  onRadio: () => void;
  /// Opens the loadout of the selected unit.
  onLoadout: () => void;
  onError: (m: string) => void;
}) {
  const { group: g, units } = props;
  const unitIndex = Math.max(0, Math.min(props.unitIndex, g.units.length - 1));
  const setUnitIndex = props.onSelectUnit;
  const unit = g.units[unitIndex];
  const [picking, setPicking] = useState(false);
  useEffect(() => setPicking(false), [g.file, unitIndex]);
  const air = isAir(g);
  const attacks = useAttackOptions(g);
  const fields = airfieldsFor(g.category, props.airbases);
  const wp = props.waypoint != null ? g.route[props.waypoint] : undefined;
  const airbase = g.airbase != null ? props.airbases.find((a) => a.id === g.airbase && a.parking.length > 0) : undefined;
  // Stands the selected unit can move to: its own and the free ones that suit it.
  const unitStandOptions = (() => {
    if (!airbase || !unit || unit.parking == null) return [];
    const busy = taken(props.groups, airbase.id);
    return airbase.parking
      .filter((s) => s.index === unit.parking || (!busy.has(s.index) && fits(s, g, props.sizes, unitIndex)))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
  })();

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
          {air && attacks && attacks.main_tasks.length > 0 ? (
            <select
              value={g.task}
              onChange={(e) => props.setGroup({ task: e.target.value })}
              title="DCS's main task: it decides which attacks the group can have"
            >
              {!attacks.main_tasks.includes(g.task) && <option>{g.task}</option>}
              {attacks.main_tasks.map((t) => (
                <option key={t}>{t}</option>
              ))}
            </select>
          ) : (
            <span className="value">{g.task}</span>
          )}
        </Row>
      )}
      {g.task && g.task_incomplete && (
        <p className="note hint warn">
          The automatic task of {g.task} is missing: the group does not act on its own.{" "}
          <button className="pick" onClick={() => props.setGroup({ task: g.task! })}>
            Add it
          </button>
        </p>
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
      {air && g.route.length > 0 && (
        <StartRow
          group={g}
          onChange={props.setStart}
          canPark={props.airbases.some((a) => a.parking.length > 0)}
          onPick={() => props.onParkingPick(true)}
        />
      )}
      {air && g.start === "TakeOff" && g.airbase != null && (
        <Row label="Airfield">
          <FieldSelect fields={fields} value={g.airbase} onChange={(id) => props.setStart("runway", id)} />
        </Row>
      )}
      {air && ((airbase && g.start !== "TakeOff") || props.parkingPick) && (
        <Row label="Parking">
          <span className="value">{airbase?.name ?? ""}</span>
          <button
            className={props.parkingPick ? "pick active" : "pick"}
            onClick={(e) => {
              e.preventDefault();
              props.onParkingPick(!props.parkingPick);
            }}
            title="Click a parking spot on the map: the group's first unit goes there, the others to the nearest free spots. Esc cancels."
          >
            {props.parkingPick ? "Click a spot… (Esc)" : "Choose on map"}
          </button>
        </Row>
      )}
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
      <div className="actions">
        <button onClick={props.onDuplicate} title="A copy beside it (parked groups: on the nearest free parking spots)">
          Duplicate
        </button>
        <button onClick={props.onDelete} title="Ctrl+Z brings it back">
          Delete group
        </button>
      </div>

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
          <Row label="Type" title={unit.type}>
            <span className="value">{unit.type}</span>
            {air && (
              <button className="pick" onClick={(e) => (e.preventDefault(), setPicking(!picking))}>
                {picking ? "Cancel" : "Change…"}
              </button>
            )}
          </Row>
          {!air && (
            // Ground units and ships: each unit has its own type, chosen here.
            <TypePicker
              country={props.country}
              category={g.category}
              value={unit.type}
              remember={`type-${g.category}`}
              onPick={(t) => {
                if (t.type !== unit.type) props.setUnitType(unitIndex, t.type);
              }}
              onError={props.onError}
            />
          )}
          {air && picking && (
            <>
              {air && <p className="note hint">Changes the type of the whole flight; payload and livery go back to DCS's defaults.</p>}
              <TypePicker
                country={props.country}
                category={g.category}
                value={unit.type}
                remember={`change-${g.category}`}
                onPick={(t) => {
                  setPicking(false);
                  if (t.type !== unit.type) props.setUnitType(unitIndex, t.type);
                }}
                onError={props.onError}
              />
            </>
          )}
          {unitStandOptions.length > 0 && airbase && (
            <Row label="Parking spot" title="Free spots at this airfield that take this kind of aircraft">
              <select
                value={unit.parking ?? ""}
                onChange={(e) => {
                  const to = airbase.parking.find((s) => s.index === Number(e.target.value));
                  if (!to) return;
                  const result = moveUnit(g, airbase, unitIndex, to, props.groups, props.sizes);
                  if (typeof result === "string") props.onError(result);
                  else props.park(airbase.id, result);
                }}
              >
                {unitStandOptions.map((s) => (
                  <option key={s.index} value={s.index}>
                    {s.name}
                    {s.shelter ? " (shelter)" : ""}
                  </option>
                ))}
              </select>
            </Row>
          )}
          <Row label="Skill">
            <select value={unit.skill ?? ""} onChange={(e) => props.setUnit(unitIndex, { skill: e.target.value })}>
              {unit.skill == null && <option value="">—</option>}
              {(air ? AIR_SKILLS : GROUND_SKILLS).map((s) => (
                <option key={s}>{s}</option>
              ))}
            </select>
          </Row>
          {air && (
            <LoadoutSummary
              group={g}
              unitIndex={unitIndex}
              metric={metric}
              onOpen={props.onLoadout}
              onChange={props.setPayload}
              onError={props.onError}
            />
          )}
          {air && isPlayer(unit.skill) && (
            <Row label="Radios">
              <span className="value">Channels</span>
              <button className="pick" onClick={props.onRadio} title="The preset channels of the aircraft's radios">
                Edit…
              </button>
            </Row>
          )}
          <Row label="Heading">
            <div className="heading-row">
              <HeadingDial value={unit.heading} onChange={(v) => props.setUnit(unitIndex, { heading: v })} />
              <Field
                number
                value={round(unit.heading)}
                suffix="°"
                onApply={(t) => {
                  const v = num(t, props.onError);
                  if (v != null) props.setUnit(unitIndex, { heading: v });
                }}
              />
            </div>
          </Row>
          <div className="actions">
            <button
              disabled={air && g.units.length >= 4}
              title={air && g.units.length >= 4 ? "An aircraft group has at most 4 units" : air ? "A copy of the last unit (Insert key)" : "A copy of the last unit, selected: then click its type above (Insert key)"}
              onClick={() => props.onAddUnit().then(() => setUnitIndex(g.units.length))}
            >
              Add unit
            </button>
            <button
              disabled={g.units.length < 2}
              title={g.units.length < 2 ? "A group needs at least one unit" : `Remove ${unit.name} (Delete key, when no waypoint is selected)`}
              onClick={() => {
                props.onRemoveUnit(unitIndex);
                setUnitIndex(Math.max(0, unitIndex - 1));
              }}
            >
              Remove unit
            </button>
          </div>
          {!air && g.units.length > 1 && (
            <p className="note hint">On the map, drag unit 1 to move the group (Ctrl: only unit 1); other units move alone.</p>
          )}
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
          <p className="note hint">
            Ctrl+click on the map adds a waypoint at the end
            {g.route.length > 1 ? "; drag a handle between two waypoints to insert one" : ""}.
          </p>
          {wp && props.waypoint != null && (
            <>
              <Row label="Name">
                <Field
                  value={wp.name ?? ""}
                  placeholder="(none)"
                  onApply={(name) => props.setWaypoint(props.waypoint!, { name })}
                />
              </Row>
              <TypeRows
                group={g}
                waypoint={wp}
                index={props.waypoint}
                fields={fields}
                onType={(kind, airbase) => props.setWaypointType(props.waypoint!, kind, airbase)}
                onMovement={(action) => props.setMovement(props.waypoint!, action)}
              />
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
              {air && (
                <OrbitEditor
                  waypoint={wp}
                  last={props.waypoint === g.route.length - 1}
                  metric={metric}
                  onSet={(o) => props.setOrbit(props.waypoint!, o)}
                  onError={props.onError}
                />
              )}
              <AttackEditor
                group={g}
                waypoint={wp}
                options={attacks}
                groups={props.groups}
                airbases={props.airbases}
                metric={metric}
                onSet={(entry, a) => props.setAttack(props.waypoint!, entry, a)}
                pick={props.mapPick}
                onPick={props.onMapPick}
                onError={props.onError}
              />
              <WaypointOptions
                category={g.category}
                waypoint={wp}
                metric={metric}
                onSet={(key, value, entry) => props.setOption(props.waypoint!, key, value, entry)}
                onError={props.onError}
              />
            </>
          )}
        </>
      )}
    </div>
  );
}

// The Mission tab: name and briefing texts, date and time, weather,
// enforced options, bullseyes and coalitions, as in the DCS editor.
import { Fragment, useEffect, useState, type ReactNode } from "react";
import * as api from "./api";
import type { DocState, EditResult, SettingChange, SettingsView } from "./api";
import { Field, Row } from "./PropertiesPanel";

const KN = 1852 / 3600;
const HPA_PER_MMHG = 1.333224;
const INHG_PER_MMHG = 1 / 25.4;

/// Cloud presets of the DCS editor (Config/Effects/clouds.lua): id, short
/// name, METAR, base range in metres.
const CLOUD_PRESETS: [string, string, string, number, number][] = [
  ["Preset1", "Light Scattered 1", "FEW/SCT 7/8", 840, 4200],
  ["Preset2", "Light Scattered 2", "FEW/SCT 8/10 SCT 23/24", 1260, 2520],
  ["Preset3", "High Scattered 1", "SCT 8/9 FEW 21", 840, 2520],
  ["Preset4", "High Scattered 2", "SCT 8/10 FEW/SCT 24/26", 1260, 2520],
  ["Preset5", "Scattered 1", "SCT 14/17 FEW 27/29 BKN 40", 1260, 4620],
  ["Preset6", "Scattered 2", "SCT/BKN 8/10 FEW 40", 1260, 4200],
  ["Preset7", "Scattered 3", "BKN 7.5/12 SCT/BKN 21/23 SCT 40", 1680, 5040],
  ["Preset8", "High Scattered 3", "SCT/BKN 18/20 FEW 36/38 FEW 40", 3780, 5460],
  ["Preset9", "Scattered 4", "BKN 7.5/10 SCT 20/22 FEW41", 1680, 3780],
  ["Preset10", "Scattered 5", "SCT/BKN 18/20 FEW36/38 FEW 40", 1260, 4200],
  ["Preset11", "Scattered 6", "BKN 18/20 BKN 32/33 FEW 41", 2520, 5460],
  ["Preset12", "Scattered 7", "BKN 12/14 SCT 22/23 FEW 41", 1680, 3360],
  ["Preset13", "Broken 1", "BKN 12/14 BKN 26/28 FEW 41", 1680, 3360],
  ["Preset14", "Broken 2", "BKN LYR 7/16 FEW 41", 1680, 3360],
  ["Preset15", "Broken 3", "SCT/BKN 14/18 BKN 24/27 FEW 40", 840, 5040],
  ["Preset16", "Broken 4", "BKN 14/18 BKN 28/30 FEW 40", 1260, 4200],
  ["Preset17", "Broken 5", "BKN/OVC LYR 7/13 20/22 32/34", 0, 2520],
  ["Preset18", "Broken 6", "BKN/OVC LYR 13/15 25/29 38/41", 0, 3780],
  ["Preset19", "Broken 7", "OVC 9/16 BKN/OVC LYR 23/24 31/33", 0, 2940],
  ["Preset20", "Broken 8", "BKN/OVC 13/18 BKN 28/30 SCT FEW 38", 0, 3780],
  ["Preset21", "Overcast 1", "BKN/OVC LYR 7/8 17/19", 1260, 4200],
  ["Preset22", "Overcast 2", "BKN LYR 7/10 17/20", 420, 4200],
  ["Preset23", "Overcast 3", "BKN LYR 11/14 18/25 SCT 32/35", 840, 3360],
  ["Preset24", "Overcast 4", "BKN/OVC 3/7 17/22 BKN 34", 420, 2520],
  ["Preset25", "Overcast 5", "OVC LYR 12/14 22/25 40/42", 420, 3360],
  ["Preset26", "Overcast 6", "OVC 9/15 BKN 23/25 SCT 32", 420, 2940],
  ["Preset27", "Overcast 7", "OVC 8/15 SCT/BKN 25/26 34/36", 420, 2520],
  ["RainyPreset1", "Overcast And Rain 1", "VIS 3-5KM RA OVC 3/15 28/30 FEW 40", 420, 2940],
  ["RainyPreset2", "Overcast And Rain 2", "VIS 1-5KM RA BKN/OVC 3/11 SCT 18/29 FEW 40", 840, 2520],
  ["RainyPreset3", "Overcast And Rain 3", "VIS 3-5KM RA OVC LYR 6/18 19/21 SCT 34", 840, 2520],
  ["RainyPreset4", "Light Rain 1", "SCT/BKN 18/20 FEW36/38 FEW 40", 1260, 4200],
  ["RainyPreset5", "Light Rain 2", "BKN/OVC LYR 7/13 20/22 32/34", 1260, 2520],
  ["RainyPreset6", "Light Rain 3", "OVC 9/16 BKN/OVC LYR 23/24 31/33", 1260, 2940],
  ["NEWRAINPRESET4", "Light Rain 4", "", 840, 5174],
];

/// Ice halo (Config/Effects/icehalo.lua): where, and which kind.
const HALO_WHERE: [string, string][] = [
  ["off", "Off"],
  ["auto", "Auto"],
  ["AtmoHighClouds", "On all mediums"],
  ["CirrusOnly", "On cirrus"],
  ["HighClouds", "On cirrus and high volumetric clouds"],
  ["VolumetricOnly", "On high volumetric clouds"],
];
const HALO_KIND: [string, string][] = [
  ["AllKinds", "All kinds of ice halo"],
  ["BasicHaloCircle", "22° halo"],
  ["BasicHaloWithSundogs", "22° halo with sundogs"],
  ["BasicSundogsTangents", "22° halo, sundogs and tangent arcs"],
  ["SundogsArcs", "Parhelia, arcs, subsun, subparhelia"],
  ["Tangents", "Circumscribed halo"],
];

/// Multiplayer places without an aircraft.
const ROLES: [string, string, string][] = [
  ["artillery_commander", "Tactical commander", "Commands the ground units of its side"],
  ["instructor", "Game master", "Runs the mission as a whole"],
  ["forward_observer", "Forward observer", "JTAC"],
  ["observer", "Observer", "Only watches"],
];

const PRECIPITATION = ["None", "Rain", "Thunderstorm", "Snow", "Snowstorm"];

/// Options a mission can enforce (Options/optionsDb.lua, setEnforceable),
/// with the DCS editor's labels. `help` says what it does when on.
type OptionDef = { key: string; label: string; help: string; values?: [unknown, string][]; range?: [number, number] };
const OPTIONS: OptionDef[] = [
  {
    key: "permitCrash",
    label: "Permit crash recovery",
    help: "Players whose aircraft is destroyed, or who eject, may go on in a new, undamaged one.",
  },
  {
    key: "externalViews",
    label: "External views",
    help: "Players may look at their own aircraft and others from outside during the flight.",
  },
  {
    key: "padlock",
    label: "Padlock",
    help: "Players may lock their view on a vehicle or a point on the ground, so that it stays in sight.",
  },
  {
    key: "fuel",
    label: "Unlimited fuel",
    help: "Fuel is never used up. The aircraft stays as heavy as it is, though.",
  },
  {
    key: "weapons",
    label: "Unlimited weapons",
    help: "Weapons are replaced as soon as they are fired or dropped.",
  },
  {
    key: "radio",
    label: "Radio assist",
    help: "Voice calls warn of approaching threats and launches, and tell when a weapon is within its launch limits.",
  },
  {
    key: "immortal",
    label: "Immortal",
    help: "The player's aircraft or vehicle takes no damage.",
  },
  {
    key: "easyFlight",
    label: "Easy flight",
    help: "Simplified flight model. Not all aircraft modules have one.",
  },
  {
    key: "easyCommunication",
    label: "Easy communication",
    help: "Radios tune themselves to whoever is called, and the radio menu lists only those within reach. Off: players set the frequencies by hand.",
  },
  {
    key: "miniHUD",
    label: "Mini HUD",
    help: "The basic HUD symbols are always on the screen, wherever the pilot looks. For Flaming Cliffs aircraft.",
  },
  {
    key: "cockpitVisualRM",
    label: "Cockpit visual recon mode",
    help: "Players may mark an object on the ground from the cockpit, which shows it on the maps of their side: the right mouse button shows a cross, the left one selects.",
  },
  {
    key: "accidental_failures",
    label: "Random system failures",
    help: "Engines and systems of the players' aircraft may fail at random.",
  },
  {
    key: "unrestrictedSATNAV",
    label: "Unrestricted SATNAV",
    help: "Satellite navigation works for every aircraft that has it, whatever its country and the date of the mission.",
  },
  {
    key: "gWarmUp",
    label: "G warm-up in air",
    help: "Players who start in the air count as having done their G warm-up already. No effect on other starts.",
  },
  {
    key: "userMarks",
    label: "F10 map user marks",
    help: "Players may place marks on the F10 map and name them.",
  },
  {
    key: "RBDAI",
    label: "Battle damage assessment",
    help: "Hits by the player are listed at the left edge of the screen with the damage done, in percent. Destroyed targets are red, damaged ones yellow.",
  },
  {
    key: "cockpitStatusBarAllowed",
    label: "Cockpit status bar",
    help: "A bar in the cockpit view shows coordinates and flight data such as speed and altitude.",
  },
  {
    key: "wakeTurbulence",
    label: "Wake turbulence",
    help: "Aircraft leave turbulent air behind them: noticeable in formation, when refuelling in the air and close behind an opponent.",
  },
  {
    key: "labels",
    label: "Labels",
    help: "Text or symbols next to units in the world, which make them easy to spot.\nFrom the most to the least help: Full, Abbreviated, Symbol only, Dot neutral (does not tell the sides apart), No labels.",
    values: [
      [1, "Full"],
      [2, "Abbreviated"],
      [3, "Symbol only"],
      [4, "Dot neutral"],
      [0, "No labels"],
    ],
  },
  {
    key: "spottingDot",
    label: "Spotting dot",
    help: "Dots that make distant units easier to see. Unlike labels, the cockpit and the landscape cover them.\nAuto: the size suits each player's screen or VR headset. 1 or 2 pixels: the same for all.",
    values: [
      [0, "Off"],
      [3, "Auto"],
      [1, "1 pixel"],
      [2, "2 pixels"],
    ],
  },
  {
    key: "optionsView",
    label: "F10 view",
    help: "What players see on the F10 map in flight.\nMap only: no units\nMy aircraft: only the player's own\nFog of war: their own side, and enemies it has detected\nAllies only: their own side\nAll: every unit\nExtended: set for each role. The details can only be changed in the DCS editor.",
    values: [
      ["optview_onlymap", "Map only"],
      ["optview_myaircraft", "My aircraft"],
      ["optview_allies", "Fog of war"],
      ["optview_onlyallies", "Allies only"],
      ["optview_all", "All"],
      ["optview_extended", "Extended"],
    ],
  },
  {
    key: "civTraffic",
    label: "Civil traffic",
    help: "How dense the traffic on roads and railways is.",
    values: [
      ["", "Off"],
      ["low", "Low"],
      ["medium", "Medium"],
      ["high", "High"],
    ],
  },
  {
    key: "geffect",
    label: "G-effect",
    help: "How strongly G forces act on the pilot, such as blackouts in tight turns.",
    values: [
      ["none", "None"],
      ["reduced", "Reduced"],
      ["realistic", "Realistic"],
    ],
  },
  {
    key: "birds",
    label: "Birds",
    help: "How likely bird strikes are at low altitude, in percent: 0 none, 100 realistic, 1000 ten times as many.",
    range: [0, 1000],
  },
];

const TEXTS: [string, string, number][] = [
  ["sortie", "Name", 1],
  ["descriptionText", "Situation", 6],
  ["descriptionBlueTask", "Blue task", 4],
  ["descriptionRedTask", "Red task", 4],
  ["descriptionNeutralsTask", "Neutral task", 3],
];

const pad = (n: number) => String(n).padStart(2, "0");

function TextBox(props: { value: string; rows: number; onApply: (v: string) => void }) {
  const [text, setText] = useState(props.value);
  useEffect(() => setText(props.value), [props.value]);
  const apply = () => text !== props.value && props.onApply(text);
  return props.rows === 1 ? (
    <Field value={props.value} onApply={props.onApply} />
  ) : (
    <textarea
      rows={props.rows}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={apply}
      onKeyDown={(e) => {
        if (e.key === "Escape") setText(props.value);
        e.stopPropagation();
      }}
    />
  );
}

const SIDES: [string, string][] = [
  ["blue", "Blue"],
  ["red", "Red"],
  ["neutrals", "Neutral"],
];

/// The countries of each side; those with groups first.
function Coalitions(props: { sides: SettingsView["coalitions"]; onMove: (id: number, side: string) => void }) {
  const [filter, setFilter] = useState("");
  const wanted = filter.trim().toLowerCase();
  return (
    <>
      <p className="note">
        A country moves with all its groups. Airfields keep their side. Undo takes it back.
      </p>
      <input className="country-filter" placeholder="Find a country" value={filter} onChange={(e) => setFilter(e.target.value)} />
      {SIDES.map(([side, title]) => {
        const all = props.sides[side] ?? [];
        const shown = all
          .filter((c) => c.name.toLowerCase().includes(wanted))
          .sort((a, b) => Number(b.groups > 0) - Number(a.groups > 0));
        return (
          <details key={side} className="coalition" open={side !== "neutrals" || !!wanted}>
            <summary>
              <strong className={side}>{title}</strong> ({wanted ? `${shown.length} of ${all.length}` : all.length})
            </summary>
            {shown.map((c) => (
              <div key={c.id} className="row country">
                <span className={c.groups ? "label wide used" : "label wide"}>{c.name}</span>
                {c.groups > 0 && <span className="count">{c.groups === 1 ? "1 group" : `${c.groups} groups`}</span>}
                <select
                  value={side}
                  title={c.groups ? `Move ${c.name} and its groups to another side` : `Move ${c.name} to another side`}
                  aria-label={`Side of ${c.name}`}
                  onChange={(e) => props.onMove(c.id, e.target.value)}
                >
                  {SIDES.map(([s, t]) => (
                    <option key={s} value={s}>
                      {t}
                    </option>
                  ))}
                </select>
              </div>
            ))}
          </details>
        );
      })}
    </>
  );
}

/// Copies what is in the text box of its row, also if not applied yet.
function CopyText({ what }: { what: string }) {
  const [state, setState] = useState<"idle" | "done" | "failed">("idle");
  useEffect(() => {
    if (state === "idle") return;
    const t = setTimeout(() => setState("idle"), 1500);
    return () => clearTimeout(t);
  }, [state]);
  const title = { idle: `Copy text: ${what}`, done: "Copied", failed: "Could not copy" }[state];
  return (
    <button
      className={`copy-text ${state}`}
      title={title}
      aria-label={title}
      onClick={(e) => {
        const text = e.currentTarget.closest(".text-row")?.querySelector("textarea")?.value ?? "";
        navigator.clipboard.writeText(text).then(
          () => setState("done"),
          () => setState("failed"),
        );
      }}
    >
      <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.4">
        {state === "done" ? (
          <path d="M3 8.5 6.5 12 13 4.5" strokeWidth="2" />
        ) : state === "failed" ? (
          <path d="M4 4l8 8M12 4l-8 8" strokeWidth="2" />
        ) : (
          <>
            <rect x="5.5" y="5.5" width="8" height="9" rx="1.5" />
            <path d="M3.5 10.5h-1v-8a1 1 0 0 1 1-1h7v1.5" />
          </>
        )}
      </svg>
    </button>
  );
}

function Section(props: { title: string; children: ReactNode; open?: boolean }) {
  return (
    <details className="settings-section" open={props.open}>
      <summary>{props.title}</summary>
      {props.children}
    </details>
  );
}

export function SettingsPanel(props: {
  doc: DocState | null;
  onState: (state: DocState) => void;
  /// An edit that changes groups.
  onEdit: (edit: Promise<EditResult>) => void;
  onError: (message: string | null) => void;
}) {
  const { doc } = props;
  const [view, setView] = useState<SettingsView | null>(null);
  // Counts refused numbers of slots: their fields go back to what is set.
  const [refused, setRefused] = useState(0);

  // Again after every edit, undo and save.
  useEffect(() => {
    if (!doc) return setView(null);
    let live = true;
    api.missionSettings().then(
      (v) => live && setView(v),
      (e) => live && props.onError(String(e)),
    );
    return () => {
      live = false;
    };
  }, [doc]);

  if (!doc) return <p className="note">Open a mission to see its settings.</p>;
  if (!view) return <p className="note">Reading settings…</p>;

  const change = (label: string, changes: SettingChange[], texts?: Record<string, string>) =>
    api.setMissionSettings(label, changes, texts).then(
      (v) => {
        setView(v);
        props.onState(v.state);
        props.onError(null);
      },
      (e) => props.onError(String(e)),
    );
  const set = (label: string, path: string[], value: unknown) => change(label, [{ path, value }]);
  const number = (text: string, f: (n: number) => void, min = -Infinity, max = Infinity) => {
    const n = Number(text.trim().replace(",", "."));
    if (!Number.isFinite(n)) return props.onError(`Not a number: ${text}`);
    if (n < min || n > max) return props.onError(`Out of range (${min} to ${max}): ${text}`);
    f(n);
  };

  const w = view.weather ?? {};
  const dynamic = w.atmosphere_type === 1;
  const clouds = w.clouds ?? {};
  const preset = CLOUD_PRESETS.find((p) => p[0] === clouds.preset);
  const fogMode: number = w.fog2?.mode ?? (w.enable_fog ? 4 : 1);
  const fog = w.fog2?.manual?.[0] ?? { time: 0, visibility: w.fog?.visibility ?? 100000, thickness: w.fog?.thickness ?? 200 };
  const halo = w.halo ?? { preset: "off" };
  const forced = view.forcedOptions ?? {};
  const date = view.date ?? { Year: 2016, Month: 6, Day: 1 };
  const start = view.startTime ?? 28800;
  const day = Math.floor(start / 86400);
  const secs = start - day * 86400;

  const wind = (key: string, label: string) => {
    const v = w.wind?.[key] ?? { speed: 0, dir: 0 };
    return (
      <Row label={label} title="Direction as the DCS editor shows it">
        <Field
          value={String(Math.round(v.speed * 10) / 10)}
          number
          suffix={`m/s (${Math.round(v.speed / KN)} kn)`}
          onApply={(t) => number(t, (n) => set(`Wind ${label}`, ["weather", "wind", key, "speed"], n), 0, 100)}
        />
        <Field
          value={String(Math.round(v.dir))}
          number
          suffix="°"
          onApply={(t) => number(t, (n) => set(`Wind ${label}`, ["weather", "wind", key, "dir"], Math.round(((n % 360) + 360) % 360)), -360, 720)}
        />
      </Row>
    );
  };

  return (
    <div className="settings props">
      <Section title="Mission" open>
        {TEXTS.map(([field, label, rows]) => (
          <div key={field} className="text-row">
            <span className="text-head">
              <span className="label">{label}</span>
              {rows > 1 && <CopyText what={label} />}
            </span>
            <TextBox value={view.texts[field] ?? ""} rows={rows} onApply={(t) => change(`Mission ${label.toLowerCase()}`, [], { [field]: t })} />
          </div>
        ))}
      </Section>

      <Section title="Date and time" open>
        <Row label="Date">
          <input
            type="date"
            key={`${date.Year}-${date.Month}-${date.Day}`}
            defaultValue={`${String(date.Year).padStart(4, "0")}-${pad(date.Month)}-${pad(date.Day)}`}
            onBlur={(e) => {
              const m = e.target.value.match(/^(\d+)-(\d+)-(\d+)$/);
              if (!m) return;
              const d = { Year: Number(m[1]), Month: Number(m[2]), Day: Number(m[3]) };
              if (d.Year !== date.Year || d.Month !== date.Month || d.Day !== date.Day) set("Date", ["date"], d);
            }}
          />
        </Row>
        <Row label="Start time" title={day > 0 ? `Starts ${day} day(s) after the date` : undefined}>
          <input
            type="time"
            step={1}
            key={start}
            defaultValue={`${pad(Math.floor(secs / 3600))}:${pad(Math.floor(secs / 60) % 60)}:${pad(secs % 60)}`}
            onBlur={(e) => {
              const [h, m, s] = e.target.value.split(":").map(Number);
              if ([h, m].some((x) => Number.isNaN(x))) return;
              const t = day * 86400 + h * 3600 + m * 60 + (s || 0);
              if (t !== start) set("Start time", ["start_time"], t);
            }}
          />
        </Row>
      </Section>

      <Section title="Weather" open>
        {dynamic && (
          <p className="note">
            Dynamic weather (pressure systems): edit the systems in the DCS editor. The values below still apply where
            DCS uses them.
          </p>
        )}
        <Row label="Temperature">
          <Field
            value={String(w.season?.temperature ?? 20)}
            number
            suffix="°C at sea level"
            onApply={(t) => number(t, (n) => set("Temperature", ["weather", "season", "temperature"], Math.round(n * 10) / 10), -50, 50)}
          />
        </Row>
        <Row label="QNH">
          <Field
            value={String(Math.round((w.qnh ?? 760) * HPA_PER_MMHG))}
            number
            suffix={`hPa (${((w.qnh ?? 760) * INHG_PER_MMHG).toFixed(2)} inHg)`}
            onApply={(t) => number(t, (n) => set("QNH", ["weather", "qnh"], Math.round((n / HPA_PER_MMHG) * 100) / 100), 900, 1100)}
          />
        </Row>
        {wind("atGround", "at 10 m")}
        {wind("at2000", "at 2000 m")}
        {wind("at8000", "at 8000 m")}
        <Row label="Turbulence">
          <Field
            value={String((w.groundTurbulence ?? 0) / 10)}
            number
            suffix="m/s"
            onApply={(t) => number(t, (n) => set("Turbulence", ["weather", "groundTurbulence"], Math.round(n * 10)), 0, 60)}
          />
        </Row>
        <Row label="Clouds">
          <select
            value={clouds.preset ?? ""}
            onChange={(e) => {
              const p = CLOUD_PRESETS.find((x) => x[0] === e.target.value);
              const base = p ? Math.min(Math.max(clouds.base ?? p[3], p[3]), p[4]) : (clouds.base ?? 300);
              change("Clouds", [
                { path: ["weather", "clouds", "preset"], value: p ? p[0] : null },
                { path: ["weather", "clouds", "base"], value: base },
              ]);
            }}
          >
            <option value="">No preset (simple clouds)</option>
            {CLOUD_PRESETS.map(([id, name, metar]) => (
              <option key={id} value={id} title={metar}>
                {name}
              </option>
            ))}
          </select>
        </Row>
        {preset && <p className="note">METAR: {preset[2] || "–"}</p>}
        <Row label="Cloud base" title={preset ? `${preset[3]} to ${preset[4]} m for this preset` : undefined}>
          <Field
            value={String(clouds.base ?? 300)}
            number
            suffix={`m (${Math.round((clouds.base ?? 300) / 0.3048)} ft)`}
            onApply={(t) =>
              number(t, (n) => set("Cloud base", ["weather", "clouds", "base"], Math.round(n)), preset ? preset[3] : 0, preset ? preset[4] : 15000)
            }
          />
        </Row>
        {!preset && (
          <>
            <Row label="Thickness">
              <Field
                value={String(clouds.thickness ?? 200)}
                number
                suffix="m"
                onApply={(t) => number(t, (n) => set("Cloud thickness", ["weather", "clouds", "thickness"], Math.round(n)), 0, 2000)}
              />
            </Row>
            <Row label="Density">
              <Field
                value={String(clouds.density ?? 0)}
                number
                suffix="0 to 10"
                onApply={(t) => number(t, (n) => set("Cloud density", ["weather", "clouds", "density"], Math.round(n)), 0, 10)}
              />
            </Row>
            <Row label="Precipitation">
              <select
                value={clouds.iprecptns ?? 0}
                onChange={(e) => set("Precipitation", ["weather", "clouds", "iprecptns"], Number(e.target.value))}
              >
                {PRECIPITATION.map((p, i) => (
                  <option key={p} value={i}>
                    {p}
                  </option>
                ))}
              </select>
            </Row>
          </>
        )}
        <Row label="Visibility">
          <Field
            value={String(w.visibility?.distance ?? 80000)}
            number
            suffix="m"
            onApply={(t) => number(t, (n) => set("Visibility", ["weather", "visibility", "distance"], Math.round(n)), 0, 80000)}
          />
        </Row>
        <Row label="Fog">
          <select
            value={fogMode}
            onChange={(e) => {
              const mode = Number(e.target.value);
              const fog2 = mode === 4 ? { mode, manual: [{ time: 0, visibility: fog.visibility, thickness: fog.thickness }] } : { mode };
              const changes: SettingChange[] = [{ path: ["weather", "fog2"], value: fog2 }];
              // The DCS editor turns dust off with fog.
              if (mode !== 1) changes.push({ path: ["weather", "enable_dust"], value: false });
              change("Fog", changes);
            }}
          >
            <option value={1}>Off</option>
            <option value={2}>Auto (from the weather)</option>
            <option value={4}>Manual</option>
          </select>
        </Row>
        {fogMode === 4 && (
          <>
            <Row label="Fog visibility">
              <Field
                value={String(fog.visibility)}
                number
                suffix="m"
                onApply={(t) =>
                  number(t, (n) => set("Fog", ["weather", "fog2"], { mode: 4, manual: [{ ...fog, visibility: Math.round(n) }] }), 0, 100000)
                }
              />
            </Row>
            <Row label="Fog thickness">
              <Field
                value={String(fog.thickness)}
                number
                suffix="m"
                onApply={(t) =>
                  number(t, (n) => set("Fog", ["weather", "fog2"], { mode: 4, manual: [{ ...fog, thickness: Math.round(n) }] }), 0, 1000)
                }
              />
            </Row>
          </>
        )}
        <Row label="Dust" title={fogMode !== 1 ? "Not with fog" : undefined}>
          <input
            type="checkbox"
            checked={!!w.enable_dust}
            disabled={fogMode !== 1}
            onChange={(e) => set("Dust", ["weather", "enable_dust"], e.target.checked)}
          />
          {w.enable_dust && (
            <Field
              value={String(w.dust_density ?? 0)}
              number
              suffix="m visibility"
              onApply={(t) => number(t, (n) => set("Dust visibility", ["weather", "dust_density"], Math.round(n)), 300, 3000)}
            />
          )}
        </Row>
        <Row label="Ice halo">
          <select
            value={halo.preset ?? "off"}
            onChange={(e) => {
              const p = e.target.value;
              const off = p === "off" || p === "auto";
              set("Ice halo", ["weather", "halo"], off ? { preset: p } : { preset: p, crystalsPreset: halo.crystalsPreset ?? "AllKinds" });
            }}
          >
            {HALO_WHERE.map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </Row>
        {halo.preset && halo.preset !== "off" && halo.preset !== "auto" && (
          <Row label="Halo kind">
            <select value={halo.crystalsPreset ?? "AllKinds"} onChange={(e) => set("Ice halo", ["weather", "halo", "crystalsPreset"], e.target.value)}>
              {HALO_KIND.map(([id, label]) => (
                <option key={id} value={id}>
                  {label}
                </option>
              ))}
            </select>
          </Row>
        )}
      </Section>

      <Section title="Enforced options">
        <p className="note">Options ticked here are the same for every player; the others are each player's own. Point at one to see what it does.</p>
        {OPTIONS.map((o) => {
          const on = o.key in forced;
          const value = forced[o.key];
          const fallback = o.values ? o.values[0][0] : o.range ? 0 : true;
          return (
            <div key={o.key} className="row option-row" title={o.help}>
              <input
                type="checkbox"
                checked={on}
                aria-label={`Enforce ${o.label}`}
                onChange={(e) => set(`${e.target.checked ? "Enforce" : "Release"} ${o.label}`, ["forcedOptions", o.key], e.target.checked ? fallback : null)}
              />
              <span className="label wide">{o.label}</span>
              {on &&
                (o.values ? (
                  <select
                    value={JSON.stringify(value)}
                    onChange={(e) => set(o.label, ["forcedOptions", o.key], JSON.parse(e.target.value))}
                  >
                    {o.values.map(([v, label]) => (
                      <option key={JSON.stringify(v)} value={JSON.stringify(v)}>
                        {label}
                      </option>
                    ))}
                  </select>
                ) : o.range ? (
                  <Field value={String(value)} number onApply={(t) => number(t, (n) => set(o.label, ["forcedOptions", o.key], Math.round(n)), ...o.range!)} />
                ) : (
                  <select value={String(value)} onChange={(e) => set(o.label, ["forcedOptions", o.key], e.target.value === "true")}>
                    <option value="true">On</option>
                    <option value="false">Off</option>
                  </select>
                ))}
            </div>
          );
        })}
      </Section>

      <Section title="Commander slots">
        <p className="note">
          Places in multiplayer without an aircraft. Commanding units needs the Combined Arms module.
        </p>
        <div className="slots">
          <span />
          <strong>Blue</strong>
          <strong>Red</strong>
          <strong>Neutral</strong>
          {ROLES.map(([role, label, title]) => (
            <Fragment key={role}>
              <span className="label" title={title}>
                {label}
              </span>
              {["blue", "red", "neutrals"].map((s) => (
                <span key={s}>
                  <Field
                    key={refused}
                    number
                    value={String(view.groundControl.roles[role]?.[s] ?? 0)}
                    onApply={(t) => {
                      let ok = false;
                      number(
                        t,
                        (n) => {
                          ok = true;
                          set(`${label} slots ${s}`, ["groundControl", "roles", role, s], Math.round(n));
                        },
                        0,
                        100,
                      );
                      if (!ok) setRefused((k) => k + 1);
                    }}
                  />
                  {view.groundControl.locked[role]?.includes(s) && (
                    <button
                      title="These places need a password, set in the DCS editor. Click to remove it."
                      onClick={() => set(`Remove ${label} password ${s}`, ["groundControl", "passwords", role, s], null)}
                    >
                      🔒
                    </button>
                  )}
                </span>
              ))}
            </Fragment>
          ))}
        </div>
        <div className="row option-row">
          <input
            type="checkbox"
            checked={view.groundControl.isPilotControlVehicles}
            onChange={(e) => set("Pilots control vehicles", ["groundControl", "isPilotControlVehicles"], e.target.checked)}
          />
          <span className="label wide">Pilots can control vehicles</span>
        </div>
      </Section>

      <Section title="Bullseyes">
        {(["blue", "red", "neutrals"] as const)
          .filter((s) => view.bullseye[s])
          .map((s) => (
            <Row key={s} label={s} title="DCS map coordinates in metres">
              <Field
                value={String(Math.round(view.bullseye[s].x))}
                number
                suffix="N"
                onApply={(t) => number(t, (n) => set(`Bullseye ${s}`, ["coalition", s, "bullseye", "x"], Math.round(n)))}
              />
              <Field
                value={String(Math.round(view.bullseye[s].y))}
                number
                suffix="E"
                onApply={(t) => number(t, (n) => set(`Bullseye ${s}`, ["coalition", s, "bullseye", "y"], Math.round(n)))}
              />
            </Row>
          ))}
      </Section>

      <Section title="Coalitions">
        <Coalitions sides={view.coalitions} onMove={(id, side) => props.onEdit(api.moveCountries([{ id, side }]))} />
      </Section>
    </div>
  );
}

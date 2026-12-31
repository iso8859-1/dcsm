// Channel presets of the radios of player aircraft, over the map. Many
// aircraft can only be tuned to these channels in the cockpit.
import { useEffect, useState } from "react";
import * as api from "./api";
import type { Group, Radio, RadioChange, Radios } from "./api";
import { Field, num } from "./PropertiesPanel";

export const isPlayer = (skill: string | null | undefined) => skill === "Player" || skill === "Client";

/// Without the noise of binary fractions.
const shown = (mhz: number, khz: boolean) => String(Number((khz ? mhz * 1000 : mhz).toFixed(4)));

const MODULATION = ["AM", "FM"];

function limits(r: Radio): string {
  if (r.ranges.length === 0) return "";
  const l = r.ranges.map((x) => {
    const m = x.modulation == null ? "" : ` ${MODULATION[x.modulation] ?? "AM/FM"}`;
    return `${shown(x.min, r.khz)}–${shown(x.max, r.khz)}${m}`;
  });
  return `${l.join(", ")} ${r.khz ? "kHz" : "MHz"}`;
}

export function RadioPanel(props: {
  group: Group;
  unitIndex: number;
  onSelectUnit: (i: number) => void;
  /// Changes some units; none: all players of the unit's type.
  onChange: (units: number[], change: RadioChange) => void;
  onError: (m: string) => void;
  onClose: () => void;
}) {
  const { group: g } = props;
  const index = Math.max(0, Math.min(props.unitIndex, g.units.length - 1));
  const unit = g.units[index];
  const player = isPlayer(unit.skill);
  const others = g.units.filter((u, i) => i !== index && u.type === unit.type && isPlayer(u.skill)).length;
  const [loaded, setLoaded] = useState<{ key: string; radios: Radios } | null>(null);
  const key = `${g.file}/${index}/${unit.type}`;
  // Every edit gives a new group.
  useEffect(() => {
    if (!player) return;
    let live = true;
    api.radioChannels(g.file, index).then(
      (radios) => live && setLoaded({ key, radios }),
      (e) => live && props.onError(String(e)),
    );
    return () => {
      live = false;
    };
  }, [g, index, player, key]);
  const radios = loaded?.key === key ? loaded.radios : null;

  // Counts refused frequencies: their fields go back to what is set.
  const [refused, setRefused] = useState(0);
  const change = (radio: number, channel: number, c: { frequency?: number; modulation?: number; name?: string }) =>
    props.onChange([index], { channels: [{ radio, channel, ...c }] });
  return (
    <div className="los-panel loadout-panel radio-panel props">
      <div className="los-head">
        <strong>Radios: {unit.type}</strong>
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
                {isPlayer(u.skill) ? "" : " (AI)"}
              </option>
            ))}
          </select>
        </div>
      )}
      {!player ? (
        <p className="note">Only aircraft of players have channels: set the skill to Player or Client.</p>
      ) : !radios ? (
        <p className="note">Reading its radios…</p>
      ) : radios.radios.length === 0 ? (
        <p className="note">
          DCS has no channels to set for this type, or its files do not tell. If the DCS mission editor shows some, save the mission
          there once: then they can be changed here.
        </p>
      ) : (
        <>
          {!radios.known && (
            <p className="note warn">
              DCS&apos;s files do not name the radios of this type or their limits: these are the channels as the mission stores them.
            </p>
          )}
          {radios.radios.map((r, i) => (
            <div className="radio" key={i}>
              <h4>{r.name}</h4>
              {r.ranges.length > 0 && <p className="note small">{limits(r)}</p>}
              {r.channels.map((c, k) => (
                <div className="row" key={k}>
                  {c.editable_name ? (
                    <Field value={c.name} onApply={(name) => change(i, k, { name })} />
                  ) : (
                    <span className="label" title={c.name}>
                      {c.name}
                    </span>
                  )}
                  <Field
                    key={refused}
                    number
                    value={shown(c.frequency, r.khz)}
                    suffix={r.khz ? "kHz" : "MHz"}
                    onApply={(t) => {
                      const v = num(t, props.onError);
                      if (v == null) return;
                      const f = r.khz ? v / 1000 : v;
                      if (r.ranges.length > 0 && !r.ranges.some((x) => f >= x.min - 1e-6 && f <= x.max + 1e-6)) {
                        props.onError(`${r.name} can tune ${limits(r)}`);
                        setRefused((n) => n + 1);
                      } else change(i, k, { frequency: f });
                    }}
                  />
                  {c.choice ? (
                    <select value={c.modulation ?? 0} onChange={(e) => change(i, k, { modulation: Number(e.target.value) })}>
                      <option value={0}>AM</option>
                      <option value={1}>FM</option>
                    </select>
                  ) : (
                    <span className="modulation">{c.modulation == null ? "" : MODULATION[c.modulation]}</span>
                  )}
                  <span className="link" title={c.connect ? "The group's frequency: changing one changes the other" : undefined}>
                    {c.connect ? "= group" : ""}
                  </span>
                </div>
              ))}
            </div>
          ))}
          <div className="actions">
            {others > 0 && (
              <button onClick={() => props.onChange([], { copy_from: index })} title="The other player aircraft of this type in the group">
                Copy to the whole flight
              </button>
            )}
            <button disabled={!radios.set} onClick={() => props.onChange([index], { reset: true })}>
              Back to the defaults
            </button>
          </div>
          {!radios.set && <p className="note small">Not changed yet: these are the aircraft&apos;s defaults.</p>}
        </>
      )}
    </div>
  );
}

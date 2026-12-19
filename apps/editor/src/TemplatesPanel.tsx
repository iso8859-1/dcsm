// The Templates tab: groups saved with all their settings, in the mission's
// repository (shared through git) or the personal library, to be placed
// again with a click on the map.
import { useEffect, useState } from "react";
import * as api from "./api";
import type { CountryView, DocState, TemplateGroupView, TemplateView, TemplatesView } from "./api";
import { Field, Row } from "./PropertiesPanel";

const SIDES: [string, string][] = [
  ["blue", "Blue"],
  ["red", "Red"],
  ["neutrals", "Neutral"],
];

export interface TemplatePlacing {
  source: string;
  path: string;
  name: string;
  side: string;
  country: string;
  /// For the preview on the map.
  groups: TemplateGroupView[];
}

/// "2 groups, 6 units: Kub 2P25 ln ×4, ..."
function summary(t: TemplateView): string {
  const counts = new Map<string, number>();
  for (const g of t.groups) for (const [type] of g.units) counts.set(type, (counts.get(type) ?? 0) + 1);
  const units = [...counts.values()].reduce((a, b) => a + b, 0);
  const types = [...counts.entries()].map(([type, n]) => (n > 1 ? `${type} ×${n}` : type)).join(", ");
  const groups = t.groups.length === 1 ? "1 group" : `${t.groups.length} groups`;
  return `${groups}, ${units} unit${units === 1 ? "" : "s"}: ${types}`;
}

function SaveForm(props: {
  group: { file: string; name: string } | null;
  onSaved: (v: TemplatesView, name: string, to: string) => void;
  onError: (m: string | null) => void;
}) {
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [radius, setRadius] = useState(0);
  const [to, setTo] = useState("repo");
  useEffect(() => setName(props.group?.name ?? ""), [props.group?.file]);

  if (!props.group) return <p className="note">Select a group to save it as a template.</p>;
  const save = (replace: boolean) =>
    api.saveTemplate(props.group!.file, radius, name, description, to, replace).then(
      (v) => {
        props.onSaved(v, name.trim(), to);
        props.onError(null);
      },
      (e) => {
        const m = String(e);
        if (m.startsWith("EXISTS:")) {
          if (window.confirm(`${m.slice(8)}. Replace it?`)) save(true);
        } else props.onError(m);
      },
    );
  return (
    <div className="template-save">
      <Row label="Name">
        <Field value={name} onApply={setName} />
      </Row>
      <Row label="Description">
        <Field value={description} onApply={setDescription} placeholder="optional" />
      </Row>
      <Row label="With groups" title="Also the groups of the same side with a unit this close to the group's first unit">
        <Field
          value={String(radius)}
          number
          suffix="m around"
          onApply={(t) => {
            const n = Number(t.replace(",", "."));
            if (Number.isFinite(n) && n >= 0) setRadius(n);
            else props.onError(`Not a distance: ${t}`);
          }}
        />
      </Row>
      <Row label="Save to">
        <select value={to} onChange={(e) => setTo(e.target.value)}>
          <option value="repo">This mission (shared through git)</option>
          <option value="library">My library (this computer)</option>
        </select>
      </Row>
      <button disabled={!name.trim()} onClick={() => save(false)}>
        Save {props.group.name} as template
      </button>
    </div>
  );
}

function TemplateItem(props: {
  t: TemplateView;
  countries: CountryView[];
  /// Just saved: shown and pointed out.
  fresh: boolean;
  placing: boolean;
  turn: number;
  onPlace: (p: TemplatePlacing) => void;
  onCopy: () => void;
  onDelete: () => void;
}) {
  const { t } = props;
  const [side, setSide] = useState(t.side || "blue");
  const ofSide = props.countries.filter((c) => c.side === side);
  const [country, setCountry] = useState(t.country);
  useEffect(() => {
    if (!ofSide.some((c) => c.name === country)) setCountry(ofSide.find((c) => c.name === t.country)?.name ?? ofSide[0]?.name ?? "");
  }, [side, props.countries]);
  const [open, setOpen] = useState(false);
  if (t.error) {
    return (
      <li className="template error" title={t.path}>
        <strong>{t.name}</strong>: {t.error}
      </li>
    );
  }
  const other = t.source === "repo" ? "my library" : "this mission";
  return (
    <li
      className={props.placing ? "template placing" : props.fresh ? "template fresh" : "template"}
      ref={(el) => {
        if (el && props.fresh) el.scrollIntoView({ block: "nearest", behavior: "smooth" });
      }}
    >
      <div className="head" onClick={() => setOpen((o) => !o)}>
        <strong>{t.name}</strong>
        <span className="side">
          {t.side} · {t.country}
        </span>
      </div>
      {t.description && <div className="description">{t.description}</div>}
      <div className="summary">{summary(t)}</div>
      {open && (
        <div className="groups">
          {t.groups.map((g, i) => (
            <div key={i}>
              {g.name} ({g.category})
            </div>
          ))}
        </div>
      )}
      <div className="place">
        <select value={side} onChange={(e) => setSide(e.target.value)}>
          {SIDES.map(([id, label]) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
        <select value={country} onChange={(e) => setCountry(e.target.value)}>
          {ofSide.map((c) => (
            <option key={c.name} value={c.name}>
              {c.name}
              {c.used ? "" : " (new)"}
            </option>
          ))}
        </select>
        <button
          className={props.placing ? "active" : undefined}
          disabled={!country}
          title="Then click on the map: the template's first unit goes there. The mouse wheel turns it (Shift: in finer steps), Esc cancels."
          onClick={() => props.onPlace({ source: t.source, path: t.path, name: t.name, side, country, groups: t.groups })}
        >
          {props.placing ? `Click the map… ${props.turn}°` : "Place"}
        </button>
      </div>
      <div className="actions">
        <button className="link" onClick={props.onCopy}>
          copy to {other}
        </button>
        <button className="link" onClick={props.onDelete}>
          delete
        </button>
      </div>
    </li>
  );
}

export function TemplatesPanel(props: {
  doc: DocState | null;
  countries: CountryView[];
  selected: { file: string; name: string } | null;
  placing: TemplatePlacing | null;
  /// Its turn in degrees.
  turn: number;
  onPlace: (p: TemplatePlacing | null) => void;
  onState: (state: DocState) => void;
  onError: (message: string | null) => void;
}) {
  const [view, setView] = useState<TemplatesView | null>(null);
  const [saving, setSaving] = useState(false);
  // The template just saved, to point it out.
  const [fresh, setFresh] = useState<{ name: string; source: string } | null>(null);
  const show = (v: TemplatesView) => {
    setView(v);
    if (v.state) props.onState(v.state);
  };
  // Again after every edit, undo and save.
  useEffect(() => {
    api.templates().then(setView, (e) => props.onError(String(e)));
  }, [props.doc]);

  const copy = (t: TemplateView, replace = false) => {
    const to = t.source === "repo" ? "library" : "repo";
    api.copyTemplate(t.source, t.path, to, replace).then(show, (e) => {
      const m = String(e);
      if (m.startsWith("EXISTS:")) {
        if (window.confirm(`${m.slice(8)}. Replace it?`)) copy(t, true);
      } else props.onError(m);
    });
  };
  const remove = (t: TemplateView) => {
    const sure =
      t.source === "repo" || window.confirm(`Delete ${t.name} from your library? This cannot be undone.`);
    if (sure) api.deleteTemplate(t.source, t.path).then(show, (e) => props.onError(String(e)));
  };

  const list = (source: string) => {
    const ts = view?.templates.filter((t) => t.source === source) ?? [];
    if (ts.length === 0) return <p className="note">None yet.</p>;
    const isFresh = (t: TemplateView) => fresh?.source === source && fresh.name === t.name;
    return (
      <ul className="template-list">
        {ts.map((t) => (
          <TemplateItem
            key={t.path}
            t={t}
            countries={props.countries}
            fresh={isFresh(t)}
            placing={props.placing?.path === t.path && props.placing.source === t.source}
            turn={props.turn}
            onPlace={(p) => props.onPlace(props.placing?.path === p.path ? null : p)}
            onCopy={() => copy(t)}
            onDelete={() => remove(t)}
          />
        ))}
      </ul>
    );
  };

  return (
    <div className="templates props">
      {props.doc ? (
        saving ? (
          <>
            <div className="props-head">
              <h3>Save as template</h3>
              <button className="link" onClick={() => setSaving(false)}>
                close
              </button>
            </div>
            <SaveForm
              group={props.selected}
              onSaved={(v, name, to) => {
                show(v);
                setSaving(false);
                setFresh({ name, source: to });
              }}
              onError={props.onError}
            />
          </>
        ) : (
          <button className="new-group" onClick={() => setSaving(true)}>
            Save selected group as template…
          </button>
        )
      ) : (
        <p className="note">Open a mission to save and place templates.</p>
      )}
      <p className="note">
        To place a template: choose side and country on it, press <b>Place</b>, then click the map. The mouse wheel
        turns it first; Esc cancels.
      </p>
      {props.doc && (
        <>
          <div className="props-head">
            <h3>In this mission</h3>
          </div>
          {fresh?.source === "repo" && (
            <p className="note">Saved with the mission when you save it (like every other change).</p>
          )}
          {list("repo")}
        </>
      )}
      <div className="props-head">
        <h3>My library</h3>
      </div>
      {view?.library && <p className="note path">{view.library}</p>}
      {list("library")}
    </div>
  );
}

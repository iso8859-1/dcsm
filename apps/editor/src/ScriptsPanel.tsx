// The Scripts tab: the mission's Lua scripts, the triggers that load them,
// and one-click scripting frameworks.
import { useEffect, useState } from "react";
import * as api from "./api";
import type { DocState, ScriptsView } from "./api";

function size(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} kB`;
  return `${bytes} B`;
}

export function ScriptsPanel(props: {
  doc: DocState | null;
  externalScripts: boolean;
  onExternalScripts: (on: boolean) => void;
  onState: (state: DocState) => void;
  onError: (message: string | null) => void;
  onNotice: (message: string) => void;
}) {
  const { doc } = props;
  const [view, setView] = useState<ScriptsView | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [name, setName] = useState("");

  // Again after every edit, undo and save (the doc state changes), and when
  // the window gets focus (scripts edited in VS Code).
  useEffect(() => {
    if (!doc) return setView(null);
    let live = true;
    const load = () =>
      api.missionScripts().then(
        (v) => live && setView(v),
        (e) => live && props.onError(String(e)),
      );
    load();
    window.addEventListener("focus", load);
    return () => {
      live = false;
      window.removeEventListener("focus", load);
    };
  }, [doc]);

  if (!doc) return <p className="note">Open a mission to see its scripts.</p>;
  if (!view) return <p className="note">Reading scripts…</p>;

  const act = async (label: string, f: () => Promise<ScriptsView>, done?: string) => {
    setBusy(label);
    try {
      const v = await f();
      setView(v);
      props.onState(v.state);
      props.onError(null);
      if (done) props.onNotice(done);
    } catch (e) {
      props.onError(String(e));
    }
    setBusy(null);
  };
  const vscode = (file: string | null) => api.openInVscode(file).catch((e) => props.onError(String(e)));
  const rules = new Map(view.rules.map((r) => [r.index, r]));
  const missing = view.rules.flatMap((r) =>
    r.scripts.filter((f) => !view.scripts.some((s) => s.name === f)).map((f) => `${f} (rule ${r.index})`),
  );
  const own = view.scripts.filter((s) => !s.loadedBy.some((i) => rules.get(i)?.framework));
  const create = () => {
    const n = name.trim();
    if (!n) return;
    act("new", () => api.newScript(n), `Created scripts/${n.toLowerCase().endsWith(".lua") ? n : n + ".lua"}`).then(() =>
      setName(""),
    );
  };

  return (
    <div className="scripts git">
      <h4>Frameworks</h4>
      <p className="note">
        Downloads the current release into scripts/ and loads it at mission start, before all other scripts. CTLD, CSAR
        and Skynet bring MIST if the mission has none.
      </p>
      <ul className="frameworks">
        {view.frameworks.map((f) => (
          <li key={f.key} className="nolink" title={`${f.summary}\n${f.homepage}`}>
            <span className="name">{f.title}</span>
            <span className="type">{f.installed ? f.installed.replace(/^\S+\s*/, "") : ""}</span>
            <button
              disabled={busy != null}
              onClick={() =>
                act(f.key, () => api.addFramework(f.key), `${f.installed ? "Updated" : "Added"} ${f.title}: save to keep it`)
              }
              title={f.installed ? "Download the current release again" : `Add ${f.title}: ${f.summary}`}
            >
              {busy === f.key ? "Downloading…" : f.installed ? "Update" : "Add"}
            </button>
            {f.installed && (
              <button disabled={busy != null} onClick={() => act(f.key, () => api.removeFramework(f.key))} title="Remove its trigger and files">
                ✕
              </button>
            )}
          </li>
        ))}
      </ul>

      <h4>Scripts ({own.length})</h4>
      {own.length === 0 && <p className="note">No scripts of your own yet.</p>}
      <ul>
        {own.map((s) => (
          <li
            key={s.name}
            onClick={() => view.folder && vscode(s.name)}
            className={view.folder ? undefined : "nolink"}
            title={view.folder ? `Open ${s.name} in VS Code` : "Save the mission as a repository to edit scripts"}
          >
            <span className="name">{s.name}</span>
            <span className="type">
              {s.loadedBy.length === 0
                ? "not loaded"
                : s.loadedBy.map((i) => rules.get(i)?.when ?? `rule ${i}`).join(", ")}{" "}
              · {size(s.size)}
            </span>
          </li>
        ))}
      </ul>
      {missing.length > 0 && <p className="error-note">Missing script files: {missing.join(", ")}</p>}
      <div className="row">
        <input
          placeholder="new-script.lua"
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && create()}
        />
        <button disabled={!name.trim() || busy != null} onClick={create} title="Create the file and load it at mission start, after all other triggers">
          New script
        </button>
      </div>

      <h4>Triggers that load scripts</h4>
      <p className="note">
        {view.rules.length} of {view.ruleCount} trigger rules. Rules of the same kind run in this order.
      </p>
      <ul className="log">
        {view.rules.map((r) => (
          <li key={r.index} title={`${r.scripts.join(", ")}${r.otherActions ? ` and ${r.otherActions} other actions` : ""}`}>
            <span className="name">
              {r.index}. {r.comment || "(no name)"}
            </span>
            <span className="type">
              {r.when}
              {r.conditions ? ", with conditions" : ""}
            </span>
            {!r.framework && r.otherActions === 0 && (
              <button disabled={busy != null} onClick={() => act("rule", () => api.removeScriptRule(r.index))} title="Remove this trigger rule (the files stay)">
                ✕
              </button>
            )}
          </li>
        ))}
      </ul>

      <h4>Working with VS Code</h4>
      <button disabled={!view.folder} onClick={() => vscode(null)} title={view.folder ?? "Save the mission as a repository first"}>
        Open in VS Code
      </button>
      <label className="check" title="The .miz contains small loaders that run the scripts from this repository's scripts/ folder: edit, then restart the mission in DCS. Needs a de-sanitized MissionScripting.lua (os and io). The .miz only works on this computer: build without it to share the mission.">
        <input type="checkbox" checked={props.externalScripts} onChange={(e) => props.onExternalScripts(e.target.checked)} /> Build .miz with
        scripts from the repository (for testing)
      </label>
    </div>
  );
}

// The toolbar's "DCS exports" menu: the dcsm hook, the export missions that
// DCS runs, and importing what they wrote.
import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import * as api from "./api";
import { DCS_FOLDER } from "./drawingFiles";

/// DCS's folder in Saved Games, if it is not found by itself.
const SAVED_GAMES = "dcsm.savedGames";

type Result =
  | { title: string; lines: string[] }
  | { title: string; mission: api.ExportMission; kind: api.ExportKind };

function duration(seconds: number | null) {
  if (seconds == null) return "a few minutes";
  if (seconds < 90) return "about a minute";
  if (seconds < 5400) return `about ${Math.round(seconds / 60)} minutes`;
  return `up to about ${Math.round(seconds / 3600)} hours; you can stop it at any time and keep what is finished`;
}

export function ExportsMenu(props: {
  theatre: string;
  /// After an import: maps, airfields and unit types may be new.
  onImported: () => void;
}) {
  const { theatre } = props;
  const [shown, setShown] = useState(false);
  const [status, setStatus] = useState<api.ExportsStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [result, setResult] = useState<Result | null>(null);
  const [error, setError] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);

  const refresh = useCallback(
    () =>
      api.exportsStatus(localStorage.getItem(DCS_FOLDER), localStorage.getItem(SAVED_GAMES)).then(setStatus, (e) => {
        setShown(false);
        setError(String(e));
      }),
    [],
  );
  useEffect(() => {
    if (!shown) return;
    refresh();
    const away = (e: PointerEvent) => !root.current?.contains(e.target as Node) && setShown(false);
    const escape = (e: KeyboardEvent) => e.key === "Escape" && setShown(false);
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", escape);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", escape);
    };
  }, [shown, refresh]);

  /// Runs an entry of the menu; what it gives is shown in a window.
  const act = async (label: string, f: (saved: string | null) => Promise<Result>) => {
    setShown(false);
    setBusy(label);
    try {
      setResult(await f(localStorage.getItem(SAVED_GAMES)));
    } catch (e) {
      setError(String(e));
    }
    await refresh();
    setBusy(null);
  };
  const setHook = (install: boolean) =>
    act("Hook…", async (saved) => {
      await api.setHook(install, saved);
      return install
        ? {
            title: "The dcsm hook is installed",
            lines: [
              "Restart DCS if it is running: it loads the hook when it starts.",
              "When an export mission runs, the hook adds what missions cannot see: unit types, countries, aircraft sizes and the names of parking spots. In other missions it does nothing.",
            ],
          }
        : { title: "The dcsm hook is removed", lines: ["DCS does not load it any more from its next start."] };
    });
  const writeMission = (kind: api.ExportKind) =>
    act("Writing…", async (saved) => {
      const mission = await api.exportMission(theatre, kind, saved);
      return mission
        ? { title: `Export mission for ${theatre}`, mission, kind }
        : { title: `Export mission for ${theatre}`, lines: [`Everything of ${theatre} is exported already.`] };
    });
  const importExports = () =>
    act("Importing…", async (saved) => {
      try {
        return { title: "Import of finished exports", lines: await api.importExports(saved) };
      } finally {
        props.onImported();
      }
    });
  const chooseSaved = async () => {
    setShown(false);
    const path = await open({ directory: true, title: "DCS's folder in Saved Games (with Missions and Scripts in it)" });
    if (typeof path !== "string") return;
    localStorage.setItem(SAVED_GAMES, path);
    setShown(true);
  };

  const item = (label: string, note: string, onClick: () => void, disabled = false) => (
    <button role="menuitem" onClick={onClick} disabled={disabled}>
      {label}
      <small>{note}</small>
    </button>
  );
  return (
    <div className="menu" ref={root}>
      <button
        onClick={() => setShown((s) => !s)}
        disabled={busy != null}
        aria-haspopup="menu"
        aria-expanded={shown}
        title="What the map's files do not tell: DCS exports it in special missions"
      >
        {busy ?? "DCS exports ▾"}
      </button>
      {shown && status && (
        <div className="menu-items" role="menu">
          {status.saved_games == null ? (
            item("Choose DCS's Saved Games folder…", "It was not found by itself", chooseSaved)
          ) : (
            <>
              {status.hook !== "current" &&
                item(
                  status.hook === "old" ? "Update the dcsm hook" : "Install the dcsm hook",
                  status.hook === "old"
                    ? "The installed one is from another dcsm version"
                    : "Adds unit types, aircraft sizes and parking names to the exports",
                  () => setHook(true),
                )}
              {status.hook !== "missing" &&
                item(
                  "Remove the dcsm hook",
                  status.hook === "current" ? "It is installed and up to date" : "Deletes it from DCS's Hooks folder",
                  () => setHook(false),
                )}
              <hr />
              {item(
                `Overview mission for ${theatre}`,
                "Airfields, all helipads and, with the hook, the unit list: a few minutes",
                () => writeMission("overview"),
              )}
              {item(
                `Latitude/longitude mission for ${theatre}`,
                "Lets an LLM work with coordinates: about a minute",
                () => writeMission("geo"),
              )}
              {item(
                `Everything else for ${theatre}`,
                "All that is not exported or read yet, e.g. fine water: minutes, or hours if the map is not read",
                () => writeMission("everything"),
              )}
              <hr />
              {item(
                "Import finished exports",
                status.waiting === 0
                  ? "Nothing to import"
                  : status.waiting === 1
                    ? "1 file in DCS's dcsm-terrain folder"
                    : `${status.waiting} files in DCS's dcsm-terrain folder`,
                importExports,
                status.waiting === 0,
              )}
            </>
          )}
        </div>
      )}
      {(result || error) && (
        <ResultDialog
          result={result}
          error={error}
          status={status}
          onClose={() => {
            setResult(null);
            setError(null);
          }}
        />
      )}
    </div>
  );
}

function ResultDialog(props: {
  result: Result | null;
  error: string | null;
  status: api.ExportsStatus | null;
  onClose: () => void;
}) {
  const { result, status } = props;
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
  }, []);
  return (
    <dialog ref={dialog} className="new-mission exports" onClose={props.onClose} onKeyDown={(e) => e.stopPropagation()}>
      <h3>{props.error ? "That did not work" : result?.title}</h3>
      {props.error && <p className="error">{props.error}</p>}
      {!props.error && result && "lines" in result && result.lines.map((l, i) => <p key={i}>{l}</p>)}
      {!props.error && result && "mission" in result && (
        <>
          <p>It is written. What to do now:</p>
          <ol>
            {status?.io === false && (
              <li>
                DCS does not let missions write files yet. In <code>{status.scripting}</code>, put <code>--</code> in front of{" "}
                <code>sanitizeModule('io')</code>, and restart DCS. Undo it after the export if you fly missions from the
                internet.
              </li>
            )}
            {result.kind === "overview" && status?.hook !== "current" && (
              <li>
                For the unit list and parking names, {status?.hook === "old" ? "update" : "install"} the dcsm hook in this menu
                and restart DCS.
              </li>
            )}
            <li>
              In DCS, open and fly this mission (any slot): <code>{result.mission.path}</code>
            </li>
            <li>Wait until it says on screen that it is done: {duration(result.mission.seconds)}. Then leave the mission.</li>
            <li>Here, choose DCS exports → Import finished exports.</li>
          </ol>
        </>
      )}
      <div className="buttons">
        <button className="primary" autoFocus onClick={props.onClose}>
          OK
        </button>
      </div>
    </dialog>
  );
}

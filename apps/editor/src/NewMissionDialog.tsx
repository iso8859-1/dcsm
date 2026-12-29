// Name, folder and map of a new mission.
import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";

export function NewMissionDialog(props: {
  theatres: string[];
  theatre: string;
  /// The folder to start with, e.g. the last one used.
  folder: string;
  /// Makes the mission; resolves to why it could not, or null.
  onCreate: (name: string, folder: string, theatre: string) => Promise<string | null>;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [name, setName] = useState("");
  const [folder, setFolder] = useState(props.folder);
  const [theatre, setTheatre] = useState(props.theatre);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
  }, []);

  const choose = async () => {
    const path = await open({
      directory: true,
      title: "The folder that gets the mission's folder",
      defaultPath: folder || undefined,
    });
    if (typeof path === "string") setFolder(path);
  };
  const create = async () => {
    setBusy(true);
    const e = await props.onCreate(name.trim(), folder, theatre);
    setBusy(false);
    setError(e);
    if (!e) props.onClose();
  };
  const sep = folder.includes("/") && !folder.includes("\\") ? "/" : "\\";
  return (
    <dialog
      ref={dialog}
      className="new-mission"
      onClose={props.onClose}
      // The editor's shortcuts (Delete, Ctrl+Z, ...) are not for this window.
      onKeyDown={(e) => e.stopPropagation()}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          create();
        }}
      >
        <h3>New mission</h3>
        <label>
          <span>Name</span>
          <input autoFocus value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />
        </label>
        <label>
          <span>Folder</span>
          <input value={folder} onChange={(e) => setFolder(e.target.value)} />
          <button type="button" onClick={choose}>
            Choose…
          </button>
        </label>
        <label>
          <span>Map</span>
          <select value={theatre} onChange={(e) => setTheatre(e.target.value)}>
            {props.theatres.map((t) => (
              <option key={t}>{t}</option>
            ))}
          </select>
        </label>
        <p className="note">
          {name.trim() && folder
            ? `Creates ${folder.replace(/[\\/]+$/, "")}${sep}${name.trim()} as a git repository.`
            : "The mission gets its own folder with this name, as a git repository."}
        </p>
        {error && <p className="error">{error}</p>}
        <div className="buttons">
          <button type="button" onClick={props.onClose}>
            Cancel
          </button>
          <button className="primary" disabled={busy || !name.trim() || !folder}>
            {busy ? "Creating…" : "Create"}
          </button>
        </div>
      </form>
    </dialog>
  );
}

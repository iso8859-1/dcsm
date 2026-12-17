// The Changes tab: git status of the mission repository, commit, history.
import { useState } from "react";
import type { DocState, GitChange, GitStatus, Group } from "./api";

export const STATUS_LABELS: Record<string, string> = {
  M: "changed",
  A: "new",
  D: "deleted",
  R: "renamed",
  U: "conflict",
};

/// A readable name for a changed file: the group's name for group files.
function describe(c: GitChange, groups: Map<string, Group>): { name: string; detail: string } {
  const g = groups.get(c.path);
  if (g) return { name: g.name, detail: `${g.side} ${g.category}` };
  const m = c.path.match(/^groups\/([^/]+)\/[^/]+\/([^/]+)\/(.+)\.lua$/);
  if (m) return { name: m[3], detail: `${m[1]} ${m[2]}` };
  return { name: c.path, detail: "" };
}

export function GitPanel(props: {
  doc: DocState | null;
  git: GitStatus | null;
  groups: Group[];
  onInit: () => void;
  onCommit: (message: string) => Promise<boolean>;
  onShowGroup: (file: string) => void;
}) {
  const { doc, git } = props;
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);

  if (!doc) return <p className="note">Open a mission repository to see its changes.</p>;
  if (doc.from_miz) {
    return <p className="note">This mission was opened from a .miz. Save it as a repository to use git.</p>;
  }
  if (!git) return <p className="note">Reading git status…</p>;
  if (!git.available) return <p className="note">git was not found. Install git and make sure it is on the PATH.</p>;
  if (!git.repo) {
    return (
      <div className="git">
        <p className="note">This mission repository is not under git yet.</p>
        <button onClick={props.onInit}>Initialize git</button>
      </div>
    );
  }

  const byFile = new Map(props.groups.map((g) => [g.file, g]));
  const changes = [...git.changes].sort((a, b) => a.path.localeCompare(b.path));
  const canCommit = (changes.length > 0 || doc.dirty) && message.trim() !== "" && !busy;
  const commit = async () => {
    setBusy(true);
    if (await props.onCommit(message)) setMessage("");
    setBusy(false);
  };

  return (
    <div className="git">
      <div className="branch">
        <strong>{git.branch ?? "(no branch)"}</strong>
        {git.has_upstream && (git.ahead > 0 || git.behind > 0) && (
          <span className="note">
            {git.ahead > 0 && ` ${git.ahead} to push`}
            {git.behind > 0 && ` ${git.behind} to pull`}
          </span>
        )}
      </div>
      {doc.dirty && <p className="note">Unsaved changes are saved before committing.</p>}
      <h4>Changes ({changes.length})</h4>
      {changes.length === 0 && !doc.dirty && <p className="note">Nothing changed since the last commit.</p>}
      <ul>
        {changes.map((c) => {
          const d = describe(c, byFile);
          const group = byFile.has(c.path);
          return (
            <li
              key={c.path}
              title={`${c.path} (${STATUS_LABELS[c.status] ?? c.status})`}
              className={group ? undefined : "nolink"}
              onClick={() => group && props.onShowGroup(c.path)}
            >
              <span className={`badge s${c.status}`}>{c.status}</span>
              <span className="name">{d.name}</span>
              <span className="type">{d.detail}</span>
            </li>
          );
        })}
      </ul>
      <textarea
        placeholder="Commit message"
        rows={3}
        value={message}
        onChange={(e) => setMessage(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && e.ctrlKey && canCommit) commit();
        }}
      />
      <button className="primary" disabled={!canCommit} onClick={commit} title="Ctrl+Enter">
        {doc.dirty ? "Save and commit" : "Commit"}
      </button>
      <h4>History</h4>
      {git.log.length === 0 && <p className="note">No commits yet.</p>}
      <ul className="log">
        {git.log.map((c) => (
          <li key={c.hash} title={`${c.hash} by ${c.author}`}>
            <span className="name">{c.subject}</span>
            <span className="type">{c.date}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

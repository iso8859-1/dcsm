//! Protection against importing a stale `.miz`.
//!
//! A `.miz` is a full snapshot: importing it makes the repository match it. If
//! the repository moved on after the `.miz` was built (a pull, edits in dcsm),
//! a plain import would silently revert those newer changes.
//!
//! So `build` records, per `.miz` path, the exact state the file was built
//! from (uncommitted changes included, as a snapshot commit that no branch
//! contains) in a local ref `refs/dcsm/<name>-<hash>`, which git does not
//! push. `import` then
//!
//! 1. writes the imported repository as a commit *on top of that snapshot*
//!    (in a temporary worktree; the user's files are not touched), so the
//!    commit holds exactly the changes made in the DCS editor;
//! 2. applies those changes to the user's files, merging them with what
//!    changed there since the build (committed or not); nothing is
//!    committed: the user reviews and commits the result;
//! 3. moves the ref to the import, so the next import of the same file
//!    brings only the changes after this one.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use dcs_repo::{MANAGED_DIRS, RepoFiles};

/// A command to run another program without a console window: the editor has
/// no console, so Windows would open one for each.
pub fn quiet(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Runs git in `dir`; returns trimmed stdout, or an error with git's stderr.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = run(dir, args)?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn run(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    quiet("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("running git (is git installed and on PATH?)")
}

/// True if `root` is the top of a git work tree.
pub fn is_work_tree(root: &Path) -> bool {
    let Ok(top) = git(root, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    match (std::fs::canonicalize(top), std::fs::canonicalize(root)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The current commit, if there is one.
pub fn head(root: &Path) -> Option<String> {
    git(root, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]).ok()
}

/// Local ref recording which commit the `.miz` at `miz_path` came from.
fn miz_ref(miz_path: &Path) -> Result<String> {
    let full = std::fs::canonicalize(miz_path)
        .with_context(|| format!("resolving {}", miz_path.display()))?;
    let key = full.to_string_lossy().replace('\\', "/").to_lowercase();
    // FNV-1a: a stable short id for the path.
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let stem: String = full
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    Ok(format!("refs/dcsm/{stem}-{hash:016x}"))
}

/// Uncommitted changes (including untracked files) in the managed folders,
/// as `git status --porcelain` lists them.
pub fn managed_changes(root: &Path) -> Result<String> {
    let mut args = vec![
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--",
        "dcsm.lua",
    ];
    args.extend(MANAGED_DIRS);
    git(root, &args)
}

/// Runs git with extra environment variables.
fn git_env(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    let mut cmd = quiet("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd
        .output()
        .context("running git (is git installed and on PATH?)")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The identity of commits dcsm makes for itself (build snapshots,
/// imports): they are on no branch, and need no user name.
fn dcsm_identity() -> Vec<(&'static str, &'static std::ffi::OsStr)> {
    [
        ("GIT_AUTHOR_NAME", "dcsm"),
        ("GIT_AUTHOR_EMAIL", "dcsm@localhost"),
        ("GIT_COMMITTER_NAME", "dcsm"),
        ("GIT_COMMITTER_EMAIL", "dcsm@localhost"),
    ]
    .into_iter()
    .map(|(k, v)| (k, std::ffi::OsStr::new(v)))
    .collect()
}

/// The managed paths of `root` that exist or are tracked (git rejects a
/// path that matches nothing).
fn managed_paths(root: &Path) -> Result<Vec<&'static str>> {
    let mut out = Vec::new();
    for p in std::iter::once("dcsm.lua").chain(MANAGED_DIRS.iter().copied()) {
        if root.join(p).exists() || !git(root, &["ls-files", "--", p])?.is_empty() {
            out.push(p);
        }
    }
    Ok(out)
}

fn git_dir(root: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(
        root,
        &["rev-parse", "--absolute-git-dir"],
    )?))
}

/// A commit (on no branch) of the managed files as they are on disk, on top
/// of HEAD if there is one.
fn snapshot(root: &Path, message: &str) -> Result<String> {
    let index = git_dir(root)?.join("dcsm-snapshot-index");
    let _ = std::fs::remove_file(&index);
    let mut env = dcsm_identity();
    env.push(("GIT_INDEX_FILE", index.as_os_str()));
    let head = head(root);
    let result = (|| -> Result<String> {
        if let Some(h) = &head {
            git_env(root, &["read-tree", h], &env)?;
        }
        let paths = managed_paths(root)?;
        if !paths.is_empty() {
            let mut add = vec!["add", "--all", "--"];
            add.extend(paths);
            git_env(root, &add, &env)?;
        }
        let tree = git_env(root, &["write-tree"], &env)?;
        let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
        if let Some(h) = &head {
            args.extend(["-p", h.as_str()]);
        }
        git_env(root, &args, &env)
    })();
    let _ = std::fs::remove_file(&index);
    result
}

/// After `build`: records the state `miz_path` was built from (a snapshot of
/// the managed files, uncommitted changes included). Returns a note for the
/// user when the protection is not available.
pub fn record_build(root: &Path, miz_path: &Path) -> Result<Option<String>> {
    if !is_work_tree(root) {
        return Ok(None);
    }
    let name = miz_ref(miz_path)?;
    let file = miz_path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let commit = snapshot(root, &format!("dcsm: the state {file} was built from"))?;
    git(root, &["update-ref", &name, &commit])?;
    Ok(None)
}

/// The state the `.miz` at `miz_path` was built from (or last imported as),
/// if recorded.
pub fn build_record(root: &Path, miz_path: &Path) -> Result<Option<String>> {
    if !is_work_tree(root) {
        return Ok(None);
    }
    let name = miz_ref(miz_path)?;
    Ok(git(
        root,
        &["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")],
    )
    .ok())
}

/// Result of [`import`].
pub enum Imported {
    /// The repository is not under git: its files were replaced.
    Plain,
    /// The changes were applied to the files (not committed).
    Applied(ImportChanges),
}

/// What an import changed in the user's files.
#[derive(Debug, Default, Clone)]
pub struct ImportChanges {
    /// Paths (relative to the repository) the import changed.
    pub changed: Vec<String>,
    /// Paths changed both in the DCS editor and here since the build: text
    /// files are written with git's conflict markers; others (binary, or
    /// deleted on one side) are left as they were. To resolve by hand.
    pub conflicts: Vec<String>,
    /// The `.miz` was built from this repository by dcsm: the changes are
    /// exactly those made in the DCS editor. Otherwise they are its
    /// differences to the last commit.
    pub from_build: bool,
    /// To take the import back: see [`undo_import`].
    pub undo: ImportUndo,
}

/// A file's path and its contents before and after (`None`: not there).
pub type FileChange = (String, Option<Vec<u8>>, Option<Vec<u8>>);

/// The files an import changed, as they were before and after, and the
/// `.miz`'s record before.
#[derive(Debug, Default, Clone)]
pub struct ImportUndo {
    pub files: Vec<FileChange>,
    pub record: Option<(String, Option<String>)>,
}

/// Equal contents, ignoring CR before LF (a checkout may have converted
/// line endings).
fn same(a: &Option<Vec<u8>>, b: &Option<Vec<u8>>) -> bool {
    fn lf(d: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(d.len());
        for (i, &c) in d.iter().enumerate() {
            if !(c == b'\r' && d.get(i + 1) == Some(&b'\n')) {
                out.push(c);
            }
        }
        out
    }
    match (a, b) {
        (Some(a), Some(b)) => a == b || lf(a) == lf(b),
        (None, None) => true,
        _ => false,
    }
}

/// Contents of `path` in `commit`, `None` if it is not there.
fn blob(root: &Path, commit: &str, path: &str) -> Result<Option<Vec<u8>>> {
    let out = run(root, &["show", &format!("{commit}:{path}")])?;
    Ok(out.status.success().then_some(out.stdout))
}

/// Three-way merge of text; false if it has conflicts (the text then has
/// conflict markers).
fn merge_text(root: &Path, ours: &[u8], base: &[u8], theirs: &[u8]) -> Result<(Vec<u8>, bool)> {
    let dir = git_dir(root)?.join("dcsm-merge");
    std::fs::create_dir_all(&dir)?;
    let (o, b, t) = (dir.join("ours"), dir.join("base"), dir.join("theirs"));
    std::fs::write(&o, ours)?;
    std::fs::write(&b, base)?;
    std::fs::write(&t, theirs)?;
    let out = quiet("git")
        .args([
            "merge-file",
            "-p",
            "-L",
            "here",
            "-L",
            "built",
            "-L",
            "DCS editor",
        ])
        .arg(&o)
        .arg(&b)
        .arg(&t)
        .output()
        .context("running git merge-file")?;
    let _ = std::fs::remove_dir_all(&dir);
    match out.status.code() {
        Some(0) => Ok((out.stdout, true)),
        Some(c) if c > 0 => Ok((out.stdout, false)),
        _ => bail!(
            "git merge-file failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// Imports a `.miz` through git, see the module docs: its changes are
/// applied to the files of `root`, not committed. Without git, the files
/// are replaced.
///
/// `import_files` turns the repository state the `.miz` was built from into
/// the imported one; it is called with that state.
pub fn import(
    root: &Path,
    miz_path: &Path,
    import_files: impl FnOnce(Option<&RepoFiles>) -> Result<RepoFiles>,
) -> Result<(Imported, RepoFiles)> {
    let in_git = is_work_tree(root);
    let recorded = if in_git {
        build_record(root, miz_path)?
    } else {
        None
    };
    let Some(base) = recorded
        .clone()
        .or_else(|| in_git.then(|| head(root)).flatten())
    else {
        let previous = RepoFiles::is_repo(root)
            .then(|| RepoFiles::load(root))
            .transpose()?;
        let repo = import_files(previous.as_ref())?;
        repo.save(root)?;
        return Ok((Imported::Plain, repo));
    };
    let name = miz_ref(miz_path)?;

    // 1. Commit the import on top of the base, in a temporary worktree.
    let tmp = worktree_dir(root)?;
    let tmp_str = tmp.to_string_lossy().into_owned();
    git(
        root,
        &["worktree", "add", "--detach", "--quiet", &tmp_str, &base],
    )?;
    let result = (|| -> Result<(String, RepoFiles)> {
        let previous = RepoFiles::is_repo(&tmp)
            .then(|| RepoFiles::load(&tmp))
            .transpose()?;
        let repo = import_files(previous.as_ref())?;
        repo.save(&tmp)?;
        let paths = managed_paths(&tmp)?;
        if !paths.is_empty() {
            let mut add = vec!["add", "--all", "--"];
            add.extend(paths);
            git(&tmp, &add)?;
        }
        let file = miz_path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned());
        let message = format!("dcsm: import of {}", file.as_deref().unwrap_or("mission"));
        let staged = !run(&tmp, &["diff", "--cached", "--quiet"])?
            .status
            .success();
        if staged {
            git_env(
                &tmp,
                &["commit", "--quiet", "--no-verify", "-m", &message],
                &dcsm_identity(),
            )?;
        }
        Ok((git(&tmp, &["rev-parse", "HEAD"])?, repo))
    })();
    let _ = git(root, &["worktree", "remove", "--force", &tmp_str]);
    let _ = std::fs::remove_dir_all(&tmp);
    let (commit, _) = result?;

    // 2. Apply its changes to the user's files, merged with theirs.
    let mut changes = ImportChanges {
        from_build: recorded.is_some(),
        ..ImportChanges::default()
    };
    let paths = git(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--name-only",
            "--no-renames",
            &base,
            &commit,
        ],
    )?;
    for path in paths.lines().filter(|p| !p.is_empty()) {
        let before = blob(root, &base, path)?;
        let theirs = blob(root, &commit, path)?;
        let file = root.join(path);
        let ours = std::fs::read(&file).ok();
        let new = if same(&ours, &before) || same(&ours, &theirs) {
            theirs
        } else {
            // Changed here since the build too.
            let binary = |d: &Option<Vec<u8>>| d.as_ref().is_some_and(|d| d.contains(&0));
            match (&ours, &theirs) {
                (Some(o), Some(t)) if !binary(&ours) && !binary(&theirs) && !binary(&before) => {
                    let (merged, clean) = merge_text(root, o, before.as_deref().unwrap_or(b""), t)?;
                    if !clean {
                        changes.conflicts.push(path.to_owned());
                    }
                    Some(merged)
                }
                _ => {
                    changes.conflicts.push(path.to_owned());
                    ours.clone()
                }
            }
        };
        if same(&new, &ours) {
            continue;
        }
        match &new {
            Some(data) => {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&file, data)?;
            }
            None => std::fs::remove_file(&file)?,
        }
        changes.changed.push(path.to_owned());
        changes.undo.files.push((path.to_owned(), ours, new));
    }

    // 3. The next import of this file brings only what changes after this.
    changes.undo.record = Some((name.clone(), recorded));
    git(root, &["update-ref", &name, &commit])?;
    Ok((Imported::Applied(changes), RepoFiles::load(root)?))
}

/// Takes an import back: its files as they were before, and the `.miz`'s
/// record. Refused if one of the files changed since the import.
pub fn undo_import(root: &Path, undo: &ImportUndo) -> Result<()> {
    for (path, _, after) in &undo.files {
        if !same(&std::fs::read(root.join(path)).ok(), after) {
            bail!("{path} changed since the import, so it cannot be undone here: use git");
        }
    }
    for (path, before, _) in &undo.files {
        let file = root.join(path);
        match before {
            Some(data) => {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&file, data)?;
            }
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
    }
    if let Some((name, record)) = &undo.record {
        match record {
            Some(r) => git(root, &["update-ref", name, r])?,
            None => git(root, &["update-ref", "-d", name])?,
        };
    }
    Ok(())
}

/// Discards the uncommitted changes of the managed files: they go back to
/// the last commit, and files not committed are deleted.
pub fn discard_changes(root: &Path) -> Result<()> {
    let paths = managed_paths(root)?;
    if paths.is_empty() {
        return Ok(());
    }
    if head(root).is_some() {
        let mut tracked = Vec::new();
        for p in &paths {
            if !git(root, &["ls-files", "--", p])?.is_empty() {
                tracked.push(*p);
            }
        }
        if !tracked.is_empty() {
            let mut args = vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"];
            args.extend(tracked);
            git(root, &args)?;
        }
    }
    let mut clean = vec!["clean", "-f", "-d", "-q", "--"];
    clean.extend(paths);
    git(root, &clean)?;
    Ok(())
}

/// A fresh directory for the temporary worktree, inside the git directory.
fn worktree_dir(root: &Path) -> Result<PathBuf> {
    let git_dir = git(root, &["rev-parse", "--absolute-git-dir"])?;
    let base = PathBuf::from(git_dir).join("dcsm-import");
    if base.exists() {
        // Left over from an interrupted import.
        let _ = git(
            root,
            &["worktree", "remove", "--force", &base.to_string_lossy()],
        );
        let _ = std::fs::remove_dir_all(&base);
        let _ = git(root, &["worktree", "prune"]);
    }
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mission repository under git with two groups, committed.
    fn repo(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("dcsm-git-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("groups")).unwrap();
        std::fs::write(root.join("dcsm.lua"), "format = 2\n").unwrap();
        std::fs::write(root.join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
        std::fs::write(root.join("groups/a.lua"), "a = 1\n\n\n\nx = 1\n").unwrap();
        std::fs::write(root.join("groups/b.lua"), "b = 1\n").unwrap();
        git(&root, &["init", "-q"]).unwrap();
        git(&root, &["add", "-A"]).unwrap();
        git_env(&root, &["commit", "-q", "-m", "base"], &dcsm_identity()).unwrap();
        root
    }

    fn read(root: &Path, p: &str) -> String {
        std::fs::read_to_string(root.join(p)).unwrap()
    }

    /// The import: the repository it is given, with `a.lua` changed.
    fn dcs_edit(previous: Option<&RepoFiles>, a: &str) -> Result<RepoFiles> {
        let mut r = previous.unwrap().clone();
        r.insert("groups/a.lua", a.as_bytes().to_vec());
        Ok(r)
    }

    #[test]
    fn import_keeps_uncommitted_changes_and_commits_nothing() {
        let root = repo("keep");
        let miz = root.join("m.miz");
        std::fs::write(&miz, b"x").unwrap();
        // Built with an uncommitted change, changed again after the build.
        std::fs::write(root.join("groups/b.lua"), "b = 2\n").unwrap();
        record_build(&root, &miz).unwrap();
        std::fs::write(root.join("groups/b.lua"), "b = 3\n").unwrap();
        let head_before = head(&root);
        let (out, _) = import(&root, &miz, |p| dcs_edit(p, "a = 2\n\n\n\nx = 1\n")).unwrap();
        let Imported::Applied(c) = out else {
            panic!("not applied")
        };
        assert_eq!(c.changed, ["groups/a.lua"]);
        assert!(c.conflicts.is_empty() && c.from_build);
        assert_eq!(read(&root, "groups/a.lua"), "a = 2\n\n\n\nx = 1\n");
        assert_eq!(read(&root, "groups/b.lua"), "b = 3\n");
        assert_eq!(head(&root), head_before, "nothing committed");
        // Undo puts it back; importing again brings the change again.
        undo_import(&root, &c.undo).unwrap();
        assert_eq!(read(&root, "groups/a.lua"), "a = 1\n\n\n\nx = 1\n");
        let (out, _) = import(&root, &miz, |p| dcs_edit(p, "a = 2\n\n\n\nx = 1\n")).unwrap();
        let Imported::Applied(c) = out else {
            panic!("not applied")
        };
        assert_eq!(c.changed, ["groups/a.lua"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edits_of_the_same_file_merge_or_conflict() {
        let root = repo("merge");
        let miz = root.join("m.miz");
        std::fs::write(&miz, b"x").unwrap();
        record_build(&root, &miz).unwrap();
        // Another line of the same file changed here: merged.
        std::fs::write(root.join("groups/a.lua"), "a = 1\n\n\n\nx = 2\n").unwrap();
        let (out, _) = import(&root, &miz, |p| dcs_edit(p, "a = 3\n\n\n\nx = 1\n")).unwrap();
        let Imported::Applied(c) = out else {
            panic!("not applied")
        };
        assert!(c.conflicts.is_empty());
        assert_eq!(read(&root, "groups/a.lua"), "a = 3\n\n\n\nx = 2\n");
        // The same line changed on both sides: conflict markers.
        undo_import(&root, &c.undo).unwrap();
        std::fs::write(root.join("groups/a.lua"), "a = 9\n\n\n\nx = 2\n").unwrap();
        let (out, _) = import(&root, &miz, |p| dcs_edit(p, "a = 3\n\n\n\nx = 1\n")).unwrap();
        let Imported::Applied(c) = out else {
            panic!("not applied")
        };
        assert_eq!(c.conflicts, ["groups/a.lua"]);
        assert!(read(&root, "groups/a.lua").contains("<<<<<<< here"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discard_restores_the_last_commit() {
        let root = repo("discard");
        std::fs::write(root.join("groups/a.lua"), "changed\n").unwrap();
        std::fs::write(root.join("groups/new.lua"), "new\n").unwrap();
        discard_changes(&root).unwrap();
        assert_eq!(read(&root, "groups/a.lua"), "a = 1\n\n\n\nx = 1\n");
        assert!(!root.join("groups/new.lua").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}

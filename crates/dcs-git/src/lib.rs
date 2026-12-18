//! Protection against importing a stale `.miz`.
//!
//! A `.miz` is a full snapshot: importing it makes the repository match it. If
//! the repository moved on after the `.miz` was built (a pull, another import),
//! a plain import would silently revert those newer changes.
//!
//! So `build` records, per `.miz` path, the commit the file was built from, in
//! a local ref `refs/dcsm/<name>-<hash>` (not pushed: git only pushes branches
//! and tags). `import` then
//!
//! 1. writes the imported repository as a commit *on top of that ref* (in a
//!    temporary worktree; the user's working tree is not touched), so the commit
//!    holds exactly the changes made in the DCS editor;
//! 2. moves the ref to the new commit, so the next import of the same file
//!    contains only the changes after this one;
//! 3. merges the commit into the current branch with `git merge`: a fast-forward
//!    when nothing happened in between, otherwise a normal three-way merge that
//!    keeps both sides and reports real conflicts as usual.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use dcs_repo::{MANAGED_DIRS, RepoFiles};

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
    Command::new("git")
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

fn head(root: &Path) -> Option<String> {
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

/// Uncommitted changes (including untracked files) in the managed folders.
fn managed_changes(root: &Path) -> Result<String> {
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

/// After `build`: records the commit `miz_path` was built from.
///
/// Returns a note for the user when the protection is not available.
pub fn record_build(root: &Path, miz_path: &Path) -> Result<Option<String>> {
    if !is_work_tree(root) {
        return Ok(None);
    }
    let name = miz_ref(miz_path)?;
    let Some(head) = head(root) else {
        return Ok(Some(
            "the repository has no commit yet: commit it, then build again, so that \
             importing this .miz later cannot revert newer changes"
                .into(),
        ));
    };
    if !managed_changes(root)?.is_empty() {
        // The .miz does not match any commit: forget an older record, so a
        // later import does not treat these uncommitted changes as the user's.
        let _ = git(root, &["update-ref", "-d", &name]);
        return Ok(Some(
            "the repository has uncommitted changes, so this .miz does not match a \
             commit: commit them and build again to keep protection against importing \
             a stale .miz"
                .into(),
        ));
    }
    git(root, &["update-ref", &name, &head])?;
    Ok(None)
}

/// Result of [`import`].
pub enum Imported {
    /// The repository is not under git (or has no commit): imported in place.
    Plain,
    /// The import was merged and committed (or there was nothing to change).
    Merged { summary: String },
    /// The merge stopped with conflicts for the user to resolve.
    Conflicts { files: Vec<String> },
}

/// Imports `repo` (the imported `.miz`) through git, see the module docs.
///
/// `import_files` turns the repository state the `.miz` was built from into the
/// imported one; it is called with that state.
pub fn import(
    root: &Path,
    miz_path: &Path,
    import_files: impl FnOnce(Option<&RepoFiles>) -> Result<RepoFiles>,
) -> Result<(Imported, RepoFiles)> {
    let head = match is_work_tree(root).then(|| head(root)).flatten() {
        Some(h) => h,
        None => {
            let previous = RepoFiles::is_repo(root)
                .then(|| RepoFiles::load(root))
                .transpose()?;
            let repo = import_files(previous.as_ref())?;
            repo.save(root)?;
            return Ok((Imported::Plain, repo));
        }
    };
    let name = miz_ref(miz_path)?;
    let recorded = git(
        root,
        &["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")],
    )
    .ok();
    let base = recorded.clone().unwrap_or_else(|| head.clone());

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
        let mut add = vec!["add", "--all", "--", "dcsm.lua"];
        // git rejects a path that matches nothing (a mission without scripts
        // has no scripts/): only folders that exist or were committed.
        for dir in MANAGED_DIRS {
            if tmp.join(dir).exists() || !git(&tmp, &["ls-files", "--", dir])?.trim().is_empty() {
                add.push(dir);
            }
        }
        git(&tmp, &add)?;
        let file = miz_path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned());
        let message = format!("Import {}", file.as_deref().unwrap_or("mission"));
        let staged = !run(&tmp, &["diff", "--cached", "--quiet"])?
            .status
            .success();
        if staged {
            git(&tmp, &["commit", "--quiet", "--no-verify", "-m", &message])?;
        }
        Ok((git(&tmp, &["rev-parse", "HEAD"])?, repo))
    })();
    let _ = git(root, &["worktree", "remove", "--force", &tmp_str]);
    let _ = std::fs::remove_dir_all(&tmp);
    let (commit, repo) = result?;

    // 2. Merge it into the current branch.
    let outcome = if git(root, &["merge-base", "--is-ancestor", &commit, "HEAD"]).is_ok() {
        Imported::Merged {
            summary: "no changes".into(),
        }
    } else {
        let file = miz_path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned());
        let message = format!("Merge import of {}", file.as_deref().unwrap_or("mission"));
        let merge = run(root, &["merge", "--no-edit", "-m", &message, &commit])?;
        if merge.status.success() {
            let summary = if commit_is_head(root, &commit) {
                "committed".to_owned()
            } else {
                "merged with newer commits".to_owned()
            };
            Imported::Merged { summary }
        } else if git(root, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok() {
            let files = git(root, &["diff", "--name-only", "--diff-filter=U"])?;
            Imported::Conflicts {
                files: files.lines().map(str::to_owned).collect(),
            }
        } else {
            bail!(
                "git merge failed (nothing was changed; the import is commit {}): {}",
                &commit[..12.min(commit.len())],
                String::from_utf8_lossy(&merge.stderr).trim()
            );
        }
    };

    // 3. The next import of this file starts from this one.
    git(root, &["update-ref", &name, &commit])?;
    if recorded.is_none() {
        eprintln!(
            "note: {} was not built by dcsm from this repository: it was imported as \
             changes to the latest commit",
            miz_path.display()
        );
    }
    Ok((outcome, repo))
}

fn commit_is_head(root: &Path, commit: &str) -> bool {
    head(root).is_some_and(|h| h == commit)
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

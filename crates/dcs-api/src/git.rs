//! Git for the open mission repository, through the `git` command line.
//!
//! Everything is limited to the repository folder (pathspec `.`), so a
//! mission repository inside a larger git repository works too: its status
//! shows only the mission's files, and a commit contains only those.

use std::path::Path;

use dcs_git::quiet;
use serde::Serialize;

#[derive(Serialize, Debug, Default, Clone)]
pub struct GitStatus {
    /// `git` was found.
    pub available: bool,
    /// The folder is inside a git work tree.
    pub repo: bool,
    pub branch: Option<String>,
    /// Commits not yet pushed to / pulled from the upstream branch.
    pub ahead: u32,
    pub behind: u32,
    pub has_upstream: bool,
    /// Uncommitted changes in the folder, paths relative to it.
    pub changes: Vec<GitChange>,
    /// Recent commits touching the folder, newest first.
    pub log: Vec<GitCommit>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct GitChange {
    /// Relative to the mission repository folder, with `/`.
    pub path: String,
    /// `M` changed, `A` new, `D` deleted, `R` renamed, `U` conflict.
    pub status: String,
}

#[derive(Serialize, Debug, Clone)]
pub struct GitCommit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    /// Relative date, e.g. `2 hours ago`.
    pub date: String,
}

fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = quiet("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        // Nobody could answer on a console: ask in a window, or fail.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("SSH_ASKPASS_REQUIRE", "force")
        .output()
        .map_err(|e| format!("running git: {e} (is git installed and on PATH?)"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_available() -> bool {
    quiet("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Parses `git status --porcelain=v1 -z`; `prefix` is the folder's path
/// inside the work tree (`git rev-parse --show-prefix`), removed from paths.
fn parse_status(out: &str, prefix: &str) -> Vec<GitChange> {
    let mut changes = Vec::new();
    let mut entries = out.split('\0').filter(|e| !e.is_empty());
    while let Some(entry) = entries.next() {
        if entry.len() < 4 {
            continue;
        }
        let (xy, path) = entry.split_at(3);
        let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
        if x == b'R' || x == b'C' {
            // The original path follows as its own entry.
            entries.next();
        }
        let status = match (x, y) {
            // Conflicts first: `AA` and `DD` are conflicts too.
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => "U",
            (b'?', _) | (b'A', _) => "A",
            (b'D', _) | (_, b'D') => "D",
            (b'R', _) => "R",
            _ => "M",
        };
        let path = path.strip_prefix(prefix).unwrap_or(path).to_owned();
        changes.push(GitChange {
            path,
            status: status.to_owned(),
        });
    }
    changes
}

/// Status of the mission repository at `root`.
pub fn status(root: &Path) -> GitStatus {
    if !git_available() {
        return GitStatus::default();
    }
    let mut s = GitStatus {
        available: true,
        ..GitStatus::default()
    };
    if run(root, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return s;
    }
    s.repo = true;
    s.branch = run(root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty());
    let prefix = run(root, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    let prefix = prefix.trim();
    if let Ok(out) = run(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
        ],
    ) {
        s.changes = parse_status(&out, prefix);
    }
    if let Ok(out) = run(
        root,
        &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
    ) {
        let n: Vec<u32> = out
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if let [behind, ahead] = n[..] {
            s.has_upstream = true;
            s.behind = behind;
            s.ahead = ahead;
        }
    }
    if let Ok(out) = run(
        root,
        &[
            "log",
            "-n",
            "15",
            "--format=%h%x1f%s%x1f%an%x1f%ar",
            "--",
            ".",
        ],
    ) {
        s.log = out
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\u{1f}').collect();
                let [hash, subject, author, date] = f[..] else {
                    return None;
                };
                Some(GitCommit {
                    hash: hash.to_owned(),
                    subject: subject.to_owned(),
                    author: author.to_owned(),
                    date: date.to_owned(),
                })
            })
            .collect();
    }
    s
}

/// Makes `root` a git repository, with the settings a mission repository
/// needs (`.gitignore`, `.gitattributes`).
pub fn init(root: &Path) -> Result<(), String> {
    run(root, &["init"])?;
    dcs_repo::ensure_git_files(root).map_err(|e| e.to_string())
}

/// Commits all changes in the folder (and only those).
pub fn commit(root: &Path, message: &str) -> Result<(), String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("the commit message is empty".to_owned());
    }
    dcs_repo::ensure_git_files(root).map_err(|e| e.to_string())?;
    run(root, &["add", "-A", "--", "."])?;
    if run(root, &["diff", "--cached", "--quiet", "--", "."]).is_ok() {
        return Err("nothing to commit".to_owned());
    }
    run(root, &["commit", "-q", "-m", message, "--", "."])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_entries() {
        let out = " M groups/blue/usa/plane/A.lua\0?? groups/red/x/vehicle/B.lua\0\
                   R  sub/new.lua\0sub/old.lua\0D  data/mission.lua\0UU dcsm.lua\0";
        let c = parse_status(out, "");
        let got: Vec<(&str, &str)> = c
            .iter()
            .map(|c| (c.path.as_str(), c.status.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("groups/blue/usa/plane/A.lua", "M"),
                ("groups/red/x/vehicle/B.lua", "A"),
                ("sub/new.lua", "R"),
                ("data/mission.lua", "D"),
                ("dcsm.lua", "U"),
            ]
        );
        let c = parse_status(" M missions/one/dcsm.lua\0", "missions/one/");
        assert_eq!(c[0].path, "dcsm.lua");
    }

    /// Init, status, commit in a mission folder inside a larger work tree.
    #[test]
    fn init_status_commit() {
        if !git_available() {
            return;
        }
        let top = std::env::temp_dir().join(format!("dcsm-editor-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let root = top.join("missions").join("one");
        std::fs::create_dir_all(root.join("groups")).unwrap();
        std::fs::write(top.join("outside.txt"), "x").unwrap();
        std::fs::write(root.join("dcsm.lua"), "format = 1\n").unwrap();
        std::fs::write(root.join("groups").join("A.lua"), "group = {}\n").unwrap();

        assert!(!status(&top).repo);
        init(&top).unwrap();
        for (k, v) in [
            ("user.name", "Test"),
            ("user.email", "test@example.invalid"),
        ] {
            run(&top, &["config", k, v]).unwrap();
        }
        let s = status(&root);
        assert!(s.repo);
        let paths: Vec<&str> = s.changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(
            paths,
            ["dcsm.lua", "groups/A.lua"],
            "only the folder, relative to it"
        );

        commit(&root, "First").unwrap();
        let s = status(&root);
        assert!(s.changes.is_empty());
        assert_eq!(s.log.len(), 1);
        assert_eq!(s.log[0].subject, "First");
        // The file outside the folder was not committed.
        assert!(status(&top).changes.iter().any(|c| c.path == "outside.txt"));
        assert!(
            commit(&root, "Again")
                .unwrap_err()
                .contains("nothing to commit")
        );
        assert!(commit(&root, "  ").is_err());

        std::fs::write(root.join("groups").join("A.lua"), "group = { x = 1 }\n").unwrap();
        let s = status(&root);
        assert_eq!(
            s.changes,
            [GitChange {
                path: "groups/A.lua".into(),
                status: "M".into()
            }]
        );
        std::fs::remove_dir_all(&top).unwrap();
    }
}

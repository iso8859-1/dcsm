use std::collections::BTreeMap;
use std::path::Path;

use dcs_lua::Value;

use crate::{MANIFEST, Result, invalid};

/// Folders owned by the repository format. `save` replaces them completely;
/// everything else in the repository (README, .git, ...) is left alone.
pub const MANAGED_DIRS: [&str; 3] = ["data", "files", "groups"];

/// The repository content: relative path (with `/`) to bytes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RepoFiles {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl RepoFiles {
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    pub fn insert(&mut self, path: impl Into<String>, data: impl Into<Vec<u8>>) {
        self.files.insert(path.into(), data.into());
    }

    /// Files below `dir/`, with paths relative to `dir`.
    pub fn under<'a>(&'a self, dir: &'a str) -> impl Iterator<Item = (&'a str, &'a [u8])> + 'a {
        let prefix = format!("{dir}/");
        self.files
            .range(prefix.clone()..)
            .take_while(move |(k, _)| k.starts_with(&prefix))
            .map(move |(k, v)| (&k[dir.len() + 1..], v.as_slice()))
    }

    pub fn text<'a>(&'a self, path: &str) -> Result<&'a str> {
        let data = self
            .get(path)
            .ok_or_else(|| invalid(format!("{path}: file missing")))?;
        std::str::from_utf8(data).map_err(|_| invalid(format!("{path}: not valid UTF-8")))
    }

    /// True if `root` looks like a mission repository (has a manifest).
    pub fn is_repo(root: &Path) -> bool {
        root.join(MANIFEST).is_file()
    }

    /// Reads the manifest and all managed folders.
    pub fn load(root: &Path) -> Result<RepoFiles> {
        let mut repo = RepoFiles::default();
        let manifest = root.join(MANIFEST);
        if !manifest.is_file() {
            return Err(invalid(format!(
                "{} is not a mission repository ({MANIFEST} missing)",
                root.display()
            )));
        }
        repo.insert(MANIFEST, std::fs::read(manifest)?);
        for dir in MANAGED_DIRS {
            let path = root.join(dir);
            if path.is_dir() {
                read_tree(&path, dir, &mut repo)?;
            }
        }
        Ok(repo)
    }

    /// Writes the repository: replaces the managed folders and the manifest.
    /// Files that did not change keep their timestamps.
    pub fn save(&self, root: &Path) -> Result<()> {
        std::fs::create_dir_all(root)?;
        // Remove files that are no longer part of the repository.
        for dir in MANAGED_DIRS {
            let path = root.join(dir);
            if path.is_dir() {
                let mut existing = RepoFiles::default();
                read_tree(&path, dir, &mut existing)?;
                for rel in existing.files.keys() {
                    if !self.files.contains_key(rel) {
                        std::fs::remove_file(root.join(rel))?;
                    }
                }
                remove_empty_dirs(&path)?;
            }
        }
        for (rel, data) in &self.files {
            let target = root.join(rel);
            if std::fs::read(&target).is_ok_and(|old| old == *data) {
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, data)?;
        }
        Ok(())
    }
}

fn read_tree(dir: &Path, rel: &str, out: &mut RepoFiles) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel_child = format!("{rel}/{name}");
        let path = entry.path();
        if path.is_dir() {
            read_tree(&path, &rel_child, out)?;
        } else {
            out.insert(rel_child, std::fs::read(&path)?);
        }
    }
    Ok(())
}

/// Removes empty folders below `dir` (and `dir` itself if it ends up empty).
fn remove_empty_dirs(dir: &Path) -> Result<bool> {
    let mut empty = true;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if !(path.is_dir() && remove_empty_dirs(&path)?) {
            empty = false;
        }
    }
    if empty {
        std::fs::remove_dir(dir)?;
    }
    Ok(empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_replaces_managed_dirs_only() {
        let root = std::env::temp_dir().join(format!("dcsm-save-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("README.md"), "keep me").unwrap();

        let mut v1 = RepoFiles::default();
        v1.insert(MANIFEST, "format = 1\n");
        v1.insert("groups/blue/USA/plane/A.lua", "group = {}\n");
        v1.insert("groups/blue/USA/plane/B.lua", "group = {}\n");
        v1.save(&root).unwrap();
        assert_eq!(RepoFiles::load(&root).unwrap(), v1);

        let mut v2 = RepoFiles::default();
        v2.insert(MANIFEST, "format = 1\n");
        v2.insert("groups/red/Russia/vehicle/C.lua", "group = {}\n");
        v2.save(&root).unwrap();
        assert_eq!(RepoFiles::load(&root).unwrap(), v2);
        assert!(
            !root.join("groups/blue").exists(),
            "empty folders are removed"
        );
        assert!(root.join("README.md").exists(), "unmanaged files are kept");

        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// Per-user state that is not part of the shared repository (`.dcsm/`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalState {
    /// The mission editor's map view (`mission.map`) from the last import.
    pub view: Option<Value>,
}

impl LocalState {
    const VIEW: &str = ".dcsm/view.lua";

    pub fn load(root: &Path) -> Result<LocalState> {
        let path = root.join(Self::VIEW);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Ok(LocalState::default());
        };
        let chunk =
            dcs_lua::parse_chunk(&text).map_err(|e| invalid(format!("{}:{e}", Self::VIEW)))?;
        Ok(LocalState {
            view: chunk.into_iter().find(|(n, _)| n == "map").map(|(_, v)| v),
        })
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        if let Some(view) = &self.view {
            let path = root.join(Self::VIEW);
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(path, dcs_lua::write_chunk_repo([("map", view)]))?;
        }
        Ok(())
    }
}

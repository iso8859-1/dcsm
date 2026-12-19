use std::collections::BTreeMap;
use std::path::Path;

use dcs_lua::{Assignment, Table, Value};

use crate::{MANIFEST, Result, invalid};

/// Folders owned by the repository format. `save` replaces them completely;
/// everything else in the repository (README, .git, ...) is left alone.
pub const MANAGED_DIRS: [&str; 5] = ["data", "files", "groups", "scripts", "templates"];

/// The repository content: relative path (with `/`) to bytes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RepoFiles {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl RepoFiles {
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    /// Removes a file; saving then deletes it.
    pub fn remove(&mut self, path: &str) -> Option<Vec<u8>> {
        self.files.remove(path)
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
    /// The map (`files/theatre`), e.g. `Caucasus`.
    pub fn theatre(&self) -> Option<&str> {
        self.get("files/theatre")
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::trim)
    }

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

/// Lua language server settings for a mission repository.
const LUARC: &str = r#"{
  "$schema": "https://raw.githubusercontent.com/LuaLS/vscode-lua/master/setting/schema.json",
  "runtime.version": "Lua 5.1",
  "workspace.ignoreDir": [".dcsm", "data", "files", "groups"],
  "workspace.preloadFileSize": 10000,
  "diagnostics.globals": [
    "env", "timer", "land", "atmosphere", "world", "coalition", "trigger", "coord",
    "missionCommands", "AI", "Object", "CoalitionObject", "Unit", "Group", "StaticObject",
    "Airbase", "Weapon", "SceneryObject", "Spot", "Controller", "radio", "net",
    "Disposition", "VoiceChat", "country", "lfs", "io", "os"
  ]
}
"#;

/// Creates git settings for a mission repository, if missing:
/// - `.gitignore`: keep per-user state (`.dcsm/`) out of git;
/// - `.gitattributes`: LF line endings for generated files, and no line-ending
///   conversion for `files/` and `scripts/` (resources must stay byte-identical);
/// - `.luarc.json`: settings for the Lua language server (VS Code's Lua
///   extension): Lua 5.1 and DCS's global objects, so scripts in `scripts/`
///   are checked without false warnings.
///
/// Existing files are only extended, never rewritten.
pub fn ensure_git_files(root: &Path) -> Result<()> {
    fn ensure_line(path: &Path, line: &str, present: impl Fn(&str) -> bool) -> Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        if !existing.lines().any(|l| present(l.trim())) {
            let sep = if existing.is_empty() || existing.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            std::fs::write(path, format!("{existing}{sep}{line}\n"))?;
        }
        Ok(())
    }
    ensure_line(&root.join(".gitignore"), "/.dcsm/", |l| {
        l.trim_matches('/') == ".dcsm"
    })?;
    let attributes = root.join(".gitattributes");
    ensure_line(&attributes, "* text=auto eol=lf", |l| l.starts_with("* "))?;
    ensure_line(&attributes, "/files/** -text", |l| l.starts_with("/files/"))?;
    ensure_line(&attributes, "/scripts/** -text", |l| {
        l.starts_with("/scripts/")
    })?;
    let luarc = root.join(".luarc.json");
    if !luarc.exists() {
        std::fs::write(luarc, LUARC)?;
    }
    Ok(())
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
///
/// Holds what the DCS mission editor writes into every `.miz` but that belongs
/// to the person saving, not to the mission. Verified in DCS: a mission without
/// these loads and flies normally.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalState {
    /// The mission editor's map view (`mission.map`) from the last import.
    pub view: Option<Value>,
    /// `mission.currentKey`: the DCS editor's counter for map drawing objects.
    /// It grows on every load and save; nothing in the mission refers to it.
    pub current_key: Option<Value>,
    /// The `options` entry: the saving player's own game settings (graphics,
    /// controls, plugins, player name). Settings a mission enforces are in
    /// `mission.forcedOptions` and stay in the repository.
    pub options: Option<Vec<Assignment>>,
    /// Aircraft and weapon types installed on this machine, with their default
    /// warehouse entries, as seen in the last imported mission. The build uses
    /// them to expand warehouse lists with limited stock.
    pub warehouse_types: Option<Table>,
}

impl LocalState {
    /// DCS editor state: `map` and `currentKey`.
    const EDITOR: &str = ".dcsm/editor.lua";
    const OPTIONS: &str = ".dcsm/options.lua";
    const WAREHOUSE_TYPES: &str = ".dcsm/warehouse-types.lua";

    pub fn load(root: &Path) -> Result<LocalState> {
        let mut editor = read_local(root, Self::EDITOR)?.unwrap_or_default();
        let mut take = |name: &str| {
            let i = editor.iter().position(|(n, _)| n == name)?;
            Some(editor.remove(i).1)
        };
        let warehouse_types = read_local(root, Self::WAREHOUSE_TYPES)?
            .and_then(|chunk| chunk.into_iter().find(|(n, _)| n == "types"))
            .and_then(|(_, v)| match v {
                Value::Table(t) => Some(t),
                _ => None,
            });
        Ok(LocalState {
            view: take("map"),
            current_key: take("currentKey"),
            options: read_local(root, Self::OPTIONS)?,
            warehouse_types,
        })
    }

    /// Writes the state that is present. Missing parts keep their existing
    /// values, e.g. importing a `.miz` built without `options` keeps your own.
    pub fn save(&self, root: &Path) -> Result<()> {
        let existing = LocalState::load(root)?;
        let view = self.view.as_ref().or(existing.view.as_ref());
        let current_key = self.current_key.as_ref().or(existing.current_key.as_ref());
        let editor: Vec<(&str, &Value)> = [("map", view), ("currentKey", current_key)]
            .into_iter()
            .filter_map(|(n, v)| Some((n, v?)))
            .collect();
        if !editor.is_empty() {
            write_local(root, Self::EDITOR, &dcs_lua::write_chunk_repo(editor))?;
        }
        if let Some(options) = &self.options {
            let text = dcs_lua::write_chunk_repo(options.iter().map(|(n, v)| (n.as_str(), v)));
            write_local(root, Self::OPTIONS, &text)?;
        }
        if let Some(types) = &self.warehouse_types {
            let value = Value::Table(types.clone());
            let text = dcs_lua::write_chunk_repo([("types", &value)]);
            write_local(root, Self::WAREHOUSE_TYPES, &text)?;
        }
        Ok(())
    }
}

fn read_local(root: &Path, rel: &str) -> Result<Option<Vec<Assignment>>> {
    let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
        return Ok(None);
    };
    dcs_lua::parse_chunk(&text)
        .map(Some)
        .map_err(|e| invalid(format!("{rel}:{e}")))
}

fn write_local(root: &Path, rel: &str, text: &str) -> Result<()> {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap())?;
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::write(path, text)?;
    Ok(())
}

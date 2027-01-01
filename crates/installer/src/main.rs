//! `cargo installer`: builds the Windows installer, with the editor, the
//! command line tool `dcsm.exe`, the guides of `docs/` and the templates of
//! `templates/` (see `hooks.nsh`).
//!
//! What only the installer needs is configured here, not in
//! `tauri.conf.json`: a plain `tauri dev` must not ask for `dcsm.exe`.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

type R<T> = Result<T, Box<dyn Error>>;

fn main() {
    if let Err(e) = build() {
        eprintln!("installer: {e}");
        std::process::exit(1);
    }
}

fn build() -> R<()> {
    if !cfg!(windows) {
        return Err("the installer can only be built on Windows".into());
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = here.join("../..");
    let editor = root.join("apps/editor");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());

    let tauri = editor.join("node_modules/@tauri-apps/cli/tauri.js");
    if !tauri.exists() {
        step("Installing the editor's npm packages");
        // npm is a batch file on Windows.
        run(Command::new("cmd")
            .args(["/c", "npm", "ci"])
            .current_dir(&editor))?;
    }

    step("Building the command line tool");
    run(Command::new(&cargo)
        .args(["build", "--release", "--package", "dcsm-cli"])
        .current_dir(&root))?;

    step("Building the editor and the installer");
    let release = target_dir(&cargo, &root)?.join("release");
    let config = config(
        &release.join("dcsm.exe"),
        &root.join("docs"),
        &here.join("hooks.nsh"),
    );
    run(Command::new("node")
        .arg("node_modules/@tauri-apps/cli/tauri.js")
        .args(["build", "--bundles", "nsis", "--config"])
        .arg(config.to_string())
        .current_dir(&editor))?;
    Ok(())
}

/// What the installer adds to `tauri.conf.json`.
fn config(dcsm: &Path, docs: &Path, hooks: &Path) -> Value {
    let mut resources = serde_json::Map::new();
    resources.insert(dcsm.display().to_string(), json!("dcsm.exe"));
    resources.insert(docs.join("*.md").display().to_string(), json!("docs/"));
    json!({
        "bundle": {
            "active": true,
            "resources": resources,
            "windows": { "nsis": {
                // Needs no administrator.
                "installMode": "currentUser",
                "installerHooks": hooks,
            } }
        }
    })
}

/// Cargo's output folder, which `CARGO_TARGET_DIR` can move.
fn target_dir(cargo: &std::ffi::OsStr, root: &Path) -> R<PathBuf> {
    let out = Command::new(cargo)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(root)
        .output()?;
    let meta: Value = serde_json::from_slice(&out.stdout)?;
    let dir = meta["target_directory"]
        .as_str()
        .ok_or("cargo metadata names no target directory")?;
    Ok(dir.into())
}

fn step(what: &str) {
    eprintln!("== {what}");
}

fn run(command: &mut Command) -> R<()> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|e| format!("cannot start {name} ({e}): is it installed?"))?;
    if !status.success() {
        return Err(format!("{name} failed ({status})").into());
    }
    Ok(())
}

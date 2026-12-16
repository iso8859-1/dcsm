//! Round-trip test against real missions.
//!
//! Uses every `.miz` below the folders in `$DCSM_CORPUS` (a path list separated
//! by `;` on Windows, `:` elsewhere; default: `<workspace>/corpus`). Skips
//! with a note if there are none. For each Lua data entry it checks
//! `parse -> write -> parse` gives identical data, and that the whole archive
//! survives a write/read cycle unchanged.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use dcs_miz::Miz;

fn corpus_dirs() -> Vec<PathBuf> {
    match std::env::var_os("DCSM_CORPUS") {
        Some(v) => std::env::split_paths(&v).collect(),
        None => vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus")],
    }
}

fn find_miz(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_miz(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("miz"))
        {
            out.push(path);
        }
    }
}

#[test]
fn corpus_round_trip() {
    let mut files = Vec::new();
    for dir in corpus_dirs() {
        find_miz(&dir, &mut files);
    }
    files.sort();
    if files.is_empty() {
        eprintln!("no .miz files in corpus - corpus test skipped");
        return;
    }

    let mut failures = Vec::new();
    for path in &files {
        let result = (|| -> Result<usize, String> {
            let miz = Miz::open(path).map_err(|e| e.to_string())?;
            let mut checked = 0;
            for name in miz.lua_data_entries() {
                let parsed = miz.parse_lua(name).map_err(|e| e.to_string())?;
                let text = dcs_lua::write_chunk(parsed.iter().map(|(n, v)| (n.as_str(), v)));
                let reparsed = dcs_lua::parse_chunk(&text)
                    .map_err(|e| format!("{name}: re-parse of written output failed: {e}"))?;
                if parsed != reparsed {
                    return Err(format!("{name}: data changed after write/parse"));
                }
                checked += 1;
            }
            let bytes = miz
                .write(Cursor::new(Vec::new()))
                .map_err(|e| e.to_string())?
                .into_inner();
            if Miz::read(Cursor::new(bytes)).map_err(|e| e.to_string())? != miz {
                return Err("archive changed after write/read".into());
            }
            Ok(checked)
        })();
        match result {
            Ok(n) => eprintln!("ok   {} ({n} Lua entries)", path.display()),
            Err(e) => {
                eprintln!("FAIL {}: {e}", path.display());
                failures.push(path.clone());
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} missions failed",
        failures.len(),
        files.len()
    );
}

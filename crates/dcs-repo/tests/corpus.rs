//! `.miz -> repo -> .miz` round trip against real missions.
//!
//! Uses every `.miz` below `$DCSM_CORPUS` (default: `<workspace>/corpus`).
//! Checks that the rebuilt mission is semantically identical, ignoring only the
//! order of groups (the build sorts them by `groupId`).

use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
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

/// Sorts every group array by groupId, so group order does not matter.
fn normalize_groups(mission: &mut Table) {
    let Some(coalitions) = mission.get_mut("coalition").and_then(Value::as_table_mut) else {
        return;
    };
    for (_, side) in coalitions.iter_mut() {
        let Some(countries) = side
            .as_table_mut()
            .and_then(|s| s.get_mut("country"))
            .and_then(Value::as_table_mut)
        else {
            continue;
        };
        for (_, country) in countries.iter_mut() {
            let Some(country) = country.as_table_mut() else {
                continue;
            };
            for (_, cat) in country.iter_mut() {
                let Some(groups) = cat
                    .as_table_mut()
                    .and_then(|c| c.get_mut("group"))
                    .and_then(Value::as_table_mut)
                else {
                    continue;
                };
                if !groups.is_sequence() {
                    continue;
                }
                let mut list: Vec<Value> = groups.sequence().cloned().collect();
                list.sort_by_key(|g| {
                    g.as_table()
                        .and_then(|t| t.get("groupId")?.as_i64())
                        .unwrap_or(i64::MIN)
                });
                *groups = Table::from_sequence(list);
            }
        }
    }
}

/// Sorts every warehouse weapon list by wsType: their order has no meaning
/// (the DCS editor matches weapons by wsType), and the build sorts them.
fn normalize_weapons(warehouses: &mut Table) {
    for group in ["airports", "warehouses"] {
        let Some(records) = warehouses.get_mut(group).and_then(Value::as_table_mut) else {
            continue;
        };
        for (_, record) in records.iter_mut() {
            let Some(weapons) = record
                .as_table_mut()
                .and_then(|r| r.get_mut("weapons"))
                .and_then(Value::as_table_mut)
            else {
                continue;
            };
            if !weapons.is_sequence() {
                continue;
            }
            let mut list: Vec<Value> = weapons.sequence().cloned().collect();
            list.sort_by_key(|w| {
                w.as_table()
                    .and_then(|t| t.get("wsType"))
                    .and_then(Value::as_table)
                    .map(|ws| ws.sequence().filter_map(Value::as_i64).collect::<Vec<_>>())
                    .unwrap_or_default()
            });
            *weapons = Table::from_sequence(list);
        }
    }
}

fn compare(original: &Miz, rebuilt: &Miz) -> Result<(), String> {
    let a: Vec<_> = original.entry_names().collect();
    let b: Vec<_> = rebuilt.entry_names().collect();
    if a != b {
        return Err(format!("entries differ: {a:?} vs {b:?}"));
    }
    for name in a {
        if !dcs_miz::is_lua_data_entry(name) {
            if original.entry(name) != rebuilt.entry(name) {
                return Err(format!("{name}: bytes differ"));
            }
            continue;
        }
        let pa = original.parse_lua(name).map_err(|e| e.to_string())?;
        let pb = rebuilt.parse_lua(name).map_err(|e| e.to_string())?;
        if pa.len() != pb.len() {
            return Err(format!("{name}: number of assignments differs"));
        }
        for ((na, mut va), (nb, mut vb)) in pa.into_iter().zip(pb) {
            if na != nb {
                return Err(format!("{name}: assignment {na} vs {nb}"));
            }
            if name == "mission" {
                normalize_groups(va.as_table_mut().unwrap());
                normalize_groups(vb.as_table_mut().unwrap());
            }
            if name == "warehouses" {
                normalize_weapons(va.as_table_mut().unwrap());
                normalize_weapons(vb.as_table_mut().unwrap());
            }
            let (Value::Table(ta), Value::Table(tb)) = (&va, &vb) else {
                if !va.semantic_eq(&vb) {
                    return Err(format!("{name}: {na} differs"));
                }
                continue;
            };
            if let Some(diff) = ta.first_difference(tb) {
                return Err(format!("{name}: {na}{diff}"));
            }
        }
    }
    Ok(())
}

#[test]
fn corpus_repo_round_trip() {
    let mut files = Vec::new();
    for dir in corpus_dirs() {
        find_miz(&dir, &mut files);
    }
    files.sort();
    if files.is_empty() {
        eprintln!("no .miz files in corpus - repo round-trip test skipped");
        return;
    }
    let mut failures = 0;
    for path in &files {
        let result = (|| -> Result<(), String> {
            let miz = Miz::open(path).map_err(|e| e.to_string())?;
            let (repo, local) = dcs_repo::import(&miz, None).map_err(|e| format!("import: {e}"))?;
            let built = dcs_repo::build(&repo, &local).map_err(|e| format!("build: {e}"))?;
            if !built.warnings.is_empty() {
                return Err(format!("build warnings: {:?}", built.warnings));
            }
            let rebuilt = built.miz;
            compare(&miz, &rebuilt)?;
            // Importing the rebuilt mission gives byte-identical repository files.
            let (repo2, _) =
                dcs_repo::import(&rebuilt, Some(&repo)).map_err(|e| format!("re-import: {e}"))?;
            if repo2 != repo {
                let diff = repo
                    .files
                    .keys()
                    .chain(repo2.files.keys())
                    .find(|k| repo.get(k) != repo2.get(k))
                    .cloned()
                    .unwrap_or_default();
                return Err(format!("re-import changed repository file {diff}"));
            }
            Ok(())
        })();
        if let Err(e) = result {
            failures += 1;
            eprintln!("FAIL {}: {e}", path.display());
        }
    }
    eprintln!("{} of {} missions ok", files.len() - failures, files.len());
    assert_eq!(failures, 0);
}

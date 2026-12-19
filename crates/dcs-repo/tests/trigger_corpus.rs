//! Compiles every trigger rule of the missions in `$DCSM_CORPUS` (default:
//! `<workspace>/corpus`) and compares with the code the DCS editor wrote.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use dcs_miz::Miz;
use dcs_repo::triggers::{Context, compile_actions, compile_conditions};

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

fn tables(v: Option<&Value>) -> Vec<Table> {
    v.and_then(Value::as_table)
        .map(|t| t.sequence().filter_map(|v| v.as_table().cloned()).collect())
        .unwrap_or_default()
}

fn group_names(m: &Table) -> std::collections::HashMap<i64, String> {
    let mut out = std::collections::HashMap::new();
    fn walk(v: &Value, out: &mut std::collections::HashMap<i64, String>) {
        if let Value::Table(t) = v {
            if let (Some(id), Some(Value::Str(name)), Some(_)) = (
                t.get("groupId").and_then(|v| v.as_i64()),
                t.get("name"),
                t.get("units"),
            ) {
                out.insert(id, name.clone());
            }
            for (_, v) in t.iter() {
                walk(v, out);
            }
        }
    }
    if let Some(c) = m.get("coalition") {
        walk(c, &mut out);
    }
    out
}

#[test]
fn compiled_trigger_code_matches_the_dcs_editor() {
    let mut files = Vec::new();
    for d in corpus_dirs() {
        find_miz(&d, &mut files);
    }
    if files.is_empty() {
        eprintln!("no missions in the corpus: skipped");
        return;
    }
    let (mut rules_ok, mut rules_bad, mut missions) = (0, 0, 0);
    let (mut older, mut uncompiled) = (0, 0);
    let mut bad: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for f in &files {
        let Ok(miz) = Miz::open(f) else { continue };
        let Ok(chunk) = miz.parse_lua("mission") else {
            continue;
        };
        let Some(m) = chunk
            .iter()
            .find(|(n, _)| n == "mission")
            .and_then(|(_, v)| v.as_table())
        else {
            continue;
        };
        missions += 1;
        let ctx = Context {
            group_names: group_names(m),
        };
        let version = m.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
        let trig = m.get("trig").and_then(Value::as_table);
        let code = |k: &str| -> Vec<String> {
            trig.and_then(|t| t.get(k)?.as_table().cloned())
                .map(|t| {
                    t.sequence()
                        .map(|v| v.as_str().unwrap_or("").to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        let (conds, acts) = (code("conditions"), code("actions"));
        for (i, r) in tables(m.get("trigrules")).iter().enumerate() {
            let kind = r.get("predicate").and_then(Value::as_str).unwrap_or("");
            let event = r.get("eventlist").and_then(Value::as_str).unwrap_or("");
            let c = compile_conditions(&tables(r.get("rules")), &ctx);
            let a = compile_actions(&tables(r.get("actions")), kind, event, i + 1, &ctx);
            let (Some(cw), Some(aw)) = (conds.get(i), acts.get(i)) else {
                uncompiled += 1;
                continue;
            };
            let mut ok = true;
            let mut old = false;
            for (what, got, want) in [("condition", c, cw), ("action", a, aw)] {
                let got = got.unwrap_or_else(|e| format!("ERROR {e}"));
                if &got != want && older_format(&got, want) {
                    old = true;
                } else if &got != want {
                    let want = Some(want);
                    ok = false;
                    // Name the first differing call.
                    let (ours, theirs) = first_diff(&got, want.map_or("<none>", |s| s.as_str()));
                    let name = ours.split('(').next().unwrap_or("").to_owned();
                    let e = bad
                        .entry(format!("{what} {name} v{version}"))
                        .or_insert((0, String::new()));
                    e.0 += 1;
                    if e.1.is_empty() {
                        e.1 = format!(
                            "{}\n      ours: {ours}\n      dcs:  {theirs}",
                            f.file_name().unwrap().to_string_lossy()
                        );
                    }
                }
            }
            if !ok {
                rules_bad += 1;
            } else if old {
                older += 1;
            } else {
                rules_ok += 1;
            }
        }
    }
    eprintln!(
        "{missions} missions: {rules_ok} rules match, {older} match an older DCS (fewer \
         arguments), {uncompiled} not compiled, {rules_bad} differ"
    );
    for (k, (n, ex)) in &bad {
        eprintln!("  {n:5} {k}\n      {ex}");
    }
    // Some missions come from other tools that write their own code.
    assert!(
        rules_bad * 50 <= rules_ok + older,
        "compiled trigger code differs for {rules_bad} rules"
    );
}

/// Code an older DCS editor wrote: the same calls, some without the
/// arguments added since.
fn older_format(ours: &str, theirs: &str) -> bool {
    let (x, y): (Vec<&str>, Vec<&str>) = (ours.split(';').collect(), theirs.split(';').collect());
    x.len() == y.len()
        && x.iter().zip(&y).all(|(a, b)| {
            a == b
                || b.strip_suffix(')').is_some_and(|head| {
                    a.strip_prefix(head)
                        .is_some_and(|rest| rest.starts_with(", "))
                })
        })
}

/// The first call (or the whole condition) that differs.
fn first_diff(a: &str, b: &str) -> (String, String) {
    if a.starts_with("return") || b == "<none>" {
        return (cut(a), cut(b));
    }
    let (x, y): (Vec<&str>, Vec<&str>) = (a.split(';').collect(), b.split(';').collect());
    for i in 0..x.len().max(y.len()) {
        let (p, q) = (
            x.get(i).copied().unwrap_or(""),
            y.get(i).copied().unwrap_or(""),
        );
        if p != q {
            return (cut(p), cut(q));
        }
    }
    (cut(a), cut(b))
}

fn cut(s: &str) -> String {
    s.chars().take(160).collect()
}

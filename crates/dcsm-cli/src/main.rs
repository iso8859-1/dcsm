use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use dcs_lua::{Key, Value};
use dcs_miz::Miz;

#[derive(Parser)]
#[command(name = "dcsm", version, about = "Git-friendly DCS mission tooling")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the entries and top-level structure of a .miz.
    Inspect { miz: PathBuf },

    /// Check that every Lua data entry survives parse -> write -> parse.
    Check {
        /// .miz files or directories (searched recursively).
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },

    /// Catalogue all key paths in the Lua data of the given missions.
    ///
    /// Integer keys are collapsed to `[]`. Output (tab-separated): entry and key path,
    /// value types, number of missions containing the path, total occurrences.
    Catalog {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },

    /// Extract a .miz into a folder, rewriting Lua data in canonical order.
    ///
    /// An interim format until the real repo format exists: it is diffable, but
    /// still has array indices and editor-only data.
    Unpack {
        miz: PathBuf,
        dir: PathBuf,
        /// Replace the contents of a non-empty target folder.
        #[arg(long)]
        force: bool,
    },

    /// Build a .miz from a folder created by `unpack`.
    Pack { dir: PathBuf, miz: PathBuf },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Inspect { miz } => inspect(&miz),
        Command::Check { paths } => check(&collect_miz(&paths)?),
        Command::Catalog { paths } => catalog(&collect_miz(&paths)?),
        Command::Unpack { miz, dir, force } => unpack(&miz, &dir, force),
        Command::Pack { dir, miz } => pack(&dir, &miz),
    }
}

fn open(path: &Path) -> Result<Miz> {
    Miz::open(path).with_context(|| format!("reading {}", path.display()))
}

fn collect_miz(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(dir).with_context(|| format!("listing {}", dir.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("miz"))
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            walk(p, &mut out)?;
        } else {
            out.push(p.clone());
        }
    }
    out.sort();
    if out.is_empty() {
        bail!("no .miz files found");
    }
    Ok(out)
}

fn inspect(path: &Path) -> Result<()> {
    let miz = open(path)?;
    println!("theatre: {}", miz.theatre().unwrap_or("?"));
    println!("\nentries:");
    for (name, data) in miz.entries() {
        let kind = if dcs_miz::is_lua_data_entry(name) {
            "lua-data"
        } else {
            ""
        };
        println!("  {:>10}  {name}  {kind}", data.len());
    }
    if miz.entry("mission").is_some() {
        println!("\nmission:");
        for (name, value) in miz.parse_lua("mission")? {
            let Some(t) = value.as_table() else { continue };
            for (key, v) in t {
                let detail = match v {
                    Value::Table(inner) => format!("table ({} entries)", inner.len()),
                    Value::Str(s) if s.len() > 60 => format!("string ({} chars)", s.len()),
                    Value::Str(s) => format!("{s:?}"),
                    other => format!("{other:?}"),
                };
                println!("  {name}{key} = {detail}");
            }
        }
    }
    Ok(())
}

fn check(files: &[PathBuf]) -> Result<()> {
    let mut failed = 0;
    for path in files {
        let result = (|| -> Result<()> {
            let miz = open(path)?;
            for name in miz.lua_data_entries() {
                let parsed = miz.parse_lua(name)?;
                let text = dcs_lua::write_chunk(parsed.iter().map(|(n, v)| (n.as_str(), v)));
                let reparsed = dcs_lua::parse_chunk(&text)
                    .with_context(|| format!("{name}: re-parsing written output"))?;
                if parsed != reparsed {
                    bail!("{name}: data changed after write/parse");
                }
            }
            let bytes = miz.write(Cursor::new(Vec::new()))?.into_inner();
            if Miz::read(Cursor::new(bytes))? != miz {
                bail!("archive changed after write/read");
            }
            Ok(())
        })();
        match result {
            Ok(()) => println!("ok    {}", path.display()),
            Err(e) => {
                failed += 1;
                println!("FAIL  {}: {e:#}", path.display());
            }
        }
    }
    println!("\n{} of {} missions ok", files.len() - failed, files.len());
    if failed > 0 {
        bail!("{failed} mission(s) failed");
    }
    Ok(())
}

#[derive(Default)]
struct PathStats {
    types: BTreeSet<&'static str>,
    missions: usize,
    occurrences: usize,
}

fn catalog(files: &[PathBuf]) -> Result<()> {
    let mut stats: BTreeMap<String, PathStats> = BTreeMap::new();
    for path in files {
        let miz = match open(path) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("skipping {}: {e:#}", path.display());
                continue;
            }
        };
        let mut seen = BTreeSet::new();
        for entry in miz.lua_data_entries() {
            // Collapse the language folder: l10n/DEFAULT/dictionary -> l10n/*/dictionary.
            let entry_label = match entry.split('/').collect::<Vec<_>>()[..] {
                ["l10n", _, file] => format!("l10n/*/{file}"),
                _ => entry.to_owned(),
            };
            let chunk = match miz.parse_lua(entry) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping {}: {e}", path.display());
                    continue;
                }
            };
            for (name, value) in &chunk {
                let root = format!("{entry_label}:{name}");
                walk_value(&root, value, &mut stats, &mut seen);
            }
        }
        for p in seen {
            stats.get_mut(&p).unwrap().missions += 1;
        }
    }
    println!("path\ttypes\tmissions\toccurrences");
    for (path, s) in &stats {
        let types: Vec<_> = s.types.iter().copied().collect();
        println!(
            "{path}\t{}\t{}\t{}",
            types.join("|"),
            s.missions,
            s.occurrences
        );
    }
    Ok(())
}

fn walk_value(
    path: &str,
    value: &Value,
    stats: &mut BTreeMap<String, PathStats>,
    seen: &mut BTreeSet<String>,
) {
    let s = stats.entry(path.to_owned()).or_default();
    s.types.insert(value.type_name());
    s.occurrences += 1;
    seen.insert(path.to_owned());
    if let Value::Table(t) = value {
        for (key, v) in t {
            let child = match key {
                Key::Int(_) => format!("{path}[]"),
                Key::Str(k) => format!("{path}.{k}"),
            };
            walk_value(&child, v, stats, seen);
        }
    }
}

fn unpack(path: &Path, dir: &Path, force: bool) -> Result<()> {
    let miz = open(path)?;
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        if !force {
            bail!("{} is not empty (use --force to replace it)", dir.display());
        }
        std::fs::remove_dir_all(dir)?;
    }
    for (name, data) in miz.entries() {
        if name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            bail!("refusing unsafe entry name '{name}'");
        }
        let target = dir.join(name);
        std::fs::create_dir_all(target.parent().unwrap())?;
        if dcs_miz::is_lua_data_entry(name) {
            let chunk = miz.parse_lua(name)?;
            let text = dcs_lua::write_chunk(chunk.iter().map(|(n, v)| (n.as_str(), v)));
            std::fs::write(&target, text)?;
        } else {
            std::fs::write(&target, data)?;
        }
    }
    println!(
        "unpacked {} entries to {}",
        miz.entries().count(),
        dir.display()
    );
    Ok(())
}

fn pack(dir: &Path, path: &Path) -> Result<()> {
    fn walk(root: &Path, dir: &Path, miz: &mut Miz) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let p = entry?.path();
            if p.is_dir() {
                walk(root, &p, miz)?;
            } else {
                let rel = p.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
                miz.set_entry(rel, std::fs::read(&p)?);
            }
        }
        Ok(())
    }
    let mut miz = Miz::new();
    walk(dir, dir, &mut miz)?;
    if miz.entry("mission").is_none() {
        bail!("{} has no 'mission' file", dir.display());
    }
    for name in miz
        .lua_data_entries()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        miz.parse_lua(&name)?; // validate before writing
    }
    miz.save(path)
        .with_context(|| format!("writing {}", path.display()))?;
    println!(
        "packed {} entries into {}",
        miz.entries().count(),
        path.display()
    );
    Ok(())
}

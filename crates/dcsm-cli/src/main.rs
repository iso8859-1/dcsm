use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use dcs_lua::{Key, Value};
use dcs_miz::Miz;
use dcs_repo::{LocalState, RepoFiles};

mod git;
mod terrain;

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

    /// Import a .miz into a mission repository folder (one file per group).
    ///
    /// Replaces the repository's data/, files/ and groups/ folders; other files
    /// (README, .git, ...) are not touched. Run it again after saving in the DCS
    /// mission editor: unchanged groups keep identical files.
    ///
    /// In a git repository the import is committed, as changes to the commit the
    /// .miz was built from, and merged into the current branch: changes committed
    /// after the build (e.g. pulled) are kept, not reverted.
    Import {
        miz: PathBuf,
        repo: PathBuf,
        /// Allow importing into a non-empty folder that is not a mission repository yet.
        #[arg(long)]
        force: bool,
    },

    /// Build a .miz from a mission repository folder.
    Build { repo: PathBuf, miz: PathBuf },

    /// Terrain data of the DCS maps: export missions, import, queries.
    Terrain(terrain::TerrainArgs),
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Inspect { miz } => inspect(&miz),
        Command::Check { paths } => check(&collect_miz(&paths)?),
        Command::Catalog { paths } => catalog(&collect_miz(&paths)?),
        Command::Import { miz, repo, force } => import(&miz, &repo, force),
        Command::Build { repo, miz } => build(&repo, &miz),
        Command::Terrain(args) => terrain::run(args),
    }
}

fn import(miz_path: &Path, root: &Path, force: bool) -> Result<()> {
    let is_empty = !root.exists() || std::fs::read_dir(root)?.next().is_none();
    if !is_empty && !RepoFiles::is_repo(root) && !force {
        bail!(
            "{} is not empty and not a mission repository (use --force to import anyway)",
            root.display()
        );
    }
    let miz = open(miz_path)?;
    let mut local = None;
    let (outcome, repo) = git::import(root, miz_path, |previous| {
        // `previous` is the state the .miz was built from: importing keeps what
        // the saving machine could not see (warehouse entries of types it has
        // not installed).
        let (repo, state) = dcs_repo::import(&miz, previous)?;
        local = Some(state);
        Ok(repo)
    })?;
    if let Some(local) = local {
        local.save(root)?;
    }
    ensure_git_files(root)?;
    let groups = repo.under("groups").count();
    println!(
        "imported {} into {} ({groups} group files)",
        miz_path.display(),
        root.display()
    );
    match outcome {
        git::Imported::Plain => {
            if !git::is_work_tree(root) {
                println!(
                    "hint: put the folder under git (git init, commit) to protect against \
                     importing a stale .miz"
                );
            }
        }
        git::Imported::Merged { summary } => println!("git: {summary}"),
        git::Imported::Conflicts { files } => {
            bail!(
                "the import conflicts with newer commits in {}. Resolve the conflicts and \
                 commit (or `git merge --abort`), then build the .miz again before editing it.",
                files.join(", ")
            );
        }
    }
    Ok(())
}

/// Creates git settings for a mission repository, if missing:
/// - `.gitignore`: keep per-user state (`.dcsm/`) out of git;
/// - `.gitattributes`: LF line endings for generated files, and no line-ending
///   conversion for `files/` (resources must stay byte-identical).
///
/// Existing files are only extended, never rewritten.
fn ensure_git_files(root: &Path) -> Result<()> {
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
    Ok(())
}

fn build(root: &Path, miz_path: &Path) -> Result<()> {
    let repo = RepoFiles::load(root)?;
    let local = LocalState::load(root)?;
    let built = dcs_repo::build(&repo, &local)?;
    for warning in &built.warnings {
        eprintln!("warning: {warning}");
    }
    let miz = built.miz;
    miz.save(miz_path)
        .with_context(|| format!("writing {}", miz_path.display()))?;
    if let Some(note) = git::record_build(root, miz_path)? {
        eprintln!("note: {note}");
    }
    println!("built {} from {}", miz_path.display(), root.display());
    Ok(())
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

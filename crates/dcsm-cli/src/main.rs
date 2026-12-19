use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use dcs_lua::{Key, Value};
use dcs_miz::Miz;
use dcs_repo::{LocalState, RepoFiles};

use dcs_git as git;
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
    /// Replaces the repository's data/, files/, groups/ and scripts/ folders; other files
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
    Build {
        repo: PathBuf,
        miz: PathBuf,
        /// Scripts are not copied into the .miz: small loaders run them from
        /// the repository's scripts/ folder, so edits (e.g. in VS Code) take
        /// effect when the mission restarts in DCS, without building again.
        /// For your own testing: the .miz only works on this computer.
        #[arg(long)]
        external_scripts: bool,
    },

    /// The mission's scripts, the triggers that load them, and frameworks.
    Scripts {
        repo: PathBuf,
        #[command(subcommand)]
        action: Option<ScriptsAction>,
    },

    /// Terrain data of the DCS maps: export missions, import, queries.
    Terrain(terrain::TerrainArgs),

    /// Serve the Model Context Protocol on stdin/stdout, so that LLM clients
    /// (Claude Code, Claude Desktop, ...) can open, read and edit missions.
    ///
    /// For Claude Code: `claude mcp add --scope user dcsm -- <path of dcsm.exe> mcp`.
    Mcp {
        /// A mission (repository folder or .miz) to open at the start.
        #[arg(long)]
        open: Option<PathBuf>,
        /// Serve over HTTP at this address (e.g. 127.0.0.1:7458, endpoint
        /// /mcp) instead of stdin/stdout.
        #[arg(long)]
        http: Option<String>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Inspect { miz } => inspect(&miz),
        Command::Check { paths } => check(&collect_miz(&paths)?),
        Command::Catalog { paths } => catalog(&collect_miz(&paths)?),
        Command::Import { miz, repo, force } => import(&miz, &repo, force),
        Command::Build {
            repo,
            miz,
            external_scripts,
        } => build(&repo, &miz, external_scripts),
        Command::Scripts { repo, action } => scripts(&repo, action),
        Command::Terrain(args) => terrain::run(args),
        Command::Mcp { open, http } => mcp(open, http),
    }
}

fn mcp(open: Option<PathBuf>, http: Option<String>) -> Result<()> {
    let state = std::sync::Arc::new(dcs_api::AppState::new(dcs_terrain::cache::default_root()));
    if let Some(path) = open {
        dcs_api::open_mission(&state, path.to_string_lossy().into_owned())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("opening {}", path.display()))?;
    }
    let server = dcs_mcp::Server::new(state);
    if let Some(addr) = http {
        eprintln!("dcsm mcp: serving the Model Context Protocol at http://{addr}/mcp");
        dcs_mcp::serve_http(std::sync::Arc::new(server), &addr)?;
    } else {
        eprintln!("dcsm mcp: serving the Model Context Protocol on stdin/stdout");
        dcs_mcp::serve_stdio(&server)?;
    }
    Ok(())
}

fn import(miz_path: &Path, root: &Path, force: bool) -> Result<()> {
    let is_empty = !root.exists() || std::fs::read_dir(root)?.next().is_none();
    if !is_empty && !RepoFiles::is_repo(root) && !force {
        bail!(
            "{} is not empty and not a mission repository (use --force to import anyway)",
            root.display()
        );
    }
    let recorded = git::build_record(root, miz_path)?.is_some();
    let (outcome, repo) = dcs_api::import_file(root, miz_path).map_err(anyhow::Error::msg)?;
    let groups = repo.under("groups").count();
    println!(
        "imported {} into {} ({groups} group files)",
        miz_path.display(),
        root.display()
    );
    match outcome {
        git::Imported::Plain => {
            println!(
                "hint: put the folder under git (git init, commit) to protect against \
                 importing a stale .miz"
            );
        }
        git::Imported::Applied(c) => {
            if c.changed.is_empty() {
                println!("no changes to import");
            } else {
                println!(
                    "{} files changed, not committed (review with git status / git diff, then commit)",
                    c.changed.len()
                );
            }
            if !recorded {
                println!(
                    "note: {} was not built by dcsm from this repository: it was compared \
                     with the last commit",
                    miz_path.display()
                );
            }
            if !c.conflicts.is_empty() {
                bail!(
                    "changed both in the DCS editor and in the repository since the build: {}. \
                     Resolve the conflicts in these files, then commit.",
                    c.conflicts.join(", ")
                );
            }
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum ScriptsAction {
    /// List scripts and the trigger rules that load them (the default).
    List,
    /// Add or update a framework: downloads its current release into
    /// scripts/ and loads it at mission start, before all other scripts.
    Add {
        /// MIST, MOOSE, CTLD, CSAR or Skynet.
        framework: String,
    },
    /// Remove a framework added with `add`: its trigger rule and files.
    Remove { framework: String },
    /// Create scripts/<name>.lua and load it at mission start, after all
    /// other trigger rules.
    New { name: String },
}

fn scripts(root: &Path, action: Option<ScriptsAction>) -> Result<()> {
    let mut repo = RepoFiles::load(root)?;
    let framework = |key: &str| {
        dcs_frameworks::find(key).with_context(|| {
            let keys: Vec<_> = dcs_frameworks::ALL.iter().map(|f| f.key).collect();
            format!("unknown framework '{key}' (known: {})", keys.join(", "))
        })
    };
    match action.unwrap_or(ScriptsAction::List) {
        ScriptsAction::List => {
            let s = dcs_repo::scripts::list(&repo)?;
            println!(
                "{} trigger rules, {} load scripts:",
                s.rule_count,
                s.rules.len()
            );
            for r in &s.rules {
                let when = match (r.kind.as_str(), r.event.as_str()) {
                    (_, e) if !e.is_empty() => format!("on event {e}"),
                    ("triggerStart", _) => "mission start".to_owned(),
                    ("triggerOnce", _) => "once".to_owned(),
                    ("triggerContinious", _) => "repeatedly".to_owned(),
                    ("triggerFront", _) => "when switched on".to_owned(),
                    (k, _) => k.to_owned(),
                };
                let cond = if r.conditions {
                    ", with conditions"
                } else {
                    ""
                };
                println!(
                    "  {:>3}  {}  ({when}{cond}): {}",
                    r.index,
                    r.comment,
                    r.scripts.join(", ")
                );
            }
            println!("scripts/:");
            for sc in &s.scripts {
                let by = if sc.loaded_by.is_empty() {
                    "not loaded by any trigger".to_owned()
                } else {
                    let list: Vec<_> = sc.loaded_by.iter().map(usize::to_string).collect();
                    format!("rule {}", list.join(", "))
                };
                println!("  {}  ({by})", sc.name);
            }
            for r in &s.rules {
                for f in &r.scripts {
                    if !s.scripts.iter().any(|sc| sc.name == *f) {
                        println!("warning: rule {} loads {f}, which is missing", r.index);
                    }
                }
            }
            return Ok(());
        }
        ScriptsAction::Add { framework: key } => {
            let f = framework(&key)?;
            println!("downloading {} ...", f.title);
            let download = dcs_frameworks::download(f).map_err(anyhow::Error::msg)?;
            for label in dcs_frameworks::install(&mut repo, &download)? {
                println!("added {label}");
            }
        }
        ScriptsAction::Remove { framework: key } => {
            let f = framework(&key)?;
            let files = dcs_frameworks::remove(&mut repo, f)?;
            println!(
                "removed {} and {}",
                f.title,
                if files.is_empty() {
                    "no files".to_owned()
                } else {
                    files.join(", ")
                }
            );
        }
        ScriptsAction::New { name } => {
            let name = if name.to_ascii_lowercase().ends_with(".lua") {
                name
            } else {
                format!("{name}.lua")
            };
            let index = dcs_repo::scripts::new_script(&mut repo, &name, &new_script_text(&name))?;
            println!("created scripts/{name}, loaded by trigger rule {index} at mission start");
        }
    }
    repo.save(root)?;
    dcs_repo::ensure_git_files(root)?;
    Ok(())
}

/// Content of a new script.
fn new_script_text(name: &str) -> String {
    format!(
        "-- {name}: runs at mission start (DCS trigger \"{}\").\n\
         -- Build with `dcsm build --external-scripts` to run it from the repository\n\
         -- while you edit it: restart the mission in DCS to load your changes.\n\n\
         env.info(\"{name} loaded\")\n",
        &name[..name.len() - 4]
    )
}

fn build(root: &Path, miz_path: &Path, external_scripts: bool) -> Result<()> {
    let repo = RepoFiles::load(root)?;
    let local = LocalState::load(root)?;
    let options = dcs_repo::BuildOptions {
        external_scripts: if external_scripts {
            Some(std::path::absolute(root)?.join("scripts"))
        } else {
            None
        },
    };
    let built = dcs_repo::build_with(&repo, &local, &options)?;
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
    if external_scripts {
        println!(
            "scripts run from {}: restart the mission in DCS to load changes",
            root.join("scripts").display()
        );
    }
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

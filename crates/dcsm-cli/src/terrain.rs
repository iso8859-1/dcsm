//! `dcsm terrain`: export missions, import, queries.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use dcs_terrain::Terrain;
use dcs_terrain::cache::Cache;
use dcs_terrain::export::{self, ExportMission, ExportSpec};

#[derive(Args)]
pub struct TerrainArgs {
    #[command(subcommand)]
    command: TerrainCommand,

    /// The DCS folder in Saved Games (default: Saved Games\DCS, or DCS.openbeta).
    #[arg(long, global = true)]
    saved_games: Option<PathBuf>,

    /// The terrain cache (default: %LOCALAPPDATA%\dcsm\terrain).
    #[arg(long, global = true)]
    cache: Option<PathBuf>,
}

#[derive(Subcommand)]
enum TerrainCommand {
    /// Generate export missions for a map, to run in DCS.
    ///
    /// Without terrain data for the map yet, this makes the overview mission
    /// (land area at 1 km, airfields). With an overview, it makes one mission
    /// per tile with land at the given resolution.
    Missions {
        /// The map (theatre id as in a .miz: Caucasus, Syria, GermanyCW, ...).
        theatre: String,
        /// Grid spacing in metres for the tile missions.
        #[arg(long, default_value_t = 100.0)]
        step: f64,
        /// Tile size in km (default: depends on --step, a minute or two of
        /// sampling per tile).
        #[arg(long)]
        tile: Option<f64>,
        /// Make the overview mission again.
        #[arg(long)]
        overview: bool,
        /// Map features instead of heights: map objects (buildings, bridges,
        /// ...), roads and railways, in 50 km tiles with land.
        #[arg(long)]
        features: bool,
        /// Where to put the missions (default: Saved Games\DCS\Missions\dcsm-terrain\<map>).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Import finished exports from Saved Games\DCS\dcsm-terrain into the cache.
    ///
    /// Imported export files are deleted; incomplete or failed ones are kept
    /// and reported.
    Import,

    /// Install the DCS hook that gives export missions the parking stand
    /// names (needed to put aircraft on parking spots).
    ///
    /// Writes Saved Games\DCS\Scripts\Hooks\dcsm-stands.lua; DCS loads it at
    /// its next start. It only acts in dcsm export missions. --remove deletes it.
    Hook {
        #[arg(long)]
        remove: bool,
    },

    /// Show the cached terrain data.
    Info {
        /// Only this map.
        theatre: Option<String>,
    },

    /// Height and surface at a point (DCS coordinates in metres: x north, z east).
    Height {
        theatre: String,
        #[arg(allow_hyphen_values = true)]
        x: f64,
        #[arg(allow_hyphen_values = true)]
        z: f64,
    },
}

pub fn run(args: TerrainArgs) -> Result<()> {
    let cache = Cache::new(match args.cache {
        Some(c) => c,
        None => {
            dcs_terrain::cache::default_root().context("cannot find a cache folder: use --cache")?
        }
    });
    match args.command {
        TerrainCommand::Missions {
            theatre,
            step,
            tile,
            overview,
            features,
            out,
        } => {
            let saved = saved_games(args.saved_games)?;
            if features {
                return feature_missions(&cache, &saved, &theatre, out);
            }
            let tile = match tile {
                Some(km) if km * 1000.0 >= step => km * 1000.0,
                Some(_) => bail!("--tile must be at least one --step"),
                None => export::tile_size(step),
            };
            missions(&cache, &saved, &theatre, step, tile, overview, out)
        }
        TerrainCommand::Import => import(&cache, &saved_games(args.saved_games)?),
        TerrainCommand::Hook { remove } => hook(&saved_games(args.saved_games)?, remove),
        TerrainCommand::Info { theatre } => info(&cache, theatre.as_deref()),
        TerrainCommand::Height { theatre, x, z } => {
            let t = Terrain::load(&cache.root, &theatre)?;
            match (t.height(x, z)?, t.surface(x, z)?) {
                (Some(h), Some(s)) => {
                    let step = t.grid_at(x, z)?.map(|g| g.spec.step).unwrap_or_default();
                    println!("height {h:.1} m, surface {s:?} (from the {step} m grid)");
                }
                _ => println!("no terrain data at x={x} z={z} for {theatre}"),
            }
            Ok(())
        }
    }
}

/// The DCS folder in Saved Games.
fn saved_games(given: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = given {
        return Ok(p);
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .context("cannot find the home folder: use --saved-games")?;
    let base = PathBuf::from(home).join("Saved Games");
    for name in ["DCS", "DCS.openbeta"] {
        if base.join(name).is_dir() {
            return Ok(base.join(name));
        }
    }
    bail!("no DCS folder in {}: use --saved-games", base.display())
}

fn export_dir(saved: &Path) -> PathBuf {
    saved.join("dcsm-terrain")
}

fn missions(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    step: f64,
    tile: f64,
    force_overview: bool,
    out: Option<PathBuf>,
) -> Result<()> {
    if step.is_nan() || step < 5.0 {
        bail!("--step must be at least 5 m");
    }
    let out_dir = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    // The missions write here; they cannot create folders themselves.
    let exports = export_dir(saved);
    std::fs::create_dir_all(&exports).with_context(|| format!("creating {}", exports.display()))?;

    let terrain = Terrain::load(&cache.root, theatre)?;
    let write = |mission: &ExportMission| -> Result<()> {
        let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
        mission
            .mission()?
            .save(&path)
            .with_context(|| format!("writing {}", path.display()))
    };
    match terrain.overview()? {
        Some(ov) if !force_overview => {
            let tiles = export::plan_tiles(&ov, step, tile);
            if tiles.is_empty() {
                bail!("the overview of {theatre} has no land");
            }
            for g in &tiles {
                write(&ExportMission::single(ExportSpec::tile(
                    theatre, *g, &exports,
                )))?;
            }
            let all = ExportMission::all_tiles(theatre, &tiles, &exports);
            write(&all)?;
            let seconds = all.estimated_seconds().unwrap_or(0.0);
            println!(
                "wrote {} tile missions for {theatre} at {step} m ({} km tiles), and one mission \
                 with all of them (\"dcsm-terrain {}.miz\"), to {}\n\
                 A tile takes about {} s, all together about {} min. Run the ones you need, \
                 then `dcsm terrain import`.",
                tiles.len(),
                tile / 1000.0,
                all.stem,
                out_dir.display(),
                (seconds / tiles.len() as f64).round(),
                (seconds / 60.0).ceil()
            );
        }
        _ => {
            write(&ExportMission::single(ExportSpec::overview(
                theatre, &exports,
            )))?;
            println!(
                "wrote the overview mission for {theatre} to {}\n\
                 Run it in DCS, then `dcsm terrain import`, then run this command again for the \
                 detailed tiles.",
                out_dir.display()
            );
        }
    }
    println!(
        "The missions need file access for mission scripts: in <DCS install>\\Scripts\\\
         MissionScripting.lua the line sanitizeModule('io') must be commented out."
    );
    Ok(())
}

/// Missions for the map features of a map, from its overview.
fn feature_missions(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    out: Option<PathBuf>,
) -> Result<()> {
    let out_dir = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let exports = export_dir(saved);
    std::fs::create_dir_all(&exports).with_context(|| format!("creating {}", exports.display()))?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!("no overview of {theatre} yet: run `dcsm terrain missions {theatre}` first");
    };
    let tiles = export::plan_tiles(&ov, export::FEATURE_STEP, export::FEATURE_TILE);
    if tiles.is_empty() {
        bail!("the overview of {theatre} has no land");
    }
    let write = |mission: &ExportMission| -> Result<()> {
        let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
        mission
            .mission()?
            .save(&path)
            .with_context(|| format!("writing {}", path.display()))
    };
    for g in &tiles {
        write(&ExportMission::single(ExportSpec::features(
            theatre, *g, &exports,
        )))?;
    }
    let all = ExportMission::all_features(theatre, &tiles, &exports);
    write(&all)?;
    let seconds = all.estimated_seconds().unwrap_or(0.0);
    println!(
        "wrote {} map feature missions for {theatre} ({} km tiles), and one mission with all of \
         them (\"dcsm-terrain {}.miz\"), to {}\n\
         A tile takes up to about {} s (less where there are few roads), all together up to \
         about {} min. Run the ones you need, then `dcsm terrain import`.",
        tiles.len(),
        export::FEATURE_TILE / 1000.0,
        all.stem,
        out_dir.display(),
        (seconds / tiles.len() as f64).round(),
        (seconds / 60.0).ceil()
    );
    Ok(())
}

fn hook(saved: &Path, remove: bool) -> Result<()> {
    let dir = saved.join("Scripts").join("Hooks");
    let path = dir.join(export::HOOK_FILE);
    if remove {
        match std::fs::remove_file(&path) {
            Ok(()) => println!("removed {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("not installed: {}", path.display())
            }
            Err(e) => return Err(e).with_context(|| format!("deleting {}", path.display())),
        }
        return Ok(());
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let current = std::fs::read_to_string(&path).ok();
    if current.as_deref() == Some(export::HOOK) {
        println!("already installed: {}", path.display());
        return Ok(());
    }
    std::fs::write(&path, export::HOOK).with_context(|| format!("writing {}", path.display()))?;
    println!(
        "{} {}\nRestart DCS to load it. It only acts in dcsm terrain export missions.",
        if current.is_some() {
            "updated"
        } else {
            "installed"
        },
        path.display()
    );
    Ok(())
}

/// Parking spots with stand names, and all parking spots, of an export.
fn named_stands(airbases: &[dcs_lua::Value]) -> (usize, usize) {
    let mut named = 0;
    let mut all = 0;
    for ab in airbases {
        let spots = ab
            .as_table()
            .and_then(|t| t.get("parking"))
            .and_then(dcs_lua::Value::as_table);
        for (_, spot) in spots.into_iter().flat_map(|t| t.iter()) {
            all += 1;
            if spot.as_table().is_some_and(|s| s.get("name").is_some()) {
                named += 1;
            }
        }
    }
    (named, all)
}

fn import(cache: &Cache, saved: &Path) -> Result<()> {
    let dir = export_dir(saved);
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "txt"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    files.sort();
    // Aircraft sizes from the dcsm hook, the same for all maps.
    let sizes = dir.join("aircraft.lua");
    if let Ok(text) = std::fs::read_to_string(&sizes) {
        match dcs_terrain::cache::parse_aircraft(&text) {
            Ok(t) if !t.is_empty() => {
                cache.store_aircraft(&t).context("storing aircraft sizes")?;
                std::fs::remove_file(&sizes)
                    .with_context(|| format!("deleting {}", sizes.display()))?;
                println!("imported aircraft.lua: sizes of {} aircraft types", t.len());
            }
            Ok(_) => println!("skipped  aircraft.lua: no aircraft types (see the comments in it)"),
            Err(e) => println!("skipped  aircraft.lua: {e}"),
        }
    }
    // Unit types and countries from the dcsm hook, the same for all maps.
    let units = dir.join("units.lua");
    if let Ok(text) = std::fs::read_to_string(&units) {
        match dcs_terrain::cache::parse_named(&text, "units") {
            Ok(t) => {
                let count = |key: &str| {
                    t.get(key)
                        .and_then(dcs_lua::Value::as_table)
                        .map_or(0, |t| t.len())
                };
                cache.store_units(&t).context("storing unit types")?;
                std::fs::remove_file(&units)
                    .with_context(|| format!("deleting {}", units.display()))?;
                let modules = if t.get("origins").and_then(dcs_lua::Value::as_bool) == Some(true) {
                    let from_mods =
                        t.get("types")
                            .and_then(dcs_lua::Value::as_table)
                            .map_or(0, |t| {
                                t.iter()
                                    .filter(|(_, v)| {
                                        v.as_table().is_some_and(|e| e.get("required").is_some())
                                    })
                                    .count()
                            });
                    format!(", {from_mods} types from mods (requiredModules)")
                } else {
                    " (no module data: requiredModules are not kept up to date)".to_owned()
                };
                println!(
                    "imported units.lua: {} unit types, {} countries{modules}",
                    count("types"),
                    count("countries")
                );
            }
            Err(e) => println!("skipped  units.lua: {e}"),
        }
    }
    if files.is_empty() {
        println!("no exports in {}", dir.display());
        return Ok(());
    }
    let (mut imported, mut skipped) = (0, 0);
    for path in files {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        if dcs_terrain::features::is_features(&text) {
            match dcs_terrain::features::parse(&text) {
                Ok(export) => {
                    cache
                        .store_features(&export)
                        .with_context(|| format!("storing {name}"))?;
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    let f = &export.features;
                    let routes = |k| f.lines.iter().filter(|l| l.kind == k).count();
                    println!(
                        "imported {name}: {} ({} map objects of {} types, {} road and {} railway routes, {} water cells at 10 m)",
                        export.theatre,
                        f.objects.len(),
                        f.types.len(),
                        routes(dcs_terrain::features::LineKind::Road),
                        routes(dcs_terrain::features::LineKind::Railway),
                        export.water.len(),
                    );
                    imported += 1;
                }
                Err(e) => {
                    println!("skipped  {name}: {e}");
                    skipped += 1;
                }
            }
            continue;
        }
        match dcs_terrain::file::parse(&text) {
            Ok(export) => {
                cache
                    .store(&export)
                    .with_context(|| format!("storing {name}"))?;
                // The cache now holds the data; an export is quick to repeat.
                std::fs::remove_file(&path)
                    .with_context(|| format!("deleting {}", path.display()))?;
                let what = match &export.grid {
                    Some(g) => {
                        format!("{} x {} samples at {} m", g.spec.nx, g.spec.nz, g.spec.step)
                    }
                    None => "no grid".into(),
                };
                let airbases = if export.airbases.is_empty() {
                    String::new()
                } else {
                    // The hook's stand list is now part of the airfields.
                    let stands = dir.join(format!("{}_stands.lua", export.theatre));
                    let _ = std::fs::remove_file(stands);
                    let (named, all) = named_stands(&export.airbases);
                    let names = if named == 0 && all > 0 {
                        " without stand names (see: dcsm terrain hook)".to_owned()
                    } else {
                        format!(", {named} of {all} parking spots named")
                    };
                    format!(", {} airfields{names}", export.airbases.len())
                };
                println!("imported {name}: {} ({what}{airbases})", export.theatre);
                imported += 1;
            }
            Err(e) => {
                println!("skipped  {name}: {e}");
                skipped += 1;
            }
        }
    }
    println!(
        "{imported} imported, {skipped} skipped; cache: {}",
        cache.root.display()
    );
    Ok(())
}

fn info(cache: &Cache, only: Option<&str>) -> Result<()> {
    let theatres = match only {
        Some(t) => vec![t.to_owned()],
        None => cache.theatres()?,
    };
    if theatres.is_empty() {
        println!("no terrain data in {}", cache.root.display());
    }
    for theatre in theatres {
        let t = Terrain::load(&cache.root, &theatre)?;
        println!(
            "{theatre}: {} grids, {} airfields",
            t.specs().len(),
            t.airbases.len()
        );
        for s in t.specs() {
            println!(
                "  {:>6} m  x {:>8.0}..{:<8.0} z {:>8.0}..{:<8.0} ({} x {} samples)",
                s.step,
                s.x0,
                s.x1(),
                s.z0,
                s.z1(),
                s.nx,
                s.nz
            );
        }
    }
    Ok(())
}

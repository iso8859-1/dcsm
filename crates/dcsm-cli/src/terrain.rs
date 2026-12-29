//! `dcsm terrain`: export missions, import, queries.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use dcs_terrain::cache::Cache;
use dcs_terrain::{Terrain, export, jobs};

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
    /// Without exported airfields of the map, this makes the overview mission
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
        /// All map objects by id, trees too, counted per 100 m cell (for the
        /// forest layer): one mission for the whole map.
        #[arg(long)]
        objects: bool,
        /// How DCS converts map coordinates to latitude/longitude (for
        /// `dcsm terrain forest`): one short mission.
        #[arg(long)]
        geo: bool,
        /// Everything after the overview in one mission: the latitude/longitude
        /// conversion, the 100 m tiles, the map features and all map objects
        /// by id. Afterwards `dcsm terrain import` and `dcsm terrain forest`.
        #[arg(long)]
        everything: bool,
        /// A check of the editor's line of sight against DCS's own
        /// (`land.isVisible`) from a few hilltops: one short mission; the
        /// import prints how well they agree.
        #[arg(long)]
        los: bool,
        /// With --features or --everything: roads from 1 km cells only, without
        /// the second pass at 250 m (side roads, second tracks). For large
        /// maps, where DCS's route search is slow: about half the time.
        #[arg(long)]
        coarse_roads: bool,
        /// Where to put the missions (default: Saved Games\DCS\Missions\dcsm-terrain\<map>).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Import finished exports from Saved Games\DCS\dcsm-terrain into the cache.
    ///
    /// Imported export files are deleted; incomplete or failed ones are kept
    /// and reported.
    Import,

    /// Read a map's heights, road surfaces, forests and object sizes directly
    /// from its files in the DCS install, without running DCS.
    ///
    /// Heights fill the areas not exported yet at this step or finer; exports
    /// are never replaced.
    /// Nothing in the DCS install is changed.
    Read {
        /// The map (theatre id: Caucasus, Syria, GermanyCW, ...).
        theatre: String,
        /// Grid spacing in metres for the heights (the mesh has a point about
        /// every 50 m).
        #[arg(long, default_value_t = 100.0)]
        step: f64,
        /// The DCS install (default: from the Windows registry).
        #[arg(long)]
        dcs: Option<PathBuf>,
    },

    /// Install the DCS hook that gives export missions the parking stand
    /// names (needed to put aircraft on parking spots).
    ///
    /// Writes Saved Games\DCS\Scripts\Hooks\dcsm-stands.lua; DCS loads it at
    /// its next start. It only acts in dcsm export missions. --remove deletes it.
    Hook {
        #[arg(long)]
        remove: bool,
    },

    /// Forests of a map from ESA WorldCover (open land-cover data, 10 m):
    /// downloads the tiles the map needs (about 40 MB each, kept for next
    /// time) and stores the tree cover of every 50 m cell.
    ///
    /// Needs the overview and DCS's conversion to latitude/longitude
    /// (`dcsm terrain missions <map> --geo`).
    Forest { theatre: String },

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
    let saved = || jobs::saved_games(args.saved_games.clone());
    let say = &mut |text: String| println!("{text}");
    match args.command {
        TerrainCommand::Missions {
            theatre,
            step,
            tile,
            overview,
            features,
            objects,
            geo,
            everything,
            los,
            coarse_roads,
            out,
        } => {
            let saved = saved()?;
            if los {
                return Ok(jobs::los_mission(&cache, &saved, &theatre, out, say)?);
            }
            if everything {
                jobs::everything_mission(&cache, &saved, &theatre, coarse_roads, out, say)?;
                return Ok(());
            }
            if geo {
                jobs::geo_mission(&cache, &saved, &theatre, out, say)?;
                return Ok(());
            }
            if objects {
                return Ok(jobs::object_mission(&cache, &saved, &theatre, out, say)?);
            }
            if features {
                return Ok(jobs::feature_missions(
                    &cache,
                    &saved,
                    &theatre,
                    coarse_roads,
                    out,
                    say,
                )?);
            }
            let tile = match tile {
                Some(km) if km * 1000.0 >= step => km * 1000.0,
                Some(_) => bail!("--tile must be at least one --step"),
                None => export::tile_size(step),
            };
            jobs::missions(&cache, &saved, &theatre, step, tile, overview, out, say)?;
            Ok(())
        }
        TerrainCommand::Import => Ok(jobs::import(&cache, &saved()?, say)?),
        TerrainCommand::Read { theatre, step, dcs } => read(&cache, &theatre, step, dcs),
        TerrainCommand::Hook { remove } => Ok(jobs::hook(&saved()?, remove, say)?),
        TerrainCommand::Info { theatre } => info(&cache, theatre.as_deref()),
        TerrainCommand::Forest { theatre } => forest(&cache, &theatre),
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

/// Heights, road surfaces, forests, map objects and airfields from the map's
/// files.
fn read(cache: &Cache, theatre: &str, step: f64, dcs: Option<PathBuf>) -> Result<()> {
    use dcs_terrain::read::{self, Event};
    if dcs.is_none() {
        read::dcs_install(None).context("use --dcs <folder>")?;
    }
    let dir = read::terrain_dir(dcs.as_deref(), theatre)?;
    println!("reading {}", dir.display());
    let problems = read::read(cache, theatre, &dir, step, &mut |e| match e {
        Event::Report(text) => println!("{text}"),
        Event::Step { name, .. } => println!("{name} ..."),
    })?;
    if !problems.is_empty() {
        bail!("not everything could be read:\n{}", problems.join("\n"));
    }
    println!("done. Restart the editor if it is open.");
    Ok(())
}

/// Forests from ESA WorldCover.
fn forest(cache: &Cache, theatre: &str) -> Result<()> {
    use dcs_terrain::landcover;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!("no overview of {theatre} yet: run `dcsm terrain missions {theatre}` first");
    };
    let Some(geo) = cache.geo(theatre)? else {
        bail!(
            "DCS's conversion to latitude/longitude for {theatre} is missing: run the mission of \
             `dcsm terrain missions {theatre} --geo` in DCS, then `dcsm terrain import`"
        );
    };
    let tiles = landcover::tiles_for(&ov, &geo);
    // Downloads next to the terrain cache (not in it: its folders are maps).
    let dir = cache
        .root
        .parent()
        .unwrap_or(&cache.root)
        .join("worldcover");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    println!(
        "{theatre}: {} WorldCover tiles of 3 x 3 degrees (kept in {})",
        tiles.len(),
        dir.display()
    );
    let mut builder = landcover::Builder::default();
    for (n, &(lat, lon)) in tiles.iter().enumerate() {
        let name = landcover::tile_name(lat, lon);
        let path = dir.join(&name);
        let missing = dir.join(format!("{name}.none"));
        if missing.exists() {
            continue;
        }
        if !path.exists() {
            print!("[{}/{}] downloading {name} ... ", n + 1, tiles.len());
            std::io::Write::flush(&mut std::io::stdout())?;
            match download(&landcover::tile_url(lat, lon), &path)? {
                Some(bytes) => println!("{} MB", bytes / 1_000_000),
                None => {
                    // Only sea there: WorldCover has no tile.
                    println!("no tile (sea)");
                    std::fs::write(&missing, b"")?;
                    continue;
                }
            }
        }
        print!("[{}/{}] reading {name} ... ", n + 1, tiles.len());
        std::io::Write::flush(&mut std::io::stdout())?;
        let t0 = std::time::Instant::now();
        builder
            .add_tile(&path, &geo, &ov.spec)
            .with_context(|| format!("reading {}", path.display()))?;
        println!("{:.0} s", t0.elapsed().as_secs_f64());
    }
    let cover = builder.finish();
    cache.store_landcover(theatre, &cover)?;
    println!(
        "stored the tree cover of {theatre}: {} cells of 50 m with trees ({:.0} km2)\n{}",
        cover.cells(),
        cover.cells() as f64 * landcover::CELL * landcover::CELL / 1e6,
        landcover::ATTRIBUTION
    );
    Ok(())
}

/// Downloads `url` to `path` (through a temporary file): the size in
/// bytes, or `None` if there is no such file.
fn download(url: &str, path: &Path) -> Result<Option<u64>> {
    let response = match ureq::get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404 | 403)) => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("downloading {url}")),
    };
    let part = path.with_extension("part");
    let mut file =
        std::fs::File::create(&part).with_context(|| format!("creating {}", part.display()))?;
    let bytes = std::io::copy(&mut response.into_body().into_reader(), &mut file)
        .with_context(|| format!("downloading {url}"))?;
    drop(file);
    std::fs::rename(&part, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(Some(bytes))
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

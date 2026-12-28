//! `dcsm terrain`: export missions, import, queries.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use dcs_terrain::cache::Cache;
use dcs_terrain::export::{self, ExportMission, ExportSpec};
use dcs_terrain::{GridSpec, Terrain};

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
    /// are never replaced. Needs the overview (`dcsm terrain missions <map>`).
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
            let saved = saved_games(args.saved_games)?;
            if los {
                return los_mission(&cache, &saved, &theatre, out);
            }
            if everything {
                return everything_mission(&cache, &saved, &theatre, coarse_roads, out);
            }
            if geo {
                return geo_mission(&cache, &saved, &theatre, out);
            }
            if objects {
                return object_mission(&cache, &saved, &theatre, out);
            }
            if features {
                return feature_missions(&cache, &saved, &theatre, coarse_roads, out);
            }
            let tile = match tile {
                Some(km) if km * 1000.0 >= step => km * 1000.0,
                Some(_) => bail!("--tile must be at least one --step"),
                None => export::tile_size(step),
            };
            missions(&cache, &saved, &theatre, step, tile, overview, out)
        }
        TerrainCommand::Import => import(&cache, &saved_games(args.saved_games)?),
        TerrainCommand::Read { theatre, step, dcs } => read(&cache, &theatre, step, dcs),
        TerrainCommand::Hook { remove } => hook(&saved_games(args.saved_games)?, remove),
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

/// The DCS install: as given, else from the registry (standalone, then Steam's
/// uninstall entry).
fn dcs_install(given: Option<PathBuf>) -> Result<PathBuf> {
    let valid = |p: &Path| p.join("Mods").join("terrains").is_dir();
    if let Some(p) = given {
        if !valid(&p) {
            bail!("{} is not a DCS install (no Mods\\terrains)", p.display());
        }
        return Ok(p);
    }
    let keys = [
        (r"HKCU\Software\Eagle Dynamics\DCS World", "Path"),
        (r"HKCU\Software\Eagle Dynamics\DCS World OpenBeta", "Path"),
        (
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 223750",
            "InstallLocation",
        ),
    ];
    for (key, value) in keys {
        let Ok(out) = std::process::Command::new("reg")
            .args(["query", key, "/v", value])
            .output()
        else {
            break; // not Windows
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let path = text
            .lines()
            .find_map(|l| l.split_once("REG_SZ").map(|(_, p)| PathBuf::from(p.trim())));
        if let Some(p) = path.filter(|p| valid(p)) {
            return Ok(p);
        }
    }
    bail!("cannot find the DCS install: use --dcs <folder>")
}

/// Heights, road surfaces, forests and map objects from the map's files.
fn read(cache: &Cache, theatre: &str, step: f64, dcs: Option<PathBuf>) -> Result<()> {
    if step.is_nan() || step < 10.0 {
        bail!("--step must be at least 10 m");
    }
    let dir = dcs_terrain::landscape::terrain_dir(&dcs_install(dcs)?, theatre)?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!(
            "no overview of {theatre} yet: run the mission of `dcsm terrain missions {theatre}` \
             in DCS (a few minutes), then `dcsm terrain import`"
        );
    };
    println!("reading {}", dir.display());
    let t0 = std::time::Instant::now();
    // Separate files: if one no longer fits what dcsm knows (a DCS update),
    // the other still helps.
    let objects = read_objects(cache, theatre, &dir);
    match &objects {
        Ok(text) => println!("{text} ({:.0} s)", t0.elapsed().as_secs_f64()),
        Err(e) => println!("map objects: not read: {e}"),
    }
    let airfields = dcs_terrain::airfields::read(&dir).and_then(|a| {
        cache.store_airfields(theatre, &a)?;
        Ok(a)
    });
    match &airfields {
        Ok(a) => println!(
            "airfields and helipads: {} with {} runways and {} parking stands",
            a.len(),
            a.iter().map(|a| a.runways.len()).sum::<usize>(),
            a.iter()
                .flat_map(|a| &a.stands)
                .filter(|s| !s.is_runway_end())
                .count()
        ),
        Err(e) => println!("airfields: not read: {e}"),
    }
    let airfields = airfields.map(|_| ());
    let t0 = std::time::Instant::now();
    let lines = dcs_terrain::roadnet::read(&dir).and_then(|l| {
        cache.store_lines(theatre, &l)?;
        Ok(l)
    });
    match &lines {
        Ok(l) => {
            let count = |k| l.iter().filter(|l| l.kind == k).count();
            println!(
                "road lines: {}, railway lines: {} ({:.0} s)",
                count(dcs_terrain::features::LineKind::Road),
                count(dcs_terrain::features::LineKind::Railway),
                t0.elapsed().as_secs_f64()
            );
        }
        Err(e) => println!("road lines: not read: {e}"),
    }
    let lines = lines.map(|_| ());
    let t0 = std::time::Instant::now();
    let mesh = dcs_terrain::mesh::Mesh::open(&dir)?;
    let cover = mesh.cover()?;
    cache.store_cover(theatre, &cover)?;
    let cell = dcs_terrain::landcover::CELL;
    let (roads, rails) = cover.roads.count();
    println!(
        "forests: {:.0} km2 with trees; roads: {:.1} million, railways: {:.1} million squares of 10 m ({:.0} s)",
        cover.forest.cells() as f64 * cell * cell / 1e6,
        roads as f64 / 1e6,
        rails as f64 / 1e6,
        t0.elapsed().as_secs_f64()
    );
    drop(cover);
    let tiles = export::plan_tiles(&ov, step, export::tile_size(step));
    let have = cache.grid_files(theatre)?;
    let missing: Vec<&GridSpec> = tiles
        .iter()
        .filter(|t| !have.iter().any(|(g, _)| covers(g, t)))
        .collect();
    println!(
        "heights at {step} m: {} of {} tiles to read, the others are there already",
        missing.len(),
        tiles.len()
    );
    for (n, spec) in missing.iter().enumerate() {
        let t0 = std::time::Instant::now();
        cache.store_grid(theatre, &mesh.grid(**spec)?)?;
        println!(
            "[{}/{}] x {:.0} km, z {:.0} km ({:.0} s)",
            n + 1,
            missing.len(),
            spec.x0 / 1000.0,
            spec.z0 / 1000.0,
            t0.elapsed().as_secs_f64()
        );
    }
    println!("done. Restart the editor if it is open.");
    airfields.context("reading the airfields")?;
    lines.context("reading the road lines")?;
    objects.map(|_| ()).context("reading the map objects")
}

/// Map objects, their sizes and the trees from the map's scene file.
fn read_objects(cache: &Cache, theatre: &str, dir: &Path) -> Result<String> {
    let scene = dcs_terrain::scene::Scene::open(dir)?;
    let sizes = scene.sizes();
    cache.store_sizes(theatre, &sizes)?;
    let models = dcs_terrain::models::read(dir)?;
    let (features, mut trees) = scene.objects(&models, export::OBJECT_CELL)?;
    cache.store_placed(theatre, &features)?;
    let total = trees.total();
    // An export of the trees stays.
    if cache.objects(theatre)?.is_none() {
        trees.theatre = theatre.to_owned();
        cache.store_objects(&trees)?;
    }
    Ok(format!(
        "map objects: {} of {} types; trees: {:.1} million; sizes: {} types",
        features.objects.len(),
        features.types.len(),
        total as f64 / 1e6,
        sizes.len()
    ))
}

/// Whether grid `g` has all of tile `t`, as fine or finer.
fn covers(g: &GridSpec, t: &GridSpec) -> bool {
    g.step <= t.step && g.x0 <= t.x0 && g.z0 <= t.z0 && g.x1() >= t.x1() && g.z1() >= t.z1()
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

/// Everything after the overview in one mission.
fn everything_mission(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    coarse_roads: bool,
    out: Option<PathBuf>,
) -> Result<()> {
    let out_dir = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let exports = export_dir(saved);
    std::fs::create_dir_all(&exports).with_context(|| format!("creating {}", exports.display()))?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!(
            "no overview of {theatre} yet: run the mission of `dcsm terrain missions {theatre}` \
             (a few minutes), `dcsm terrain import`, then this again"
        );
    };
    let step = 100.0;
    let all_heights = export::plan_tiles(&ov, step, export::tile_size(step));
    let all_features = export::plan_tiles(&ov, export::FEATURE_STEP, export::FEATURE_TILE);
    if all_heights.is_empty() {
        bail!("the overview of {theatre} has no land");
    }
    // What a run before already did is left out.
    let grids = cache.grid_files(theatre)?;
    let heights: Vec<GridSpec> = all_heights
        .iter()
        .filter(|t| !grids.iter().any(|(g, _)| covers(g, t)))
        .copied()
        .collect();
    let mut features = Vec::new();
    for t in &all_features {
        if !cache.has_features_tile(theatre, t)? {
            features.push(*t);
        }
    }
    let geo = cache.geo(theatre)?.is_none();
    let objects = cache.objects(theatre)?.is_none();
    if heights.is_empty() && features.is_empty() && !geo && !objects {
        println!("everything of {theatre} is exported already");
        return Ok(());
    }
    let mut mission = ExportMission::everything(
        theatre, &ov.spec, &heights, &features, geo, objects, &exports,
    );
    for j in &mut mission.jobs {
        j.fine_roads &= !coarse_roads;
        j.roads &= !cache.has_lines(theatre);
    }
    let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
    mission
        .mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    let seconds = mission.estimated_seconds().unwrap_or(0.0);
    let part = |which: &dyn Fn(&ExportSpec) -> bool| {
        mission
            .jobs
            .iter()
            .filter(|j| which(j))
            .filter_map(ExportSpec::estimated_seconds)
            .sum::<f64>()
            / 3600.0
            + 0.0 // not -0.0 for none
    };
    println!(
        "wrote {}\n\
         It exports {}{} of {} height tiles at 100 m, {} of {} map feature tiles{}: up to about {:.1} h (heights {:.1} h, features at \
         most {:.1} h, likely much less, objects {:.1} h). A stopped run keeps the jobs it \
         finished. Then run `dcsm terrain import`{}.",
        path.display(),
        if geo {
            "the latitude/longitude conversion, "
        } else {
            ""
        },
        heights.len(),
        all_heights.len(),
        features.len(),
        all_features.len(),
        if objects {
            " and all map objects by id"
        } else {
            ""
        },
        seconds / 3600.0,
        part(&|j| matches!(j.area, export::Area::Grid(_)) && !j.features),
        part(&|j| j.features),
        part(&|j| matches!(j.area, export::Area::Ids { .. })),
        if cache.has_dcs_forest(theatre) {
            String::new()
        } else {
            format!(" and `dcsm terrain forest {theatre}`")
        },
    );
    Ok(())
}

/// The mission for DCS's conversion to latitude/longitude, over the overview.
fn geo_mission(cache: &Cache, saved: &Path, theatre: &str, out: Option<PathBuf>) -> Result<()> {
    let out_dir = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let exports = export_dir(saved);
    std::fs::create_dir_all(&exports).with_context(|| format!("creating {}", exports.display()))?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!("no overview of {theatre} yet: run `dcsm terrain missions {theatre}` first");
    };
    let spec = ExportSpec::geo(theatre, &ov.spec, &exports);
    let path = out_dir.join(format!("dcsm-terrain {}.miz", spec.stem));
    spec.mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    println!(
        "wrote {}\nIt takes a few seconds. Then run `dcsm terrain import`.",
        path.display()
    );
    Ok(())
}

/// The line of sight check: from the highest 100 m grid point of the map
/// and of each quarter of it, and from one point at middle height.
fn los_mission(cache: &Cache, saved: &Path, theatre: &str, out: Option<PathBuf>) -> Result<()> {
    let out_dir = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let exports = export_dir(saved);
    std::fs::create_dir_all(&exports).with_context(|| format!("creating {}", exports.display()))?;
    let terrain = Terrain::load(&cache.root, theatre)?;
    let Some(ov) = terrain.overview()? else {
        bail!("no overview of {theatre} yet: run `dcsm terrain missions {theatre}` first");
    };
    // Land points of the overview inside a 100 m grid, 30 km from its edges.
    let fine: Vec<GridSpec> = terrain
        .specs()
        .into_iter()
        .filter(|s| s.step <= 100.0)
        .collect();
    let margin = 30_000.0;
    let s = &ov.spec;
    let mut points = Vec::new();
    for i in 0..s.nx {
        for j in 0..s.nz {
            let (x, z) = (s.x0 + i as f64 * s.step, s.z0 + j as f64 * s.step);
            let inside = fine.iter().any(|g| {
                x - margin >= g.x0
                    && x + margin <= g.x1()
                    && z - margin >= g.z0
                    && z + margin <= g.z1()
            });
            if inside && ov.surface(x, z) == Some(dcs_terrain::Surface::Land) {
                points.push((x, z, terrain.height(x, z)?.unwrap_or(0.0)));
            }
        }
    }
    if points.is_empty() {
        bail!("no 100 m terrain of {theatre} yet: run its tile missions first");
    }
    let (cx, cz) = (
        points.iter().map(|p| p.0).sum::<f64>() / points.len() as f64,
        points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64,
    );
    let highest = |f: &dyn Fn(&(f64, f64, f64)) -> bool| {
        points
            .iter()
            .filter(|p| f(p))
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .map(|p| [p.0, p.1])
    };
    let mut observers: Vec<[f64; 2]> = [
        highest(&|_| true),
        highest(&|p| p.0 >= cx && p.1 >= cz),
        highest(&|p| p.0 >= cx && p.1 < cz),
        highest(&|p| p.0 < cx && p.1 >= cz),
        highest(&|p| p.0 < cx && p.1 < cz),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut by_height = points.clone();
    by_height.sort_by(|a, b| a.2.total_cmp(&b.2));
    let mid = by_height[by_height.len() / 2];
    observers.push([mid.0, mid.1]);
    observers.dedup();
    let spec = ExportSpec::visibility(theatre, observers, &exports);
    let path = out_dir.join(format!("dcsm-terrain {}.miz", spec.stem));
    spec.mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    println!(
        "wrote {}
It takes a minute or two. Then run `dcsm terrain import`.",
        path.display()
    );
    Ok(())
}

/// The mission for all map objects of a map by id.
fn object_mission(cache: &Cache, saved: &Path, theatre: &str, out: Option<PathBuf>) -> Result<()> {
    // Map object ids start where the features export found the first one.
    let features = cache.features(theatre)?;
    let Some(lowest) = features.objects.iter().map(|o| o.id).min() else {
        bail!(
            "no map features of {theatre} yet: run the missions of \
             `dcsm terrain missions {theatre} --features` and import them first"
        );
    };
    let first = lowest.saturating_sub(export::OBJECT_IDS_MARGIN);
    let out_dir = out.unwrap_or_else(|| saved.join("Missions").join("dcsm-terrain").join(theatre));
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let exports = export_dir(saved);
    std::fs::create_dir_all(&exports).with_context(|| format!("creating {}", exports.display()))?;
    let spec = ExportSpec::objects(theatre, first, &exports);
    let path = out_dir.join(format!("dcsm-terrain {}.miz", spec.stem));
    spec.mission()?
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    println!(
        "wrote {}\nIt looks up every map object id (trees too) and takes about {} min. \
         Then run `dcsm terrain import`.",
        path.display(),
        (spec.estimated_seconds().unwrap_or(0.0) / 60.0).ceil()
    );
    Ok(())
}

/// Missions for the map features of a map, from its overview.
fn feature_missions(
    cache: &Cache,
    saved: &Path,
    theatre: &str,
    coarse_roads: bool,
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
    let write = |mission: &mut ExportMission| -> Result<()> {
        for j in &mut mission.jobs {
            j.fine_roads &= !coarse_roads;
            j.roads &= !cache.has_lines(theatre);
        }
        let path = out_dir.join(format!("dcsm-terrain {}.miz", mission.stem));
        mission
            .mission()?
            .save(&path)
            .with_context(|| format!("writing {}", path.display()))
    };
    for g in &tiles {
        write(&mut ExportMission::single(ExportSpec::features(
            theatre, *g, &exports,
        )))?;
    }
    let mut all = ExportMission::all_features(theatre, &tiles, &exports);
    write(&mut all)?;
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
        if dcs_terrain::geo::is_geo(&text) {
            match dcs_terrain::geo::parse(&text) {
                Ok(geo) => {
                    cache
                        .store_geo(&geo)
                        .with_context(|| format!("storing {name}"))?;
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    let (g, l) = (&geo.grid, &geo.ll_grid);
                    println!(
                        "imported {name}: {} (latitude/longitude of {} map points, map points of {} latitudes/longitudes, {:.1}..{:.1} N, {:.1}..{:.1} E)",
                        geo.theatre,
                        g.nx * g.nz,
                        l.nlat * l.nlon,
                        l.lat0,
                        l.lat0 + (l.nlat - 1) as f64 * l.step,
                        l.lon0,
                        l.lon0 + (l.nlon - 1) as f64 * l.step,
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
        if dcs_terrain::los::is_check(&text) {
            let result = dcs_terrain::los::parse_check(&text)
                .map_err(anyhow::Error::msg)
                .and_then(|check| {
                    let terrain = Terrain::load(&cache.root, &check.theatre)?;
                    Ok((
                        check.theatre.clone(),
                        dcs_terrain::los::compare(&terrain, &check)?,
                    ))
                });
            match result {
                Ok((theatre, models)) => {
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    println!(
                        "checked  {name}: {theatre}, the editor's line of sight against DCS's:"
                    );
                    for a in &models {
                        let pct = |n: usize| 100.0 * n as f64 / a.checks.max(1) as f64;
                        println!(
                            "         {:<7} {:5.1}% agree ({} checks; only DCS sees {}, only the editor {}; {} of them by more than 10 m)",
                            a.model,
                            pct(a.agree),
                            a.checks,
                            a.only_dcs,
                            a.only_model,
                            a.clear
                        );
                    }
                    imported += 1;
                }
                Err(e) => {
                    println!("skipped  {name}: {e}");
                    skipped += 1;
                }
            }
            continue;
        }
        if dcs_terrain::objects::is_objects(&text) {
            match dcs_terrain::objects::parse(&text) {
                Ok(counts) => {
                    cache
                        .store_objects(&counts)
                        .with_context(|| format!("storing {name}"))?;
                    std::fs::remove_file(&path)
                        .with_context(|| format!("deleting {}", path.display()))?;
                    let total = |trees: bool| -> u64 {
                        counts
                            .types
                            .iter()
                            .filter(|(t, _)| dcs_terrain::objects::is_tree(t) == trees)
                            .map(|(_, c)| c.values().map(|&n| u64::from(n)).sum::<u64>())
                            .sum()
                    };
                    let tree_types: Vec<&str> = counts
                        .types
                        .keys()
                        .filter(|t| dcs_terrain::objects::is_tree(t))
                        .map(String::as_str)
                        .collect();
                    println!(
                        "imported {name}: {} ({} map objects of {} types: {} trees of {} types ({}), {} others)",
                        counts.theatre,
                        counts.total(),
                        counts.types.len(),
                        total(true),
                        tree_types.len(),
                        tree_types.join(", "),
                        total(false),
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

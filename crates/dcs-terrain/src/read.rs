//! Reading a whole map from the user's DCS install into the cache, and
//! whether that is needed (again).
//!
//! `<root>/<theatre>/read.txt` records what was read:
//!
//! ```text
//! version 1                       (of this reader)
//! file <bytes> <mtime> <path>     (the map's files, as they were)
//! grid <name>                     (height grids from the mesh, not exports;
//!                                 also the overview)
//! trees                           (the tree counts are from the scene file)
//! partial                         (some part could not be read)
//! ```
//!
//! So a changed map is read again, with the heights read before, while what
//! DCS exported stays.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use crate::cache::{Cache, OVERVIEW, grid_file_name};
use crate::landscape::{self, files_in};
use crate::{GridSpec, Result, Terrain, export, invalid};

const FILE: &str = "read.txt";
/// Raise this when the reader finds more, or reads something better: maps
/// read before are then offered again.
const VERSION: u32 = 1;

/// Step of the heights by default, in metres (the mesh has a point about
/// every 50 m).
pub const DEFAULT_STEP: f64 = 100.0;
/// Step of the overview, as DCS exports it.
const OVERVIEW_STEP: f64 = 1000.0;

/// Whether a map's files are in the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Never read, or not to the end.
    Unread,
    /// The map's files changed since.
    Changed,
    /// Read by an earlier dcsm that read less.
    OldReader,
    /// Read, except for parts that this dcsm cannot read.
    Partial,
    Current,
}

/// What happens while reading.
pub enum Event<'a> {
    /// `name` starts; about `share` (0 to 1) of the time is over.
    Step { name: &'a str, share: f64 },
    /// A result, for people.
    Report(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Stamp {
    version: u32,
    files: Vec<String>,
    grids: BTreeSet<String>,
    trees: bool,
    partial: bool,
}

impl Stamp {
    fn load(dir: &Path) -> Result<Option<Stamp>> {
        let text = match std::fs::read_to_string(dir.join(FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut s = Stamp::default();
        for l in text.lines() {
            match l.split_once(' ').unwrap_or((l, "")) {
                ("version", v) => s.version = v.parse().unwrap_or(0),
                ("file", f) => s.files.push(f.to_owned()),
                ("grid", g) => {
                    s.grids.insert(g.to_owned());
                }
                ("trees", _) => s.trees = true,
                ("partial", _) => s.partial = true,
                _ => {}
            }
        }
        Ok(Some(s))
    }

    fn store(&self, dir: &Path) -> Result<()> {
        let mut t = format!("version {}\n", self.version);
        for f in &self.files {
            t += &format!("file {f}\n");
        }
        for g in &self.grids {
            t += &format!("grid {g}\n");
        }
        if self.trees {
            t += "trees\n";
        }
        if self.partial {
            t += "partial\n";
        }
        crate::write_file(&dir.join(FILE), t.as_bytes())
    }

    /// What a read before there were stamps left behind: the grids and trees
    /// written after the sizes, the first file such a read wrote.
    fn guess(cache: &Cache, theatre: &str, dir: &Path) -> Result<Stamp> {
        let mut s = Stamp::default();
        let Some(start) = modified(&dir.join(crate::scene::SIZES)) else {
            return Ok(s);
        };
        let after = |p: &Path| modified(p).is_some_and(|t| t >= start);
        for (_, path) in cache.grid_files(theatre)? {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name != OVERVIEW && after(&path) {
                s.grids.insert(name.into_owned());
            }
        }
        s.trees = after(&dir.join(crate::objects::FILE));
        Ok(s)
    }
}

/// An export replaced a height grid: it is not from the mesh any more.
pub(crate) fn exported_grid(dir: &Path, name: &str) -> Result<()> {
    match Stamp::load(dir)? {
        Some(mut s) if s.grids.contains(name) => {
            s.grids.remove(name);
            s.store(dir)
        }
        _ => Ok(()),
    }
}

/// An export replaced the tree counts.
pub(crate) fn exported_trees(dir: &Path) -> Result<()> {
    match Stamp::load(dir)? {
        Some(mut s) if s.trees => {
            s.trees = false;
            s.store(dir)
        }
        _ => Ok(()),
    }
}

/// Seconds since 1970 of a file's last change.
fn modified(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// The files of a map that are read.
fn sources(terrain: &Path) -> Result<Vec<PathBuf>> {
    let mut all = Vec::new();
    for (folder, ext) in [
        ("Surface", "surface5"),
        ("Scenes", "scn5"),
        ("roads", "rn4"),
        ("AirfieldsTaxiways", "rn4"),
    ] {
        all.extend(files_in(terrain, folder, ext)?);
    }
    Ok(all)
}

/// Size, time and path of each file.
fn fingerprint(terrain: &Path, files: &[PathBuf]) -> Result<Vec<String>> {
    files
        .iter()
        .map(|p| {
            let len = std::fs::metadata(p)?.len();
            let name = p.strip_prefix(terrain).unwrap_or(p);
            let time = modified(p).unwrap_or(0);
            Ok(format!("{len} {time} {}", name.display()))
        })
        .collect()
}

/// Whether the files of map folder `terrain` are in the cache as they are now.
pub fn state(cache: &Cache, theatre: &str, terrain: &Path) -> Result<State> {
    let dir = cache.dir(theatre)?;
    let files = sources(terrain)?;
    let Some(s) = Stamp::load(&dir)? else {
        // Read before there were stamps?
        let Some(read) = modified(&dir.join(crate::cache::AIRFIELDS)) else {
            return Ok(State::Unread);
        };
        let newer = files.iter().any(|f| modified(f).is_some_and(|t| t > read));
        return Ok(if newer {
            State::Changed
        } else {
            State::Current
        });
    };
    Ok(if s.files.is_empty() {
        State::Unread
    } else if s.files != fingerprint(terrain, &files)? {
        State::Changed
    } else if s.version != VERSION {
        State::OldReader
    } else if s.partial {
        State::Partial
    } else {
        State::Current
    })
}

/// The DCS install: `given`, or the one in the Windows registry.
pub fn dcs_install(given: Option<&Path>) -> Result<PathBuf> {
    let valid = |p: &Path| p.join("Mods").join("terrains").is_dir();
    if let Some(p) = given {
        if !valid(p) {
            return Err(invalid(format!(
                "{} is not a DCS install (no Mods\\terrains)",
                p.display()
            )));
        }
        return Ok(p.to_owned());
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
        let mut cmd = std::process::Command::new("reg");
        cmd.args(["query", key, "/v", value]);
        #[cfg(windows)]
        {
            // No console window flashing up from the editor.
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let Ok(out) = cmd.output() else {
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
    Err(invalid("cannot find the DCS install"))
}

/// Reads the map in folder `terrain` into the cache: an overview, if DCS
/// exported none, map objects, airfields, roads and railways, forests, road
/// surfaces, and heights every `step` metres where no export has them. Returns the parts that could not be read
/// (a DCS update may change a file's format; the others still help).
pub fn read(
    cache: &Cache,
    theatre: &str,
    terrain: &Path,
    step: f64,
    on: &mut dyn FnMut(Event),
) -> Result<Vec<String>> {
    if step.is_nan() || step < 10.0 {
        return Err(invalid("the step must be at least 10 m"));
    }
    let dir = cache.dir(theatre)?;
    // Before reading: a change while reading is then seen next time.
    let files = fingerprint(terrain, &sources(terrain)?)?;
    std::fs::create_dir_all(&dir)?;
    let mut old = match Stamp::load(&dir)? {
        Some(s) => s,
        None => {
            // Stored without files, so that a first read that is interrupted
            // is not taken for an old one that ended.
            let s = Stamp::guess(cache, theatre, &dir)?;
            s.store(&dir)?;
            s
        }
    };
    let changed = old.files != files || old.version != VERSION;
    let mut problems = Vec::new();
    let mut mesh = None;
    let has_overview = dir.join("grids").join(OVERVIEW).is_file();
    if !has_overview || (changed && old.grids.contains(OVERVIEW)) {
        on(Event::Step {
            name: "overview",
            share: 0.0,
        });
        // First, so that it is not taken for an export.
        old.grids.insert(OVERVIEW.to_owned());
        old.store(&dir)?;
        let t0 = Instant::now();
        let made = crate::mesh::Mesh::open(terrain).and_then(|m| {
            cache.store_overview(theatre, &m.grid(m.extent(OVERVIEW_STEP))?)?;
            Ok(m)
        });
        match made {
            Ok(m) => {
                mesh = Some(m);
                let secs = t0.elapsed().as_secs_f64();
                on(Event::Report(format!("overview ({secs:.0} s)")));
            }
            Err(e) => {
                let text = format!("overview: not read: {e}");
                on(Event::Report(text.clone()));
                problems.push(text);
            }
        }
    }
    let tiles = match Terrain::load(&cache.root, theatre)?.overview()? {
        Some(ov) => export::plan_tiles(&ov, step, export::tile_size(step)),
        None => Vec::new(),
    };
    let mut have = cache.grid_files(theatre)?;
    have.retain(|(_, p)| !p.ends_with(OVERVIEW));
    let name = |p: &Path| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    // Heights read before from other files, and those not there yet.
    let mut grids: Vec<GridSpec> = have
        .iter()
        .filter(|(_, p)| changed && old.grids.contains(&name(p)))
        .map(|(g, _)| *g)
        .collect();
    let missing = tiles
        .iter()
        .filter(|t| !have.iter().any(|(g, _)| covers(g, t)))
        .count();
    grids.extend(
        tiles
            .iter()
            .filter(|t| !have.iter().any(|(g, _)| covers(g, t))),
    );

    // About how long the parts take, in height tiles: where each starts, and
    // where the heights do.
    const STARTS: [usize; 4] = [0, 45, 45, 50];
    const HEIGHTS: usize = 80;
    let share = |at: usize| at as f64 / (HEIGHTS + grids.len()) as f64;
    let mut part = |n: usize,
                    label: &str,
                    on: &mut dyn FnMut(Event),
                    f: &mut dyn FnMut() -> Result<String>| {
        on(Event::Step {
            name: label,
            share: share(STARTS[n]),
        });
        let t0 = Instant::now();
        match f() {
            Ok(text) => on(Event::Report(format!(
                "{text} ({:.0} s)",
                t0.elapsed().as_secs_f64()
            ))),
            Err(e) => {
                let text = format!("{label}: not read: {e}");
                on(Event::Report(text.clone()));
                problems.push(text);
            }
        }
    };
    let mut trees = old.trees;
    part(0, "map objects", on, &mut || {
        let (text, own) = objects(cache, theatre, terrain, old.trees)?;
        trees = own;
        if own != old.trees {
            Stamp {
                trees: own,
                ..old.clone()
            }
            .store(&dir)?;
        }
        Ok(text)
    });
    part(1, "airfields", on, &mut || {
        airfields(cache, theatre, terrain)
    });
    part(2, "roads", on, &mut || lines(cache, theatre, terrain));
    part(3, "forests", on, &mut || {
        let m = match mesh.take() {
            Some(m) => m,
            None => crate::mesh::Mesh::open(terrain)?,
        };
        let text = cover(cache, theatre, &m)?;
        mesh = Some(m);
        Ok(text)
    });

    let mut stamp = Stamp {
        version: VERSION,
        files: Vec::new(),
        grids: old.grids,
        trees,
        partial: false,
    };
    if let Some(mesh) = mesh {
        on(Event::Report(format!(
            "heights: {missing} tiles missing, {} to read again",
            grids.len() - missing
        )));
        // First, so that grids of an interrupted read are known as the mesh's.
        stamp.grids.extend(grids.iter().map(grid_file_name));
        stamp.store(&dir)?;
        for (n, spec) in grids.iter().enumerate() {
            on(Event::Step {
                name: &format!("heights, {} of {}", n + 1, grids.len()),
                share: share(HEIGHTS + n),
            });
            cache.store_grid(theatre, &mesh.grid(*spec)?)?;
        }
    }
    if problems.len() >= STARTS.len() {
        return Err(invalid(problems.join("\n")));
    }
    stamp.files = files;
    stamp.partial = !problems.is_empty();
    stamp.store(&dir)?;
    Ok(problems)
}

/// Map objects, their sizes and the trees. Exported trees stay; returns
/// whether the stored ones are from the scene file.
fn objects(
    cache: &Cache,
    theatre: &str,
    terrain: &Path,
    own_trees: bool,
) -> Result<(String, bool)> {
    let scene = crate::scene::Scene::open(terrain)?;
    let sizes = scene.sizes();
    let models = crate::models::read(terrain)?;
    let (features, mut trees) = scene.objects(&models, export::OBJECT_CELL)?;
    cache.store_sizes(theatre, &sizes)?;
    cache.store_placed(theatre, &features)?;
    let total = trees.total();
    let own = own_trees || cache.objects(theatre)?.is_none();
    if own {
        trees.theatre = theatre.to_owned();
        // Not `store_objects`: that is for exports.
        crate::objects::store(&cache.dir(theatre)?, &trees)?;
    }
    let text = format!(
        "map objects: {} of {} types; trees: {:.1} million; sizes: {} types",
        features.objects.len(),
        features.types.len(),
        total as f64 / 1e6,
        sizes.len()
    );
    Ok((text, own))
}

fn airfields(cache: &Cache, theatre: &str, terrain: &Path) -> Result<String> {
    let a = crate::airfields::read(terrain)?;
    cache.store_airfields(theatre, &a)?;
    Ok(format!(
        "airfields and helipads: {} with {} runways and {} parking stands",
        a.len(),
        a.iter().map(|a| a.runways.len()).sum::<usize>(),
        a.iter()
            .flat_map(|a| &a.stands)
            .filter(|s| !s.is_runway_end())
            .count()
    ))
}

fn lines(cache: &Cache, theatre: &str, terrain: &Path) -> Result<String> {
    use crate::features::LineKind;
    let l = crate::roadnet::read(terrain)?;
    cache.store_lines(theatre, &l)?;
    let count = |k| l.iter().filter(|l| l.kind == k).count();
    Ok(format!(
        "road lines: {}, railway lines: {}",
        count(LineKind::Road),
        count(LineKind::Railway)
    ))
}

fn cover(cache: &Cache, theatre: &str, mesh: &crate::mesh::Mesh) -> Result<String> {
    let cover = mesh.cover()?;
    cache.store_cover(theatre, &cover)?;
    let cell = crate::landcover::CELL;
    let (roads, rails) = cover.roads.count();
    Ok(format!(
        "forests: {:.0} km2 with trees; roads: {:.1} million, railways: {:.1} million squares of 10 m",
        cover.forest.cells() as f64 * cell * cell / 1e6,
        roads as f64 / 1e6,
        rails as f64 / 1e6
    ))
}

/// Whether grid `g` has all of tile `t`, as fine or finer.
pub fn covers(g: &GridSpec, t: &GridSpec) -> bool {
    g.step <= t.step && g.x0 <= t.x0 && g.z0 <= t.z0 && g.x1() >= t.x1() && g.z1() >= t.z1()
}

/// The folder of `theatre` in the DCS install (`given`, or the registry's).
pub fn terrain_dir(given: Option<&Path>, theatre: &str) -> Result<PathBuf> {
    landscape::terrain_dir(&dcs_install(given)?, theatre)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Grid;

    #[test]
    fn states() {
        let root = std::env::temp_dir().join(format!("dcsm-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let terrain = root.join("dcs");
        let surface = terrain.join("Surface").join("a.surface5");
        std::fs::create_dir_all(surface.parent().unwrap()).unwrap();
        std::fs::write(&surface, b"one").unwrap();
        let cache = Cache::new(root.join("cache"));
        let dir = cache.dir("Test").unwrap();
        let state = || super::state(&cache, "Test", &terrain).unwrap();
        assert_eq!(state(), State::Unread);
        std::fs::create_dir_all(&dir).unwrap();
        // Read before there were stamps.
        std::fs::write(dir.join(crate::cache::AIRFIELDS), b"").unwrap();
        assert_eq!(state(), State::Current);

        let files = fingerprint(&terrain, &sources(&terrain).unwrap()).unwrap();
        assert_eq!(files.len(), 1);
        let mut s = Stamp {
            version: VERSION,
            files,
            grids: ["a.grid".to_owned(), "b.grid".to_owned()].into(),
            trees: true,
            partial: false,
        };
        s.store(&dir).unwrap();
        assert_eq!(Stamp::load(&dir).unwrap().as_ref(), Some(&s));
        assert_eq!(state(), State::Current);
        s.partial = true;
        s.store(&dir).unwrap();
        assert_eq!(state(), State::Partial);
        s.version = 0;
        s.store(&dir).unwrap();
        assert_eq!(state(), State::OldReader);
        std::fs::write(&surface, b"another").unwrap();
        assert_eq!(state(), State::Changed);
        // Interrupted.
        s.files.clear();
        s.store(&dir).unwrap();
        assert_eq!(state(), State::Unread);

        // Exports take their data out of the reader's hands.
        exported_grid(&dir, "a.grid").unwrap();
        exported_trees(&dir).unwrap();
        let s = Stamp::load(&dir).unwrap().unwrap();
        assert!(!s.trees && !s.grids.contains("a.grid") && s.grids.contains("b.grid"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_interrupted_first_read_is_unread() {
        let root = std::env::temp_dir().join(format!("dcsm-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let terrain = root.join("dcs");
        std::fs::create_dir_all(terrain.join("Surface")).unwrap();
        std::fs::write(terrain.join("Surface").join("a.surface5"), b"damaged").unwrap();
        let cache = Cache::new(root.join("cache"));
        let dir = cache.dir("Test").unwrap();
        std::fs::create_dir_all(dir.join("grids")).unwrap();
        let overview = Grid {
            spec: GridSpec {
                x0: 0.0,
                z0: 0.0,
                step: 1000.0,
                nx: 2,
                nz: 2,
            },
            heights: vec![10.0; 4],
            surface: vec![1; 4],
        };
        let bytes = crate::cache::encode_grid(&overview).unwrap();
        std::fs::write(dir.join("grids/overview.grid"), bytes).unwrap();
        let state = || super::state(&cache, "Test", &terrain).unwrap();
        // Looks at the state at each step, as if it ended there.
        let mut steps = 0;
        let result = read(&cache, "Test", &terrain, 100.0, &mut |e| {
            if let Event::Step { .. } = e {
                std::fs::write(dir.join(crate::cache::AIRFIELDS), b"").unwrap();
                assert_eq!(state(), State::Unread);
                steps += 1;
            }
        });
        assert!(result.is_err() && steps == 4);
        assert_eq!(state(), State::Unread);

        // The same for a map of which nothing is known.
        std::fs::remove_dir_all(&dir).unwrap();
        let mut names = Vec::new();
        let result = read(&cache, "Test", &terrain, 100.0, &mut |e| {
            if let Event::Step { name, .. } = e {
                names.push(name.to_owned());
            }
        });
        let e = result.unwrap_err().to_string();
        assert!(e.contains("overview: not read"), "{e}");
        assert_eq!(names[0], "overview");
        assert_eq!(state(), State::Unread);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn guesses_what_an_earlier_read_wrote() {
        let root = std::env::temp_dir().join(format!("dcsm-guess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cache = Cache::new(&root);
        let dir = cache.dir("Test").unwrap();
        let grid = |x0: f64| Grid {
            spec: GridSpec {
                x0,
                z0: 0.0,
                step: 100.0,
                nx: 2,
                nz: 2,
            },
            heights: vec![0.0; 4],
            surface: vec![1; 4],
        };
        let age = |p: PathBuf, secs: u64| {
            let f = std::fs::File::options().write(true).open(p).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs))
                .unwrap();
        };
        cache.store_grid("Test", &grid(0.0)).unwrap();
        cache.store_grid("Test", &grid(1000.0)).unwrap();
        age(
            dir.join("grids").join(grid_file_name(&grid(0.0).spec)),
            1000,
        );
        // Without a read, everything is an export.
        assert_eq!(
            Stamp::guess(&cache, "Test", &dir).unwrap(),
            Stamp::default()
        );
        std::fs::write(dir.join(crate::scene::SIZES), b"").unwrap();
        age(dir.join(crate::scene::SIZES), 500);
        let s = Stamp::guess(&cache, "Test", &dir).unwrap();
        assert_eq!(
            s.grids.into_iter().collect::<Vec<_>>(),
            [grid_file_name(&grid(1000.0).spec)]
        );
        assert!(!s.trees);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

//! The satellite image of a map, from its files in the DCS install.
//!
//! Most maps have it as `clipmaps/colortexture/<resolution>/*.clipmap`, each
//! file a block of square tiles, in several sizes of pixel:
//!
//! - header: `u32` version (3, 4), `f32` metres per pixel, `u32` pixels along
//!   a side of a tile, 4 unknown bytes, `bc1` or `bc3`, 1 unknown byte, `u32`
//!   levels;
//! - per level, each with pixels twice as large: `u32` unknown, `i32` first
//!   tile north and east (counted from the map's origin), `u32` pixels, `u32`
//!   rows; per row `u32` tiles, per tile `u32` whether it is there and `u64`
//!   where in the file;
//! - a tile: `u32` length, then the texture blocks, compressed with zlib.
//!
//! The Caucasus has `VirtualTextures/colortexture.vti`, which lists the
//! areas of the images in `vfstextures/LandTexturesSummer.zip` (`.dds`).
//!
//! The finest clipmaps (1 m) are left out: they have only the bare soil, with
//! roads, fields and runways drawn over it in the game. The coarser ones show
//! them all.
//!
//! In all of them the columns of a tile go north and its rows east.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::{Result, invalid};

const CLIPMAPS: &str = "clipmaps/colortexture";
const INDEX: &str = "VirtualTextures/colortexture.vti";
const IMAGES: &str = "vfstextures/LandTexturesSummer.zip";

/// Finest pixels used, metres.
const FINEST: f32 = 2.5;

/// Smallest side of an image.
const MIN_SIZE: usize = 64;

/// Whether a map (its folder) has a satellite image that can be read.
pub fn available(terrain: &Path) -> bool {
    terrain.join(CLIPMAPS).is_dir()
        || (terrain.join(INDEX).is_file() && terrain.join(IMAGES).is_file())
}

/// A map's satellite image.
pub struct Satellite {
    /// From the finest to the coarsest.
    layers: Vec<Layer>,
    tables: Mutex<HashMap<PathBuf, Arc<Vec<Level>>>>,
    zip: Option<Mutex<zip::ZipArchive<BufReader<File>>>>,
}

/// Tiles of one size, side by side.
struct Layer {
    /// Metres per pixel.
    pixel: f64,
    /// Pixels along a side of a tile, without its border.
    side: usize,
    /// Pixels around it that its neighbours have too.
    border: usize,
    tiles: Tiles,
}

enum Tiles {
    Blocks {
        /// Tiles along a side of a file's block.
        block: i32,
        level: usize,
        files: HashMap<(i32, i32), PathBuf>,
    },
    /// Index in the archive.
    Images(HashMap<(i32, i32), usize>),
}

/// Where the tiles of a file's level are, 0 for none: rows north, then east.
type Level = Vec<Vec<u64>>;

/// Part of the satellite image as a texture.
pub struct Image {
    /// Pixels along a side.
    pub size: usize,
    /// Metres per pixel of the finest image there.
    pub pixel: f64,
    /// BC1 (DXT1) blocks of the image and its halves down to one pixel. The
    /// first pixel is the south-west one, rows go east. Transparent where
    /// there is no image.
    pub blocks: Vec<u8>,
}

type Rgba = [u8; 4];

impl Satellite {
    /// Opens a map's satellite image (its folder in the DCS install).
    pub fn open(terrain: &Path) -> Result<Satellite> {
        let clipmaps = terrain.join(CLIPMAPS);
        let (mut layers, zip) = if clipmaps.is_dir() {
            (clipmap_layers(&clipmaps)?, None)
        } else if terrain.join(INDEX).is_file() {
            let path = terrain.join(IMAGES);
            let bad = |e: &dyn std::fmt::Display| invalid(format!("{}: {e}", path.display()));
            let file = File::open(&path).map_err(|e| bad(&e))?;
            let zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| bad(&e))?;
            let layers = image_layers(&std::fs::read(terrain.join(INDEX))?, |name| {
                zip.index_for_name(&format!("{name}.dds"))
            });
            (layers, Some(Mutex::new(zip)))
        } else {
            (Vec::new(), None)
        };
        if layers.is_empty() {
            return Err(invalid("this map has no satellite image"));
        }
        // Of two alike the one drawn for that size, not the smaller copy.
        let level = |l: &Layer| match l.tiles {
            Tiles::Blocks { level, .. } => level,
            Tiles::Images(_) => 0,
        };
        layers.sort_by(|a, b| {
            let pixel = a.pixel.total_cmp(&b.pixel);
            pixel.then(level(a).cmp(&level(b)))
        });
        Ok(Satellite {
            layers,
            tables: Mutex::default(),
            zip,
        })
    }

    /// The image of a square with its south-west corner at `x`, `z`, at most
    /// `max` (a power of two) pixels wide, less if there is no more to see.
    pub fn image(&self, x: f64, z: f64, side: f64, max: usize) -> Result<Image> {
        let mut pixel = f64::INFINITY;
        for l in &self.layers {
            if l.pixel < side / max as f64 / 2.0 {
                continue;
            }
            let mut any = false;
            for k in l.keys(x, z, side) {
                any = any || self.has(l, k)?;
            }
            if any {
                pixel = l.pixel;
                break;
            }
        }
        let size = ((side / pixel) as usize)
            .next_power_of_two()
            .clamp(MIN_SIZE.min(max), max);
        let rgba = self.pixels(x, z, side, size)?;
        Ok(Image {
            size,
            pixel,
            blocks: texture(rgba, size),
        })
    }

    /// The pixels of a square, `size` along a side.
    fn pixels(&self, x: f64, z: f64, side: f64, size: usize) -> Result<Vec<Rgba>> {
        let mut out = vec![[0u8; 4]; size * size];
        let step = side / size as f64;
        // Coarser ones where the best one has nothing, then finer ones.
        let first = self
            .layers
            .iter()
            .position(|l| l.pixel >= step * 0.6)
            .unwrap_or(self.layers.len() - 1);
        let order: Vec<&Layer> = self.layers[first..]
            .iter()
            .chain(self.layers[..first].iter().rev())
            .collect();
        // Tiles of a single colour fill gaps; better a coarse image there.
        for plain in [false, true] {
            for l in &order {
                let metres = l.side as f64 * l.pixel;
                // The pixels of the image along one axis that a tile covers.
                let span = |tile: i32, from: f64| {
                    let at = |v: f64| ((v - from) / step - 0.5).ceil().clamp(0.0, size as f64);
                    let start = f64::from(tile) * metres;
                    at(start) as usize..at(start + metres) as usize
                };
                let mut wanted = Vec::new();
                for (a, b) in l.keys(x, z, side) {
                    let (rows, cols) = (span(a, x), span(b, z));
                    let gap = rows
                        .clone()
                        .any(|r| out[r * size..][cols.clone()].iter().any(|p| p[3] == 0));
                    if gap && self.has(l, (a, b))? {
                        wanted.push((a, b, rows, cols));
                    }
                }
                if wanted.is_empty() {
                    continue;
                }
                let tiles = parallel(&wanted, |(a, b, ..)| self.tile(l, (*a, *b), plain))?;
                let strip = size.div_ceil(threads());
                std::thread::scope(|s| {
                    for (k, out) in out.chunks_mut(strip * size).enumerate() {
                        let (wanted, tiles) = (&wanted, &tiles);
                        s.spawn(move || {
                            for ((a, b, rows, cols), tile) in wanted.iter().zip(tiles) {
                                let Some(tile) = tile else { continue };
                                // Position in the tile, pixels.
                                let at = |tile: i32, from: f64, k: usize| {
                                    let v = from + (k as f64 + 0.5) * step;
                                    let v = (v - f64::from(tile) * metres) / l.pixel;
                                    (v - 0.5 + l.border as f64) as f32
                                };
                                let full = l.side + 2 * l.border;
                                for (r, row) in out.chunks_mut(size).enumerate() {
                                    let r = r + k * strip;
                                    if !rows.contains(&r) {
                                        continue;
                                    }
                                    let north = at(*a, x, r);
                                    for c in cols.clone() {
                                        if row[c][3] == 0 {
                                            row[c] = sample(tile, full, north, at(*b, z, c));
                                        }
                                    }
                                }
                            }
                        });
                    }
                });
            }
            if out.iter().all(|p| p[3] != 0) {
                break;
            }
        }
        Ok(out)
    }

    fn has(&self, layer: &Layer, key: (i32, i32)) -> Result<bool> {
        Ok(match &layer.tiles {
            Tiles::Blocks { .. } => self.place(layer, key)?.is_some(),
            Tiles::Images(all) => all.contains_key(&key),
        })
    }

    /// The file with a tile, and where it is in there.
    fn place<'a>(&self, l: &'a Layer, (a, b): (i32, i32)) -> Result<Option<(&'a Path, u64)>> {
        let Tiles::Blocks {
            block,
            level,
            files,
        } = &l.tiles
        else {
            return Ok(None);
        };
        let Some(path) = files.get(&(a.div_euclid(*block), b.div_euclid(*block))) else {
            return Ok(None);
        };
        let known = self.tables().get(path).cloned();
        let table = match known {
            Some(t) => t,
            None => {
                let t = Arc::new(read_table(path)?);
                self.tables().insert(path.clone(), t.clone());
                t
            }
        };
        let (row, col) = (a.rem_euclid(*block), b.rem_euclid(*block));
        let at = table
            .get(*level)
            .and_then(|l| l.get(row as usize)?.get(col as usize))
            .copied()
            .unwrap_or(0);
        Ok((at != 0).then_some((path.as_path(), at)))
    }

    fn tables(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Arc<Vec<Level>>>> {
        self.tables.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The pixels of a tile with its border; none if it is of one colour and
    /// those are not wanted (`plain`).
    fn tile(&self, l: &Layer, key: (i32, i32), plain: bool) -> Result<Option<Vec<Rgba>>> {
        let full = l.side + 2 * l.border;
        let (blocks, bc3) = match &l.tiles {
            Tiles::Blocks { .. } => {
                let Some((path, at)) = self.place(l, key)? else {
                    return Ok(None);
                };
                let bad = |e: &dyn std::fmt::Display| invalid(format!("{}: {e}", path.display()));
                let mut file = File::open(path).map_err(|e| bad(&e))?;
                file.seek(SeekFrom::Start(at))?;
                let mut length = [0; 4];
                file.read_exact(&mut length).map_err(|e| bad(&e))?;
                let packed = file.take(u64::from(u32::from_le_bytes(length)));
                let mut out = Vec::with_capacity(full * full);
                flate2::read::ZlibDecoder::new(BufReader::new(packed))
                    .take((full * full) as u64)
                    .read_to_end(&mut out)
                    .map_err(|e| bad(&e))?;
                let bc3 = out.len() == full * full;
                (out, bc3)
            }
            Tiles::Images(all) => {
                let (Some(&index), Some(zip)) = (all.get(&key), &self.zip) else {
                    return Ok(None);
                };
                let mut dds = Vec::new();
                let mut zip = zip.lock().unwrap_or_else(|e| e.into_inner());
                zip.by_index(index)
                    .map_err(|e| invalid(format!("{IMAGES}: {e}")))?
                    .read_to_end(&mut dds)?;
                drop(zip);
                let word = |at: usize| {
                    dds.get(at..at + 4)
                        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
                };
                let bc3 = dds.get(84..88) == Some(b"DXT5");
                if word(12) != Some(full) || word(16) != Some(full) {
                    return Err(invalid(format!("{IMAGES}: an image of an unknown size")));
                }
                (dds.split_off(128), bc3)
            }
        };
        let block = if bc3 { 16 } else { 8 };
        if blocks.len() < full / 4 * (full / 4) * block {
            return Err(invalid("a satellite image is cut short"));
        }
        let colours = |b: &[u8]| <[u8; 8]>::try_from(&b[block - 8..]).unwrap_or_default();
        let mut all = blocks.chunks_exact(block).step_by(37).map(colours);
        let one = all.next();
        if !plain && all.all(|b| Some(b) == one) {
            return Ok(None);
        }
        let mut out = vec![[0; 4]; full * full];
        for (k, b) in blocks
            .chunks_exact(block)
            .take((full / 4) * (full / 4))
            .enumerate()
        {
            let (row, col) = (k / (full / 4) * 4, k % (full / 4) * 4);
            let pixels = decode(colours(b), bc3);
            for r in 0..4 {
                out[(row + r) * full + col..][..4].copy_from_slice(&pixels[r * 4..][..4]);
            }
        }
        Ok(Some(out))
    }
}

impl Layer {
    /// The tiles a square touches.
    fn keys(&self, x: f64, z: f64, side: f64) -> impl Iterator<Item = (i32, i32)> + use<> {
        let metres = self.side as f64 * self.pixel;
        let range = |from: f64| {
            let first = (from / metres).floor() as i32;
            let last = ((from + side) / metres).ceil() as i32;
            // No map is that large; against endless loops.
            first..last.min(first.saturating_add(4096))
        };
        let east = range(z);
        range(x).flat_map(move |a| east.clone().map(move |b| (a, b)))
    }
}

/// The layers of all `.clipmap` files below a folder.
fn clipmap_layers(dir: &Path) -> Result<Vec<Layer>> {
    /// Metres per pixel (bits), pixels, tiles per block, levels.
    type Kind = (u32, u32, u32, u32);
    let mut found: HashMap<Kind, Vec<(i32, i32, PathBuf)>> = HashMap::new();
    for folder in std::fs::read_dir(dir)? {
        let folder = folder?.path();
        // `4m(winter)`: other seasons.
        if !folder.is_dir() || folder.to_string_lossy().ends_with(')') {
            continue;
        }
        for file in std::fs::read_dir(&folder)? {
            let path = file?.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("clipmap"))
            {
                continue;
            }
            let mut head = [0u8; 44];
            if File::open(&path)?.read_exact(&mut head).is_err() {
                continue;
            }
            let word = |at: usize| {
                u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]])
            };
            let (version, pixels, levels, block) = (word(0), word(8), word(20), word(40));
            let known = (3..=4).contains(&version)
                && matches!(&head[16..19], b"bc1" | b"bc3")
                && matches!(pixels, 64 | 128 | 256 | 512 | 1024)
                && (1..=12).contains(&levels)
                && block.is_power_of_two()
                && block <= 256
                && (FINEST..10_000.0).contains(&f32::from_bits(word(4)));
            if known {
                found
                    .entry((word(4), pixels, block, levels))
                    .or_default()
                    .push((word(28) as i32, word(32) as i32, path));
            }
        }
    }
    let mut layers = Vec::new();
    for ((pixel, side, block, levels), files) in found {
        for level in 0..levels.min(block.ilog2() + 1) {
            let b = block as i32;
            layers.push(Layer {
                pixel: f64::from(f32::from_bits(pixel)) * f64::from(1u32 << level),
                side: side as usize,
                border: 0,
                tiles: Tiles::Blocks {
                    block: b >> level,
                    level: level as usize,
                    files: files
                        .iter()
                        .map(|(x, z, p)| ((x.div_euclid(b), z.div_euclid(b)), p.clone()))
                        .collect(),
                },
            });
        }
    }
    Ok(layers)
}

/// Where the tiles of a `.clipmap` file are.
fn read_table(path: &Path) -> Result<Vec<Level>> {
    let bad = || invalid(format!("{}: not as expected", path.display()));
    let mut file = BufReader::new(File::open(path)?);
    let mut word = || -> Result<u32> {
        let mut b = [0; 4];
        file.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    };
    let mut head = [0; 6];
    for h in &mut head {
        *h = word()?;
    }
    let mut out = Vec::new();
    for _ in 0..head[5].min(12) {
        for _ in 0..4 {
            word()?;
        }
        let rows = word()?;
        if rows > 256 {
            return Err(bad());
        }
        let mut level = Vec::new();
        for _ in 0..rows {
            let tiles = word()?;
            if tiles > 256 {
                return Err(bad());
            }
            let mut row = Vec::new();
            for _ in 0..tiles {
                let there = word()? != 0;
                let at = u64::from(word()?) | u64::from(word()?) << 32;
                row.push(if there { at } else { 0 });
            }
            level.push(row);
        }
        out.push(level);
    }
    Ok(out)
}

/// The layers of the images in an index file: after the length and name of an
/// image come `i32` x and z of it, two unknown numbers, then `f32` min x, y,
/// z, max x, y, z.
fn image_layers(index: &[u8], find: impl Fn(&str) -> Option<usize>) -> Vec<Layer> {
    /// Pixels of an image, and of its border.
    const PIXELS: usize = 256;
    const BORDER: usize = 2;
    let mut found: HashMap<u32, HashMap<(i32, i32), usize>> = HashMap::new();
    for at in memchr::memmem::find_iter(index, b"land_") {
        let word = |at: usize| {
            index
                .get(at..at + 4)
                .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let length = word(at.wrapping_sub(4)) as usize;
        let Some(name) = index
            .get(at..at + length.min(64))
            .and_then(|n| std::str::from_utf8(n).ok())
        else {
            continue;
        };
        let float = |k: usize| f32::from_bits(word(at + length + 16 + 4 * k));
        let (x, z, side) = (float(0), float(2), float(3) - float(0));
        if !(100.0..1e6).contains(&side) || (float(5) - z - side).abs() > 1.0 {
            continue;
        }
        if let Some(n) = find(name) {
            let key = ((x / side).round() as i32, (z / side).round() as i32);
            found.entry(side.to_bits()).or_default().insert(key, n);
        }
    }
    let side = PIXELS - 2 * BORDER;
    found
        .into_iter()
        .map(|(metres, all)| Layer {
            pixel: f64::from(f32::from_bits(metres)) / side as f64,
            side,
            border: BORDER,
            tiles: Tiles::Images(all),
        })
        .collect()
}

fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(4, usize::from)
        .clamp(1, 8)
}

/// `f` of each item, on several threads.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Result<Vec<R>> {
    let part = items.len().div_ceil(threads()).max(1);
    std::thread::scope(|s| {
        let running: Vec<_> = items
            .chunks(part)
            .map(|c| s.spawn(|| c.iter().map(&f).collect::<Result<Vec<R>>>()))
            .collect();
        let mut out = Vec::with_capacity(items.len());
        for r in running {
            out.extend(
                r.join()
                    .map_err(|_| invalid("reading the satellite image failed"))??,
            );
        }
        Ok(out)
    })
}

/// Between the four pixels around a position in a tile.
fn sample(tile: &[Rgba], full: usize, north: f32, east: f32) -> Rgba {
    let split = |v: f32| {
        let v = v.clamp(0.0, (full - 1) as f32);
        let i = (v as usize).min(full - 2);
        (i, ((v - i as f32) * 256.0) as u32)
    };
    let ((c, u), (r, v)) = (split(north), split(east));
    let at = r * full + c;
    let (p, q) = (&tile[at..at + 2], &tile[at + full..at + full + 2]);
    let mut out = [255; 4];
    for k in 0..3 {
        let low = u32::from(p[0][k]) * (256 - u) + u32::from(p[1][k]) * u;
        let high = u32::from(q[0][k]) * (256 - u) + u32::from(q[1][k]) * u;
        out[k] = ((low * (256 - v) + high * v + 32768) >> 16) as u8;
    }
    out
}

fn unpack(c: u16) -> [u32; 3] {
    let (r, g, b) = (
        u32::from(c >> 11),
        u32::from(c >> 5 & 63),
        u32::from(c & 31),
    );
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

fn pack(c: [i32; 3]) -> u16 {
    let q = |v: i32, max: i32| ((v.clamp(0, 255) * max + 127) / 255) as u16;
    q(c[0], 31) << 11 | q(c[1], 63) << 5 | q(c[2], 31)
}

/// The colours of a 4x4 block (BC1, or those in a BC3 block).
fn decode(b: [u8; 8], bc3: bool) -> [Rgba; 16] {
    let (c0, c1) = (
        u16::from_le_bytes([b[0], b[1]]),
        u16::from_le_bytes([b[2], b[3]]),
    );
    let (p, q) = (unpack(c0), unpack(c1));
    let mix = |a: u32, b: u32| {
        let c = |k: usize| ((p[k] * a + q[k] * b) / (a + b)) as u8;
        [c(0), c(1), c(2), 255]
    };
    let table = if bc3 || c0 > c1 {
        [mix(1, 0), mix(0, 1), mix(2, 1), mix(1, 2)]
    } else {
        [mix(1, 0), mix(0, 1), mix(1, 1), [0, 0, 0, 255]]
    };
    let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    std::array::from_fn(|k| table[(bits >> (2 * k) & 3) as usize])
}

/// A 4x4 block as BC1: between the corners of the colours' box. Transparent
/// if one of the pixels is.
fn encode(pixels: &[Rgba; 16]) -> [u8; 8] {
    if pixels.iter().any(|p| p[3] < 128) {
        return [0, 0, 0, 0, 255, 255, 255, 255];
    }
    let (mut low, mut high, mut mean) = ([255i32; 3], [0i32; 3], [0i32; 3]);
    for p in pixels {
        for k in 0..3 {
            let v = i32::from(p[k]);
            low[k] = low[k].min(v);
            high[k] = high[k].max(v);
            mean[k] += v;
        }
    }
    // Which diagonal: red and blue may fall where green rises.
    let mut along = [0i32; 3];
    for p in pixels {
        let g = i32::from(p[1]) * 16 - mean[1];
        for k in [0, 2] {
            along[k] += (i32::from(p[k]) * 16 - mean[k]) * g / 256;
        }
    }
    for k in 0..3 {
        // The ends are rarely met: a little inwards fits the rest better.
        let inset = (high[k] - low[k]) / 16;
        (low[k], high[k]) = (low[k] + inset, high[k] - inset);
        if along[k] < 0 {
            (low[k], high[k]) = (high[k], low[k]);
        }
    }
    let (mut c0, mut c1) = (pack(high), pack(low));
    if c0 < c1 {
        (c0, c1) = (c1, c0);
    }
    let mut bits = 0u32;
    if c0 != c1 {
        let (p, q) = (unpack(c0), unpack(c1));
        let d: [i32; 3] = std::array::from_fn(|k| q[k] as i32 - p[k] as i32);
        let length = d.iter().map(|v| v * v).sum::<i32>().max(1);
        for (k, c) in pixels.iter().enumerate() {
            let t: i32 = (0..3).map(|k| (i32::from(c[k]) - p[k] as i32) * d[k]).sum();
            // 0 to 3 thirds of the way from the first colour to the second.
            let thirds = ((t * 6 + length) / (2 * length)).clamp(0, 3);
            bits |= [0, 2, 3, 1][thirds as usize] << (2 * k);
        }
    }
    let mut out = [0; 8];
    out[..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    out[4..].copy_from_slice(&bits.to_le_bytes());
    out
}

/// BC1 blocks of a square image and its halves down to one pixel.
fn texture(mut rgba: Vec<Rgba>, mut size: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(size * size * 2 / 3 + 64);
    loop {
        let blocks = size.div_ceil(4);
        let mut level = vec![0u8; blocks * blocks * 8];
        let rows = blocks.div_ceil(threads());
        std::thread::scope(|s| {
            for (k, part) in level.chunks_mut(rows * blocks * 8).enumerate() {
                let rgba = &rgba;
                s.spawn(move || {
                    for (n, b) in part.chunks_exact_mut(8).enumerate() {
                        let (row, col) = (k * rows + n / blocks, n % blocks);
                        let at = |v: usize| v.min(size - 1);
                        let pixels = std::array::from_fn(|p| {
                            rgba[at(row * 4 + p / 4) * size + at(col * 4 + p % 4)]
                        });
                        b.copy_from_slice(&encode(&pixels));
                    }
                });
            }
        });
        out.extend_from_slice(&level);
        if size == 1 {
            return out;
        }
        let half = size / 2;
        rgba = (0..half * half)
            .map(|k| {
                let at = k / half * 2 * size + k % half * 2;
                let four = [rgba[at], rgba[at + 1], rgba[at + size], rgba[at + size + 1]];
                let there = four.iter().filter(|p| p[3] != 0).count() as u32;
                if there < 2 {
                    return [0; 4];
                }
                // Those missing are black: only the others count.
                let c =
                    |k: usize| (four.iter().map(|p| u32::from(p[k])).sum::<u32>() / there) as u8;
                [c(0), c(1), c(2), 255]
            })
            .collect();
        size = half;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn put(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_le_bytes());
    }

    /// A file with one level of 2x2 tiles of 64 pixels from tile (-2, 4);
    /// the colour of tile (row, column), the last one missing.
    fn clipmap(metres: f32, colour: impl Fn(usize, usize, usize) -> [i32; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, 4);
        put(&mut out, metres.to_bits());
        put(&mut out, 64);
        put(&mut out, 0);
        out.extend_from_slice(b"bc1\x01");
        for v in [1, 1, -2i32 as u32, 4, 64, 2] {
            put(&mut out, v);
        }
        let mut data = Vec::new();
        let start = out.len() + 2 * 4 + 4 * 12;
        for row in 0..2 {
            put(&mut out, 2);
            for col in 0..2 {
                let there = (row, col) != (1, 1);
                put(&mut out, there.into());
                out.extend_from_slice(&((start + data.len()) as u64).to_le_bytes());
                let mut blocks = Vec::new();
                for k in 0..256 {
                    let c = pack(colour(row, col, k));
                    blocks.extend_from_slice(&encode(&[unpack_rgba(c); 16]));
                }
                let mut z =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
                z.write_all(&blocks).unwrap();
                let z = z.finish().unwrap();
                put(&mut data, z.len() as u32);
                data.extend_from_slice(&z);
            }
        }
        out.extend_from_slice(&data);
        out
    }

    fn unpack_rgba(c: u16) -> Rgba {
        let [r, g, b] = unpack(c);
        [r as u8, g as u8, b as u8, 255]
    }

    #[test]
    fn blocks_survive() {
        let pixels: [Rgba; 16] = std::array::from_fn(|k| {
            let v = (k * 10) as u8;
            [40 + v, 200 - v, 60, 255]
        });
        let back = decode(encode(&pixels), false);
        for (p, q) in pixels.iter().zip(&back) {
            for k in 0..3 {
                assert!(
                    (i32::from(p[k]) - i32::from(q[k])).abs() < 32,
                    "{p:?} {q:?}"
                );
            }
        }
        let mut gap = pixels;
        gap[5] = [0; 4];
        assert_eq!(encode(&gap)[..4], [0; 4]);
        assert_eq!(encode(&gap)[4..], [255; 4]);
    }

    #[test]
    fn whole_chain() {
        // 8, 4, 2 and 1 pixels: 4 + 1 + 1 + 1 blocks.
        assert_eq!(texture(vec![[9, 9, 9, 255]; 64], 8).len(), 7 * 8);
    }

    #[test]
    fn tiles_in_place() {
        let dir = std::env::temp_dir().join(format!("dcsm-satellite-{}", std::process::id()));
        for (folder, metres) in [("4m", 4.0), ("4m(winter)", 4.0), ("1m", 1.0)] {
            let f = dir.join(CLIPMAPS).join(folder);
            std::fs::create_dir_all(&f).unwrap();
            let winter = folder != "4m";
            // Red grows with the row (north), green with the column (east),
            // blue within a tile's rows (east).
            let bytes = clipmap(metres, |r, c, k| {
                let v = if winter { 255 } else { 0 };
                [
                    v + 50 + 100 * r as i32,
                    50 + 100 * c as i32,
                    (k / 16 * 16) as i32,
                ]
            });
            std::fs::write(f.join("a.clipmap"), bytes).unwrap();
        }
        assert!(available(&dir));
        let s = Satellite::open(&dir).unwrap();
        assert_eq!(s.layers.len(), 1);
        // Tiles of 256 m; the block from x -512, z 1024.
        let p = s.pixels(-512.0, 1024.0, 512.0, 128).unwrap();
        let near = |p: Rgba, c: [i32; 3]| (0..3).all(|k| (i32::from(p[k]) - c[k]).abs() < 12);
        // Row 0 is south, column 0 west.
        assert!(near(p[10 * 128 + 2], [50, 50, 0]), "{:?}", p[10 * 128 + 2]);
        assert!(near(p[10 * 128 + 61], [50, 50, 240]));
        assert!(near(p[10 * 128 + 66], [50, 150, 0]));
        assert!(near(p[100 * 128 + 2], [150, 50, 0]));
        assert_eq!(p[100 * 128 + 100][3], 0, "no tile there");
        // No more pixels than there are; the finest pixel is told.
        let i = s.image(-512.0, 1024.0, 512.0, 1024).unwrap();
        assert_eq!((i.size, i.pixel), (128, 4.0));
        // Nothing far away.
        let i = s.image(90_000.0, 0.0, 512.0, 256).unwrap();
        assert_eq!((i.size, i.pixel.is_infinite()), (64, true));
        assert!(i.blocks.chunks(8).all(|b| b[4..] == [255; 4]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listed_images() {
        let mut index = b"defauld_land.tif".to_vec();
        for (name, x, z) in [
            ("land_39_9_-96.png", 9.0f32, -96.0f32),
            ("land_39_0_0.png", 0.0, 0.0),
        ] {
            put(&mut index, name.len() as u32);
            index.extend_from_slice(name.as_bytes());
            for v in [1, 2, 3, 4] {
                put(&mut index, v);
            }
            for v in [x, 0.0, z, x + 1.0, 1.0, z + 1.0] {
                put(&mut index, (v * 9828.0).to_bits());
            }
        }
        let layers = image_layers(&index, |n| (n == "land_39_9_-96.png").then_some(7));
        assert_eq!(layers.len(), 1);
        assert_eq!((layers[0].pixel, layers[0].side), (39.0, 252));
        let Tiles::Images(all) = &layers[0].tiles else {
            panic!()
        };
        assert_eq!(all.iter().collect::<Vec<_>>(), [(&(9, -96), &7)]);
    }
}

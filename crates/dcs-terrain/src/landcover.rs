//! Forests from open land-cover data: the share of tree cover in each 50 m
//! cell of a map, from ESA WorldCover (10 m, worldwide; CC BY 4.0, see
//! [`ATTRIBUTION`]), placed with DCS's own conversion to latitude/longitude
//! ([`crate::geo`]).
//!
//! DCS's forests are not map objects (only single trees in towns, along
//! roads and fields are, see [`crate::objects`]), and mission scripts cannot
//! read them. The map's own come from its files ([`crate::mesh`]); without
//! those, the real ones are a stand-in.
//!
//! WorldCover comes in GeoTIFF tiles of 3 x 3 degrees (36000 x 36000 pixels
//! of 1/12000 degree, class 10 = tree cover), in 1024-pixel chunks.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

use crate::geo::Geo;
use crate::{GridSpec, Result, invalid};

/// Required credit when showing the data.
pub const ATTRIBUTION: &str = "Forests: © ESA WorldCover project 2021 / Contains modified \
    Copernicus Sentinel data (2021) processed by ESA WorldCover consortium (CC BY 4.0)";

/// Cell size in metres.
pub const CELL: f64 = 50.0;
/// Cells per block side (blocks without trees are not stored).
pub(crate) const BLOCK: i32 = 64;
/// Coarser levels: each 4 x 4 cells of the one before, averaged.
const LEVELS: usize = 4;

/// WorldCover tiles: 3 degrees, named by their south-west corner.
pub const TILE_DEGREES: i32 = 3;
const CLASS_TREES: u8 = 10;

/// File name of the WorldCover tile with south-west corner `(lat, lon)`.
pub fn tile_name(lat: i32, lon: i32) -> String {
    let ns = if lat >= 0 { 'N' } else { 'S' };
    let ew = if lon >= 0 { 'E' } else { 'W' };
    format!(
        "ESA_WorldCover_10m_2021_v200_{ns}{:02}{ew}{:03}_Map.tif",
        lat.abs(),
        lon.abs()
    )
}

/// Download address of a tile.
pub fn tile_url(lat: i32, lon: i32) -> String {
    format!(
        "https://esa-worldcover.s3.eu-central-1.amazonaws.com/v200/2021/map/{}",
        tile_name(lat, lon)
    )
}

/// The tiles (south-west corners) covering the land of `overview` (its
/// modelled ground samples, through `geo`).
pub fn tiles_for(overview: &crate::Grid, geo: &Geo) -> Vec<(i32, i32)> {
    let s = overview.spec;
    let filler = overview.filler_height();
    let mut tiles = std::collections::BTreeSet::new();
    for i in 0..s.nx {
        for j in 0..s.nz {
            if !overview.is_modelled_ground(i, j, filler) {
                continue;
            }
            let (x, z) = (s.x0 + i as f64 * s.step, s.z0 + j as f64 * s.step);
            if let Some((lat, lon)) = geo.lat_lon(x, z) {
                let t = |v: f64| (v / TILE_DEGREES as f64).floor() as i32 * TILE_DEGREES;
                tiles.insert((t(lat), t(lon)));
            }
        }
    }
    tiles.into_iter().collect()
}

/// Per cell of a block: tree pixels and all pixels.
type PixelCounts = Box<[(u16, u16)]>;

/// Tree cover per 50 m cell, built tile by tile.
#[derive(Default)]
pub struct Builder {
    blocks: HashMap<(i32, i32), PixelCounts>,
}

impl Builder {
    /// Adds a WorldCover tile (GeoTIFF) for the cells of `area` (map
    /// coordinates; others are left out).
    pub fn add_tile(&mut self, tiff: &Path, geo: &Geo, area: &GridSpec) -> Result<()> {
        use std::io::{Seek, SeekFrom};
        use tiff::decoder::Decoder;
        use tiff::tags::Tag;
        let file = std::io::BufReader::new(std::fs::File::open(tiff)?);
        let bad = |e: tiff::TiffError| invalid(format!("{}: {e}", tiff.display()));
        let mut dec = Decoder::new(file).map_err(bad)?;
        // The tiff crate reads the header; the chunks (zlib, no predictor:
        // WorldCover's palette images, which the crate does not decode) are
        // read here.
        if dec.get_tag_u32(Tag::Compression).map_err(bad)? != 8
            || dec
                .find_tag_unsigned::<u32>(Tag::Predictor)
                .map_err(bad)?
                .unwrap_or(1)
                != 1
            || dec.get_tag_u32(Tag::BitsPerSample).map_err(bad)? != 8
        {
            return Err(invalid(format!(
                "{}: not an 8-bit, deflate-compressed WorldCover tile",
                tiff.display()
            )));
        }
        let offsets = dec.get_tag_u64_vec(Tag::TileOffsets).map_err(bad)?;
        let sizes = dec.get_tag_u64_vec(Tag::TileByteCounts).map_err(bad)?;
        let mut raw = std::fs::File::open(tiff)?;
        let mut compressed = Vec::new();
        let mut data = Vec::new();
        let (width, height) = dec.dimensions().map_err(bad)?;
        let scale = dec.get_tag_f64_vec(Tag::ModelPixelScaleTag).map_err(bad)?;
        let tie = dec.get_tag_f64_vec(Tag::ModelTiepointTag).map_err(bad)?;
        let (Some(&dlon), Some(&dlat)) = (scale.first(), scale.get(1)) else {
            return Err(invalid("no pixel scale"));
        };
        let (Some(&left), Some(&top)) = (tie.get(3), tie.get(4)) else {
            return Err(invalid("no tie point"));
        };
        let (cw, ch) = (
            dec.get_tag_u32(Tag::TileWidth).map_err(bad)?,
            dec.get_tag_u32(Tag::TileLength).map_err(bad)?,
        );
        let across = width.div_ceil(cw);
        let chunks = across * height.div_ceil(ch);

        // Cell index range of the area.
        let ci0 = (area.x0 / CELL).floor() as i64;
        let cj0 = (area.z0 / CELL).floor() as i64;
        let ci1 = (area.x1() / CELL).ceil() as i64;
        let cj1 = (area.z1() / CELL).ceil() as i64;

        for chunk in 0..chunks {
            let (row0, col0) = ((chunk / across) * ch, (chunk % across) * cw);
            // Chunks are full size; their part outside the image is padding.
            let (w, h) = (cw.min(width - col0), ch.min(height - row0));
            // Map points of the chunk's corners: skip chunks outside the area.
            let ll = |r: f64, c: f64| (top - (r + 0.5) * dlat, left + (c + 0.5) * dlon);
            let corner = |r: u32, c: u32| {
                let (lat, lon) = ll(r as f64, c as f64);
                geo.xz(lat, lon)
            };
            let corners = [
                corner(row0, col0),
                corner(row0, col0 + w - 1),
                corner(row0 + h - 1, col0),
                corner(row0 + h - 1, col0 + w - 1),
            ];
            let known: Vec<(f64, f64)> = corners.iter().flatten().copied().collect();
            if known.is_empty() {
                continue;
            }
            let (minx, maxx) = known
                .iter()
                .fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
            let (minz, maxz) = known
                .iter()
                .fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
            if maxx < area.x0 || minx > area.x1() || maxz < area.z0 || minz > area.z1() {
                continue;
            }
            let (Some(&offset), Some(&size)) =
                (offsets.get(chunk as usize), sizes.get(chunk as usize))
            else {
                return Err(invalid(format!(
                    "{}: chunk {chunk} missing",
                    tiff.display()
                )));
            };
            compressed.resize(size as usize, 0);
            raw.seek(SeekFrom::Start(offset))?;
            raw.read_exact(&mut compressed)?;
            data.clear();
            flate2::read::ZlibDecoder::new(compressed.as_slice()).read_to_end(&mut data)?;
            if data.len() < (cw * ch) as usize {
                return Err(invalid(format!(
                    "{}: chunk {chunk} too short",
                    tiff.display()
                )));
            }
            for r in 0..h {
                // Map points at both ends of the row; linear between them
                // (a row is under 10 km: the conversion is linear to far
                // below a metre there).
                let (lat, lon_a) = ll((row0 + r) as f64, col0 as f64);
                let (_, lon_b) = ll((row0 + r) as f64, (col0 + w - 1) as f64);
                let (Some(a), Some(b)) = (geo.xz(lat, lon_a), geo.xz(lat, lon_b)) else {
                    continue;
                };
                let n = (w - 1).max(1) as f64;
                let (sx, sz) = ((b.0 - a.0) / n, (b.1 - a.1) / n);
                let row = &data[(r * cw) as usize..(r * cw + w) as usize];
                for (c, &class) in row.iter().enumerate() {
                    if class == 0 {
                        continue;
                    }
                    let x = a.0 + sx * c as f64;
                    let z = a.1 + sz * c as f64;
                    let (ci, cj) = ((x / CELL).floor() as i64, (z / CELL).floor() as i64);
                    if ci < ci0 || ci >= ci1 || cj < cj0 || cj >= cj1 {
                        continue;
                    }
                    let (ci, cj) = (ci as i32, cj as i32);
                    let block = self
                        .blocks
                        .entry((ci.div_euclid(BLOCK), cj.div_euclid(BLOCK)))
                        .or_insert_with(|| vec![(0, 0); (BLOCK * BLOCK) as usize].into());
                    let k = (ci.rem_euclid(BLOCK) * BLOCK + cj.rem_euclid(BLOCK)) as usize;
                    let cell = &mut block[k];
                    cell.1 = cell.1.saturating_add(1);
                    if class == CLASS_TREES {
                        cell.0 = cell.0.saturating_add(1);
                    }
                }
            }
        }
        // Blocks without trees are not kept (a cell's share is of the
        // pixels sampled, so cells on a tile border stay right).
        self.blocks.retain(|_, cells| cells.iter().any(|c| c.0 > 0));
        Ok(())
    }

    /// The tree cover: share of tree pixels per cell, blocks with trees only.
    pub fn finish(self) -> LandCover {
        let mut blocks = HashMap::new();
        for (key, cells) in self.blocks {
            if cells.iter().all(|c| c.0 == 0) {
                continue;
            }
            let share: Vec<u8> = cells
                .iter()
                .map(|&(t, n)| {
                    if n == 0 {
                        0
                    } else {
                        (t as u32 * 255 / n as u32) as u8
                    }
                })
                .collect();
            blocks.insert(key, share.into_boxed_slice());
        }
        LandCover::new(blocks)
    }
}

/// Tree cover per 50 m cell (0 to 255 = none to full), in blocks of 64 x 64
/// cells, with coarser levels for drawing zoomed out.
#[derive(Clone, Debug, Default)]
pub struct LandCover {
    blocks: HashMap<(i32, i32), Box<[u8]>>,
    /// Per block, levels 1.. (16 x 16, 4 x 4, 1 x 1 cells), averaged.
    coarse: HashMap<(i32, i32), [Vec<f32>; LEVELS - 1]>,
}

impl LandCover {
    pub(crate) fn new(blocks: HashMap<(i32, i32), Box<[u8]>>) -> LandCover {
        let mut coarse = HashMap::new();
        for (&key, cells) in &blocks {
            let mut prev: Vec<f32> = cells.iter().map(|&v| v as f32 / 255.0).collect();
            let mut side = BLOCK as usize;
            let levels: [Vec<f32>; LEVELS - 1] = std::array::from_fn(|_| {
                let next_side = side / 4;
                let mut next = vec![0.0f32; next_side * next_side];
                for i in 0..side {
                    for j in 0..side {
                        next[(i / 4) * next_side + j / 4] += prev[i * side + j] / 16.0;
                    }
                }
                prev = next.clone();
                side = next_side;
                next
            });
            coarse.insert(key, levels);
        }
        LandCover { blocks, coarse }
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Tree cover of cell `(ci, cj)` of a level, 0 to 1.
    fn value(&self, level: usize, ci: i32, cj: i32) -> f32 {
        let side = BLOCK >> (2 * level);
        let key = (ci.div_euclid(side), cj.div_euclid(side));
        let k = (ci.rem_euclid(side) * side + cj.rem_euclid(side)) as usize;
        if level == 0 {
            self.blocks.get(&key).map_or(0.0, |b| b[k] as f32 / 255.0)
        } else {
            self.coarse.get(&key).map_or(0.0, |l| l[level - 1][k])
        }
    }

    /// Tree cover at `(x, z)`, 0 to 1, interpolated bilinearly on the finest
    /// level whose cells are at least `resolution` metres.
    pub fn forest(&self, x: f64, z: f64, resolution: f64) -> f64 {
        if self.blocks.is_empty() {
            return 0.0;
        }
        let mut level = 0;
        let mut size = CELL;
        while level + 1 < LEVELS && size < resolution {
            level += 1;
            size *= 4.0;
        }
        let (fx, fz) = (x / size - 0.5, z / size - 0.5);
        let (i, j) = (fx.floor() as i32, fz.floor() as i32);
        let (ti, tj) = (fx - i as f64, fz - j as f64);
        let v = |i, j| f64::from(self.value(level, i, j));
        (v(i, j) * (1.0 - tj) + v(i, j + 1) * tj) * (1.0 - ti)
            + (v(i + 1, j) * (1.0 - tj) + v(i + 1, j + 1) * tj) * ti
    }

    /// The mean tree cover of the square of `size` metres around `(x, z)`, 0
    /// to 1: sharper than [`Self::forest`] when zoomed out.
    pub fn share(&self, x: f64, z: f64, size: f64) -> f64 {
        if size <= CELL {
            return self.forest(x, z, size);
        }
        // The coarsest level with cells no larger than the square, and up to
        // 4 x 4 places in it.
        let mut level = 0;
        let mut cell = CELL;
        while level + 1 < LEVELS && cell * 4.0 <= size {
            level += 1;
            cell *= 4.0;
        }
        let n = (size / cell).ceil().min(4.0) as usize;
        let at = |v: f64, k: usize| {
            ((v + ((k as f64 + 0.5) / n as f64 - 0.5) * size) / cell).floor() as i32
        };
        let mut sum = 0.0;
        for a in 0..n {
            for b in 0..n {
                sum += f64::from(self.value(level, at(x, a), at(z, b)));
            }
        }
        sum / (n * n) as f64
    }

    /// Cells with any tree cover.
    pub fn cells(&self) -> usize {
        self.blocks
            .values()
            .map(|b| b.iter().filter(|&&v| v > 0).count())
            .sum()
    }
}

const FILE: &str = "landcover.bin.z";
/// The forests of the map itself, from its ground mesh ([`crate::mesh`]).
const DCS_FILE: &str = "forest.bin.z";

/// Stores a map's tree cover (replacing an earlier one): per block its
/// indices (i32, i32) and 64 x 64 bytes, zlib.
pub fn store(dir: &Path, cover: &LandCover) -> Result<()> {
    store_as(dir, FILE, cover)
}

/// Stores the map's own forests.
pub fn store_dcs(dir: &Path, cover: &LandCover) -> Result<()> {
    store_as(dir, DCS_FILE, cover)
}

fn store_as(dir: &Path, file: &str, cover: &LandCover) -> Result<()> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let mut keys: Vec<_> = cover.blocks.keys().copied().collect();
    keys.sort();
    for key in keys {
        z.write_all(&key.0.to_le_bytes())?;
        z.write_all(&key.1.to_le_bytes())?;
        z.write_all(&cover.blocks[&key])?;
    }
    std::fs::create_dir_all(dir)?;
    crate::write_file(&dir.join(file), &z.finish()?)?;
    Ok(())
}

/// A map's stored tree cover, if any.
pub fn load(dir: &Path) -> Result<Option<LandCover>> {
    load_from(dir, FILE)
}

/// Whether the map's own forests are stored.
pub fn has_dcs(dir: &Path) -> bool {
    dir.join(DCS_FILE).is_file()
}

/// The map's own forests, if read.
pub fn load_dcs(dir: &Path) -> Result<Option<LandCover>> {
    load_from(dir, DCS_FILE)
}

fn load_from(dir: &Path, name: &str) -> Result<Option<LandCover>> {
    let file = match std::fs::File::open(dir.join(name)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(file).read_to_end(&mut data)?;
    let size = 8 + (BLOCK * BLOCK) as usize;
    if data.len() % size != 0 {
        return Err(invalid(format!("{name}: damaged")));
    }
    let blocks = data
        .chunks_exact(size)
        .map(|r| {
            let key = (
                i32::from_le_bytes(r[0..4].try_into().unwrap()),
                i32::from_le_bytes(r[4..8].try_into().unwrap()),
            );
            (key, r[8..].to_vec().into_boxed_slice())
        })
        .collect();
    Ok(Some(LandCover::new(blocks)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_names() {
        assert_eq!(
            tile_name(42, 39),
            "ESA_WorldCover_10m_2021_v200_N42E039_Map.tif"
        );
        assert_eq!(
            tile_name(-3, -6),
            "ESA_WorldCover_10m_2021_v200_S03W006_Map.tif"
        );
    }

    fn forest_block() -> LandCover {
        // Block (0, 0) full of trees, block (0, 1) half.
        let mut blocks = HashMap::new();
        blocks.insert((0, 0), vec![255u8; 4096].into_boxed_slice());
        blocks.insert((0, 1), vec![128u8; 4096].into_boxed_slice());
        LandCover::new(blocks)
    }

    #[test]
    fn cover_by_level() {
        let c = forest_block();
        // Inside block (0, 0) at 50 m and at 800 m cells.
        assert!((c.forest(1000.0, 1000.0, 10.0) - 1.0).abs() < 1e-6);
        assert!((c.forest(1600.0, 1600.0, 800.0) - 1.0).abs() < 1e-6);
        // Block (0, 1): z 3200..6400.
        assert!((c.forest(1000.0, 4800.0, 10.0) - 128.0 / 255.0).abs() < 1e-6);
        // Outside.
        assert_eq!(c.forest(-5000.0, 1000.0, 10.0), 0.0);
        assert!((c.share(1000.0, 1000.0, 100.0) - 1.0).abs() < 1e-6);
        assert_eq!(c.share(-5000.0, 1000.0, 300.0), 0.0);
        assert_eq!(c.cells(), 8192);
    }

    #[test]
    fn stores_and_loads() {
        let dir = std::env::temp_dir().join(format!("dcsm-landcover-{}", std::process::id()));
        store(&dir, &forest_block()).unwrap();
        let c = load(&dir).unwrap().unwrap();
        assert_eq!(c.cells(), 8192);
        assert!((c.forest(1000.0, 4800.0, 10.0) - 128.0 / 255.0).abs() < 1e-6);
        assert!(load(&dir.join("none")).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

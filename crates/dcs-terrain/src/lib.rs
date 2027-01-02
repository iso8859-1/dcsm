//! DCS terrain data, sampled by the user's own DCS.
//!
//! Two sources fill a local cache, and [`Terrain`] answers queries from it:
//!
//! - *export missions*: ordinary missions whose script samples heights,
//!   surface types, airfields and map objects with the DCS scripting API and
//!   writes them to a file, collected by `dcsm terrain import`;
//! - the map's own files in the user's DCS install (`dcsm terrain read`):
//!   heights, road surfaces, forests and object sizes, without running DCS.
//!
//! - [`export`]: export missions (one overview per map, then area tiles at a
//!   chosen resolution);
//! - [`file`]: the export file format written by the mission script;
//! - [`cache`]: the local cache (compressed grids, airfields per map);
//! - [`features`]: map objects, roads and railways, exported tile by tile;
//! - [`water`]: water at 10 m along shores and rivers, from the same export;
//! - [`objects`]: all map objects by id (trees too), counted per cell;
//! - [`geo`]: DCS's conversion between map coordinates and latitude/longitude;
//! - [`landcover`]: forests from ESA WorldCover, per 50 m cell;
//! - [`landscape`]: the container of DCS's terrain files, and where they are;
//! - [`mesh`]: heights, road surfaces and forests from the ground mesh;
//! - [`roads`]: road and railway surfaces at 10 m;
//! - [`satellite`]: the satellite image, for the 3D view;
//! - [`scene`]: sizes of map objects;
//! - [`read`]: all of that from the map's files into the cache, when needed;
//! - [`Terrain`]: height and surface at a point, from the finest grid there.
//!
//! Coordinates are DCS map coordinates in metres: `x` north, `z` east.

pub mod airfields;
pub mod cache;
pub mod export;
pub mod features;
pub mod file;
pub mod geo;
mod grid;
pub mod jobs;
pub mod landcover;
pub mod landscape;
pub mod los;
pub mod mesh;
pub mod models;
pub mod objects;
pub mod patch;
pub mod read;
pub mod roadnet;
pub mod roads;
pub mod routes;
pub mod satellite;
pub mod scene;
mod terrain;
pub mod water;

pub use grid::{Grid, GridSpec, Surface};
pub use terrain::Terrain;

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// Invalid data, with a description of what and where.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Invalid(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// Writes a cache file whole or not at all: through a temporary file, so
/// that nobody (the editor while a map is read) sees half of one.
pub(crate) fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(format!(".{}.part", std::process::id()));
    let part = std::path::PathBuf::from(part);
    let done = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(invalid(format!("writing {}: {e}", path.display())));
    }
    Ok(())
}

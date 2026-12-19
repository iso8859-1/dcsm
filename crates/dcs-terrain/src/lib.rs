//! DCS terrain data, sampled by the user's own DCS.
//!
//! The terrain files of DCS are proprietary (and partly encrypted), so dcsm
//! does not read them. Instead it generates *export missions*: ordinary
//! missions whose script samples heights and surface types with the DCS
//! scripting API (`land.getHeight`, `land.getSurfaceType`) and writes them to a
//! file. `dcsm terrain import` collects those files into a local cache, and
//! [`Terrain`] answers queries from it.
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
//! - [`Terrain`]: height and surface at a point, from the finest grid there.
//!
//! Coordinates are DCS map coordinates in metres: `x` north, `z` east.

pub mod cache;
pub mod export;
pub mod features;
pub mod file;
pub mod geo;
mod grid;
pub mod landcover;
pub mod los;
pub mod objects;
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

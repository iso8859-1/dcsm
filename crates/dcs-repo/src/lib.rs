//! Git-friendly folder format for DCS missions.
//!
//! ```text
//! dcsm.lua                                  format = 2
//! data/mission.lua                          mission table without groups and editor state
//! data/warehouses.lua,
//! data/l10n/DEFAULT/dictionary.lua, ...     other Lua data entries of the .miz
//! scripts/*.lua                             the mission's scripts (l10n/DEFAULT/*.lua), byte for byte
//! files/theatre, ...                        all other .miz entries, byte for byte
//! groups/<side>/<country>/<category>/<group name>.lua
//! .dcsm/editor.lua                          DCS editor map view and currentKey (local, git-ignored)
//! .dcsm/options.lua                         your own game settings (local, git-ignored)
//! ```
//!
//! All Lua files use the compact repository layout of
//! [`dcs_lua::write_chunk_repo`], with keys in canonical order.
//!
//! - One file per group, so concurrent edits to different groups never conflict.
//! - Group order inside a category is not stored: the build sorts by `groupId`.
//! - Per-user data the DCS editor writes on every save is kept out of git: the
//!   map view, `currentKey` (a map-drawing counter) and the `options` entry (the saving player's game settings;
//!   mission-enforced settings are `mission.forcedOptions` and stay).
//! - `groupId`/`unitId` are still stored, because tasks and triggers reference
//!   them. The build rejects duplicates (e.g. two branches adding groups).
//!
//! Import and build work on an in-memory [`RepoFiles`]; [`RepoFiles::load`] and
//! [`RepoFiles::save`] connect it to a folder.

mod build;
mod files;
mod import;
mod names;
mod new;
pub mod scripts;
pub mod settings;
pub mod templates;
pub mod triggers;
mod warehouses;

pub use build::{BuildOptions, Built, RepoGroup, build, build_with, groups};
pub use files::{LocalState, MANAGED_DIRS, RepoFiles, ensure_git_files};
pub use import::{group_file, import};
pub use names::{collision_key, sanitize};
pub use new::{NewMission, new_mission};

use std::fmt;

/// Version of the folder format, stored in `dcsm.lua`.
pub const FORMAT_VERSION: i64 = 2;

/// Older formats this dcsm still reads. Format 1 kept scripts in
/// `files/l10n/DEFAULT/`; the next import moves them to `scripts/`.
pub const READ_FORMATS: [i64; 2] = [1, 2];

pub const MANIFEST: &str = "dcsm.lua";

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Miz(dcs_miz::Error),
    /// Invalid repository or mission content, with a description of where.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Miz(e) => e.fmt(f),
            Error::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<dcs_miz::Error> for Error {
    fn from(e: dcs_miz::Error) -> Self {
        Error::Miz(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// Coalition, country and category of a group, as used in its path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Slot {
    pub side: String,
    pub country_dir: String,
    pub category: dcs_model::Category,
}

impl Slot {
    pub fn dir(&self) -> String {
        format!(
            "groups/{}/{}/{}",
            self.side,
            self.country_dir,
            self.category.key()
        )
    }
}

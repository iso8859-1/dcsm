//! The `.miz` container: a zip archive holding Lua data files (`mission`,
//! `options`, `warehouses`, `l10n/<lang>/dictionary`, `l10n/<lang>/mapResource`),
//! the `theatre` name and arbitrary resources (scripts, images, sounds, kneeboards).

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::Path;

use dcs_lua::{Assignment, ParseError};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Zip(zip::result::ZipError),
    MissingEntry(String),
    NotUtf8(String),
    Lua { entry: String, error: ParseError },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Zip(e) => write!(f, "invalid .miz archive: {e}"),
            Error::MissingEntry(name) => write!(f, "entry '{name}' not found in .miz"),
            Error::NotUtf8(name) => write!(f, "entry '{name}' is not valid UTF-8"),
            Error::Lua { entry, error } => write!(f, "{entry}:{error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Zip(e) => Some(e),
            // Lua errors are fully described by Display (entry + position + message).
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        Error::Zip(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// True for entries that contain Lua *data* (as opposed to script resources,
/// which are real Lua code and stay opaque).
pub fn is_lua_data_entry(name: &str) -> bool {
    match name {
        "mission" | "options" | "warehouses" => true,
        _ => {
            name.starts_with("l10n/")
                && (name.ends_with("/dictionary") || name.ends_with("/mapResource"))
        }
    }
}

/// An in-memory `.miz`: entry name (always with `/` separators) to bytes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Miz {
    entries: BTreeMap<String, Vec<u8>>,
}

impl Miz {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::read(BufReader::new(File::open(path)?))
    }

    pub fn read(reader: impl Read + Seek) -> Result<Self> {
        let mut archive = ZipArchive::new(reader)?;
        let mut entries = BTreeMap::new();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            if file.is_dir() {
                continue;
            }
            let name = file.name()?.replace('\\', "/");
            let mut data = Vec::with_capacity(file.size() as usize);
            file.read_to_end(&mut data)?;
            entries.insert(name, data);
        }
        Ok(Miz { entries })
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let file = File::create(path)?;
        self.write(file)?;
        Ok(())
    }

    /// Writes the archive. Entries are written in name order, without timestamps
    /// that depend on the build time, so equal content gives an equal file.
    pub fn write<W: Write + Seek>(&self, writer: W) -> Result<W> {
        let mut zip = ZipWriter::new(writer);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default());
        for (name, data) in &self.entries {
            zip.start_file(name.as_str(), options)?;
            zip.write_all(data)?;
        }
        Ok(zip.finish()?)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    pub fn entry_names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn entry(&self, name: &str) -> Option<&[u8]> {
        self.entries.get(name).map(Vec::as_slice)
    }

    pub fn set_entry(&mut self, name: impl Into<String>, data: Vec<u8>) {
        self.entries.insert(name.into().replace('\\', "/"), data);
    }

    pub fn remove_entry(&mut self, name: &str) -> Option<Vec<u8>> {
        self.entries.remove(name)
    }

    pub fn text(&self, name: &str) -> Result<&str> {
        let data = self
            .entry(name)
            .ok_or_else(|| Error::MissingEntry(name.to_owned()))?;
        std::str::from_utf8(data).map_err(|_| Error::NotUtf8(name.to_owned()))
    }

    /// The `theatre` entry (map name, e.g. `Caucasus`), if present.
    pub fn theatre(&self) -> Option<&str> {
        self.text("theatre").ok().map(str::trim)
    }

    /// Names of all entries holding Lua data.
    pub fn lua_data_entries(&self) -> impl Iterator<Item = &str> {
        self.entry_names().filter(|n| is_lua_data_entry(n))
    }

    /// Parses a Lua data entry into its assignments.
    pub fn parse_lua(&self, name: &str) -> Result<Vec<Assignment>> {
        dcs_lua::parse_chunk(self.text(name)?).map_err(|error| Error::Lua {
            entry: name.to_owned(),
            error,
        })
    }

    /// Serializes assignments in DCS layout and stores them as an entry.
    pub fn set_lua(&mut self, name: &str, assignments: &[Assignment]) {
        let text = dcs_lua::write_chunk(assignments.iter().map(|(n, v)| (n.as_str(), v)));
        self.set_entry(name, text.into_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn write_then_read() {
        let mut miz = Miz::new();
        miz.set_entry("theatre", b"Caucasus".to_vec());
        let mission = dcs_lua::parse_chunk(r#"mission = { ["version"] = 21 }"#).unwrap();
        miz.set_lua("mission", &mission);
        miz.set_entry(
            "l10n\\DEFAULT\\script.lua",
            b"trigger.action.outText('hi', 5)".to_vec(),
        );

        let bytes = miz.write(Cursor::new(Vec::new())).unwrap().into_inner();
        let back = Miz::read(Cursor::new(&bytes)).unwrap();
        assert_eq!(back, miz);
        assert_eq!(back.theatre(), Some("Caucasus"));
        assert_eq!(back.parse_lua("mission").unwrap(), mission);
        assert_eq!(back.lua_data_entries().collect::<Vec<_>>(), ["mission"]);
        assert!(back.entry("l10n/DEFAULT/script.lua").is_some());

        // Deterministic output.
        let again = back.write(Cursor::new(Vec::new())).unwrap().into_inner();
        assert_eq!(bytes, again);
    }
}

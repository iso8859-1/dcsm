//! The binary container of DCS's terrain files (`.surface5`, `.scn5`), read
//! from the user's own DCS install, and where to find them.
//!
//! ```text
//! u32 version (2)   u32 header size (0x30)   u64 data offset
//! ... zeros up to 0x20
//! str type name     e.g. "landscape5::Surface5File"
//! ... metadata up to the data offset, then the data
//! ```
//!
//! A string is a u32 length and its bytes. Arrays are described in the
//! metadata by *streams*:
//!
//! ```text
//! u32 1   str name   u16 element type   u16 element size
//! u32 per primitive  u64 bytes          u48 offset from the data offset
//! ```
//!
//! The format is not documented: everything read is checked, and a file that
//! does not fit is an error, never a guess. The layout follows what
//! <https://github.com/dharmab/dcs-docs> (MIT) worked out.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::{Result, invalid};

const TYPE_NAME: usize = 0x20;
/// Metadata larger than this is not a terrain file we know (Cold War Germany,
/// the largest: 460 MB).
const MAX_METADATA: u64 = 4 << 30;

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn f32_at(b: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A string at `at` of at most `max` bytes, and where it ends.
pub(crate) fn str_at(b: &[u8], at: usize, max: usize) -> Option<(&str, usize)> {
    let n = u32_at(b, at)? as usize;
    if n > max {
        return None;
    }
    let end = at + 4 + n;
    Some((std::str::from_utf8(b.get(at + 4..end)?).ok()?, end))
}

/// An array in the data part of a file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stream {
    pub element: u16,
    pub size: u16,
    pub bytes: u64,
    pub offset: u64,
}

/// The stream described at `at`, with its name and where it ends.
pub(crate) fn stream_at(b: &[u8], at: usize) -> Option<(&str, Stream, usize)> {
    if u32_at(b, at)? != 1 {
        return None;
    }
    let (name, p) = str_at(b, at + 4, 32)?;
    let r = b.get(p..p + 22)?;
    let u16_ = |i: usize| u16::from_le_bytes([r[i], r[i + 1]]);
    let mut offset = [0u8; 8];
    offset[..6].copy_from_slice(&r[16..22]);
    Some((
        name,
        Stream {
            element: u16_(0),
            size: u16_(2),
            bytes: u64::from_le_bytes(r[8..16].try_into().ok()?),
            offset: u64::from_le_bytes(offset),
        },
        p + 22,
    ))
}

/// An opened terrain file: its metadata, and where its data starts.
pub(crate) struct Landscape {
    pub path: PathBuf,
    pub data: u64,
    pub meta: Vec<u8>,
    /// Where the metadata after the type name starts.
    pub body: usize,
}

impl Landscape {
    /// Opens a file, which must be of type `kind`.
    pub fn open(path: &Path, kind: &str) -> Result<Landscape> {
        let bad = |m: &str| invalid(format!("{}: {m}", path.display()));
        let mut f = File::open(path)?;
        let len = f.metadata()?.len();
        let mut head = [0u8; TYPE_NAME];
        f.read_exact(&mut head)
            .map_err(|_| bad("not a terrain file"))?;
        let data = u64::from_le_bytes(head[8..16].try_into().unwrap());
        if u32_at(&head, 0) != Some(2) || data < 0x30 || data > len || data > MAX_METADATA {
            return Err(bad("not a terrain file of a known version"));
        }
        f.seek(SeekFrom::Start(0))?;
        let mut meta = vec![0u8; data as usize];
        f.read_exact(&mut meta)?;
        let body = match str_at(&meta, TYPE_NAME, 200) {
            Some((k, end)) if k == kind => end,
            Some((k, _)) => return Err(bad(&format!("is a {k:?}, not a {kind:?}"))),
            None => return Err(bad("has no type name")),
        };
        Ok(Landscape {
            path: path.to_owned(),
            data,
            meta,
            body,
        })
    }

    /// Reads a stream's bytes with `file` (an open handle of this file).
    pub fn read(&self, file: &mut File, s: &Stream) -> Result<Vec<u8>> {
        let bad = || invalid(format!("{}: data out of bounds", self.path.display()));
        let start = self.data.checked_add(s.offset).ok_or_else(bad)?;
        let end = start.checked_add(s.bytes).ok_or_else(bad)?;
        if end > file.metadata()?.len() {
            return Err(bad());
        }
        file.seek(SeekFrom::Start(start))?;
        let mut out = vec![0u8; s.bytes as usize];
        file.read_exact(&mut out)?;
        Ok(out)
    }
}

/// The folder of a map in a DCS install: the one in `Mods/terrains` whose
/// `entry.lua` declares the theatre id.
pub fn terrain_dir(dcs: &Path, theatre: &str) -> Result<PathBuf> {
    let root = dcs.join("Mods").join("terrains");
    let entries =
        std::fs::read_dir(&root).map_err(|e| invalid(format!("{}: {e}", root.display())))?;
    let mut found = Vec::new();
    for e in entries {
        let dir = e?.path();
        let Ok(text) = std::fs::read(dir.join("entry.lua")) else {
            continue;
        };
        if let Some(id) = declared_id(&String::from_utf8_lossy(&text)) {
            if id == theatre {
                return Ok(dir);
            }
            found.push(id);
        }
    }
    found.sort();
    Err(invalid(format!(
        "{theatre} is not installed in {} (installed: {})",
        dcs.display(),
        found.join(", ")
    )))
}

/// The theatre ids of the maps in a DCS install, sorted.
pub fn installed(dcs: &Path) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for e in std::fs::read_dir(dcs.join("Mods").join("terrains"))? {
        if let Ok(text) = std::fs::read(e?.path().join("entry.lua")) {
            ids.extend(declared_id(&String::from_utf8_lossy(&text)));
        }
    }
    ids.sort();
    Ok(ids)
}

/// The value of `['id'] = "..."` in an `entry.lua`.
fn declared_id(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim();
        let rest = l
            .strip_prefix("['id']")
            .or_else(|| l.strip_prefix("[\"id\"]"))?;
        let rest = rest.trim_start().strip_prefix('=')?.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        Some(rest[1..].split(quote).next()?.to_owned())
    })
}

/// The files with extension `ext` in a folder of a map (the names' upper and
/// lower case differ between maps), sorted.
pub(crate) fn files_in(terrain: &Path, folder: &str, ext: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(terrain)? {
        let dir = e?.path();
        let named = dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(folder));
        if !named || !dir.is_dir() {
            continue;
        }
        for f in std::fs::read_dir(&dir)? {
            let f = f?.path();
            if f.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                files.push(f);
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The only file with extension `ext` in a folder of a map.
pub(crate) fn file_in(terrain: &Path, folder: &str, ext: &str) -> Result<PathBuf> {
    let mut files = files_in(terrain, folder, ext)?;
    match files.len() {
        1 => Ok(files.remove(0)),
        n => Err(invalid(format!(
            "{}: {n} .{ext} files in {folder}, expected one",
            terrain.display()
        ))),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn put_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    /// Describes `bytes` as a stream in `meta` and appends them to `data`.
    pub fn put_stream(
        meta: &mut Vec<u8>,
        data: &mut Vec<u8>,
        name: &str,
        element: u16,
        size: u16,
        bytes: &[u8],
    ) {
        meta.extend_from_slice(&1u32.to_le_bytes());
        put_str(meta, name);
        meta.extend_from_slice(&element.to_le_bytes());
        meta.extend_from_slice(&size.to_le_bytes());
        meta.extend_from_slice(&0u32.to_le_bytes());
        meta.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        meta.extend_from_slice(&(data.len() as u64).to_le_bytes()[..6]);
        data.extend_from_slice(bytes);
    }

    /// A whole file from its parts.
    pub fn file(kind: &str, meta: &[u8], data: &[u8]) -> Vec<u8> {
        let mut head = vec![0u8; TYPE_NAME];
        put_str(&mut head, kind);
        let start = (head.len() + meta.len()) as u64;
        head[0..4].copy_from_slice(&2u32.to_le_bytes());
        head[8..16].copy_from_slice(&start.to_le_bytes());
        [&head[..], meta, data].concat()
    }

    #[test]
    fn theatre_ids() {
        assert_eq!(
            declared_id("theatre =\n{\n\t['id'] = \"GermanyCW\";\n"),
            Some("GermanyCW".to_owned())
        );
        assert_eq!(
            declared_id("['update_id'] = \"X\"; ['id'] is not first"),
            None
        );
    }

    #[test]
    fn rejects_other_files() {
        let path = std::env::temp_dir().join(format!("dcsm-landscape-{}", std::process::id()));
        std::fs::write(&path, file("landscape5::sup5File", &[0; 32], &[])).unwrap();
        assert!(Landscape::open(&path, "landscape5::sup5File").is_ok());
        assert!(Landscape::open(&path, "landscape5::Surface5File").is_err());
        std::fs::write(&path, b"something else entirely, long enough").unwrap();
        assert!(Landscape::open(&path, "landscape5::sup5File").is_err());
        std::fs::remove_file(&path).unwrap();
    }
}

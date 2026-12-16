//! The export file written by the export mission script (`lua/export.lua`).
//!
//! A text file, one record per line:
//!
//! ```text
//! dcsm-terrain 1
//! theatre Caucasus
//! name Caucasus overview
//! kind overview|tile
//! grid <step> <x0> <z0> <nx> <nz>
//! h <i> <nz heights, 3 base-64 characters each: decimetres above -1000 m>
//! s <i> <nz surface codes, one digit each (land.SurfaceType)>
//! airbase <one-line Lua table>
//! done
//! ```
//!
//! `done` marks a complete export; `error <message>` a failed one.

use dcs_lua::Value;

use crate::{Grid, GridSpec, Result, invalid};

pub const FORMAT: u32 = 1;

/// A complete export.
#[derive(Debug)]
pub struct Export {
    pub theatre: String,
    pub name: String,
    /// An overview of the whole map (replaces the previous one in the cache).
    pub overview: bool,
    pub grid: Option<Grid>,
    /// One table per airfield, helipad or ship (see `export.lua`).
    pub airbases: Vec<Value>,
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn decode_heights(text: &str, n: usize, line: usize) -> Result<Vec<f32>> {
    let mut table = [255u8; 256];
    for (i, &c) in ALPHABET.iter().enumerate() {
        table[c as usize] = i as u8;
    }
    let bytes = text.as_bytes();
    if bytes.len() != n * 3 {
        return Err(invalid(format!(
            "line {line}: {} height characters, expected {}",
            bytes.len(),
            n * 3
        )));
    }
    bytes
        .chunks_exact(3)
        .map(|c| {
            let d = |b: u8| match table[b as usize] {
                255 => Err(invalid(format!(
                    "line {line}: invalid character {:?}",
                    b as char
                ))),
                v => Ok(u32::from(v)),
            };
            let v = d(c[0])? * 4096 + d(c[1])? * 64 + d(c[2])?;
            Ok((f64::from(v) / 10.0 - 1000.0) as f32)
        })
        .collect()
}

/// Parses an export file. Incomplete or failed exports are errors.
pub fn parse(text: &str) -> Result<Export> {
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l));
    match lines.next() {
        Some((_, l)) if l.trim() == format!("dcsm-terrain {FORMAT}") => {}
        Some((_, l)) if l.starts_with("dcsm-terrain ") => {
            return Err(invalid(format!("unsupported export format: {l}")));
        }
        _ => return Err(invalid("not a dcsm terrain export")),
    }
    let mut theatre = None;
    let mut name = String::new();
    let mut overview = false;
    let mut spec: Option<GridSpec> = None;
    // Samples of the grid, and which of them the export has written.
    let mut heights: Vec<f32> = Vec::new();
    let mut surface: Vec<u8> = Vec::new();
    let mut has_h: Vec<bool> = Vec::new();
    let mut has_s: Vec<bool> = Vec::new();
    let mut airbases = Vec::new();
    let mut done = false;

    for (n, line) in lines {
        let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "theatre" => theatre = Some(rest.trim().to_owned()),
            "name" => name = rest.trim().to_owned(),
            "kind" => overview = rest.trim() == "overview",
            "grid" => {
                let f: Vec<&str> = rest.split_whitespace().collect();
                let num = |s: &str| -> Result<f64> {
                    s.parse()
                        .map_err(|_| invalid(format!("line {n}: bad number {s:?}")))
                };
                let int = |s: &str| -> Result<usize> {
                    s.parse()
                        .map_err(|_| invalid(format!("line {n}: bad count {s:?}")))
                };
                if f.len() != 5 {
                    return Err(invalid(format!("line {n}: grid needs 5 values")));
                }
                let s = GridSpec {
                    step: num(f[0])?,
                    x0: num(f[1])?,
                    z0: num(f[2])?,
                    nx: int(f[3])?,
                    nz: int(f[4])?,
                };
                if s.step <= 0.0 || s.nx == 0 || s.nz == 0 {
                    return Err(invalid(format!("line {n}: empty grid")));
                }
                heights = vec![0.0; s.points()];
                surface = vec![0; s.points()];
                has_h = vec![false; s.points()];
                has_s = vec![false; s.points()];
                spec = Some(s);
            }
            "h" | "s" => {
                // `h <row> [<first column>] <data>`: a whole row, or a piece
                // of one (exports sample in strips).
                let s = spec.ok_or_else(|| invalid(format!("line {n}: row before grid")))?;
                let f: Vec<&str> = rest.split(' ').collect();
                let (row, col, data) = match f.as_slice() {
                    [row, data] => (*row, "0", *data),
                    [row, col, data] => (*row, *col, *data),
                    _ => return Err(invalid(format!("line {n}: bad row record"))),
                };
                let row: usize = row
                    .parse()
                    .ok()
                    .filter(|&r| r < s.nx)
                    .ok_or_else(|| invalid(format!("line {n}: bad row {row:?}")))?;
                let col: usize = col
                    .parse()
                    .ok()
                    .filter(|&c| c < s.nz)
                    .ok_or_else(|| invalid(format!("line {n}: bad column {col:?}")))?;
                let start = row * s.nz + col;
                if key == "h" {
                    let len = data.len() / 3;
                    if col + len > s.nz {
                        return Err(invalid(format!("line {n}: row too long")));
                    }
                    let values = decode_heights(data, len, n)?;
                    heights[start..start + len].copy_from_slice(&values);
                    has_h[start..start + len].fill(true);
                } else {
                    let codes: Vec<u8> = data
                        .bytes()
                        .map(|b| {
                            b.checked_sub(b'0')
                                .filter(|c| *c <= 9)
                                .ok_or_else(|| invalid(format!("line {n}: bad surface code")))
                        })
                        .collect::<Result<_>>()?;
                    if col + codes.len() > s.nz {
                        return Err(invalid(format!("line {n}: row too long")));
                    }
                    surface[start..start + codes.len()].copy_from_slice(&codes);
                    has_s[start..start + codes.len()].fill(true);
                }
            }
            "airbase" => {
                let value = dcs_lua::parse_value(rest)
                    .map_err(|e| invalid(format!("line {n}: airbase: {e}")))?;
                airbases.push(value);
            }
            "error" => return Err(invalid(format!("the export failed in DCS: {rest}"))),
            "done" => done = true,
            "" => {}
            other => return Err(invalid(format!("line {n}: unknown record {other:?}"))),
        }
    }

    let theatre = theatre.ok_or_else(|| invalid("no theatre"))?;
    let sampled = has_h.iter().zip(&has_s).filter(|(h, s)| **h && **s).count();
    if !done {
        return Err(invalid(format!(
            "incomplete export ({}% sampled): still running in DCS, or stopped early",
            (sampled * 100).checked_div(heights.len()).unwrap_or(0)
        )));
    }
    let grid = match spec {
        None => None,
        Some(spec) => {
            if sampled != spec.points() {
                return Err(invalid(format!(
                    "{} of {} samples are missing",
                    spec.points() - sampled,
                    spec.points()
                )));
            }
            let (h, s) = (heights, surface);
            Some(Grid {
                spec,
                heights: h,
                surface: s,
            })
        }
    };
    Ok(Export {
        theatre,
        name,
        overview,
        grid,
        airbases,
    })
}

/// A small complete export, for tests.
#[cfg(test)]
pub(crate) fn tests_sample() -> String {
    tests::sample()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(h: f64) -> String {
        let v = ((h + 1000.0) * 10.0).round() as usize;
        [v / 4096, v / 64 % 64, v % 64]
            .iter()
            .map(|&i| ALPHABET[i] as char)
            .collect()
    }

    pub(crate) fn sample() -> String {
        let row = |hs: [f64; 3]| hs.iter().map(|&h| enc(h)).collect::<String>();
        format!(
            "dcsm-terrain 1\ntheatre Caucasus\nname test\nkind tile\ngrid 100 1000 -500 2 3\n\
             h 0 {}\ns 0 113\nh 1 {}\ns 1 145\n\
             airbase {{[\"name\"]=\"Kutaisi\",[\"id\"]=26,[\"runways\"]={{[1]={{[\"name\"]=\"25\",[\"length\"]=2419.03}}}}}}\n\
             done\n",
            row([12.3, -5.0, 0.0]),
            row([4321.0, 100.5, 0.0]),
        )
    }

    #[test]
    fn rows_in_pieces() {
        // Strips of 2 columns, then the last column: as the export writes them.
        let text = format!(
            "dcsm-terrain 1\ntheatre Caucasus\nname test\nkind tile\ngrid 100 0 0 2 3\n\
             h 0 0 {a}\ns 0 0 11\nh 1 0 {b}\ns 1 0 14\n\
             h 0 2 {c}\ns 0 2 3\nh 1 2 {d}\ns 1 2 5\ndone\n",
            a = enc(1.0) + &enc(2.0),
            b = enc(4.0) + &enc(5.0),
            c = enc(3.0),
            d = enc(6.0),
        );
        let g = parse(&text).unwrap().grid.unwrap();
        assert_eq!(g.heights, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(g.surface, vec![1, 1, 3, 1, 4, 5]);

        // A missing piece is an error even with `done`.
        let missing = text.replace(&format!("h 1 2 {}\n", enc(6.0)), "");
        let err = parse(&missing).unwrap_err().to_string();
        assert!(err.contains("1 of 6 samples are missing"), "{err}");
    }

    #[test]
    fn parses_a_complete_export() {
        let e = parse(&sample()).unwrap();
        assert_eq!(e.theatre, "Caucasus");
        assert_eq!(e.name, "test");
        let g = e.grid.unwrap();
        assert_eq!(
            g.spec,
            GridSpec {
                x0: 1000.0,
                z0: -500.0,
                step: 100.0,
                nx: 2,
                nz: 3
            }
        );
        assert_eq!(g.heights, vec![12.3, -5.0, 0.0, 4321.0, 100.5, 0.0]);
        assert_eq!(g.surface, vec![1, 1, 3, 1, 4, 5]);
        assert_eq!(e.airbases.len(), 1);
        let ab = e.airbases[0].as_table().unwrap();
        assert_eq!(ab.get("name").and_then(Value::as_str), Some("Kutaisi"));
    }

    #[test]
    fn incomplete_and_failed_exports_are_errors() {
        let text = sample();
        let partial = &text[..text.find("h 1").unwrap()];
        let err = parse(partial).unwrap_err().to_string();
        assert!(err.contains("incomplete export (50% sampled)"), "{err}");
        let failed = text.replace("done\n", "error no land found\n");
        assert!(
            parse(&failed)
                .unwrap_err()
                .to_string()
                .contains("no land found")
        );
        assert!(parse("hello").is_err());
    }
}

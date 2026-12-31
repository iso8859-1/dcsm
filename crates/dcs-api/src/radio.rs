//! Channel presets of the radios in player aircraft. Which radios an
//! aircraft has, with their channels, ranges and defaults, stands in its Lua
//! files in the DCS install (`panelRadio`); they are read as text, not run.
//! For the few types without readable files there is a list, `radios.lua`.
//! The rules follow the DCS mission editor (`me_panelRadio.lua`): a mission
//! stores all channels of a unit or none, and channels marked `connect` go
//! with the group's frequency.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use dcs_lua::{Table, Value};
use dcs_model::{Group, Unit};
use serde::{Deserialize, Serialize};

pub const AM: i64 = 0;
pub const FM: i64 = 1;
/// In ranges only: either one.
const AM_AND_FM: i64 = 2;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Range {
    /// MHz.
    pub min: f64,
    pub max: f64,
    /// 0 AM, 1 FM, 2 either; `None`: not said.
    pub modulation: Option<i64>,
    /// What a frequency new in the range gets, where both are possible.
    #[serde(skip)]
    default: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
struct Channel {
    name: String,
    /// MHz.
    default: f64,
    /// As the cockpit shows it, e.g. "AM".
    modulation: Option<String>,
    editable_name: bool,
    connect: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Radio {
    name: String,
    /// The cockpit counts in kHz.
    khz: bool,
    ranges: Vec<Range>,
    /// The mission stores a modulation per channel.
    modulations: bool,
    channels: Vec<Channel>,
}

/// A channel of a unit as it is now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChannelView {
    pub name: String,
    /// MHz.
    pub frequency: f64,
    /// 0 AM, 1 FM, if known.
    pub modulation: Option<i64>,
    /// AM or FM can be chosen at this frequency.
    pub choice: bool,
    pub editable_name: bool,
    /// Goes with the group's frequency.
    pub connect: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RadioView {
    pub name: String,
    /// The cockpit counts in kHz.
    pub khz: bool,
    /// Empty: not known.
    pub ranges: Vec<Range>,
    pub channels: Vec<ChannelView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Radios {
    /// The names, ranges and defaults are those of DCS; otherwise only what
    /// the mission stores.
    pub known: bool,
    /// The mission stores channels for this unit; otherwise it has the
    /// aircraft's defaults.
    pub set: bool,
    pub radios: Vec<RadioView>,
}

/// A change to one channel; unset fields stay.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChannelChange {
    /// Counted from 0.
    pub radio: usize,
    pub channel: usize,
    /// MHz.
    pub frequency: Option<f64>,
    pub modulation: Option<i64>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RadioChange {
    /// All channels as this unit of the group has them.
    pub copy_from: Option<usize>,
    /// Back to the aircraft's defaults.
    pub reset: bool,
    pub channels: Vec<ChannelChange>,
}

pub fn is_player(u: &Unit) -> bool {
    matches!(u.skill.as_deref(), Some("Player" | "Client"))
}

// ---- reading DCS's files ----

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Number(f64),
    Mark(char),
}

fn tokens(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // `[[`, `[=[`, ...: where the text begins, and what ends it.
    let long = |i: usize| -> Option<(usize, String)> {
        let level = b.get(i + 1..)?.iter().take_while(|c| **c == b'=').count();
        (b[i] == b'[' && b.get(i + 1 + level) == Some(&b'['))
            .then(|| (i + 2 + level, format!("]{}]", "=".repeat(level))))
    };
    let find = |from: usize, what: &str| {
        b[from..]
            .windows(what.len())
            .position(|w| w == what.as_bytes())
            .map_or(b.len(), |p| from + p)
    };
    while i < b.len() {
        let c = b[i];
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            i = match b.get(i + 2).and_then(|_| long(i + 2)) {
                Some((from, end)) => (find(from, &end) + end.len()).min(b.len()),
                None => find(i, "\n"),
            };
        } else if c == b'"' || c == b'\'' {
            let mut text = Vec::new();
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                }
                text.push(b[i]);
                i += 1;
            }
            i += 1;
            out.push(Token::Text(String::from_utf8_lossy(&text).into_owned()));
        } else if let Some((from, end)) = long(i) {
            let to = find(from, &end);
            out.push(Token::Text(
                String::from_utf8_lossy(&b[from..to]).into_owned(),
            ));
            i = (to + end.len()).min(b.len());
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let from = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Token::Word(src[from..i].to_owned()));
        } else if c.is_ascii_digit() {
            let from = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                i += 1;
            }
            out.push(Token::Number(src[from..i].parse().unwrap_or(0.0)));
        } else {
            if !c.is_ascii_whitespace() && c.is_ascii() {
                out.push(Token::Mark(c as char));
            }
            i += 1;
        }
    }
    out
}

/// The end (exclusive) of the table that starts at `from`.
fn table_end(t: &[Token], from: usize) -> usize {
    let mut depth = 0;
    for (i, x) in t.iter().enumerate().skip(from) {
        match x {
            Token::Mark('{') => depth += 1,
            Token::Mark('}') => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    t.len()
}

/// A table as plain data: translated texts become their text, DCS's names
/// for modulations numbers, and radios defined elsewhere are put in.
fn plain(t: &[Token], named: &HashMap<String, Vec<Token>>, depth: usize, out: &mut String) {
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Token::Word(w) => {
                let is_key = t.get(i + 1) == Some(&Token::Mark('='));
                match (w.as_str(), named.get(w)) {
                    (w, _) if is_key => out.push_str(w),
                    ("true" | "false", _) => out.push_str(w),
                    ("MODULATION_AM", _) => out.push('0'),
                    ("MODULATION_FM", _) => out.push('1'),
                    ("MODULATION_AM_AND_FM", _) => out.push('2'),
                    // `_("text")`
                    ("_", _) if t.get(i + 1) == Some(&Token::Mark('(')) => {
                        i += 1;
                        let end = t[i..].iter().position(|x| *x == Token::Mark(')'));
                        let end = end.map_or(t.len(), |e| i + e);
                        plain(&t[i + 1..end], named, depth + 1, out);
                        i = end;
                    }
                    (_, Some(x)) if depth < 8 => plain(x, named, depth + 1, out),
                    _ => out.push_str("false"),
                }
            }
            Token::Text(s) => out.push_str(&format!(
                "\"{}\"",
                s.replace('\\', "\\\\").replace('"', "\\\"")
            )),
            Token::Number(n) => out.push_str(&n.to_string()),
            Token::Mark(c) => out.push(*c),
        }
        out.push(' ');
        i += 1;
    }
}

fn num(t: &Table, key: &str) -> Option<f64> {
    t.get(key).and_then(Value::as_f64)
}

fn text(t: &Table, key: &str) -> Option<String> {
    t.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// The values under 1, 2, 3, ... up to the first gap.
fn list(t: &Table) -> impl Iterator<Item = &Value> {
    (1i64..).map_while(|i| t.get(i))
}

fn radios(t: &Table) -> Vec<Radio> {
    let range = |t: &Table| {
        let modulation = |k: &str| t.get(k).and_then(Value::as_i64);
        Some(Range {
            min: num(t, "min")?,
            max: num(t, "max")?,
            modulation: modulation("modulation"),
            default: modulation("modulationDef"),
        })
    };
    list(t)
        .filter_map(Value::as_table)
        .map(|r| {
            let given = r.get("range").and_then(Value::as_table);
            let one = given.and_then(range);
            let channels = r.get("channels").and_then(Value::as_table);
            Radio {
                name: text(r, "name").unwrap_or_else(|| "Radio".to_owned()),
                khz: text(r, "displayUnits").as_deref() == Some("kHz"),
                modulations: one.is_none() && given.is_some(),
                ranges: match one {
                    Some(x) => vec![x],
                    None => given
                        .into_iter()
                        .flat_map(list)
                        .filter_map(|v| range(v.as_table()?))
                        .collect(),
                },
                channels: channels
                    .into_iter()
                    .flat_map(list)
                    .filter_map(Value::as_table)
                    .enumerate()
                    .map(|(i, c)| Channel {
                        name: text(c, "name").unwrap_or_else(|| format!("Channel {}", i + 1)),
                        default: num(c, "default").unwrap_or(0.0),
                        modulation: text(c, "modulation"),
                        editable_name: c.get("editableName") == Some(&Value::Bool(true)),
                        connect: c.get("connect") == Some(&Value::Bool(true)),
                    })
                    .collect(),
            }
        })
        .collect()
}

/// One Lua file of an aircraft module.
struct File {
    tokens: Vec<Token>,
    /// Types it defines itself.
    names: HashSet<String>,
    /// All texts in it but those to show.
    texts: HashSet<String>,
    radios: Option<Vec<Radio>>,
    /// The function around the radios, which other files call for variants.
    function: Option<String>,
}

fn read_file(src: &str) -> File {
    let t = tokens(src);
    let word = |i: usize| match t.get(i) {
        Some(Token::Word(w)) => Some(w.as_str()),
        _ => None,
    };
    let set = |i: usize| t.get(i + 1) == Some(&Token::Mark('='));
    let mut constants: HashMap<&str, &str> = HashMap::new();
    let mut names = HashSet::new();
    let mut texts = HashSet::new();
    for i in 0..t.len() {
        if let Token::Text(s) = &t[i] {
            // `_("...")` is a text to show, not a type.
            let shown =
                i >= 2 && t[i - 1] == Token::Mark('(') && t[i - 2] == Token::Word("_".to_owned());
            if !shown {
                texts.insert(s.clone());
            }
        }
        let Some(w) = word(i).filter(|_| set(i)) else {
            continue;
        };
        if let Some(Token::Text(s)) = t.get(i + 2) {
            constants.insert(w, s);
        }
        if w == "Name" {
            for x in &t[i + 2..] {
                match x {
                    Token::Text(s) => {
                        names.insert(s.clone());
                    }
                    Token::Word(w) => {
                        names.extend(constants.get(w.as_str()).map(|s| (*s).to_owned()));
                    }
                    Token::Mark('.') => {}
                    Token::Mark(_) | Token::Number(_) => break,
                }
            }
        }
    }
    File {
        names,
        texts,
        radios: None,
        function: None,
        tokens: t,
    }
}

/// Radios per aircraft type, from the files of one module.
fn read_module(sources: &[String]) -> HashMap<String, Vec<Radio>> {
    const KEY: &str = "panelRadio";
    let mut out = HashMap::new();
    if !sources.iter().any(|s| s.contains(KEY)) {
        return out;
    }
    let mut files: Vec<File> = sources.iter().map(|s| read_file(s)).collect();
    let is = |t: &[Token], i: usize, c: char| t.get(i) == Some(&Token::Mark(c));
    // `panelRadio_X = { ... }`
    let mut named: HashMap<String, Vec<Token>> = HashMap::new();
    for f in &files {
        let t = &f.tokens;
        for i in 0..t.len() {
            if let Token::Word(w) = &t[i]
                && w.len() > KEY.len()
                && w.starts_with(KEY)
                && is(t, i + 1, '=')
                && is(t, i + 2, '{')
            {
                named.insert(w.clone(), t[i + 2..table_end(t, i + 2)].to_vec());
            }
        }
    }
    for f in &mut files {
        let t = &f.tokens;
        let mut function = None;
        for i in 0..t.len() {
            let Token::Word(w) = &t[i] else {
                continue;
            };
            if w == "function"
                && let Some(Token::Word(name)) = t.get(i + 1)
            {
                function = Some(name.clone());
            }
            if w != KEY || !is(t, i + 1, '=') {
                continue;
            }
            let end = match is(t, i + 2, '{') {
                true => table_end(t, i + 2),
                false => (i + 3).min(t.len()),
            };
            let mut src = String::new();
            plain(&t[i + 2..end], &named, 0, &mut src);
            let v = dcs_lua::parse_value(&src);
            if let Some(r) = v.ok().as_ref().and_then(Value::as_table).map(radios)
                && !r.is_empty()
            {
                f.radios = Some(r);
                f.function = function.clone();
            }
        }
    }
    // The surest wins: the file names the type it defines; another file calls
    // the function with it; or the text just stands beside the radios.
    let with = |f: &'_ File| f.radios.clone();
    for f in &files {
        if let Some(r) = with(f) {
            for n in &f.names {
                out.insert(n.clone(), r.clone());
            }
        }
    }
    for f in files.iter().filter(|f| f.radios.is_none()) {
        let calls = |name: &str| {
            let word = Token::Word(name.to_owned());
            f.tokens
                .windows(2)
                .any(|w| w[0] == word && w[1] == Token::Mark('('))
        };
        let from = files
            .iter()
            .find(|o| o.function.as_deref().is_some_and(calls));
        if let Some(r) = from.and_then(with) {
            for n in &f.texts {
                out.entry(n.clone()).or_insert_with(|| r.clone());
            }
        }
    }
    for f in &files {
        // `make_X('type', ...)`
        let arguments = f.tokens.windows(3).filter_map(|w| match w {
            [Token::Word(_), Token::Mark('('), Token::Text(s)] => Some(s),
            _ => None,
        });
        let arguments: HashSet<&String> = arguments.collect();
        let sure = |n: &&String| f.names.is_empty() || arguments.contains(n);
        if let Some(r) = with(f) {
            for n in f.texts.iter().filter(sure) {
                out.entry(n.clone()).or_insert_with(|| r.clone());
            }
        }
    }
    out
}

/// The radios of the aircraft in a DCS install and in the user's mods.
#[derive(Debug, Default)]
pub struct Definitions(HashMap<String, Vec<Radio>>);

impl Definitions {
    pub fn get(&self, type_name: &str) -> Option<&[Radio]> {
        self.0.get(type_name).map(Vec::as_slice)
    }

    /// The types DCS has no readable files for.
    fn bundled() -> HashMap<String, Vec<Radio>> {
        let chunk = dcs_lua::parse_chunk(include_str!("radios.lua")).unwrap_or_default();
        let types = chunk.first().and_then(|(_, v)| v.as_table());
        types
            .into_iter()
            .flat_map(Table::iter)
            .filter_map(|(k, v)| match k {
                dcs_lua::Key::Str(t) => Some((t.clone(), radios(v.as_table()?))),
                _ => None,
            })
            .collect()
    }

    pub fn read(dcs: Option<&Path>, saved: Option<&Path>) -> Definitions {
        let entries = |dir: &Path| -> Vec<PathBuf> {
            let mut l: Vec<PathBuf> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .filter_map(|e| Some(e.ok()?.path()))
                .collect();
            l.sort();
            l
        };
        // Nothing of interest, but many files.
        const SKIP: [&str; 14] = [
            "bazar",
            "cockpit",
            "doc",
            "input",
            "liveries",
            "missions",
            "options",
            "shapes",
            "skins",
            "sounds",
            "textures",
            "theme",
            "unitpayloads",
            "effects",
        ];
        fn collect(
            dir: &Path,
            depth: usize,
            entries: &dyn Fn(&Path) -> Vec<PathBuf>,
            out: &mut Vec<String>,
        ) {
            for p in entries(dir) {
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")) {
                    let bytes = std::fs::read(&p).unwrap_or_default();
                    // Text positions are byte positions: keep them ASCII.
                    out.push(String::from_utf8_lossy(&bytes).into_owned());
                } else if depth < 3 && p.is_dir() {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    if !SKIP.contains(&name.to_lowercase().as_str()) {
                        collect(&p, depth + 1, entries, out);
                    }
                }
            }
        }
        let tops = [
            dcs.map(|d| d.join("CoreMods")),
            dcs.map(|d| d.join("Mods")),
            saved.map(|d| d.join("Mods")),
        ];
        let mut out = Definitions::bundled();
        for kind in tops.iter().flatten().flat_map(|t| entries(t)) {
            for module in entries(&kind) {
                let mut sources = Vec::new();
                collect(&module, 0, &entries, &mut sources);
                out.extend(read_module(&sources));
            }
        }
        Definitions(out)
    }
}

// ---- the mission's side ----

fn stored(u: &Unit) -> Option<&Table> {
    u.extra.get("Radio").and_then(Value::as_table)
}

fn part<'a>(radio: &'a Table, key: &str) -> Option<&'a Table> {
    radio.get(key).and_then(Value::as_table)
}

/// A frequency lies in one of the ranges; with none known, anything does.
fn range_of(ranges: &[Range], f: f64) -> Option<&Range> {
    ranges
        .iter()
        .find(|r| f >= r.min - 1e-6 && f <= r.max + 1e-6)
}

/// Radios of a type DCS's files say nothing about, as a mission stores them.
fn from_mission(t: &Table) -> Vec<Radio> {
    list(t)
        .filter_map(Value::as_table)
        .enumerate()
        .map(|(i, r)| Radio {
            name: format!("Radio {}", i + 1),
            khz: false,
            ranges: Vec::new(),
            modulations: part(r, "modulations").is_some_and(|m| !m.is_empty()),
            channels: part(r, "channels")
                .into_iter()
                .flat_map(list)
                .enumerate()
                .map(|(k, f)| Channel {
                    name: format!("Channel {}", k + 1),
                    default: f.as_f64().unwrap_or(0.0),
                    modulation: None,
                    editable_name: false,
                    connect: false,
                })
                .collect(),
        })
        .collect()
}

/// The group's frequency and modulation.
fn of_group(g: &Group) -> (Option<f64>, i64) {
    let x = &g.extra;
    (
        x.get("frequency").and_then(Value::as_f64),
        x.get("modulation").and_then(Value::as_i64).unwrap_or(AM),
    )
}

/// The modulation of a channel at a frequency new to it.
fn modulation_at(r: &Radio, f: f64, now: Option<i64>, group: i64) -> i64 {
    match range_of(&r.ranges, f) {
        Some(Range {
            modulation: Some(AM_AND_FM),
            default,
            ..
        }) => now.or(*default).unwrap_or(group),
        Some(Range {
            modulation: Some(m),
            ..
        }) => *m,
        _ => now.unwrap_or(group),
    }
}

/// Whether a channel that goes with the group's frequency can have it.
fn follows(r: &Radio, f: f64, modulation: i64) -> bool {
    range_of(&r.ranges, f).is_some_and(|x| {
        x.modulation
            .is_none_or(|m| m == AM_AND_FM || m == modulation)
    })
}

/// All channels of a radio: from the mission, else the defaults.
fn channels(r: &Radio, now: Option<&Table>, g: &Group) -> Vec<(f64, Option<i64>, Option<String>)> {
    let (frequency, modulation) = of_group(g);
    (r.channels.iter().enumerate())
        .map(|(i, c)| {
            let i = i as i64 + 1;
            let at = |key: &str| now.and_then(|n| part(n, key)).and_then(|t| t.get(i));
            // Without channels in the mission, the group's frequency counts.
            let group =
                frequency.filter(|f| now.is_none() && c.connect && follows(r, *f, modulation));
            let f = at("channels")
                .and_then(Value::as_f64)
                .or(group)
                .unwrap_or(c.default);
            let m = at("modulations").and_then(Value::as_i64);
            let m = match (m, group) {
                (Some(m), _) => Some(m),
                (None, Some(_)) => Some(modulation),
                (None, None) => None,
            };
            let m = r.modulations.then(|| modulation_at(r, f, m, modulation));
            let name = at("channelsNames").and_then(Value::as_str);
            let name = name
                .map(str::to_owned)
                .or(c.editable_name.then(|| c.name.clone()));
            (f, m, name.filter(|_| c.editable_name))
        })
        .collect()
}

/// The radios of a type: DCS's own, or as the unit or another one of its type
/// has them in the mission.
pub fn radios_of(
    defs: &Definitions,
    u: &Unit,
    others: &mut dyn Iterator<Item = &Unit>,
) -> Option<(bool, Vec<Radio>)> {
    if let Some(r) = defs.get(&u.type_name) {
        return Some((true, r.to_vec()));
    }
    let t = stored(u).or_else(|| {
        others
            .filter(|o| o.type_name == u.type_name)
            .find_map(stored)
    })?;
    Some((false, from_mission(t))).filter(|(_, r)| !r.is_empty())
}

/// The channels of a unit as they are.
pub fn view(known: bool, radios: &[Radio], g: &Group, u: &Unit) -> Radios {
    let now = stored(u);
    let view = |(i, r): (usize, &Radio)| {
        let t = now
            .and_then(|n| n.get(i as i64 + 1))
            .and_then(Value::as_table);
        let all = channels(r, t, g).into_iter().zip(&r.channels);
        RadioView {
            name: r.name.clone(),
            khz: r.khz,
            ranges: r.ranges.clone(),
            channels: all
                .map(|((frequency, m, name), c)| ChannelView {
                    name: name.unwrap_or_else(|| c.name.clone()),
                    frequency,
                    modulation: m.or(match c.modulation.as_deref() {
                        Some("AM") => Some(AM),
                        Some("FM") => Some(FM),
                        _ => range_of(&r.ranges, frequency).and_then(|x| x.modulation),
                    }),
                    choice: r.modulations
                        && range_of(&r.ranges, frequency)
                            .map_or(r.ranges.is_empty(), |x| x.modulation == Some(AM_AND_FM)),
                    editable_name: c.editable_name,
                    connect: c.connect,
                })
                .collect(),
        }
    };
    Radios {
        known,
        set: now.is_some(),
        radios: radios.iter().enumerate().map(view).collect(),
    }
}

/// Puts all channels of a unit into the mission, keeping what is there.
fn fill<'a>(radios: &[Radio], g: &Group, u: &'a mut Unit) -> Result<&'a mut Table, String> {
    let mut t = stored(u).cloned().unwrap_or_default();
    for (i, r) in radios.iter().enumerate() {
        let key = i as i64 + 1;
        let old = t.get(key).and_then(Value::as_table).cloned();
        let all = channels(r, old.as_ref(), g);
        let mut radio = old.unwrap_or_default();
        for name in ["channels", "modulations", "channelsNames"] {
            if part(&radio, name).is_none() {
                radio.insert(name, Value::Table(Table::new()));
            }
        }
        let mut put = |name: &str, k: i64, v: Value| {
            if let Some(t) = radio.get_mut(name).and_then(Value::as_table_mut) {
                t.insert(k, v);
            }
        };
        for (k, (f, m, name)) in all.into_iter().enumerate() {
            let k = k as i64 + 1;
            put("channels", k, Value::number(f));
            if let Some(m) = m {
                put("modulations", k, Value::Int(m));
            }
            if let Some(name) = name {
                put("channelsNames", k, Value::Str(name));
            }
        }
        t.insert(key, Value::Table(radio));
    }
    u.extra.insert("Radio", Value::Table(t));
    let t = u.extra.get_mut("Radio").and_then(Value::as_table_mut);
    t.ok_or_else(|| "no radios".to_owned())
}

fn put(t: &mut Table, radio: usize, key: &str, channel: usize, v: Value) {
    let t = t.get_mut(radio as i64 + 1).and_then(Value::as_table_mut);
    let t = t.and_then(|t| t.get_mut(key)).and_then(Value::as_table_mut);
    if let Some(t) = t {
        t.insert(channel as i64 + 1, v);
    }
}

fn ranges_text(r: &Radio) -> String {
    let k = if r.khz { 1000.0 } else { 1.0 };
    let round = |v: f64| (v * k * 1e4).round() / 1e4;
    let l: Vec<String> = (r.ranges.iter())
        .map(|x| format!("{} to {}", round(x.min), round(x.max)))
        .collect();
    format!("{} {}", l.join(", "), if r.khz { "kHz" } else { "MHz" })
}

/// Gives the group a frequency, and the channels that go with it.
pub fn follow_group(g: &mut Group, defs: &Definitions) {
    let (Some(f), m) = of_group(g) else {
        return;
    };
    for u in g.units.iter_mut().filter(|u| is_player(u)) {
        let Some(radios) = defs.get(&u.type_name) else {
            continue;
        };
        let Some(t) = u.extra.get_mut("Radio").and_then(Value::as_table_mut) else {
            continue;
        };
        for (i, r) in radios.iter().enumerate() {
            for (k, _) in r.channels.iter().enumerate().filter(|(_, c)| c.connect) {
                if follows(r, f, m) {
                    put(t, i, "channels", k, Value::number(f));
                    if r.modulations {
                        put(t, i, "modulations", k, Value::Int(m));
                    }
                }
            }
        }
    }
}

/// Changes the channels of one unit of a group.
pub fn change(
    g: &mut Group,
    index: usize,
    radios: &[Radio],
    c: &RadioChange,
    from: Option<&Unit>,
    defs: &Definitions,
) -> Result<(), String> {
    let u = g.units.get(index).ok_or(format!("no unit {index}"))?;
    if !is_player(u) {
        return Err(format!(
            "{}: only aircraft of players have channels (skill Player or Client)",
            u.name
        ));
    }
    if let Some(from) = from {
        if from.type_name != u.type_name {
            return Err(format!("{} is another type of aircraft", from.name));
        }
        match from.extra.get("Radio").cloned() {
            Some(r) => g.units[index].extra.insert("Radio", r),
            None => g.units[index].extra.remove("Radio"),
        };
    }
    if c.reset {
        g.units[index].extra.remove("Radio");
    }
    if c.channels.is_empty() {
        return Ok(());
    }
    let before = g.clone();
    let group_modulation = of_group(g).1;
    let mut group = None;
    let t = fill(radios, &before, &mut g.units[index])?;
    for x in &c.channels {
        let r = (radios.get(x.radio)).ok_or(format!("there is no radio {}", x.radio))?;
        let ch = (r.channels.get(x.channel)).ok_or(format!(
            "{} has {} channels",
            r.name,
            r.channels.len()
        ))?;
        let radio = t.get(x.radio as i64 + 1).and_then(Value::as_table).cloned();
        let radio = radio.unwrap_or_default();
        let at = |key: &str| part(&radio, key).and_then(|p| p.get(x.channel as i64 + 1));
        let old = at("channels").and_then(Value::as_f64);
        let mut m = at("modulations").and_then(Value::as_i64);
        let f = x.frequency.or(old).unwrap_or(ch.default);
        if x.frequency.is_some() {
            if r.ranges.is_empty() {
                if !(f > 0.0 && f < 1000.0) {
                    return Err(format!("{f} MHz is not a radio frequency"));
                }
            } else {
                let new = range_of(&r.ranges, f)
                    .ok_or_else(|| format!("{} can tune {}", r.name, ranges_text(r)))?;
                // From another range: what is usual in the new one.
                if old.and_then(|o| range_of(&r.ranges, o)) != Some(new) {
                    m = new.default.or(m);
                }
                m = Some(modulation_at(r, f, m, group_modulation));
            }
            put(t, x.radio, "channels", x.channel, Value::number(f));
        }
        if let Some(want) = x.modulation {
            if !(AM..=FM).contains(&want) {
                return Err("modulation is 0 (AM) or 1 (FM)".to_owned());
            }
            let fixed = !r.modulations
                || range_of(&r.ranges, f).is_some_and(|x| x.modulation != Some(AM_AND_FM));
            if fixed && m != Some(want) {
                return Err(format!("{}: AM or FM cannot be chosen at {f} MHz", r.name));
            }
            m = Some(want);
        }
        if let Some(m) = m.filter(|_| r.modulations) {
            put(t, x.radio, "modulations", x.channel, Value::Int(m));
        }
        if let Some(name) = &x.name {
            if !ch.editable_name {
                return Err(format!("{}: channels have fixed names", r.name));
            }
            let name = Value::Str(name.trim().to_owned());
            put(t, x.radio, "channelsNames", x.channel, name);
        }
        if ch.connect && (x.frequency.is_some() || x.modulation.is_some()) {
            group = Some((f, m.unwrap_or(group_modulation)));
        }
    }
    if let Some((f, m)) = group {
        g.extra.insert("frequency", Value::number(f));
        g.extra.insert("modulation", Value::Int(m));
        follow_group(g, defs);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs() -> Definitions {
        let main = r#"
            local OTHER = "Var-1"
            --[[ panelRadio = { [1] = { name = "old" } } ]]
            panelRadio_ADF = { name = _("ADF"), displayUnits = "kHz", range = {min = 0.15, max = 1.75},
                channels = { [1] = { name = _("Outer"), default = 0.625, modulation = _("AM") } } }
            function make_X(rewrite_settings)
              local x = { Name = rewrite_settings.Name or 'X-1', Rate = 5 * 3, -- panelRadio = 3
                panelRadio = {
                  [1] = { name = _("COMM \"1\""), range = {
                      {min = 30.0, max = 87.975, modulation = MODULATION_FM},
                      {min = 118.0, max = 135.995, modulation = MODULATION_AM},
                      {min = 225.0, max = 399.975, modulation = MODULATION_AM_AND_FM, modulationDef = MODULATION_AM}},
                    channels = {
                      [1] = { name = _("Channel 1"), default = 305.0, connect = true}, -- default
                      [2] = { name = "Channel 2", default = 40, editableName = true}, } },
                  [2] = panelRadio_ADF,
                  [3] = { name = _("UHF"), range = {min = 225.0, max = 399.9},
                    channels = { [1] = { name = _("A"), default = 250.0, modulation = _("AM"), connect = true} } },
                } }
            end
            make_X()"#;
        let variant = "make_X(settings('X-2', _('X two')))";
        let other = "Name = 'Y-1' -- no radios here";
        let sources = [main, variant, other].map(str::to_owned);
        Definitions(read_module(&sources))
    }

    fn group() -> Group {
        let v = dcs_lua::parse_value(
            r#"{ name = "G", groupId = 1, x = 0, y = 0, frequency = 251, modulation = 0,
                units = {
                  { name = "A", unitId = 1, type = "X-1", x = 0, y = 0, skill = "Client" },
                  { name = "B", unitId = 2, type = "X-1", x = 0, y = 0, skill = "Player" },
                  { name = "C", unitId = 3, type = "X-1", x = 0, y = 0, skill = "High" } } }"#,
        );
        Group::from_table(v.unwrap().as_table().unwrap().clone()).unwrap()
    }

    fn look(g: &Group, i: usize) -> Radios {
        let d = defs();
        let u = &g.units[i];
        let (known, r) = radios_of(&d, u, &mut std::iter::empty()).unwrap();
        view(known, &r, g, u)
    }

    fn edit(g: &mut Group, i: usize, c: RadioChange) -> Result<(), String> {
        let d = defs();
        let (_, r) = radios_of(&d, &g.units[i], &mut std::iter::empty()).unwrap();
        let from = c.copy_from.map(|f| g.units[f].clone());
        change(g, i, &r, &c, from.as_ref(), &d)
    }

    fn channel(radio: usize, channel: usize, frequency: f64) -> RadioChange {
        RadioChange {
            channels: vec![ChannelChange {
                radio,
                channel,
                frequency: Some(frequency),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn definitions_are_read() {
        let d = defs();
        let r = d.get("X-1").unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!((r[0].name.as_str(), r[0].ranges.len()), ("COMM \"1\"", 3));
        assert_eq!(r[0].ranges[2].default, Some(AM));
        assert!(r[1].khz && !r[1].modulations && r[0].modulations);
        assert!(r[0].channels[0].connect && r[0].channels[1].editable_name);
        assert_eq!(d.get("X-2"), d.get("X-1"));
        assert_eq!(d.get("Y-1"), None);
    }

    #[test]
    fn some_types_are_bundled() {
        let d = Definitions::read(None, None);
        let r = d.get("UH-1H").unwrap();
        assert_eq!((r.len(), r[0].name.as_str()), (1, "UHF AN/ARC-51"));
        assert_eq!((r[0].channels.len(), r[0].ranges[0].max), (20, 399.975));
        let r = d.get("Mi-8MT").unwrap();
        let of = |i: usize| (r[i].name.as_str(), r[i].channels.len());
        assert_eq!((of(0), of(1)), (("R-863", 20), ("R-828", 10)));
        assert!(r[0].channels[0].connect && !r[1].channels[0].connect);
        assert!(d.get("La-7").is_some());
    }

    #[test]
    fn channels_change_with_the_group() {
        let mut g = group();
        // Nothing stored: defaults, and the group's frequency.
        let v = look(&g, 0);
        assert!(v.known && !v.set);
        let f = |v: &Radios, r: usize, c: usize| v.radios[r].channels[c].frequency;
        assert_eq!(
            (f(&v, 0, 0), f(&v, 0, 1), f(&v, 2, 0)),
            (251.0, 40.0, 251.0)
        );
        assert_eq!(v.radios[0].channels[1].modulation, Some(FM));
        assert!(v.radios[0].channels[0].choice && !v.radios[0].channels[1].choice);

        edit(&mut g, 1, channel(0, 1, 41.0)).unwrap();
        edit(&mut g, 0, channel(0, 1, 120.5)).unwrap();
        let v = look(&g, 0);
        assert!(v.set);
        assert_eq!(f(&v, 0, 1), 120.5);
        assert_eq!(v.radios[0].channels[1].modulation, Some(AM), "of the range");
        assert_eq!(of_group(&g), (Some(251.0), AM), "not connected");

        // A connected channel takes the group along, and the others.
        edit(&mut g, 0, channel(0, 0, 300.0)).unwrap();
        assert_eq!(of_group(&g), (Some(300.0), AM));
        for i in 0..2 {
            let v = look(&g, i);
            assert_eq!((f(&v, 0, 0), f(&v, 2, 0)), (300.0, 300.0));
        }
        assert_eq!(f(&look(&g, 1), 0, 1), 41.0);
        assert!(g.units[2].extra.get("Radio").is_none());

        // The other way round; a frequency the radio lacks stays out.
        g.extra.insert("frequency", Value::Int(40));
        g.extra.insert("modulation", Value::Int(FM));
        follow_group(&mut g, &defs());
        let v = look(&g, 0);
        assert_eq!((f(&v, 0, 0), f(&v, 2, 0)), (40.0, 300.0));
        assert_eq!(v.radios[0].channels[0].modulation, Some(FM));
    }

    #[test]
    fn limits_and_copies() {
        let mut g = group();
        let e = edit(&mut g, 0, channel(0, 0, 100.0)).unwrap_err();
        assert!(e.contains("30 to 87.975, 118 to 135.995"), "{e}");
        let e = edit(&mut g, 0, channel(1, 0, 5.0)).unwrap_err();
        assert!(e.contains("150 to 1750 kHz"), "{e}");
        assert!(edit(&mut g, 0, channel(3, 0, 300.0)).is_err());
        assert!(edit(&mut g, 0, channel(2, 9, 300.0)).is_err());
        assert!(
            edit(&mut g, 2, channel(0, 0, 300.0)).is_err(),
            "not a player"
        );
        let with = |modulation, name: Option<&str>, channel| RadioChange {
            channels: vec![ChannelChange {
                channel,
                modulation,
                name: name.map(str::to_owned),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(edit(&mut g, 0, with(Some(AM), None, 1)).is_err(), "FM only");
        edit(&mut g, 0, with(Some(FM), None, 0)).unwrap();
        assert_eq!(of_group(&g).1, FM);
        assert!(edit(&mut g, 0, with(None, Some("Tower"), 0)).is_err());
        edit(&mut g, 0, with(None, Some("Tower"), 1)).unwrap();
        assert_eq!(look(&g, 0).radios[0].channels[1].name, "Tower");

        let copy = RadioChange {
            copy_from: Some(0),
            ..Default::default()
        };
        edit(&mut g, 1, copy).unwrap();
        assert_eq!(look(&g, 1), look(&g, 0));
        let reset = RadioChange {
            reset: true,
            ..Default::default()
        };
        edit(&mut g, 1, reset).unwrap();
        assert!(!look(&g, 1).set);
        // Without DCS's files: what a unit of the type has in the mission.
        let d = Definitions::default();
        assert!(radios_of(&d, &g.units[1], &mut std::iter::empty()).is_none());
        let (known, r) = radios_of(&d, &g.units[1], &mut g.units.iter()).unwrap();
        assert!(!known && r[0].channels.len() == 2);
    }

    /// With `DCS_DIR` set: the radios of the install, against the missions
    /// that come with it.
    #[test]
    fn definitions_fit_the_missions_of_dcs() {
        let Some(dcs) = std::env::var_os("DCS_DIR").map(PathBuf::from) else {
            return;
        };
        let start = std::time::Instant::now();
        let d = Definitions::read(Some(&dcs), None);
        eprintln!("read in {:?}", start.elapsed());
        for (t, r) in [
            ("F-16C_50", 2),
            ("FA-18C_hornet", 2),
            ("A-10C_2", 3),
            ("AH-64D_BLK_II", 4),
            ("F-14A-135-GR", 2),
            ("F-14B", 2),
            ("L-39ZA", 1),
            ("MiG-21Bis", 1),
            ("SA342Mistral", 1),
            ("Ka-50_3", 2),
            ("Mirage-F1EE", 2),
            ("F-104G", 2),
            ("F-5E-3", 1),
            ("Mi-24P", 2),
            ("TF-51D", 2),
        ] {
            assert_eq!(d.get(t).map(<[Radio]>::len), Some(r), "{t}");
        }
        for t in ["F-15C", "A-10A", "Su-27", "MiG-15bis", "F-5E"] {
            assert!(d.get(t).is_none(), "{t}");
        }
        let missions = std::env::var("MISSIONS").unwrap_or_default();
        let mut seen: HashMap<String, (usize, usize, usize)> = HashMap::new();
        for m in missions.split(';').filter(|m| !m.is_empty()) {
            let Ok(doc) = crate::doc::Document::open(Path::new(m)) else {
                eprintln!("no mission: {m}");
                continue;
            };
            for g in doc.groups() {
                for u in g.group.units.iter().filter(|u| is_player(u)) {
                    let s = seen.entry(u.type_name.clone()).or_default();
                    let Some(t) = stored(u) else {
                        continue;
                    };
                    let shape = |r: &[Radio]| -> Vec<usize> {
                        r.iter().map(|r| r.channels.len()).collect()
                    };
                    s.0 += 1;
                    let Some(r) = d.get(&u.type_name) else {
                        continue;
                    };
                    s.1 += 1;
                    let out = r.iter().zip(from_mission(t)).any(|(r, now)| {
                        (now.channels.iter()).any(|c| range_of(&r.ranges, c.default).is_none())
                    });
                    s.2 += usize::from(shape(r) == shape(&from_mission(t)) && !out);
                }
            }
        }
        let mut seen: Vec<_> = seen.into_iter().collect();
        seen.sort();
        eprintln!("type: with channels, known type, same shape and in range");
        seen.iter().for_each(|s| eprintln!("{s:?}"));
    }

    /// With `DCS_DIR` and `DATAMINE` (a copy of Quaggles/dcs-lua-datamine)
    /// set: the radios as DCS itself has them in memory. DCS may be newer.
    #[test]
    fn definitions_fit_the_datamine() {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let (Some(dcs), Some(mine)) = (var("DCS_DIR"), var("DATAMINE")) else {
            return;
        };
        let d = Definitions::read(Some(&dcs), None);
        let (mut same, mut other, mut missing) = (0, Vec::new(), Vec::new());
        let mut without = Vec::new();
        for dir in ["Helicopters/Helicopter", "Planes/Plane"] {
            for e in std::fs::read_dir(mine.join("_G/db/Units").join(dir)).unwrap() {
                let path = e.unwrap().path();
                let t = path.file_stem().unwrap().to_string_lossy().into_owned();
                let src = std::fs::read(&path).unwrap();
                let src = String::from_utf8_lossy(&src).into_owned();
                // File names cannot have all characters of a type.
                let t = match src.rsplit_once("\ttype = \"") {
                    Some((_, x)) => x.split('"').next().unwrap_or_default().to_owned(),
                    None => t,
                };
                // Read as if the file named its type.
                let read = read_module(&[format!("Name = \"{t}\" {src}")]);
                match (read.get(&t), d.get(&t)) {
                    (Some(r), Some(x)) if r == x => same += 1,
                    (Some(_), Some(_)) => other.push(t),
                    (Some(_), None) => missing.push(t),
                    (None, Some(_)) => without.push(t),
                    (None, None) => {}
                }
            }
        }
        eprintln!(
            "same: {same}; different: {other:?}; not found: {missing:?}; too many: {without:?}"
        );
        assert!(same > 50 && without.is_empty() && missing.is_empty());
    }
}

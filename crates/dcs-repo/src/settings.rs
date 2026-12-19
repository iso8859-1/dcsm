//! Mission settings: values of the mission table by path (date, weather,
//! enforced options, bullseyes, ...) and the texts the mission keeps in its
//! dictionary (name, description, tasks).

use dcs_lua::{Assignment, Table, Value};

use crate::files::RepoFiles;
use crate::{Result, invalid};

const MISSION: &str = "data/mission.lua";
const DICTIONARY: &str = "data/l10n/DEFAULT/dictionary.lua";

/// Mission fields that hold a dictionary key for their text.
pub const TEXT_FIELDS: [&str; 5] = [
    "sortie",
    "descriptionText",
    "descriptionBlueTask",
    "descriptionRedTask",
    "descriptionNeutralsTask",
];

/// The mission table.
pub fn mission(repo: &RepoFiles) -> Result<Table> {
    let chunk = parse(repo, MISSION)?;
    Ok(find(&chunk, "mission", MISSION)?.clone())
}

/// The value at `path` in the mission table.
pub fn get(repo: &RepoFiles, path: &[&str]) -> Result<Option<Value>> {
    let m = mission(repo)?;
    let mut v = &Value::Table(m);
    for key in path {
        match v.as_table().and_then(|t| t.get(*key)) {
            Some(x) => v = x,
            None => return Ok(None),
        }
    }
    Ok(Some(v.clone()))
}

/// Sets (or with None removes) the value at `path` in the mission table;
/// missing tables on the way are created.
pub fn set(repo: &mut RepoFiles, path: &[&str], value: Option<Value>) -> Result<()> {
    let Some((last, parents)) = path.split_last() else {
        return Err(invalid("empty settings path"));
    };
    let mut chunk = parse(repo, MISSION)?;
    let mut t = find_mut(&mut chunk, "mission", MISSION)?;
    for key in parents {
        if !matches!(t.get(*key), Some(Value::Table(_))) {
            if value.is_none() {
                return Ok(());
            }
            t.insert(*key, Value::Table(Table::new()));
        }
        t = t.get_mut(*key).and_then(Value::as_table_mut).unwrap();
    }
    match value {
        Some(v) => {
            t.insert(*last, v);
        }
        None => {
            t.remove(*last);
        }
    }
    store(repo, MISSION, &chunk);
    Ok(())
}

/// The text of a mission field (see [`TEXT_FIELDS`]): from the dictionary,
/// or the field's value itself when it is not a dictionary key.
pub fn text(repo: &RepoFiles, field: &str) -> Result<String> {
    let Some(Value::Str(key)) = get(repo, &[field])? else {
        return Ok(String::new());
    };
    if !key.starts_with("DictKey_") {
        return Ok(key);
    }
    if repo.get(DICTIONARY).is_none() {
        return Ok(String::new());
    }
    let chunk = parse(repo, DICTIONARY)?;
    let dict = find(&chunk, "dictionary", DICTIONARY)?;
    Ok(dict
        .get(key.as_str())
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned())
}

/// Sets the text of a mission field: in the dictionary under the field's
/// key, or under a new key `DictKey_<field>_<n>` (numbered from
/// `maxDictId`, as the DCS editor does).
pub fn set_text(repo: &mut RepoFiles, field: &str, text: &str) -> Result<()> {
    if !TEXT_FIELDS.contains(&field) {
        return Err(invalid(format!("{field} is not a mission text")));
    }
    let key = match get(repo, &[field])? {
        Some(Value::Str(k)) if k.starts_with("DictKey_") => k,
        _ => {
            let n = get(repo, &["maxDictId"])?
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                + 1;
            set(repo, &["maxDictId"], Some(Value::Int(n)))?;
            let key = format!("DictKey_{field}_{n}");
            set(repo, &[field], Some(Value::Str(key.clone())))?;
            key
        }
    };
    let mut chunk = if repo.get(DICTIONARY).is_some() {
        parse(repo, DICTIONARY)?
    } else {
        vec![("dictionary".to_owned(), Value::Table(Table::new()))]
    };
    find_mut(&mut chunk, "dictionary", DICTIONARY)?
        .insert(key.as_str(), Value::Str(text.to_owned()));
    store(repo, DICTIONARY, &chunk);
    Ok(())
}

fn parse(repo: &RepoFiles, path: &str) -> Result<Vec<Assignment>> {
    dcs_lua::parse_chunk(repo.text(path)?).map_err(|e| invalid(format!("{path}:{e}")))
}

fn store(repo: &mut RepoFiles, path: &str, chunk: &[Assignment]) {
    repo.insert(
        path,
        dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v))),
    );
}

fn find<'a>(chunk: &'a [Assignment], name: &str, path: &str) -> Result<&'a Table> {
    chunk
        .iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.as_table())
        .ok_or_else(|| invalid(format!("{path}: no '{name}' table")))
}

fn find_mut<'a>(chunk: &'a mut [Assignment], name: &str, path: &str) -> Result<&'a mut Table> {
    chunk
        .iter_mut()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.as_table_mut())
        .ok_or_else(|| invalid(format!("{path}: no '{name}' table")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> RepoFiles {
        let mut r = RepoFiles::default();
        r.insert(
            MISSION,
            "mission = {\n    maxDictId = 5,\n    sortie = \"DictKey_sortie_5\",\n    weather = {\n        qnh = 760,\n    },\n}\n",
        );
        r.insert(
            DICTIONARY,
            "dictionary = {\n    DictKey_sortie_5 = \"Strike\",\n}\n",
        );
        r
    }

    #[test]
    fn values_by_path() {
        let mut r = repo();
        assert_eq!(get(&r, &["weather", "qnh"]).unwrap(), Some(Value::Int(760)));
        set(
            &mut r,
            &["weather", "wind", "atGround", "speed"],
            Some(Value::Int(5)),
        )
        .unwrap();
        assert_eq!(
            get(&r, &["weather", "wind", "atGround", "speed"]).unwrap(),
            Some(Value::Int(5))
        );
        set(&mut r, &["weather", "qnh"], None).unwrap();
        assert_eq!(get(&r, &["weather", "qnh"]).unwrap(), None);
        set(&mut r, &["forcedOptions", "labels"], None).unwrap();
        assert_eq!(get(&r, &["forcedOptions"]).unwrap(), None);
    }

    #[test]
    fn texts_go_to_the_dictionary() {
        let mut r = repo();
        assert_eq!(text(&r, "sortie").unwrap(), "Strike");
        set_text(&mut r, "sortie", "Deep strike").unwrap();
        assert_eq!(text(&r, "sortie").unwrap(), "Deep strike");
        set_text(&mut r, "descriptionText", "Line 1\nLine 2").unwrap();
        assert_eq!(
            get(&r, &["descriptionText"]).unwrap(),
            Some(Value::Str("DictKey_descriptionText_6".into()))
        );
        assert_eq!(get(&r, &["maxDictId"]).unwrap(), Some(Value::Int(6)));
        assert_eq!(text(&r, "descriptionText").unwrap(), "Line 1\nLine 2");
        assert!(set_text(&mut r, "theatre", "x").is_err());
    }
}

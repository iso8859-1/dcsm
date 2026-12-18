use std::collections::{BTreeMap, HashMap};

use dcs_lua::{Assignment, Key, Table, Value};
use dcs_miz::Miz;
use dcs_model::{Category, Group};

use crate::files::{LocalState, RepoFiles};
use crate::names::{collision_key, sanitize};
use crate::{MANIFEST, READ_FORMATS, Result, Slot, invalid};

/// `currentKey` when there is no local one: the value of the DCS editor's own
/// empty-mission template (`MissionEditor/data/MissionGenerator/FormatTemplates/empty.mt`).
const DEFAULT_CURRENT_KEY: i64 = 42;

/// A built mission, with warnings about anything that could not be built exactly.
#[derive(Debug)]
pub struct Built {
    pub miz: Miz,
    pub warnings: Vec<String>,
}

/// How to build.
#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    /// The repository folder's `scripts/`, as an absolute path: the `.miz`
    /// then contains small loaders that run the scripts from there, so edits
    /// take effect when the mission restarts, without building again.
    pub external_scripts: Option<std::path::PathBuf>,
}

/// Builds a `.miz` from repository files and local state.
pub fn build(repo: &RepoFiles, local: &LocalState) -> Result<Built> {
    build_with(repo, local, &BuildOptions::default())
}

/// Builds a `.miz` with options.
pub fn build_with(repo: &RepoFiles, local: &LocalState, options: &BuildOptions) -> Result<Built> {
    let warnings = Vec::new();
    check_manifest(repo)?;
    let mut groups = read_groups(repo)?;
    let mut miz = Miz::new();

    for (rel, data) in repo.under("files") {
        miz.set_entry(rel, data.to_vec());
    }
    for (rel, data) in repo.under("scripts") {
        if crate::scripts::script_entry(&format!("l10n/DEFAULT/{rel}")).is_none() {
            return Err(invalid(format!(
                "scripts/{rel}: expected a .lua file directly in scripts/ (DCS keeps \
                 mission scripts in one folder)"
            )));
        }
        let entry = format!("l10n/DEFAULT/{rel}");
        if miz.entry(&entry).is_some() {
            return Err(invalid(format!("scripts/{rel}: also in files/{entry}")));
        }
        let data = match &options.external_scripts {
            Some(dir) => crate::scripts::stub(&dir.join(rel)).into_bytes(),
            None => data.to_vec(),
        };
        miz.set_entry(&entry, data);
    }
    let mut found_mission = false;
    for (rel, _) in repo.under("data") {
        let Some(entry) = rel.strip_suffix(".lua") else {
            return Err(invalid(format!("data/{rel}: expected a .lua file")));
        };
        let path = format!("data/{rel}");
        let mut chunk = parse(repo, &path)?;
        if entry == "mission" {
            found_mission = true;
            let mission = chunk
                .iter_mut()
                .find(|(n, _)| n == "mission")
                .and_then(|(_, v)| v.as_table_mut())
                .ok_or_else(|| invalid(format!("{path}: no 'mission' table")))?;
            insert_groups(mission, std::mem::take(&mut groups))?;
            check_unique_ids(mission)?;
            let view = local.view.clone().unwrap_or_else(|| default_view(mission));
            mission.insert("map", view);
            // Required: the DCS editor computes `mission.currentKey + 10` on load.
            let key = local
                .current_key
                .clone()
                .unwrap_or(Value::Int(DEFAULT_CURRENT_KEY));
            mission.insert("currentKey", key);
        }
        if entry == "warehouses" {
            crate::warehouses::expand(&mut chunk, local.warehouse_types.as_ref())
                .map_err(crate::invalid)?;
        }
        miz.set_lua(entry, &chunk);
    }
    if !found_mission {
        return Err(invalid("data/mission.lua missing"));
    }
    // Your own game settings, if you have imported a mission before. Without
    // them DCS uses each player's own settings (verified: the mission loads
    // and flies normally).
    if let Some(options) = &local.options {
        miz.set_lua("options", options);
    }
    Ok(Built { miz, warnings })
}

fn parse(repo: &RepoFiles, path: &str) -> Result<Vec<Assignment>> {
    dcs_lua::parse_chunk(repo.text(path)?).map_err(|e| invalid(format!("{path}:{e}")))
}

fn check_manifest(repo: &RepoFiles) -> Result<()> {
    let chunk = parse(repo, MANIFEST)?;
    let format = chunk
        .iter()
        .find(|(n, _)| n == "format")
        .and_then(|(_, v)| v.as_i64());
    match format {
        Some(v) if READ_FORMATS.contains(&v) => Ok(()),
        Some(v) => Err(invalid(format!(
            "{MANIFEST}: format {v} is not supported (this dcsm reads {READ_FORMATS:?})"
        ))),
        None => Err(invalid(format!("{MANIFEST}: 'format' missing"))),
    }
}

/// A group as stored in the repository.
#[derive(Debug, Clone)]
pub struct RepoGroup {
    /// Repository path of its file.
    pub path: String,
    /// Coalition: `blue`, `red` or `neutrals`.
    pub side: String,
    /// Country folder name.
    pub country: String,
    pub category: Category,
    pub group: Group,
}

/// All groups of the repository, in path order.
pub fn groups(repo: &RepoFiles) -> Result<Vec<RepoGroup>> {
    Ok(read_groups(repo)?
        .into_iter()
        .flat_map(|(slot, groups)| {
            groups.into_iter().map(move |(path, group)| RepoGroup {
                path,
                side: slot.side.clone(),
                country: slot.country_dir.clone(),
                category: slot.category,
                group,
            })
        })
        .collect())
}

/// Reads `groups/<side>/<country>/<category>/*.lua`.
fn read_groups(repo: &RepoFiles) -> Result<BTreeMap<Slot, Vec<(String, Group)>>> {
    let mut out: BTreeMap<Slot, Vec<(String, Group)>> = BTreeMap::new();
    for (rel, _) in repo.under("groups") {
        let path = format!("groups/{rel}");
        let parts: Vec<&str> = rel.split('/').collect();
        let [side, country_dir, category, file] = parts[..] else {
            return Err(invalid(format!(
                "{path}: expected groups/<side>/<country>/<category>/<name>.lua"
            )));
        };
        let category = Category::from_key(category)
            .ok_or_else(|| invalid(format!("{path}: unknown category '{category}'")))?;
        if !file.ends_with(".lua") {
            return Err(invalid(format!("{path}: expected a .lua file")));
        }
        let table = parse(repo, &path)?
            .into_iter()
            .find(|(n, _)| n == "group")
            .and_then(|(_, v)| match v {
                Value::Table(t) => Some(t),
                _ => None,
            })
            .ok_or_else(|| invalid(format!("{path}: no 'group' table")))?;
        let group = Group::from_table(table).map_err(|e| invalid(format!("{path}: {e}")))?;
        let slot = Slot {
            side: side.to_owned(),
            country_dir: country_dir.to_owned(),
            category,
        };
        out.entry(slot).or_default().push((path, group));
    }
    Ok(out)
}

fn insert_groups(
    mission: &mut Table,
    mut groups: BTreeMap<Slot, Vec<(String, Group)>>,
) -> Result<()> {
    if let Some(coalitions) = mission.get_mut("coalition").and_then(Value::as_table_mut) {
        for (side_key, side) in coalitions.iter_mut() {
            let Key::Str(side_name) = side_key else {
                continue;
            };
            let Some(countries) = side
                .as_table_mut()
                .and_then(|s| s.get_mut("country"))
                .and_then(Value::as_table_mut)
            else {
                continue;
            };
            for (_, country) in countries.iter_mut() {
                let Some(country) = country.as_table_mut() else {
                    continue;
                };
                let Some(name) = country.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let country_dir = sanitize(name);
                for category in Category::ALL {
                    // Folder names are matched case-insensitively (Windows/macOS).
                    let key = groups
                        .keys()
                        .find(|s| {
                            s.side == *side_name
                                && s.category == category
                                && collision_key(&s.country_dir) == collision_key(&country_dir)
                        })
                        .cloned();
                    let Some(key) = key else { continue };
                    let mut list = groups.remove(&key).unwrap();
                    list.sort_by_key(|(_, g)| g.group_id);
                    let cat = match country.get_mut(category.key()) {
                        Some(Value::Table(t)) => t,
                        Some(_) => {
                            return Err(invalid(format!(
                                "{}: '{}' in the mission is not a table",
                                key.dir(),
                                category.key()
                            )));
                        }
                        None => {
                            country.insert(category.key(), Value::Table(Table::new()));
                            country
                                .get_mut(category.key())
                                .unwrap()
                                .as_table_mut()
                                .unwrap()
                        }
                    };
                    if cat
                        .get("group")
                        .and_then(Value::as_table)
                        .is_some_and(|t| !t.is_empty())
                    {
                        return Err(invalid(format!(
                            "{}: data/mission.lua also contains groups for this country and category",
                            key.dir()
                        )));
                    }
                    let seq = Table::from_sequence(
                        list.into_iter().map(|(_, g)| Value::Table(g.to_table())),
                    );
                    cat.insert("group", Value::Table(seq));
                }
            }
        }
    }
    if let Some((slot, list)) = groups.into_iter().next() {
        return Err(invalid(format!(
            "{}: no country '{}' in coalition '{}' of data/mission.lua",
            list[0].0, slot.country_dir, slot.side
        )));
    }
    Ok(())
}

/// Group and unit ids must be unique. Merging two branches that each added a
/// group can break this; report it instead of building a broken mission.
fn check_unique_ids(mission: &Table) -> Result<()> {
    let mut group_ids: HashMap<i64, String> = HashMap::new();
    let mut unit_ids: HashMap<i64, String> = HashMap::new();
    let mut problems = Vec::new();
    for group in all_groups(mission) {
        let name = group.get("name").and_then(Value::as_str).unwrap_or("?");
        if let Some(id) = group.get("groupId").and_then(Value::as_i64)
            && let Some(other) = group_ids.insert(id, name.to_owned())
        {
            problems.push(format!(
                "groupId {id} used by groups '{other}' and '{name}'"
            ));
        }
        let units = group.get("units").and_then(Value::as_table);
        for unit in units.into_iter().flat_map(|u| u.sequence()) {
            let Some(unit) = unit.as_table() else {
                continue;
            };
            let uname = unit.get("name").and_then(Value::as_str).unwrap_or("?");
            if let Some(id) = unit.get("unitId").and_then(Value::as_i64)
                && let Some(other) = unit_ids.insert(id, uname.to_owned())
            {
                problems.push(format!("unitId {id} used by units '{other}' and '{uname}'"));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(invalid(format!(
            "duplicate ids:\n  {}",
            problems.join("\n  ")
        )))
    }
}

fn all_groups(mission: &Table) -> impl Iterator<Item = &Table> {
    let coalitions = mission.get("coalition").and_then(Value::as_table);
    coalitions
        .into_iter()
        .flat_map(|c| c.iter())
        .filter_map(|(_, side)| side.as_table()?.get("country")?.as_table())
        .flat_map(|countries| countries.iter())
        .filter_map(|(_, c)| c.as_table())
        .flat_map(|country| {
            Category::ALL
                .into_iter()
                .filter_map(move |cat| country.get(cat.key())?.as_table()?.get("group")?.as_table())
        })
        .flat_map(|groups| groups.iter())
        .filter_map(|(_, g)| g.as_table())
}

/// Map view used when there is no local one: centred on the blue bullseye.
fn default_view(mission: &Table) -> Value {
    let bullseye = mission
        .get("coalition")
        .and_then(Value::as_table)
        .and_then(|c| c.get("blue")?.as_table()?.get("bullseye")?.as_table());
    let coord = |k: &str| bullseye.and_then(|b| b.get(k)?.as_f64()).unwrap_or(0.0);
    let mut view = Table::new();
    view.insert("centerX", Value::number(coord("x")));
    view.insert("centerY", Value::number(coord("y")));
    view.insert("zoom", Value::Int(1_000_000));
    Value::Table(view)
}

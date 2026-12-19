use std::collections::{BTreeMap, HashSet};

use dcs_lua::{Table, Value};
use dcs_miz::Miz;
use dcs_model::{Category, Group};

use crate::files::{LocalState, RepoFiles};
use crate::names::{collision_key, sanitize};
use crate::{FORMAT_VERSION, MANIFEST, Result, Slot, invalid};

/// Converts a `.miz` into repository files plus local (git-ignored) state.
///
/// `previous` is the repository's current content when importing into an
/// existing repository. It is used to keep data the saving machine could not
/// see (warehouse entries for types that are not installed there).
pub fn import(miz: &Miz, previous: Option<&RepoFiles>) -> Result<(RepoFiles, LocalState)> {
    let mut repo = RepoFiles::default();
    let mut local = LocalState::default();
    repo.insert(
        MANIFEST,
        dcs_lua::write_chunk_repo([("format", &Value::Int(FORMAT_VERSION))]),
    );

    for (name, data) in miz.entries() {
        if name
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(invalid(format!("unsafe entry name in .miz: '{name}'")));
        }
        if let Some(script) = crate::scripts::script_entry(name) {
            let data = if crate::scripts::is_stub(data) {
                // Built with external scripts: the script itself is in the
                // repository it was built from.
                previous
                    .and_then(|p| {
                        p.get(&format!("scripts/{script}"))
                            .or_else(|| p.get(&format!("files/{name}")))
                    })
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| {
                        invalid(format!(
                            "{name} only loads scripts/{script} from the repository the .miz was \
                             built from (built with external scripts): import it into that repository"
                        ))
                    })?
            } else {
                data.to_vec()
            };
            repo.insert(format!("scripts/{script}"), data);
            continue;
        }
        if !dcs_miz::is_lua_data_entry(name) {
            repo.insert(format!("files/{name}"), data);
            continue;
        }
        let mut chunk = miz.parse_lua(name)?;
        if name == "options" {
            local.options = Some(chunk);
            continue;
        }
        if name == "warehouses" {
            let previous = previous
                .and_then(|p| p.get("data/warehouses.lua"))
                .and_then(|data| std::str::from_utf8(data).ok())
                .and_then(|text| dcs_lua::parse_chunk(text).ok());
            local.warehouse_types = crate::warehouses::make_sparse(&mut chunk, previous.as_deref());
        }
        if name == "mission" {
            let mission = chunk
                .iter_mut()
                .find(|(n, _)| n == "mission")
                .and_then(|(_, v)| v.as_table_mut())
                .ok_or_else(|| invalid("mission: no 'mission' table"))?;
            local.view = mission.remove("map");
            local.current_key = mission.remove("currentKey");
            for (slot, groups) in extract_groups(mission)? {
                write_groups(&mut repo, &slot, groups);
            }
        }
        let text = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        repo.insert(format!("data/{name}.lua"), text);
    }
    // Templates are not part of the mission: they stay.
    if let Some(p) = previous {
        for (rel, data) in p.under(crate::templates::DIR) {
            repo.insert(format!("{}/{rel}", crate::templates::DIR), data.to_vec());
        }
    }
    Ok((repo, local))
}

/// Removes all groups from the mission table, returning them by slot.
///
/// A `group` entry that is not a plain array of tables, and empty `group`
/// arrays, stay in the mission table unchanged.
fn extract_groups(mission: &mut Table) -> Result<BTreeMap<Slot, Vec<Group>>> {
    let mut out: BTreeMap<Slot, Vec<Group>> = BTreeMap::new();
    let Some(coalitions) = mission.get_mut("coalition").and_then(Value::as_table_mut) else {
        return Ok(out);
    };
    for (side_key, side) in coalitions.iter_mut() {
        let dcs_lua::Key::Str(side_name) = side_key else {
            continue;
        };
        let Some(countries) = side
            .as_table_mut()
            .and_then(|s| s.get_mut("country"))
            .and_then(Value::as_table_mut)
        else {
            continue;
        };
        let mut country_dirs = HashSet::new();
        for (_, country) in countries.iter_mut() {
            let Some(country) = country.as_table_mut() else {
                continue;
            };
            let country_name = country
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid(format!("coalition {side_name}: country without name")))?;
            let country_dir = sanitize(country_name);
            if !country_dirs.insert(collision_key(&country_dir)) {
                return Err(invalid(format!(
                    "coalition {side_name}: two countries map to folder '{country_dir}'"
                )));
            }
            for category in Category::ALL {
                let Some(cat) = country
                    .get_mut(category.key())
                    .and_then(Value::as_table_mut)
                else {
                    continue;
                };
                let Some(groups) = cat.get("group").and_then(Value::as_table) else {
                    continue;
                };
                if groups.is_empty()
                    || !groups.is_sequence()
                    || groups.iter().any(|(_, g)| g.as_table().is_none())
                {
                    continue;
                }
                let groups: Vec<Group> = groups
                    .sequence()
                    .map(|g| Group::from_table(g.as_table().unwrap().clone()))
                    .collect::<dcs_model::Result<_>>()
                    .map_err(|e| invalid(format!("mission: {e}")))?;
                cat.remove("group");
                let slot = Slot {
                    side: side_name.clone(),
                    country_dir: country_dir.clone(),
                    category,
                };
                out.entry(slot).or_default().extend(groups);
            }
        }
    }
    Ok(out)
}

/// The content of a group's file.
pub fn group_file(group: &Group) -> String {
    dcs_lua::write_chunk_repo([("group", &Value::Table(group.to_table()))])
}

/// Writes one file per group. Names that collide (case-insensitively) after
/// sanitizing get `~<groupId>` appended, in `groupId` order.
fn write_groups(repo: &mut RepoFiles, slot: &Slot, mut groups: Vec<Group>) {
    groups.sort_by_key(|g| g.group_id);
    let dir = slot.dir();
    let mut used = HashSet::new();
    for group in groups {
        let base = sanitize(&group.name);
        let file = if used.insert(collision_key(&base)) {
            base
        } else {
            let alt = format!("{base}~{}", group.group_id);
            used.insert(collision_key(&alt));
            alt
        };
        repo.insert(format!("{dir}/{file}.lua"), group_file(&group));
    }
}

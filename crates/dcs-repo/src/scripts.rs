//! Mission scripts and the triggers that load them.
//!
//! DCS keeps a mission's script files as resources (`l10n/DEFAULT/*.lua`,
//! stored in `scripts/`), names them in `mapResource` (`ResKey_Action_<n>`)
//! and loads them with `DO SCRIPT FILE` trigger actions. Triggers are stored
//! twice in `data/mission.lua`: as editable rules (`trigrules`) and compiled to
//! Lua code (`trig`), which is what DCS runs. The DCS editor compiles `trig`
//! from `trigrules` on every save; the code here does the same for the parts
//! it changes:
//!
//! - `trig.conditions[i]` and `trig.actions[i]` hold the code of rule `i`.
//!   Rules that move keep their code (only a "once" rule's code names its own
//!   index); new rules only load scripts, so their code is simple.
//! - `trig.func`, `trig.funcStartup`, `trig.events` and `trig.flag` follow
//!   from the rules' kinds and positions alone and are rebuilt.
//!
//! Rules whose comment starts with [`MANAGED_PREFIX`] belong to dcsm (script
//! frameworks): they come first, so the frameworks are there before any other
//! script runs.

use std::collections::BTreeSet;
use std::path::Path;

use dcs_lua::{Assignment, Key, Table, Value};

use crate::files::RepoFiles;
use crate::{Result, invalid};

const MISSION: &str = "data/mission.lua";
const MAP_RESOURCE: &str = "data/l10n/DEFAULT/mapResource.lua";

/// Comment prefix of the trigger rules dcsm manages, e.g. `dcsm: MOOSE 2.9.19`.
pub const MANAGED_PREFIX: &str = "dcsm: ";

/// First line of a loader written by a build with external scripts.
const STUB_MARKER: &str = "-- dcsm external script";

/// `l10n/DEFAULT/<name>.lua` (directly in the folder) → `<name>.lua`.
pub fn script_entry(entry: &str) -> Option<&str> {
    let name = entry.strip_prefix("l10n/DEFAULT/")?;
    let lua = name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".lua");
    (lua && !name.contains('/')).then_some(name)
}

/// True for a loader written by a build with external scripts.
pub fn is_stub(data: &[u8]) -> bool {
    data.starts_with(STUB_MARKER.as_bytes())
}

/// A loader that runs the script at `path`. Lua errors in it then name the
/// real file and line.
pub fn stub(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    format!(
        r#"{STUB_MARKER}: runs the file below (a .miz built with external scripts)
local path = [==[{path}]==]
local chunk, err
if loadfile then
    chunk, err = loadfile(path)
else
    err = "loadfile is not available in the mission scripting environment"
end
if not chunk then
    local msg = "dcsm: cannot load " .. path .. ": " .. tostring(err)
    env.error(msg)
    trigger.action.outText(msg, 60)
    return
end
return chunk()
"#
    )
}

/// A script file and the rules that load it.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    /// File name in `scripts/`.
    pub name: String,
    /// 1-based indexes of the trigger rules that load it.
    pub loaded_by: Vec<usize>,
}

/// A trigger rule with `DO SCRIPT FILE` actions.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// 1-based position: rules of the same kind run in this order.
    pub index: usize,
    pub comment: String,
    /// `triggerStart` (mission start), `triggerOnce`, `triggerContinious`, ...
    pub kind: String,
    /// Event for event rules (`dead`, ...), else empty.
    pub event: String,
    /// True if the rule has conditions.
    pub conditions: bool,
    /// Script files it loads, in order (missing files included).
    pub scripts: Vec<String>,
    /// Number of other actions.
    pub other_actions: usize,
}

impl Rule {
    /// The managed name (`MOOSE` for `dcsm: MOOSE 2.9.19`), if dcsm manages it.
    pub fn managed(&self) -> Option<&str> {
        managed_key(&self.comment)
    }
}

fn managed_key(comment: &str) -> Option<&str> {
    comment.strip_prefix(MANAGED_PREFIX)?.split(' ').next()
}

/// The mission's scripts and the rules that load them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scripts {
    pub scripts: Vec<Script>,
    pub rules: Vec<Rule>,
    /// Total number of trigger rules.
    pub rule_count: usize,
}

/// Lists scripts and loading rules.
pub fn list(repo: &RepoFiles) -> Result<Scripts> {
    let chunk = parse(repo, MISSION)?;
    let mission = mission(&chunk)?;
    let resources = map_resource(repo)?;
    let mut out = Scripts::default();
    let rules = mission
        .get("trigrules")
        .and_then(Value::as_table)
        .map(|t| t.sequence().collect::<Vec<_>>())
        .unwrap_or_default();
    out.rule_count = rules.len();
    for (i, rule) in rules.iter().enumerate() {
        let Some(rule) = rule.as_table() else {
            continue;
        };
        let actions: Vec<&Table> = rule
            .get("actions")
            .and_then(Value::as_table)
            .map(|a| a.sequence().filter_map(Value::as_table).collect())
            .unwrap_or_default();
        let mut scripts = Vec::new();
        for a in &actions {
            if str_of(a, "predicate") == "a_do_script_file" {
                let key = str_of(a, "file");
                let file = resources
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or(key)
                    .to_owned();
                scripts.push(file);
            }
        }
        if scripts.is_empty() {
            continue;
        }
        out.rules.push(Rule {
            index: i + 1,
            comment: str_of(rule, "comment").to_owned(),
            kind: str_of(rule, "predicate").to_owned(),
            event: str_of(rule, "eventlist").to_owned(),
            conditions: rule
                .get("rules")
                .and_then(Value::as_table)
                .is_some_and(|r| !r.is_empty()),
            other_actions: actions.len() - scripts.len(),
            scripts,
        });
    }
    let mut names: BTreeSet<String> = repo
        .under("scripts")
        .map(|(rel, _)| rel.to_owned())
        .collect();
    // Format 1 repositories.
    names.extend(
        repo.under("files")
            .filter_map(|(rel, _)| script_entry(rel).map(str::to_owned)),
    );
    out.scripts = names
        .into_iter()
        .map(|name| Script {
            loaded_by: out
                .rules
                .iter()
                .filter(|r| r.scripts.contains(&name))
                .map(|r| r.index)
                .collect(),
            name,
        })
        .collect();
    Ok(out)
}

/// Inserts a mission-start rule that loads `files` (in `scripts/`), at
/// 0-based position `at` (clamped to the end). Returns its 1-based index.
pub fn insert_rule(
    repo: &mut RepoFiles,
    at: usize,
    comment: &str,
    files: &[&str],
) -> Result<usize> {
    let mut chunk = parse(repo, MISSION)?;
    let mut resources = map_resource_chunk(repo)?;
    let m = mission_mut(&mut chunk)?;
    let mut rules = Rules::read(m)?;
    let at = at.min(rules.0.len());
    let keys = resource_keys(m, resources_mut(&mut resources)?, files);
    let (rule, action) = loader_rule(comment, &keys);
    rules.0.insert(
        at,
        Entry {
            rule,
            from: None,
            condition: "return(true)".to_owned(),
            action,
        },
    );
    rules.write(m)?;
    store(repo, MISSION, &chunk);
    store(repo, MAP_RESOURCE, &resources);
    Ok(at + 1)
}

/// Removes the rule at 1-based `index`, and the `mapResource` entries of the
/// script files only it loaded. The files stay.
pub fn remove_rule(repo: &mut RepoFiles, index: usize) -> Result<()> {
    let mut chunk = parse(repo, MISSION)?;
    let mut resources = map_resource_chunk(repo)?;
    let m = mission_mut(&mut chunk)?;
    let mut rules = Rules::read(m)?;
    if index == 0 || index > rules.0.len() {
        return Err(invalid(format!("no trigger rule {index}")));
    }
    let removed = rules.0.remove(index - 1);
    rules.write(m)?;
    let used: BTreeSet<String> = resource_refs(m);
    let res = resources_mut(&mut resources)?;
    for key in file_keys(&removed.rule) {
        if !used.contains(&key) {
            res.remove(key.as_str());
        }
    }
    store(repo, MISSION, &chunk);
    store(repo, MAP_RESOURCE, &resources);
    Ok(())
}

/// Installs or updates a managed rule: writes `files` to `scripts/` and makes
/// rule `dcsm: <label>` load them, in that order. `label` starts with the
/// rule's key (`MOOSE 2.9.19`: key `MOOSE`). A new rule goes after the managed
/// rules of lower `rank`, before all other rules. Script files of the same
/// name are replaced. Returns the 1-based rule index.
pub fn set_managed(
    repo: &mut RepoFiles,
    label: &str,
    files: &[(String, Vec<u8>)],
    rank: impl Fn(&str) -> usize,
) -> Result<usize> {
    let key = label.split(' ').next().unwrap_or(label);
    for (name, _) in files {
        if script_entry(&format!("l10n/DEFAULT/{name}")).is_none() {
            return Err(invalid(format!("{name}: not a .lua file name")));
        }
    }
    let current = list(repo)?;
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    let existing = current.rules.iter().find(|r| r.managed() == Some(key));
    let at = match existing {
        Some(r) => {
            let at = r.index - 1;
            remove_rule(repo, r.index)?;
            at
        }
        None => {
            // The managed rules at the start, in rank order.
            let own = rank(key);
            let leading: Vec<&Rule> = current
                .rules
                .iter()
                .enumerate()
                .take_while(|(i, r)| r.index == i + 1 && r.managed().is_some())
                .map(|(_, r)| r)
                .collect();
            leading
                .iter()
                .position(|r| r.managed().is_some_and(|k| rank(k) > own))
                .unwrap_or(leading.len())
        }
    };
    for (name, data) in files {
        repo.insert(format!("scripts/{name}"), data.clone());
    }
    insert_rule(repo, at, &format!("{MANAGED_PREFIX}{label}"), &names)
}

/// Removes managed rule `key` and its script files when no other rule loads
/// them. Returns the removed files.
pub fn remove_managed(repo: &mut RepoFiles, key: &str) -> Result<Vec<String>> {
    let current = list(repo)?;
    let rule = current
        .rules
        .iter()
        .find(|r| r.managed() == Some(key))
        .ok_or_else(|| invalid(format!("no trigger rule '{MANAGED_PREFIX}{key} ...'")))?;
    remove_rule(repo, rule.index)?;
    let after = list(repo)?;
    let mut removed = Vec::new();
    for name in &rule.scripts {
        let still = after
            .scripts
            .iter()
            .any(|s| s.name == *name && !s.loaded_by.is_empty());
        if !still && repo.remove(&format!("scripts/{name}")).is_some() {
            removed.push(name.clone());
        }
    }
    Ok(removed)
}

/// Creates `scripts/<name>` with `content` and a mission-start rule that
/// loads it, after all other rules. Returns the rule index.
pub fn new_script(repo: &mut RepoFiles, name: &str, content: &str) -> Result<usize> {
    if script_entry(&format!("l10n/DEFAULT/{name}")).is_none() {
        return Err(invalid(format!(
            "{name}: expected a file name ending in .lua"
        )));
    }
    let path = format!("scripts/{name}");
    if repo.get(&path).is_some() || repo.get(&format!("files/l10n/DEFAULT/{name}")).is_some() {
        return Err(invalid(format!("{path} exists already")));
    }
    repo.insert(path, content.as_bytes().to_vec());
    let stem = &name[..name.len() - 4];
    insert_rule(repo, usize::MAX, stem, &[name])
}

/// Script files whose name looks like MIST (`mist.lua`, `mist_4_5_126.lua`).
pub fn has_mist(repo: &RepoFiles) -> Result<bool> {
    Ok(list(repo)?.scripts.iter().any(|s| {
        let n = s.name.to_ascii_lowercase();
        (n == "mist.lua" || n.starts_with("mist_")) && !s.loaded_by.is_empty()
    }))
}

// ---------------------------------------------------------------------------

/// The rules with their compiled code, in order.
struct Rules(Vec<Entry>);

struct Entry {
    rule: Table,
    /// 1-based index it had when read (None: new).
    from: Option<usize>,
    condition: String,
    action: String,
}

impl Rules {
    fn read(m: &Table) -> Result<Rules> {
        let rules: Vec<Table> = match m.get("trigrules") {
            None => Vec::new(),
            Some(Value::Table(t)) if t.is_sequence() => t
                .sequence()
                .map(|v| {
                    v.as_table()
                        .cloned()
                        .ok_or_else(|| invalid("trigrules: not a table"))
                })
                .collect::<Result<_>>()?,
            Some(_) => return Err(invalid("mission.trigrules is not a list")),
        };
        let trig = m.get("trig").and_then(Value::as_table);
        let code = |name: &str| -> Vec<String> {
            trig.and_then(|t| t.get(name)?.as_table())
                .map(|t| {
                    t.sequence()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let (conditions, actions) = (code("conditions"), code("actions"));
        let complete = rules
            .iter()
            .all(|r| r.get("rules").is_some() && r.get("actions").is_some());
        if !complete || conditions.len() != rules.len() || actions.len() != rules.len() {
            return Err(invalid(format!(
                "mission.trig does not match mission.trigrules ({} rules, {} conditions, {} \
                 actions): open and save the mission in the DCS editor once",
                rules.len(),
                conditions.len(),
                actions.len()
            )));
        }
        Ok(Rules(
            rules
                .into_iter()
                .zip(conditions.into_iter().zip(actions))
                .enumerate()
                .map(|(i, (rule, (condition, action)))| Entry {
                    rule,
                    from: Some(i + 1),
                    condition,
                    action,
                })
                .collect(),
        ))
    }

    /// Writes `trigrules` and rebuilds `trig` the way the DCS editor does
    /// (`me_trigrules.lua`: generateTriggerFunc2, generateEvents).
    fn write(self, m: &mut Table) -> Result<()> {
        let mut conditions = Vec::new();
        let mut actions = Vec::new();
        let mut func = Table::new();
        let mut startup = Table::new();
        let mut events = Table::new();
        let mut rules = Vec::new();
        for (i, e) in self.0.into_iter().enumerate() {
            let idx = i + 1;
            let kind = str_of(&e.rule, "predicate").to_owned();
            let event = str_of(&e.rule, "eventlist").to_owned();
            let mut action = e.action;
            if let Some(old) = e.from
                && old != idx
                && kind == "triggerOnce"
            {
                let (from, to) = (once_suffix(&event, old), once_suffix(&event, idx));
                let Some(head) = action.strip_suffix(&from) else {
                    return Err(invalid(format!(
                        "trigger rule {old}: unexpected compiled code {action:?}"
                    )));
                };
                action = format!("{head}{to}");
            }
            let call = if kind == "triggerFront" {
                format!(
                    "if mission.trig.conditions[{idx}]() then if not mission.trig.flag[{idx}] then mission.trig.actions[{idx}](); mission.trig.flag[{idx}] = true;end; else mission.trig.flag[{idx}] = false; end;"
                )
            } else {
                format!(
                    "if mission.trig.conditions[{idx}]() then mission.trig.actions[{idx}]() end"
                )
            };
            if !event.is_empty() {
                let list = match events.get_mut(event.as_str()) {
                    Some(Value::Table(t)) => t,
                    _ => {
                        events.insert(event.as_str(), Value::Table(Table::new()));
                        events
                            .get_mut(event.as_str())
                            .unwrap()
                            .as_table_mut()
                            .unwrap()
                    }
                };
                list.insert(
                    idx as i64,
                    Value::Str(format!(
                        "if mission.trig.conditions[{idx}]() then mission.trig.actions[{idx}]() end"
                    )),
                );
            } else if kind == "triggerStart" {
                startup.insert(idx as i64, Value::Str(call));
            } else {
                func.insert(idx as i64, Value::Str(call));
            }
            conditions.push(Value::Str(e.condition));
            actions.push(Value::Str(action));
            rules.push(Value::Table(e.rule));
        }
        let n = rules.len();
        m.insert("trigrules", Value::Table(Table::from_sequence(rules)));
        let trig = match m.get_mut("trig") {
            Some(Value::Table(t)) => t,
            _ => {
                m.insert("trig", Value::Table(Table::new()));
                m.get_mut("trig").unwrap().as_table_mut().unwrap()
            }
        };
        trig.insert("conditions", Value::Table(Table::from_sequence(conditions)));
        trig.insert("actions", Value::Table(Table::from_sequence(actions)));
        trig.insert("func", Value::Table(func));
        trig.insert("funcStartup", Value::Table(startup));
        trig.insert("events", Value::Table(events));
        trig.insert(
            "flag",
            Value::Table(Table::from_sequence((0..n).map(|_| Value::Bool(true)))),
        );
        for k in ["custom", "customStartup"] {
            if trig.get(k).is_none() {
                trig.insert(k, Value::Table(Table::new()));
            }
        }
        Ok(())
    }
}

/// Code a "once" rule appends to its actions: it removes itself.
fn once_suffix(event: &str, idx: usize) -> String {
    if event.is_empty() {
        format!(" mission.trig.func[{idx}]=nil;")
    } else {
        format!(" mission.trig.events[\"{event}\"][{idx}]=nil;")
    }
}

/// A mission-start rule with one `DO SCRIPT FILE` per resource key, and its
/// compiled actions (as `me_predicates.lua` actionToString writes them).
fn loader_rule(comment: &str, keys: &[String]) -> (Table, String) {
    let mut actions = Vec::new();
    let mut code = String::new();
    for key in keys {
        let mut a = Table::new();
        a.insert("file", Value::Str(key.clone()));
        a.insert("predicate", Value::Str("a_do_script_file".into()));
        actions.push(Value::Table(a));
        code.push_str(&format!(
            "a_do_script_file(getValueResourceByKey({}));",
            lua_quote(key)
        ));
    }
    let mut rule = Table::new();
    rule.insert("actions", Value::Table(Table::from_sequence(actions)));
    rule.insert("colorItem", Value::Str("0x00ff80ff".into()));
    rule.insert("comment", Value::Str(comment.to_owned()));
    rule.insert("eventlist", Value::Str(String::new()));
    rule.insert("predicate", Value::Str("triggerStart".into()));
    rule.insert("rules", Value::Table(Table::new()));
    (rule, code)
}

/// Lua's `%q` for the strings used here.
fn lua_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Resource keys for `files`: an existing key that names the file, else a new
/// `ResKey_Action_<n>` numbered from `maxDictId` (as the DCS editor does).
fn resource_keys(m: &mut Table, res: &mut Table, files: &[&str]) -> Vec<String> {
    let mut max = m.get("maxDictId").and_then(Value::as_i64).unwrap_or(0);
    let keys = files
        .iter()
        .map(|file| {
            let found = res.iter().find_map(|(k, v)| match k {
                Key::Str(k) if v.as_str() == Some(file) => Some(k.clone()),
                _ => None,
            });
            found.unwrap_or_else(|| {
                max += 1;
                let key = format!("ResKey_Action_{max}");
                res.insert(key.as_str(), Value::Str((*file).to_owned()));
                key
            })
        })
        .collect();
    m.insert("maxDictId", Value::Int(max));
    keys
}

/// Resource keys of a rule's `DO SCRIPT FILE` actions.
fn file_keys(rule: &Table) -> Vec<String> {
    rule.get("actions")
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(|a| a.sequence())
        .filter_map(Value::as_table)
        .filter(|a| str_of(a, "predicate") == "a_do_script_file")
        .map(|a| str_of(a, "file").to_owned())
        .collect()
}

/// Every string in the trigger rules that names a resource key (scripts,
/// sounds, pictures, ...).
fn resource_refs(m: &Table) -> BTreeSet<String> {
    fn walk(v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::Str(s) if s.starts_with("ResKey_") => {
                out.insert(s.clone());
            }
            Value::Table(t) => t.iter().for_each(|(_, v)| walk(v, out)),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    if let Some(r) = m.get("trigrules") {
        walk(r, &mut out);
    }
    // Resources outside triggers (briefing pictures, ...).
    for (k, v) in m.iter() {
        if !matches!(k, Key::Str(s) if s == "trigrules" || s == "trig") {
            walk(v, &mut out);
        }
    }
    out
}

fn str_of<'a>(t: &'a Table, key: &str) -> &'a str {
    t.get(key).and_then(Value::as_str).unwrap_or("")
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

fn mission(chunk: &[Assignment]) -> Result<&Table> {
    chunk
        .iter()
        .find(|(n, _)| n == "mission")
        .and_then(|(_, v)| v.as_table())
        .ok_or_else(|| invalid(format!("{MISSION}: no 'mission' table")))
}

fn mission_mut(chunk: &mut [Assignment]) -> Result<&mut Table> {
    chunk
        .iter_mut()
        .find(|(n, _)| n == "mission")
        .and_then(|(_, v)| v.as_table_mut())
        .ok_or_else(|| invalid(format!("{MISSION}: no 'mission' table")))
}

fn map_resource_chunk(repo: &RepoFiles) -> Result<Vec<Assignment>> {
    if repo.get(MAP_RESOURCE).is_none() {
        return Ok(vec![("mapResource".to_owned(), Value::Table(Table::new()))]);
    }
    parse(repo, MAP_RESOURCE)
}

fn resources_mut(chunk: &mut Vec<Assignment>) -> Result<&mut Table> {
    if !chunk.iter().any(|(n, _)| n == "mapResource") {
        chunk.push(("mapResource".to_owned(), Value::Table(Table::new())));
    }
    chunk
        .iter_mut()
        .find(|(n, _)| n == "mapResource")
        .and_then(|(_, v)| v.as_table_mut())
        .ok_or_else(|| invalid(format!("{MAP_RESOURCE}: mapResource is not a table")))
}

fn map_resource(repo: &RepoFiles) -> Result<Table> {
    let mut chunk = map_resource_chunk(repo)?;
    Ok(resources_mut(&mut chunk)?.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trigger data as the DCS editor saved it (from a mission with five
    /// scripts, trimmed): a start rule loading two scripts, a start rule
    /// setting a flag, and a once-rule on an event.
    fn repo() -> RepoFiles {
        let mut repo = RepoFiles::default();
        repo.insert(
            MISSION,
            r#"mission = {
    maxDictId = 13,
    trig = {
        actions = {
            "a_do_script_file(getValueResourceByKey(\"ResKey_Action_6\"));a_do_script_file(getValueResourceByKey(\"ResKey_Action_8\"));",
            "a_set_flag(\"SAM-OFF\");",
            "a_set_flag(\"CONVOY-DESTROYED\"); mission.trig.events[\"dead\"][3]=nil;",
            "a_set_flag(\"X\"); mission.trig.func[4]=nil;",
        },
        conditions = {
            "return(true)",
            "return(true)",
            "return(c_group_dead(9) )",
            "return(c_flag_is_true(\"SAM-OFF\") )",
        },
        custom = {},
        customStartup = {},
        events = {
            dead = {
                [3] = "if mission.trig.conditions[3]() then mission.trig.actions[3]() end",
            },
        },
        flag = { true, true, true, true },
        func = {
            [4] = "if mission.trig.conditions[4]() then mission.trig.actions[4]() end",
        },
        funcStartup = {
            "if mission.trig.conditions[1]() then mission.trig.actions[1]() end",
            "if mission.trig.conditions[2]() then mission.trig.actions[2]() end",
        },
    },
    trigrules = {
        {
            actions = {
                { file = "ResKey_Action_6", predicate = "a_do_script_file" },
                { file = "ResKey_Action_8", predicate = "a_do_script_file" },
            },
            colorItem = "0x0080ffff",
            comment = "DML",
            eventlist = "",
            predicate = "triggerStart",
            rules = {},
        },
        {
            actions = { { flag = "SAM-OFF", predicate = "a_set_flag" } },
            comment = "INIT FLAGS",
            eventlist = "",
            predicate = "triggerStart",
            rules = {},
        },
        {
            actions = { { flag = "CONVOY-DESTROYED", predicate = "a_set_flag" } },
            comment = "CONVOY",
            eventlist = "dead",
            predicate = "triggerOnce",
            rules = { { group = 9, predicate = "c_group_dead" } },
        },
        {
            actions = { { flag = "X", predicate = "a_set_flag" } },
            comment = "X",
            eventlist = "",
            predicate = "triggerOnce",
            rules = { { flag = "SAM-OFF", predicate = "c_flag_is_true" } },
        },
    },
}
"#,
        );
        repo.insert(
            MAP_RESOURCE,
            "mapResource = {\n    ResKey_Action_6 = \"dcsCommon.lua\",\n    ResKey_Action_8 = \"cfxZones.lua\",\n}\n",
        );
        repo.insert("scripts/dcsCommon.lua", "-- a");
        repo.insert("scripts/cfxZones.lua", "-- b");
        repo
    }

    fn trig(repo: &RepoFiles) -> Table {
        let chunk = parse(repo, MISSION).unwrap();
        mission(&chunk)
            .unwrap()
            .get("trig")
            .unwrap()
            .as_table()
            .unwrap()
            .clone()
    }

    #[test]
    fn rebuilding_matches_the_dcs_editor() {
        let mut r = repo();
        let before = trig(&r);
        let mut chunk = parse(&r, MISSION).unwrap();
        let m = mission_mut(&mut chunk).unwrap();
        Rules::read(m).unwrap().write(m).unwrap();
        store(&mut r, MISSION, &chunk);
        assert_eq!(before.first_difference(&trig(&r)), None);
    }

    #[test]
    fn lists_scripts_and_rules() {
        let s = list(&repo()).unwrap();
        assert_eq!(s.rule_count, 4);
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.rules[0].scripts, ["dcsCommon.lua", "cfxZones.lua"]);
        assert_eq!(s.scripts[1].name, "dcsCommon.lua");
        assert_eq!(s.scripts[1].loaded_by, [1]);
    }

    #[test]
    fn managed_rules_go_first_and_renumber_the_rest() {
        let mut r = repo();
        let rank = |k: &str| {
            ["MIST", "MOOSE", "CTLD"]
                .iter()
                .position(|x| *x == k)
                .unwrap_or(9)
        };
        let i = set_managed(
            &mut r,
            "MOOSE 2.9.19",
            &[("Moose_.lua".into(), b"-- moose".to_vec())],
            rank,
        )
        .unwrap();
        assert_eq!(i, 1);
        let i = set_managed(
            &mut r,
            "MIST 4.5.126",
            &[("mist.lua".into(), b"-- mist".to_vec())],
            rank,
        )
        .unwrap();
        assert_eq!(i, 1, "MIST before MOOSE");
        let i = set_managed(
            &mut r,
            "CTLD 1.6.1",
            &[("CTLD.lua".into(), b"-- ctld".to_vec())],
            rank,
        )
        .unwrap();
        assert_eq!(i, 3);
        // Update in place.
        let i = set_managed(
            &mut r,
            "MOOSE 2.9.20",
            &[("Moose_.lua".into(), b"-- new".to_vec())],
            rank,
        )
        .unwrap();
        assert_eq!(i, 2);
        assert_eq!(r.get("scripts/Moose_.lua").unwrap(), b"-- new");

        let t = trig(&r);
        let code = |name: &str, i: i64| {
            t.get(name)
                .unwrap()
                .as_table()
                .unwrap()
                .get(i)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        // Rule 3 of before is now 6: its self-removal follows.
        assert_eq!(
            code("actions", 6).unwrap(),
            "a_set_flag(\"CONVOY-DESTROYED\"); mission.trig.events[\"dead\"][6]=nil;"
        );
        assert_eq!(
            code("actions", 7).unwrap(),
            "a_set_flag(\"X\"); mission.trig.func[7]=nil;"
        );
        assert!(code("func", 7).unwrap().contains("conditions[7]"));
        let events = t
            .get("events")
            .unwrap()
            .as_table()
            .unwrap()
            .get("dead")
            .unwrap()
            .as_table()
            .unwrap();
        assert!(events.get(6i64).is_some() && events.get(3i64).is_none());
        assert_eq!(
            code("funcStartup", 1).unwrap(),
            "if mission.trig.conditions[1]() then mission.trig.actions[1]() end"
        );
        assert_eq!(
            code("actions", 1).unwrap(),
            "a_do_script_file(getValueResourceByKey(\"ResKey_Action_15\"));"
        );

        let s = list(&r).unwrap();
        let labels: Vec<_> = s.rules.iter().map(|r| r.comment.as_str()).collect();
        assert_eq!(
            labels,
            [
                "dcsm: MIST 4.5.126",
                "dcsm: MOOSE 2.9.20",
                "dcsm: CTLD 1.6.1",
                "DML"
            ]
        );

        // Removing restores the original numbering.
        for k in ["MOOSE", "MIST", "CTLD"] {
            remove_managed(&mut r, k).unwrap();
        }
        assert_eq!(trig(&r).first_difference(&trig(&repo())), None);
        assert!(r.get("scripts/Moose_.lua").is_none());
        let res = map_resource(&r).unwrap();
        assert_eq!(res.len(), 2);
    }

    #[test]
    fn new_script_loads_last() {
        let mut r = repo();
        assert_eq!(new_script(&mut r, "mission.lua", "-- mine").unwrap(), 5);
        assert!(new_script(&mut r, "mission.lua", "").is_err());
        let s = list(&r).unwrap();
        assert_eq!(s.rules.last().unwrap().comment, "mission");
        assert_eq!(
            s.scripts
                .iter()
                .find(|s| s.name == "mission.lua")
                .unwrap()
                .loaded_by,
            [5]
        );
    }

    #[test]
    fn stubs() {
        let s = stub(Path::new(r"D:\m\scripts\a.lua"));
        assert!(is_stub(s.as_bytes()));
        assert!(s.contains("[==[D:/m/scripts/a.lua]==]"));
        assert_eq!(script_entry("l10n/DEFAULT/a.LUA"), Some("a.LUA"));
        assert_eq!(script_entry("l10n/DEFAULT/x/a.lua"), None);
        assert_eq!(script_entry("l10n/DEFAULT/a.ogg"), None);
    }
}

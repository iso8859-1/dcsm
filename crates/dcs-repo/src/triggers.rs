//! Triggers: the catalog of rule types, conditions and actions the DCS
//! editor offers, and the code it compiles each rule into
//! (`me_predicates.lua` actionToString, `me_trigrules.lua`
//! generateTriggerConditions / generateTriggerActions).

use std::collections::HashMap;
use std::sync::OnceLock;

use dcs_lua::{Table, Value};
use serde::{Deserialize, Serialize};

use crate::files::RepoFiles;
use crate::scripts::{Entry, Rules, map_resource, mission, mission_mut, parse, store};
use crate::{Result, invalid};

const MISSION: &str = "data/mission.lua";
const DICTIONARY: &str = "data/l10n/DEFAULT/dictionary.lua";

/// The catalog, from `tools/extract_triggers.py`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    /// Once, continuous, mission start, front condition.
    pub types: Vec<Kind>,
    /// `[id, label]`; the empty id is "no event".
    pub events: Vec<(String, String)>,
    pub conditions: Vec<Predicate>,
    pub actions: Vec<Predicate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kind {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Predicate {
    pub name: String,
    pub label: String,
    /// "or" between conditions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pseudo: bool,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    pub id: String,
    pub label: String,
    /// The DCS editor's widget: combo, spin, text, checkbox, medit, ...
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// Values from the mission: groups, units, zones, ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// Fixed choices: `[value, label]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<(serde_json::Value, String)>>,
    /// How the value goes into the code; None: as a Lua value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl Catalog {
    pub fn condition(&self, name: &str) -> Option<&Predicate> {
        self.conditions.iter().find(|p| p.name == name)
    }
    pub fn action(&self, name: &str) -> Option<&Predicate> {
        self.actions.iter().find(|p| p.name == name)
    }
}

/// The catalog that comes with dcsm.
pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("triggers.json")).expect("triggers.json is valid")
    })
}

/// The mission's trigger rules (`trigrules`), with the texts of dictionary
/// fields (messages, radio menu items, mark labels) in place of their keys;
/// the keys stay in `KeyDict_<field>`.
pub fn list(repo: &RepoFiles) -> Result<Vec<Table>> {
    let chunk = parse(repo, MISSION)?;
    let m = mission(&chunk)?;
    let dict = dictionary(repo)?;
    let mut rules = tables(m.get("trigrules"));
    for r in &mut rules {
        for (part, kind) in [("rules", Part::Condition), ("actions", Part::Action)] {
            let mut items = tables(r.get(part));
            for item in &mut items {
                for f in dict_fields(item, kind) {
                    let key = item
                        .get(format!("KeyDict_{f}").as_str())
                        .or_else(|| item.get(f.as_str()))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let text = dict.get(key.as_str()).and_then(Value::as_str).unwrap_or("");
                    item.insert(f.as_str(), Value::Str(text.to_owned()));
                }
            }
            r.insert(
                part,
                Value::Table(Table::from_sequence(items.into_iter().map(Value::Table))),
            );
        }
    }
    Ok(rules)
}

/// One rule in [`update`]'s new list.
#[derive(Debug, Clone)]
pub struct RuleEdit {
    /// The 1-based index the rule has now; None for a new rule.
    pub from: Option<usize>,
    /// The rule as [`list`] gives it, changed; None keeps rule `from` as it
    /// is, with its compiled code.
    pub rule: Option<Table>,
}

/// Replaces the trigger rules: `edits` is the new list, in order. Rules not
/// in it are removed. Changed and new rules are compiled as the DCS editor
/// compiles them; their texts go to the dictionary.
pub fn update(repo: &mut RepoFiles, edits: &[RuleEdit]) -> Result<()> {
    let mut chunk = parse(repo, MISSION)?;
    let mut dict_chunk = if repo.get(DICTIONARY).is_some() {
        parse(repo, DICTIONARY)?
    } else {
        vec![("dictionary".to_owned(), Value::Table(Table::new()))]
    };
    let m = mission_mut(&mut chunk)?;
    let ctx = context(m);
    let old = Rules::read(m)?;
    let mut old: Vec<Option<Entry>> = old.0.into_iter().map(Some).collect();
    let mut max_id = m.get("maxDictId").and_then(|v| v.as_i64()).unwrap_or(0);
    // Dictionary keys of the rules kept as they are: changed rules must not
    // share them.
    let mut used = std::collections::HashSet::new();
    for e in edits.iter().filter(|e| e.rule.is_none()) {
        if let Some(Some(o)) = e.from.and_then(|i| old.get(i.wrapping_sub(1))) {
            collect_keys(&o.rule, &mut used);
        }
    }
    let dict = dict_chunk
        .iter_mut()
        .find(|(n, _)| n == "dictionary")
        .and_then(|(_, v)| v.as_table_mut())
        .ok_or_else(|| invalid(format!("{DICTIONARY}: no 'dictionary' table")))?;
    let mut entries = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let idx = i + 1;
        match (&e.rule, e.from) {
            (None, Some(from)) => {
                let entry = old
                    .get_mut(from.wrapping_sub(1))
                    .and_then(Option::take)
                    .ok_or_else(|| invalid(format!("no trigger rule {from}")))?;
                entries.push(entry);
            }
            (None, None) => return Err(invalid("a new trigger rule needs its content")),
            (Some(rule), _) => {
                let mut rule = rule.clone();
                let kind = rule
                    .get("predicate")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if !catalog().types.iter().any(|t| t.name == kind) {
                    return Err(invalid(format!("unknown trigger type {kind:?}")));
                }
                let event = rule
                    .get("eventlist")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if !catalog().events.iter().any(|(id, _)| *id == event) {
                    return Err(invalid(format!("unknown trigger event {event:?}")));
                }
                let mut parts = Vec::new();
                for (part, kind) in [("rules", Part::Condition), ("actions", Part::Action)] {
                    let mut items = tables(rule.get(part));
                    for item in &mut items {
                        for f in dict_fields(item, kind) {
                            let text = item
                                .get(f.as_str())
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let key_field = format!("KeyDict_{f}");
                            let key = match item.get(key_field.as_str()).and_then(Value::as_str) {
                                Some(k) if k.starts_with("DictKey_") && !used.contains(k) => {
                                    k.to_owned()
                                }
                                _ => {
                                    max_id += 1;
                                    let prefix = match f.as_str() {
                                        "comment" => "ActionComment",
                                        "radiotext" => "ActionRadioText",
                                        _ => "ActionText",
                                    };
                                    format!("DictKey_{prefix}_{max_id}")
                                }
                            };
                            used.insert(key.clone());
                            dict.insert(key.as_str(), Value::Str(text));
                            item.insert(f.as_str(), Value::Str(key.clone()));
                            item.insert(key_field.as_str(), Value::Str(key));
                        }
                    }
                    parts.push(items.clone());
                    rule.insert(
                        part,
                        Value::Table(Table::from_sequence(items.into_iter().map(Value::Table))),
                    );
                }
                let condition = compile_conditions(&parts[0], &ctx)?;
                let action = compile_actions(&parts[1], &kind, &event, idx, &ctx)?;
                entries.push(Entry {
                    rule,
                    from: None,
                    condition,
                    action,
                });
            }
        }
    }
    m.insert("maxDictId", Value::Int(max_id));
    Rules(entries).write(m)?;
    store(repo, MISSION, &chunk);
    store(repo, DICTIONARY, &dict_chunk);
    Ok(())
}

/// Resource files the mission has (sounds, pictures, scripts): key and file
/// name, for actions that play or show one.
pub fn resources(repo: &RepoFiles) -> Result<Vec<(String, String)>> {
    let res = map_resource(repo)?;
    let mut out: Vec<(String, String)> = res
        .iter()
        .filter_map(|(k, v)| match k {
            dcs_lua::Key::Str(k) => Some((k.clone(), v.as_str()?.to_owned())),
            _ => None,
        })
        .collect();
    out.sort_by_key(|a| a.1.to_lowercase());
    Ok(out)
}

#[derive(Clone, Copy)]
enum Part {
    Condition,
    Action,
}

/// The fields of a condition or action whose text is in the dictionary.
fn dict_fields(item: &Table, part: Part) -> Vec<String> {
    let Some(name) = item.get("predicate").and_then(Value::as_str) else {
        return Vec::new();
    };
    let p = match part {
        Part::Condition => catalog().condition(name),
        Part::Action => catalog().action(name),
    };
    p.map(|p| {
        p.fields
            .iter()
            .filter(|f| f.code.as_deref() == Some("dict"))
            .map(|f| f.id.clone())
            .collect()
    })
    .unwrap_or_default()
}

fn collect_keys(rule: &Table, out: &mut std::collections::HashSet<String>) {
    for part in ["rules", "actions"] {
        for item in tables(rule.get(part)) {
            for (k, v) in item.iter() {
                if let (dcs_lua::Key::Str(k), Value::Str(v)) = (k, v)
                    && k.starts_with("KeyDict_")
                {
                    out.insert(v.clone());
                }
            }
        }
    }
}

fn dictionary(repo: &RepoFiles) -> Result<Table> {
    if repo.get(DICTIONARY).is_none() {
        return Ok(Table::new());
    }
    let chunk = parse(repo, DICTIONARY)?;
    Ok(chunk
        .iter()
        .find(|(n, _)| n == "dictionary")
        .and_then(|(_, v)| v.as_table())
        .cloned()
        .unwrap_or_default())
}

fn tables(v: Option<&Value>) -> Vec<Table> {
    v.and_then(Value::as_table)
        .map(|t| t.sequence().filter_map(|v| v.as_table().cloned()).collect())
        .unwrap_or_default()
}

/// What compiling needs from the mission: group names by id.
pub fn context(m: &Table) -> Context {
    fn walk(v: &Value, out: &mut HashMap<i64, String>) {
        if let Value::Table(t) = v {
            if let (Some(id), Some(Value::Str(name)), Some(_)) = (
                t.get("groupId").and_then(|v| v.as_i64()),
                t.get("name"),
                t.get("units"),
            ) {
                out.insert(id, name.clone());
            }
            for (_, v) in t.iter() {
                walk(v, out);
            }
        }
    }
    let mut group_names = HashMap::new();
    if let Some(c) = m.get("coalition") {
        walk(c, &mut group_names);
    }
    Context { group_names }
}

/// What compiling needs from the mission besides the rule.
#[derive(Debug, Default, Clone)]
pub struct Context {
    /// Group names by id (for the one action that writes a name).
    pub group_names: HashMap<i64, String>,
}

/// The condition code of a rule (`trig.conditions[i]`), from its `rules`.
pub fn compile_conditions(rules: &[Table], ctx: &Context) -> Result<String> {
    let cat = catalog();
    let mut s = String::from("return(");
    let mut first = true;
    let mut empty = true;
    for r in rules {
        let name = predicate_name(r)?;
        let p = cat
            .condition(name)
            .ok_or_else(|| invalid(format!("unknown trigger condition {name}")))?;
        if p.pseudo {
            if !first {
                s.push_str(name);
                s.push(' ');
            }
            first = true;
        } else {
            empty = false;
            if first {
                first = false;
            } else {
                s.push_str("and ");
            }
            s.push_str(&call(p, r, ctx)?);
            s.push(' ');
        }
    }
    Ok(if empty {
        "return(true)".to_owned()
    } else {
        s + ")"
    })
}

/// The action code of a rule (`trig.actions[i]`): one call per action and,
/// for a "once" rule, the code that removes the rule after it ran.
pub fn compile_actions(
    actions: &[Table],
    kind: &str,
    event: &str,
    index: usize,
    ctx: &Context,
) -> Result<String> {
    let cat = catalog();
    let mut s = String::new();
    for a in actions {
        let name = predicate_name(a)?;
        let p = cat
            .action(name)
            .ok_or_else(|| invalid(format!("unknown trigger action {name}")))?;
        s.push_str(&call(p, a, ctx)?);
        s.push(';');
    }
    if kind == "triggerOnce" {
        s.push_str(&once_suffix(event, index));
    }
    Ok(s)
}

/// Code a "once" rule appends to its actions: it removes itself.
pub(crate) fn once_suffix(event: &str, idx: usize) -> String {
    if event.is_empty() {
        format!(" mission.trig.func[{idx}]=nil;")
    } else {
        format!(" mission.trig.events[\"{event}\"][{idx}]=nil;")
    }
}

fn predicate_name(t: &Table) -> Result<&str> {
    t.get("predicate")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("trigger condition or action without a predicate"))
}

/// `name(arg, ...)` as actionToString writes it.
fn call(p: &Predicate, rule: &Table, ctx: &Context) -> Result<String> {
    let mut s = format!("{}(", p.name);
    for (i, f) in p.fields.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        let value = |key: &str| -> Option<Value> {
            // `rule[field.id] or field.default`: false counts as missing.
            match rule.get(key) {
                Some(Value::Nil | Value::Bool(false)) | None => f.default.as_ref().map(json_value),
                Some(v) => Some(v.clone()),
            }
        };
        match f.code.as_deref() {
            Some("dict") => {
                let v = value(&format!("KeyDict_{}", f.id));
                s.push_str(&format!("getValueDictByKey({})", lua_value(v.as_ref())));
            }
            Some("resource") => {
                let v = value(&f.id);
                s.push_str(&format!("getValueResourceByKey({})", lua_value(v.as_ref())));
            }
            Some("task") => {
                let v = value(&f.id);
                let t = v.as_ref().and_then(Value::as_table);
                let part = |k: i64| t.and_then(|t| t.get(k)).cloned();
                s.push_str(&format!(
                    "{}, {}",
                    lua_value(part(1).as_ref()),
                    lua_value(part(2).as_ref())
                ));
            }
            Some("weapon") => {
                let v = value(&f.id);
                let t = v.as_ref().and_then(Value::as_table);
                let n = |k: i64| {
                    t.and_then(|t| t.get(k))
                        .and_then(Value::as_f64)
                        .map_or(0, |x| x.trunc() as i64)
                };
                s.push_str(&quote(&format!("{}.{}.{}.{}", n(1), n(2), n(3), n(4))));
            }
            Some("airdrome") => {
                let id = value(&f.id);
                let kind = rule
                    .get("data")
                    .and_then(Value::as_table)
                    .and_then(|d| d.get("type"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid(format!("{}: no airdrome or helipad type", p.name)))?;
                s.push_str(&format!("{{{kind}={}}}", plain(id.as_ref())));
            }
            Some("group_name") => {
                let id = value(&f.id).and_then(|v| v.as_i64());
                let name = id
                    .and_then(|id| ctx.group_names.get(&id))
                    .cloned()
                    .unwrap_or_default();
                s.push_str(&quote(&name));
            }
            Some("frequency") => {
                let v = value(&f.id).and_then(|v| v.as_f64()).unwrap_or(0.0);
                s.push_str(&number(v * 1000.0));
            }
            Some(other) => return Err(invalid(format!("unknown field code {other}"))),
            None => s.push_str(&lua_value(value(&f.id).as_ref())),
        }
    }
    s.push(')');
    Ok(s)
}

fn json_value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => n
            .as_i64()
            .map(Value::Int)
            .unwrap_or_else(|| Value::number(n.as_f64().unwrap_or(0.0))),
        serde_json::Value::String(s) => Value::Str(s.clone()),
        _ => Value::Nil,
    }
}

/// valueToString: strings with `%q`, others with `tostring`, nil empty.
fn lua_value(v: Option<&Value>) -> String {
    match v {
        Some(Value::Str(s)) => quote(s),
        other => plain(other),
    }
}

/// `tostring` of a value.
fn plain(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Nil) => String::new(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Int(i)) => i.to_string(),
        Some(Value::Float(f)) => number(*f),
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Table(_)) => "table".to_owned(),
    }
}

/// Lua 5.1 `tostring` of a number (`%.14g`).
pub fn number(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let sci = format!("{f:.13e}");
    let (mantissa, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if !(-4..14).contains(&exp) {
        let m = trim_zeros(mantissa);
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{m}e{sign}{:02}", exp.abs())
    } else {
        let decimals = (13 - exp).max(0) as usize;
        trim_zeros(&format!("{f:.decimals$}")).to_owned()
    }
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// Lua 5.1 `%q`.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' | '\n' => {
                out.push('\\');
                out.push(c);
            }
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\000"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> RepoFiles {
        let mut r = RepoFiles::default();
        r.insert(
            MISSION,
            r#"mission = {
    maxDictId = 3,
    trigrules = {
        {
            predicate = "triggerOnce", eventlist = "", comment = "hello", colorItem = "0x00ff80ff",
            rules = { { predicate = "c_time_after", seconds = 10 } },
            actions = { { predicate = "a_out_text_delay", text = "DictKey_ActionText_3", KeyDict_text = "DictKey_ActionText_3", seconds = 10, clearview = false, start_delay = 0 } },
        },
        {
            predicate = "triggerStart", eventlist = "", comment = "flag",
            rules = {},
            actions = { { predicate = "a_set_flag", flag = "1" } },
        },
    },
    trig = {
        conditions = { "return(c_time_after(10) )", "return(true)" },
        actions = {
            "a_out_text_delay(getValueDictByKey(\"DictKey_ActionText_3\"), 10, false, 0); mission.trig.func[1]=nil;",
            "a_set_flag(\"1\");",
        },
        func = { "if mission.trig.conditions[1]() then mission.trig.actions[1]() end" },
        funcStartup = { [2] = "if mission.trig.conditions[2]() then mission.trig.actions[2]() end" },
        events = {},
        flag = { true, true },
        custom = {},
        customStartup = {},
    },
}
"#,
        );
        r.insert(
            DICTIONARY,
            "dictionary = {\n    DictKey_ActionText_3 = \"Hello\",\n}\n",
        );
        r
    }

    fn trig(r: &RepoFiles) -> Table {
        let chunk = parse(r, MISSION).unwrap();
        mission(&chunk)
            .unwrap()
            .get("trig")
            .unwrap()
            .as_table()
            .unwrap()
            .clone()
    }

    #[test]
    fn edits_texts_and_order() {
        let mut r = repo();
        let rules = list(&r).unwrap();
        let msg = rules[0]
            .get("actions")
            .unwrap()
            .as_table()
            .unwrap()
            .get(1)
            .unwrap()
            .as_table()
            .unwrap();
        assert_eq!(msg.get("text").unwrap().as_str(), Some("Hello"));

        // Change the text, swap the rules, add a copy of the first.
        let mut first = rules[0].clone();
        let mut actions = tables(first.get("actions"));
        actions[0].insert("text", Value::Str("Hello again".into()));
        first.insert(
            "actions",
            Value::Table(Table::from_sequence(actions.into_iter().map(Value::Table))),
        );
        update(
            &mut r,
            &[
                RuleEdit {
                    from: Some(2),
                    rule: None,
                },
                RuleEdit {
                    from: Some(1),
                    rule: Some(first.clone()),
                },
                RuleEdit {
                    from: None,
                    rule: Some(first),
                },
            ],
        )
        .unwrap();
        let t = trig(&r);
        let acts: Vec<String> = t
            .get("actions")
            .unwrap()
            .as_table()
            .unwrap()
            .sequence()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(acts[0], "a_set_flag(\"1\");");
        assert_eq!(
            acts[1],
            "a_out_text_delay(getValueDictByKey(\"DictKey_ActionText_3\"), 10, false, 0); mission.trig.func[2]=nil;"
        );
        // The copy gets its own text.
        assert_eq!(
            acts[2],
            "a_out_text_delay(getValueDictByKey(\"DictKey_ActionText_4\"), 10, false, 0); mission.trig.func[3]=nil;"
        );
        let startup = t.get("funcStartup").unwrap().as_table().unwrap();
        assert!(startup.get(1).is_some());
        let texts: Vec<String> = list(&r)
            .unwrap()
            .iter()
            .skip(1)
            .map(|r| {
                tables(r.get("actions"))[0]
                    .get("text")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(texts, ["Hello again", "Hello again"]);
    }

    #[test]
    fn numbers_as_lua_writes_them() {
        assert_eq!(number(10.0), "10");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(251000.0), "251000");
        assert_eq!(number(0.1 + 0.2), "0.3");
        assert_eq!(number(1e20), "1e+20");
        assert_eq!(number(-0.0001), "-0.0001");
        assert_eq!(number(0.00001), "1e-05");
    }

    #[test]
    fn compiles_like_the_dcs_editor() {
        let t = |s: &str| dcs_lua::parse_value(s).unwrap().as_table().unwrap().clone();
        let ctx = Context::default();
        let rules = [
            t(r#"{ predicate = "c_flag_is_true", flag = "5" }"#),
            t(r#"{ predicate = "or" }"#),
            t(r#"{ predicate = "c_time_after", seconds = 30 }"#),
            t(r#"{ predicate = "c_unit_alive", unit = 12 }"#),
        ];
        assert_eq!(
            compile_conditions(&rules, &ctx).unwrap(),
            r#"return(c_flag_is_true("5") or c_time_after(30) and c_unit_alive(12) )"#
        );
        assert_eq!(compile_conditions(&[], &ctx).unwrap(), "return(true)");
        let actions = [t(
            r#"{ predicate = "a_out_text_delay", text = "DictKey_ActionText_3", KeyDict_text = "DictKey_ActionText_3", seconds = 10, clearview = false, start_delay = 0 }"#,
        )];
        assert_eq!(
            compile_actions(&actions, "triggerOnce", "", 4, &ctx).unwrap(),
            r#"a_out_text_delay(getValueDictByKey("DictKey_ActionText_3"), 10, false, 0); mission.trig.func[4]=nil;"#
        );
    }
}

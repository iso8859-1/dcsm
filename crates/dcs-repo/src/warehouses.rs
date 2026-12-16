//! Sparse storage of the `warehouses` entry.
//!
//! The DCS mission editor writes a full record for every airfield of the map
//! and every warehouse object, even when nothing was changed: on load it merges
//! the mission's data into a default record (`fillWarehouse` / `mergeWarehouses`
//! in `MissionEditor/modules/me_mission.lua`).
//!
//! **Record values.** A value equal to the default record is left out of the
//! repository; the build writes it back. Keys the original record did not have
//! at all (older missions) are listed in [`ABSENT`], so the build does not add
//! them.
//!
//! **Aircraft and weapon lists.** For a warehouse with limited stock the editor
//! writes a list of *every type installed on the saving machine*, mods included.
//! In the repository such a list keeps only entries that differ from the default
//! (`initialAmount = 100`) and is marked with [`FILL`]. The types that were
//! installed go to the per-user type list ([`crate::LocalState::warehouse_types`]);
//! the build re-expands marked lists from it, like the editor does on load.
//! Without a type list the build fails: tested in DCS, the game itself (unlike
//! the editor) gives types missing from such a list 0 stock.
//!
//! Such weapon lists are stored and built sorted by `wsType`; their order has
//! no meaning to DCS.
//!
//! Importing into an existing repository keeps explicit entries for types the
//! saving machine does not have installed: the editor silently drops those.

use std::collections::{BTreeMap, HashSet};

use dcs_lua::{Assignment, Key, Table, Value, parse_value};

/// Record key listing default keys the original record did not have.
pub(crate) const ABSENT: &str = "_absent";
/// List key marking that default entries were left out.
pub(crate) const FILL: &str = "_fill";

/// `AirportsEquipmentDefault.LA/weapon.initialAmount` (`Config/AirportsEquipment.lua`).
const DEFAULT_AMOUNT: f64 = 100.0;
const AIRCRAFT_KINDS: [&str; 2] = ["planes", "helicopters"];

/// The editor's default record (`fillWarehouse`), as saved for a warehouse
/// with unlimited stock. `coalition` has no default and is always kept.
const DEFAULT_RECORD: &str = r#"{
    unlimitedAircrafts = true,
    unlimitedFuel = true,
    unlimitedMunitions = true,
    dynamicSpawn = false,
    allowHotStart = false,
    dynamicCargo = true,
    speed = 16.666666,
    periodicity = 30,
    size = 100,
    jet_fuel = { InitFuel = 100 },
    gasoline = { InitFuel = 100 },
    methanol_mixture = { InitFuel = 100 },
    diesel = { InitFuel = 100 },
    OperatingLevel_Eqp = 10,
    OperatingLevel_Air = 10,
    OperatingLevel_Fuel = 10,
    aircrafts = {},
    weapons = {},
    suppliers = {},
}"#;

fn default_record() -> Table {
    match parse_value(DEFAULT_RECORD) {
        Ok(Value::Table(t)) => t,
        _ => unreachable!("DEFAULT_RECORD is a valid table"),
    }
}

/// Where a record lives: `("airports" | "warehouses", id)`.
type RecordId = (String, Key);

/// All records of a `warehouses` chunk.
fn records_mut(chunk: &mut [Assignment]) -> Vec<(RecordId, &mut Table)> {
    let mut out = Vec::new();
    for (name, value) in chunk.iter_mut() {
        let (true, Some(root)) = (name == "warehouses", value.as_table_mut()) else {
            continue;
        };
        for (group, records) in root.iter_mut() {
            let Key::Str(group) = group else { continue };
            if group != "airports" && group != "warehouses" {
                continue;
            }
            let Some(records) = records.as_table_mut() else {
                continue;
            };
            for (id, record) in records.iter_mut() {
                if let Some(record) = record.as_table_mut() {
                    out.push(((group.clone(), id.clone()), record));
                }
            }
        }
    }
    out
}

fn find_record<'a>(chunk: &'a [Assignment], (group, id): &RecordId) -> Option<&'a Table> {
    chunk
        .iter()
        .find(|(n, _)| n == "warehouses")?
        .1
        .as_table()?
        .get(group.as_str())?
        .as_table()?
        .get(id.clone())?
        .as_table()
}

/// Sorts weapon entries by `wsType`. The order carries no meaning: the editor
/// matches entries by `wsType` (`mergeWarehouses`) and writes its own order.
fn sort_weapons(entries: &mut [Value]) {
    entries.sort_by_key(|e| {
        e.as_table()
            .and_then(|t| t.get("wsType"))
            .and_then(Value::as_table)
            .map(|ws| {
                ws.sequence()
                    .map(|v| v.as_i64().unwrap_or(i64::MAX))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
}

/// Identity of a weapon entry: its `wsType`.
fn weapon_key(entry: &Value) -> Option<String> {
    entry.as_table()?.get("wsType").map(dcs_lua::write_value)
}

fn amount_is_default(t: &Table) -> bool {
    t.get("initialAmount")
        .is_some_and(|v| v.semantic_eq(&Value::Float(DEFAULT_AMOUNT)))
}

/// `{ initialAmount = 100, unlimited = false, wsType = .. [, linkDynTempl = 0] }`
fn is_default_aircraft(entry: &Value) -> bool {
    let Some(t) = entry.as_table() else {
        return false;
    };
    amount_is_default(t)
        && t.get("unlimited") == Some(&Value::Bool(false))
        && t.get("wsType").and_then(Value::as_table).is_some()
        && t.get("linkDynTempl").is_none_or(|v| v.as_i64() == Some(0))
        && t.iter().all(|(k, _)| {
            matches!(k, Key::Str(s) if ["initialAmount", "unlimited", "wsType", "linkDynTempl"].contains(&s.as_str()))
        })
}

/// `{ initialAmount = 100, wsType = .. }`
fn is_default_weapon(entry: &Value) -> bool {
    let Some(t) = entry.as_table() else {
        return false;
    };
    t.len() == 2 && amount_is_default(t) && t.get("wsType").and_then(Value::as_table).is_some()
}

/// The default form of an explicit entry, for the type list.
fn as_default(entry: &Value, aircraft: bool) -> Value {
    let mut t = Table::new();
    t.insert("initialAmount", Value::number(DEFAULT_AMOUNT));
    if let Some(ws) = entry.as_table().and_then(|e| e.get("wsType")) {
        t.insert("wsType", ws.clone());
    }
    if aircraft {
        t.insert("unlimited", Value::Bool(false));
        t.insert("linkDynTempl", Value::Int(0));
    }
    Value::Table(t)
}

/// Types seen in full lists: per aircraft kind by name, weapons in list order.
#[derive(Default)]
struct TypeList {
    aircraft: BTreeMap<&'static str, BTreeMap<String, (Value, bool)>>,
    weapons: Vec<(String, Value)>,
    weapon_keys: HashSet<String>,
}

impl TypeList {
    /// `exact`: the entry was a default entry and is stored as it was.
    fn add_aircraft(&mut self, kind: &'static str, name: &str, entry: &Value, exact: bool) {
        let list = self.aircraft.entry(kind).or_default();
        let form = if exact {
            entry.clone()
        } else {
            as_default(entry, true)
        };
        match list.get(name) {
            Some((_, true)) => {}
            Some(_) if !exact => {}
            _ => {
                list.insert(name.to_owned(), (form, exact));
            }
        }
    }

    fn add_weapon(&mut self, entry: &Value, exact: bool) {
        let Some(key) = weapon_key(entry) else { return };
        let form = if exact {
            entry.clone()
        } else {
            as_default(entry, false)
        };
        if self.weapon_keys.insert(key.clone()) {
            self.weapons.push((key, form));
        } else if exact && let Some(slot) = self.weapons.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = form;
        }
    }

    fn has_aircraft(&self, kind: &str, name: &str) -> bool {
        self.aircraft
            .get(kind)
            .is_some_and(|l| l.contains_key(name))
    }

    fn is_empty(&self) -> bool {
        self.aircraft.is_empty() && self.weapons.is_empty()
    }

    fn to_table(&self) -> Table {
        let mut t = Table::new();
        for (kind, list) in &self.aircraft {
            let entries = list
                .iter()
                .map(|(n, (v, _))| (Key::Str(n.clone()), v.clone()));
            t.insert(*kind, Value::Table(entries.collect()));
        }
        if !self.weapons.is_empty() {
            let seq = Table::from_sequence(self.weapons.iter().map(|(_, v)| v.clone()));
            t.insert("weapons", Value::Table(seq));
        }
        t
    }
}

/// Is `t` a list the editor wrote in full (aircraft by name / weapon array)?
fn is_full_aircraft_list(t: &Table) -> bool {
    !t.is_empty()
        && t.get(FILL).is_none()
        && t.iter()
            .all(|(k, v)| matches!(k, Key::Str(_)) && v.as_table().is_some())
}

fn is_full_weapon_list(t: &Table) -> bool {
    !t.is_empty() && t.is_sequence() && t.sequence().all(|v| weapon_key(v).is_some())
}

/// Import: makes every record sparse. Returns the types seen in full lists.
///
/// `previous` is the repository's current `warehouses` chunk, if any: explicit
/// list entries there for types that are not installed on the saving machine
/// are kept.
pub(crate) fn make_sparse(
    chunk: &mut [Assignment],
    previous: Option<&[Assignment]>,
) -> Option<Table> {
    let mut types = TypeList::default();
    let mut records = records_mut(chunk);

    // 1. Lists: collect the installed types.
    for (_, record) in records.iter_mut() {
        if let Some(aircrafts) = record.get("aircrafts").and_then(Value::as_table) {
            for kind in AIRCRAFT_KINDS {
                let Some(list) = aircrafts.get(kind).and_then(Value::as_table) else {
                    continue;
                };
                if !is_full_aircraft_list(list) {
                    continue;
                }
                for (key, entry) in list {
                    if let Key::Str(name) = key {
                        types.add_aircraft(kind, name, entry, is_default_aircraft(entry));
                    }
                }
            }
        }
        if let Some(weapons) = record.get("weapons").and_then(Value::as_table)
            && is_full_weapon_list(weapons)
        {
            for entry in weapons.sequence() {
                types.add_weapon(entry, is_default_weapon(entry));
            }
        }
    }

    // 2. Drop default entries from lists holding exactly the installed types
    //    (as the DCS editor writes them). Lists that differ, e.g. from older
    //    DCS versions, stay explicit so the build reproduces them exactly.
    for (_, record) in records.iter_mut() {
        if let Some(aircrafts) = record.get_mut("aircrafts").and_then(Value::as_table_mut) {
            for kind in AIRCRAFT_KINDS {
                let Some(list) = aircrafts.get_mut(kind).and_then(Value::as_table_mut) else {
                    continue;
                };
                let Some(installed) = types.aircraft.get(kind) else {
                    continue;
                };
                let complete = is_full_aircraft_list(list)
                    && list.len() == installed.len()
                    && installed.keys().all(|n| list.get(n.as_str()).is_some());
                if !complete {
                    continue;
                }
                let mut dropped = false;
                for (name, (form, exact)) in installed {
                    if *exact && list.get(name.as_str()).is_some_and(|e| e.semantic_eq(form)) {
                        list.remove(name.as_str());
                        dropped = true;
                    }
                }
                if dropped {
                    list.insert(FILL, Value::Bool(true));
                }
            }
        }
        if let Some(weapons) = record.get_mut("weapons").and_then(Value::as_table_mut) {
            let keys: Vec<String> = weapons.sequence().filter_map(weapon_key).collect();
            let unique: HashSet<&String> = keys.iter().collect();
            let complete = is_full_weapon_list(weapons)
                && keys.len() == weapons.len()
                && unique.len() == keys.len()
                && keys.len() == types.weapons.len()
                && keys.iter().all(|k| types.weapon_keys.contains(k));
            if !complete {
                continue;
            }
            let mut kept = Vec::new();
            for entry in weapons.sequence() {
                let key = weapon_key(entry);
                let is_exact_default = types
                    .weapons
                    .iter()
                    .find(|(k, _)| Some(k) == key.as_ref())
                    .is_some_and(|(_, form)| is_default_weapon(form) && entry.semantic_eq(form));
                if !is_exact_default {
                    kept.push(entry.clone());
                }
            }
            if kept.len() < weapons.len() {
                sort_weapons(&mut kept);
                let mut sparse = Table::from_sequence(kept);
                sparse.insert(FILL, Value::Bool(true));
                *weapons = sparse;
            }
        }
    }

    // 2. Keep explicit entries for types the saving machine does not know.
    if let Some(previous) = previous {
        for (id, record) in records.iter_mut() {
            if let Some(old) = find_record(previous, id) {
                carry_over(record, old, &types);
            }
        }
    }

    // 3. Record values: drop defaults.
    let defaults = default_record();
    for (_, record) in records.iter_mut() {
        sparse_values(record, &defaults);
    }

    (!types.is_empty()).then(|| types.to_table())
}

fn carry_over(record: &mut Table, old: &Table, types: &TypeList) {
    if let (Some(new), Some(old)) = (
        record.get_mut("aircrafts").and_then(Value::as_table_mut),
        old.get("aircrafts").and_then(Value::as_table),
    ) {
        for kind in AIRCRAFT_KINDS {
            let (Some(new_list), Some(old_list)) = (
                new.get_mut(kind).and_then(Value::as_table_mut),
                old.get(kind).and_then(Value::as_table),
            ) else {
                continue;
            };
            for (key, entry) in old_list {
                let Key::Str(name) = key else { continue };
                if name != FILL
                    && !types.has_aircraft(kind, name)
                    && new_list.get(name.as_str()).is_none()
                {
                    new_list.insert(key.clone(), entry.clone());
                }
            }
        }
    }
    if let (Some(new), Some(old)) = (
        record.get_mut("weapons").and_then(Value::as_table_mut),
        old.get("weapons").and_then(Value::as_table),
    ) && !new.is_empty()
    {
        let present: HashSet<String> = new.sequence().filter_map(weapon_key).collect();
        let mut extra: Vec<Value> = old
            .sequence()
            .filter(|e| {
                weapon_key(e)
                    .is_some_and(|k| !types.weapon_keys.contains(&k) && !present.contains(&k))
            })
            .cloned()
            .collect();
        if !extra.is_empty() {
            let fill = new.remove(FILL);
            let mut all: Vec<Value> = new.sequence().cloned().collect();
            all.append(&mut extra);
            if fill.is_some() {
                sort_weapons(&mut all);
            }
            *new = Table::from_sequence(all);
            if let Some(fill) = fill {
                new.insert(FILL, fill);
            }
        }
    }
}

fn sparse_values(record: &mut Table, defaults: &Table) {
    if record.get(ABSENT).is_some() {
        // Would be ambiguous; DCS never writes this key. Keep the record as is.
        return;
    }
    let mut absent = Vec::new();
    for (key, default) in defaults {
        match record.get(key.clone()) {
            None => absent.push(key.clone()),
            Some(v) if v.semantic_eq(default) => {
                record.remove(key.clone());
            }
            Some(_) => {}
        }
    }
    if !absent.is_empty() {
        let names = absent.into_iter().map(|k| match k {
            Key::Str(s) => Value::Str(s),
            Key::Int(i) => Value::Int(i),
        });
        record.insert(ABSENT, Value::Table(Table::from_sequence(names)));
    }
}

/// Build: restores defaults and expands marked lists from `types`.
///
/// Fails if a marked list cannot be expanded: verified in DCS, the game gives
/// types missing from a limited list 0 stock (only the editor fills them in
/// with the default), so writing the sparse list would change the mission.
pub(crate) fn expand(chunk: &mut [Assignment], types: Option<&Table>) -> Result<(), String> {
    let defaults = default_record();
    let mut unexpanded = Vec::new();
    for ((group, id), record) in records_mut(chunk) {
        expand_values(record, &defaults);
        let label = match &id {
            Key::Int(i) => format!("{group}[{i}]"),
            Key::Str(s) => format!("{group}[{s:?}]"),
        };
        if let Some(aircrafts) = record.get_mut("aircrafts").and_then(Value::as_table_mut) {
            for kind in AIRCRAFT_KINDS {
                let Some(list) = aircrafts.get_mut(kind).and_then(Value::as_table_mut) else {
                    continue;
                };
                if list.remove(FILL).is_none() {
                    continue;
                }
                match types.and_then(|t| t.get(kind)).and_then(Value::as_table) {
                    Some(installed) => {
                        for (name, form) in installed {
                            if list.get(name.clone()).is_none() {
                                list.insert(name.clone(), form.clone());
                            }
                        }
                    }
                    None => unexpanded.push(format!("{label}.aircrafts.{kind}")),
                }
            }
        }
        if let Some(weapons) = record.get_mut("weapons").and_then(Value::as_table_mut)
            && weapons.remove(FILL).is_some()
        {
            match types
                .and_then(|t| t.get("weapons"))
                .and_then(Value::as_table)
            {
                Some(installed) => {
                    let mut explicit: Vec<Value> = weapons.sequence().cloned().collect();
                    let mut all = Vec::new();
                    for form in installed.sequence() {
                        let key = weapon_key(form);
                        match explicit.iter().position(|e| weapon_key(e) == key) {
                            Some(i) => all.push(explicit.remove(i)),
                            None => all.push(form.clone()),
                        }
                    }
                    all.append(&mut explicit);
                    sort_weapons(&mut all);
                    *weapons = Table::from_sequence(all);
                }
                None => unexpanded.push(format!("{label}.weapons")),
            }
        }
    }
    if unexpanded.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "warehouses: {} list(s) with limited stock need the aircraft/weapon types installed \
             on this machine ({}), but there is no local type list (.dcsm/warehouse-types.lua). \
             Without it these types would have 0 stock in the game. Import a mission with \
             limited warehouse stock, saved by your DCS editor, to create it.",
            unexpanded.len(),
            unexpanded.join(", ")
        ))
    }
}

fn expand_values(record: &mut Table, defaults: &Table) {
    let absent: Vec<Value> = match record.remove(ABSENT) {
        Some(Value::Table(t)) => t.sequence().cloned().collect(),
        _ => Vec::new(),
    };
    for (key, default) in defaults {
        let Key::Str(name) = key else { continue };
        if record.get(key.clone()).is_none() && !absent.iter().any(|a| a.as_str() == Some(name)) {
            record.insert(key.clone(), default.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dcs_lua::parse_chunk;

    const SAMPLE: &str = r#"warehouses = {
        airports = {
            [12] = {
                coalition = "NEUTRAL",
                unlimitedAircrafts = true, unlimitedFuel = true, unlimitedMunitions = true,
                dynamicSpawn = false, allowHotStart = false, dynamicCargo = true,
                speed = 16.666666, periodicity = 30, size = 100,
                jet_fuel = { InitFuel = 100 }, gasoline = { InitFuel = 100 },
                methanol_mixture = { InitFuel = 100 }, diesel = { InitFuel = 100 },
                OperatingLevel_Eqp = 10, OperatingLevel_Air = 10, OperatingLevel_Fuel = 10,
                aircrafts = {}, weapons = {}, suppliers = {},
            },
            [13] = {
                coalition = "RED", unlimitedFuel = false, jet_fuel = { InitFuel = 50 },
                speed = 16.666666, size = 100,
            },
        },
        warehouses = {},
    }"#;

    /// A limited warehouse as the editor writes it: every installed type.
    const LIMITED: &str = r#"warehouses = {
        airports = {
            [215] = {
                coalition = "BLUE", unlimitedAircrafts = false, unlimitedMunitions = false,
                aircrafts = {
                    planes = {
                        ["A-10C"] = { initialAmount = 0, unlimited = false, wsType = { 1, 1, 6, 58 } },
                        ["F-16C_50"] = { initialAmount = 4, unlimited = false, wsType = { 1, 1, 1, 274 } },
                        ["A400M_Atlas"] = { initialAmount = 100, unlimited = false, linkDynTempl = 0, wsType = { 1, 1, 5, 376 } },
                        ["F-104G"] = { initialAmount = 100, unlimited = false, linkDynTempl = 0, wsType = { 1, 1, 1, 400 } },
                    },
                    helicopters = {
                        ["UH-1H"] = { initialAmount = 100, unlimited = false, linkDynTempl = 0, wsType = { 1, 2, 2, 1 } },
                    },
                },
                weapons = {
                    { initialAmount = 100, wsType = { 4, 4, 7, 1 } },
                    { initialAmount = 3, wsType = { 4, 4, 7, 2 } },
                    { initialAmount = 100, wsType = { 4, 4, 7, 3 } },
                },
            },
        },
        warehouses = {},
    }"#;

    fn text(chunk: &[Assignment]) -> String {
        dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)))
    }

    fn assert_same(a: &[Assignment], b: &[Assignment]) {
        let (Value::Table(a), Value::Table(b)) = (&a[0].1, &b[0].1) else {
            panic!()
        };
        assert!(a.semantic_eq(b), "{:?}", a.first_difference(b));
    }

    /// Import then build through the repository text, with the local type list.
    fn round_trip(src: &str) -> (String, Option<Table>, Vec<Assignment>) {
        let mut chunk = parse_chunk(src).unwrap();
        let types = make_sparse(&mut chunk, None);
        let stored = text(&chunk);
        let mut back = parse_chunk(&stored).unwrap();
        expand(&mut back, types.as_ref()).unwrap();
        (stored, types, back)
    }

    #[test]
    fn default_record_becomes_tiny() {
        let (stored, _, _) = round_trip(SAMPLE);
        assert!(
            stored.contains("[12] = {\n            coalition = \"NEUTRAL\",\n        },"),
            "{stored}"
        );
    }

    #[test]
    fn values_round_trip_including_absent_keys() {
        let (stored, _, back) = round_trip(SAMPLE);
        assert!(stored.contains("_absent"), "{stored}");
        assert!(stored.contains("unlimitedFuel = false"));
        assert!(
            !stored.contains("speed = "),
            "defaults are left out:\n{stored}"
        );
        assert_same(&parse_chunk(SAMPLE).unwrap(), &back);
    }

    #[test]
    fn limited_lists_keep_only_explicit_entries() {
        let (stored, types, back) = round_trip(LIMITED);
        assert!(
            stored.contains("[\"A-10C\"]") && stored.contains("[\"F-16C_50\"]"),
            "{stored}"
        );
        assert!(
            !stored.contains("A400M") && !stored.contains("F-104G") && !stored.contains("UH-1H")
        );
        assert!(
            stored.contains("initialAmount = 3,") && stored.matches("_fill = true").count() == 3
        );
        let types = types.unwrap();
        assert!(
            types
                .get("planes")
                .unwrap()
                .as_table()
                .unwrap()
                .get("A400M_Atlas")
                .is_some()
        );
        assert_same(&parse_chunk(LIMITED).unwrap(), &back);
    }

    #[test]
    fn without_type_list_build_fails() {
        // Verified in DCS: the game gives types missing from a limited list
        // 0 stock, so a sparse list must never reach a .miz.
        let mut chunk = parse_chunk(LIMITED).unwrap();
        make_sparse(&mut chunk, None);
        let error = expand(&mut chunk, None).unwrap_err();
        assert!(error.contains("airports[215].aircrafts.planes"), "{error}");
    }

    #[test]
    fn import_keeps_entries_of_types_the_saver_does_not_have() {
        // Repository state: saved by someone with the F-104G mod, set to 0.
        let mut first = parse_chunk(&LIMITED.replace(
            r#"["F-104G"] = { initialAmount = 100,"#,
            r#"["F-104G"] = { initialAmount = 0,"#,
        ))
        .unwrap();
        make_sparse(&mut first, None);
        let repo = parse_chunk(&text(&first)).unwrap();

        // Saved again by someone without the mod: the editor dropped F-104G.
        let without_mod = LIMITED.replace(
            r#"["F-104G"] = { initialAmount = 100, unlimited = false, linkDynTempl = 0, wsType = { 1, 1, 1, 400 } },"#,
            "",
        );
        let mut second = parse_chunk(&without_mod).unwrap();
        make_sparse(&mut second, Some(&repo));
        assert_eq!(text(&second), text(&first), "explicit F-104G = 0 is kept");
    }
}

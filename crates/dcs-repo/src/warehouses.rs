//! Sparse storage of the `warehouses` entry.
//!
//! The DCS mission editor writes a full record for every airfield of the map
//! and every warehouse object, even when nothing was changed: on load it merges
//! the mission's data into a default record (`fillWarehouse` / `mergeWarehouses`
//! in `MissionEditor/modules/me_mission.lua`). New airfields from DCS updates
//! therefore show up as ~30 lines each.
//!
//! In the repository, a value equal to that default is left out; the build
//! writes it back. Keys the original record did not have at all (older missions)
//! are listed in [`ABSENT`], so the build does not add them: the round trip is
//! exact.
//!
//! Aircraft and weapon lists are kept as they are (they only exist for
//! warehouses with limited stock).

use dcs_lua::{Table, Value, parse_value};

/// Entry key listing default keys the original record did not have.
pub(crate) const ABSENT: &str = "_absent";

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

/// The record tables: `warehouses.airports[*]` and `warehouses.warehouses[*]`.
fn records_mut(chunk: &mut [dcs_lua::Assignment]) -> impl Iterator<Item = &mut Table> {
    chunk
        .iter_mut()
        .filter(|(n, _)| n == "warehouses")
        .filter_map(|(_, v)| v.as_table_mut())
        .flat_map(|root| root.iter_mut())
        .filter(|(k, _)| matches!(k, dcs_lua::Key::Str(s) if s == "airports" || s == "warehouses"))
        .filter_map(|(_, v)| v.as_table_mut())
        .flat_map(|records| records.iter_mut())
        .filter_map(|(_, v)| v.as_table_mut())
}

/// Removes default values from every record (import).
pub(crate) fn make_sparse(chunk: &mut [dcs_lua::Assignment]) {
    let defaults = default_record();
    for record in records_mut(chunk) {
        if record.get(ABSENT).is_some() {
            // Would be ambiguous; DCS never writes this key. Keep the record as is.
            continue;
        }
        let mut absent = Vec::new();
        for (key, default) in &defaults {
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
                dcs_lua::Key::Str(s) => Value::Str(s),
                dcs_lua::Key::Int(i) => Value::Int(i),
            });
            record.insert(ABSENT, Value::Table(Table::from_sequence(names)));
        }
    }
}

/// Puts default values back into every record (build).
pub(crate) fn expand(chunk: &mut [dcs_lua::Assignment]) {
    let defaults = default_record();
    for record in records_mut(chunk) {
        let absent: Vec<Value> = match record.remove(ABSENT) {
            Some(Value::Table(t)) => t.sequence().cloned().collect(),
            _ => Vec::new(),
        };
        for (key, default) in &defaults {
            let dcs_lua::Key::Str(name) = key else {
                continue;
            };
            if record.get(key.clone()).is_none() && !absent.iter().any(|a| a.as_str() == Some(name))
            {
                record.insert(key.clone(), default.clone());
            }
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

    #[test]
    fn default_record_becomes_tiny() {
        let mut chunk = parse_chunk(SAMPLE).unwrap();
        make_sparse(&mut chunk);
        let text = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        assert!(
            text.contains("[12] = {\n            coalition = \"NEUTRAL\",\n        },"),
            "{text}"
        );
    }

    #[test]
    fn round_trip_is_exact_including_absent_keys() {
        let original = parse_chunk(SAMPLE).unwrap();
        let mut chunk = original.clone();
        make_sparse(&mut chunk);
        let text = dcs_lua::write_chunk_repo(chunk.iter().map(|(n, v)| (n.as_str(), v)));
        // Record 13 only had some keys: the rest is listed as absent.
        assert!(text.contains("_absent"), "{text}");
        assert!(text.contains("unlimitedFuel = false"));
        assert!(!text.contains("speed = "), "defaults are left out:\n{text}");

        let mut back = parse_chunk(&text).unwrap();
        expand(&mut back);
        assert_eq!(back.len(), original.len());
        let (Value::Table(a), Value::Table(b)) = (&original[0].1, &back[0].1) else {
            panic!()
        };
        assert!(a.semantic_eq(b), "{:?}", a.first_difference(b));
    }
}

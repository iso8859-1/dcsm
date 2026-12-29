//! A new, empty mission, as the DCS mission editor creates one.

use std::collections::BTreeSet;

use dcs_lua::{Table, Value};

use crate::{FORMAT_VERSION, MANIFEST, RepoFiles, Result, invalid};

/// The countries (DCS ids) of each side in a new mission of the DCS editor.
const BLUE: &[i64] = &[
    1, 2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 15, 16, 20, 21, 26, 28, 40, 45, 46, 80,
];
const RED: &[i64] = &[0, 18, 19, 24, 27, 34, 37, 38, 43, 47, 81];
const NEUTRALS: &[i64] = &[
    7, 17, 22, 23, 25, 29, 30, 31, 32, 33, 35, 36, 39, 41, 42, 44, 48, 49, 50, 51, 52, 53, 54, 55,
    56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79,
    82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92,
];

/// What a new mission is made for.
#[derive(Debug, Clone)]
pub struct NewMission<'a> {
    /// The mission's title in DCS.
    pub name: &'a str,
    /// DCS's id of the map.
    pub theatre: &'a str,
    /// Ids of the map's airfields. Each gets its warehouse, as in a mission
    /// of the DCS editor: without them, aircraft on parking do not spawn.
    pub airfields: &'a [i64],
    /// All country ids of DCS; those it has beyond the ones known here
    /// become neutral.
    pub countries: &'a [i64],
    /// Bullseyes of blue and red, x north and y east.
    pub bullseye: [[f64; 2]; 2],
}

/// The repository files of a new mission: no groups, a summer morning, all
/// airfields neutral with unlimited stock.
pub fn new_mission(new: &NewMission) -> Result<RepoFiles> {
    let ids = |ids: &mut dyn Iterator<Item = i64>| {
        Value::Table(Table::from_sequence(
            ids.collect::<BTreeSet<_>>()
                .into_iter()
                .map(Value::Int)
                .collect::<Vec<_>>(),
        ))
    };
    let more = new
        .countries
        .iter()
        .filter(|id| !BLUE.contains(id) && !RED.contains(id));
    let [blue, red] = new.bullseye;
    let mission = format!(
        r#"mission = {{
    coalition = {{
        blue = {{ bullseye = {{ x = {}, y = {} }}, country = {{}}, name = "blue", nav_points = {{}} }},
        neutrals = {{ bullseye = {{ x = 0, y = 0 }}, country = {{}}, name = "neutrals", nav_points = {{}} }},
        red = {{ bullseye = {{ x = {}, y = {} }}, country = {{}}, name = "red", nav_points = {{}} }},
    }},
    coalitions = {{ blue = {}, neutrals = {}, red = {} }},
    theatre = {},
{MISSION}
}}"#,
        blue[0],
        blue[1],
        red[0],
        red[1],
        dcs_lua::write_value(&ids(&mut BLUE.iter().copied())),
        dcs_lua::write_value(&ids(&mut NEUTRALS.iter().chain(more).copied())),
        dcs_lua::write_value(&ids(&mut RED.iter().copied())),
        dcs_lua::write_value(&Value::Str(new.theatre.to_owned())),
    );
    let mission =
        dcs_lua::parse_chunk(&mission).map_err(|e| invalid(format!("new mission: {e}")))?;

    // Sparse, as an import stores it: only what differs from the default.
    let mut airports = Table::new();
    for &id in new.airfields {
        let mut record = Table::new();
        record.insert("coalition", Value::Str("NEUTRAL".to_owned()));
        airports.insert(id, Value::Table(record));
    }
    let mut warehouses = Table::new();
    warehouses.insert("airports", Value::Table(airports));
    warehouses.insert("warehouses", Value::Table(Table::new()));

    let mut dictionary = Table::new();
    for (key, text) in [
        ("DictKey_descriptionText_1", ""),
        ("DictKey_descriptionRedTask_2", ""),
        ("DictKey_descriptionBlueTask_3", ""),
        ("DictKey_descriptionNeutralsTask_4", ""),
        ("DictKey_sortie_5", new.name),
    ] {
        dictionary.insert(key, Value::Str(text.to_owned()));
    }

    let mut repo = RepoFiles::default();
    repo.insert(
        MANIFEST,
        dcs_lua::write_chunk_repo([("format", &Value::Int(FORMAT_VERSION))]),
    );
    repo.insert("files/theatre", new.theatre);
    repo.insert(
        "data/mission.lua",
        dcs_lua::write_chunk_repo(mission.iter().map(|(n, v)| (n.as_str(), v))),
    );
    for (path, name, table) in [
        ("data/warehouses.lua", "warehouses", warehouses),
        ("data/l10n/DEFAULT/dictionary.lua", "dictionary", dictionary),
        (
            "data/l10n/DEFAULT/mapResource.lua",
            "mapResource",
            Table::new(),
        ),
    ] {
        repo.insert(
            path,
            dcs_lua::write_chunk_repo([(name, &Value::Table(table))]),
        );
    }
    Ok(repo)
}

/// The rest of the mission table of a new mission.
const MISSION: &str = r#"
    date = { Day = 21, Month = 6, Year = 2016 },
    start_time = 28800,
    descriptionText = "DictKey_descriptionText_1",
    descriptionRedTask = "DictKey_descriptionRedTask_2",
    descriptionBlueTask = "DictKey_descriptionBlueTask_3",
    descriptionNeutralsTask = "DictKey_descriptionNeutralsTask_4",
    sortie = "DictKey_sortie_5",
    maxDictId = 5,
    failures = {},
    forcedOptions = {},
    goals = {},
    groundControl = {
        isPilotControlVehicles = false,
        passwords = { artillery_commander = {}, forward_observer = {}, instructor = {}, observer = {} },
        roles = {
            artillery_commander = { blue = 0, neutrals = 0, red = 0 },
            forward_observer = { blue = 0, neutrals = 0, red = 0 },
            instructor = { blue = 0, neutrals = 0, red = 0 },
            observer = { blue = 0, neutrals = 0, red = 0 },
        },
    },
    pictureFileNameB = {},
    pictureFileNameN = {},
    pictureFileNameR = {},
    pictureFileNameServer = {},
    requiredModules = {},
    result = {
        blue = { actions = {}, conditions = {}, func = {} },
        offline = { actions = {}, conditions = {}, func = {} },
        red = { actions = {}, conditions = {}, func = {} },
        total = 0,
    },
    trig = {
        actions = {}, conditions = {}, custom = {}, customStartup = {},
        events = {}, flag = {}, func = {}, funcStartup = {},
    },
    triggers = { zones = {} },
    trigrules = {},
    version = 23,
    weather = {
        atmosphere_type = 0,
        clouds = { base = 2500, density = 0, iprecptns = 0, preset = "Preset2", thickness = 200 },
        cyclones = {},
        dust_density = 0,
        enable_dust = false,
        enable_fog = false,
        fog = { thickness = 0, visibility = 0 },
        groundTurbulence = 0,
        halo = { preset = "auto" },
        modifiedTime = false,
        name = "Winter, clean sky",
        qnh = 760,
        season = { temperature = 20 },
        type_weather = 0,
        visibility = { distance = 80000 },
        wind = {
            at2000 = { dir = 0, speed = 0 },
            at8000 = { dir = 0, speed = 0 },
            atGround = { dir = 0, speed = 0 },
        },
    },
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalState, build, import};

    #[test]
    fn builds_and_imports_unchanged() {
        let new = NewMission {
            name: "Red \"Flag\"",
            theatre: "Syria",
            airfields: &[1, 2, 7],
            countries: &[2, 0, 5, 200],
            bullseye: [[1.5, -2.0], [3.0, 4.0]],
        };
        let repo = new_mission(&new).unwrap();
        assert_eq!(repo.theatre(), Some("Syria"));
        let miz = build(&repo, &LocalState::default()).unwrap().miz;
        assert_eq!(miz.theatre(), Some("Syria"));
        // The warehouses are whole in the .miz.
        assert!(miz.text("warehouses").unwrap().contains("unlimitedFuel"));
        let (back, _) = import(&miz, None).unwrap();
        assert_eq!(back, repo);
        let mission = repo.text("data/mission.lua").unwrap();
        let neutral = &mission[mission.find("neutrals = {\n            7,").unwrap()..];
        assert!(neutral.contains("200,"), "a country not known here");
        assert!(crate::groups(&repo).unwrap().is_empty());
    }
}

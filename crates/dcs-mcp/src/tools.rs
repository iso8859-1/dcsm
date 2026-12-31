//! The MCP tools: the dcsm editor's operations, shaped for a language model
//! (groups by name, absolute positions, parking chosen for it, trigger
//! fields filled with defaults).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{drawings, zones};
use api::roads::{self, RoadFilter};
use dcs_api::{self as api, AirbaseView, AppState, GroupView, SizeView, StandView, doc};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

pub type R = Result<Value, String>;

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    params: Vec<Param>,
    /// Changes nothing.
    pub read_only: bool,
    /// Changes the open mission.
    pub edits: bool,
    pub run: Run,
}

type Run = Box<dyn Fn(&Arc<AppState>, &Args) -> R + Send + Sync>;

#[derive(Clone)]
struct Param {
    name: &'static str,
    schema: Value,
    required: bool,
}

impl Tool {
    /// The tool as `tools/list` gives it.
    pub fn describe(&self) -> Value {
        let props: Map<String, Value> = self
            .params
            .iter()
            .map(|p| (p.name.to_owned(), p.schema.clone()))
            .collect();
        let required: Vec<&str> = self
            .params
            .iter()
            .filter(|p| p.required)
            .map(|p| p.name)
            .collect();
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": { "type": "object", "properties": props, "required": required },
            "annotations": {
                "readOnlyHint": self.read_only,
                "destructiveHint": false,
                "openWorldHint": false
            }
        })
    }
}

fn tool(
    name: &'static str,
    description: &'static str,
    params: Vec<Param>,
    run: fn(&AppState, &Args) -> R,
) -> Tool {
    Tool {
        name,
        description,
        params,
        read_only: false,
        edits: true,
        run: Box::new(move |st, a| run(st, a)),
    }
}

fn read(
    name: &'static str,
    description: &'static str,
    params: Vec<Param>,
    run: fn(&AppState, &Args) -> R,
) -> Tool {
    Tool {
        read_only: true,
        edits: false,
        ..tool(name, description, params, run)
    }
}

fn param(name: &'static str, kind: &str, description: &str) -> Param {
    Param {
        name,
        schema: json!({ "type": kind, "description": description }),
        required: true,
    }
}
fn s(name: &'static str, d: &str) -> Param {
    param(name, "string", d)
}
fn n(name: &'static str, d: &str) -> Param {
    param(name, "number", d)
}
fn i(name: &'static str, d: &str) -> Param {
    param(name, "integer", d)
}
fn b(name: &'static str, d: &str) -> Param {
    param(name, "boolean", d)
}
fn one_of(name: &'static str, values: &[&str], d: &str) -> Param {
    Param {
        name,
        schema: json!({ "type": "string", "enum": values, "description": d }),
        required: true,
    }
}
fn raw(name: &'static str, schema: Value) -> Param {
    Param {
        name,
        schema,
        required: true,
    }
}
fn opt(mut p: Param) -> Param {
    p.required = false;
    p
}

fn group_param() -> Param {
    s("group", "Group name or repository file")
}

/// `east`/`north` or `lat`/`lon`.
fn position(what: &str) -> Vec<Param> {
    vec![
        opt(n("east", &format!("{what}: map metres east (with north)"))),
        opt(n("north", &format!("{what}: map metres north (with east)"))),
        opt(n(
            "lat",
            &format!("{what}: latitude, degrees (instead of east/north)"),
        )),
        opt(n("lon", &format!("{what}: longitude, degrees (with lat)"))),
    ]
}

fn point_param(name: &'static str, d: &str) -> Param {
    Param {
        name,
        schema: json!({
            "type": "object",
            "description": format!("{d}: {{east, north}} or {{lat, lon}}"),
            "properties": {
                "east": { "type": "number" }, "north": { "type": "number" },
                "lat": { "type": "number" }, "lon": { "type": "number" }
            }
        }),
        required: true,
    }
}

fn road_kind() -> Param {
    opt(one_of(
        "kind",
        &["any", "main", "railway"],
        "any: all roads (default); main: without tracks and ramps",
    ))
}

fn movement() -> Param {
    opt(one_of(
        "action",
        doc::GROUND_ACTIONS,
        "Ground units: how they move. On Road puts the waypoint on the nearest road; they follow \
         roads where both ends of a leg are On Road, so set it at waypoint 0 too (that also lines \
         the vehicles up on the road)",
    ))
}

fn waypoint_type() -> Param {
    opt(one_of(
        "type",
        WAYPOINT_TYPES,
        "Aircraft: turning_point; fly_over: passes exactly over it; landing: at `airbase` (the \
         last waypoint only; position, altitude and speed come from the airfield)",
    ))
}

const WAYPOINT_TYPES: &[&str] = &["turning_point", "fly_over", "landing"];
const SIDES: &[&str] = &["blue", "red", "neutrals"];
const CATEGORIES: &[&str] = &["plane", "helicopter", "vehicle", "ship"];
const STARTS: &[&str] = &[
    "parking",
    "parking_hot",
    "runway",
    "ground",
    "ground_hot",
    "air",
];

pub fn all() -> Vec<Tool> {
    vec![
        // The mission.
        tool(
            "open_mission",
            "Opens a mission: a dcsm repository folder or a .miz file, in place of the mission \
             open so far (refused if that has unsaved edits, unless discard). Returns the summary.",
            vec![
                s("path", "Absolute path of the repository folder or .miz"),
                opt(b("discard", "Drop unsaved edits of the mission open now")),
            ],
            open_mission,
        ),
        tool(
            "new_mission",
            "Makes an empty mission as a git repository in the new folder `name` in `folder` \
             (nothing is committed) and opens it, in place of the mission open so far (refused \
             if that has unsaved edits, unless discard). Then add groups, and save.",
            new_mission_params(),
            new_mission,
        ),
        read(
            "mission_summary",
            "The open mission: map, edit state and its groups (name, file, side, country, \
             category, unit types, position of the first unit, start). Filters narrow the list.",
            vec![
                opt(one_of("side", SIDES, "Only this side")),
                opt(s("country", "Only this country")),
                opt(one_of(
                    "category",
                    &["plane", "helicopter", "vehicle", "ship", "static"],
                    "Only this category",
                )),
                opt(s(
                    "search",
                    "Only groups whose name or unit types contain this",
                )),
            ],
            mission_summary,
        ),
        read(
            "get_group",
            "A group in full: units (type, position, heading, skill, parking), route (waypoints \
             with type, altitude, speed, orbit, options such as ROE), loadouts, radio, start, flags.",
            vec![group_param()],
            get_group,
        ),
        read(
            "list_countries",
            "Countries per side: those the mission lists (used) and the others a new group can \
             use (they are added to the mission then).",
            vec![],
            list_countries,
        ),
        read(
            "unit_types",
            "Unit types a country fields in a category: DCS type name, display name, ground unit \
             class (Armor, Air Defence, ...).",
            vec![
                s("country", "Country, e.g. USA, Russia"),
                one_of("category", CATEGORIES, "Category"),
                opt(s(
                    "search",
                    "Only types whose name contains this, e.g. Patriot, T-72, F-16",
                )),
            ],
            unit_types,
        ),
        read(
            "airbases",
            "Airfields, helipads and ships with parking on the mission's map: id, name, position, \
             height, runways.",
            vec![opt(s("search", "Only those whose name contains this"))],
            airbases,
        ),
        read(
            "airbase",
            "One airbase: runways and parking stands (name, position, size, free or taken by which \
             group; with `type` whether that aircraft fits).",
            vec![
                s("airbase", "Airbase id or name"),
                opt(s("type", "Aircraft type to check the stands for")),
            ],
            airbase,
        ),
        read(
            "terrain_height",
            "Ground height (metres) and surface (land, water, ...) at a point.",
            position("The point"),
            terrain_height,
        ),
        read(
            "nearest_road",
            "The nearest point on a road or railway: position, distance, whether it is a road or a \
             track (farm tracks, ramps), and the road's direction there (it runs both ways).",
            [position("The point"), vec![road_kind()]].concat(),
            nearest_road,
        ),
        read(
            "roads_near",
            "The roads (or railways) around a point as lines of [east, north], longest first, and \
             with kind `any` their crossings, nearest first.",
            [
                position("The middle"),
                vec![
                    n(
                        "radius",
                        "Metres, up to 20000; start small, towns have many roads",
                    ),
                    road_kind(),
                ],
            ]
            .concat(),
            roads_near,
        ),
        read(
            "road_route",
            "The shortest way by road between two points: length, path as [east, north], and where \
             it joins the roads at both ends (at most 5 km away). Prefers roads to tracks. For \
             planning (distances, ambushes, checkpoints): DCS finds its own way between waypoints \
             with action On Road, which may differ.",
            vec![point_param("from", "Start"), point_param("to", "End")],
            road_route,
        ),
        read(
            "map_status",
            "The maps and whether their data (heights, roads, forests, buildings, airfields with \
             parking) is read from the user's DCS install: current, unread, changed (by a DCS \
             update), old_reader (dcsm reads more now), partial, \
             not_installed, no_dcs. Also how far read_map is.",
            vec![opt(s("dcs", "The DCS folder, if dcsm does not find it"))],
            map_status,
        ),
        Tool {
            edits: false,
            run: Box::new(read_map),
            ..tool(
                "read_map",
                "Reads a map's terrain data from the user's DCS install, without running DCS: \
                 about a minute of heavy work. Goes on in the background if it takes longer than \
                 this call: map_status then tells when it is done. Does nothing for a map that is \
                 current, unless `again`. Changes neither DCS nor the mission.",
                vec![
                    s(
                        "map",
                        "DCS id of the map: Caucasus, Syria, ... (see map_status)",
                    ),
                    opt(b("again", "Read it even if it is current")),
                    opt(s("dcs", "The DCS folder, if dcsm does not find it")),
                ],
                map_status,
            )
        },
        read(
            "convert_coordinates",
            "Converts a point between map metres (east/north) and latitude/longitude.",
            position("The point"),
            convert_coordinates,
        ),
        // Groups and units.
        tool(
            "new_group",
            "Creates a group of `count` units of one type. Aircraft start in the air at the \
             position (2000 m, helicopters 500 m) or, with `airbase`, parked there (on `stand`, \
             or the first free stands that fit; cold unless `start` says otherwise). Ground units \
             and ships stand at the position. Returns the new group.",
            [
                vec![
                    one_of("side", SIDES, "Side"),
                    s("country", "Country (see list_countries)"),
                    s("type", "DCS unit type (see unit_types)"),
                    opt(i("count", "Number of units, default 1")),
                    opt(s("name", "Group name (default: one dcsm chooses)")),
                ],
                position("Where (not needed with airbase)"),
                vec![
                    opt(s("airbase", "Aircraft: airbase id or name to park at")),
                    opt(s("stand", "Aircraft: stand name for the first unit")),
                    opt(one_of("start", STARTS, "Aircraft: how the group starts")),
                    opt(n("heading", "Degrees, for all units")),
                    opt(s(
                        "skill",
                        "Average, Good, High, Excellent, Random; aircraft also Client, Player",
                    )),
                ],
            ]
            .concat(),
            new_group,
        ),
        tool(
            "move_group",
            "Moves a group so that its first unit is at the position; the route moves along \
             (with whole_route false only the start).",
            [
                vec![group_param()],
                position("New position of the first unit"),
                vec![opt(b(
                    "whole_route",
                    "Move all waypoints too (default true)",
                ))],
            ]
            .concat(),
            move_group,
        ),
        tool(
            "duplicate_group",
            "Copies a group (new names, ids and flight numbers) so that the copy's first unit is \
             at the position, route moved along. Parked groups: copy them elsewhere in the air or \
             use new_group with airbase.",
            [
                vec![group_param()],
                position("Position of the copy's first unit"),
            ]
            .concat(),
            duplicate_group,
        ),
        tool(
            "delete_group",
            "Deletes a group.",
            vec![group_param()],
            delete_group,
        ),
        tool(
            "set_group",
            "Changes group properties; unset ones stay.",
            vec![
                group_param(),
                opt(s("name", "New name (unique)")),
                opt(b("hidden", "Hidden on the map")),
                opt(b(
                    "late_activation",
                    "Late activation (a trigger activates it)",
                )),
                opt(b(
                    "uncontrolled",
                    "Aircraft: uncontrolled (parked until a trigger starts it)",
                )),
                opt(n("frequency", "Aircraft: radio MHz")),
                opt(i("modulation", "Aircraft: 0 AM, 1 FM")),
                opt(s(
                    "task",
                    "Aircraft: main task, e.g. CAP, CAS, Ground Attack, Runway Attack (those of \
                     the type: attack_options). Replaces DCS's automatic tasks; setting the same \
                     again adds a missing one (`task_incomplete` in get_group)",
                )),
            ],
            set_group,
        ),
        tool(
            "set_unit",
            "Changes a unit; unset properties stay.",
            vec![
                group_param(),
                i("unit", "Unit index, from 0"),
                opt(s("name", "New unit name (unique)")),
                opt(s(
                    "skill",
                    "Average, Good, High, Excellent, Random; aircraft also Client, Player",
                )),
                opt(n("heading", "Degrees clockwise from north")),
                opt(s(
                    "type",
                    "New DCS type (ground units and ships; aircraft: the whole flight's type)",
                )),
            ],
            set_unit,
        ),
        tool(
            "add_unit",
            "Adds a unit to a group, like its last unit (beside it, or on the next free stand for \
             a parked flight). Ground groups and ships may give another type.",
            vec![group_param(), opt(s("type", "DCS type of the new unit"))],
            add_unit,
        ),
        tool(
            "move_unit",
            "Moves one unit; the group's route stays.",
            [
                vec![group_param(), i("unit", "Unit index, from 0")],
                position("New position"),
            ]
            .concat(),
            move_unit,
        ),
        tool(
            "remove_unit",
            "Removes a unit from a group (not the last one: delete the group).",
            vec![group_param(), i("unit", "Unit index, from 0")],
            remove_unit,
        ),
        // Routes.
        tool(
            "add_waypoint",
            "Inserts a waypoint at `index` (1 to the number of waypoints: that is the end); \
             altitude and speed come from the waypoint before unless given.",
            [
                vec![
                    group_param(),
                    i("index", "Index of the new waypoint, from 1"),
                ],
                position("Where"),
                vec![
                    opt(n("alt", "Altitude, metres")),
                    opt(one_of(
                        "alt_type",
                        &["BARO", "RADIO"],
                        "Altitude above sea level or ground",
                    )),
                    opt(n("speed", "Metres per second")),
                    opt(s("name", "Waypoint name")),
                    movement(),
                    waypoint_type(),
                    opt(s("airbase", "Landing: airfield name or id; default the nearest")),
                ],
            ]
            .concat(),
            add_waypoint,
        ),
        tool(
            "set_waypoint",
            "Changes a waypoint: position, altitude, speed, name, movement, type. Waypoint 0 at an airfield cannot \
             move (use set_start).",
            [
                vec![group_param(), i("index", "Waypoint index, from 0")],
                position("New position (optional)"),
                vec![
                    opt(n("alt", "Altitude, metres")),
                    opt(one_of(
                        "alt_type",
                        &["BARO", "RADIO"],
                        "Altitude above sea level or ground",
                    )),
                    opt(n("speed", "Metres per second")),
                    opt(s("name", "Waypoint name; empty removes it")),
                    movement(),
                    waypoint_type(),
                    opt(s("airbase", "Landing: airfield name or id; default the nearest")),
                ],
            ]
            .concat(),
            set_waypoint,
        ),
        tool(
            "line_up_on_road",
            "Puts a ground group in a column on the nearest road: the first vehicle there, the \
             others behind it along the road, facing the way to waypoint 1. set_waypoint does it \
             when waypoint 0 becomes On Road; use this after adding units or changing waypoint 1.",
            [
                vec![
                    group_param(),
                    opt(n("spacing", "Metres between vehicles, 20 unless given")),
                ],
                position("Where the first goes (where it is now unless given)"),
            ]
            .concat(),
            line_up_on_road,
        ),
        tool(
            "delete_waypoint",
            "Deletes a waypoint (not waypoint 0).",
            vec![group_param(), i("index", "Waypoint index, from 1")],
            delete_waypoint,
        ),
        read(
            "waypoint_options",
            "The options a group of a category can have at a waypoint (ROE, reaction to threat, \
             alarm state, formation, ...): key, values, default.",
            vec![one_of("category", CATEGORIES, "Group category")],
            waypoint_options,
        ),
        tool(
            "set_waypoint_option",
            "Sets an option (ROE, ALARM_STATE, ...) from a waypoint on, or removes it there. Keys \
             and values: waypoint_options; the options set now: get_group.",
            vec![
                group_param(),
                i("index", "Waypoint index, from 0"),
                s("option", "Option key, e.g. ROE"),
                opt(raw(
                    "value",
                    json!({ "type": ["number", "boolean", "string"],
                        "description": "The value, as waypoint_options lists it" }),
                )),
                opt(b("remove", "Remove the option instead of setting it")),
                opt(i(
                    "entry",
                    "Which entry (from get_group), if the option is there more than once",
                )),
            ],
            set_waypoint_option,
        ),
        tool(
            "set_orbit",
            "Lets an aircraft group orbit at a waypoint (tankers, AWACS, CAP), changes that orbit \
             (unset properties stay) or removes it. Without a duration it stays there.",
            vec![
                group_param(),
                i("index", "Waypoint index, from 0"),
                opt(one_of(
                    "pattern",
                    &["Circle", "Race-Track", "Anchored"],
                    "Circle (default); Race-Track: to the next waypoint and back; Anchored: with \
                     its own bearing and size",
                )),
                opt(n(
                    "altitude",
                    "Metres above sea level; default: the waypoint's",
                )),
                opt(n("speed", "Metres per second; default: the waypoint's")),
                opt(n(
                    "duration",
                    "Seconds until the group flies on; 0: no limit",
                )),
                opt(n("hot_leg", "Anchored: bearing of the hot leg, degrees")),
                opt(n("leg_length", "Anchored: metres, up to 148000")),
                opt(n("width", "Anchored: metres, 9250 to 92500")),
                opt(b("clockwise", "Anchored: turn right")),
                opt(b("remove", "Remove the orbit")),
            ],
            set_orbit,
        ),
        read(
            "attack_options",
            "What a group can attack with: the kinds of attack its main task allows (`needs`: the \
             main tasks for the others), the main tasks of its aircraft type, the weapons per kind \
             of target and the target classes for zones. The attacks set now: get_group \
             (`route[].attacks`).",
            vec![group_param()],
            |st, a| to_value(&api::attack_options(st, group_file(st, a)?)?),
        ),
        tool(
            "set_attack",
            "Gives a group an attack at a waypoint, changes one (with `entry`; unset properties \
             stay) or removes it. DCS allows each kind only with certain main tasks of aircraft \
             (attack_options; change it with set_group `task`). The aircraft also need fitting \
             weapons (set_loadout). It starts when the group reaches the waypoint, so put it on \
             one some way before the target; the attack comes before an orbit there.",
            [
                vec![
                    group_param(),
                    i("index", "Waypoint index, from 0"),
                    opt(i(
                        "entry",
                        "Change or remove this attack (`entry` in get_group); without it one is added",
                    )),
                    opt(one_of(
                        "kind",
                        &[
                            "bombing",
                            "bombing_runway",
                            "attack_group",
                            "attack_unit",
                            "engage_in_zone",
                            "fire_at_point",
                        ],
                        "bombing: a point; engage_in_zone: whatever is found there; \
                         fire_at_point: artillery and ships",
                    )),
                ],
                position("Bombing, zone, artillery: the target"),
                vec![
                    opt(n(
                        "radius",
                        "Zone: metres (default 5000); artillery: spread, 0 to 1000",
                    )),
                    opt(s("airbase", "bombing_runway: airfield name or id")),
                    opt(s("target_group", "attack_group: name or id of the enemy group")),
                    opt(s(
                        "target_unit",
                        "attack_unit: name or id of the enemy unit or static object",
                    )),
                    opt(s(
                        "weapon",
                        "auto (default: DCS chooses) or a key from attack_options, e.g. iron_bombs",
                    )),
                    opt(one_of(
                        "expend",
                        &["Auto", "One", "Two", "Four", "Quarter", "Half", "All"],
                        "Released per pass; needs a weapon other than auto",
                    )),
                    opt(i("passes", "Attack passes at most; 0: no limit (default)")),
                    opt(b(
                        "group_attack",
                        "All aircraft attack the same target (default: only for runways)",
                    )),
                    opt(n(
                        "direction",
                        "DCS's \"direction from\", degrees; -1: any (default)",
                    )),
                    opt(n(
                        "altitude",
                        "Planes: attack altitude, metres above sea level; -1: any (default)",
                    )),
                    opt(b("dive", "bombing: dive attack")),
                    opt(raw(
                        "targets",
                        json!({ "type": "array", "items": { "type": "string" },
                                "description": "engage_in_zone: target classes from attack_options" }),
                    )),
                    opt(i("rounds", "Artillery: number of rounds; 0: no limit (default)")),
                    opt(b("remove", "Remove the attack at `entry`")),
                ],
            ]
            .concat(),
            set_attack,
        ),
        read(
            "loadout_options",
            "What an aircraft type can carry: ready-made loadouts (`presets`), and per pylon the \
             weapons, pods and tanks it takes, with names and weights in kg; also fuel, chaff and \
             flare limits. The loadout set now: get_group.",
            vec![
                s("type", "DCS aircraft type, e.g. F-16C_50"),
                opt(i("pylon", "Only this pylon")),
                opt(s(
                    "search",
                    "Only weapons whose name contains this, e.g. AIM-120",
                )),
            ],
            loadout_options,
        ),
        tool(
            "set_loadout",
            "Changes fuel, countermeasures and weapons of one aircraft or the whole flight; unset \
             properties stay. Weapons are given by id or exact name (loadout_options).",
            vec![
                group_param(),
                opt(i("unit", "Unit index, from 0; default: the whole flight")),
                opt(s(
                    "preset",
                    "A ready-made loadout by name: replaces all pylons",
                )),
                opt(b("clear", "Empty all pylons first")),
                opt(raw(
                    "pylons",
                    json!({ "type": "object",
                        "additionalProperties": { "type": ["string", "null"] },
                        "description": "Pylon number to weapon id or name, or null for nothing, \
                                        e.g. {\"1\": \"{40EF17B7-F508-45de-8566-6FFECC0C1AB8}\"}" }),
                )),
                opt(n("fuel", "Internal fuel, kg")),
                opt(i("chaff", "Chaff; may leave less room for flares")),
                opt(i("flare", "Flares; may leave less room for chaff")),
                opt(i("gun", "Gun ammunition, percent")),
                opt(i(
                    "ammo_type",
                    "Kind of gun ammunition, from 1 (loadout_options)",
                )),
            ],
            set_loadout,
        ),
        read(
            "radio_channels",
            "The radios of a player's aircraft (skill Player or Client) with their limits and all \
             channel presets: names, MHz, modulation (0 AM, 1 FM). Many aircraft can only be tuned \
             to these channels in the cockpit. `connect` channels go with the group's frequency.",
            vec![
                group_param(),
                opt(i("unit", "Unit index, from 0 (default)")),
            ],
            |st, a| {
                let unit = a.has("unit").then(|| a.usize("unit")).transpose()?;
                to_value(api::radio_channels(st, group_file(st, a)?, unit.unwrap_or(0))?)
            },
        ),
        tool(
            "set_radio_channels",
            "Changes channel presets of the radios of one player's aircraft, or of all in the group \
             of the same type. Channels not given stay (radio_channels lists them).",
            vec![
                group_param(),
                opt(i("unit", "Unit index, from 0; default: all player aircraft of the first one's type")),
                opt(raw(
                    "channels",
                    json!({ "type": "array", "items": { "type": "object",
                        "properties": {
                            "radio": { "type": "integer", "description": "Index in `radios`, from 0" },
                            "channel": { "type": "integer", "description":
                                "Index in the radio's `channels`, from 0: channel 1 is mostly index 0, see its name" },
                            "frequency": { "type": "number", "description": "MHz" },
                            "modulation": { "type": "integer", "description": "0 AM, 1 FM, where `choice` allows it" },
                            "name": { "type": "string", "description": "Only where `editable_name`" } },
                        "required": ["radio", "channel"] } }),
                )),
                opt(b("reset", "First back to the aircraft's defaults")),
            ],
            |st, a| {
                let file = group_file(st, a)?;
                let units = a.has("unit").then(|| a.usize("unit")).transpose()?;
                let change = api::radio::RadioChange {
                    copy_from: None,
                    reset: a.opt_bool("reset")?.unwrap_or(false),
                    channels: match a.has("channels") {
                        true => a.parse("channels")?,
                        false => Vec::new(),
                    },
                };
                if !change.reset && change.channels.is_empty() {
                    return Err("give channels to change, or reset".to_owned());
                }
                edited(api::set_radio(st, file, units.into_iter().collect(), change)?)
            },
        ),
        tool(
            "set_start",
            "How an aircraft group starts: parked cold or hot, on the runway, helicopters on the \
             ground cold or hot, or in the air. With `airbase` it starts there: on its runway, or \
             on parking (optionally from `stand` on).",
            vec![
                group_param(),
                one_of("start", STARTS, "Start"),
                opt(s("airbase", "Airbase id or name to start at")),
                opt(s("stand", "Stand name for the first unit")),
            ],
            set_start,
        ),
        // Templates.
        read(
            "list_templates",
            "Templates: saved groups to place again, in the mission's repository and in the \
             personal library.",
            vec![],
            list_templates,
        ),
        tool(
            "save_template",
            "Saves a group, with the same side's groups within `radius` metres of its first unit, \
             as a template.",
            vec![
                group_param(),
                s("name", "Template name"),
                opt(s("description", "What it is")),
                opt(n(
                    "radius",
                    "Also take groups this close, metres (default 0)",
                )),
                opt(one_of(
                    "to",
                    &["repo", "library"],
                    "Repository (default) or personal library",
                )),
                opt(b("replace", "Replace a template of that name")),
            ],
            save_template,
        ),
        tool(
            "place_template",
            "Places a template: its first unit at the position, turned clockwise by `turn` \
             degrees around it, for a side and country (default: the template's). New names and \
             ids; aircraft start in the air.",
            [
                vec![
                    s("template", "Template name or path"),
                    opt(one_of(
                        "source",
                        &["repo", "library"],
                        "Where the template is, if the name is in both",
                    )),
                    opt(one_of("side", SIDES, "Side")),
                    opt(s("country", "Country")),
                    opt(n("turn", "Degrees clockwise (default 0)")),
                ],
                position("Where its first unit goes"),
            ]
            .concat(),
            place_template,
        ),
        // Settings.
        read(
            "get_settings",
            "Mission settings as stored: date, start_time (seconds after midnight), weather \
             (DCS units: m/s, mmHg, metres), forced_options, bullseye per side (x north, y east), \
             texts (sortie, descriptionText, descriptionBlueTask, descriptionRedTask, \
             descriptionNeutralsTask), coalitions, ground_control (multiplayer places without an \
             aircraft: artillery_commander = tactical commander, instructor = game master, \
             forward_observer, observer; per side).",
            vec![],
            get_settings,
        ),
        tool(
            "set_settings",
            "Changes mission settings as one undoable edit: each change sets a value by its path \
             from the mission table (e.g. [\"weather\",\"wind\",\"atGround\",\"speed\"], \
             [\"start_time\"], [\"date\",\"Month\"], places for commanders: \
             [\"groundControl\",\"roles\",\"artillery_commander\",\"blue\"] 0 to 100, \
             [\"groundControl\",\"isPilotControlVehicles\"] true or false); null removes it. Texts by field name.",
            vec![
                opt(raw(
                    "changes",
                    json!({
                        "type": "array",
                        "description": "Values to set",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "array", "items": { "type": "string" } },
                                "value": { "description": "JSON value; null removes it" }
                            },
                            "required": ["path", "value"]
                        }
                    }),
                )),
                opt(raw(
                    "texts",
                    json!({
                        "type": "object",
                        "description": "Briefing texts by field: sortie, descriptionText, descriptionBlueTask, descriptionRedTask, descriptionNeutralsTask",
                        "additionalProperties": { "type": "string" }
                    }),
                )),
                opt(s("label", "Undo label")),
            ],
            set_settings,
        ),
        // Drawings.
        read(
            "list_drawings",
            "The drawings on the mission's map (lines, shapes, texts, icons) by layer, the lowest \
             first. With `name`, one drawing with all its fields and corners.",
            vec![
                opt(s("name", "One drawing in full")),
                opt(one_of("layer", drawings::LAYERS, "Only this layer")),
                opt(s("search", "Only those whose name or text contains this")),
            ],
            drawings::list,
        ),
        tool(
            "add_drawings",
            "Draws on the mission's map: lines, polygons, circles, ovals, rectangles, arrows, \
             texts and icons, all in one edit. Players see the Common layer, and their own side's \
             (Red, Blue, Neutral), on the F10 map; Author is for the mission's makers only.",
            vec![raw(
                "drawings",
                json!({
                    "type": "array",
                    "description": "The new drawings, later ones on top",
                    "items": {
                        "type": "object",
                        "properties": drawings::new_fields(),
                        "required": ["kind"]
                    }
                }),
            )],
            drawings::add,
        ),
        tool(
            "update_drawing",
            "Changes a drawing: only the fields given. A new position moves it; `points` \
             replaces all corners; `layer` moves it to the top of that layer.",
            {
                let mut p = vec![
                    s("drawing", "Its name now"),
                    opt(one_of(
                        "from_layer",
                        drawings::LAYERS,
                        "Its layer now, if several have a drawing of that name",
                    )),
                    opt(one_of("layer", drawings::LAYERS, "Move it to this layer")),
                ];
                // Names live as long as the program; the tools are made once or twice.
                p.extend(drawings::fields().into_iter().map(|(k, schema)| Param {
                    name: k.leak(),
                    schema,
                    required: false,
                }));
                p
            },
            drawings::update,
        ),
        tool(
            "delete_drawings",
            "Deletes drawings by name.",
            vec![
                raw(
                    "names",
                    json!({ "type": "array", "items": { "type": "string" }, "description": "Their names" }),
                ),
                opt(one_of("layer", drawings::LAYERS, "Only in this layer")),
            ],
            drawings::delete,
        ),
        read(
            "drawing_icons",
            "The icons for drawings of kind icon, from the DCS install: [file, meaning].",
            vec![opt(s("dcs", "The DCS folder, if dcsm does not find it"))],
            drawings::icons,
        ),
        // Trigger zones.
        read(
            "list_zones",
            "The mission's trigger zones (areas triggers and scripts refer to): circles and \
             four-cornered areas, with the triggers that use them. With `name`, one zone, also \
             with the scripts that name it.",
            vec![opt(s("name", "One zone in full"))],
            zones::list,
        ),
        tool(
            "add_zones",
            "Adds trigger zones, all in one edit: a circle (position and radius) or an area with \
             four corners (points). Players do not see zones: use add_drawings for that.",
            vec![raw(
                "zones",
                json!({
                    "type": "array",
                    "description": "The new zones",
                    "items": { "type": "object", "properties": zones::fields() }
                }),
            )],
            zones::add,
        ),
        tool(
            "update_zone",
            "Changes a trigger zone: only the fields given. Triggers keep working after a new \
             name; scripts look for the name.",
            {
                let mut p = vec![s("zone", "Its name now")];
                // Names live as long as the program; the tools are made once or twice.
                p.extend(zones::fields().into_iter().map(|(k, schema)| Param {
                    name: k.leak(),
                    schema,
                    required: false,
                }));
                p
            },
            zones::update,
        ),
        tool(
            "delete_zones",
            "Deletes trigger zones by name; not those a trigger uses.",
            vec![raw(
                "names",
                json!({ "type": "array", "items": { "type": "string" }, "description": "Their names" }),
            )],
            zones::delete,
        ),
        // Triggers.
        read(
            "trigger_catalog",
            "What trigger rules are made of: rule types, events, conditions and actions (as the \
             DCS mission editor offers them). With `name`, one condition or action with its \
             fields (id, type, default, choices, `list` for fields that take a mission object id).",
            vec![
                opt(one_of(
                    "kind",
                    &["types", "events", "conditions", "actions"],
                    "Only this part",
                )),
                opt(s(
                    "name",
                    "A condition or action name, e.g. c_unit_in_zone, a_out_text_delay",
                )),
                opt(s("search", "Only those whose name or label contains this")),
            ],
            trigger_catalog,
        ),
        read(
            "list_triggers",
            "The mission's trigger rules, numbered from 1, with texts in place of dictionary keys. \
             With lists: the ids fields can refer to (groups, units, zones, ...).",
            vec![opt(b("lists", "Also the lists of mission objects"))],
            list_triggers,
        ),
        tool(
            "add_trigger",
            "Adds a trigger rule. A rule: { predicate: triggerOnce | triggerContinious | \
             triggerStart | triggerFront, eventlist: \"\" or an event, comment, rules: \
             [conditions], actions: [actions] }; each condition or action { predicate: <name>, \
             <field id>: value, ... } (missing fields get their defaults; {predicate: \"or\"} \
             between conditions). It is compiled as the DCS editor compiles it.",
            vec![
                raw(
                    "rule",
                    json!({ "type": "object", "description": "The rule" }),
                ),
                opt(i("at", "Position, from 1 (default: last)")),
            ],
            add_trigger,
        ),
        tool(
            "update_trigger",
            "Replaces trigger rule `index` (from 1) with `rule` (see add_trigger).",
            vec![
                i("index", "Rule number, from 1"),
                raw(
                    "rule",
                    json!({ "type": "object", "description": "The new rule" }),
                ),
            ],
            update_trigger,
        ),
        tool(
            "delete_trigger",
            "Deletes trigger rule `index` (from 1).",
            vec![i("index", "Rule number, from 1")],
            delete_trigger,
        ),
        // Scripts.
        read(
            "list_scripts",
            "Script files in the repository's scripts/ folder, the trigger rules that load them, \
             and the scripting frameworks (MOOSE, MIST, ...) and whether they are installed.",
            vec![],
            list_scripts,
        ),
        read(
            "read_script",
            "The text of a script file.",
            vec![s("name", "Path in scripts/, e.g. main.lua")],
            read_script,
        ),
        tool(
            "write_script",
            "Writes a script file in scripts/ (new or replaced). A new file is loaded by the \
             mission only with a trigger rule: use new_script to create one that is.",
            vec![s("name", "Path in scripts/"), s("text", "The Lua code")],
            write_script,
        ),
        tool(
            "new_script",
            "Creates a script file and a mission-start trigger rule that loads it (after the \
             frameworks). Then write_script fills it.",
            vec![s("name", "File name, e.g. main.lua")],
            new_script,
        ),
        tool(
            "add_framework",
            "Downloads a scripting framework's current release from GitHub and adds it (or \
             updates it) with the rule that loads it at mission start.",
            vec![s(
                "key",
                "Framework key from list_scripts, e.g. moose, mist",
            )],
            add_framework,
        ),
        tool(
            "remove_framework",
            "Removes a framework: its files and its rule.",
            vec![s("key", "Framework key")],
            remove_framework,
        ),
        // Edits, files, git.
        tool("undo", "Undoes the last edit.", vec![], undo),
        tool("redo", "Redoes the last undone edit.", vec![], redo),
        tool(
            "save",
            "Writes the edits to the repository. A mission from a .miz needs `to`: a folder, \
             which becomes its repository.",
            vec![opt(s(
                "to",
                "Folder to save to (for a mission from a .miz)",
            ))],
            save,
        ),
        tool(
            "build_miz",
            "Builds a .miz from the saved repository for DCS. external_scripts: scripts run from \
             the repository (needs a de-sanitized MissionScripting.lua; for development).",
            vec![
                s("to", "Path of the .miz"),
                opt(b(
                    "external_scripts",
                    "Scripts load from the repository (default false)",
                )),
            ],
            build_miz,
        ),
        read(
            "git_status",
            "The repository's git state: branch, changes, recent commits.",
            vec![],
            git_status,
        ),
        tool(
            "git_commit",
            "Saves and commits all changes of the repository.",
            vec![s("message", "Commit message")],
            git_commit,
        ),
    ]
}

/// Tool arguments.
pub struct Args<'a>(pub &'a Map<String, Value>);

impl Args<'_> {
    fn get(&self, k: &str) -> Option<&Value> {
        self.0.get(k).filter(|v| !v.is_null())
    }
    pub fn has(&self, k: &str) -> bool {
        self.get(k).is_some()
    }
    pub fn str(&self, k: &str) -> Result<String, String> {
        self.opt_str(k).ok_or_else(|| format!("`{k}` is missing"))
    }
    pub fn opt_str(&self, k: &str) -> Option<String> {
        self.get(k).map(|v| match v {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        })
    }
    fn f64(&self, k: &str) -> Result<f64, String> {
        self.opt_f64(k)?.ok_or_else(|| format!("`{k}` is missing"))
    }
    pub fn opt_f64(&self, k: &str) -> Result<Option<f64>, String> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_f64()),
            Some(Value::String(s)) => s
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| format!("`{k}` is not a number")),
            Some(_) => Err(format!("`{k}` is not a number")),
        }
    }
    fn usize(&self, k: &str) -> Result<usize, String> {
        let v = self.f64(k)?;
        if v < 0.0 || v.fract() != 0.0 {
            return Err(format!("`{k}` must be a whole number from 0"));
        }
        Ok(v as usize)
    }
    fn opt_bool(&self, k: &str) -> Result<Option<bool>, String> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(Value::String(s)) if s == "true" || s == "false" => Ok(Some(s == "true")),
            Some(_) => Err(format!("`{k}` is not true or false")),
        }
    }
    pub fn parse<T: DeserializeOwned>(&self, k: &str) -> Result<T, String> {
        let v = self.get(k).ok_or_else(|| format!("`{k}` is missing"))?;
        // Some clients send objects as JSON text.
        let v = match v {
            Value::String(s) if s.trim_start().starts_with(['{', '[']) => {
                serde_json::from_str(s).map_err(|e| format!("`{k}`: {e}"))?
            }
            v => v.clone(),
        };
        serde_json::from_value(v).map_err(|e| format!("`{k}`: {e}"))
    }
}

fn to_value<T: Serialize>(v: T) -> R {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// A result as text for the model: compact JSON, numbers rounded.
pub fn text(v: Value) -> String {
    fn round(v: &mut Value, key: &str) {
        match v {
            Value::Number(num)
                if !num.is_i64() && !num.is_u64() && key != "lat" && key != "lon" =>
            {
                if let Some(f) = num.as_f64() {
                    let r = if f.abs() >= 1.0 {
                        (f * 100.0).round() / 100.0
                    } else {
                        (f * 1e6).round() / 1e6
                    };
                    *v = if r.fract() == 0.0 && r.abs() < 9e15 {
                        json!(r as i64)
                    } else {
                        json!(r)
                    };
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| round(x, key)),
            Value::Object(o) => o.iter_mut().for_each(|(k, x)| round(x, k)),
            _ => {}
        }
    }
    let mut v = v;
    round(&mut v, "");
    match v {
        Value::String(s) => s,
        v => v.to_string(),
    }
}

// --- Helpers.

fn theatre(st: &AppState) -> Result<String, String> {
    api::with_doc(st, |doc| Ok(doc.theatre.clone()))
}

fn groups(st: &AppState) -> Result<Vec<GroupView>, String> {
    api::with_doc(st, |doc| Ok(doc.groups().map(api::group_view).collect()))
}

/// The file of the group named by `group` (file or name).
fn group_file(st: &AppState, a: &Args) -> Result<String, String> {
    let g = a.str("group")?;
    api::with_doc(st, |doc| {
        if doc.group(&g).is_some() {
            return Ok(g.clone());
        }
        let named: Vec<String> = doc
            .groups()
            .filter(|x| x.group.name == g)
            .map(|x| x.path.clone())
            .collect();
        let named = if named.is_empty() {
            doc.groups()
                .filter(|x| x.group.name.eq_ignore_ascii_case(g.trim()))
                .map(|x| x.path.clone())
                .collect()
        } else {
            named
        };
        match named.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err(format!("no group named {g} (see mission_summary)")),
            many => Err(format!(
                "{} groups are named {g}: give the file ({})",
                many.len(),
                many.join(", ")
            )),
        }
    })
}

fn group(st: &AppState, file: &str) -> Result<GroupView, String> {
    api::with_doc(st, |doc| {
        doc.group(file)
            .map(api::group_view)
            .ok_or_else(|| format!("no group {file}"))
    })
}

/// `(east, north)` from `east`/`north` or `lat`/`lon`, if given.
fn opt_position(st: &AppState, a: &Args) -> Result<Option<(f64, f64)>, String> {
    if let (Some(e), Some(n)) = (a.opt_f64("east")?, a.opt_f64("north")?) {
        return Ok(Some((e, n)));
    }
    if let (Some(lat), Some(lon)) = (a.opt_f64("lat")?, a.opt_f64("lon")?) {
        let t = theatre(st)?;
        let geo = st.geo(&t)?.ok_or_else(|| {
            format!(
                "latitude/longitude cannot be converted on {t} (not exported): give east and north"
            )
        })?;
        let (x, z) = geo
            .xz(lat, lon)
            .ok_or_else(|| format!("{lat}, {lon} is outside the {t} map"))?;
        return Ok(Some((z, x)));
    }
    if a.has("east") || a.has("north") || a.has("lat") || a.has("lon") {
        return Err("give both east and north, or both lat and lon".to_owned());
    }
    Ok(None)
}

pub fn position_of(st: &AppState, a: &Args) -> Result<(f64, f64), String> {
    opt_position(st, a)?
        .ok_or_else(|| "a position is missing: east and north, or lat and lon".to_owned())
}

pub fn lat_lon(st: &AppState, east: f64, north: f64) -> Option<(f64, f64)> {
    let g = st.geo(&theatre(st).ok()?).ok()??;
    g.lat_lon(north, east)
}

/// Rounds degrees to about 1 m.
pub fn deg(x: f64) -> f64 {
    (x * 1e5).round() / 1e5
}

/// An edit's outcome: the changed groups and whether anything is unsaved.
fn edited(r: api::EditResult) -> R {
    let mut v = json!({
        "changed": r.groups.iter().map(|g| &g.file).collect::<Vec<_>>(),
        "unsaved": r.state.dirty,
        "undo": r.state.undo,
    });
    if !r.removed.is_empty() {
        v["removed"] = json!(r.removed);
    }
    if r.groups.len() == 1 {
        v["group"] = to_value(&r.groups[0])?;
    }
    Ok(v)
}

fn terrain(st: &AppState) -> Result<api::TerrainView, String> {
    api::terrain_info(st, theatre(st)?)
}

fn find_airbase<'a>(t: &'a api::TerrainView, name: &str) -> Result<&'a AirbaseView, String> {
    let name = name.trim();
    if let Ok(id) = name.parse::<i64>()
        && let Some(a) = t.airbases.iter().find(|a| a.id == id)
    {
        return Ok(a);
    }
    if let Some(a) = t
        .airbases
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(name))
    {
        return Ok(a);
    }
    let lower = name.to_lowercase();
    let like: Vec<&AirbaseView> = t
        .airbases
        .iter()
        .filter(|a| a.name.to_lowercase().contains(&lower))
        .collect();
    match like.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("no airbase {name} on {} (see airbases)", t.theatre)),
        many => Err(format!(
            "{name} could be {}",
            many.iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

// --- Parking (as the editor's parking.ts).

/// Why an aircraft does not fit a stand.
fn misfit(
    s: &StandView,
    category: &str,
    type_name: &str,
    sizes: &HashMap<String, SizeView>,
) -> Option<String> {
    if category == "helicopter" && !s.helicopters {
        return Some("not for helicopters".to_owned());
    }
    if category != "helicopter" && !s.airplanes {
        return Some("not for aeroplanes".to_owned());
    }
    let size = sizes.get(type_name)?;
    let too = |what: &str, a: Option<f64>, b: f64| {
        (a.is_some_and(|a| b > 0.0 && a > b + 0.01)).then(|| what.to_owned())
    };
    let r: Vec<String> = [
        too("span", size.span, s.width),
        too("length", size.length, s.length),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!r.is_empty()).then(|| format!("too small for {type_name} ({})", r.join(", ")))
}

/// Stands of an airbase taken, by spot number: the group's name and file.
fn taken(groups: &[GroupView], airbase: i64) -> HashMap<i64, (String, String)> {
    groups
        .iter()
        .filter(|g| g.airbase == Some(airbase))
        .flat_map(|g| {
            g.units
                .iter()
                .filter_map(|u| u.parking.map(|p| (p, (g.name.clone(), g.file.clone()))))
        })
        .collect()
}

/// Stands for units of `types`: the first on `first` (or the first stand
/// that works), the others on the nearest free ones that fit. Stands of
/// group `own` count as free.
fn pick_stands<'a>(
    st: &AppState,
    base: &'a AirbaseView,
    category: &str,
    types: &[String],
    first: Option<&str>,
    own: Option<&str>,
    keep: &[i64],
) -> Result<Vec<doc::Stand>, String> {
    let t = terrain(st)?;
    let all = groups(st)?;
    let busy = taken(&all, base.id);
    let free = |s: &StandView| {
        busy.get(&s.index)
            .is_none_or(|(_, f)| Some(f.as_str()) == own)
    };
    if base.parking.is_empty() {
        return Err(format!("no parking stands known at {}", base.name));
    }
    let attempt = |first: &'a StandView| -> Result<Vec<&'a StandView>, String> {
        if let Some(why) = misfit(first, category, &types[0], &t.aircraft) {
            return Err(format!("stand {} is {why}", first.name));
        }
        if !free(first) {
            return Err(format!(
                "stand {} is taken by {}",
                first.name, busy[&first.index].0
            ));
        }
        let mut out = vec![first];
        for (k, ty) in types.iter().enumerate().skip(1) {
            // Units that are parked already keep their stands.
            if let Some(s) = keep
                .get(k)
                .and_then(|i| base.parking.iter().find(|s| s.index == *i))
            {
                out.push(s);
                continue;
            }
            let d = |s: &StandView| (s.east - first.east).hypot(s.north - first.north);
            let next = base
                .parking
                .iter()
                .filter(|s| !out.iter().any(|o| o.index == s.index) && !keep.contains(&s.index))
                .filter(|s| free(s) && misfit(s, category, ty, &t.aircraft).is_none())
                .min_by(|a, b| d(a).total_cmp(&d(b)))
                .ok_or_else(|| format!("not enough free stands for {ty} at {}", base.name))?;
            out.push(next);
        }
        Ok(out)
    };
    let chosen = match first {
        Some(name) => {
            let s = base
                .parking
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
                .ok_or_else(|| format!("no stand {name} at {} (see airbase)", base.name))?;
            attempt(s)?
        }
        None => {
            let mut last = format!("no free stand at {} fits {}", base.name, types[0]);
            let mut found = None;
            for s in &base.parking {
                match attempt(s) {
                    Ok(v) => {
                        found = Some(v);
                        break;
                    }
                    Err(e) if e.starts_with("not enough") => last = e,
                    Err(_) => {}
                }
            }
            found.ok_or(last)?
        }
    };
    Ok(chosen
        .into_iter()
        .map(|s| doc::Stand {
            index: s.index,
            name: s.name.clone(),
            x: s.north,
            y: s.east,
            alt: s.height,
        })
        .collect())
}

fn parse_start(s: &str) -> Result<doc::Start, String> {
    serde_json::from_value(json!(s))
        .map_err(|_| format!("start must be one of {}", STARTS.join(", ")))
}

// --- The mission.

fn new_mission_params() -> Vec<Param> {
    vec![
        s("name", "Name of the mission and of its folder"),
        s(
            "folder",
            "Absolute path of the existing folder to make it in",
        ),
        s(
            "map",
            "DCS id of the map: Caucasus, Syria, GermanyCW, ... (its airfields must be exported)",
        ),
        opt(b("discard", "Drop unsaved edits of the mission open now")),
    ]
}

/// The tools of the server inside the editor: `open_mission` switches the
/// user's editor to another mission only when asked to.
pub fn live(tools: Vec<Tool>) -> Vec<Tool> {
    tools
        .into_iter()
        .map(|t| {
            if t.name == "new_mission" {
                let mut params = new_mission_params();
                params.push(b(
                    "user_asked",
                    "True only if the user asked for a new mission",
                ));
                return tool(
                    "new_mission",
                    "Makes an empty mission as a git repository in the new folder `name` in \
                     `folder` (nothing is committed) and opens it in the user's dcsm editor, in \
                     place of the one open there. Only when the user asked for a new mission. \
                     Refused if the open one has unsaved edits, unless discard.",
                    params,
                    new_mission_live,
                );
            }
            if t.name != "open_mission" {
                return t;
            }
            tool(
                "open_mission",
                "Switches the user's dcsm editor to another mission (a repository folder or a \
                 .miz), in place of the one open there. Only when the user asked to work on a \
                 different mission: the mission to edit is normally the one already open (see \
                 mission_summary). Refused if it has unsaved edits, unless discard.",
                vec![
                    s("path", "Absolute path of the repository folder or .miz"),
                    b(
                        "user_asked",
                        "True only if the user asked to open this other mission",
                    ),
                    opt(b("discard", "Drop unsaved edits of the mission open now")),
                ],
                open_mission_live,
            )
        })
        .collect()
}

/// Inside the editor: the user's mission stays open unless they asked.
fn check_user_asked(st: &AppState, a: &Args) -> Result<(), String> {
    let open = api::with_doc(st, |doc| Ok(api::doc_state(doc).path)).ok();
    if open.is_some() && !a.opt_bool("user_asked")?.unwrap_or(false) {
        return Err(format!(
            "the user has {} open in the editor: work on it (mission_summary). Open another \
             mission or make a new one only if the user asks for it (user_asked true).",
            open.unwrap_or_default()
        ));
    }
    Ok(())
}

fn open_mission_live(st: &AppState, a: &Args) -> R {
    check_user_asked(st, a)?;
    open_mission(st, a)
}

fn new_mission_live(st: &AppState, a: &Args) -> R {
    check_user_asked(st, a)?;
    new_mission(st, a)
}

/// Unsaved edits of the open mission are only dropped with `discard`.
fn check_unsaved(st: &AppState, a: &Args) -> Result<(), String> {
    let unsaved = api::with_doc(st, |doc| Ok(api::doc_state(doc)))
        .ok()
        .filter(|s| s.dirty);
    if let Some(s) = unsaved
        && !a.opt_bool("discard")?.unwrap_or(false)
    {
        return Err(format!(
            "{} has unsaved changes: save it first, or pass discard true to drop them",
            s.path
        ));
    }
    Ok(())
}

/// How long read_map waits for the end: some clients give up after a minute.
const READ_WAIT: Duration = Duration::from_secs(40);

fn map_status(st: &AppState, a: &Args) -> R {
    let dcs = a.opt_str("dcs");
    let mut states = Map::new();
    for m in api::maps(st, dcs.clone())? {
        let state = api::map_status(st, m.clone(), dcs.clone())?.state;
        states.insert(m, json!(state));
    }
    let mut out = json!({ "maps": states });
    if let Some(r) = api::map_read(st) {
        out[if r.running { "reading" } else { "last_read" }] = reading(&r);
    }
    Ok(out)
}

fn reading(r: &api::MapReadView) -> Value {
    if r.running {
        json!({ "map": r.theatre, "now": r.text, "percent": (r.share * 100.0).round() })
    } else {
        json!({ "map": r.theatre, "error": r.error, "not_read": r.problems })
    }
}

fn read_map(st: &Arc<AppState>, a: &Args) -> R {
    let (map, dcs) = (a.str("map")?, a.opt_str("dcs"));
    match api::map_status(st, map.clone(), dcs.clone())?.state {
        "no_dcs" => {
            return Err("DCS was not found: ask the user for its folder (dcs)".to_owned());
        }
        "not_installed" => {
            return Err(format!(
                "{map} is not installed in DCS (installed: {})",
                api::installed_maps(dcs).join(", ")
            ));
        }
        "current" if !a.opt_bool("again")?.unwrap_or(false) => {
            return Ok(json!({ "map": map, "state": "current", "read": false }));
        }
        _ => {}
    }
    let job = api::begin_read_map(st, map.clone(), dcs)?;
    let thread = std::thread::spawn(move || job.run());
    let start = Instant::now();
    while !thread.is_finished() && start.elapsed() < READ_WAIT {
        std::thread::sleep(Duration::from_millis(100));
    }
    let r = api::map_read(st).ok_or("nothing was read")?;
    if r.running {
        let mut out = reading(&r);
        out["note"] = json!("still reading in the background: map_status tells when it is done");
        return Ok(out);
    }
    match r.error {
        Some(e) => Err(format!("reading {map}: {e}")),
        None => Ok(json!({ "map": map, "read": true, "not_read": r.problems })),
    }
}

fn new_mission(st: &AppState, a: &Args) -> R {
    let (name, folder, map) = (a.str("name")?, a.str("folder")?, a.str("map")?);
    if !std::path::Path::new(&folder).is_absolute() {
        return Err(format!("{folder} is not an absolute path"));
    }
    let maps = api::theatres(st)?;
    if !maps.contains(&map) {
        return Err(format!(
            "no data of map {map} (maps with data: {}). Read another map first: read_map",
            maps.join(", ")
        ));
    }
    check_unsaved(st, a)?;
    api::new_mission(st, name, folder, map)?;
    mission_summary(st, &Args(&Map::new()))
}

fn open_mission(st: &AppState, a: &Args) -> R {
    let path = a.str("path")?;
    check_unsaved(st, a)?;
    api::open_mission(st, path)?;
    mission_summary(st, &Args(&Map::new()))
}

fn mission_summary(st: &AppState, a: &Args) -> R {
    let (theatre, state) = api::with_doc(st, |doc| Ok((doc.theatre.clone(), api::doc_state(doc))))?;
    let all = groups(st)?;
    let names: HashMap<i64, String> = terrain(st)
        .map(|t| t.airbases.into_iter().map(|a| (a.id, a.name)).collect())
        .unwrap_or_default();
    let side = a.opt_str("side");
    let country = a.opt_str("country").map(|c| c.to_lowercase());
    let category = a.opt_str("category");
    let search = a.opt_str("search").map(|c| c.to_lowercase());
    let mut list = Vec::new();
    for g in &all {
        if side.as_ref().is_some_and(|s| *s != g.side)
            || country
                .as_ref()
                .is_some_and(|c| *c != g.country.to_lowercase())
            || category.as_ref().is_some_and(|c| *c != g.category)
        {
            continue;
        }
        let mut types: BTreeMap<&str, usize> = BTreeMap::new();
        for u in &g.units {
            *types.entry(&u.type_name).or_default() += 1;
        }
        let types: Vec<String> = types
            .into_iter()
            .map(|(t, n)| {
                if n > 1 {
                    format!("{t} ×{n}")
                } else {
                    t.to_owned()
                }
            })
            .collect();
        let types = types.join(", ");
        if search.as_ref().is_some_and(|s| {
            !g.name.to_lowercase().contains(s) && !types.to_lowercase().contains(s)
        }) {
            continue;
        }
        let first = g.units.first();
        let mut e = json!({
            "id": g.id,
            "name": g.name,
            "file": g.file,
            "side": g.side,
            "country": g.country,
            "category": g.category,
            "units": types,
        });
        if let Some(u) = first {
            e["east"] = json!(u.east);
            e["north"] = json!(u.north);
            if let Some((lat, lon)) = lat_lon(st, u.east, u.north) {
                e["lat"] = json!(deg(lat));
                e["lon"] = json!(deg(lon));
            }
        }
        if let Some(s) = &g.start {
            e["start"] = json!(s);
        }
        if let Some(id) = g.airbase {
            e["airbase"] = json!(names.get(&id).cloned().unwrap_or_else(|| id.to_string()));
        }
        if g.route.len() > 1 {
            e["waypoints"] = json!(g.route.len());
        }
        for (flag, on) in [
            ("late_activation", g.late_activation),
            ("hidden", g.hidden),
            ("uncontrolled", g.uncontrolled),
        ] {
            if on {
                e[flag] = json!(true);
            }
        }
        list.push(e);
    }
    Ok(json!({
        "path": state.path,
        "from_miz": state.from_miz,
        "theatre": theatre,
        "unsaved": state.dirty,
        "group_count": all.len(),
        "groups": list,
    }))
}

fn get_group(st: &AppState, a: &Args) -> R {
    let g = group(st, &group_file(st, a)?)?;
    let mut v = to_value(&g)?;
    if let Some(id) = g.airbase
        && let Ok(t) = terrain(st)
        && let Some(base) = t.airbases.iter().find(|b| b.id == id)
    {
        v["airbase_name"] = json!(base.name);
    }
    Ok(v)
}

fn list_countries(st: &AppState, _: &Args) -> R {
    let mut by_side: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    for c in api::mission_countries(st)? {
        let e = by_side.entry(c.side).or_default();
        if c.used { &mut e.0 } else { &mut e.1 }.push(c.name);
    }
    Ok(by_side
        .into_iter()
        .map(|(side, (used, other))| (side, json!({ "in_mission": used, "other": other })))
        .collect::<Map<_, _>>()
        .into())
}

fn unit_types(st: &AppState, a: &Args) -> R {
    let search = a.opt_str("search").map(|s| s.to_lowercase());
    let types: Vec<Value> = api::unit_types(st, a.str("country")?, a.str("category")?)?
        .into_iter()
        .filter(|t| {
            search.as_ref().is_none_or(|s| {
                t.type_name.to_lowercase().contains(s) || t.name.to_lowercase().contains(s)
            })
        })
        .map(|t| {
            let mut v = json!({ "type": t.type_name, "name": t.name });
            if let Some(g) = t.group {
                v["class"] = json!(g);
            }
            v
        })
        .collect();
    if types.is_empty() {
        return Err("no such types for that country and category".to_owned());
    }
    Ok(json!(types))
}

fn airbases(st: &AppState, a: &Args) -> R {
    let search = a.opt_str("search").map(|s| s.to_lowercase());
    let t = terrain(st)?;
    if t.airbases.is_empty() {
        return Err(format!(
            "no airbases known on {}: read the map first (read_map)",
            t.theatre
        ));
    }
    let kind = |c: i64| match c {
        0 => "airfield",
        1 => "helipad",
        2 => "ship",
        _ => "other",
    };
    Ok(json!(
        t.airbases
            .iter()
            .filter(|b| search.as_ref().is_none_or(|s| b.name.to_lowercase().contains(s)))
            .map(|b| json!({
                "id": b.id,
                "name": b.name,
                "kind": kind(b.category),
                "east": b.east,
                "north": b.north,
                "height": b.height,
                "runways": b.runways.iter().map(|r| format!("{} ({:.0}°, {:.0} m)", r.name, r.heading, r.length)).collect::<Vec<_>>(),
                "stands": b.parking.len(),
            }))
            .collect::<Vec<_>>()
    ))
}

fn airbase(st: &AppState, a: &Args) -> R {
    let t = terrain(st)?;
    let base = find_airbase(&t, &a.str("airbase")?)?;
    let busy = taken(&groups(st)?, base.id);
    let check = match a.opt_str("type") {
        Some(ty) => Some((api::type_info(st, &ty)?.category, ty)),
        None => None,
    };
    let stands: Vec<Value> = base
        .parking
        .iter()
        .map(|s| {
            let mut v = json!({
                "stand": s.name,
                "east": s.east,
                "north": s.north,
                "width": s.width,
                "length": s.length,
            });
            if s.shelter {
                v["shelter"] = json!(true);
            }
            if !s.airplanes {
                v["helicopters_only"] = json!(true);
            }
            if let Some((name, _)) = busy.get(&s.index) {
                v["taken_by"] = json!(name);
            }
            if let Some((cat, ty)) = &check {
                v["fits"] = json!(misfit(s, cat, ty, &t.aircraft).is_none());
            }
            v
        })
        .collect();
    Ok(json!({
        "id": base.id,
        "name": base.name,
        "east": base.east,
        "north": base.north,
        "height": base.height,
        "runways": base.runways,
        "stands": stands,
    }))
}

fn terrain_height(st: &AppState, a: &Args) -> R {
    let (e, n) = position_of(st, a)?;
    match api::terrain_height(st, theatre(st)?, e, n)? {
        Some(h) => to_value(h),
        None => Err("no terrain data there".to_owned()),
    }
}

fn road_filter(a: &Args) -> Result<RoadFilter, String> {
    match a.opt_str("kind").as_deref() {
        None | Some("any") => Ok(RoadFilter::Any),
        Some("main") => Ok(RoadFilter::Main),
        Some("railway") => Ok(RoadFilter::Railway),
        Some(k) => Err(format!("kind {k} is none of any, main, railway")),
    }
}

fn nearest_road(st: &AppState, a: &Args) -> R {
    let (e, n) = position_of(st, a)?;
    to_value(roads::nearest_road(
        st,
        &theatre(st)?,
        e,
        n,
        road_filter(a)?,
    )?)
}

fn roads_near(st: &AppState, a: &Args) -> R {
    let (e, n) = position_of(st, a)?;
    let (radius, filter) = (a.f64("radius")?, road_filter(a)?);
    let near = roads::roads_near(st, &theatre(st)?, e, n, radius, filter)?;
    let (lines, crossings) = (near.more_lines, near.more_crossings);
    let mut v = to_value(near)?;
    if lines + crossings > 0 {
        v["note"] = json!("not all are listed: take a smaller radius, or kind main");
    }
    Ok(v)
}

fn road_route(st: &AppState, a: &Args) -> R {
    let end = |k: &str| {
        let p: Map<String, Value> = a.parse(k)?;
        position_of(st, &Args(&p)).map_err(|e| format!("`{k}`: {e}"))
    };
    to_value(roads::road_route(
        st,
        &theatre(st)?,
        end("from")?,
        end("to")?,
    )?)
}

fn convert_coordinates(st: &AppState, a: &Args) -> R {
    let (e, n) = position_of(st, a)?;
    let mut v = json!({ "east": e, "north": n });
    match lat_lon(st, e, n) {
        Some((lat, lon)) => {
            v["lat"] = json!(deg(lat));
            v["lon"] = json!(deg(lon));
        }
        None => {
            v["note"] = json!(
                "latitude/longitude unknown here (map conversion not exported, or outside it)"
            )
        }
    }
    Ok(v)
}

// --- Groups and units.

fn new_group(st: &AppState, a: &Args) -> R {
    let side = a.str("side")?;
    let country = a.str("country")?;
    let ty = a.str("type")?;
    let count = match a.opt_f64("count")? {
        Some(c) if c >= 1.0 && c.fract() == 0.0 && c <= 64.0 => c as usize,
        None => 1,
        Some(_) => return Err("count must be 1 to 64".to_owned()),
    };
    let info = api::type_info(st, &ty)?;
    let air = info.category == "plane" || info.category == "helicopter";
    let start = a.opt_str("start").map(|s| parse_start(&s)).transpose()?;
    if !air && (a.has("airbase") || start.is_some()) {
        return Err(format!(
            "{ty} is not an aircraft: give a position, not airbase or start"
        ));
    }
    let mut file;
    if let Some(name) = a.opt_str("airbase") {
        let t = terrain(st)?;
        let base = find_airbase(&t, &name)?;
        let types = vec![ty.clone(); count];
        let stands = pick_stands(
            st,
            base,
            &info.category,
            &types,
            a.opt_str("stand").as_deref(),
            None,
            &[],
        )?;
        let first = stands[0].clone();
        let r = api::new_group(
            st,
            side,
            country,
            ty.clone(),
            first.y,
            first.x,
            Some(api::StandArg {
                airbase: base.id,
                stand: first,
            }),
        )?;
        file = r.groups.last().ok_or("no group made")?.file.clone();
        for k in 1..count {
            api::add_unit(
                st,
                file.clone(),
                Some(api::ParkingArg {
                    airbase: base.id,
                    stands: stands[..=k].to_vec(),
                }),
                None,
            )?;
        }
    } else {
        let (e, n) = position_of(st, a)?;
        let r = api::new_group(st, side, country, ty.clone(), e, n, None)?;
        file = r.groups.last().ok_or("no group made")?.file.clone();
        for _ in 1..count {
            api::add_unit(st, file.clone(), None, None)?;
        }
    }
    if let Some(start) = start {
        let now = group(st, &file)?;
        let parked = now
            .start
            .as_deref()
            .is_some_and(|s| s.starts_with("TakeOffParking"));
        if !(parked && start == doc::Start::Parking) {
            api::set_start(st, file.clone(), start, None)?;
        }
    }
    if let Some(name) = a.opt_str("name") {
        let r = api::set_group_props(
            st,
            file.clone(),
            doc::GroupProps {
                name: Some(name),
                ..Default::default()
            },
        )?;
        file = r.groups.last().map(|g| g.file.clone()).unwrap_or(file);
    }
    let heading = a.opt_f64("heading")?;
    let skill = a.opt_str("skill");
    // Units named after the group, as the DCS editor names them.
    let named = a.opt_str("name");
    let taken: HashSet<String> = api::with_doc(st, |doc| {
        Ok(doc
            .groups()
            .filter(|g| g.path != file)
            .flat_map(|g| g.group.units.iter().map(|u| u.name.clone()))
            .collect())
    })?;
    for k in 0..count {
        let name = named
            .as_ref()
            .map(|n| format!("{n}-{}", k + 1))
            .filter(|n| !taken.contains(n));
        if name.is_some() || heading.is_some() || skill.is_some() {
            api::set_unit_props(
                st,
                file.clone(),
                k,
                doc::UnitProps {
                    name,
                    skill: skill.clone(),
                    heading,
                },
            )?;
        }
    }
    let mut out = json!({ "created": to_value(group(st, &file)?)?, "unsaved": true });
    if !air && let Some(w) = ground_warning(st, &file)? {
        out["warning"] = json!(w);
    }
    Ok(out)
}

/// Why a ground group or ship stands where it cannot be, if it does.
fn ground_warning(st: &AppState, file: &str) -> Result<Option<String>, String> {
    let g = group(st, file)?;
    let Some(u) = g.units.first() else {
        return Ok(None);
    };
    let t = theatre(st)?;
    Ok(match api::terrain_height(st, t.clone(), u.east, u.north)? {
        None => Some(format!(
            "no terrain data at {:.0} east, {:.0} north: it may be off the {t} map",
            u.east, u.north
        )),
        Some(h) => {
            // Surface names: Land, ShallowWater, Water, Road, Runway.
            match g.category.as_str() {
                "ship" if !h.surface.ends_with("Water") => Some(format!(
                    "a ship on {} (not water)",
                    h.surface.to_lowercase()
                )),
                "vehicle" if h.surface == "Water" => Some("vehicles on open water".to_owned()),
                _ => None,
            }
        }
    })
}

/// The offset that puts group `file`'s first unit at `(east, north)`.
fn offset_to(st: &AppState, file: &str, east: f64, north: f64) -> Result<(f64, f64), String> {
    let g = group(st, file)?;
    let u = g.units.first().ok_or("the group has no units")?;
    Ok((east - u.east, north - u.north))
}

fn move_group(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let (e, n) = position_of(st, a)?;
    let (de, dn) = offset_to(st, &file, e, n)?;
    let r = api::move_group(
        st,
        file.clone(),
        de,
        dn,
        a.opt_bool("whole_route")?.unwrap_or(true),
    )?;
    let mut out = edited(r)?;
    if let Some(w) = ground_warning(st, &file)? {
        let g = group(st, &file)?;
        if g.category == "vehicle" || g.category == "ship" {
            out["warning"] = json!(w);
        }
    }
    Ok(out)
}

fn duplicate_group(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let (e, n) = position_of(st, a)?;
    let (de, dn) = offset_to(st, &file, e, n)?;
    let r = api::duplicate_group(st, file, de, dn, None)?;
    let copy = r.groups.last().ok_or("nothing copied")?;
    Ok(json!({ "created": to_value(copy)?, "unsaved": r.state.dirty }))
}

fn delete_group(st: &AppState, a: &Args) -> R {
    edited(api::delete_group(st, group_file(st, a)?)?)
}

fn set_group(st: &AppState, a: &Args) -> R {
    let props = doc::GroupProps {
        name: a.opt_str("name"),
        hidden: a.opt_bool("hidden")?,
        late_activation: a.opt_bool("late_activation")?,
        uncontrolled: a.opt_bool("uncontrolled")?,
        frequency: a.opt_f64("frequency")?,
        modulation: a.opt_f64("modulation")?.map(|m| m as i64),
        task: a.opt_str("task"),
    };
    edited(api::set_group_props(st, group_file(st, a)?, props)?)
}

fn set_unit(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let unit = a.usize("unit")?;
    let mut last = None;
    if let Some(ty) = a.opt_str("type") {
        last = Some(api::set_unit_type(st, file.clone(), unit, ty)?);
    }
    let props = doc::UnitProps {
        name: a.opt_str("name"),
        skill: a.opt_str("skill"),
        heading: a.opt_f64("heading")?,
    };
    if props.name.is_some() || props.skill.is_some() || props.heading.is_some() {
        last = Some(api::set_unit_props(st, file, unit, props)?);
    }
    edited(last.ok_or("nothing to change: give name, skill, heading or type")?)
}

fn add_unit(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let g = group(st, &file)?;
    let ty = a.opt_str("type");
    let parked: Option<Vec<i64>> = g.units.iter().map(|u| u.parking).collect();
    let parking = match (g.airbase, parked) {
        (Some(id), Some(spots))
            if g.start
                .as_deref()
                .is_some_and(|s| s.starts_with("TakeOffParking")) =>
        {
            let t = terrain(st)?;
            let base = t
                .airbases
                .iter()
                .find(|b| b.id == id)
                .ok_or("the group's airbase is not known")?;
            let mut types: Vec<String> = g.units.iter().map(|u| u.type_name.clone()).collect();
            types.push(ty.clone().unwrap_or_else(|| types[types.len() - 1].clone()));
            let first = base
                .parking
                .iter()
                .find(|s| s.index == spots[0])
                .map(|s| s.name.clone());
            let stands = pick_stands(
                st,
                base,
                &g.category,
                &types,
                first.as_deref(),
                Some(&file),
                &spots,
            )?;
            Some(api::ParkingArg {
                airbase: id,
                stands,
            })
        }
        _ => None,
    };
    edited(api::add_unit(st, file, parking, ty)?)
}

fn move_unit(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let (e, n) = position_of(st, a)?;
    edited(api::move_unit(st, file, a.usize("unit")?, e, n)?)
}

fn remove_unit(st: &AppState, a: &Args) -> R {
    edited(api::remove_unit(st, group_file(st, a)?, a.usize("unit")?)?)
}

fn waypoint_props(a: &Args) -> Result<Option<doc::WaypointProps>, String> {
    let p = doc::WaypointProps {
        name: a.opt_str("name"),
        alt: a.opt_f64("alt")?,
        alt_type: a.opt_str("alt_type"),
        speed: a.opt_f64("speed")?,
        action: a.opt_str("action"),
    };
    let any = p.name.is_some()
        || p.alt.is_some()
        || p.alt_type.is_some()
        || p.speed.is_some()
        || p.action.is_some();
    Ok(any.then_some(p))
}

/// Where a waypoint goes: with movement On Road onto the nearest road, as
/// DCS's mission editor does.
fn on_road(st: &AppState, a: &Args, (e, n): (f64, f64)) -> Result<(f64, f64), String> {
    if a.opt_str("action").as_deref() != Some("On Road") {
        return Ok((e, n));
    }
    let p = roads::nearest_road(st, &theatre(st)?, e, n, RoadFilter::Any)
        .map_err(|e| format!("On Road: {e}"))?;
    Ok((p.east, p.north))
}

/// Ground units only, checked before anything changes.
fn check_movement(st: &AppState, a: &Args, file: &str) -> Result<(), String> {
    let Some(action) = a.opt_str("action") else {
        return Ok(());
    };
    if group(st, file)?.category != "vehicle" {
        return Err("only ground units have an action (movement)".to_owned());
    }
    if !doc::GROUND_ACTIONS.contains(&action.as_str()) {
        return Err(format!(
            "action {action} is none of {}",
            doc::GROUND_ACTIONS.join(", ")
        ));
    }
    Ok(())
}

/// The waypoint type asked for, with the airfield; only for aircraft.
fn waypoint_kind(
    st: &AppState,
    a: &Args,
    file: &str,
) -> Result<Option<(doc::WaypointKind, Option<i64>)>, String> {
    let base = a.opt_str("airbase");
    let Some(kind) = a.opt_str("type") else {
        return match base {
            Some(_) => Err("an airbase is only for type landing".to_owned()),
            None => Ok(None),
        };
    };
    let kind: doc::WaypointKind = serde_json::from_value(json!(kind))
        .map_err(|_| format!("type must be one of {}", WAYPOINT_TYPES.join(", ")))?;
    if !matches!(group(st, file)?.category.as_str(), "plane" | "helicopter") {
        return Err("only aircraft have waypoint types; ground units: action".to_owned());
    }
    let base = match base {
        Some(name) => Some(find_airbase(&terrain(st)?, &name)?.id),
        None => None,
    };
    Ok(Some((kind, base)))
}

fn add_waypoint(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let index = a.usize("index")?;
    check_movement(st, a, &file)?;
    let kind = waypoint_kind(st, a, &file)?;
    let at = match kind {
        // Where it is does not matter: the airfield's position counts.
        Some((doc::WaypointKind::Landing, Some(id))) if opt_position(st, a)?.is_none() => {
            let t = terrain(st)?;
            let b = t.airbases.iter().find(|b| b.id == id);
            b.map(|b| (b.east, b.north)).ok_or("no such airfield")?
        }
        _ => position_of(st, a)?,
    };
    let (e, n) = on_road(st, a, at)?;
    let props = waypoint_props(a)?;
    let count = group(st, &file)?.route.len();
    if matches!(kind, Some((doc::WaypointKind::Landing, _))) && index != count {
        return Err(format!("a group lands at its last waypoint: index {count}"));
    }
    let mut r = api::insert_waypoint(st, file.clone(), index, e, n)?;
    if let Some((kind, base)) = kind {
        r = api::set_waypoint_type(st, file.clone(), index, kind, base)?;
    }
    if let Some(p) = props {
        r = api::set_waypoint_props(st, file, index, p)?;
    }
    edited(r)
}

fn set_waypoint(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let index = a.usize("index")?;
    check_movement(st, a, &file)?;
    let props = waypoint_props(a)?;
    let mut to = opt_position(st, a)?;
    let mut last = None;
    if let Some((kind, base)) = waypoint_kind(st, a, &file)? {
        if to.is_some() && kind == doc::WaypointKind::Landing {
            return Err("a landing is where the airfield is: give no position".to_owned());
        }
        last = Some(api::set_waypoint_type(st, file.clone(), index, kind, base)?);
    }
    if a.opt_str("action").as_deref() == Some("On Road") {
        let g = group(st, &file)?;
        let w = g.route.get(index).ok_or(format!("no waypoint {index}"))?;
        let at = on_road(st, a, to.unwrap_or((w.east, w.north)))?;
        if index == 0 && (to.is_some() || w.action.as_deref() != Some("On Road")) {
            // It starts on the road: all vehicles, not only the first.
            let (r, warning) = line_up(st, &g, at, SPACING)?;
            let r = match props {
                Some(p) => api::set_waypoint_props(st, file, 0, p)?,
                None => r,
            };
            return warned(r, warning);
        }
        // On the road already (to a metre): left alone.
        to = ((at.0 - w.east).hypot(at.1 - w.north) > 1.0).then_some(at);
    }
    if let Some((e, n)) = to {
        last = Some(if index == 0 {
            // The units come along, the other waypoints stay.
            let (de, dn) = offset_to(st, &file, e, n)?;
            api::move_group(st, file.clone(), de, dn, false)?
        } else {
            api::move_waypoint(st, file.clone(), index, e, n)?
        });
    }
    if let Some(p) = props {
        last = Some(api::set_waypoint_props(st, file, index, p)?);
    }
    edited(
        last.ok_or(
            "nothing to change: give a position, alt, alt_type, speed, name, type or action",
        )?,
    )
}

/// Metres between the vehicles of a column.
const SPACING: f64 = 20.0;

/// Lines a ground group up on the road at `at`, facing its next waypoint.
fn line_up(
    st: &AppState,
    g: &GroupView,
    at: (f64, f64),
    spacing: f64,
) -> Result<(api::EditResult, Option<String>), String> {
    let next = g.route.get(1).map(|w| (w.east, w.north));
    let heading = g.units.first().map_or(0.0, |u| u.heading);
    let c = roads::column(st, &theatre(st)?, at, next, heading, g.units.len(), spacing)?;
    let r = api::place_units(st, g.file.clone(), &c.units)?;
    let warning = (c.off_road > 0).then(|| {
        format!(
            "the road ends behind the column: the last {} vehicles stand beyond it",
            c.off_road
        )
    });
    Ok((r, warning))
}

fn warned(r: api::EditResult, warning: Option<String>) -> R {
    let mut v = edited(r)?;
    if let Some(w) = warning {
        v["warning"] = json!(w);
    }
    Ok(v)
}

fn line_up_on_road(st: &AppState, a: &Args) -> R {
    let g = group(st, &group_file(st, a)?)?;
    if g.category != "vehicle" {
        return Err("only ground groups can be lined up on a road".to_owned());
    }
    let spacing = a.opt_f64("spacing")?.unwrap_or(SPACING);
    if !(5.0..=500.0).contains(&spacing) {
        return Err("the spacing must be 5 to 500 m".to_owned());
    }
    let u = g.units.first().ok_or("the group has no units")?;
    let at = opt_position(st, a)?.unwrap_or((u.east, u.north));
    let (r, warning) = line_up(st, &g, at, spacing)?;
    warned(r, warning)
}

fn delete_waypoint(st: &AppState, a: &Args) -> R {
    edited(api::delete_waypoint(
        st,
        group_file(st, a)?,
        a.usize("index")?,
    )?)
}

fn waypoint_options(_: &AppState, a: &Args) -> R {
    to_value(api::waypoint_options(&a.str("category")?)?)
}

fn set_waypoint_option(st: &AppState, a: &Args) -> R {
    use api::options::OptionValue;
    let remove = a.opt_bool("remove")?.unwrap_or(false);
    let value = match a.get("value") {
        _ if remove => None,
        None => return Err("give `value`, or `remove`".to_owned()),
        // Some clients send every value as text.
        Some(Value::String(t)) => Some(match (t.as_str(), t.parse()) {
            ("true", _) => OptionValue::Bool(true),
            ("false", _) => OptionValue::Bool(false),
            (_, Ok(n)) => OptionValue::Number(n),
            _ => OptionValue::Text(t.clone()),
        }),
        Some(_) => Some(a.parse("value")?),
    };
    let entry = a.has("entry").then(|| a.usize("entry")).transpose()?;
    edited(api::set_waypoint_option(
        st,
        group_file(st, a)?,
        a.usize("index")?,
        a.str("option")?,
        value,
        entry,
    )?)
}

fn set_orbit(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let index = a.usize("index")?;
    if a.opt_bool("remove")?.unwrap_or(false) {
        return edited(api::set_orbit(st, file, index, None)?);
    }
    let now = group(st, &file)?;
    let now = now.route.get(index).ok_or(format!("no waypoint {index}"))?;
    let now = now.orbit.as_ref().map(|o| &o.orbit);
    let num = |key: &str, of: fn(&api::orbit::Orbit) -> Option<f64>| {
        Ok::<_, String>(a.opt_f64(key)?.or(now.and_then(of)))
    };
    let orbit = api::orbit::Orbit {
        pattern: a
            .opt_str("pattern")
            .or(now.map(|o| o.pattern.clone()))
            .unwrap_or_else(|| "Circle".to_owned()),
        altitude: num("altitude", |o| o.altitude)?,
        speed: num("speed", |o| o.speed)?,
        duration: num("duration", |o| o.duration)?.filter(|d| *d != 0.0),
        hot_leg: num("hot_leg", |o| o.hot_leg)?,
        leg_length: num("leg_length", |o| o.leg_length)?,
        width: num("width", |o| o.width)?,
        clockwise: a.opt_bool("clockwise")?.or(now.and_then(|o| o.clockwise)),
    };
    edited(api::set_orbit(st, file, index, Some(orbit))?)
}

/// The DCS id of a group or a unit, by name or id.
fn target_id(st: &AppState, name: &str, unit: bool) -> Result<i64, String> {
    let name = name.trim();
    api::with_doc(st, |doc| {
        let mut all = Vec::new();
        for g in doc.groups().map(|g| &g.group) {
            if unit {
                all.extend(g.units.iter().map(|u| (u.unit_id, u.name.as_str())));
            } else {
                all.push((g.group_id, g.name.as_str()));
            }
        }
        let what = if unit { "unit" } else { "group" };
        let named: Vec<i64> = all.iter().filter(|x| x.1 == name).map(|x| x.0).collect();
        match named[..] {
            [id] => Ok(id),
            [] => name
                .parse()
                .ok()
                .filter(|id| all.iter().any(|x| x.0 == *id))
                .ok_or_else(|| format!("no {what} named {name}")),
            _ => Err(format!("several {what}s are named {name}: give the id")),
        }
    })
}

fn set_attack(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let index = a.usize("index")?;
    let entry = a.has("entry").then(|| a.usize("entry")).transpose()?;
    if a.opt_bool("remove")?.unwrap_or(false) {
        return edited(api::set_attack(st, file, index, entry, None)?);
    }
    let mut x = match entry {
        Some(entry) => {
            let now = group(st, &file)?;
            let now = now.route.get(index).ok_or(format!("no waypoint {index}"))?;
            let now = now.attacks.iter().find(|v| v.entry == entry);
            now.ok_or(format!("entry {entry} of waypoint {index} is no attack"))?
                .attack
                .clone()
        }
        None => {
            let kind = a.str("kind")?;
            api::attack::Attack {
                group_attack: kind == "bombing_runway",
                kind,
                ..Default::default()
            }
        }
    };
    if let Some(kind) = a.opt_str("kind") {
        x.kind = kind;
    }
    if let Some((east, north)) = opt_position(st, a)? {
        (x.east, x.north) = (Some(east), Some(north));
    }
    if let Some(r) = a.opt_f64("radius")? {
        x.radius = Some(r);
    }
    if let Some(name) = a.opt_str("airbase") {
        x.airbase = Some(find_airbase(&terrain(st)?, &name)?.id);
    }
    if let Some(name) = a.opt_str("target_group") {
        x.target_group = Some(target_id(st, &name, false)?);
    }
    if let Some(name) = a.opt_str("target_unit") {
        x.target_unit = Some(target_id(st, &name, true)?);
    }
    if let Some(w) = a.opt_str("weapon") {
        x.weapon = Some(w).filter(|w| w != "auto");
        if x.weapon.is_none() {
            x.expend = None;
        }
    }
    if let Some(e) = a.opt_str("expend") {
        x.expend = Some(e).filter(|e| e != "Auto");
    }
    if a.has("passes") {
        x.passes = Some(a.usize("passes")? as i64).filter(|p| *p > 0);
    }
    if a.has("rounds") {
        x.rounds = Some(a.usize("rounds")? as i64).filter(|r| *r > 0);
    }
    if let Some(g) = a.opt_bool("group_attack")? {
        x.group_attack = g;
    }
    if let Some(d) = a.opt_f64("direction")? {
        x.direction = Some(d).filter(|d| *d >= 0.0);
    }
    if let Some(h) = a.opt_f64("altitude")? {
        x.altitude = Some(h).filter(|h| *h >= 0.0);
    }
    if let Some(d) = a.opt_bool("dive")? {
        x.dive = d;
    }
    if a.has("targets") {
        x.targets = a.parse("targets")?;
    }
    edited(api::set_attack(st, file, index, entry, Some(x))?)
}

fn loadout_options(st: &AppState, a: &Args) -> R {
    let type_name = a.str("type")?;
    let mut o = api::loadout_options(st, type_name.clone())?;
    if !o.known && o.presets.is_empty() {
        return Err(format!(
            "nothing is known about loadouts of {type_name}: is it an aircraft type (unit_types)? \
             If so, the user has to update the dcsm hook and import an export mission"
        ));
    }
    let pylon = a.has("pylon").then(|| a.usize("pylon")).transpose()?;
    let search = a.opt_str("search").map(|s| s.to_lowercase());
    if let Some(n) = pylon {
        o.pylons.retain(|p| p.number == n as i64);
    }
    if let Some(s) = &search {
        o.stores.retain(|_, x| x.name.to_lowercase().contains(s));
        for p in &mut o.pylons {
            p.stores.retain(|id| o.stores.contains_key(id));
        }
    }
    if pylon.is_some() || search.is_some() {
        o.presets.clear();
        let used: BTreeSet<String> = o.pylons.iter().flat_map(|p| p.stores.clone()).collect();
        o.stores.retain(|id, _| used.contains(id));
    }
    // The ids are the keys already.
    let mut v = to_value(&o)?;
    for (_, s) in v["stores"].as_object_mut().into_iter().flatten() {
        if let Some(s) = s.as_object_mut() {
            s.remove("id");
            s.retain(|_, v| *v != json!(0.0) && *v != json!(false));
        }
    }
    Ok(v)
}

fn set_loadout(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let units = match a.has("unit") {
        true => vec![a.usize("unit")?],
        false => Vec::new(),
    };
    let whole = |k: &str| {
        let v = a.has(k).then(|| a.usize(k)).transpose()?;
        Ok::<_, String>(v.map(|v| v as i64))
    };
    let mut pylons: BTreeMap<i64, Option<String>> = match a.has("pylons") {
        true => a.parse("pylons")?,
        false => BTreeMap::new(),
    };
    if !pylons.is_empty() {
        let g = group(st, &file)?;
        let unit = g.units.get(units.first().copied().unwrap_or(0));
        let ty = unit.ok_or("no such unit")?.type_name.clone();
        let o = api::loadout_options(st, ty)?;
        for (number, id) in &mut pylons {
            let Some(name) = id else {
                continue;
            };
            if o.stores.contains_key(name.as_str()) {
                continue;
            }
            // By name: the one this pylon takes.
            let takes = o.pylons.iter().find(|p| p.number == *number);
            let found = takes.into_iter().flat_map(|p| &p.stores).find(|id| {
                let s = o.stores.get(*id);
                s.is_some_and(|s| s.name.eq_ignore_ascii_case(name.trim()))
            });
            if let Some(found) = found {
                *name = found.clone();
            }
        }
    }
    let change = api::loadout::PayloadChange {
        copy_from: None,
        clear: a.opt_bool("clear")?.unwrap_or(false),
        preset: a.opt_str("preset"),
        pylons,
        fuel: a.opt_f64("fuel")?,
        chaff: whole("chaff")?,
        flare: whole("flare")?,
        gun: whole("gun")?,
        ammo_type: whole("ammo_type")?,
    };
    let index = units.first().copied().unwrap_or(0);
    let mut v = edited(api::set_payload(st, file.clone(), units, change)?)?;
    if let Some(w) = api::loadout_weight(st, file, index)? {
        v["weight"] = to_value(w)?;
    }
    Ok(v)
}

fn set_start(st: &AppState, a: &Args) -> R {
    let file = group_file(st, a)?;
    let start = parse_start(&a.str("start")?)?;
    if let Some(name) = a.opt_str("airbase") {
        let t = terrain(st)?;
        let base = find_airbase(&t, &name)?;
        if start == doc::Start::Runway {
            return edited(api::set_start(st, file, start, Some(base.id))?);
        }
        let g = group(st, &file)?;
        let types: Vec<String> = g.units.iter().map(|u| u.type_name.clone()).collect();
        let stands = pick_stands(
            st,
            base,
            &g.category,
            &types,
            a.opt_str("stand").as_deref(),
            Some(&file),
            &[],
        )?;
        let r = api::set_parking(st, file.clone(), base.id, stands)?;
        let now = group(st, &file)?;
        let hot = now.start.as_deref() == Some("TakeOffParkingHot");
        if (start == doc::Start::Parking && !hot) || (start == doc::Start::ParkingHot && hot) {
            return edited(r);
        }
    }
    edited(api::set_start(st, file, start, None)?)
}

// --- Templates.

fn list_templates(st: &AppState, _: &Args) -> R {
    let v = api::templates(st);
    Ok(json!({
        "library": v.library,
        "templates": v.templates.iter().map(|t| {
            let mut e = json!({
                "name": t.name,
                "source": t.source,
                "path": t.path,
                "side": t.side,
                "country": t.country,
                "groups": t.groups.iter().map(|g| json!({
                    "name": g.name,
                    "category": g.category,
                    "units": g.units.len(),
                    "types": g.units.iter().map(|u| u.0.as_str()).collect::<std::collections::BTreeSet<_>>(),
                })).collect::<Vec<_>>(),
            });
            if !t.description.is_empty() {
                e["description"] = json!(t.description);
            }
            if let Some(err) = &t.error {
                e["error"] = json!(err);
            }
            e
        }).collect::<Vec<_>>(),
    }))
}

fn save_template(st: &AppState, a: &Args) -> R {
    let v = api::save_template(
        st,
        group_file(st, a)?,
        a.opt_f64("radius")?.unwrap_or(0.0),
        a.str("name")?,
        a.opt_str("description").unwrap_or_default(),
        a.opt_str("to").unwrap_or_else(|| "repo".to_owned()),
        a.opt_bool("replace")?.unwrap_or(false),
    );
    match v {
        Ok(_) => Ok(json!("saved")),
        Err(e) if e.starts_with("EXISTS:") => {
            Err(format!("{}: pass replace true to replace it", &e[7..]))
        }
        Err(e) => Err(e),
    }
}

fn place_template(st: &AppState, a: &Args) -> R {
    let wanted = a.str("template")?;
    let source = a.opt_str("source");
    let v = api::templates(st);
    let matches: Vec<&api::TemplateView> = v
        .templates
        .iter()
        .filter(|t| source.as_ref().is_none_or(|s| *s == t.source))
        .filter(|t| t.path == wanted || t.name.eq_ignore_ascii_case(wanted.trim()))
        .collect();
    let t = match matches.as_slice() {
        [one] => *one,
        [] => return Err(format!("no template {wanted} (see list_templates)")),
        _ => {
            return Err(format!(
                "{wanted} is in the repository and the library: give source"
            ));
        }
    };
    let (e, n) = position_of(st, a)?;
    let r = api::place_template(
        st,
        t.source.clone(),
        t.path.clone(),
        a.opt_str("side").unwrap_or_else(|| t.side.clone()),
        a.opt_str("country").unwrap_or_else(|| t.country.clone()),
        e,
        n,
        a.opt_f64("turn")?.unwrap_or(0.0).to_radians(),
    )?;
    Ok(json!({
        "created": r.groups.iter().map(|g| json!({ "name": g.name, "file": g.file })).collect::<Vec<_>>(),
        "unsaved": r.state.dirty,
    }))
}

// --- Settings.

fn get_settings(st: &AppState, _: &Args) -> R {
    let mut v = to_value(api::mission_settings(st)?)?;
    if let Some(o) = v.as_object_mut() {
        o.remove("state");
    }
    Ok(v)
}

fn set_settings(st: &AppState, a: &Args) -> R {
    let changes: Vec<api::SettingChange> = if a.has("changes") {
        a.parse("changes")?
    } else {
        Vec::new()
    };
    let texts: Option<HashMap<String, String>> = if a.has("texts") {
        Some(a.parse("texts")?)
    } else {
        None
    };
    if changes.is_empty() && texts.as_ref().is_none_or(HashMap::is_empty) {
        return Err("nothing to change: give changes or texts".to_owned());
    }
    let label = a
        .opt_str("label")
        .unwrap_or_else(|| "Mission settings".to_owned());
    let v = api::set_mission_settings(st, label, changes, texts)?;
    Ok(json!({ "unsaved": v.state.dirty, "undo": v.state.undo }))
}

// --- Triggers.

fn trigger_catalog(_: &AppState, a: &Args) -> R {
    let c = api::trigger_catalog();
    if let Some(name) = a.opt_str("name") {
        let p = c
            .conditions
            .iter()
            .chain(&c.actions)
            .find(|p| p.name == name)
            .ok_or_else(|| format!("no condition or action {name}"))?;
        return to_value(p);
    }
    let kind = a.opt_str("kind");
    let search = a.opt_str("search").map(|s| s.to_lowercase());
    let hit = |name: &str, label: &str| {
        search
            .as_ref()
            .is_none_or(|s| name.to_lowercase().contains(s) || label.to_lowercase().contains(s))
    };
    let mut v = Map::new();
    let want = |k: &str| kind.as_deref().is_none_or(|x| x == k);
    if want("types") {
        v.insert("types".into(), to_value(&c.types)?);
    }
    if want("events") {
        v.insert(
            "events".into(),
            json!(
                c.events
                    .iter()
                    .filter(|(n, l)| hit(n, l))
                    .collect::<Vec<_>>()
            ),
        );
    }
    for (k, list) in [("conditions", &c.conditions), ("actions", &c.actions)] {
        if want(k) {
            v.insert(
                k.into(),
                json!(
                    list.iter()
                        .filter(|p| hit(&p.name, &p.label))
                        .map(|p| [&p.name, &p.label])
                        .collect::<Vec<_>>()
                ),
            );
        }
    }
    Ok(v.into())
}

fn list_triggers(st: &AppState, a: &Args) -> R {
    let v = api::mission_triggers(st)?;
    let rules: Vec<Value> = v
        .rules
        .into_iter()
        .enumerate()
        .map(|(k, mut r)| {
            if let Some(o) = r.as_object_mut() {
                o.insert("index".into(), json!(k + 1));
                // An empty Lua list arrives as an object.
                for part in ["rules", "actions"] {
                    if o.get(part)
                        .is_some_and(|v| v.as_object().is_some_and(Map::is_empty))
                    {
                        o.insert(part.into(), json!([]));
                    }
                }
            }
            r
        })
        .collect();
    let mut out = json!({ "rules": rules });
    if a.opt_bool("lists")?.unwrap_or(false) {
        out["lists"] = v.lists;
    }
    Ok(out)
}

/// A rule with the catalog's defaults for what it leaves out.
fn complete_rule(rule: Value) -> Result<Value, String> {
    let c = api::trigger_catalog();
    let mut rule = match rule {
        Value::Object(o) => o,
        _ => return Err("a rule is an object".to_owned()),
    };
    let predicate = rule
        .entry("predicate")
        .or_insert_with(|| json!("triggerOnce"))
        .as_str()
        .unwrap_or("")
        .to_owned();
    if !c.types.iter().any(|t| t.name == predicate) {
        return Err(format!(
            "unknown rule type {predicate}: one of {}",
            c.types
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    rule.entry("eventlist").or_insert_with(|| json!(""));
    rule.entry("comment").or_insert_with(|| json!(""));
    rule.entry("colorItem")
        .or_insert_with(|| json!("0x00ff80ff"));
    for (part, list, what) in [
        ("rules", &c.conditions, "condition"),
        ("actions", &c.actions, "action"),
    ] {
        let items = match rule.remove(part) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a,
            // An empty Lua list arrives as an object.
            Some(Value::Object(o)) if o.is_empty() => Vec::new(),
            Some(_) => return Err(format!("`{part}` is a list")),
        };
        let mut out = Vec::new();
        for item in items {
            let Value::Object(mut item) = item else {
                return Err(format!("each {what} is an object with a predicate"));
            };
            let name = item
                .get("predicate")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if name == "or" && part == "rules" {
                out.push(Value::Object(item));
                continue;
            }
            let p = list.iter().find(|p| p.name == name).ok_or_else(|| {
                format!("unknown {what} '{name}' (see trigger_catalog kind {part})")
            })?;
            for f in &p.fields {
                item.entry(f.id.clone())
                    .or_insert_with(|| f.default.clone().unwrap_or(json!("")));
                if f.code.as_deref() == Some("airdrome") {
                    item.entry("data")
                        .or_insert_with(|| json!({ "type": "airdromeId" }));
                }
            }
            out.push(Value::Object(item));
        }
        rule.insert(part.into(), Value::Array(out));
    }
    Ok(Value::Object(rule))
}

fn rule_count(st: &AppState) -> Result<usize, String> {
    Ok(api::mission_triggers(st)?.rules.len())
}

fn edit_triggers(st: &AppState, label: String, edits: Vec<api::RuleEditArg>) -> R {
    let v = api::set_triggers(st, label, edits)?;
    Ok(json!({ "rules": v.rules.len(), "unsaved": v.state.dirty, "undo": v.state.undo }))
}

fn kept(n: usize) -> Vec<api::RuleEditArg> {
    (1..=n)
        .map(|i| api::RuleEditArg {
            from: Some(i),
            rule: None,
        })
        .collect()
}

fn add_trigger(st: &AppState, a: &Args) -> R {
    let rule = complete_rule(a.parse("rule")?)?;
    let n = rule_count(st)?;
    let at = a.opt_f64("at")?.map(|x| x as usize).unwrap_or(n + 1);
    if at == 0 || at > n + 1 {
        return Err(format!("at must be 1 to {}", n + 1));
    }
    let mut edits = kept(n);
    edits.insert(
        at - 1,
        api::RuleEditArg {
            from: None,
            rule: Some(rule),
        },
    );
    edit_triggers(st, "New trigger".to_owned(), edits)
}

fn update_trigger(st: &AppState, a: &Args) -> R {
    let rule = complete_rule(a.parse("rule")?)?;
    let n = rule_count(st)?;
    let index = a.usize("index")?;
    if index == 0 || index > n {
        return Err(format!("index must be 1 to {n}"));
    }
    let mut edits = kept(n);
    edits[index - 1].rule = Some(rule);
    edit_triggers(st, format!("Change trigger {index}"), edits)
}

fn delete_trigger(st: &AppState, a: &Args) -> R {
    let n = rule_count(st)?;
    let index = a.usize("index")?;
    if index == 0 || index > n {
        return Err(format!("index must be 1 to {n}"));
    }
    let mut edits = kept(n);
    edits.remove(index - 1);
    edit_triggers(st, format!("Delete trigger {index}"), edits)
}

// --- Scripts.

fn list_scripts(st: &AppState, _: &Args) -> R {
    let mut v = to_value(api::mission_scripts(st)?)?;
    if let Some(o) = v.as_object_mut() {
        o.remove("state");
    }
    Ok(v)
}

fn read_script(st: &AppState, a: &Args) -> R {
    Ok(json!(api::script_text(st, a.str("name")?)?))
}

fn write_script(st: &AppState, a: &Args) -> R {
    let v = api::set_script_text(st, a.str("name")?, a.str("text")?)?;
    Ok(json!({ "unsaved": v.state.dirty, "undo": v.state.undo }))
}

fn new_script(st: &AppState, a: &Args) -> R {
    let v = api::new_script(st, a.str("name")?)?;
    Ok(
        json!({ "scripts": v.scripts.iter().map(|s| &s.name).collect::<Vec<_>>(), "unsaved": v.state.dirty }),
    )
}

fn add_framework(st: &AppState, a: &Args) -> R {
    let v = api::add_framework(st, a.str("key")?)?;
    Ok(json!({
        "frameworks": v.frameworks.iter().filter_map(|f| f.installed.as_ref()).collect::<Vec<_>>(),
        "unsaved": v.state.dirty,
    }))
}

fn remove_framework(st: &AppState, a: &Args) -> R {
    let v = api::remove_framework(st, a.str("key")?)?;
    Ok(json!({
        "frameworks": v.frameworks.iter().filter_map(|f| f.installed.as_ref()).collect::<Vec<_>>(),
        "unsaved": v.state.dirty,
    }))
}

// --- Edits, files, git.

fn undo(st: &AppState, _: &Args) -> R {
    let label = api::with_doc(st, |doc| Ok(doc.undo_label().map(str::to_owned)))?;
    let label = label.ok_or("nothing to undo")?;
    let r = api::undo(st)?;
    Ok(
        json!({ "undone": label, "changed": r.groups.iter().map(|g| &g.file).collect::<Vec<_>>(), "unsaved": r.state.dirty }),
    )
}

fn redo(st: &AppState, _: &Args) -> R {
    let label = api::with_doc(st, |doc| Ok(doc.redo_label().map(str::to_owned)))?;
    let label = label.ok_or("nothing to redo")?;
    let r = api::redo(st)?;
    Ok(
        json!({ "redone": label, "changed": r.groups.iter().map(|g| &g.file).collect::<Vec<_>>(), "unsaved": r.state.dirty }),
    )
}

fn save(st: &AppState, a: &Args) -> R {
    let r = api::save(st, a.opt_str("to"))?;
    Ok(json!({ "saved_to": r.state.path, "unsaved": r.state.dirty }))
}

fn build_miz(st: &AppState, a: &Args) -> R {
    to_value(api::build_miz(
        st,
        a.str("to")?,
        a.opt_bool("external_scripts")?,
    )?)
}

fn git_status(st: &AppState, _: &Args) -> R {
    to_value(api::git_status(st)?)
}

fn git_commit(st: &AppState, a: &Args) -> R {
    let (_, status) = api::git_commit(st, a.str("message")?)?;
    to_value(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_get_defaults() {
        let r = complete_rule(json!({
            "comment": "hello",
            "actions": [{ "predicate": "a_out_text_delay", "text": "Hi" }]
        }))
        .unwrap();
        assert_eq!(r["predicate"], "triggerOnce");
        assert_eq!(r["actions"][0]["seconds"], 10);
        assert_eq!(r["actions"][0]["text"], "Hi");
        assert_eq!(r["rules"], json!([]));
        assert!(complete_rule(json!({ "actions": [{ "predicate": "a_nope" }] })).is_err());
    }

    #[test]
    fn numbers_are_rounded() {
        assert_eq!(
            text(json!({ "east": 1234.56789, "lat": 41.123456789, "h": 0.123456789, "n": 3 })),
            r#"{"east":1234.57,"h":0.123457,"lat":41.123456789,"n":3}"#
        );
    }

    #[test]
    fn tool_names_are_unique() {
        let tools = all();
        let names: HashSet<&str> = tools.iter().map(|t| t.name).collect();
        assert_eq!(names.len(), tools.len());
        for t in &tools {
            assert!(
                t.describe()["inputSchema"]["properties"].is_object(),
                "{}",
                t.name
            );
        }
    }
}

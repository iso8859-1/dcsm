//! Attack tasks of a waypoint: bombs on a point or a runway, an attack on a
//! group or unit, targets of some kinds in a zone, artillery fire. Written
//! as the DCS mission editor does (`me_action_db.lua`,
//! `me_action_param_panels.lua`). Which of them a group may have depends on
//! its main task, whose own automatic task (CAP: engage aircraft, ...) is
//! here too.

use dcs_lua::{Table, Value};
use dcs_model::{Category, Waypoint};
use serde::{Deserialize, Serialize};

use crate::options::{renumber, tasks, tasks_mut};
use crate::orbit::{enabled, id, table, table_mut};

/// `bombing` and so on, with DCS's task id and what people call it.
const KINDS: &[(&str, &str, &str)] = &[
    ("bombing", "Bombing", "Bomb a point"),
    ("bombing_runway", "BombingRunway", "Bomb a runway"),
    ("attack_group", "AttackGroup", "Attack a group"),
    ("attack_unit", "AttackUnit", "Attack a unit"),
    (
        "engage_in_zone",
        "EngageTargetsInZone",
        "Engage targets in a zone",
    ),
    ("fire_at_point", "FireAtPoint", "Fire at a point"),
];

/// An attack, complete: what is not given takes its default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Attack {
    pub kind: String,
    /// Point and zone, map metres.
    pub east: Option<f64>,
    pub north: Option<f64>,
    /// Zone; artillery: how far shells spread. Metres.
    pub radius: Option<f64>,
    /// Runway: the airfield.
    pub airbase: Option<i64>,
    /// DCS ids of the target.
    pub target_group: Option<i64>,
    pub target_unit: Option<i64>,
    /// A key of [`weapons`]; none: DCS chooses. `other`: one not in the
    /// list, which stays.
    pub weapon: Option<String>,
    /// How much per pass: `One`, `Two`, `Four`, `Quarter`, `Half`, `All`;
    /// none: DCS chooses.
    pub expend: Option<String>,
    /// Attack passes at most; none: no limit.
    pub passes: Option<i64>,
    /// All aircraft attack the same target.
    pub group_attack: bool,
    /// DCS's "direction from", degrees.
    pub direction: Option<f64>,
    /// Planes: metres above sea level.
    pub altitude: Option<f64>,
    /// Bombing: dive attack.
    pub dive: bool,
    /// Zone: DCS's target classes.
    pub targets: Vec<String>,
    /// Artillery: number of rounds; none: no limit.
    pub rounds: Option<i64>,
}

/// An attack as a waypoint has it.
#[derive(Debug, Clone, Serialize)]
pub struct AttackView {
    /// Position in the waypoint's task list.
    pub entry: usize,
    #[serde(flatten)]
    pub attack: Attack,
    pub enabled: bool,
    /// Has start or stop conditions.
    pub conditional: bool,
    /// DCS does not allow it with the group's main task.
    pub unsuited: bool,
}

/// Weapon classes: key, name, DCS's flags.
const WEAPONS: &[(&str, &str, i64)] = &[
    ("unguided", "Unguided", 805_339_120),
    ("guns", "Guns", 805_306_368),
    ("shells", "Shells, all kinds", 52_344_913_920),
    ("smoke_shells", "Smoke shells", 17_179_869_184),
    ("illumination_shells", "Illumination shells", 34_359_738_368),
    ("rockets", "Rockets", 30_720),
    ("light_rockets", "Light rockets", 2_048),
    ("heavy_rockets", "Heavy rockets", 16_384),
    ("smoke_rockets", "Smoke rockets", 4_096),
    ("illumination_rockets", "Illumination rockets", 8_192),
    ("bombs", "Unguided bombs", 2_032),
    ("iron_bombs", "Iron bombs", 240),
    ("cluster_bombs", "Cluster bombs", 768),
    ("illumination_bombs", "Illumination bombs", 1_024),
    ("torpedoes", "Torpedoes", 4_294_967_296),
    ("guided", "Guided", 268_402_702),
    ("guided_bombs", "Guided bombs", 14),
    ("missiles", "Missiles", 268_402_688),
    ("asm", "Air-to-surface missiles", 4_161_536),
    ("atgm", "Anti-tank missiles", 131_072),
    ("standard_asm", "Standard ASM", 1_835_008),
    ("arm", "Anti-radiation missiles", 32_768),
    ("antiship", "Anti-ship missiles", 65_536),
    ("cruise_missiles", "Cruise missiles", 2_097_152),
    ("aam", "Air-to-air missiles", 264_241_152),
    ("aam_short", "Short-range AAM", 4_194_304),
    ("aam_medium", "Medium-range AAM", 8_388_608),
    ("aam_long", "Long-range AAM", 16_777_216),
    ("decoys", "Decoys", 8_589_934_592),
];

/// What is attacked, for the weapons that suit it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Point,
    Runway,
    Of(Category),
}

/// The weapon classes DCS's editor offers against a target.
fn weapons(by: Category, target: Target, main_task: Option<&str>) -> Vec<&'static str> {
    use Target::{Of, Point, Runway};
    let surface = "unguided guns rockets light_rockets heavy_rockets bombs iron_bombs \
                   cluster_bombs illumination_bombs";
    let against_air = "guns aam aam_short aam_medium aam_long";
    let shells = "unguided shells guns smoke_shells illumination_shells rockets guided missiles";
    let precise = "guided_bombs standard_asm arm antiship cruise_missiles";
    let list = match (by, target) {
        // Here DCS's list has nothing but "auto" (0).
        (Category::Vehicle, Of(Category::Static))
        | (Category::Ship, Of(Category::Plane | Category::Helicopter)) => return Vec::new(),
        (_, Of(Category::Plane)) => format!("{against_air} decoys"),
        (_, Of(Category::Helicopter)) => against_air.to_owned(),
        (Category::Vehicle, Of(Category::Vehicle)) => format!("{shells} asm atgm standard_asm"),
        (Category::Vehicle, Of(Category::Ship)) => format!("{shells} asm atgm antiship"),
        (Category::Vehicle, _) => format!("{shells} asm atgm cruise_missiles"),
        (Category::Ship, Of(Category::Vehicle)) => format!("{shells} standard_asm"),
        (Category::Ship, Of(Category::Ship)) => format!("{shells} torpedoes asm antiship"),
        (Category::Ship, Point | Runway) => format!("{shells} cruise_missiles"),
        _ if main_task == Some("Pinpoint Strike") => precise.to_owned(),
        (_, Runway) => "unguided heavy_rockets bombs iron_bombs cluster_bombs \
                        illumination_bombs guided guided_bombs asm standard_asm cruise_missiles"
            .to_owned(),
        _ if main_task == Some("AFAC") => format!(
            "{surface} smoke_rockets illumination_rockets guided guided_bombs missiles asm atgm \
             standard_asm arm antiship cruise_missiles aam aam_short aam_medium aam_long"
        ),
        (_, Of(Category::Vehicle)) => {
            format!("{surface} guided guided_bombs asm atgm standard_asm arm decoys")
        }
        (_, Of(Category::Ship)) => format!(
            "{surface} torpedoes guided guided_bombs asm atgm standard_asm arm antiship decoys"
        ),
        (_, Point | Of(_)) => {
            format!("{surface} guided guided_bombs asm atgm standard_asm cruise_missiles decoys")
        }
    };
    WEAPONS
        .iter()
        .map(|w| w.0)
        .filter(|k| list.split_whitespace().any(|x| x == *k))
        .collect()
}

fn weapon_value(key: &str) -> Option<i64> {
    WEAPONS.iter().find(|w| w.0 == key).map(|w| w.2)
}

/// "Auto": everything in the list, as DCS's editor writes it.
fn auto_weapon(by: Category, target: Target, main_task: Option<&str>) -> i64 {
    weapons(by, target, main_task)
        .into_iter()
        .filter_map(weapon_value)
        .fold(0, |a, b| a | b)
}

/// The key of stored flags; none: DCS chooses.
fn weapon_key(value: i64, by: Category, main_task: Option<&str>) -> Option<String> {
    if let Some(w) = WEAPONS.iter().find(|w| w.2 == value) {
        return Some(w.0.to_owned());
    }
    const TARGETS: &[Target] = &[
        Target::Point,
        Target::Runway,
        Target::Of(Category::Plane),
        Target::Of(Category::Helicopter),
        Target::Of(Category::Vehicle),
        Target::Of(Category::Ship),
        Target::Of(Category::Static),
    ];
    // Also with another main task, and the values of older versions.
    let auto = [0, 1_073_741_822, 4_294_967_295].contains(&value)
        || [main_task, None, Some("AFAC"), Some("Pinpoint Strike")]
            .iter()
            .any(|t| TARGETS.iter().any(|x| auto_weapon(by, *x, *t) == value));
    (!auto).then(|| "other".to_owned())
}

/// DCS's classes of targets, each with the one it belongs to.
const CLASSES: &[(&str, &str)] = &[
    ("Air", ""),
    ("Planes", "Air"),
    ("Fighters", "Planes"),
    ("Multirole fighters", "Planes"),
    ("Bombers", "Planes"),
    ("Interceptors", "Planes"),
    ("Helicopters", "Air"),
    ("UAVs", "Air"),
    ("Missile", ""),
    ("Cruise missiles", "Missile"),
    ("Antiship Missiles", "Missile"),
    ("AA Missiles", "Missile"),
    ("AG Missiles", "Missile"),
    ("SA Missiles", "Missile"),
    ("Ground Units", ""),
    ("Infantry", "Ground Units"),
    ("Fortifications", "Ground Units"),
    ("Ground vehicles", "Ground Units"),
    ("Armored vehicles", "Ground vehicles"),
    ("Tanks", "Armored vehicles"),
    ("IFV", "Armored vehicles"),
    ("APC", "Armored vehicles"),
    ("Artillery", "Ground vehicles"),
    ("Unarmed vehicles", "Ground vehicles"),
    ("Air Defence", "Ground Units"),
    ("AAA", "Air Defence"),
    ("SAM related", "Air Defence"),
    ("SR SAM", "SAM related"),
    ("MR SAM", "SAM related"),
    ("LR SAM", "SAM related"),
    ("Naval", ""),
    ("Ships", "Naval"),
    ("Armed ships", "Ships"),
    ("Heavy armed ships", "Armed ships"),
    ("Aircraft Carriers", "Heavy armed ships"),
    ("Cruisers", "Heavy armed ships"),
    ("Destroyers", "Heavy armed ships"),
    ("Frigates", "Heavy armed ships"),
    ("Corvettes", "Heavy armed ships"),
    ("Light armed ships", "Armed ships"),
    ("Unarmed ships", "Ships"),
    ("Submarines", "Naval"),
];

fn within(class: &str, of: &str) -> bool {
    let mut c = class;
    while !c.is_empty() {
        if c == of {
            return true;
        }
        c = CLASSES.iter().find(|x| x.0 == c).map_or("", |x| x.1);
    }
    false
}

/// The classes a group of this main task can look for: the topmost ones,
/// and those DCS starts with.
fn searched(main_task: Option<&str>) -> (&'static [&'static str], &'static [&'static str]) {
    match main_task.unwrap_or("") {
        "SEAD" => (&["Air Defence"], &["Air Defence"]),
        "Antiship Strike" => (&["Naval"], &["Naval"]),
        "CAP" => (&["Air", "Missile"], &["Air"]),
        "Fighter Sweep" => (&["Planes"], &["Planes"]),
        // The only naval class DCS lists here is the light armed ships.
        "CAS" | "AFAC" => (
            &["Helicopters", "Ground Units", "Light armed ships"],
            &["Helicopters", "Ground Units", "Light armed ships"],
        ),
        _ => (&["Air", "Missile", "Ground Units", "Naval"], &["Air"]),
    }
}

fn classes(main_task: Option<&str>) -> Vec<&'static str> {
    let top = searched(main_task).0;
    CLASSES
        .iter()
        .map(|c| c.0)
        .filter(|c| top.iter().any(|t| within(c, t)))
        .collect()
}

/// The main tasks DCS allows an attack with; empty: with any.
fn suited(category: Category, kind: &str) -> Result<&'static [&'static str], String> {
    let plane = category == Category::Plane;
    let air = plane || category == Category::Helicopter;
    Ok(match (kind, category) {
        ("fire_at_point" | "attack_group", Category::Vehicle | Category::Ship)
        | ("attack_unit", Category::Vehicle) => &[],
        ("bombing", _) if plane => &["Ground Attack", "Pinpoint Strike", "Runway Attack", "AFAC"],
        ("bombing", _) if air => &["Ground Attack", "AFAC"],
        ("bombing_runway", _) if plane => &["Runway Attack"],
        ("attack_group" | "attack_unit", _) if plane => {
            &["CAS", "SEAD", "Antiship Strike", "AFAC", "Intercept"]
        }
        ("attack_group" | "attack_unit", _) if air => &["CAS", "SEAD", "Antiship Strike", "AFAC"],
        ("engage_in_zone", _) if plane => &[
            "CAS",
            "SEAD",
            "Antiship Strike",
            "CAP",
            "Fighter Sweep",
            "AFAC",
        ],
        ("engage_in_zone", _) if air => &["CAS", "SEAD", "Antiship Strike", "AFAC"],
        _ => {
            return Err(format!(
                "a {} group cannot have the attack {kind}",
                category.key()
            ));
        }
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct KindView {
    pub key: &'static str,
    pub label: &'static str,
    /// Allowed with the group's main task.
    pub allowed: bool,
    /// The main tasks it is allowed with (empty: any).
    pub needs: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WeaponView {
    pub key: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassView {
    pub name: &'static str,
    /// The class it is part of; empty for the topmost.
    pub part_of: &'static str,
}

/// What can be chosen for a group's attacks.
#[derive(Debug, Clone, Serialize)]
pub struct AttackOptions {
    pub main_task: Option<String>,
    /// The main tasks its type can have (empty: unknown).
    pub main_tasks: Vec<String>,
    pub kinds: Vec<KindView>,
    /// Per target: `point`, `runway`, `plane`, `helicopter`, `vehicle`,
    /// `ship`, `static`.
    pub weapons: std::collections::BTreeMap<&'static str, Vec<WeaponView>>,
    pub targets: Vec<ClassView>,
    pub default_targets: Vec<&'static str>,
}

pub fn options(
    category: Category,
    main_task: Option<&str>,
    main_tasks: Vec<String>,
) -> AttackOptions {
    let kinds = KINDS
        .iter()
        .filter_map(|k| {
            let needs = suited(category, k.0).ok()?;
            Some(KindView {
                key: k.0,
                label: k.2,
                allowed: allows(needs, main_task),
                needs: needs.to_vec(),
            })
        })
        .collect();
    let targets = [
        ("point", Target::Point),
        ("runway", Target::Runway),
        ("plane", Target::Of(Category::Plane)),
        ("helicopter", Target::Of(Category::Helicopter)),
        ("vehicle", Target::Of(Category::Vehicle)),
        ("ship", Target::Of(Category::Ship)),
        ("static", Target::Of(Category::Static)),
    ];
    let weapons = targets
        .into_iter()
        .map(|(name, t)| {
            let keys = weapons(category, t, main_task);
            let views = WEAPONS
                .iter()
                .filter(|w| keys.contains(&w.0))
                .map(|w| WeaponView {
                    key: w.0,
                    label: w.1,
                })
                .collect();
            (name, views)
        })
        .collect();
    let names = classes(main_task);
    AttackOptions {
        main_task: main_task.map(str::to_owned),
        main_tasks,
        kinds,
        weapons,
        targets: CLASSES
            .iter()
            .filter(|c| names.contains(&c.0))
            .map(|c| ClassView {
                name: c.0,
                part_of: if names.contains(&c.1) { c.1 } else { "" },
            })
            .collect(),
        default_targets: searched(main_task).1.to_vec(),
    }
}

fn allows(needs: &[&str], main_task: Option<&str>) -> bool {
    needs.is_empty() || main_task.is_some_and(|t| needs.contains(&t))
}

/// The attack task itself, also inside one with conditions.
fn inner(task: &Table) -> Option<(&Table, &'static str)> {
    let plain = match id(task)? {
        "ControlledTask" => table(table(task, "params")?, "task")?,
        _ => task,
    };
    let kind = KINDS.iter().find(|k| Some(k.1) == id(plain))?;
    Some((plain, kind.0))
}

pub(crate) fn is_attack(task: &Table) -> bool {
    inner(task).is_some()
}

pub fn at_waypoint(category: Category, main_task: Option<&str>, p: &Waypoint) -> Vec<AttackView> {
    let list = tasks(p).into_iter().flat_map(Table::sequence);
    list.enumerate()
        .filter_map(|(entry, t)| {
            let task = t.as_table()?;
            let (plain, kind) = inner(task)?;
            let none = Table::default();
            let params = table(plain, "params").unwrap_or(&none);
            let num = |k: &str| params.get(k).and_then(Value::as_f64);
            let int = |k: &str| params.get(k).and_then(Value::as_i64);
            let flag = |k: &str| params.get(k).and_then(Value::as_bool) == Some(true);
            let text = |k: &str| params.get(k).and_then(Value::as_str).map(str::to_owned);
            let bombs = !matches!(kind, "engage_in_zone" | "fire_at_point");
            let attack = Attack {
                kind: kind.to_owned(),
                east: num("y"),
                north: num("x"),
                radius: num("zoneRadius"),
                airbase: int("runwayId"),
                target_group: int("groupId"),
                target_unit: int("unitId"),
                weapon: num("weaponType")
                    .and_then(|v| weapon_key(v as i64, category, main_task))
                    .filter(|_| kind != "engage_in_zone"),
                expend: text("expend").filter(|e| bombs && e != "Auto"),
                passes: int("attackQty").filter(|_| bombs && flag("attackQtyLimit")),
                group_attack: flag("groupAttack"),
                direction: num("direction")
                    .filter(|_| flag("directionEnabled"))
                    .map(|r| r.to_degrees().rem_euclid(360.0)),
                altitude: num("altitude").filter(|_| flag("altitudeEnabled")),
                dive: text("attackType").as_deref() == Some("Dive"),
                targets: table(params, "targetTypes")
                    .into_iter()
                    .flat_map(Table::sequence)
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
                rounds: int("expendQty").filter(|_| flag("expendQtyEnabled")),
            };
            Some(AttackView {
                entry,
                attack,
                enabled: enabled(task),
                conditional: id(task) == Some("ControlledTask"),
                unsuited: !suited(category, kind).is_ok_and(|n| allows(n, main_task)),
            })
        })
        .collect()
}

const EXPEND: &[(&str, Option<f64>)] = &[
    ("One", None),
    ("Two", None),
    ("Four", None),
    ("Quarter", Some(0.25)),
    ("Half", Some(0.5)),
    ("All", Some(1.0)),
];

fn list(names: &[&str]) -> Value {
    Value::Table(Table::from_sequence(
        names.iter().map(|n| Value::Str((*n).to_owned())),
    ))
}

/// Writes `a` into the task's parameters; others stay.
fn write(
    params: &mut Table,
    a: &Attack,
    category: Category,
    main_task: Option<&str>,
    target: Target,
    alt: Option<f64>,
) -> Result<(), String> {
    let range = |v: f64, min: f64, max: f64, what: &str| {
        if (min..=max).contains(&v) {
            Ok(())
        } else {
            Err(format!("{what} must be from {min} to {max}, not {v}"))
        }
    };
    let mut put = |k: &str, v: Value| {
        params.insert(k, v);
    };
    let kind = a.kind.as_str();
    if matches!(kind, "bombing" | "engage_in_zone" | "fire_at_point") {
        let (Some(e), Some(n)) = (a.east, a.north) else {
            return Err("the target needs a position: east and north".to_owned());
        };
        range(e, -1e7, 1e7, "east")?;
        range(n, -1e7, 1e7, "north")?;
        put("x", Value::number(n));
        put("y", Value::number(e));
    }
    match kind {
        "engage_in_zone" => {
            let radius = a.radius.unwrap_or(5000.0);
            range(radius, 1.0, 500_000.0, "the radius (m)")?;
            let (known, start) = (classes(main_task), searched(main_task).1);
            let mut names = Vec::new();
            for t in &a.targets {
                let name = known.iter().find(|k| k.eq_ignore_ascii_case(t.trim()));
                names.push(*name.ok_or_else(|| {
                    format!(
                        "with main task {} targets are {}, not {t}",
                        main_task.unwrap_or("none"),
                        known.join(", ")
                    )
                })?);
            }
            if names.is_empty() {
                names = start.to_vec();
            }
            // What was not chosen, as the smallest classes.
            let parent = |c: &str| CLASSES.iter().any(|x| x.1 == c);
            let not: Vec<&str> = known
                .iter()
                .copied()
                .filter(|c| !parent(c) && !names.iter().any(|n| within(c, n)))
                .collect();
            let text: String = names.iter().map(|n| format!("{n};")).collect();
            put("zoneRadius", Value::number(radius));
            put("targetTypes", list(&names));
            put("noTargetTypes", list(&not));
            put("value", Value::Str(text));
            if params.get("priority").is_none() {
                params.insert("priority", Value::Int(0));
            }
            return Ok(());
        }
        "bombing_runway" => {
            let base = a
                .airbase
                .ok_or("the runway needs its airfield (`airbase`)")?;
            put("runwayId", Value::Int(base));
        }
        "attack_group" => {
            let g = a.target_group.ok_or("the target group is missing")?;
            put("groupId", Value::Int(g));
        }
        "attack_unit" => {
            let u = a.target_unit.ok_or("the target unit is missing")?;
            put("unitId", Value::Int(u));
        }
        _ => {}
    }
    let offered = weapons(category, target, main_task);
    match a.weapon.as_deref() {
        None | Some("auto") => put(
            "weaponType",
            Value::Int(auto_weapon(category, target, main_task)),
        ),
        Some("other") => {}
        Some(w) if offered.contains(&w) => {
            put("weaponType", Value::Int(weapon_value(w).unwrap_or(0)));
        }
        Some(w) => {
            return Err(format!(
                "weapon {w} is none of those for this target: auto, {}",
                offered.join(", ")
            ));
        }
    }
    if kind == "fire_at_point" {
        let radius = a.radius.unwrap_or(0.0);
        range(radius, 0.0, 1000.0, "the radius (m)")?;
        put("zoneRadius", Value::number(radius));
        put("expendQtyEnabled", Value::Bool(a.rounds.is_some()));
        let rounds = a.rounds.unwrap_or(1);
        range(rounds as f64, 1.0, 1000.0, "the number of rounds")?;
        put("expendQty", Value::Int(rounds));
        for (k, v) in [
            ("templateId", Value::Str(String::new())),
            ("alt_type", Value::Int(1)),
        ] {
            if params.get(k).is_none() {
                params.insert(k, v);
            }
        }
        return Ok(());
    }
    let passes = a.passes.unwrap_or(1);
    range(passes as f64, 1.0, 1000.0, "the number of passes")?;
    let expend = a.expend.as_deref().filter(|e| *e != "Auto");
    if let Some(e) = expend {
        let (_, part) = EXPEND.iter().find(|x| x.0 == e).ok_or_else(|| {
            let names: Vec<&str> = EXPEND.iter().map(|x| x.0).collect();
            format!("expend is Auto or one of {}", names.join(", "))
        })?;
        if matches!(a.weapon.as_deref(), None | Some("auto")) {
            return Err(
                "how much to release can only be chosen together with a weapon, e.g. bombs"
                    .to_owned(),
            );
        }
        if part.is_some_and(|p| p * passes as f64 > 1.0) {
            return Err(format!("{passes} passes with {e} each are more than all"));
        }
    }
    put("expend", Value::Str(expend.unwrap_or("Auto").to_owned()));
    put("attackQtyLimit", Value::Bool(a.passes.is_some()));
    put("attackQty", Value::Int(passes));
    put("groupAttack", Value::Bool(a.group_attack));
    put("directionEnabled", Value::Bool(a.direction.is_some()));
    let from = a.direction.unwrap_or(0.0);
    range(from, -360.0, 360.0, "the direction")?;
    put(
        "direction",
        Value::number(from.rem_euclid(360.0).to_radians()),
    );
    if a.altitude.is_some() && category != Category::Plane {
        return Err("only planes have an attack altitude".to_owned());
    }
    put("altitudeEnabled", Value::Bool(a.altitude.is_some()));
    if let Some(h) = a.altitude {
        range(h, 0.0, 30_000.0, "the altitude (m)")?;
        put("altitude", Value::number(h));
        put("altitudeEdited", Value::Bool(true));
    } else if category == Category::Plane {
        params.remove("altitudeEdited");
        if let Some(h) = alt {
            params.insert("altitude", Value::number(h));
        }
    }
    if a.dive {
        if kind != "bombing" {
            return Err("only bombing can be a dive attack".to_owned());
        }
        params.insert("attackType", Value::Str("Dive".to_owned()));
    } else if params.get("attackType").and_then(Value::as_str) == Some("Dive") {
        params.remove("attackType");
    }
    Ok(())
}

/// Adds an attack to the waypoint (no `entry`), changes the one at `entry`,
/// or removes that (no `attack`). `target`: what is attacked.
pub fn set(
    category: Category,
    main_task: Option<&str>,
    p: &mut Waypoint,
    entry: Option<usize>,
    attack: Option<&Attack>,
    target: Target,
) -> Result<(), String> {
    let alt = p.alt;
    let old = tasks(p)
        .and_then(|l| l.sequence().nth(entry?)?.as_table())
        .and_then(inner)
        .map(|x| x.1);
    if entry.is_some() && old.is_none() {
        return Err("there is no attack at this place of the task list".to_owned());
    }
    let Some(a) = attack else {
        let at = entry.ok_or("which attack? give its entry")?;
        let list = tasks_mut(p)?;
        let mut all: Vec<Value> = list.sequence().cloned().collect();
        all.remove(at);
        *list = renumber(all);
        return Ok(());
    };
    let kind = KINDS.iter().find(|k| k.0 == a.kind).ok_or_else(|| {
        let names: Vec<&str> = KINDS.iter().map(|k| k.0).collect();
        format!("the kind of attack is one of {}", names.join(", "))
    })?;
    let needs = suited(category, kind.0)?;
    if !allows(needs, main_task) {
        return Err(format!(
            "DCS allows {} only with main task {}; this group has {}. Change its main task first",
            kind.0,
            needs.join(" or "),
            main_task.unwrap_or("none")
        ));
    }
    if let Some(at) = entry {
        if old != Some(kind.0) {
            return Err(
                "the kind of an attack cannot change: remove it and add another".to_owned(),
            );
        }
        let list = tasks_mut(p)?;
        let task = list
            .get_mut(at as i64 + 1)
            .and_then(Value::as_table_mut)
            .ok_or("no such entry")?;
        let plain = if id(task) == Some("ControlledTask") {
            table_mut(task, "params").and_then(|t| table_mut(t, "task"))
        } else {
            Some(task)
        }
        .ok_or("the attack has an unusual form: change it in the DCS editor")?;
        if table(plain, "params").is_none() {
            plain.insert("params", Value::Table(Table::default()));
        }
        let params = table_mut(plain, "params").ok_or("no parameters")?;
        return write(params, a, category, main_task, target, alt);
    }
    if a.weapon.as_deref() == Some("other") {
        return Err("choose a weapon".to_owned());
    }
    let mut params = Table::default();
    write(&mut params, a, category, main_task, target, alt)?;
    let mut task = Table::default();
    task.insert("id", Value::Str(kind.1.to_owned()));
    task.insert("number", Value::Int(0));
    task.insert("auto", Value::Bool(false));
    task.insert("enabled", Value::Bool(true));
    task.insert("params", Value::Table(params));
    // Before an orbit: what comes after one waits for its end.
    let at = crate::orbit::entry(p);
    let list = tasks_mut(p)?;
    let mut all: Vec<Value> = list.sequence().cloned().collect();
    all.insert(at.unwrap_or(all.len()), Value::Table(task));
    *list = renumber(all);
    Ok(())
}

/// The task DCS gives a group for its main task: id, key, target classes.
type Role = (&'static str, &'static str, &'static [&'static str]);

fn role(main_task: &str) -> Option<Role> {
    Some(match main_task {
        "CAP" => ("EngageTargets", "CAP", &["Air"]),
        "CAS" => (
            "EngageTargets",
            "CAS",
            &["Helicopters", "Ground Units", "Light armed ships"],
        ),
        "SEAD" => ("EngageTargets", "SEAD", &["Air Defence"]),
        "Antiship Strike" => ("EngageTargets", "AntiShip", &["Ships"]),
        "Fighter Sweep" => ("EngageTargets", "FighterSweep", &["Planes"]),
        "AWACS" => ("AWACS", "", &[]),
        "Refueling" => ("Tanker", "", &[]),
        _ => return None,
    })
}

/// Whether the group has the task its main task lives from (or needs none):
/// a CAP flight without it does not look for targets.
pub fn has_role(main_task: Option<&str>, points: &[Waypoint]) -> bool {
    let Some((want, ..)) = main_task.and_then(role) else {
        return true;
    };
    let is = |t: &Table| {
        id(t) == Some(want) || (want == "EngageTargets" && id(t) == Some("EngageTargetsInZone"))
    };
    points
        .iter()
        .filter_map(tasks)
        .flat_map(Table::sequence)
        .filter_map(Value::as_table)
        .any(|t| {
            let plain = table(t, "params").and_then(|p| table(p, "task"));
            is(t) || plain.is_some_and(is)
        })
}

/// Adds that task to the first waypoint, if it is missing.
pub(crate) fn add_role(main_task: Option<&str>, points: &mut [Waypoint]) -> Result<(), String> {
    if has_role(main_task, points) {
        return Ok(());
    }
    let (Some((name, key, types)), Some(p)) = (main_task.and_then(role), points.first_mut()) else {
        return Ok(());
    };
    let mut params = Table::default();
    if !types.is_empty() {
        params.insert("targetTypes", list(types));
        params.insert("priority", Value::Int(0));
    }
    let mut task = Table::default();
    task.insert("id", Value::Str(name.to_owned()));
    if !key.is_empty() {
        task.insert("key", Value::Str(key.to_owned()));
    }
    task.insert("number", Value::Int(1));
    task.insert("auto", Value::Bool(true));
    task.insert("enabled", Value::Bool(true));
    task.insert("params", Value::Table(params));
    let list = tasks_mut(p)?;
    let mut all = vec![Value::Table(task)];
    all.extend(list.sequence().cloned());
    *list = renumber(all);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLANE: Category = Category::Plane;
    const STRIKE: Option<&str> = Some("Ground Attack");

    fn waypoint(tasks: &str) -> Waypoint {
        let src = format!(
            r#"{{ x = 0, y = 0, alt = 6000, speed = 200,
                 task = {{ id = "ComboTask", params = {{ tasks = {{ {tasks} }} }} }} }}"#
        );
        let v = dcs_lua::parse_value(&src).unwrap();
        Waypoint::from_table(v.as_table().unwrap().clone()).unwrap()
    }

    fn same(p: &Waypoint, want: &str) {
        let want = dcs_lua::parse_value(&format!("{{ {want} }}")).unwrap();
        let got = Value::Table(tasks(p).unwrap().clone());
        assert!(got.semantic_eq(&want), "{}", dcs_lua::write_value(&got));
    }

    fn at(kind: &str) -> Attack {
        Attack {
            kind: kind.to_owned(),
            east: Some(20.0),
            north: Some(10.0),
            ..Attack::default()
        }
    }

    #[test]
    fn weapon_flags() {
        // As DCS's editor adds them up.
        let all = |keys: &str| {
            keys.split(' ')
                .map(|k| weapon_value(k).unwrap())
                .fold(0, |a, b| a | b)
        };
        assert_eq!(
            auto_weapon(PLANE, Target::Point, STRIKE),
            all(
                "unguided guns rockets bombs guided guided_bombs asm atgm standard_asm cruise_missiles decoys"
            )
        );
        assert_eq!(
            auto_weapon(PLANE, Target::Point, Some("Pinpoint Strike")),
            14 + 1_835_008 + 32_768 + 65_536 + 2_097_152
        );
        assert_eq!(weapon_key(2032, PLANE, STRIKE).as_deref(), Some("bombs"));
        assert_eq!(weapon_key(4_294_967_295, PLANE, STRIKE), None);
        assert_eq!(weapon_key(3, PLANE, STRIKE).as_deref(), Some("other"));
        // One class, but all DCS has against helicopters... is not one.
        let heli = auto_weapon(PLANE, Target::Of(Category::Helicopter), Some("CAP"));
        assert_eq!(weapon_key(heli, PLANE, Some("CAP")), None);
    }

    /// Our lists and values are those of DCS's editor. Runs where the variable
    /// `DCS_DIR` names a DCS installation.
    #[test]
    fn weapon_lists_are_those_of_dcs() {
        let Some(dir) = std::env::var_os("DCS_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir).join("MissionEditor/modules");
        let read = |f: &str| std::fs::read(dir.join(f));
        let db = read("me_action_db.lua").unwrap();
        let panels = read("me_action_param_panels.lua").unwrap();
        let db = String::from_utf8_lossy(&db).into_owned();
        let panels = String::from_utf8_lossy(&panels).into_owned();
        // DCS's name of a weapon -> its flags.
        let flags = |name: &str| -> i64 {
            let line = db.lines().find(|l| {
                let l = l.trim_start();
                l.starts_with(name) && l.contains("weaponItem(") && !l.starts_with("--")
            });
            let v = line.unwrap().split(',').nth(1).unwrap();
            let v = v.trim().trim_end_matches(')').trim();
            v.parse().unwrap_or_else(|_| {
                let def = format!("local {v} = ");
                let l = db.lines().find(|l| l.starts_with(&def)).unwrap();
                let l = l[def.len()..].split("--").next().unwrap();
                l.trim().parse().unwrap()
            })
        };
        let start = panels.find("local airborneUnitWeapon").unwrap();
        let split = start + panels[start..].find("local weapon = {").unwrap();
        let end = split
            + panels[split..]
                .find("local function getWeaponItems")
                .unwrap();
        // The set of flags of `path` in one of the two tables.
        let set = |table: &str, path: &[&str]| -> Vec<i64> {
            let mut at = 0;
            for (i, p) in path.iter().enumerate() {
                let key = format!("\n{}['{p}'] = {{", "\t".repeat(i + 2));
                at += table[at..].find(&key).unwrap() + 1;
            }
            let rest = &table[at..];
            let from = rest.find("['Default']").unwrap();
            let rest = &rest[from..];
            let to = rest[3..].find("[\'").map_or(rest.len(), |x| x + 3);
            let mut out: Vec<i64> = rest[..to]
                .lines()
                .map(|l| l.split("--").next().unwrap())
                .flat_map(|l| l.split("weaponTable.").skip(1))
                .map(|w| {
                    let end = w.find(|c: char| !c.is_alphanumeric() && c != '_');
                    flags(&w[..end.unwrap_or(w.len())])
                })
                .collect();
            out.sort_unstable();
            out.dedup();
            out
        };
        let ours = |by, target| {
            let keys = weapons(by, target, None).into_iter();
            let mut v: Vec<i64> = keys.filter_map(weapon_value).collect();
            v.sort_unstable();
            v
        };
        let (air, ground) = (&panels[start..split], &panels[split..end]);
        for (name, t) in [
            ("plane", Target::Of(Category::Plane)),
            ("helicopter", Target::Of(Category::Helicopter)),
            ("vehicle", Target::Of(Category::Vehicle)),
            ("ship", Target::Of(Category::Ship)),
            ("static", Target::Of(Category::Static)),
            ("point", Target::Point),
            ("runway", Target::Runway),
        ] {
            assert_eq!(ours(PLANE, t), set(air, &[name]), "aircraft against {name}");
        }
        for (by, key) in [(Category::Vehicle, "vehicle"), (Category::Ship, "ship")] {
            for (name, t) in [
                ("vehicle", Target::Of(Category::Vehicle)),
                ("ship", Target::Of(Category::Ship)),
                ("point", Target::Point),
            ] {
                assert_eq!(
                    ours(by, t),
                    set(ground, &[key, name]),
                    "{key} against {name}"
                );
            }
        }
    }

    #[test]
    fn bombs() {
        let orbit = r#"{ number = 1, auto = false, enabled = true, id = "Orbit", params = {} }"#;
        let mut p = waypoint(orbit);
        let mut a = at("bombing");
        let e = set(PLANE, Some("CAS"), &mut p, None, Some(&a), Target::Point).unwrap_err();
        assert!(e.contains("Ground Attack") && e.contains("CAS"), "{e}");
        a.expend = Some("All".into());
        assert!(set(PLANE, STRIKE, &mut p, None, Some(&a), Target::Point).is_err());
        a.weapon = Some("iron_bombs".into());
        a.passes = Some(2);
        assert!(set(PLANE, STRIKE, &mut p, None, Some(&a), Target::Point).is_err());
        a.passes = Some(1);
        a.direction = Some(90.0);
        set(PLANE, STRIKE, &mut p, None, Some(&a), Target::Point).unwrap();
        let bombing = |extra: &str| {
            format!(
                r#"{{ number = 1, auto = false, enabled = true, id = "Bombing", params = {{
                     x = 10, y = 20, weaponType = 240, expend = "All", attackQtyLimit = true,
                     attackQty = 1, groupAttack = false, directionEnabled = true,
                     direction = {}, {extra} }} }}"#,
                90f64.to_radians()
            )
        };
        let after = orbit.replace("number = 1", "number = 2");
        let plain = bombing("altitudeEnabled = false, altitude = 6000");
        same(&p, &format!("{plain}, {after}"));

        let v = at_waypoint(PLANE, STRIKE, &p);
        assert_eq!((v.len(), v[0].entry, v[0].unsuited), (1, 0, false));
        assert!((v[0].attack.direction.unwrap() - 90.0).abs() < 1e-9);
        assert!(at_waypoint(PLANE, Some("CAP"), &p)[0].unsuited);
        a.dive = true;
        a.altitude = Some(3000.0);
        set(PLANE, STRIKE, &mut p, Some(0), Some(&a), Target::Point).unwrap();
        let dive = r#"altitudeEnabled = true, altitudeEdited = true, altitude = 3000, attackType = "Dive""#;
        same(&p, &format!("{}, {after}", bombing(dive)));
        a.dive = false;
        a.altitude = None;
        set(PLANE, STRIKE, &mut p, Some(0), Some(&a), Target::Point).unwrap();
        same(&p, &format!("{plain}, {after}"));
        // Not the orbit's place, nor another kind.
        assert!(set(PLANE, STRIKE, &mut p, Some(1), None, Target::Point).is_err());
        let runway = Some("Runway Attack");
        let mut r = at("bombing_runway");
        r.airbase = Some(5);
        assert!(set(PLANE, runway, &mut p, Some(0), Some(&r), Target::Runway).is_err());
        set(PLANE, STRIKE, &mut p, Some(0), None, Target::Point).unwrap();
        same(&p, orbit);
    }

    #[test]
    fn zones() {
        let mut p = waypoint("");
        let mut a = at("engage_in_zone");
        a.targets = vec!["ground vehicles".into()];
        set(PLANE, Some("CAS"), &mut p, None, Some(&a), Target::Point).unwrap();
        // As in a mission from DCS's editor.
        same(
            &p,
            r#"{ number = 1, auto = false, enabled = true, id = "EngageTargetsInZone", params = {
                 x = 10, y = 20, zoneRadius = 5000, priority = 0, value = "Ground vehicles;",
                 targetTypes = { "Ground vehicles" },
                 noTargetTypes = { "Helicopters", "Infantry", "Fortifications", "AAA", "SR SAM",
                   "MR SAM", "LR SAM", "Light armed ships" } } }"#,
        );
        a.targets = vec!["Planes".into()];
        assert!(set(PLANE, Some("CAS"), &mut p, Some(0), Some(&a), Target::Point).is_err());
        a.targets.clear();
        a.radius = Some(20_000.0);
        set(PLANE, Some("CAP"), &mut p, Some(0), Some(&a), Target::Point).unwrap();
        let v = at_waypoint(PLANE, Some("CAP"), &p).remove(0).attack;
        assert_eq!((v.targets, v.radius), (vec!["Air".into()], Some(20_000.0)));
        assert!(v.weapon.is_none());
    }

    #[test]
    fn artillery() {
        let mut p = waypoint("");
        let mut a = at("fire_at_point");
        a.rounds = Some(20);
        a.radius = Some(100.0);
        assert!(set(PLANE, STRIKE, &mut p, None, Some(&a), Target::Point).is_err());
        let gun = Category::Vehicle;
        set(
            gun,
            Some("Ground Nothing"),
            &mut p,
            None,
            Some(&a),
            Target::Point,
        )
        .unwrap();
        let auto = auto_weapon(gun, Target::Point, None);
        same(
            &p,
            &format!(
                r#"{{ number = 1, auto = false, enabled = true, id = "FireAtPoint", params = {{
                     x = 10, y = 20, zoneRadius = 100, weaponType = {auto}, templateId = "",
                     alt_type = 1, expendQtyEnabled = true, expendQty = 20 }} }}"#
            ),
        );
        let v = at_waypoint(gun, None, &p).remove(0).attack;
        assert_eq!((v.rounds, v.weapon), (Some(20), None));
    }

    #[test]
    fn main_tasks() {
        let mut p = [waypoint(
            r#"{ number = 1, auto = false, enabled = true, id = "Orbit", params = {} }"#,
        )];
        assert!(has_role(Some("Ground Attack"), &p));
        assert!(!has_role(Some("CAP"), &p));
        add_role(Some("CAP"), &mut p).unwrap();
        add_role(Some("CAP"), &mut p).unwrap();
        same(
            &p[0],
            r#"{ number = 1, auto = true, enabled = true, id = "EngageTargets", key = "CAP",
                 params = { targetTypes = { "Air" }, priority = 0 } },
               { number = 2, auto = false, enabled = true, id = "Orbit", params = {} }"#,
        );
    }
}

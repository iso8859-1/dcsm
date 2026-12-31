//! Fuel, countermeasures and weapons of aircraft. What each pylon takes
//! comes from DCS's unit database, as the dcsm hook exported it
//! (`weapons.lua` in the terrain cache); ready-made loadouts come from the
//! payload files in the DCS folders, also the user's own. Rules between
//! pylons work as in the DCS mission editor (`me_loadout.lua`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use dcs_lua::{Key, Table, Value};
use dcs_model::{Category, Unit};
use serde::{Deserialize, Serialize};

/// A unit's payload.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Payload {
    /// Internal fuel in kg.
    pub fuel: Option<f64>,
    pub chaff: Option<i64>,
    pub flare: Option<i64>,
    /// Percent.
    pub gun: Option<i64>,
    pub ammo_type: Option<i64>,
    /// DCS's weapon id (CLSID) per pylon number.
    pub pylons: BTreeMap<i64, String>,
}

/// What to change of a payload; unset fields stay.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PayloadChange {
    /// Everything as this unit of the group has it.
    pub copy_from: Option<usize>,
    /// Empty all pylons first.
    pub clear: bool,
    /// A ready-made loadout by name: replaces all pylons.
    pub preset: Option<String>,
    /// Per pylon number: the weapon's id, or null for nothing.
    pub pylons: BTreeMap<i64, Option<String>>,
    pub fuel: Option<f64>,
    pub chaff: Option<i64>,
    pub flare: Option<i64>,
    pub gun: Option<i64>,
    pub ammo_type: Option<i64>,
}

/// A pylon another one's weapon needs, or excludes.
#[derive(Debug, Clone)]
struct Rule {
    station: i64,
    /// The weapons meant; `None`: any.
    loadout: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
struct Launcher {
    id: String,
    /// Added to the weapon's weight on this pylon, kg.
    mass: f64,
    required: Vec<Rule>,
    forbidden: Vec<Rule>,
}

#[derive(Debug, Clone)]
struct Pylon {
    number: i64,
    order: i64,
    name: Option<String>,
    mass: f64,
    launchers: Vec<Launcher>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Charge {
    /// Counts this much of the shared total.
    pub size: i64,
    pub step: i64,
}

/// The parts of a type that have nothing to do with pylons.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AircraftData {
    /// kg.
    pub empty_weight: Option<f64>,
    pub max_weight: Option<f64>,
    pub max_fuel: Option<f64>,
    #[serde(skip)]
    ammo_weight: f64,
    pub gun: bool,
    /// Kinds of gun ammunition, numbered from 1 (`ammo_type`).
    pub ammo_types: Vec<String>,
    /// Chaff and flares together, in charges.
    pub charges: Option<i64>,
    pub chaff: Option<Charge>,
    pub flare: Option<Charge>,
}

#[derive(Debug, Clone)]
struct Aircraft {
    data: AircraftData,
    pylons: Vec<Pylon>,
}

/// A weapon, pod or tank as it hangs on a pylon.
#[derive(Debug, Clone, Serialize)]
pub struct Store {
    pub id: String,
    pub name: String,
    pub category: String,
    /// kg.
    pub weight: f64,
    /// Fuel inside, kg.
    pub fuel: f64,
    /// Takes the pylon itself off.
    pub clean: bool,
}

/// A ready-made loadout.
#[derive(Debug, Clone)]
pub struct Preset {
    name: String,
    /// From the user's own files.
    own: bool,
    tasks: Vec<i64>,
    /// Per pylon: weapon id and its settings (fuzes, laser code), if any.
    pylons: BTreeMap<i64, (String, Option<Value>)>,
}

#[derive(Debug, Default)]
pub struct Weapons {
    types: HashMap<String, Aircraft>,
    stores: HashMap<String, Store>,
    tasks: HashMap<i64, String>,
    /// By aircraft type.
    pub presets: HashMap<String, Vec<Preset>>,
}

#[derive(Debug, Serialize)]
pub struct PylonView {
    pub number: i64,
    pub name: String,
    /// Ids of what it takes.
    pub stores: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct PresetView {
    pub name: String,
    pub own: bool,
    /// Main tasks it is meant for.
    pub tasks: Vec<String>,
    pub pylons: BTreeMap<i64, String>,
}

/// What an aircraft type can carry.
#[derive(Debug, Serialize)]
pub struct LoadoutOptions {
    /// Whether DCS's list has the type; else only `presets` are known.
    pub known: bool,
    pub data: Option<AircraftData>,
    /// In the order of the DCS mission editor.
    pub pylons: Vec<PylonView>,
    /// All weapons `pylons` and `presets` name, as far as known.
    pub stores: BTreeMap<String, Store>,
    pub presets: Vec<PresetView>,
}

/// kg.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Weight {
    pub total: f64,
    pub max: Option<f64>,
    /// Pylons, weapons, pods, empty tanks.
    pub stores: f64,
    /// Internal and in tanks.
    pub fuel: f64,
}

fn num(t: &Table, key: &str) -> Option<f64> {
    match t.get(key)? {
        // The DCS editor writes fuel as text now and then.
        Value::Str(s) => s.trim().parse().ok(),
        v => v.as_f64(),
    }
}

fn int(t: &Table, key: &str) -> Option<i64> {
    num(t, key).map(|v| v.round() as i64)
}

fn text(t: &Table, key: &str) -> Option<String> {
    t.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn table<'a>(t: &'a Table, key: &str) -> Option<&'a Table> {
    t.get(key).and_then(Value::as_table)
}

/// The tables in a list.
fn tables<'a>(t: &'a Table, key: &str) -> impl Iterator<Item = &'a Table> {
    table(t, key)
        .into_iter()
        .flat_map(|l| l.iter().filter_map(|(_, v)| v.as_table()))
}

fn strings(t: &Table, key: &str) -> Option<Vec<String>> {
    let l = table(t, key)?.iter();
    Some(
        l.filter_map(|(_, v)| v.as_str().map(str::to_owned))
            .collect(),
    )
}

fn pylons_of(payload: &Table) -> BTreeMap<i64, String> {
    table(payload, "pylons")
        .into_iter()
        .flat_map(Table::iter)
        .filter_map(|(k, v)| match k {
            Key::Int(n) => Some((*n, text(v.as_table()?, "CLSID")?)),
            _ => None,
        })
        .collect()
}

pub fn payload_of(category: Category, unit: &Unit) -> Option<Payload> {
    if !matches!(category, Category::Plane | Category::Helicopter) {
        return None;
    }
    let p = unit.extra.get("payload")?.as_table()?;
    Some(Payload {
        fuel: num(p, "fuel"),
        chaff: int(p, "chaff"),
        flare: int(p, "flare"),
        gun: int(p, "gun"),
        ammo_type: int(p, "ammo_type"),
        pylons: pylons_of(p),
    })
}

impl Weapons {
    /// From the cache's `weapons` table (empty without one).
    pub fn from_table(t: &Table) -> Weapons {
        let rules = |l: &Table, key: &str| -> Vec<Rule> {
            tables(l, key)
                .filter_map(|r| {
                    Some(Rule {
                        station: int(r, "station")?,
                        loadout: strings(r, "loadout"),
                    })
                })
                .collect()
        };
        let charge = |d: &Table, key: &str| {
            table(d, key).map(|c| Charge {
                size: int(c, "size").unwrap_or(1).max(1),
                step: int(c, "step").unwrap_or(1).max(1),
            })
        };
        let types = table(t, "types").into_iter().flat_map(Table::iter);
        let types = types.filter_map(|(k, v)| {
            let (Key::Str(name), v) = (k, v.as_table()?) else {
                return None;
            };
            let none = Table::new();
            let d = table(v, "data").unwrap_or(&none);
            let mut pylons: Vec<Pylon> = tables(v, "pylons")
                .filter_map(|p| {
                    let number = int(p, "number")?;
                    let launchers = tables(p, "stores").filter_map(|l| {
                        Some(Launcher {
                            id: text(l, "id")?,
                            mass: num(l, "mass").unwrap_or(0.0),
                            required: rules(l, "required"),
                            forbidden: rules(l, "forbidden"),
                        })
                    });
                    Some(Pylon {
                        number,
                        order: int(p, "order").unwrap_or(number),
                        name: text(p, "name"),
                        mass: num(p, "mass").unwrap_or(0.0),
                        launchers: launchers.collect(),
                    })
                })
                .collect();
            pylons.sort_by_key(|p| (p.order, p.number));
            let data = AircraftData {
                empty_weight: num(d, "empty"),
                max_weight: num(d, "max"),
                max_fuel: num(d, "fuel"),
                ammo_weight: num(d, "ammo").unwrap_or(0.0),
                gun: d.get("gun").and_then(Value::as_bool).unwrap_or(false),
                ammo_types: strings(d, "ammo_types").unwrap_or_default(),
                charges: int(d, "charges"),
                chaff: charge(d, "chaff"),
                flare: charge(d, "flare"),
            };
            Some((name.clone(), Aircraft { data, pylons }))
        });
        let stores = table(t, "stores").into_iter().flat_map(Table::iter);
        let stores = stores.filter_map(|(k, v)| {
            let (Key::Str(id), v) = (k, v.as_table()?) else {
                return None;
            };
            let weight = num(v, "weight").unwrap_or(0.0);
            let flag = |k: &str| v.get(k).and_then(Value::as_bool) == Some(true);
            let store = Store {
                id: id.clone(),
                name: text(v, "name").unwrap_or_else(|| id.clone()),
                category: text(v, "category").unwrap_or_default(),
                weight,
                fuel: num(v, "empty")
                    .filter(|_| flag("tank"))
                    .map_or(0.0, |e| weight - e),
                clean: flag("clean"),
            };
            Some((id.clone(), store))
        });
        let tasks = table(t, "tasks").into_iter().flat_map(Table::iter);
        let tasks = tasks.filter_map(|(k, v)| match k {
            Key::Int(n) => Some((*n, v.as_str()?.to_owned())),
            _ => None,
        });
        Weapons {
            types: types.collect(),
            stores: stores.collect(),
            tasks: tasks.collect(),
            presets: HashMap::new(),
        }
    }

    pub fn options(&self, type_name: &str) -> LoadoutOptions {
        let aircraft = self.types.get(type_name);
        let pylons: Vec<PylonView> = aircraft
            .into_iter()
            .flat_map(|a| &a.pylons)
            .map(|p| PylonView {
                number: p.number,
                name: p.name.clone().unwrap_or_else(|| p.number.to_string()),
                stores: p.launchers.iter().map(|l| l.id.clone()).collect(),
            })
            .collect();
        let presets: Vec<PresetView> = self
            .presets
            .get(type_name)
            .into_iter()
            .flatten()
            .map(|p| PresetView {
                name: p.name.clone(),
                own: p.own,
                tasks: p
                    .tasks
                    .iter()
                    .filter_map(|t| self.tasks.get(t).cloned())
                    .collect(),
                pylons: p.pylons.iter().map(|(n, s)| (*n, s.0.clone())).collect(),
            })
            .collect();
        let ids = pylons.iter().flat_map(|p| &p.stores);
        let stores = ids
            .chain(presets.iter().flat_map(|p| p.pylons.values()))
            .filter_map(|id| Some((id.clone(), self.stores.get(id)?.clone())))
            .collect();
        LoadoutOptions {
            known: aircraft.is_some(),
            data: aircraft.map(|a| a.data.clone()),
            pylons,
            stores,
            presets,
        }
    }

    pub fn weight(&self, unit: &Unit) -> Option<Weight> {
        let a = self.types.get(&unit.type_name)?;
        let empty = Table::new();
        let p = unit.extra.get("payload").and_then(Value::as_table);
        let p = p.unwrap_or(&empty);
        let mut fuel = num(p, "fuel").unwrap_or(0.0);
        let mut stores: f64 = a.pylons.iter().map(|p| p.mass).sum();
        for (n, id) in pylons_of(p) {
            if let Some(s) = self.stores.get(&id) {
                fuel += s.fuel;
                stores += s.weight - s.fuel;
            }
            stores += self.launcher(a, n, &id).map_or(0.0, |l| l.mass);
        }
        let ammo = a.data.ammo_weight * num(p, "gun").unwrap_or(0.0) / 100.0;
        Some(Weight {
            total: a.data.empty_weight? + fuel + stores + ammo,
            max: a.data.max_weight,
            stores,
            fuel,
        })
    }

    fn launcher<'a>(&self, a: &'a Aircraft, pylon: i64, id: &str) -> Option<&'a Launcher> {
        let p = a.pylons.iter().find(|p| p.number == pylon)?;
        p.launchers.iter().find(|l| l.id == id)
    }

    fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.stores.get(id).map_or(id, |s| &s.name)
    }

    /// Empties a pylon, and those that only complete its weapon.
    fn unload(&self, a: Option<&Aircraft>, pylons: &mut Table, number: i64) {
        let old = pylons.remove(number);
        let old = old.as_ref().and_then(Value::as_table);
        let id = old.and_then(|p| text(p, "CLSID"));
        if let (Some(a), Some(id)) = (a, id)
            && let Some(l) = self.launcher(a, number, &id)
        {
            for r in &l.required {
                pylons.remove(r.station);
            }
        }
    }

    fn load(
        &self,
        type_name: &str,
        pylons: &mut Table,
        number: i64,
        id: &str,
    ) -> Result<(), String> {
        let current = |pylons: &Table, n: i64| text(pylons.get(n)?.as_table()?, "CLSID");
        // The same again: its settings (fuzes, laser code) stay.
        if current(pylons, number).as_deref() == Some(id) {
            return Ok(());
        }
        let hang = |pylons: &mut Table, n: i64, id: &str| {
            let mut p = Table::new();
            p.insert("CLSID", Value::Str(id.to_owned()));
            pylons.insert(n, Value::Table(p));
        };
        let Some(a) = self.types.get(type_name) else {
            let presets = self.presets.get(type_name).into_iter().flatten();
            let mut known = presets.filter_map(|p| p.pylons.get(&number));
            if !known.any(|s| s.0 == id) {
                return Err(format!(
                    "what the pylons of {type_name} take is not known: update the dcsm hook and \
                     import an export mission (DCS exports menu)"
                ));
            }
            hang(pylons, number, id);
            return Ok(());
        };
        if !a.pylons.iter().any(|p| p.number == number) {
            let have: Vec<String> = a.pylons.iter().map(|p| p.number.to_string()).collect();
            return Err(format!(
                "{type_name} has no pylon {number}; it has: {}",
                have.join(", ")
            ));
        }
        let launcher = self
            .launcher(a, number, id)
            .ok_or_else(|| format!("pylon {number} does not take {}", self.name(id)))?;
        self.unload(Some(a), pylons, number);
        hang(pylons, number, id);
        for r in &launcher.required {
            let Some(first) = r.loadout.as_ref().and_then(|l| l.first()) else {
                continue;
            };
            let has = current(pylons, r.station);
            if !has.is_some_and(|h| r.loadout.iter().flatten().any(|l| *l == h)) {
                hang(pylons, r.station, first);
            }
        }
        for r in &launcher.forbidden {
            let Some(has) = current(pylons, r.station) else {
                continue;
            };
            if r.loadout.as_ref().is_none_or(|l| l.contains(&has)) {
                pylons.remove(r.station);
            }
        }
        Ok(())
    }
}

/// Changes a unit's payload; `from`: the unit of `copy_from`.
pub fn change(
    unit: &mut Unit,
    c: &PayloadChange,
    from: Option<&Unit>,
    weapons: &Weapons,
) -> Result<(), String> {
    if let Some(from) = from {
        if from.type_name != unit.type_name {
            return Err(format!("{} and {} differ in type", from.name, unit.name));
        }
        if let Some(p) = from.extra.get("payload") {
            unit.extra.insert("payload", p.clone());
        }
    }
    if unit
        .extra
        .get("payload")
        .and_then(Value::as_table)
        .is_none()
    {
        unit.extra.insert("payload", Value::Table(Table::new()));
    }
    let type_name = unit.type_name.clone();
    let aircraft = weapons.types.get(&type_name);
    let payload = unit
        .extra
        .get_mut("payload")
        .and_then(Value::as_table_mut)
        .ok_or("no payload")?;
    if table(payload, "pylons").is_none() {
        payload.insert("pylons", Value::Table(Table::new()));
    }
    if let Some(pylons) = payload.get_mut("pylons").and_then(Value::as_table_mut) {
        if let Some(name) = &c.preset {
            let list = weapons.presets.get(&type_name);
            let preset = list
                .into_iter()
                .flatten()
                .find(|p| p.name == *name)
                .ok_or_else(|| format!("{type_name} has no loadout named \"{name}\""))?;
            *pylons = Table::new();
            for (n, (id, settings)) in &preset.pylons {
                let mut p = Table::new();
                p.insert("CLSID", Value::Str(id.clone()));
                if let Some(s) = settings {
                    p.insert("settings", s.clone());
                }
                pylons.insert(*n, Value::Table(p));
            }
        } else if c.clear {
            *pylons = Table::new();
        }
        for (n, id) in &c.pylons {
            match id {
                Some(id) => weapons.load(&type_name, pylons, *n, id)?,
                None => weapons.unload(aircraft, pylons, *n),
            }
        }
    }
    let data = aircraft.map(|a| &a.data);
    if let Some(fuel) = c.fuel {
        let max = data.and_then(|d| d.max_fuel).unwrap_or(f64::MAX);
        // A rounded "full" is full.
        if !(0.0..=max + 1.0).contains(&fuel) {
            return Err(format!("{type_name} takes 0 to {max} kg of fuel"));
        }
        payload.insert("fuel", Value::number(fuel.min(max)));
    }
    if let Some(gun) = c.gun {
        if !(0..=100).contains(&gun) {
            return Err("gun ammunition is 0 to 100 percent".to_owned());
        }
        payload.insert("gun", Value::Int(gun));
    }
    if let Some(kind) = c.ammo_type {
        let n = data.map_or(i64::MAX, |d| d.ammo_types.len() as i64);
        if !(1..=n).contains(&kind) {
            return Err(format!("{type_name} has {n} kinds of gun ammunition"));
        }
        payload.insert("ammo_type", Value::Int(kind));
    }
    countermeasures(payload, c, data)
}

/// Chaff and flares share the dispensers: more of one leaves less room for
/// the other, as in the DCS editor.
fn countermeasures(
    payload: &mut Table,
    c: &PayloadChange,
    data: Option<&AircraftData>,
) -> Result<(), String> {
    let one = Charge { size: 1, step: 1 };
    let rule = |of: fn(&AircraftData) -> Option<Charge>| data.and_then(of).unwrap_or(one);
    let (chaff, flare) = (rule(|d| d.chaff), rule(|d| d.flare));
    let total = data.and_then(|d| d.charges).filter(|t| *t > 0);
    let kinds = [
        ("chaff", c.chaff, chaff, "flare", c.flare, flare),
        ("flare", c.flare, flare, "chaff", c.chaff, chaff),
    ];
    for (key, value, rule, other, other_value, other_rule) in kinds {
        let Some(v) = value else {
            continue;
        };
        if v < 0 {
            return Err(format!("{key} cannot be negative"));
        }
        let v = v / rule.step * rule.step;
        if let Some(total) = total {
            let used = v.saturating_mul(rule.size);
            if used > total {
                return Err(format!("at most {} {key}", total / rule.size));
            }
            let has = other_value.or(int(payload, other)).unwrap_or(0);
            let room = (total - used) / other_rule.size;
            if has > room {
                if other_value.is_some() {
                    return Err(format!(
                        "{v} {key} leave room for {room} {other} (chaff and flares share {total} charges)"
                    ));
                }
                let fits = room / other_rule.step * other_rule.step;
                payload.insert(other, Value::Int(fits));
            }
        }
        payload.insert(key, Value::Int(v));
    }
    Ok(())
}

/// `local unitPayloads = { ... } return unitPayloads`
fn read_file(path: &Path) -> Option<(String, Vec<Preset>)> {
    let bytes = std::fs::read(path).ok()?;
    let src = String::from_utf8_lossy(&bytes);
    let v = dcs_lua::parse_value(src.get(src.find('{')?..=src.rfind('}')?)?).ok()?;
    let t = v.as_table()?;
    let type_name = text(t, "unitType").or_else(|| text(t, "name"))?;
    let presets = tables(t, "payloads").filter_map(|p| {
        Some(Preset {
            name: text(p, "displayName").or_else(|| text(p, "name"))?,
            own: false,
            tasks: table(p, "tasks")
                .into_iter()
                .flat_map(Table::iter)
                .filter_map(|(_, v)| v.as_i64())
                .collect(),
            pylons: tables(p, "pylons")
                .filter_map(|p| {
                    let settings = p.get("settings").filter(|s| s.as_table().is_some());
                    Some((int(p, "num")?, (text(p, "CLSID")?, settings.cloned())))
                })
                .collect(),
        })
    });
    Some((type_name, presets.collect()))
}

/// The ready-made loadouts of the DCS install, of mods, and the user's own;
/// of the same name, the later one counts.
pub fn read_presets(dcs: Option<&Path>, saved: Option<&Path>) -> HashMap<String, Vec<Preset>> {
    let list = |dir: &Path| -> Vec<PathBuf> {
        let mut l: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .collect();
        l.sort();
        l
    };
    const NAME: &str = "UnitPayloads";
    let mut dirs: Vec<(PathBuf, bool)> = Vec::new();
    let mut mods = |top: PathBuf| {
        for kind in list(&top) {
            dirs.push((kind.join(NAME), false));
            for plugin in list(&kind) {
                dirs.push((plugin.join(NAME), false));
            }
        }
    };
    if let Some(dcs) = dcs {
        mods(dcs.join("MissionEditor").join("data"));
        mods(dcs.join("CoreMods"));
        mods(dcs.join("Mods"));
    }
    if let Some(saved) = saved {
        mods(saved.join("Mods"));
        dirs.push((saved.join("MissionEditor").join(NAME), true));
    }
    let mut out: HashMap<String, Vec<Preset>> = HashMap::new();
    for (dir, own) in dirs {
        for path in list(&dir) {
            if path.extension().is_none_or(|x| x != "lua") {
                continue;
            }
            let Some((type_name, presets)) = read_file(&path) else {
                eprintln!("cannot read the loadouts in {}", path.display());
                continue;
            };
            let all = out.entry(type_name).or_default();
            for mut p in presets {
                p.own = own;
                match all.iter_mut().find(|o| o.name == p.name) {
                    Some(o) => *o = p,
                    None => all.push(p),
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weapons() -> Weapons {
        let t = dcs_lua::parse_value(
            r#"{ types = { ["F-X"] = {
                   data = { empty = 9000, max = 12500, fuel = 3000, ammo = 100, gun = true,
                            ammo_types = { "HE", "AP" }, charges = 120,
                            chaff = { size = 1, step = 30 }, flare = { size = 2, step = 15 } },
                   pylons = {
                     { number = 2, order = 1, mass = 10, stores = { { id = "tank" },
                       { id = "pod", mass = 5, required = { { station = 1, loadout = { "link" } } } } } },
                     { number = 1, order = 2, name = "L", stores = { { id = "link" }, { id = "aim" },
                       { id = "bomb", forbidden = { { station = 2, loadout = { "tank" } } } } } } } } },
                 stores = { tank = { name = "Tank", weight = 1100, empty = 100, tank = true },
                            pod = { name = "Pod", weight = 200 }, aim = { name = "AIM", weight = 90 } },
                 tasks = { [11] = "CAP" } }"#,
        )
        .unwrap();
        let mut w = Weapons::from_table(t.as_table().unwrap());
        let settings = dcs_lua::parse_value("{ laser_code = 1688 }").unwrap();
        w.presets.insert(
            "F-X".to_owned(),
            vec![Preset {
                name: "Fox".to_owned(),
                own: true,
                tasks: vec![11, 99],
                pylons: BTreeMap::from([(1, ("aim".to_owned(), Some(settings)))]),
            }],
        );
        w
    }

    fn unit(type_name: &str) -> Unit {
        let v = dcs_lua::parse_value(&format!(
            r#"{{ name = "U", unitId = 1, type = "{type_name}", x = 0, y = 0,
                 payload = {{ fuel = "2000", chaff = 60, flare = 30, gun = 100, pylons = {{}} }} }}"#
        ));
        Unit::from_table(v.unwrap().as_table().unwrap().clone()).unwrap()
    }

    fn on(pylon: i64, id: Option<&str>) -> PayloadChange {
        PayloadChange {
            pylons: BTreeMap::from([(pylon, id.map(str::to_owned))]),
            ..Default::default()
        }
    }

    fn pylons(u: &Unit) -> Vec<(i64, String)> {
        let p = payload_of(Category::Plane, u).unwrap();
        p.pylons.into_iter().collect()
    }

    fn has(u: &Unit, want: &[(i64, &str)]) {
        let want: Vec<_> = want.iter().map(|(n, s)| (*n, (*s).to_owned())).collect();
        assert_eq!(pylons(u), want);
    }

    #[test]
    fn pylons_and_their_rules() {
        let w = weapons();
        let mut u = unit("F-X");
        change(&mut u, &on(2, Some("tank")), None, &w).unwrap();
        assert_eq!(
            w.weight(&u).unwrap(),
            Weight {
                total: 9000.0 + 3000.0 + 110.0 + 100.0,
                max: Some(12_500.0),
                stores: 110.0,
                fuel: 3000.0
            }
        );
        // Excludes the tank; the pod brings its link and takes it along.
        change(&mut u, &on(1, Some("bomb")), None, &w).unwrap();
        has(&u, &[(1, "bomb")]);
        change(&mut u, &on(2, Some("pod")), None, &w).unwrap();
        has(&u, &[(1, "link"), (2, "pod")]);
        change(&mut u, &on(2, None), None, &w).unwrap();
        has(&u, &[]);
        let e = change(&mut u, &on(2, Some("aim")), None, &w).unwrap_err();
        assert_eq!(e, "pylon 2 does not take AIM");
        assert!(change(&mut u, &on(7, Some("aim")), None, &w).is_err());

        // A ready-made loadout keeps its settings, also when set again.
        let fox = PayloadChange {
            preset: Some("Fox".to_owned()),
            ..Default::default()
        };
        change(&mut u, &fox, None, &w).unwrap();
        change(&mut u, &on(1, Some("aim")), None, &w).unwrap();
        assert!(dcs_lua::write_value(u.extra.get("payload").unwrap()).contains("1688"));
        let mut other = unit("F-X");
        change(&mut other, &PayloadChange::default(), Some(&u), &w).unwrap();
        assert_eq!(other.extra.get("payload"), u.extra.get("payload"));

        // A type DCS's list lacks: only what ready-made loadouts name.
        let mut u = unit("Mod");
        assert!(
            change(&mut u, &on(1, Some("aim")), None, &w)
                .unwrap_err()
                .contains("hook")
        );
        assert!(w.weight(&u).is_none());
        let o = w.options("F-X");
        assert_eq!(
            o.pylons.iter().map(|p| p.number).collect::<Vec<_>>(),
            [2, 1]
        );
        assert_eq!(o.presets[0].tasks, ["CAP"]);
        assert!(!w.options("Mod").known);
    }

    #[test]
    fn fuel_gun_and_countermeasures() {
        let w = weapons();
        let mut u = unit("F-X");
        let mut set = |c: PayloadChange| {
            change(&mut u, &c, None, &w)?;
            Ok::<_, String>(payload_of(Category::Plane, &u).unwrap())
        };
        let with = |f: fn(&mut PayloadChange)| {
            let mut c = PayloadChange::default();
            f(&mut c);
            c
        };
        let p = set(with(|c| c.fuel = Some(3000.4))).unwrap();
        assert_eq!(
            (p.fuel, p.chaff, p.flare),
            (Some(3000.0), Some(60), Some(30))
        );
        assert!(set(with(|c| c.fuel = Some(4000.0))).is_err());
        assert!(set(with(|c| c.gun = Some(101))).is_err());
        assert!(set(with(|c| c.ammo_type = Some(3))).is_err());
        assert_eq!(
            set(with(|c| c.ammo_type = Some(2))).unwrap().ammo_type,
            Some(2)
        );
        // In steps, and flares make room (each counts twice).
        let p = set(with(|c| c.chaff = Some(95))).unwrap();
        assert_eq!((p.chaff, p.flare), (Some(90), Some(15)));
        assert!(set(with(|c| c.flare = Some(75))).is_err());
        assert!(
            set(with(|c| {
                c.chaff = Some(90);
                c.flare = Some(30);
            }))
            .is_err()
        );
    }

    #[test]
    fn reads_payload_files() {
        let top = std::env::temp_dir().join(format!("dcsm-loadout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let write = |dir: &str, name: &str| {
            let dir = top.join(dir).join("UnitPayloads");
            std::fs::create_dir_all(&dir).unwrap();
            let text = format!(
                "local unitPayloads = {{\n [\"name\"] = \"F-X\",\n [\"payloads\"] = {{ [1] = {{\n\
                 [\"name\"] = \"{name}\", [\"pylons\"] = {{ [1] = {{ [\"CLSID\"] = \"a\", [\"num\"] = 3 }} }},\n\
                 [\"tasks\"] = {{ [1] = 11 }} }} }} }}\nreturn unitPayloads\n"
            );
            std::fs::write(dir.join("F-X.lua"), text).unwrap();
        };
        write("dcs/MissionEditor/data/scripts", "A");
        write("dcs/CoreMods/aircraft/F-X", "B");
        write("saved/MissionEditor", "A");
        let p = read_presets(Some(&top.join("dcs")), Some(&top.join("saved")));
        let l: Vec<_> = p["F-X"].iter().map(|p| (p.name.as_str(), p.own)).collect();
        assert_eq!(l, [("A", true), ("B", false)]);
        assert_eq!(p["F-X"][0].pylons[&3].0, "a");
        std::fs::remove_dir_all(&top).unwrap();
    }
}

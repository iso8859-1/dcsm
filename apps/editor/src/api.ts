// Calls into the Rust backend (src-tauri/src/lib.rs). Map coordinates are
// metres: east is the mission's `y`, north is the mission's `x`.
import { invoke } from "@tauri-apps/api/core";

export type Side = "blue" | "red" | "neutrals" | string;

export interface Unit {
  id: number;
  name: string;
  type: string;
  east: number;
  north: number;
  heading: number;
  skill: string | null;
  alt: number | null;
  /// Parking spot number and stand name, when parked.
  parking: number | null;
  parking_id: string | null;
  /// Aircraft only.
  payload: Payload | null;
}

/// Fuel, countermeasures and weapons of an aircraft.
export interface Payload {
  /// Internal, kg.
  fuel: number | null;
  chaff: number | null;
  flare: number | null;
  /// Percent.
  gun: number | null;
  /// From 1.
  ammo_type: number | null;
  /// DCS's weapon id per pylon number.
  pylons: Record<string, string>;
}

/// What to change of a payload; unset fields stay.
export interface PayloadChange {
  /// Everything as this unit of the group has it.
  copy_from?: number;
  clear?: boolean;
  /// Name of a ready-made loadout: replaces all pylons.
  preset?: string;
  /// Null empties a pylon.
  pylons?: Record<string, string | null>;
  fuel?: number;
  chaff?: number;
  flare?: number;
  gun?: number;
  ammo_type?: number;
}

/// A weapon, pod or tank on its pylon.
export interface Store {
  id: string;
  name: string;
  category: string;
  /// kg.
  weight: number;
  fuel: number;
  /// Takes the pylon itself off.
  clean: boolean;
}

/// What an aircraft type can carry.
export interface LoadoutOptions {
  /// DCS's list has the type; else only `presets` are known.
  known: boolean;
  data: {
    empty_weight: number | null;
    max_weight: number | null;
    max_fuel: number | null;
    gun: boolean;
    ammo_types: string[];
    charges: number | null;
    chaff: { size: number; step: number } | null;
    flare: { size: number; step: number } | null;
  } | null;
  pylons: { number: number; name: string; stores: string[] }[];
  stores: Record<string, Store>;
  presets: { name: string; own: boolean; tasks: string[]; pylons: Record<string, string> }[];
}

/// kg.
export interface LoadoutWeight {
  total: number;
  max: number | null;
  stores: number;
  fuel: number;
}

export type OrbitPattern = "Circle" | "Race-Track" | "Anchored";

export interface Orbit {
  pattern: OrbitPattern;
  /// Metres above sea level and metres per second; null: the waypoint's.
  altitude: number | null;
  speed: number | null;
  /// Seconds; null: no limit.
  duration: number | null;
  /// Anchored only: degrees, metres.
  hot_leg: number | null;
  leg_length: number | null;
  width: number | null;
  clockwise: boolean | null;
}

/// An orbit as a waypoint has it.
export interface OrbitView extends Orbit {
  flown_altitude: number | null;
  flown_speed: number | null;
  enabled: boolean;
  /// Has conditions other than the duration.
  conditional: boolean;
}

export type AttackKind = "bombing" | "bombing_runway" | "attack_group" | "attack_unit" | "engage_in_zone" | "fire_at_point";

export interface Attack {
  kind: AttackKind;
  /// Point and zone.
  east: number | null;
  north: number | null;
  /// Zone; artillery: spread. Metres.
  radius: number | null;
  /// The airfield whose runway it is.
  airbase: number | null;
  /// DCS ids.
  target_group: number | null;
  target_unit: number | null;
  /// Null: DCS chooses; "other": one the lists do not have.
  weapon: string | null;
  expend: string | null;
  /// Null: no limit.
  passes: number | null;
  group_attack: boolean;
  /// Degrees.
  direction: number | null;
  altitude: number | null;
  dive: boolean;
  /// Zone: classes of targets.
  targets: string[];
  /// Artillery; null: no limit.
  rounds: number | null;
}

/// An attack as a waypoint has it.
export interface AttackView extends Attack {
  /// Position in the waypoint's task list.
  entry: number;
  enabled: boolean;
  conditional: boolean;
  /// DCS does not allow it with the group's main task.
  unsuited: boolean;
}

/// What can be chosen for a group's attacks.
export interface AttackOptions {
  main_task: string | null;
  /// Main tasks the aircraft can have; empty: unknown.
  main_tasks: string[];
  kinds: { key: AttackKind; label: string; allowed: boolean; needs: string[] }[];
  /// Per target: point, runway, plane, helicopter, vehicle, ship, static.
  weapons: Record<string, { key: string; label: string }[]>;
  targets: { name: string; part_of: string }[];
  default_targets: string[];
}

/// The next click on the map chooses something. `onClick` returns what is
/// wrong with it, if anything.
export interface MapPick {
  text: string;
  onClick: (east: number, north: number, hit: { group: Group; unit: Unit } | null) => string | null;
}

export interface Waypoint {
  east: number;
  north: number;
  name: string | null;
  type: string | null;
  alt: number | null;
  /// At an airfield, FARP or ship: cannot be moved yet.
  linked: boolean;
  /// The airfield it is at.
  airbase: number | null;
  alt_type: string | null;
  /// Metres per second.
  speed: number | null;
  action: string | null;
  /// ROE, alarm state, formation, ... set here.
  options: WaypointOption[];
  orbit: OrbitView | null;
  attacks: AttackView[];
  /// Names of its other tasks, e.g. Escort (changed in the DCS editor).
  other_tasks: string[];
}

export type OptionValue = boolean | number | string;

/// An option set at a waypoint.
export interface WaypointOption {
  /// Position in the waypoint's task list.
  entry: number;
  key: string;
  label: string;
  value: OptionValue | null;
  /// The value in words.
  text: string;
  /// Added by DCS for the group's main task.
  auto: boolean;
  enabled: boolean;
  /// Has start or stop conditions.
  conditional: boolean;
}

/// An option a group can have.
export type OptionInfo = {
  key: string;
  label: string;
  description: string;
  default: OptionValue;
} & (
  | { kind: "flag" }
  | { kind: "choice"; choices: { value: OptionValue; label: string }[] }
  | { kind: "number"; min: number; max: number; unit: string; can_be_off: boolean }
);

export interface Group {
  /// DCS's id, what triggers and scripts use.
  id: number;
  name: string;
  side: Side;
  country: string;
  category: string;
  file: string;
  units: Unit[];
  route: Waypoint[];
  /// Why the group cannot be moved, if it cannot.
  locked: string | null;
  hidden: boolean;
  late_activation: boolean;
  uncontrolled: boolean;
  /// MHz.
  frequency: number | null;
  /// 0 AM, 1 FM.
  modulation: number | null;
  task: string | null;
  /// The task DCS gives groups for their main task is missing.
  task_incomplete: boolean;
  /// Type of the first waypoint, e.g. TakeOffParking, Turning Point.
  start: string | null;
  /// The airfield it starts at.
  airbase: number | null;
}

export type WaypointKind = "turning_point" | "fly_over" | "landing";

/// How ground units move from a waypoint on, as DCS names it.
export const MOVEMENTS: { value: string; label: string }[] = [
  { value: "Off Road", label: "Off road" },
  { value: "On Road", label: "On road" },
  { value: "Rank", label: "Rank" },
  { value: "Cone", label: "Cone" },
  { value: "Vee", label: "Vee" },
  { value: "Diamond", label: "Diamond" },
  { value: "EchelonL", label: "Echelon left" },
  { value: "EchelonR", label: "Echelon right" },
];

export type Start = "parking" | "parking_hot" | "runway" | "ground" | "ground_hot" | "air";

export interface GroupProps {
  name?: string;
  hidden?: boolean;
  late_activation?: boolean;
  uncontrolled?: boolean;
  /// Aircraft: main task.
  task?: string;
  frequency?: number;
  modulation?: number;
}

export interface UnitProps {
  name?: string;
  skill?: string;
  /// Degrees.
  heading?: number;
}

export interface WaypointProps {
  /// Empty removes the name.
  name?: string;
  /// Metres.
  alt?: number;
  alt_type?: string;
  /// Metres per second.
  speed?: number;
}

export interface DocState {
  path: string;
  /// Came from a .miz: saving needs a folder for a new repository.
  from_miz: boolean;
  dirty: boolean;
  undo: string | null;
  redo: string | null;
  /// Changes whenever data/mission.lua does (settings, triggers, drawings, zones).
  mission: string;
}

export interface Mission {
  theatre: string;
  groups: Group[];
  state: DocState;
}

/// The groups an edit changed, and the edit state.
export interface EditResult {
  groups: Group[];
  /// Files that no longer hold a group (the old file of a renamed group).
  removed: string[];
  state: DocState;
}

export interface Runway {
  name: string;
  east: number;
  north: number;
  heading: number;
  length: number;
  width: number;
}

export interface Airbase {
  id: number;
  name: string;
  category: number;
  east: number;
  north: number;
  height: number;
  runways: Runway[];
  /// Centre lines of the taxiways.
  taxiways: [number, number][][];
  /// Parking stands with names (from the map's files or the dcsm hook).
  parking: Stand[];
}

export interface AircraftSize {
  /// Wing span or rotor diameter, length and height, in metres.
  span: number | null;
  length: number | null;
  height: number | null;
}

export interface Stand {
  /// Spot number (a unit's `parking`).
  index: number;
  /// Stand name (a unit's `parking_id`).
  name: string;
  east: number;
  north: number;
  height: number;
  width: number;
  length: number;
  shelter: boolean;
  helicopters: boolean;
  airplanes: boolean;
}

/// A stand as set_parking takes it: x north, y east.
export interface StandParam {
  index: number;
  name: string;
  x: number;
  y: number;
  alt: number;
}

export interface GridInfo {
  step: number;
  west: number;
  south: number;
  east: number;
  north: number;
}

/// Roads, railways and map objects in an area (see map_features).
export interface FeatureLine {
  rail: boolean;
  /// [east, north] points.
  path: [number, number][];
}
export interface MapObject {
  id: number;
  type: string;
  east: number;
  north: number;
  life: number;
  /// Footprint corners [east, north].
  outline: [number, number][];
}
export interface FeaturesView {
  lines: FeatureLine[];
  objects: MapObject[];
  truncated: boolean;
  available: boolean;
}
/// Roads, railways (lines simplified to `tolerance` metres) and, with
/// `objects`, map objects of an area. Sent in binary: see map_features_bin
/// in dcs-api.
export const mapFeatures = async (
  theatre: string,
  west: number,
  south: number,
  east: number,
  north: number,
  tolerance: number,
  objects: boolean,
): Promise<FeaturesView> => {
  const buf = await invoke<ArrayBuffer>("map_features_bin", { theatre, west, south, east, north, tolerance, objects });
  return decodeFeatures(buf instanceof ArrayBuffer ? buf : new Uint8Array(buf as unknown as number[]).buffer);
};

function decodeFeatures(buf: ArrayBuffer): FeaturesView {
  const head = new Uint32Array(buf, 0, 8);
  const [, flags, nLines, nPoints, nObjects, namesLen] = head;
  const origin = new Float64Array(buf, 32, 2);
  const [oe, on] = [origin[0], origin[1]];
  let at = 48;
  const take32 = <T>(make: (b: ArrayBuffer, o: number, n: number) => T, n: number): T => {
    const a = make(buf, at, n);
    at += n * 4;
    return a;
  };
  const u32 = (n: number) => take32((b, o, k) => new Uint32Array(b, o, k), n);
  const f32 = (n: number) => take32((b, o, k) => new Float32Array(b, o, k), n);
  const starts = u32(nLines + 1);
  const rail = new Uint8Array(buf, at, nLines);
  at += Math.ceil(nLines / 4) * 4;
  const pts = f32(nPoints * 2);
  const lines: FeatureLine[] = new Array(nLines);
  for (let i = 0; i < nLines; i++) {
    const path: [number, number][] = [];
    for (let p = starts[i]; p < starts[i + 1]; p++) path.push([pts[2 * p] + oe, pts[2 * p + 1] + on]);
    lines[i] = { rail: rail[i] !== 0, path };
  }
  const idLo = u32(nObjects);
  const idHi = u32(nObjects);
  const kind = u32(nObjects);
  const life = f32(nObjects);
  const centre = f32(nObjects * 2);
  const corners = f32(nObjects * 8);
  const names: string[] = JSON.parse(new TextDecoder().decode(new Uint8Array(buf, at, namesLen)) || "[]");
  const objects: MapObject[] = new Array(nObjects);
  for (let i = 0; i < nObjects; i++) {
    const outline: [number, number][] = [];
    for (let c = 0; c < 4; c++) outline.push([corners[8 * i + 2 * c] + oe, corners[8 * i + 2 * c + 1] + on]);
    objects[i] = {
      id: idHi[i] * 2 ** 32 + idLo[i],
      type: names[kind[i]],
      east: centre[2 * i] + oe,
      north: centre[2 * i + 1] + on,
      life: life[i],
      outline,
    };
  }
  return { lines, objects, truncated: (flags & 2) !== 0, available: (flags & 1) !== 0 };
}

export interface TerrainInfo {
  theatre: string;
  grids: GridInfo[];
  airbases: Airbase[];
  /// Aircraft sizes by type (from the dcsm hook; the same for all maps).
  aircraft: Record<string, AircraftSize>;
  /// The forests are the map's own, not from ESA WorldCover.
  own_forest: boolean;
}

export interface Height {
  height: number;
  surface: string;
  step: number;
}

/// Maps with data and those in the DCS install (`dcs`: its folder, if not the one in the registry).
export const maps = (dcs: string | null) => invoke<string[]>("maps", { dcs });
/// Makes an empty mission in the new folder `name` in `folder`, under git.
export const newMission = (name: string, folder: string, theatre: string) =>
  invoke<Mission>("new_mission", { name, folder, theatre });
export const openMission = (path: string) => invoke<Mission>("open_mission", { path });
/// The open mission as it is now (after an LLM's edits over MCP).
export const currentMission = () => invoke<Mission | null>("current_mission");
/// Switches the editor's MCP server on or off: its address, or null when off;
/// rejects with why it cannot run.
export const setMcp = (on: boolean) => invoke<string | null>("set_mcp", { on });
export const moveGroup = (file: string, east: number, north: number, wholeRoute: boolean) =>
  invoke<EditResult>("move_group", { file, east, north, wholeRoute });
export const moveWaypoint = (file: string, index: number, east: number, north: number) =>
  invoke<EditResult>("move_waypoint", { file, index, east, north });
export const insertWaypoint = (file: string, index: number, east: number, north: number) =>
  invoke<EditResult>("insert_waypoint", { file, index, east, north });
export const deleteWaypoint = (file: string, index: number) =>
  invoke<EditResult>("delete_waypoint", { file, index });
export const setGroupProps = (file: string, props: GroupProps) =>
  invoke<EditResult>("set_group_props", { file, props });
export const setUnitProps = (file: string, index: number, props: UnitProps) =>
  invoke<EditResult>("set_unit_props", { file, index, props });
export const setWaypointProps = (file: string, index: number, props: WaypointProps) =>
  invoke<EditResult>("set_waypoint_props", { file, index, props });
export const waypointOptions = (category: string) => invoke<OptionInfo[]>("waypoint_options", { category });
/// Sets a waypoint option; null removes it.
export const setWaypointOption = (
  file: string,
  index: number,
  key: string,
  value: OptionValue | null,
  entry: number | null,
) => invoke<EditResult>("set_waypoint_option", { file, index, key, value, entry });
export const setOrbit = (file: string, index: number, orbit: Orbit | null) =>
  invoke<EditResult>("set_orbit", { file, index, orbit });
export const attackOptions = (file: string) => invoke<AttackOptions>("attack_options", { file });
/// Adds an attack (no entry), changes the one at `entry`, or removes it (null).
export const setAttack = (file: string, index: number, entry: number | null, attack: Attack | null) =>
  invoke<EditResult>("set_attack", { file, index, entry, attack });
export interface RadioChannel {
  name: string;
  /// MHz.
  frequency: number;
  /// 0 AM, 1 FM.
  modulation: number | null;
  /// AM or FM can be chosen at this frequency.
  choice: boolean;
  editable_name: boolean;
  /// Goes with the group's frequency.
  connect: boolean;
}

export interface Radio {
  name: string;
  /// The cockpit counts in kHz.
  khz: boolean;
  /// MHz; modulation 2: AM or FM. Empty: not known.
  ranges: { min: number; max: number; modulation: number | null }[];
  channels: RadioChannel[];
}

export interface Radios {
  /// Names and limits come from DCS; otherwise only what the mission stores.
  known: boolean;
  /// The mission stores channels; otherwise these are the defaults.
  set: boolean;
  radios: Radio[];
}

export interface RadioChange {
  copy_from?: number;
  reset?: boolean;
  channels?: { radio: number; channel: number; frequency?: number; modulation?: number; name?: string }[];
}

export const radioChannels = (file: string, index: number) => invoke<Radios>("radio_channels", { file, index });

/// Changes the radio channels of some units; none: all players of one type.
export const setRadio = (file: string, units: number[], change: RadioChange) =>
  invoke<EditResult>("set_radio", { file, units, change });

export const loadoutOptions = (typeName: string) => invoke<LoadoutOptions>("loadout_options", { typeName });
/// Null if DCS's list lacks the type.
export const loadoutWeight = (file: string, index: number) =>
  invoke<LoadoutWeight | null>("loadout_weight", { file, index });
/// `units`: indices in the group; none: all.
export const setPayload = (file: string, units: number[], change: PayloadChange) =>
  invoke<EditResult>("set_payload", { file, units, change });
/// `airbase`: for the runway; none: where it is, or the nearest.
export const setStart = (file: string, start: Start, airbase: number | null = null) =>
  invoke<EditResult>("set_start", { file, start, airbase });
/// `airbase`: for a landing; none: the nearest.
export const setWaypointType = (file: string, index: number, kind: WaypointKind, airbase: number | null) =>
  invoke<EditResult>("set_waypoint_type", { file, index, kind, airbase });
export const setMovement = (file: string, index: number, action: string) =>
  invoke<EditResult>("set_movement", { file, index, action });
export const setParking = (file: string, airbase: number, stands: StandParam[]) =>
  invoke<EditResult>("set_parking", { file, airbase, stands });
/// Airfield and one stand per unit, for parked copies and new units.
export interface ParkingArg {
  airbase: number;
  stands: StandParam[];
}
export const duplicateGroup = (file: string, east: number, north: number, parking: ParkingArg | null) =>
  invoke<EditResult>("duplicate_group", { file, east, north, parking });
export const deleteGroup = (file: string) => invoke<EditResult>("delete_group", { file });
/// Adds a unit like the group's last one, of another type if given (ground units, ships).
export const addUnit = (file: string, parking: ParkingArg | null, typeName: string | null = null) =>
  invoke<EditResult>("add_unit", { file, parking, typeName });
/// Moves one unit on its own (the first unit takes the group along).
export const moveUnit = (file: string, index: number, east: number, north: number) =>
  invoke<EditResult>("move_unit", { file, index, east, north });
/// The mod each unit type of one comes from (type -> module).
export const unitModules = () => invoke<Record<string, string>>("unit_modules");
export const removeUnit = (file: string, index: number) => invoke<EditResult>("remove_unit", { file, index });
/// A unit type from DCS's unit database.
export interface TypeInfo {
  type: string;
  category: string;
  /// Display name.
  name: string;
  /// Sub-category of ground units: Armor, Air Defence, ...
  group: string | null;
  tasks: string[];
  default_task: string | null;
  player: boolean;
}
export interface CountryView {
  side: string;
  name: string;
  /// Listed in the mission already (it has or had groups).
  used: boolean;
}
export const missionCountries = () => invoke<CountryView[]>("mission_countries");
export const unitTypes = (country: string, category: string) => invoke<TypeInfo[]>("unit_types", { country, category });
export const setUnitType = (file: string, index: number, typeName: string) =>
  invoke<EditResult>("set_unit_type", { file, index, typeName });
export const newGroup = (
  side: string,
  country: string,
  typeName: string,
  east: number,
  north: number,
  parking: { airbase: number; stand: StandParam } | null,
) => invoke<EditResult>("new_group", { side, country, typeName, east, north, parking });
export interface BuildResult {
  path: string;
  warnings: string[];
  /// When the .miz was written, ms since 1970.
  modified: number | null;
}
/// Builds a .miz from the saved repository (as dcsm build does).
/// `externalScripts`: the .miz runs the scripts from the repository's scripts/ folder.
export const buildMiz = (to: string, externalScripts = false) =>
  invoke<BuildResult>("build_miz", { to, externalScripts });

/// When a file was last written (ms since 1970), null if it does not exist.
export const fileModified = (path: string) => invoke<number | null>("file_modified", { path });

export interface ImportResult {
  /// plain (no git: files replaced), applied (changes in the files, not
  /// committed) or unchanged.
  outcome: "plain" | "applied" | "unchanged";
  message: string;
  changed: string[];
  /// Changed both in the DCS editor and here: to resolve by hand.
  conflicts: string[];
  can_undo: boolean;
  /// The mission after the import; null if it cannot be opened (conflict
  /// markers): it is closed then.
  mission: Mission | null;
}
/// Imports a .miz saved in the DCS mission editor into the open mission
/// (as dcsm import does) and reopens it.
export const importMiz = (miz: string) => invoke<ImportResult>("import_miz", { miz });
/// Takes back the last import.
export const undoImport = () => invoke<Mission>("undo_import");
/// Discards the mission's uncommitted changes and unsaved edits.
export const discardChanges = () => invoke<Mission>("discard_changes");

export interface ScriptInfo {
  name: string;
  size: number;
  /// Trigger rules that load it.
  loadedBy: number[];
}
export interface ScriptRule {
  index: number;
  comment: string;
  /// "mission start", "once", "on event dead", ...
  when: string;
  conditions: boolean;
  scripts: string[];
  otherActions: number;
  /// Framework key for rules dcsm manages.
  framework: string | null;
}
export interface FrameworkInfo {
  key: string;
  title: string;
  summary: string;
  homepage: string;
  /// "MOOSE 2.9.19" when in the mission.
  installed: string | null;
}
export interface ScriptsView {
  /// The repository's scripts folder; null for an unsaved .miz.
  folder: string | null;
  scripts: ScriptInfo[];
  rules: ScriptRule[];
  ruleCount: number;
  frameworks: FrameworkInfo[];
  state: DocState;
}
export const missionScripts = () => invoke<ScriptsView>("mission_scripts");
export const addFramework = (key: string) => invoke<ScriptsView>("add_framework", { key });
export const removeFramework = (key: string) => invoke<ScriptsView>("remove_framework", { key });
export const newScript = (name: string) => invoke<ScriptsView>("new_script", { name });
export const removeScriptRule = (index: number) => invoke<ScriptsView>("remove_script_rule", { index });
export const openInVscode = (file: string | null) => invoke<void>("open_in_vscode", { file });
export const undo = () => invoke<EditResult>("undo");
export const redo = () => invoke<EditResult>("redo");
export const save = (to: string | null) => invoke<EditResult>("save", { to });
export interface GitChange {
  /// Relative to the mission repository folder.
  path: string;
  /// M changed, A new, D deleted, R renamed, U conflict.
  status: string;
}

export interface GitCommit {
  hash: string;
  subject: string;
  author: string;
  date: string;
}

export interface GitStatus {
  available: boolean;
  repo: boolean;
  branch: string | null;
  ahead: number;
  behind: number;
  has_upstream: boolean;
  changes: GitChange[];
  log: GitCommit[];
}

export const gitStatus = () => invoke<GitStatus>("git_status");
export const gitInit = () => invoke<GitStatus>("git_init");
export const gitCommit = (message: string) => invoke<[EditResult, GitStatus]>("git_commit", { message });
export const terrainInfo = (theatre: string) => invoke<TerrainInfo>("terrain_info", { theatre });
/// Whether a map's files in the DCS install are in the cache as they are now.
export type MapState =
  | "current"
  | "unread"
  | "changed"
  | "old_reader"
  | "partial"
  | "not_installed"
  | "no_dcs";
/// `dcs`: the DCS folder, if not the one in the registry.
export const mapStatus = (theatre: string, dcs: string | null) =>
  invoke<{ state: MapState }>("map_status", { theatre, dcs });
/// The payload of `read-map` events: how far reading a map is, or how it ended.
export interface MapRead {
  theatre: string;
  running: boolean;
  /// What is read now.
  text: string;
  /// 0 to 1.
  share: number;
  /// Parts that could not be read.
  problems: string[];
  error: string | null;
}
/// Reads a map from the DCS install (about a minute; see `MapRead`). Fails
/// only if it could not start.
export const readMap = (theatre: string, dcs: string | null) => invoke<void>("read_map", { theatre, dcs });
/// Export missions, for what a map's files do not tell. `dcs` and `saved` are
/// the DCS folders, if not the usual ones.
export interface ExportsStatus {
  /// DCS's folder in Saved Games; null if not found.
  saved_games: string | null;
  hook: "missing" | "old" | "current";
  /// Whether mission scripts may write files; null if not known.
  io: boolean | null;
  /// The file that decides that.
  scripting: string | null;
  /// Export files to import.
  waiting: number;
}
export type ExportKind = "overview" | "everything" | "geo";
export interface ExportMission {
  path: string;
  /// About how long it runs, if that can be told.
  seconds: number | null;
}
export const exportsStatus = (dcs: string | null, saved: string | null) =>
  invoke<ExportsStatus>("exports_status", { dcs, saved });
export const setHook = (install: boolean, saved: string | null) => invoke<void>("set_hook", { install, saved });
/// Null if there is nothing left to export.
export const exportMission = (theatre: string, kind: ExportKind, saved: string | null) =>
  invoke<ExportMission | null>("export_mission", { theatre, kind, saved });
/// What was imported or skipped.
export const importExports = (saved: string | null) => invoke<string[]>("import_exports", { saved });

export const terrainHeight = (theatre: string, east: number, north: number) =>
  invoke<Height | null>("terrain_height", { theatre, east, north });

/// Opens the map's files in the DCS install for the 3D view.
export const open3d = (theatre: string, dcs: string | null) =>
  invoke<{ detailed: boolean; satellite: boolean; problem: string | null }>("open_3d", { theatre, dcs });

/// URL of a terrain image (the `terrain` URI scheme of the backend).
/// `version` changes when the map was read again: no image from before.
export function terrainImageUrl(
  theatre: string,
  [west, south, east, north]: number[],
  width: number,
  height: number,
  layer: "terrain" | "forest" | "towns" | "roads" | "contours" = "terrain",
  version = 0,
): string {
  const base = navigator.userAgent.includes("Windows")
    ? "http://terrain.localhost"
    : "terrain://localhost";
  const r = (v: number) => Math.round(v * 100) / 100;
  const prefix = layer === "terrain" ? "" : `/${layer}`;
  return `${base}${prefix}/${encodeURIComponent(theatre)}/${r(west)}/${r(south)}/${r(east)}/${r(north)}/${width}/${height}?v=${version}`;
}

export interface SettingsView {
  date: { Year: number; Month: number; Day: number } | null;
  /// Seconds since midnight of the date.
  startTime: number | null;
  /// The mission's weather table, as stored.
  weather: Record<string, any> | null;
  forcedOptions: Record<string, any> | null;
  bullseye: Record<string, { x: number; y: number }>;
  /// Multiplayer places without an aircraft, by DCS's role names and side.
  groundControl: {
    isPilotControlVehicles: boolean;
    roles: Record<string, Record<string, number>>;
    /// Sides whose places need a password.
    locked: Record<string, string[]>;
  };
  /// sortie, descriptionText, descriptionBlueTask, ...
  texts: Record<string, string>;
  /// The countries of each side, by name, with their number of groups.
  coalitions: Record<string, { id: number; name: string; groups: number }[]>;
  version: number | null;
  state: DocState;
}
export interface SettingChange {
  path: string[];
  /// null removes the value.
  value: unknown;
}
/// Moves countries with their groups to another side.
export const moveCountries = (moves: { id: number; side: string }[]) => invoke<EditResult>("move_countries", { moves });
export const missionSettings = () => invoke<SettingsView>("mission_settings");
export const setMissionSettings = (label: string, changes: SettingChange[], texts?: Record<string, string>) =>
  invoke<SettingsView>("set_mission_settings", { label, changes, texts: texts ?? null });

/// A drawing with DCS's fields: `mapX` north, `mapY` east; `points` relative
/// to them (x north, y east); `angle` degrees clockwise; colours 0xrrggbbaa.
export interface Drawing {
  primitiveType: "Line" | "Polygon" | "TextBox" | "Icon";
  name: string;
  mapX: number;
  mapY: number;
  colorString: string;
  visible: boolean;
  hiddenOnPlanner?: boolean;
  lineMode?: "segments" | "segment" | "free";
  polygonMode?: "circle" | "oval" | "rect" | "free" | "arrow";
  fillColorString?: string;
  style?: string;
  thickness?: number;
  closed?: boolean;
  points?: { x: number; y: number }[];
  angle?: number;
  radius?: number;
  /// Half axes of an oval, north and east before turning.
  r1?: number;
  r2?: number;
  /// Of a rectangle: height north, width east before turning.
  width?: number;
  height?: number;
  length?: number;
  text?: string;
  font?: string;
  fontSize?: number;
  borderThickness?: number;
  file?: string;
  scale?: number;
}
/// A drawing's place, and its name to notice another one there.
export interface DrawingAt {
  layer: string;
  index: number;
  name: string;
}
export interface DrawingsView {
  /// The lowest first, as are the objects.
  layers: { name: string; visible: boolean; objects: Drawing[] }[];
  /// Per role and side: hidden on the F10 map.
  hidden: Record<string, Record<string, boolean>>;
  /// What an edit changed or made, where it is now.
  touched: DrawingAt[];
  state: DocState;
}
export type DrawingOp =
  | { op: "add"; layer: string; object: Drawing }
  | { op: "set"; at: DrawingAt; values: Partial<Drawing> }
  | { op: "delete"; at: DrawingAt }
  /// `to` null: on top.
  | { op: "move"; at: DrawingAt; layer: string; to: number | null }
  | { op: "layer"; layer: string; visible: boolean }
  | { op: "hide"; role: string; side: string; hidden: boolean };
export interface DrawingIcon {
  file: string;
  hint: string;
}
/// A trigger zone, in map metres (also one linked to a unit).
export interface Zone {
  id: number;
  name: string;
  shape: "circle" | "quad";
  east: number;
  north: number;
  radius: number;
  /// A quad's corners: east, north.
  points: [number, number][];
  /// Red, green, blue, opacity: 0 to 1.
  color: [number, number, number, number];
  hidden: boolean;
  properties: { key: string; value: string }[];
  /// The unit it moves with.
  link: number | null;
  link_name: string | null;
  /// Trigger rules and script files that use it.
  triggers: string[];
  scripts: string[];
}
export interface ZonesView {
  zones: Zone[];
  touched: number[];
  state: DocState;
}
export type ZoneValues = Partial<
  Pick<Zone, "name" | "shape" | "east" | "north" | "radius" | "points" | "color" | "hidden" | "properties">
>;
export type ZoneOp =
  | { op: "add"; values: ZoneValues }
  | { op: "set"; id: number; values: ZoneValues }
  | { op: "link"; id: number; unit: number | null }
  | { op: "delete"; id: number };
export const missionZones = () => invoke<ZonesView>("mission_zones");
export const editZones = (label: string, ops: ZoneOp[]) => invoke<ZonesView>("edit_zones", { label, ops });

export const missionDrawings = () => invoke<DrawingsView>("mission_drawings");
export const editDrawings = (label: string, ops: DrawingOp[]) => invoke<DrawingsView>("edit_drawings", { label, ops });
export const drawingIcons = (dcs: string | null) => invoke<DrawingIcon[]>("drawing_icons", { dcs });
export const drawingFile = (kind: "icon" | "font", name: string, dcs: string | null) =>
  invoke<ArrayBuffer>("drawing_file", { kind, name, dcs });

export interface TriggerField {
  id: string;
  label: string;
  /// The DCS editor's widget: combo, spin, text, edit, medit, checkbox, number, ...
  type: string;
  default?: unknown;
  min?: number;
  max?: number;
  step?: number;
  /// Choices from the mission: groups, units, zones, ...
  list?: string;
  /// Fixed choices: [value, label].
  options?: [unknown, string][];
  /// How the value goes into the code: dict, resource, task, weapon, airdrome, ...
  code?: string;
}
export interface TriggerPredicate {
  name: string;
  label: string;
  pseudo?: boolean;
  fields: TriggerField[];
}
export interface TriggerCatalog {
  types: { name: string; label: string }[];
  events: [string, string][];
  conditions: TriggerPredicate[];
  actions: TriggerPredicate[];
}
export interface TriggerItem {
  predicate: string;
  [field: string]: any;
}
export interface TriggerRule {
  predicate: string;
  eventlist?: string;
  comment?: string;
  colorItem?: string;
  rules: TriggerItem[] | Record<string, never>;
  actions: TriggerItem[] | Record<string, never>;
  [field: string]: any;
}
export interface ListItem {
  id: any;
  name: string;
  category?: string;
  side?: string;
  type?: string;
  canCargo?: boolean;
}
export interface TriggersView {
  rules: TriggerRule[];
  lists: Record<string, ListItem[]>;
  state: DocState;
}
export interface RuleEdit {
  /// 1-based index the rule has now; null for a new rule.
  from: number | null;
  /// The changed rule; null keeps it unchanged.
  rule: TriggerRule | null;
}
export const triggerCatalog = () => invoke<TriggerCatalog>("trigger_catalog");
export const missionTriggers = () => invoke<TriggersView>("mission_triggers");
export const setTriggers = (label: string, rules: RuleEdit[]) => invoke<TriggersView>("set_triggers", { label, rules });

export interface TemplateGroupView {
  name: string;
  category: string;
  /// Unit type, east and north relative to the template's origin.
  units: [string, number, number][];
  /// The route: east and north relative to the origin.
  route: [number, number][];
}
export interface TemplateView {
  /// "repo" or "library".
  source: string;
  path: string;
  name: string;
  description: string;
  side: string;
  country: string;
  groups: TemplateGroupView[];
  error: string | null;
}
export interface TemplatesView {
  templates: TemplateView[];
  library: string | null;
  state: DocState | null;
}
export const templates = () => invoke<TemplatesView>("templates");
export const saveTemplate = (file: string, radius: number, name: string, description: string, to: string, replace: boolean) =>
  invoke<TemplatesView>("save_template", { file, radius, name, description, to, replace });
export const deleteTemplate = (source: string, path: string) => invoke<TemplatesView>("delete_template", { source, path });
export const copyTemplate = (source: string, path: string, to: string, replace: boolean) =>
  invoke<TemplatesView>("copy_template", { source, path, to, replace });
/// `turn`: radians clockwise around the template's origin.
export const placeTemplate = (
  source: string,
  path: string,
  side: string,
  country: string,
  east: number,
  north: number,
  turn: number,
) => invoke<EditResult>("place_template", { source, path, side, country, east, north, turn });

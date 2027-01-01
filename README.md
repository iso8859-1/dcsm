# DCS mission editor (working title)

A mission editor for DCS World that stores missions as git-friendly text files.
The `.miz` is a build output; the repository is the source of truth. Missions
stay compatible with the DCS mission editor (import after editing there).

**Installing it**: see the [installation instructions](docs/install.md): the
setup program, and what to do once in DCS.

**Using it**: see the [user guide](docs/README.md): [map data](docs/maps.md),
[the editor](docs/editor.md), [scripting with VS Code](docs/scripting.md),
[git and teamwork](docs/git.md), [LLM access (MCP)](docs/mcp.md),
[the command line tool](docs/dcsm.md). The rest of this file is the technical reference.

## Layout

| Path | Purpose | Status |
|---|---|---|
| `crates/dcs-lua` | Parser/serializer for the Lua *data* in `.miz` files (never executes code) | working |
| `crates/dcs-miz` | `.miz` zip container read/write, deterministic output | working |
| `crates/dcs-model` | Typed mission model with pass-through of unknown fields | groups, units, routes |
| `crates/dcs-repo` | Git-friendly folder format (one file per group) | working |
| `crates/dcs-terrain` | Terrain data sampled by DCS: export missions, cache, height/surface queries | working |
| `crates/dcs-frameworks` | Scripting frameworks (MIST, MOOSE, CTLD, CSAR, Skynet): download and add to a mission | working |
| `crates/dcs-git` | Protection against importing a stale `.miz` (records what each `.miz` was built from) | working |
| `crates/dcs-api` | The mission editing operations, shared by the editor and the MCP server | working |
| `crates/installer` | `cargo installer`: builds the Windows installer ([how](docs/README.md#making-an-installer)) | working |
| `crates/dcs-mcp` | MCP server: LLM clients read and edit missions with the editor's operations | working |
| `crates/dcsm-cli` | `dcsm` command line tool | working |
| `apps/editor` | Tauri app (Rust backend, TypeScript + deck.gl UI): map viewer for missions and terrain | started |
| `dcs-scripts` | Further Lua scripts that run inside DCS (unit data export) | planned |
| `corpus` | Local test missions (git-ignored) | |

## dcsm

```
cargo run --release -p dcsm-cli -- <command>

dcsm import   <file.miz> <repo>        .miz -> mission repository (run again after DCS-editor saves)
dcsm build    <repo> <file.miz>        mission repository -> .miz
              [--external-scripts]     ... with scripts run from the repository (see Scripting)
dcsm scripts  <repo>                   scripts and the trigger rules that load them
dcsm scripts  <repo> add <framework>   add or update MIST, MOOSE, CTLD, CSAR or Skynet
dcsm scripts  <repo> remove <framework>
dcsm scripts  <repo> new <name>        new script, loaded at mission start
dcsm inspect  <file.miz>               entries and top-level mission structure
dcsm check    <files or dirs...>       round-trip check of all Lua data
dcsm catalog  <files or dirs...>       every key path in the data, with types and counts (TSV)
dcsm terrain missions <map> [--step m] export missions for a map (overview first, then tiles)
dcsm terrain missions <map> --features  export missions for map objects, roads and railways
dcsm terrain missions <map> --objects   export mission for all map objects by id (single trees)
dcsm terrain missions <map> --geo       export mission for DCS's latitude/longitude conversion
dcsm terrain missions <map> --everything  one mission for all of the above after the overview
                                          (resumes: leaves out what is imported already;
                                          --coarse-roads: roads from 1 km cells only)
dcsm terrain missions <map> --los       check of the line of sight against DCS's land.isVisible
dcsm terrain forest <map>               forests from ESA WorldCover (needs --geo)
dcsm terrain import                    finished exports -> local terrain cache
dcsm terrain hook [--remove]           DCS hook for parking stand names
dcsm terrain info [<map>]              cached grids and airfields
dcsm terrain height <map> <x> <z>      height and surface at a point
dcsm mcp [--open <repo or .miz>]       MCP server on stdin/stdout (see LLM access)
         [--http <address>]            ... over HTTP instead
```

## Mission repository layout

```
dcsm.lua                                       format version
data/mission.lua                               mission table without groups and editor state
data/warehouses.lua, data/l10n/...            other Lua data of the .miz
scripts/*.lua                                  the mission's scripts (l10n/DEFAULT/*.lua in the .miz), byte for byte
files/...                                      all other .miz entries (theatre, images, sounds), byte for byte
groups/<side>/<country>/<category>/<name>.lua  one file per group, with its units and route
templates/<name>.lua                           templates (not part of the .miz)
.dcsm/editor.lua                               DCS editor map view and currentKey (per user, git-ignored)
.dcsm/options.lua                              your own game settings from the .miz (per user, git-ignored)
```

- `options` in a `.miz` holds the saving player's game settings (graphics, plugins,
  player name), not mission data. Settings a mission enforces are in
  `mission.forcedOptions` and stay in git. A mission built without `options`
  loads and flies normally in DCS.
- `data/warehouses.lua` is stored sparse: values equal to the DCS editor's default
  warehouse record are left out and written back by the build. Keys an older
  mission did not have are listed in `_absent`, so the round trip stays exact.
- For warehouses with limited stock, the DCS editor writes an entry for every
  aircraft and weapon type installed on the saving machine, mods included. The
  repository keeps only entries that differ from the default (`initialAmount = 100`),
  marked `_fill = true`; your installed types go to `.dcsm/warehouse-types.lua` on
  import, and the build re-expands the lists from it. Without that file the build
  fails rather than write a sparse list: tested in DCS, the game (unlike the editor)
  gives missing types 0 stock. Importing into an existing repository keeps entries
  for types the saving machine does not have, so a save without some mod does not
  lose your settings for it. Weapon lists are sorted by `wsType`.

- Group order is not stored; the build sorts groups by `groupId`.
- Group names that collide on a case-insensitive file system get `~<groupId>` appended.
- `groupId`/`unitId` are kept (tasks and triggers reference them); the build rejects duplicates.
- `import` also creates `.gitignore` and `.gitattributes` for the repository if missing.

### Importing a stale `.miz`

A `.miz` is a full snapshot, so a plain import would revert anything changed
after the `.miz` was built (e.g. pulled changes of a colleague). In a git
repository dcsm prevents that:

- `build` records the state the `.miz` was built from, uncommitted changes
  included (a snapshot commit on no branch, made with a temporary index), in a
  local ref `refs/dcsm/<name>-<hash>` per `.miz` path (git does not push these).
- `import` commits the `.miz` on top of that snapshot, in a temporary worktree:
  that commit holds exactly the changes made in the DCS editor. It then applies
  them to the repository's files: files not changed here since the build take
  the import; files changed on both sides are merged with `git merge-file`, and
  conflicts are left with conflict markers (the command fails and names them).
  Nothing is committed: review with `git diff`, then commit.
- The ref then moves to the import commit, so editing and importing the same
  `.miz` again imports only the new changes.
- A `.miz` dcsm did not build here is compared with the latest commit, with a
  note.

The editor does the same with "Import .miz" (the `.miz` built last, or
another). It remembers when it built the `.miz` and offers the import when
the file was saved again since (in the DCS mission editor). With uncommitted
changes it offers to commit first, import anyway, or discard them (back to
HEAD) and import. "Undo import" writes the changed files back as they were
and restores the `.miz`'s record; it refuses if a file changed since.

## Mission settings

The editor's Mission tab: name, situation and task texts (stored in the
mission's dictionary), date and start time, weather (temperature, QNH, wind
at three heights, turbulence, the DCS cloud presets with their base, simple
clouds, visibility, fog, dust, ice halo), the options a mission can enforce,
and the bullseyes. Coalitions are shown but cannot be changed yet. Dynamic
weather (pressure systems) is kept as it is. Every change is undoable.

## Triggers

The editor's Triggers tab: the mission's rules with their type (once,
continuous, mission start, front condition), event, conditions (joined by
AND, with OR between groups) and actions, as in the DCS editor. Fields offer
the mission's groups, units, zones, countries, airfields and resource files;
texts are kept in the mission's dictionary. Changed rules are compiled into
`trig` exactly as the DCS editor compiles them; unchanged rules keep their
code. Rules that load scripting frameworks are changed in the Scripts tab.

The catalog of conditions and actions (`crates/dcs-repo/src/triggers.json`)
comes from the DCS editor's own scripts; after a DCS update, refresh it with
`python crates/dcs-repo/tools/extract_triggers.py "C:/Games/DCS World"
crates/dcs-repo/src/triggers.json` (needs `pip install lupa`). The compiler
is checked against real missions:

```
DCSM_CORPUS="%USERPROFILE%/Saved Games/DCS/Missions" cargo test -p dcs-repo --test trigger_corpus -- --nocapture
```

## Templates

A template is a group, or several groups around it, saved with everything
it has (unit types, skills, loadouts, routes, tasks) to be placed again. In
the editor's Templates tab: select a group, name the template, optionally
include the groups of its side within some distance (a SAM site of several
groups), and save it to the mission (`templates/` in the repository, shared
through git and kept when a `.miz` is imported again) or to your library
(`%LOCALAPPDATA%\dcsm\templates`, for all missions). Copy templates between
the two with one click.

Ready-made SAM sites are in [`templates/`](templates/README.md): copy them to
the library.

To place one, choose the side and country and press Place: the template
follows the pointer on the map, the mouse wheel turns it around its first
unit (15° a step, with Shift 5°; unit headings turn too), a click places it
and Esc cancels. Placed groups get new ids (tasks referring to each other
follow), unique names and the next free flight numbers; aircraft saved at an
airfield, FARP or ship start in the air. Placing is one undo step.

## LLM access (MCP)

`dcsm mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server: an LLM client such as Claude Code or Claude Desktop can open a
mission and read and edit it with the editor's own operations. Build it once
(`cargo build --release -p dcsm-cli`), then register it, for Claude Code:

```
claude mcp add --scope user dcsm -- D:/DCS/development/editor/target/release/dcsm.exe mcp
```

For Claude Desktop, in `claude_desktop_config.json`:

```json
{ "mcpServers": { "dcsm": { "command": "D:/DCS/development/editor/target/release/dcsm.exe", "args": ["mcp"] } } }
```

Then ask, for example: "open D:\DCS\missions\training, put two F-16s cold
on parking at Kobuleti as clients, a Russian SA-11 site 40 km north-east with
a message trigger when they enter its zone, and save".

The tools (54): open or make a mission and read it (summary, groups, countries,
unit types, airbases with free parking stands, terrain height,
latitude/longitude conversion); read a map's data from the DCS install, and
which maps need it; create, move, copy and delete groups, units and waypoints, and
change their properties and starts (parking is picked as in the editor: free
stands that fit the aircraft); templates; drawings on the map; mission
settings and briefing texts; trigger rules (missing fields get the DCS
editor's defaults, rules compile as the DCS editor compiles them); script
files and frameworks; undo and redo; save, build a `.miz`, git status and commit. Positions are map
metres (east, north) or latitude/longitude where the map's conversion was
exported (`dcsm terrain missions <map> --geo`).

Edits stay in the server's memory until it saves, as in the editor.
`open_mission` and `new_mission` refuse to drop unsaved edits unless told to.

### Live in the editor

While the editor runs, it serves the same tools at
`http://127.0.0.1:7457/mcp` (MCP over HTTP; another port with
`DCSM_MCP_PORT`), on the mission open in the editor: each change an LLM
makes shows on the map and in the panels at once, the status bar says which
tool ran, and Ctrl+Z undoes it like your own edits. If the LLM opens another
mission, the editor switches to it. Register it, for Claude Code:

```
claude mcp add --scope user --transport http dcsm-editor http://127.0.0.1:7457/mcp
```

The address is in the editor's status bar (bottom right), with a button to
turn the server off or on; "MCP not running" there means the port is taken
(hover for why). Only programs on this computer can
reach it; requests from web pages are refused. `dcsm mcp --http <address>`
serves the standalone server the same way.

## Scripting

Scripts are plain files in `scripts/`; open the repository in VS Code (the
Scripts tab has a button). `import` writes a `.luarc.json` for the Lua
extension (Lua 5.1, DCS's global objects). Format 1 repositories kept scripts
in `files/l10n/DEFAULT/`; they still build, and the next import moves them.

Two kinds of build:

- Normal: the scripts are in the `.miz`. For sharing and servers.
- `--external-scripts` (editor: "Build .miz with scripts from the
  repository"): each script in the `.miz` is replaced by a loader that runs the
  file from `scripts/` with `loadfile`. Edit in VS Code, restart the mission in
  DCS, and the change is there, without building again; Lua errors name the
  file in the repository. The triggers are the same as in a normal build, and
  importing such a `.miz` after saving it in the DCS editor keeps the
  repository's scripts. It only works on the computer it was built on, and
  needs a de-sanitized `MissionScripting.lua` (`os` and `io` not sanitized).

Frameworks (`dcsm scripts <repo> add moose`, or the Scripts tab) download the
current release from GitHub into `scripts/`. Each gets its own mission-start
trigger rule, `dcsm: MOOSE 2.9.19`, ahead of all other rules, so it is loaded
before the mission's own scripts; MIST comes before the frameworks that need
it. CTLD and CSAR bring the MIST version they are tested with, Skynet uses the
current MIST; none is added when the mission already loads a MIST. Commit the
files to keep the version; `add` again updates.

Changing triggers rewrites `trigrules` and the compiled `trig` table as the
DCS editor does when saving: rules that move keep their compiled code, the
code that calls them is rebuilt.

## Line of sight

"Line of sight" in the editor: click a point (or take the selected unit;
aircraft at their altitude) and the map shows what can be seen from it,
green, and what cannot, red, for targets at a chosen height above the ground
(ground vehicles, helicopters, low-flying aircraft, ...), within a radius of
up to 150 km. In the 3D view ("3D" in the toolbar) the colours lie on the
ground, and "Look from there" goes to the point.

It is computed from the cached heights (100 m grid) by a radial sweep. DCS's
own line of sight (`land.isVisible`) treats the earth as flat: checked on
Caucasus and Cold War Germany (65,000 lines each, from hilltops up to 30 km),
the flat model agrees with it in 99% of the lines, the curved ones in 95 to
97%. Flat is the default; geometric curvature and the 4/3 radar horizon can
be chosen. Buildings block the view as boxes (read from the DCS install);
forests do if chosen (15 m high, 50 m to see into them). Finer grids around
the point (about 2 m cells) show the shadows of single buildings. Neither was checked
against DCS. Ridges narrower than about 200 m are
smoothed out. `dcsm terrain missions <map> --los` makes a mission that asks
DCS's own `land.isVisible` along lines from a few hilltops; `dcsm terrain
import` then prints how well each curvature model agrees with it.

## Threat ranges

"Threats" in the editor draws the engagement and detection ranges of air
defences and ships, as circles on the map and domes in the 3D view. See
[the editor's guide](docs/editor.md#threat-ranges).

## Terrain data

`dcsm terrain read Caucasus` reads heights, roads and railways, forests
and the map objects with their ids from the map's files in the DCS install, in
about a minute (the ground mesh `.surface5`, the scene `.scn5` and the road network `.rn4`;
nothing there is
changed, and no map data comes with dcsm). Compared with DCS's own
`land.getHeight` at some 190 million land points inside four maps, 106 differ by
more than 1 m. It does not replace exported heights. Of 10.75 million exported map objects on Caucasus and Cold War Germany,
it finds all but 1,931 (vehicles and shelters that DCS adds on airfields; these
stay as exported). In 37 sampled tiles of Cold War Germany, 99.9 % of the exported
road points are within 10 m of its roads. The export missions leave roads out
once they are read.

The editor's *Read map* button does the same, and is offered when the map's files
changed since (`read.txt` in the cache has their sizes and dates, and which height
tiles came from them: these are read again, exports stay).

It also reads runways, parking stands and taxiways (`AirfieldsTaxiways/*.rn4`)
and adds them to the exported airfields. A map without an export gets its
airfields from these files alone: DCS's airfield ids are in the map's `Radio.lua`
(right for all 266 airfields that have a radio on four maps), its position is 30 m
to the left of the first runway's start, and the stand types tell who can park.
Helipads without a radio have no known id and are left out until DCS exports them.
All 14,607 exported spots of four maps are there with the same number, within
5 cm, and so are the stand names where the hook exported them (Caucasus).
Runways are taken from the files: at airfields with several, DCS's
`getRunways` mixes up their names, lengths and directions.

The rest DCS exports itself, by missions that sample its terrain (and all of the
above, if a DCS update makes the files unreadable):

1. `dcsm terrain missions Caucasus` writes an *overview* mission to
   `Saved Games\DCS\Missions\dcsm-terrain\Caucasus`. Run it in DCS: it finds
   the map's land area, samples heights and surface types (land, water, road,
   runway) every 1 km and exports the airfields with runways and parking.
   Progress is shown on screen; it writes to `Saved Games\DCS\dcsm-terrain`.
2. `dcsm terrain import` stores finished exports in the local cache
   (`%LOCALAPPDATA%\dcsm\terrain`, compressed grids per map; Caucasus at
   100 m is 44 MB) and deletes the export files.
3. `dcsm terrain missions Caucasus --step 100` then writes one mission per
   tile with land at 100 m (400 km tiles, half a minute to two minutes each;
   50 m gives 200 km tiles, 25 m 100 km tiles), plus one mission that runs all
   tiles one after another (at 100 m: Caucasus 12 tiles, Syria 16, GermanyCW
   12, Afghanistan 30). Run what you need, and import again: each tile is
   written when it is finished. `--tile <km>` sets another tile size.
4. `dcsm terrain missions Caucasus --features` writes missions for the *map
   features* in 50 km tiles with land: the map objects (buildings, bridges,
   light poles, ...: DCS's id as used by triggers, type, position, heading,
   size) and the roads and railways. DCS has no list of roads, so the mission
   moves the centre of every 1 km cell to the closest road and joins
   neighbouring cells with DCS's route along the roads. A cell's closest road
   is only one road, so each 1 km cell with a road nearby is sampled again
   every 250 m: points off the roads traced so far (side roads, the second
   track of a railway) are joined to their neighbours by routes too. The
   import merges the overlapping routes into one network. DCS's route search
   is slow on large maps (Cold War Germany: 20 to 50 ms a route, against
   about 2 ms on Caucasus); there `--coarse-roads` leaves out the 250 m pass
   and halves the time (Cold War Germany: some 4 to 6 hours for the features). The same missions sample water at 10 m along shores and
   rivers (following rivers narrower than the 100 m grid from cell to cell),
   which the map draws instead of the grid's water.
5. `dcsm terrain missions Caucasus --objects` writes one mission that looks up
   every map object by its id (2 to 3 minutes): mission scripts cannot search
   for trees, but every map object has an id. It counts the objects per type
   and 100 m cell; the editor draws the trees (11 million on Caucasus: those
   in towns, along roads and fields) on its Forest layer. The ids start a
   little below the lowest map object of the features export: lower ids are
   airfields and units, and reading some of those by id crashes DCS.
6. DCS's forests are not map objects, and mission scripts cannot read them.
   `dcsm terrain read` has them from the map's files. Without it,
   `dcsm terrain forest Caucasus` takes tree cover from ESA WorldCover (open land-cover data, 10 m): it downloads the tiles the
   map needs (Caucasus: 17 tiles, 840 MB, kept in `%LOCALAPPDATA%\dcsm\worldcover`
   and only needed to run it again) and stores the tree cover of every 50 m
   cell (4 to 5 minutes). It places them with DCS's own conversion between
   map coordinates and latitude/longitude, from the short mission of
   `dcsm terrain missions Caucasus --geo`. Forests: © ESA WorldCover project
   2021 / Contains modified Copernicus Sentinel data (2021) processed by ESA
   WorldCover consortium (CC BY 4.0); the editor shows this credit with the
   Forest layer.

The editor's Towns layer shades built-up areas from the buildings of the
features export (the share of the ground they cover).

Queries use the finest grid at a point. The missions need file access for
mission scripts: in `<DCS install>\Scripts\MissionScripting.lua` comment out
`sanitizeModule('io')` (keep `os` and `lfs` sanitized; DCS updates restore the
file). Without it, the mission says so on screen and stops.

Parking stand names (the `parking_id` that decides where DCS puts a parked
aircraft) are not available to mission scripts. `dcsm terrain hook` installs a
small hook in `Saved Games\DCS\Scripts\Hooks` that asks DCS's terrain module
for them when a dcsm export mission loads; the overview mission adds them,
with each spot's size and whether it is a shelter or for helicopters, to its
airfield data. It also writes the sizes of all aircraft types (span,
length, height) from DCS's unit database, which import keeps for all maps,
so that the editor only offers stands an aircraft fits on. The hook does
nothing in other missions. Without it the overview mission says so at the
end. `dcsm terrain read` adds missing stand names too, with the size in the
stand type's name (on Caucasus DCS's own sizes are larger for some types); the
sizes of the aircraft come only from the hook.

Measured on Caucasus: DCS heights differ from real-world elevation data
(Copernicus GLO-30) by a median of 3 m on flat ground but 20–30 m in mountains
(10% of points over 60–95 m), and the map edges are synthetic terrain. Real
DEMs can serve as a background, but placement needs DCS's own heights.

## Tests

```
cargo test --workspace
```

The corpus tests round-trip every `.miz` in `corpus/` (or the folders in `$DCSM_CORPUS`,
a path list), both through the Lua layer and through the repository format.

## License

Licensed under either of the [MIT license](LICENSE) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option. Unless you
state otherwise, any contribution you submit for inclusion in this work, as
defined in the Apache-2.0 license, is licensed as above, without any
additional terms or conditions.

# Map data

The editor draws the DCS map itself: terrain and water, roads and railways,
buildings and towns, forests, airfields with their parking spots. The data
comes from your own DCS, and is kept on your computer
(`%LOCALAPPDATA%\dcsm\terrain`) for every mission on that map.

## Reading a map (about a minute, without running DCS)

Choose the map in the toolbar, then **Read map** beside it. That is all a map
needs. The editor offers it by itself for a map that is not read yet, and again
when a DCS update has changed the map. You can go on working meanwhile. An LLM
can do it too ([MCP](mcp.md)), and so can the command line:

```
dcsm terrain read Caucasus
```

This reads the map's files in your DCS install (found through the registry;
else `--dcs <folder>`) and changes nothing there. It never replaces heights
that DCS exported. Heights it read itself before are read again when the map's
files changed. `--step 50` gives finer heights (about four times the space).

- Heights and surface types agree with what DCS reports. Only lakes are about
  a metre too low, where there is no export: the files have the lake bed.
- Roads and railways are DCS's own network, complete. Farm tracks and ramps
  show when zoomed in.
- Airfields have their runways, taxiways and parking spots, and DCS's ids.
  Some names are a little different from DCS's (Anapa: Anapa-Vityazevo).
- The forests are the map's own.
- Buildings, bridges and other map objects are the ones mission scripts can
  find, with their DCS ids (for triggers), hit points and exact sizes.

The files' format is not documented. A DCS update may change it; the command
then stops with an error, and the exports below still work.

## What only DCS itself can tell

For these, DCS has to run an export mission:

| Data | Mission | Without it |
|---|---|---|
| **Unit types, countries, aircraft sizes and what aircraft can carry** (once for all maps; again after installing mods or when DCS adds units) | any one, with the hook (below) | no units to choose for new groups; parking spots are not checked for size; only ready-made loadouts |
| **Helipads without a radio** (most of them: 144 in Syria, 109 in Cold War Germany) and DCS's own airfield names | the overview | these helipads are missing: no parking there, not in lists |
| Latitude and longitude | `--geo` | an LLM can only use map metres |
| Water at 10 m along rivers and shores; a few vehicles and shelters on airfields | `--everything` | coarser shores |

**The DCS exports menu** (toolbar, right of Read map) does all of this without
the command line: it installs, updates and removes the hook, writes the
overview, latitude/longitude and "everything else" missions for the map on
screen, says what to do in DCS, and imports what the missions exported. If
missions may not write files yet, it says which line to change; it does not
change DCS's files itself. The rest of this page is the same by hand.

## Before the first export mission

**1. Allow the missions to write files.** DCS keeps mission scripts away
from your files. Open `<DCS install>\Scripts\MissionScripting.lua` in a
text editor and put `--` in front of the line `sanitizeModule('io')`:

```lua
	sanitizeModule('os')
	--sanitizeModule('io')
	sanitizeModule('lfs')
```

Keep `os` and `lfs` as they are. A DCS update puts the file back; do it
again before the next export. Without it, an export mission says so on
screen and stops. If you want to be careful: undo the change after you have
exported your maps (missions from the internet could otherwise write files
too).

**2. Install the dcsm hook** (once):

```
dcsm terrain hook
```

It puts a small script into `Saved Games\DCS\Scripts\Hooks`. When an export
mission runs, it reads the names and sizes of the parking spots and the
sizes of all aircraft, which mission scripts cannot see. The editor needs
them to put aircraft on the right parking spots. In other missions the hook
does nothing. `dcsm terrain hook --remove` removes it.

## Exporting a map

The steps for Caucasus; other maps work the same (`Syria`, `GermanyCW`,
`Afghanistan`, ...: the map names as DCS writes them).

### 1. Overview (a few minutes)

```
dcsm terrain missions Caucasus
```

This writes export missions to
`Saved Games\DCS\Missions\dcsm-terrain\Caucasus`. Open
`dcsm-terrain Caucasus_overview.miz` in DCS and fly it (any slot; the
mission shows its progress on screen). It finds the land, samples the
ground every kilometre and exports the airfields with runways and parking.
When it says it is done, leave the mission, then:

```
dcsm terrain import
```

The import moves finished exports into the cache and deletes the export
files. The editor now shows a coarse map with all airfields.

### 2. Everything else, in one mission (minutes; hours if the map is not read)

```
dcsm terrain missions Caucasus --everything
```

This writes one more mission, `dcsm-terrain Caucasus_everything.miz`, which
exports the rest:

- terrain at 100 m in tiles,
- map objects (buildings, bridges, ...), roads and railways (the slowest part;
  not if the map is read), rivers and shores,
- every map object by its id (single trees, for the Forest layer; not if
  the map is read),
- DCS's conversion between map positions and latitude/longitude.

For a map that is not read, run it when you can leave the computer alone:
Caucasus takes a few hours,
Cold War Germany much longer (its road network is slow to trace;
`--coarse-roads` halves that by tracing roads more coarsely). Every tile is
saved as soon as it is finished, so you can stop the mission at any time:
run `dcsm terrain import`, and the next `dcsm terrain missions Caucasus
--everything` writes a mission that leaves out what is imported already.
Running the same mission again also skips the tiles it finished before.

When it is done:

```
dcsm terrain import
```

Tips:

- DCS runs the export at the same speed whether its window is in front or
  not, but don't let the computer sleep.
- `dcsm terrain info` shows what the cache holds per map;
  `dcsm terrain info Caucasus` the details.

### 3. Forests from satellite data (only if the map is not read; needs internet)

Without `dcsm terrain read`, dcsm can take forests from open land-cover data
(ESA WorldCover). It shows real tree cover, which also has orchards and
gardens where DCS has no forest:

```
dcsm terrain forest Caucasus
```

It downloads the data tiles the map needs (several hundred MB, kept in
`%LOCALAPPDATA%\dcsm\worldcover`; you can delete them afterwards) and stores
the tree cover. It needs the latitude/longitude conversion from step 2.

## Exporting parts only

Instead of `--everything`, single parts:

| Command | Exports |
|---|---|
| `dcsm terrain missions <map> --step 100` | terrain at 100 m, one mission per tile plus `..._100m_all.miz` for all tiles (`--step 50` or `25`: finer, more tiles) |
| `dcsm terrain missions <map> --features` | buildings, bridges, roads, railways, rivers and shores |
| `dcsm terrain missions <map> --objects` | every map object by id (single trees) |
| `dcsm terrain missions <map> --geo` | the latitude/longitude conversion |
| `dcsm terrain missions <map> --los` | a check of dcsm's line of sight against DCS's own |

After each: run the mission(s) in DCS, then `dcsm terrain import`.

## In the editor

The map's layers can be switched in the toolbar: Roads, Buildings (when
zoomed in), Towns (built-up areas) and Forest. The status bar shows the
height and surface under the mouse pointer. Choose another map with the
map selector (right of the toolbar); opening a mission switches to its map.

## When something goes wrong

- **"io is not available"** in the mission: `MissionScripting.lua` was not
  changed, or DCS was not restarted after the change, or an update reset it.
- **The overview mission says parking names are missing**: install the hook
  (`dcsm terrain hook`) and restart DCS.
- **DCS seems stuck**: the big exports show progress on screen and in
  `Saved Games\DCS\Logs\dcs.log`; some steps take minutes without a visible
  change. Stopping loses at most the tile in progress.
- **The import says nothing was found**: the files are in
  `Saved Games\DCS\dcsm-terrain`; only finished files are imported.

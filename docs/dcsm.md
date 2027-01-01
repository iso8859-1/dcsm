# The command line tool dcsm.exe

`dcsm.exe` does without the editor what is useful in a terminal, in scripts
or for LLM programs: turn a `.miz` into a mission folder and back, manage
scripts, read maps, serve missions over MCP. You don't need it to use the
editor.

## Calling it

The installer puts it beside the editor, in `%LOCALAPPDATA%\dcsm editor`. In
PowerShell:

```
& "$env:LOCALAPPDATA\dcsm editor\dcsm.exe" --help
```

To write just `dcsm`, as these guides do, either define it for the open
PowerShell window:

```
Set-Alias dcsm "$env:LOCALAPPDATA\dcsm editor\dcsm.exe"
```

or add the folder to your `PATH` for good: search for "environment variables"
in the start menu, edit `Path` of your user, add
`%LOCALAPPDATA%\dcsm editor`, and open a new terminal.

`dcsm <command> --help` shows all options of a command, `dcsm --version` the
version. Put paths with spaces in quotes.

## Missions

| Command | What it does |
|---|---|
| `dcsm import <file.miz> <folder>` | `.miz` → mission folder, one file per group |
| `dcsm build <folder> <file.miz>` | mission folder → `.miz` |

**`import`** can be run again after you saved the mission in the DCS mission
editor: groups you did not touch keep identical files. It replaces the folders
`data`, `files`, `groups` and `scripts`, and nothing else. If the folder is in
git, the import is committed and merged with what was committed since the
`.miz` was built ([Git and teamwork](git.md)). `--force` allows a folder that
is not empty and not a mission folder yet.

**`build --external-scripts`** leaves the scripts out of the `.miz`, which
then runs them from the mission folder: edit a script, restart the mission,
done. Such a `.miz` only works on your computer
([Scripting](scripting.md)).

```
dcsm import "C:\Users\me\Saved Games\DCS\Missions\training.miz" D:\missions\training
dcsm build D:\missions\training "C:\Users\me\Saved Games\DCS\Missions\training.miz"
```

Save the mission in the editor before you build it here, and don't import into
a folder that has unsaved changes in the editor.

## Scripts

| Command | What it does |
|---|---|
| `dcsm scripts <folder>` | lists the scripts and the triggers that load them |
| `dcsm scripts <folder> add <framework>` | downloads the current MIST, MOOSE, CTLD, CSAR or Skynet, or updates it, and loads it at mission start before all other scripts |
| `dcsm scripts <folder> remove <framework>` | removes one added that way, with its trigger |
| `dcsm scripts <folder> new <name>` | creates `scripts\<name>.lua` and loads it at mission start, after all other triggers |

More: [Scripting with VS Code](scripting.md).

## Maps

`<map>` is the name DCS uses: `Caucasus`, `Syria`, `GermanyCW`,
`Afghanistan`, ...

| Command | What it does |
|---|---|
| `dcsm terrain read <map>` | reads the map from your DCS install, as **Read map** in the editor |
| `dcsm terrain info [<map>]` | shows the map data you have |
| `dcsm terrain height <map> <x> <z>` | height and surface at a point, in DCS's metres (x north, z east) |
| `dcsm terrain hook` | installs or updates the DCS hook; `--remove` removes it |
| `dcsm terrain missions <map>` | writes export missions to fly in DCS: first the overview, then what you choose with an option |
| `dcsm terrain import` | imports what the missions exported |
| `dcsm terrain forest <map>` | forests from satellite data, for a map that is not read |

The **DCS exports** menu of the editor does the same as `hook`, `missions` and
`import`. What the exports are for, and the options of `missions`, are in
[Map data](maps.md).

- `read --step 50` stores finer heights than the usual 100 m.
- `read --dcs <folder>`: the DCS install, if it is not found by itself.
- `--saved-games <folder>`: DCS's folder in Saved Games, if it is not
  `Saved Games\DCS`.
- `--cache <folder>`: another place for the map data than
  `%LOCALAPPDATA%\dcsm\terrain`. The editor only uses the usual one.

```
dcsm terrain read Syria
dcsm terrain height Caucasus -355000 617000
```

## LLM access

| Command | What it does |
|---|---|
| `dcsm mcp` | lets an LLM program read and edit missions without the editor; the program starts it itself |
| `dcsm mcp --open <folder or .miz>` | ... with this mission open |
| `dcsm mcp --http 127.0.0.1:7458` | ... over HTTP, at `http://127.0.0.1:7458/mcp` |

To set it up, and for the editor's own MCP server: [LLM access](mcp.md).

## Looking into .miz files

These only read.

| Command | What it does |
|---|---|
| `dcsm inspect <file.miz>` | lists the files in a `.miz` and the main parts of the mission |
| `dcsm check <files or folders>` | checks that dcsm reads and writes all data of these missions without loss; worth a try with a mission that behaves oddly |
| `dcsm catalog <files or folders>` | every data field in these missions, with its types and how often it occurs (tab-separated) |

`check` and `catalog` also look into the folders in a folder.

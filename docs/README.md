# dcsm user guide

dcsm is a mission editor for DCS World that keeps missions as text files in
a folder, ready for git. The `.miz` that DCS loads is built from that
folder. Missions stay compatible with the DCS mission editor, so you can
always go back and forth.

| Guide | What it covers |
|---|---|
| [Map data](maps.md) | Letting DCS export its maps once, so the editor can draw them |
| [The editor](editor.md) | Opening missions, placing and editing groups, settings, triggers, templates, drawings, line of sight |
| [Scripting with VS Code](scripting.md) | Script files, frameworks (MOOSE, MIST, ...), live scripts while you develop |
| [Git and teamwork](git.md) | Committing, sharing, merging, going back and forth with the DCS editor |
| [LLM access (MCP)](mcp.md) | Letting Claude or another LLM read and edit missions |

## Getting started

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and
[git](https://git-scm.com). In the dcsm folder:

```
cargo build --release -p dcsm-cli
```

This builds the command line tool `target\release\dcsm.exe`. Put that folder
on your `PATH`, or call it with its full path. The guides write `dcsm`.

Start the editor:

```
cd apps\editor
npm install
npx tauri dev
```

### Making an installer

To install the editor like other programs, or to give it to others, build an
installer (on Windows, in the dcsm folder):

```
cargo installer
```

It ends with the path of the setup program,
`target\release\bundle\nsis\dcsm editor_<version>_x64-setup.exe`. That
program needs no administrator and installs, for the current user:

- the editor, in `%LOCALAPPDATA%\dcsm editor` and the start menu,
- the command line tool `dcsm.exe`, in the same folder,
- the SAM templates, into the personal library
  (`%LOCALAPPDATA%\dcsm\templates`). Templates that are already there stay as
  they are. Uninstalling leaves the library and the map data alone.

The computer it runs on needs neither Rust nor Node.js, only git for the
mission history. The setup program is not signed, so Windows may warn before
it runs. The version is the one in `Cargo.toml`.

Then:

1. **Export the maps you fly on**: [Map data](maps.md). The editor works
   without map data, but shows only the mission's units on a blank map and
   cannot offer parking spots.
2. **Open a mission**: "New mission…" starts an empty one. "Open .miz…" opens any `.miz`. "Save as repository…"
   turns it into a mission folder; from then on, open that folder with
   "Open repository…". See [The editor](editor.md).
3. **Build and fly**: "Build .miz" writes the `.miz` for DCS. Changes you then make
   to it in the DCS mission editor come back with "Import .miz"; the editor
   offers that by itself when it sees the file was saved.

## Words used in the guides

- **Mission repository** (or mission folder): the folder that holds a
  mission as text files, one file per group. It is the source of truth; the
  `.miz` is built from it.
- **Map metres**: positions on a DCS map. *East* and *north* in metres from
  the map's origin, as in DCS (where they are called z and x).
- **Side**: blue, red or neutrals.

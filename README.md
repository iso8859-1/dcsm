# DCS mission editor (working title)

A mission editor for DCS World that stores missions as git-friendly text files.
The `.miz` is a build output; the repository is the source of truth. Missions
stay compatible with the DCS mission editor (import after editing there).

## Layout

| Path | Purpose | Status |
|---|---|---|
| `crates/dcs-lua` | Parser/serializer for the Lua *data* in `.miz` files (never executes code) | working |
| `crates/dcs-miz` | `.miz` zip container read/write, deterministic output | working |
| `crates/dcs-model` | Typed mission model with pass-through of unknown fields | groups, units, routes |
| `crates/dcs-repo` | Git-friendly folder format (one file per group) | working; three-way import planned |
| `crates/dcs-terrain` | Map projections, heightmap and surface data | planned |
| `crates/dcsm-cli` | `dcsm` command line tool | working |
| `apps/editor` | Tauri app (Rust backend, TypeScript + MapLibre + Monaco UI) | planned |
| `dcs-scripts` | Lua scripts that run inside DCS to export terrain and unit data | planned |
| `corpus` | Local test missions (git-ignored) | |

## dcsm

```
cargo run --release -p dcsm-cli -- <command>

dcsm import   <file.miz> <repo>        .miz -> mission repository (run again after DCS-editor saves)
dcsm build    <repo> <file.miz>        mission repository -> .miz
dcsm inspect  <file.miz>               entries and top-level mission structure
dcsm check    <files or dirs...>       round-trip check of all Lua data
dcsm catalog  <files or dirs...>       every key path in the data, with types and counts (TSV)
```

## Mission repository layout

```
dcsm.lua                                       format version
data/mission.lua                               mission table without groups and editor state
data/warehouses.lua, data/l10n/...            other Lua data of the .miz
files/...                                      all other .miz entries (theatre, scripts, images), byte for byte
groups/<side>/<country>/<category>/<name>.lua  one file per group, with its units and route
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

## Tests

```
cargo test --workspace
```

The corpus tests round-trip every `.miz` in `corpus/` (or the folders in `$DCSM_CORPUS`,
a path list), both through the Lua layer and through the repository format.

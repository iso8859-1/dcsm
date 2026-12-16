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
| `crates/dcs-repo` | Git-friendly folder format (one file per group) | working |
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

### Importing a stale `.miz`

A `.miz` is a full snapshot, so a plain import would revert anything committed
after the `.miz` was built (e.g. pulled changes of a colleague). In a git
repository dcsm prevents that:

- `build` records the commit the `.miz` was built from, in a local ref
  `refs/dcsm/<name>-<hash>` per `.miz` path (git does not push these).
- `import` commits the `.miz` as changes to that commit ("Import <file>"), in a
  temporary worktree, and merges it into the current branch: a fast-forward if
  nothing happened in between, otherwise a merge that keeps both sides. Edits of
  the same values on both sides stop as a normal git merge conflict.
- The ref then moves to the import commit, so editing and importing the same
  `.miz` again imports only the new changes.
- A `.miz` dcsm did not build (or built with uncommitted changes in the
  repository) is imported as changes to the latest commit, with a note.

So `import` commits; use `git commit --amend` to reword, or `git reset HEAD~` to
undo it. After a merge, build the `.miz` again to see the merged mission in DCS.

## Tests

```
cargo test --workspace
```

The corpus tests round-trip every `.miz` in `corpus/` (or the folders in `$DCSM_CORPUS`,
a path list), both through the Lua layer and through the repository format.

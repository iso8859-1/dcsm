# DCS mission editor (working title)

A mission editor for DCS World that stores missions as git-friendly text files.
The `.miz` is a build output; the repository is the source of truth. Missions
stay compatible with the DCS mission editor (import after editing there).

## Layout

| Path | Purpose | Status |
|---|---|---|
| `crates/dcs-lua` | Parser/serializer for the Lua *data* in `.miz` files (never executes code) | working |
| `crates/dcs-miz` | `.miz` zip container read/write, deterministic output | working |
| `crates/dcs-model` | Typed mission model with pass-through of unknown fields | planned |
| `crates/dcs-repo` | Git-friendly folder format, stable keys, three-way import | planned |
| `crates/dcs-terrain` | Map projections, heightmap and surface data | planned |
| `crates/dcsm-cli` | `dcsm` command line tool | working (phase-0 commands) |
| `apps/editor` | Tauri app (Rust backend, TypeScript + MapLibre + Monaco UI) | planned |
| `dcs-scripts` | Lua scripts that run inside DCS to export terrain and unit data | planned |
| `corpus` | Local test missions (git-ignored) | |

## dcsm

```
cargo run --release -p dcsm-cli -- <command>

dcsm inspect  <file.miz>              entries and top-level mission structure
dcsm check    <files or dirs...>      round-trip check of all Lua data
dcsm catalog  <files or dirs...>      every key path in the data, with types and counts (TSV)
dcsm unpack   <file.miz> <dir>        extract, Lua data rewritten in canonical order
dcsm pack     <dir> <file.miz>        build a .miz from an unpacked folder
```

`unpack`/`pack` are an interim format: diffable, but array indices and
editor-only data are still in there. The real repo format comes with `dcs-repo`.

## Tests

```
cargo test --workspace
```

The corpus test round-trips every `.miz` in `corpus/` (or `$DCSM_CORPUS`).

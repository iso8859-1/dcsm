# Scripts that run inside DCS

Planned (phase 2). Each user runs these in their own DCS install, so no ED terrain data
is distributed with this project.

The terrain and airfield export is done: see `crates/dcs-terrain/lua/export.lua`
(embedded into generated missions by `dcsm terrain missions`).

- `unit-db-export` - unit types, payloads and liveries from the mission editor database.

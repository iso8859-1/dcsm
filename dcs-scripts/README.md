# Scripts that run inside DCS

Planned (phase 2). Each user runs these in their own DCS install, so no ED terrain data
is distributed with this project.

- `terrain-sampler` - samples `land.getHeight` / `land.getSurfaceType` on a grid per map
  and writes tiles for `dcs-terrain`.
- `airbase-export` - airbases, runways and parking spots via the `Airbase` API.
- `unit-db-export` - unit types, payloads and liveries from the mission editor database.

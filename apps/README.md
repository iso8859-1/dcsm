# Apps

`editor/` (phase 3): Tauri 2 app. The mission document and undo/redo stack live in
Rust; the TypeScript UI (deck.gl for the map, Monaco + LuaLS for scripts later)
sends commands and receives patches.

## Editor: current state

A map viewer so far: it opens a mission repository folder or a `.miz` and shows
the terrain (hillshade from the local terrain cache, see `dcsm terrain`),
airfields with runways, and the groups by coalition. Selecting a group shows its
route. The status bar shows mission coordinates and the terrain height under
the cursor.

The map uses DCS's flat map coordinates (metres; mission `x` north, `y` east).
MapLibre with real-world basemaps would need the per-map projection and comes
later.

Terrain images come from the backend through the `terrain` URI scheme, rendered
on demand from the cached grids (loaded lazily, a few at a time).

```text
cd apps/editor
npm install
npx tauri dev
```

Dev builds compile the terrain code with optimizations (see the workspace
`Cargo.toml`); unoptimized, rendering takes seconds per image.

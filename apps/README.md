# Apps

`editor/` (phase 3): Tauri 2 app. The mission document and undo/redo stack live in
Rust; the TypeScript UI (MapLibre GL + deck.gl for the map, Monaco + LuaLS for
scripts) sends commands and receives patches. Types are shared via `tauri-specta`.

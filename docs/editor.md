# The editor

The editor shows a mission on the DCS map and edits it: groups, units,
routes, parking, mission settings, triggers, templates and scripts. It
works like the DCS mission editor where it can, so most things should feel
familiar. Every change can be undone.

## Opening and saving

- **New mission…** asks for a name, a folder and a map. It makes an empty
  mission in a new folder with that name, puts it under git and opens it.
  Nothing is committed yet: do that in the Changes tab when you like. The map
  needs its [airfields](maps.md) (the overview mission).
- **Open .miz…** opens any DCS mission. You can look at it and edit it,
  but to keep your work, **Save as repository…** writes it as a mission
  folder (choose an empty folder). From then on, that folder is the
  mission.
- **Open repository…** opens a mission folder. The editor reopens the last
  mission when it starts.
- **Save** (Ctrl+S) writes your changes to the folder: only the files that
  changed. A dot after the mission name in the toolbar means there are
  unsaved changes. The editor asks before closing or opening another
  mission with unsaved changes.
- **Build .miz** saves and writes the `.miz` for DCS. The first time it
  asks where; afterwards it builds to the same file again (Shift+click to
  choose another one).
- **Undo** (Ctrl+Z) and **Redo** (Ctrl+Y or Ctrl+Shift+Z) work for every
  change, also for changes made by an LLM (see [LLM access](mcp.md)). The
  buttons' tooltips say what they would undo or redo.

### Changes made in the DCS mission editor

Some things are done best in the DCS mission editor (loadouts, AI tasks,
zones). Open the `.miz` you built there, change it and save it. When you
come back to dcsm, it notices: a bar above the map says "training.miz was
saved in the DCS mission editor". **Import changes** brings them into the
mission; **Ignore** leaves them out (until the file is saved again).

You can also import any time with **Import .miz** in the toolbar: it takes
the `.miz` you built last (Shift+click: choose another file).

What the import does:

- It brings in what was changed in the DCS editor, and keeps everything
  else: changes made in dcsm or pulled from others since the build stay,
  committed or not (see [Git and teamwork](git.md)).
- The changes are not committed: they show up in the Changes tab, for you to
  review and commit with your own message, together with other changes if
  they belong together.
- If the mission has changes that are not committed, the bar asks first:
  **Commit first**, **Import anyway** (to commit them together) or
  **Discard them and import** (back to the last commit).
- Afterwards the map shows the result, and the bar offers **Undo import**,
  which puts the files back as they were before. (Ctrl+Z does not undo an
  import.)
- If the same thing was changed on both sides, the file gets git's conflict
  markers and the editor names it; it cannot open the mission until you
  resolve them (VS Code shows both sides). Or press **Undo import**.
- A mission that is not under git has nothing to compare with: the import
  replaces its files with the `.miz`. The editor asks before it does that.

The command line does the same: `dcsm import <file.miz> <folder>`.

## The map

- **Pan**: drag the map. **Zoom**: the mouse wheel.
- **Layers** (toolbar): Roads, Buildings (when zoomed in), Towns, Forest.
  They need the [map data](maps.md).
- **Map** (toolbar, right): another DCS map. Opening a mission switches to
  its map.
- **Read map** (toolbar, right): reads the map from your DCS install, in about
  a minute ([map data](maps.md)). The editor offers it when a map is not read
  yet or has changed in DCS.
- **Status bar**: the position under the pointer (DCS x and y), the ground
  height and surface there. On the right, the address of the editor's MCP
  server.
- Hover over units, waypoints, airfields and parking spots for details.

## The Groups tab

On the left: the mission's groups by side and category. Click a group to
select it and show it on the map. The filter box finds groups by name, unit
type or mod. When the mission uses units from mods, a selector shows only
the groups with units of one mod and highlights them on the map.

### New groups

**New group** opens the form: side, country (the mission's countries first,
then the other countries of that side), category and unit type (only types
that country has in DCS). Then click on the map:

- Ground units and ships stand where you click.
- Aircraft start in the air there. Click a parking spot of an airfield to
  park them there instead (cold start).

Click the type again to place another group of it. Esc or Close ends
placing.

### Selecting and moving

- Click a unit to select its group and that unit. The properties panel on
  the right shows the group, the selected unit and the selected waypoint.
- Drag the **first unit** to move the whole group with its first waypoint.
  With **Shift**, the whole route moves along.
- Drag **another unit** to move it alone; with **Ctrl**, also the first
  unit alone.
- A group that starts at an airfield, FARP or ship cannot be dragged (it
  would lose its parking). Change its start first, or move its aircraft to
  other parking spots: drag a parked aircraft onto a free spot.

### Routes

- Click a waypoint of the selected group to select it; drag it to move it.
- Drag the small handle in the middle of a route leg to insert a waypoint
  there.
- **Ctrl+click** on the map adds a waypoint at the end of the route.
- **Delete** removes the selected waypoint.
- Waypoints at airfields, FARPs and ships cannot be moved yet.

### Units

- **Insert** adds a unit to the selected group (beside the last one, or on
  the next free parking spot).
- **Delete** removes the selected unit (when no waypoint is selected). A
  group keeps at least one unit: delete the group instead.

## The properties panel

On the right, for the selected group:

- **Group**: name, coalition, task, hidden on map, late activation. For
  aircraft also the start (parking cold or hot, ground for helicopters, in
  the air), parking, uncontrolled and the radio frequency. **Duplicate**
  makes a copy beside it (parked groups on the nearest free parking spots);
  **Delete group** removes it (Ctrl+Z brings it back).
- **Unit**: name, type, parking spot, skill (Client or Player for aircraft
  flown by people) and heading (drag the dial or type degrees).
- **Waypoint**: name, type, altitude and speed. The units selector at the
  top switches between metres and km/h and feet and knots.
- **Options** of the waypoint: how the group behaves from there on, as in
  the DCS mission editor: ROE, reaction to threat, radar, ECM and flare use,
  formation, RTB rules and restrictions for aircraft; ROE, alarm state,
  dispersal and engagement limits for ground units and ships; also
  invisible, immortal and unlimited fuel. "Add option" adds one, × removes
  it; the group then keeps what an earlier waypoint set. "auto" marks
  options DCS added for the group's main task; changing one makes it yours.
  "if" marks options with start or stop conditions, which only the DCS
  mission editor can change. The waypoint's other tasks (orbit, attack, ...)
  are listed, but not editable yet.

Renaming a group does not change triggers or scripts that use its old name.

### Parking

For aircraft at an airfield, "Parking" puts the whole group on parking
spots: click a spot on the map; the first aircraft goes there and the
others to the nearest free spots that fit them. The editor only offers
spots that the aircraft fits on and that are free. Starting "Parking,
cold…" from the air works the same way.

## The Mission tab

The mission's settings, as in the DCS editor: name, situation and task
texts per side, date and start time, weather (temperature, pressure, wind
at three heights, turbulence, clouds with DCS's presets, visibility, fog,
dust, halo), the options the mission enforces on players, and the
bullseyes. Coalitions are shown but cannot be changed yet.

## The Triggers tab

The trigger rules, as in the DCS editor: each rule has a type (once,
continuous, mission start, front condition), an event, conditions and
actions. Conditions are joined by AND; "OR" starts another group of
conditions. Fields offer the mission's groups, units, zones, countries,
airfields and files. **New**, **Copy**, moving and deleting rules work as
expected; every change is one undo step.

Rules are compiled exactly as the DCS editor compiles them, so a mission
saved here and opened in the DCS editor shows the same triggers. Rules
named `dcsm: …` load scripting frameworks; change those in the Scripts tab.

## The Templates tab

A template is a group, or several groups, saved to be placed again: a SAM
site, a convoy, a flight with its loadout.

- **Save selected group as template…**: name it, optionally take along the
  groups of the same side within some distance (e.g. 2 km for a SAM site
  with its short-range defence), and save it to the mission (shared with
  everyone who has the mission) or to your library (all your missions).
- **Place**: choose side and country, press Place and move the mouse over
  the map: the template follows the pointer. The mouse wheel turns it
  (Shift: in finer steps). Click to place it; Esc cancels.
- Placed groups get new names and ids and the next free flight numbers.
  Aircraft saved on parking start in the air.
- "copy to my library" / "copy to the mission" and "delete" on each
  template.

## The Drawings tab

Lines, shapes, texts and icons on the map, as in the DCS editor's draw
panel. They are shown on all tabs ("Show drawings on the map" turns that
off), and can be clicked and changed on this one.

- **Draw**: choose a tool. Line and Polygon: click each corner; a
  double-click or Enter ends it, Backspace takes the last corner back.
  Freehand, Circle, Oval, Rectangle and Arrow: drag. Text and Icon: click.
  Esc cancels. A new drawing looks like the last one of its kind you
  changed.
- **Change**: click a drawing on the map or in the list, then drag it.
  Its white handles change the size or a corner, the green one turns it
  (Shift: 15° steps), and the small dots of a line or polygon add a corner.
  Colours, opacity, line style, text and exact values are in the panel on
  the right.
- **Delete** removes the drawing, or the corner you clicked last.
- **Layers**: Red, Blue and Neutral are for the players of that side,
  Common for all, Author only for the mission's makers. The list shows the
  topmost first. A layer's checkbox shows or hides it in the mission editor.
- **Hidden on the F10 map**: which roles do not see the layers of a side.

Line thickness and text size are screen pixels, at any zoom, as in DCS.
Fills are drawn under all lines, and lines under all texts; in DCS the
order in the list decides alone. The icons and the font come from your DCS
install. Triggers refer to a drawing by its name: after renaming one, choose
it again in its triggers.

## The Scripts tab

Script files, the frameworks (MOOSE, MIST, CTLD, CSAR, Skynet) and the
trigger rules that load them. See [Scripting with VS Code](scripting.md).

## The Changes tab

What changed since the last git commit, the commit button and the history.
See [Git and teamwork](git.md).

## Line of sight

**Line of sight** (toolbar) shows what can be seen from a point: click on
the map ("Pick point" to choose again), or press "From unit" for the
selected unit (aircraft at their
altitude). Green is visible, red hidden, for targets at the chosen height
above the ground ("Looking for": vehicles, helicopters, low-flying
aircraft, ...), up to the chosen radius. "Curvature" can add the earth's
curvature or the radar horizon. **3D view** shows the terrain
around the point: drag to orbit, or look around from the eye.

It uses the map's heights on a 100 m grid: trees and buildings do not
block the view, and very narrow ridges are smoothed out. DCS itself treats
the earth as flat for line of sight, which is the default here too.

## Keyboard

| Keys | |
|---|---|
| Ctrl+Z | Undo |
| Ctrl+Y, Ctrl+Shift+Z | Redo |
| Ctrl+S | Save |
| Shift+click Build .miz / Import .miz | Build to, or import from, another file |
| Delete | Remove the selected waypoint, or else the selected unit; on the Drawings tab the selected corner or drawing |
| Insert | Add a unit to the selected group |
| Esc | Cancel placing or picking; deselect the waypoint |
| Ctrl+click on the map | Add a waypoint at the end of the selected group's route |
| Shift+drag first unit | Move the group with its whole route |
| Ctrl+drag first unit | Move the first unit alone |
| Mouse wheel while placing a template | Turn it (Shift: 5° steps) |

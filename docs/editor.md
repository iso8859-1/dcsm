# The editor

The editor shows a mission on the DCS map and edits it: groups, units,
routes, parking, mission settings, triggers, templates and scripts. It
works like the DCS mission editor where it can, so most things should feel
familiar. Every change can be undone.

## Opening and saving

- **New mission…** asks for a name, a folder and a map. It makes an empty
  mission in a new folder with that name, puts it under git and opens it.
  Nothing is committed yet: do that in the Changes tab when you like. The map
  must have been read once ([Read map](maps.md)).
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

Some things are done best in the DCS mission editor (AI tasks,
fuzes). Open the `.miz` you built there, change it and save it. When you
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
- **Forest** shows the map's own forests, as the 3D view does: close up their
  exact outlines and the single trees, straight from your DCS install, farther
  out how much of the ground they cover.
- **Towns** shows built-up areas: close up with the exact outlines of the map's
  town ground, lighter where few buildings stand in it, farther out where the
  buildings are dense.
- **Map** (toolbar, right): another DCS map. Opening a mission switches to
  its map.
- **Read map** (toolbar, right): reads the map from your DCS install, in about
  a minute ([map data](maps.md)). The editor offers it when a map is not read
  yet or has changed in DCS.
- **Status bar**: the position under the pointer (DCS x and y), the ground
  height and surface there. On the right, the address of the editor's MCP
  server and a button to turn it off or on ([LLM access](mcp.md)).
- Hover over units, waypoints, airfields and parking spots for details.

"Contours" draws contour lines, in the 3D view too: every 10 m close up,
wider apart farther out, each fifth one stronger.

### The 3D view

**3D** (toolbar) switches between the flat map and a view to fly through.
It is the same map: select, drag, draw and add waypoints as usual. Forests
are solid, buildings, trees, fences and masts stand in their real place and
size (as boxes and simple trees), aircraft that start in the air float at
their altitude above a line to the ground.

- **Move**: drag. **Turn**: drag with the right mouse button, or Shift+drag.
  **Closer**: mouse wheel, towards the pointer. A click on the compass turns
  the view north.
- The **compass** shows the direction you look in, from 0° to 359°: the same
  degrees as a unit's heading. The yellow mark is the selected unit's
  heading. To point a unit at something, turn the view towards it and press
  **Face this way**: the selected unit gets the direction you look in.
- **Fly**: W A S D or the arrow keys, Q and E for down and up, Shift for
  fast.
- **Stand on the ground**: press it, then click a place; the eye height is
  in the field beside it.
- **Satellite image** in the panel puts the map's own satellite image on the
  ground, with its fields, roads and runways. Forests, buildings, contours
  and the line of sight stay visible on it.
- The panel also switches the kinds of objects on and off, makes the forest
  see-through and exaggerates heights.

The details come straight from the map in your DCS install; nothing needs to
be read or exported for them. Without DCS only the rough ground is shown, and
the panel says so. DCS gives no height for its forest areas: they are drawn
15 m high. Filled drawings show only their outline in 3D.

The satellite image is as sharp as DCS has it: 4 m per pixel, coarser in the
outer parts of some maps, and 39 m in the Caucasus, where it is blurred close
up. It is the one for summer. Closer to the ground DCS adds further textures,
which the editor does not show.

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
- Waypoints at airfields, FARPs and ships cannot be moved on the map; for an
  airfield, choose another one in the properties.

### Units

- **Insert** adds a unit to the selected group (beside the last one, or on
  the next free parking spot).
- **Delete** removes the selected unit (when no waypoint is selected). A
  group keeps at least one unit: delete the group instead.

## The properties panel

On the right, for the selected group:

- **Group**: name, coalition, task, hidden on map, late activation. For
  aircraft also the start (parking cold or hot, runway, ground for
  helicopters, in the air), parking, uncontrolled and the radio frequency. **Duplicate**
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
  mission editor can change. The waypoint's other tasks (escort, follow, ...)
  are listed, but not editable yet.
- **Type** of an aircraft waypoint: turning point, fly over point (the
  group passes exactly over it), or landing, with the airfield. As in DCS, a
  group can only land at its last waypoint. Take-offs are set under
  **Start** of the group: parked, on the runway of an airfield, in the air,
  and helicopters also on the ground.
- **Formation**: for aircraft the formation they fly from this waypoint on
  ("As before" keeps the earlier one). For ground units how they move: off
  road, on road, or in a formation. **On road** puts the waypoint on the
  nearest road, and at the first waypoint all vehicles in a column on it;
  they follow the roads where both ends of a leg are on road.
- **Orbit** of an aircraft waypoint: see [below](#orbits).
- **Loadout** of an aircraft: see [below](#loadouts).
- **Radios** of a player's aircraft: see [below](#radio-channels).

Renaming a group does not change triggers or scripts that use its old name.

### Orbits

At a waypoint of an aircraft group, choose under **Orbit**:

- **Circle** at the waypoint,
- **Race-track** to the next waypoint and back (not at the last one), or
- **Anchored**: a pattern with its own hot leg bearing, leg length, width
  (5 to 50 nm) and turn direction.

Altitude and speed are the waypoint's unless you give others; empty the
field to go back. **For** is how long the group stays, in minutes. Without it
the group stays until DCS sends it home or a trigger or script gives it
another task, so it does not fly on to the next waypoint. Other start and
stop conditions set in the DCS mission editor are kept.

An orbit comes after the waypoint's other tasks; tankers and AWACS keep
their main task before it. The map shows the selected group's orbits as thin
outlines. They are approximate: DCS does not say how exactly it flies them.

### Attacks

**Add attack...** at a waypoint gives the group a target. The attack begins
when the group reaches the waypoint, so choose one some way before the
target.

- **Bomb a point**, and for ground units and ships **Fire at a point**
  (artillery): click the target on the map.
- **Bomb a runway**: the airfield nearest to the waypoint, until you choose
  another one.
- **Attack a group** or **a unit** (also a static object): click it on the
  map or choose it from the list.
- **Engage targets in a zone**: click the centre, then set the radius and the
  kinds of targets.

DCS allows each attack only with certain main tasks of an aircraft group: a
CAP flight cannot bomb a runway. Choose the main task under **Task** in the
group's properties; attacks that do not fit it say which one they need.
Changing the main task replaces the automatic tasks DCS added for the old
one. If the automatic task is missing (groups made with older versions of
this editor), a CAP or CAS flight does not look for targets: **Add it** puts
it in.

For bombs and attacks you can also choose the weapon, how many to release per
pass, the number of passes, the direction and altitude, and whether all
aircraft attack the same target. The weapons themselves come from the
loadout: a group without any only flies there. Attacks come before an orbit at
the same waypoint. The map shows the selected group's attacks as purple
lines to their targets.

### Loadouts

**Edit...** beside **Loadout** opens the editor for fuel, weapons, pods and
tanks per pylon, chaff and flares, gun ammunition, with the total weight.

- **Change the whole flight** applies each change to all aircraft of the
  group. Without it only the chosen one changes; **Copy to the whole
  flight** in the properties panel gives the others the same loadout.
- **Ready-made** lists the loadouts that come with DCS and with mods, and
  your own from the DCS mission editor. Choosing one replaces all pylons; fuel
  and countermeasures stay.
- As in the DCS mission editor, some weapons bring something along on
  another pylon or rule it out: those pylons change with them.
- Chaff and flares share the dispensers: more of one can mean less of the
  other.
- Fuzes and laser codes cannot be changed here yet. New weapons get DCS's
  defaults; ready-made loadouts bring theirs; what was set in the DCS mission
  editor stays while the weapon stays.

What each pylon takes comes from DCS itself, through the dcsm hook: in the
**DCS exports** menu update the hook, then make, fly and import an overview
mission ([Map data](maps.md)). Do it again after installing aircraft mods.
Until then only the ready-made loadouts can be chosen.

### Radio channels

Many aircraft can only be tuned to preset channels in the cockpit. **Edit...**
beside **Radios** (aircraft with skill Player or Client) shows all radios of
the aircraft with their channels; change the frequency, where the radio
allows it also AM or FM, and for some aircraft the channel's name.

- A channel marked **= group** is the group's frequency: changing one changes
  the other, as in the DCS mission editor.
- A radio only takes frequencies it can tune; the limits stand below its name.
- **Copy to the whole flight** gives the other player aircraft of the same
  type in the group the same channels. **Back to the defaults** removes them
  from the mission: the aircraft then has its own.

The radios come from the aircraft's files in your DCS install; those of the
UH-1H, Mi-8 and La-7, which DCS does not keep in readable files, come with the
editor. For mods whose files do not tell, the channels a unit of this type
already has in the mission can be changed, without names and limits.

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
dust, halo), the options the mission enforces on players (point at one to
see what it does), and the bullseyes. The icon beside a long text copies it.

**Coalitions** lists the countries of each side. Choose another side for a
country to move it there with all its groups, as in the DCS editor. Airfields
keep their side: change it in the DCS editor if needed.

**Commander slots** are the places in multiplayer without an aircraft: how
many tactical commanders, game masters, forward observers and observers each
side has (0 to 100), and whether pilots can control vehicles too. A lock shows
places that need a password; it can be removed here, but only the DCS mission
editor can set one.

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

## The Zones tab

The mission's trigger zones: areas that triggers and scripts refer to.
They are shown on all tabs, in the 3D view as outlines ("Show zones on the
map" turns that off), and can be clicked and changed on this one. Players do
not see them; draw the area too if they should.

- **New**: Circle: drag from the centre outwards. Four corners: click the
  corners in order around the area. Esc cancels.
- **Change**: click a zone on the map or in the list, then drag it, or a
  white handle for the radius or a corner. DCS allows no zone whose sides
  cross. Exact values, colour and hidden (in the mission editor) are in the
  panel on the right.
- **Moves with**: links the zone to a unit; it keeps its place relative to
  the unit, in the mission too. If the unit is deleted, the zone stays where
  it is.
- **Properties**: names and values that scripts can read.
- **Used by**: the triggers that use the zone, and the script files with its
  name in quotes. A zone that triggers use cannot be deleted. Triggers keep
  working after renaming it; scripts look for the name.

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
curvature or the radar horizon.
"Colours" changes green and red to blue (visible) and orange (hidden), which
red-green blind people can tell apart; the editor remembers the choice.
In the [3D view](#the-3d-view) the colours lie on the ground; **Look from
there** puts you at the point.

Buildings block the view. They come from the map in your DCS install, each
as a solid box; bridges, cranes and roofs on posts are left out, and so is a
building the point itself is in or on. **Forest blocks the view** adds the
forests: on for what people see, off for DCS's AI, which sees through trees.
Forests count as 15 m high, and one sees about 50 m into them. Single trees
only count where they stand close together. Fences and walls do not block.

The colours are finest near the point: cells of about 2 m within roughly a
kilometre, then coarser in steps (50 m far away with a radius of 30 km; the
panel shows the sizes). A cell has the colour of most of it, so far away the
shadow of a single house may not show: put the point closer to check it.

Hills come from the map's heights on a 100 m grid, so very narrow ridges are
smoothed out. DCS itself treats
the earth as flat for line of sight, which is the default here too.

## Measuring distances

**Measure** (toolbar) or the M key: click the start, then the end. The line
shows the distance in nautical miles and kilometres, over the ground, without
height. On a unit or waypoint it starts or ends exactly there. The next click
starts a new line; dragging still moves the map. Esc or M closes the tool. It
works in the 3D view too.

## Threat ranges

**Threats** (toolbar) draws how far air defences and ships reach: the maximum
engagement range and the detection range, for red, blue or both sides. The red
side's are red (engagement) and yellow (detection), the blue side's blue and
light green. The slider shows the ranges at a percentage, as real shots come from
closer than the maximum. The editor remembers the choice.

In the [3D view](#the-3d-view) they are domes, as high as the ceiling of the
missile, gun or radar (20 km where it is not known, as for most ships), but
no higher than the range shown. The shape between the ring and the top is
schematic. Domes of nearly the same size and place are drawn once.

Launchers of a group close together share one circle. Hills and forests are
not taken into account: use the line of sight for that. Aircraft, static
objects, neutral units and air defences of mods other than Currenthill's have
no circles. A group's units count from the start of the mission, also with
late activation.

The ranges are DCS's own values, in `apps/editor/src/threats.json`, made by
the threat guide's `ranges.py`; make it again after a DCS update.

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
| W A S D, arrow keys, Q, E (3D view) | Fly (Shift: fast) |
| M | Measure distances, on or off |
| Mouse wheel while placing a template | Turn it (Shift: 5° steps) |

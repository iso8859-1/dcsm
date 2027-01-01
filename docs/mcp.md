# LLM access (MCP)

dcsm lets an LLM such as Claude read and edit missions: "put two F-16s
cold on parking at Kobuleti as clients", "add an SA-11 site 40 km north-east
with a message when the F-16s enter its zone", "set the start to 06:30 with
fog". It uses the [Model Context Protocol](https://modelcontextprotocol.io)
(MCP), which Claude Code, Claude Desktop and other LLM programs speak. The
LLM edits with the editor's own operations, so its changes are the same as
yours: undoable, compiled as the DCS editor compiles them, and saved in the
mission folder.

There are two ways to connect.

## Live in the editor (recommended)

While the editor runs, it offers MCP at `http://127.0.0.1:7457/mcp`. The LLM
then works on **the mission open in the editor**: you see every change on
the map at once, the status bar says what the LLM did, and **Ctrl+Z** undoes
it like your own edits. The LLM is told to stay on that mission: it opens
another one only when you ask it to ("open D:\\missions\\other and ..."), and
then the editor switches to it.

Connect Claude Code once:

```
claude mcp add --scope user --transport http dcsm-editor http://127.0.0.1:7457/mcp
```

Other programs: give them the address as an MCP server "over HTTP" (also
called "streamable HTTP"). Programs that only start servers themselves
(such as Claude Desktop's configuration file) use the stand-alone server
below.

The address is shown in the editor's status bar, bottom right. **Turn off**
beside it refuses all LLM clients at once, until you press **Turn on**; the
editor remembers it for the next start. A client that gave up in the meantime
has to reconnect (Claude Code: `/mcp`).

"MCP not running" means the port is used by another program (hover over it for
details): press **Try again** when that has ended, or start the editor with the environment variable `DCSM_MCP_PORT`
set to another port and use that in the address.

Only programs on your computer can reach it. Web pages cannot.

## Stand-alone, without the editor

`dcsm mcp` runs the same tools without the editor, on the mission folders
on disk. Use it to let an LLM work on missions in the background, or with
programs that start their MCP servers themselves. The installer puts
`dcsm.exe` beside the editor, in `%LOCALAPPDATA%\dcsm editor`; use that path
below if you installed it.

Claude Code:

```
claude mcp add --scope user dcsm -- D:\DCS\development\editor\target\release\dcsm.exe mcp
```

Claude Desktop, in `claude_desktop_config.json` (Settings → Developer →
Edit config):

```json
{
  "mcpServers": {
    "dcsm": {
      "command": "D:/DCS/development/editor/target/release/dcsm.exe",
      "args": ["mcp"]
    }
  }
}
```

`dcsm mcp --open <folder>` opens a mission at the start; `--http
127.0.0.1:7458` serves over HTTP like the editor.

Don't let the stand-alone server and the editor edit the same mission at
the same time: each keeps its own copy until it saves. Reopen the mission in
the editor after the LLM saved.

## Working with it

Just ask in plain words, and name the mission folder the first time:

> Open D:\missions\training. Put a flight of two F-16C as clients cold on
> parking at Kobuleti, a red SA-11 battery 40 km north-east of Kobuleti, and
> a trigger that tells blue "SAM active" when any F-16 comes within 30 km of
> it. Then save.

The LLM looks things up itself: airfields and free parking spots, unit
types a country has, trigger conditions and actions, what is in the mission
already. Some hints:

- **Positions**: the LLM works in map metres or in latitude/longitude. The
  latter only works on maps whose coordinate conversion was exported
  ([Map data](maps.md), the `--everything` or `--geo` export). Relative
  positions ("40 km north-east of Kobuleti") work everywhere.
- **Unit types** are DCS's type names; the LLM finds them by searching
  ("Patriot", "T-72", "F-16"). A country only has the types DCS gives it.
- **Parking** is chosen like in the editor: free spots that fit the
  aircraft, close together.
- **Triggers** are compiled exactly like the DCS editor does. Ask the LLM
  to list the triggers to check them, or look in the Triggers tab.
- **Scripts**: the LLM can read and write the files in `scripts/`, create
  new ones with the rule that loads them, and add frameworks.
- **Nothing is written until it saves.** In live mode you can also save
  yourself (Ctrl+S). The LLM can build the `.miz` and commit to git when
  you ask it to.
- **Undo**: in live mode Ctrl+Z in the editor; otherwise ask the LLM to
  undo.
- The LLM refuses to open another mission or make a new one while the open one has unsaved
  changes, unless you tell it to drop them.

## What the LLM can do

| Area | Tools |
|---|---|
| Mission | open, new (an empty one: say its name, folder and map), summary (all groups with positions), one group in full, countries |
| Map | read a map's data from your DCS install and tell which maps need it, airbases, an airbase's runways and parking spots (free or taken, fits or not), terrain height and surface, coordinate conversion; roads and railways: the nearest one, those around a point with their crossings, the way by road between two points |
| Groups | new group (any number of units, in the air, on the ground or parked), move, copy, delete, change properties (name, hidden, late activation, uncontrolled, radio) |
| Units | add, move, remove, change name, skill, heading, type; loadouts: what a type can carry, set weapons, fuel, countermeasures; radio channel presets of player aircraft |
| Routes | add, change and delete waypoints; movement of ground units (on road, off road, formations), lining a convoy up on the road; waypoint options (ROE, alarm state, formation, ...); orbits; waypoint types (turning point, fly over, landing at an airfield); start type (parking, runway, air) and parking |
| Templates | list, save, place (turned) |
| Drawings | list, add (many at once), change and delete lines, shapes, texts and icons on the map |
| Trigger zones | list (with the triggers that use them), add circles and four-cornered areas, change, link to a unit, delete |
| Settings | read and change date, time, weather, enforced options, bullseyes, briefing texts, commander slots (tactical commander, game master, ...) |
| Triggers | the catalog of conditions and actions, list, add, change, delete rules |
| Scripts | list, read, write, new script, add and remove frameworks |
| Files and git | undo, redo, save, build .miz, git status, commit |

Roads need the map's data (**Read map** in the editor, or let the LLM read it).
Ask for example "send the convoy from Fulda to Hanau by road and tell me where
an ambush would fit". DCS follows roads where both ends of a leg are set to On
Road, and looks for its own way: it can differ from the one the LLM was shown.

It cannot change other AI tasks (escort, strafing, ...), fuzes and laser codes yet (the editor cannot either):
set those in the DCS mission editor.

# Installing the editor

From the setup program to the first mission. Steps 1 to 3 are all you need to
open and edit missions; step 4, in DCS, adds what only DCS itself can tell.

## What you need

- Windows 10 or 11 (64 bit).
- DCS World, for the maps and the unit list.
- [git](https://git-scm.com), for the history of your missions. The editor
  runs without it, but **New mission…** and the Changes tab need it.

## 1. Run the setup program

Start `dcsm editor_<version>_x64-setup.exe`. No administrator is needed.

- **"Windows protected your PC"** can appear, because the program is not
  signed. If you have it from a source you trust: **More info**, then
  **Run anyway**.
- It installs for your Windows user only. You can choose the folder and, at
  the end, a desktop shortcut.
- The editor draws its window with Microsoft's WebView2. Windows 11 has it;
  where it is missing, setup downloads it (needs internet).

What it puts where:

| What | Where |
|---|---|
| The editor, the command line tool `dcsm.exe` and these guides (`docs`) | `%LOCALAPPDATA%\dcsm editor` |
| A start menu entry "dcsm editor" | the start menu |
| SAM site templates | your personal library, `%LOCALAPPDATA%\dcsm\templates` |

Setup changes nothing in DCS. The guides write `dcsm` for the command line
tool; it is not on the `PATH`, so call it with its full path, in PowerShell:

```
& "$env:LOCALAPPDATA\dcsm editor\dcsm.exe" --help
```

## 2. Read your maps

1. Start the editor and choose a map in the toolbar.
2. Press **Read map** beside it. It takes about a minute, and DCS does not
   have to run.
3. Do the same for each map you use.

The editor finds DCS by itself (also from Steam), else it asks for the DCS
folder. It only reads there. After a DCS update that changed a map, it offers
to read it again. More: [Map data](maps.md).

## 3. Open a mission

**New mission…** starts an empty one, **Open .miz…** opens one you have. See
[The editor](editor.md).

## 4. Let DCS export the rest (once)

Some things are not in files the editor can read. DCS writes them out while it
runs a small mission that the editor makes:

- the **unit types** with their countries, and what aircraft can carry:
  without them there are no units to choose for new groups,
- **aircraft sizes and parking spot names**, to park aircraft where they fit,
- **helipads without a radio**, and DCS's own airfield names.

Everything is done from the **DCS exports** menu in the editor's toolbar.

### Prepare DCS

1. In the editor: **DCS exports → Install the dcsm hook**. This puts one small
   script into `Saved Games\DCS\Scripts\Hooks`. It only does something while
   one of these export missions runs.
2. Allow missions to write files. Open
   `<DCS install>\Scripts\MissionScripting.lua` in a text editor and put `--`
   in front of the line with `io`. Leave the other lines as they are:

   ```lua
   	sanitizeModule('os')
   	--sanitizeModule('io')
   	sanitizeModule('lfs')
   ```

   If DCS is under `Program Files`, the text editor must be started as
   administrator to save the file.
3. Restart DCS if it is running: it loads both only when it starts.

### Export

1. In the editor, choose the map, then **DCS exports → Overview mission for
   …**. It shows where the mission was saved
   (`Saved Games\DCS\Missions\dcsm-terrain\<map>`).
2. In DCS, open that mission and fly it, in any slot.
3. Wait until it says on screen that it is done (a few minutes), then leave
   the mission.
4. In the editor: **DCS exports → Import finished exports**.

The unit types are for all maps: one overview mission is enough for them. The
airfields and helipads are per map, so repeat this for each map you use.

Two more missions in the menu are optional:

- **Latitude/longitude** (about a minute): lets an [LLM](mcp.md) work with
  coordinates.
- **Everything else**: finer shores and rivers, and a few objects on
  airfields.

### Afterwards

**Undo the change to `MissionScripting.lua`** (remove the `--`) when your
exports are done. As long as it is there, every mission you fly, also one from
the internet, can write files on your computer.

### When to do it again

- After installing mods, or when DCS has new units or aircraft: fly one
  overview mission again.
- A DCS update puts `MissionScripting.lua` back: change it again before the
  next export.
- After an update of the editor: if the menu offers **Update the dcsm hook**,
  do that and restart DCS.

If something does not work, see
[When something goes wrong](maps.md#when-something-goes-wrong).

## 5. Let an LLM help (optional)

While the editor runs, Claude Code and other LLM programs can edit the open
mission. Connect Claude Code once:

```
claude mcp add --scope user --transport http dcsm-editor http://127.0.0.1:7457/mcp
```

The button at the bottom right of the editor turns this off and on. More:
[LLM access](mcp.md).

## Updating

Save your mission, close the editor and run the newer setup program. If it
asks about the installed version, both ways are fine: your maps, templates and
missions stay.

Templates already in your library are not replaced, so that your changes are
safe. To get the newer version of one, delete or rename the file in
`%LOCALAPPDATA%\dcsm\templates` first.

## Uninstalling

1. In the editor: **DCS exports → Remove the dcsm hook**. Uninstalling does
   not do this.
2. Check that the change to `MissionScripting.lua` is undone.
3. Uninstall "dcsm editor" in the Windows settings, under Apps. "Delete the
   application data" also removes the editor's own settings.

Your missions stay, and so does `%LOCALAPPDATA%\dcsm` with the map data (can
be several hundred MB per map) and your templates. Delete that folder yourself
if you need neither.

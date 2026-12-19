# Scripting with VS Code

A mission's Lua scripts are plain files in the mission folder's `scripts/`
folder. Edit them in VS Code (or any editor), keep them in git with the
rest of the mission, and test changes in DCS without building the mission
again.

## Setting up VS Code

1. Install [VS Code](https://code.visualstudio.com) and its **Lua**
   extension (by sumneko, "Lua Language Server"). Make sure the `code`
   command works in a terminal (the VS Code installer offers to add it).
2. In the editor's **Scripts** tab, press **Open in VS Code**: it opens the
   mission folder. Clicking a script in the list opens that file.

The mission folder has a `.luarc.json` that tells the Lua extension what
DCS runs: Lua 5.1 and DCS's global objects (`env`, `trigger`, `world`,
`coalition`, `timer`, ...), so you get completion and no false warnings
about them.

## Scripts and the triggers that load them

DCS runs a script only when a trigger loads it ("DO SCRIPT FILE"). The
Scripts tab shows your scripts with the rules that load them:

- **New script** creates `scripts/<name>.lua` and a mission-start rule that
  loads it, after all other rules. Fill it in VS Code.
- A script listed as "not loaded" has no rule yet: add one in the Triggers
  tab (action "Do script file"), or remove the file.
- Scripts that need others (e.g. your code using MOOSE) must be loaded after
  them: rules of the same kind run in their order in the Triggers tab.
- The ✕ next to a rule removes the rule, not the file.

Changes you make in VS Code are picked up by the editor (when its window
gets the focus again); you don't need to save anything in the editor for
them. Saving in VS Code is enough.

## Frameworks

The **Frameworks** list adds MOOSE, MIST, CTLD, CSAR or Skynet IADS with
one click: it downloads the current release from GitHub into `scripts/` and
adds a mission-start rule named `dcsm: MOOSE 2.9.19` (with the version) that
loads it before all other scripts. MIST comes before the frameworks that
need it; CTLD, CSAR and Skynet bring a MIST if the mission has none.

**Update** downloads the current release again, **✕** removes the framework
and its rule. Save and commit to keep the version you tested with: the
files are part of the mission.

The command line does the same: `dcsm scripts <folder> add moose`
(`remove`, `new <name>`; `dcsm scripts <folder>` lists them).

## Testing changes without building again: live scripts

Normally the scripts are inside the `.miz`, so after every change you would
build the mission again. While you develop, let the `.miz` run them from
the mission folder instead.

**This needs a de-sanitized `MissionScripting.lua`.** DCS normally keeps
mission scripts away from files on your disk, so the `.miz` cannot load your
scripts from the mission folder. Open `<DCS install>\Scripts\MissionScripting.lua`
in a text editor and put `--` in front of the `os` and `io` lines:

```lua
	--sanitizeModule('os')
	--sanitizeModule('io')
	sanitizeModule('lfs')
```

Restart DCS after the change. A DCS update puts the file back; change it
again then. With these lines disabled, any mission you run can use files on
your computer, so run only missions you trust, or restore the lines when you
are done developing. A normal build (without live scripts) does not need
any of this.

Then:

1. In the Scripts tab, tick **Build .miz with scripts from the repository**.
   The build button now says "Build .miz (live scripts)".
2. Build once and start the mission in DCS.
3. Edit the script in VS Code and save.
4. In DCS, restart the mission (Esc → Restart, or reload it in the mission
   editor). Your change is there.

How it works: each script in the `.miz` is replaced by a small loader that
runs the file from your mission folder (with Lua's `loadfile`). Errors in
`dcs.log` and on screen name the file and line in your folder. The triggers
are the same as in a normal build.

Things to know:

- Such a `.miz` only works on your computer: it points to files on your
  disk. **Untick the option and build again before you share the mission**
  or put it on a server.
- If `MissionScripting.lua` is not de-sanitized (or a DCS update reset it),
  the mission says "dcsm: cannot load …" on screen and in `dcs.log`, and
  your scripts do not run. Change the file as above and restart DCS, or
  build without the option.
- Saving the live `.miz` in the DCS mission editor and importing it again
  keeps your script files: the loaders are recognised and not imported as
  scripts.
- The option is remembered per mission.

## Tips

- `env.info("...")` writes to `Saved Games\DCS\Logs\dcs.log`; open it in
  VS Code and it refreshes while the mission runs.
- `trigger.action.outText("...", 10)` shows a message in DCS for 10 seconds.
- Keep one script per topic (`zones.lua`, `spawns.lua`, ...): one file per
  topic makes git history and merges easier to follow.

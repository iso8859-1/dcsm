# Git and teamwork

A `.miz` is a zip file: git cannot show what changed in it, and two people
editing the same mission overwrite each other. dcsm keeps the mission as a
folder of text files instead, one file per group, so that git can do what
it does for code: show changes, keep history, and merge the work of several
people.

You need [git](https://git-scm.com) installed. For sharing, a hosted
repository (GitHub, GitLab, a server of your own, ...) helps, but is not
required.

## The mission folder

```
groups/blue/USA/plane/Viper.lua    one file per group: units, route, tasks
data/mission.lua                   settings, triggers, weather, ...
data/l10n/DEFAULT/dictionary.lua   texts (briefing, messages)
scripts/*.lua                      the mission's scripts
files/...                          images, sounds and other files of the .miz
templates/*.lua                    templates saved with the mission
.dcsm/                             your own editor state; not shared (git-ignored)
```

Group order, ids and the files' formatting are kept stable, so a change in
the editor changes only the lines it should.

## In the editor: the Changes tab

- **Initialize git**: for a mission folder that is not in git yet. It also
  sets up `.gitignore` and `.gitattributes` for the mission.
- **Changes**: the files that differ from the last commit, with a letter: M
  changed, A new, D deleted, R renamed, U conflict. Click a group to show it
  on the map.
- **Commit**: write what you did and press Commit (Ctrl+Enter). Unsaved
  changes are saved first.
- **History**: the recent commits of the mission.
- The branch is shown at the top, with how many commits are waiting to be
  pushed or pulled.

Pushing, pulling, branches and merges are done with git itself (command
line, VS Code, GitHub Desktop, ...). After a pull, reopen the mission in the
editor to see the pulled changes.

A mission folder can also be a folder inside a bigger git repository (e.g.
a squadron's repository with several missions): commits from the editor
contain only that mission's files.

## Working together

Each person works in their own copy of the repository:

1. Pull, open the mission, edit, save.
2. Commit, then pull again (git merges the others' changes with yours),
   then push.
3. Build the `.miz` from the merged mission.

Because every group is its own file, two people adding or changing
different groups never conflict. If both change the same value (the same
waypoint, the weather), git stops with a conflict; resolve it in the file
as for any git conflict (VS Code shows both sides), then commit.

## Going back and forth with the DCS mission editor

Some things are done best in the DCS mission editor (loadouts, tasks,
zones, drawings). That works:

1. In the editor, **Build .miz**.
2. Open that `.miz` in the DCS mission editor, change it, save it.
3. Back in the editor, a bar says the `.miz` was saved in the DCS mission
   editor: press **Import changes** (or **Import .miz** in the toolbar).
4. The changes are now in the mission's files, **not committed**. Look at
   them in the Changes tab and commit them, with your own message, alone or
   together with other changes (say, the scripts you edited while testing).

On the command line, step 3 is

```
dcsm import "C:\...\Missions\training.miz" D:\missions\training
```

followed by `git status` / `git diff` and a commit.

The import keeps unchanged groups byte for byte, so the diff shows exactly
what you changed in the DCS editor.

**It does not undo work done in between.** A `.miz` is a full snapshot. If
the mission changed after the `.miz` was built (you pulled a colleague's
work, or edited in the dcsm editor), a plain import would revert that. dcsm
prevents it: the build remembers exactly what it was built from, including
changes that were not committed. The import works out what was changed in
the DCS editor since then, and applies only that to the mission's files.
Both sides' changes are kept, committed or not. If both changed the same
value, the file gets git's conflict markers to resolve by hand (VS Code
shows both sides); until then the editor cannot open the mission.

With uncommitted changes, the editor asks first:

- **Commit first**: opens the Changes tab. Commit, then import again: the
  import is then a change of its own.
- **Import anyway**: the DCS editor's changes are added to yours, to commit
  together.
- **Discard them and import**: throws your uncommitted changes away (back to
  the last commit), then imports.

Right after an import, **Undo import** puts the files back as they were
before it (as long as you have not changed them since). After an import that
merged with other changes, build the `.miz` again before you fly it.

A `.miz` that dcsm did not build here (downloaded, or built on another
computer) is compared with the last commit instead; the import says so.

## Starting from an existing .miz

Either in the editor (**Open .miz…**, then **Save as repository…**) or on
the command line:

```
dcsm import mission.miz D:\missions\training
cd D:\missions\training
git init
git add -A
git commit -m "Training mission"
```

## What is not in git

- `.dcsm/` holds your own state: the DCS editor's map view and your game
  settings from the `.miz` (graphics, player name). Everyone keeps their
  own.
- `.dcsm/warehouse-types.lua` lists the aircraft and weapon types installed
  on your computer, mods included, for missions with limited warehouse
  stock. The build needs it; the import writes it.

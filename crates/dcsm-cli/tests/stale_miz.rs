//! Importing a `.miz` that was built before newer commits keeps those commits.
//!
//! Runs the `dcsm` binary and git in a temporary folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use dcs_lua::Value;
use dcs_miz::Miz;

const MISSION: &str = r#"mission = {
    coalition = {
        blue = {
            name = "blue",
            country = {
                [1] = {
                    id = 2,
                    name = "USA",
                    vehicle = {
                        group = {
                            [1] = {
                                groupId = 1,
                                name = "Alpha",
                                x = 100,
                                y = 100,
                                units = {
                                    [1] = { unitId = 1, name = "Alpha-1", type = "M-1 Abrams", x = 100, y = 100, heading = 0, skill = "Average" },
                                },
                            },
                            [2] = {
                                groupId = 2,
                                name = "Bravo",
                                x = 200,
                                y = 200,
                                units = {
                                    [1] = { unitId = 2, name = "Bravo-1", type = "M-1 Abrams", x = 200, y = 200, heading = 0, skill = "Average" },
                                },
                            },
                        },
                    },
                },
            },
        },
    },
}"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("dcsm-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Env { dir }
    }

    fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }

    fn miz(&self) -> PathBuf {
        self.dir.join("work.miz")
    }

    fn dcsm(&self, args: &[&Path]) -> (bool, String) {
        let out = with_identity(Command::new(env!("CARGO_BIN_EXE_dcsm")))
            .args(args)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    }

    fn git(&self, args: &[&str]) -> String {
        let out = with_identity(Command::new("git"))
            .arg("-C")
            .arg(self.repo())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn group_file(&self, name: &str) -> PathBuf {
        self.repo()
            .join("groups/blue/USA/vehicle")
            .join(format!("{name}.lua"))
    }

    /// Simulates a colleague's pushed commit: edits a group file and commits.
    fn colleague_moves(&self, group: &str, from: &str, to: &str) {
        let path = self.group_file(group);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
        self.git(&["commit", "-qam", &format!("colleague moves {group}")]);
    }

    /// Simulates editing the built .miz in the DCS editor.
    fn edit_miz(&self, edit: impl FnOnce(&mut Value)) {
        let mut miz = Miz::open(self.miz()).unwrap();
        let mut chunk = miz.parse_lua("mission").unwrap();
        edit(&mut chunk[0].1);
        miz.set_lua("mission", &chunk);
        miz.save(self.miz()).unwrap();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn with_identity(mut cmd: Command) -> Command {
    for (k, v) in [
        ("GIT_AUTHOR_NAME", "Test"),
        ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
        ("GIT_COMMITTER_NAME", "Test"),
        ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
    ] {
        cmd.env(k, v);
    }
    cmd
}

/// Sets `x` of the first unit of the blue vehicle group `index` (1-based).
fn set_unit_x(mission: &mut Value, index: i64, x: f64) {
    let unit = mission
        .as_table_mut()
        .unwrap()
        .get_mut("coalition")
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("blue"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("country"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut(1))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("vehicle"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("group"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut(index))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut("units"))
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut(1))
        .and_then(Value::as_table_mut)
        .unwrap();
    unit.insert("x", Value::number(x));
}

/// Creates the repository with one commit and builds `work.miz` from it.
fn setup(name: &str) -> Env {
    let env = Env::new(name);
    let mut miz = Miz::new();
    miz.set_entry("theatre", b"Caucasus".to_vec());
    miz.set_lua("mission", &dcs_lua::parse_chunk(MISSION).unwrap());
    let original = env.dir.join("original.miz");
    miz.save(&original).unwrap();

    let (ok, out) = env.dcsm(&[Path::new("import"), &original, &env.repo()]);
    assert!(ok, "{out}");
    assert!(out.contains("hint: put the folder under git"), "{out}");
    env.git(&["init", "-q"]);
    env.git(&["add", "-A"]);
    env.git(&["commit", "-qm", "initial"]);

    let (ok, out) = env.dcsm(&[Path::new("build"), &env.repo(), &env.miz()]);
    assert!(ok, "{out}");
    assert!(!out.contains("note:"), "{out}");
    env
}

fn unit_x(env: &Env, group: &str) -> String {
    let text = std::fs::read_to_string(env.group_file(group)).unwrap();
    let units = &text[text.find("units").unwrap()..];
    let x = &units[units.find("x = ").unwrap() + 4..];
    x[..x.find(',').unwrap()].to_owned()
}

#[test]
fn import_of_a_stale_miz_keeps_newer_commits() {
    let env = setup("stale");
    let head = env.git(&["rev-parse", "HEAD"]);

    // A colleague's commit arrives after the build.
    env.colleague_moves("Bravo", "x = 200,", "x = 250,");
    let pulled = env.git(&["rev-parse", "HEAD"]);
    assert_ne!(head, pulled);

    // Meanwhile Alpha is moved in the DCS editor, in the stale .miz.
    env.edit_miz(|m| set_unit_x(m, 1, 111.0));
    let (ok, out) = env.dcsm(&[Path::new("import"), &env.miz(), &env.repo()]);
    assert!(ok, "{out}");
    assert!(out.contains("1 files changed, not committed"), "{out}");

    // Both changes are there; the import is not committed.
    assert_eq!(unit_x(&env, "Alpha"), "111");
    let bravo = std::fs::read_to_string(env.group_file("Bravo")).unwrap();
    assert!(
        bravo.contains("x = 250,"),
        "colleague's change was reverted:\n{bravo}"
    );
    assert_eq!(env.git(&["rev-parse", "HEAD"]), pulled);
    assert_eq!(
        env.git(&["status", "--porcelain"]).trim(),
        "M groups/blue/USA/vehicle/Alpha.lua"
    );

    // Editing the same .miz again: only the new edit is imported, without a
    // conflict with the first edit of the same unit.
    env.edit_miz(|m| set_unit_x(m, 1, 122.0));
    let (ok, out) = env.dcsm(&[Path::new("import"), &env.miz(), &env.repo()]);
    assert!(ok, "{out}");
    assert_eq!(unit_x(&env, "Alpha"), "122");
    let bravo = std::fs::read_to_string(env.group_file("Bravo")).unwrap();
    assert!(bravo.contains("x = 250,"), "{bravo}");

    // Importing it once more changes nothing.
    let (ok, out) = env.dcsm(&[Path::new("import"), &env.miz(), &env.repo()]);
    assert!(ok, "{out}");
    assert!(out.contains("no changes to import"), "{out}");
}

#[test]
fn import_keeps_uncommitted_changes_made_before_and_after_the_build() {
    let env = setup("dirty");
    // Uncommitted when building, and changed again after the build.
    let path = env.group_file("Bravo");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replacen("x = 200,", "x = 201,", 1)).unwrap();
    let (ok, out) = env.dcsm(&[Path::new("build"), &env.repo(), &env.miz()]);
    assert!(ok, "{out}");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replacen("x = 201,", "x = 202,", 1)).unwrap();

    env.edit_miz(|m| set_unit_x(m, 1, 111.0));
    let (ok, out) = env.dcsm(&[Path::new("import"), &env.miz(), &env.repo()]);
    assert!(ok, "{out}");
    assert_eq!(unit_x(&env, "Alpha"), "111");
    assert_eq!(unit_x(&env, "Bravo"), "202");
}

#[test]
fn conflicting_edits_are_marked_for_resolving() {
    let env = setup("conflict");
    let path = env.group_file("Alpha");
    let text = std::fs::read_to_string(&path).unwrap();
    let units = text.find("units").unwrap();
    let (head, tail) = text.split_at(units);
    std::fs::write(
        &path,
        format!("{head}{}", tail.replacen("x = 100,", "x = 150,", 1)),
    )
    .unwrap();
    env.git(&["commit", "-qam", "colleague moves Alpha-1"]);

    env.edit_miz(|m| set_unit_x(m, 1, 111.0));
    let (ok, out) = env.dcsm(&[Path::new("import"), &env.miz(), &env.repo()]);
    assert!(!ok, "{out}");
    assert!(out.contains("changed both in the DCS editor"), "{out}");
    assert!(out.contains("groups/blue/USA/vehicle/Alpha.lua"), "{out}");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("<<<<<<< here") && text.contains(">>>>>>> DCS editor"),
        "{text}"
    );
}

#[test]
fn miz_not_built_here_is_imported_against_the_latest_commit() {
    let env = setup("foreign");
    let foreign = env.dir.join("foreign.miz");
    std::fs::copy(env.miz(), &foreign).unwrap();
    let mut miz = Miz::open(&foreign).unwrap();
    let mut chunk = miz.parse_lua("mission").unwrap();
    set_unit_x(&mut chunk[0].1, 2, 222.0);
    miz.set_lua("mission", &chunk);
    miz.save(&foreign).unwrap();

    let (ok, out) = env.dcsm(&[Path::new("import"), &foreign, &env.repo()]);
    assert!(ok, "{out}");
    assert!(out.contains("was not built by dcsm"), "{out}");
    assert_eq!(unit_x(&env, "Bravo"), "222");
}

//! Per-user data (map view, options) stays out of the repository.

use dcs_miz::Miz;
use dcs_repo::{LocalState, RepoFiles};

fn sample_miz() -> Miz {
    let mut miz = Miz::new();
    miz.set_entry("theatre", b"Caucasus".to_vec());
    let mission = dcs_lua::parse_chunk(
        r#"mission = {
            map = { centerX = 1, centerY = 2, zoom = 3 },
            forcedOptions = { labels = 0 },
            coalition = {},
        }"#,
    )
    .unwrap();
    miz.set_lua("mission", &mission);
    let options = dcs_lua::parse_chunk(
        r#"options = { playerName = "Tester", graphics = { visibRange = "High" } }"#,
    )
    .unwrap();
    miz.set_lua("options", &options);
    miz
}

#[test]
fn options_are_local_not_in_repo() {
    let miz = sample_miz();
    let (repo, local) = dcs_repo::import(&miz).unwrap();

    assert!(repo.get("data/options.lua").is_none());
    let text = repo.text("data/mission.lua").unwrap();
    assert!(text.contains("forcedOptions"), "forced options stay in git");
    assert!(!text.contains("centerX"), "map view is local");
    assert!(local.options.is_some());

    // With local state: the .miz is complete again.
    let built = dcs_repo::build(&repo, &local).unwrap();
    assert_eq!(
        built.parse_lua("options").unwrap(),
        miz.parse_lua("options").unwrap()
    );

    // Fresh clone (no local state): built without options, default view.
    let built = dcs_repo::build(&repo, &LocalState::default()).unwrap();
    assert!(built.entry("options").is_none());
    assert!(built.text("mission").unwrap().contains("[\"map\"]"));
}

#[test]
fn local_state_save_and_load() {
    let root = std::env::temp_dir().join(format!("dcsm-local-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let (repo, local) = dcs_repo::import(&sample_miz()).unwrap();
    repo.save(&root).unwrap();
    local.save(&root).unwrap();
    assert_eq!(LocalState::load(&root).unwrap(), local);
    assert_eq!(RepoFiles::load(&root).unwrap(), repo);

    // Saving state without options keeps the existing local options.
    LocalState {
        view: local.view.clone(),
        options: None,
    }
    .save(&root)
    .unwrap();
    assert_eq!(LocalState::load(&root).unwrap(), local);

    std::fs::remove_dir_all(&root).unwrap();
}

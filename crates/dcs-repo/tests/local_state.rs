//! Per-user data (map view, currentKey, options) stays out of the repository.

use dcs_miz::Miz;
use dcs_repo::{LocalState, RepoFiles};

fn sample_miz() -> Miz {
    let mut miz = Miz::new();
    miz.set_entry("theatre", b"Caucasus".to_vec());
    let mission = dcs_lua::parse_chunk(
        r#"mission = {
            map = { centerX = 1, centerY = 2, zoom = 3 },
            currentKey = 30483,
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
    let (repo, local) = dcs_repo::import(&miz, None).unwrap();

    assert!(repo.get("data/options.lua").is_none());
    let text = repo.text("data/mission.lua").unwrap();
    assert!(text.contains("forcedOptions"), "forced options stay in git");
    assert!(!text.contains("centerX"), "map view is local");
    assert!(!text.contains("currentKey"), "currentKey is local");
    assert!(local.options.is_some());

    // With local state: the .miz is complete again.
    let built = dcs_repo::build(&repo, &local).unwrap().miz;
    assert_eq!(
        built.parse_lua("options").unwrap(),
        miz.parse_lua("options").unwrap()
    );

    let mission = built.text("mission").unwrap();
    assert!(mission.contains("[\"currentKey\"] = 30483,"));

    // Fresh clone (no local state): no options, default view and currentKey
    // (the DCS editor fails to load a mission without currentKey).
    let built = dcs_repo::build(&repo, &LocalState::default()).unwrap().miz;
    assert!(built.entry("options").is_none());
    let mission = built.text("mission").unwrap();
    assert!(mission.contains("[\"map\"]"));
    assert!(mission.contains("[\"currentKey\"] = 42,"));
}

#[test]
fn local_state_save_and_load() {
    let root = std::env::temp_dir().join(format!("dcsm-local-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let (repo, local) = dcs_repo::import(&sample_miz(), None).unwrap();
    repo.save(&root).unwrap();
    local.save(&root).unwrap();
    assert_eq!(LocalState::load(&root).unwrap(), local);
    assert_eq!(RepoFiles::load(&root).unwrap(), repo);

    // Saving partial state keeps the existing values of the missing parts.
    LocalState {
        view: local.view.clone(),
        current_key: None,
        options: None,
        warehouse_types: None,
    }
    .save(&root)
    .unwrap();
    assert_eq!(LocalState::load(&root).unwrap(), local);

    std::fs::remove_dir_all(&root).unwrap();
}

use rusqlite::Connection;
use sage_test_support::TestTempDir;
use sage_workbench_store::{MAX_DISMISSED_WALKTHROUGH_TIPS, SettingsStore};

#[test]
fn walkthrough_completion_and_dismissed_tips_persist_and_enforce_bounds() {
    let dir = TestTempDir::new("sage-walkthrough-store");
    let path = dir.join("settings.db");

    let store = SettingsStore::open(&path).unwrap();
    assert!(!store.walkthrough_completed().unwrap());
    assert!(store.dismissed_walkthrough_tips().unwrap().is_empty());
    assert!(
        !store
            .is_walkthrough_tip_dismissed("changes_moved_to_editor")
            .unwrap()
    );

    assert!(store.set_walkthrough_completed(true).unwrap());
    store
        .dismiss_walkthrough_tip("changes_moved_to_editor")
        .unwrap();
    // Idempotent second dismiss must succeed without duplicating.
    store
        .dismiss_walkthrough_tip("changes_moved_to_editor")
        .unwrap();
    store.dismiss_walkthrough_tip("first_diff_review").unwrap();

    // Invalid tip IDs fail closed.
    for invalid in ["", "   ", "has space", "bad/id", &"a".repeat(129)] {
        assert!(
            store.dismiss_walkthrough_tip(invalid).is_err(),
            "invalid tip id {invalid:?} should be rejected"
        );
    }
    drop(store);

    let reopened = SettingsStore::open(&path).unwrap();
    assert!(reopened.walkthrough_completed().unwrap());
    let tips: Vec<String> = reopened
        .dismissed_walkthrough_tips()
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(tips, vec!["changes_moved_to_editor", "first_diff_review"]);
    assert!(
        reopened
            .is_walkthrough_tip_dismissed("first_diff_review")
            .unwrap()
    );

    // Enforce bounded dismissed-tip capacity while allowing idempotent re-dismiss of existing IDs.
    for i in 2..MAX_DISMISSED_WALKTHROUGH_TIPS {
        reopened
            .dismiss_walkthrough_tip(&format!("tip_{i}"))
            .unwrap();
    }
    assert!(reopened.dismiss_walkthrough_tip("tip_overflow").is_err());
    reopened
        .dismiss_walkthrough_tip("first_diff_review")
        .unwrap();

    reopened.reset_walkthrough_state().unwrap();
    assert!(!reopened.walkthrough_completed().unwrap());
    assert!(reopened.dismissed_walkthrough_tips().unwrap().is_empty());
}

#[test]
fn existing_v1_settings_db_migrates_walkthrough_tables_preserving_onboarding() {
    let dir = TestTempDir::new("sage-walkthrough-migration");
    let path = dir.join("settings.db");

    // Simulate a pre-redesign profile at schema user_version=1 where onboarding was completed
    // and walkthrough tables did not exist yet.
    let legacy = Connection::open(&path).unwrap();
    legacy
        .execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE onboarding_state (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
             ) STRICT;
             INSERT INTO onboarding_state(singleton, completed) VALUES (1, 1);",
        )
        .unwrap();
    drop(legacy);

    let store = SettingsStore::open(&path).unwrap();
    assert!(store.onboarding_completed().unwrap());
    assert!(!store.walkthrough_completed().unwrap());
    assert!(store.dismissed_walkthrough_tips().unwrap().is_empty());

    store
        .dismiss_walkthrough_tip("changes_moved_to_editor")
        .unwrap();
    store.set_walkthrough_completed(true).unwrap();
    drop(store);

    let reopened = SettingsStore::open(&path).unwrap();
    assert!(reopened.onboarding_completed().unwrap());
    assert!(reopened.walkthrough_completed().unwrap());
    assert!(
        reopened
            .is_walkthrough_tip_dismissed("changes_moved_to_editor")
            .unwrap()
    );
}

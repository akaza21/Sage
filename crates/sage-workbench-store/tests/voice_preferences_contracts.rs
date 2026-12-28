use rusqlite::Connection;
use sage_test_support::TestTempDir;
use sage_voice::{PARAKEET_V3, RECOMMENDED_VOICE_MODEL};
use sage_workbench_store::SettingsStore;

#[test]
fn a_profile_from_the_one_model_version_keeps_its_microphone_and_can_choose_a_model() {
    let dir = TestTempDir::new("sage-voice-preferences");
    let path = dir.join("settings.db");
    let old = Connection::open(&path).unwrap();
    old.execute_batch(
        "CREATE TABLE voice_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           selected_model TEXT NOT NULL CHECK (selected_model IN ('parakeet-tdt-0.6b-v3')),
           input_device_id TEXT,
           idle_unload_secs INTEGER CHECK (idle_unload_secs IS NULL OR idle_unload_secs IN (0, 60, 300, 900))
         ) STRICT;
         INSERT INTO voice_preferences VALUES (1, 'parakeet-tdt-0.6b-v3', 'desk-mic', 900);",
    )
    .unwrap();
    drop(old);

    let store = SettingsStore::open(&path).unwrap();
    let mut preferences = store.voice_preferences().unwrap();
    assert_eq!(preferences.selected_model, RECOMMENDED_VOICE_MODEL.id);
    assert_eq!(preferences.input_device_id.as_deref(), Some("desk-mic"));
    assert_eq!(preferences.idle_unload_secs, Some(900));

    preferences.model_folder = Some("models".into());
    assert!(store.set_voice_preferences(preferences.clone()).is_err());
    preferences.selected_model = PARAKEET_V3.id.into();
    preferences.model_folder = Some(dir.display().to_string());
    store.set_voice_preferences(preferences.clone()).unwrap();
    drop(store);
    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.voice_preferences().unwrap(), preferences);
}

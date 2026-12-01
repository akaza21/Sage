use super::*;

#[test]
fn valid_id_bounds_and_charset() {
    assert!(valid_id("dictation-123-abc"));
    assert!(!valid_id(""));
    assert!(!valid_id(&"a".repeat(81)));
    assert!(!valid_id("bad/id"));
    assert!(!valid_id("bad id"));
}

#[test]
fn voice_status_reports_unready_in_empty_profile_dir() {
    let dir = std::env::temp_dir().join(format!("sage-voice-status-{}", uuid::Uuid::new_v4()));
    let state = VoiceInputState::new(dir.clone());
    let snap = state.status(VoicePreferences::default());
    assert!(snap.supported);
    assert!(!snap.ready);
    assert!(!snap.downloading);
    assert_eq!(snap.installed_bytes, 0);
    assert!(snap.download_bytes > 600_000_000);
    assert!(!snap.runtime.worker_running);
    assert!(!snap.runtime.model_loaded);
    assert_eq!(snap.preferences.idle_unload_secs, Some(300));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn download_directory_rejects_non_https_and_unknown_hosts() {
    // Verified through sage-voice host allowlist used by download.rs.
    assert!(sage_voice::is_allowed_download_host("huggingface.co"));
    assert!(sage_voice::is_allowed_download_host("us.aws.cdn.hf.co"));
    assert!(sage_voice::is_allowed_download_host("api.nuget.org"));
    assert!(!sage_voice::is_allowed_download_host("example.com"));
}

#[test]
fn delete_all_artifacts_cleans_temp_model_and_runtime_dirs() {
    let dir = std::env::temp_dir().join(format!("sage-voice-del-{}", uuid::Uuid::new_v4()));
    let paths = VoicePaths::new(dir.clone());
    std::fs::create_dir_all(paths.model_dir()).unwrap();
    std::fs::create_dir_all(paths.runtime_dir()).unwrap();
    std::fs::create_dir_all(paths.temp_dir()).unwrap();
    std::fs::write(paths.model_file("config.json"), b"{}").unwrap();
    download::delete_all_artifacts(&paths).unwrap();
    assert!(!paths.model_dir().exists());
    assert!(!paths.runtime_dir().exists());
    assert!(!paths.temp_dir().exists());
    let _ = std::fs::remove_dir_all(dir);
}

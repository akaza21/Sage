//! Black-box contract tests for Windows tray background residency, close guard, and single-instance activation.
//!
//! Contracts locked in:
//! 1. `decide_window_close` covers the full 2×2×2 matrix (active turns × keep_in_tray × explicit_quit)
//!    and tray tooltip/menu labels reflect 0, 1, and N active agents cleanly.
//! 2. `should_bypass_single_instance` bypasses for all 5 stdio/MCP/voice helper flags and
//!    `SAGE_ALLOW_MULTI_INSTANCE=1` while locking normal GUI launches per normalized profile path.
//! 3. `keep_in_tray` defaults to `true` and persists through `BackendRuntime` / `SettingsStore`.

use std::path::Path;

use sage_gpui::logging::{append_panic_log, redact_panic_payload};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::close_guard::{
    CloseAction, decide_window_close, tray_status_menu_label, tray_tooltip_text,
};
use sage_gpui::shell::single_instance::{
    SingleInstanceStatus, profile_instance_hash, should_bypass_single_instance,
    try_acquire_profile_lock,
};

#[test]
fn close_guard_decision_matrix_and_tray_labels() {
    let cases: &[(usize, bool, bool, CloseAction)] = &[
        (0, false, false, CloseAction::QuitNow),
        (0, true, false, CloseAction::HideToTray { active_turns: 0 }),
        (2, false, false, CloseAction::HideToTray { active_turns: 2 }),
        (3, true, false, CloseAction::HideToTray { active_turns: 3 }),
        (0, false, true, CloseAction::QuitNow),
        (0, true, true, CloseAction::QuitNow),
        (1, false, true, CloseAction::ConfirmQuit { active_turns: 1 }),
        (4, true, true, CloseAction::ConfirmQuit { active_turns: 4 }),
    ];
    for &(active_turns, keep_in_tray, explicit_quit, expected) in cases {
        assert_eq!(
            decide_window_close(active_turns, keep_in_tray, explicit_quit),
            expected,
            "active_turns={active_turns} keep_in_tray={keep_in_tray} explicit_quit={explicit_quit}"
        );
    }

    assert_eq!(tray_tooltip_text(0), "Sage");
    assert_eq!(tray_tooltip_text(1), "Sage — 1 agent working");
    assert_eq!(tray_tooltip_text(3), "Sage — 3 agents working");
    assert_eq!(tray_status_menu_label(0), "No active agents");
    assert_eq!(tray_status_menu_label(1), "1 active agent");
    assert_eq!(tray_status_menu_label(3), "3 active agents");
}

#[test]
fn single_instance_bypass_and_profile_hash_contracts() {
    let bypass_cases: &[(&[&str], Option<&str>, bool)] = &[
        (&[], None, false),
        (&["--open", "D:/repo"], None, false),
        (&[], Some("0"), false),
        (&[], Some("1"), true),
        (&[], Some("true"), true),
        (&["--voice-worker"], None, true),
        (&["--artifacts-mcp-bridge"], None, true),
        (&["--agents-mcp-bridge"], None, true),
        (&["--sage-workspace-search-helper-v1"], None, true),
        (&["--sage-browser-mcp-stdio"], None, true),
    ];
    for &(args, env_val, expected) in bypass_cases {
        assert_eq!(
            should_bypass_single_instance(args, env_val),
            expected,
            "args={args:?} env={env_val:?}"
        );
    }

    let (path_a, path_b, path_other) = if cfg!(windows) {
        (
            Path::new("C:\\Users\\Sage\\profile"),
            Path::new("C:\\Users\\Sage\\profile\\"),
            Path::new("C:\\Users\\Sage\\other"),
        )
    } else {
        (
            Path::new("/tmp/sage/profile"),
            Path::new("/tmp/sage/profile/"),
            Path::new("/tmp/sage/other"),
        )
    };
    let hash_a = profile_instance_hash(path_a);
    let hash_b = profile_instance_hash(path_b);
    let hash_other = profile_instance_hash(path_other);
    assert_eq!(hash_a.len(), 16);
    assert_eq!(hash_a, hash_b);
    assert_ne!(hash_a, hash_other);
}

#[test]
fn keep_in_tray_preference_persists_and_active_turns_starts_zero() {
    let dir = std::env::temp_dir().join(format!("sage-tray-pref-{}", uuid::Uuid::new_v4()));
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    assert!(rt.keep_in_tray(), "keep_in_tray must default to true");
    assert_eq!(rt.active_turn_count(), 0);
    assert!(!rt.set_keep_in_tray(false).expect("persist false"));
    drop(rt);

    let reopened = BackendRuntime::open_in(dir.clone()).expect("reopen runtime");
    assert!(!reopened.keep_in_tray(), "keep_in_tray=false must persist");
    assert!(reopened.set_keep_in_tray(true).expect("persist true"));
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn single_instance_lock_enforces_mutual_exclusion_and_logging_hardening() {
    let dir = std::env::temp_dir().join(format!("sage-inst-lock-{}", uuid::Uuid::new_v4()));
    let SingleInstanceStatus::Acquired(guard) = try_acquire_profile_lock(&dir) else {
        panic!("first lock must succeed");
    };
    assert!(matches!(
        try_acquire_profile_lock(&dir),
        SingleInstanceStatus::ActivatedExisting
    ));
    drop(guard);
    assert!(matches!(
        try_acquire_profile_lock(&dir),
        SingleInstanceStatus::Acquired(_)
    ));

    let redacted = redact_panic_payload(
        "Bearer tok_secret_12345 Authorization: Bearer hdr_secret_99 \
         https://alice:hunter2@api.example.com/v1 sk-live-secret1234567890 \
         ghp_1234567890abcdef1234567890abcdef1234 AIzaSyD1234567890abcdef1234567890abcdef1 \
         SAGE_ARTIFACTS_MCP_TOKEN=deadbeef9876543210",
    );
    for secret in [
        "tok_secret_12345",
        "hdr_secret_99",
        "hunter2",
        "sk-live-secret1234567890",
        "ghp_1234567890abcdef1234567890abcdef1234",
        "AIzaSyD1234567890abcdef1234567890abcdef1",
        "deadbeef9876543210",
    ] {
        assert!(!redacted.contains(secret), "secret leaked: {secret}");
    }
    let benign = "index out of bounds: the len is 3 but the index is 5";
    assert_eq!(redact_panic_payload(benign), benign);

    let log_path = dir.join("logs").join("sage-panic.log");
    append_panic_log(&log_path, "test panic line\n");
    assert!(
        std::fs::read_to_string(&log_path)
            .unwrap()
            .contains("test panic line")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [dir.join("sage-instance.lock"), log_path] {
            let mode = std::fs::symlink_metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let decoy = dir.join("decoy.txt");
        std::fs::write(&decoy, "safe").unwrap();
        let sym_log = dir.join("logs").join("sym-panic.log");
        std::os::unix::fs::symlink(&decoy, &sym_log).unwrap();
        append_panic_log(&sym_log, "must-not-write\n");
        assert_eq!(std::fs::read_to_string(&decoy).unwrap(), "safe");
        let sym_dir = dir.join("sym-inst");
        std::fs::create_dir_all(&sym_dir).unwrap();
        std::os::unix::fs::symlink(&decoy, sym_dir.join("sage-instance.lock")).unwrap();
        assert!(matches!(
            try_acquire_profile_lock(&sym_dir),
            SingleInstanceStatus::ActivatedExisting
        ));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

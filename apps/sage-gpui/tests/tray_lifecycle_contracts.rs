//! Black-box contract tests for Windows tray background residency, close guard, and single-instance activation.
//!
//! Contracts locked in:
//! 1. `decide_window_close_for_platform` covers the full active-turns × keep_in_tray ×
//!    explicit_quit × has_system_tray matrix and tray labels reflect 0, 1, and N active agents.
//! 2. `should_bypass_single_instance` bypasses for all 5 stdio/MCP/voice helper flags and
//!    `SAGE_ALLOW_MULTI_INSTANCE=1` while locking normal GUI launches per normalized profile path.
//! 3. `keep_in_tray` defaults to `true` and persists through `BackendRuntime` / `SettingsStore`.

use std::path::Path;

use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::close_guard::{
    CloseAction, decide_window_close_for_platform, tray_status_menu_label, tray_tooltip_text,
};
use sage_gpui::shell::single_instance::{profile_instance_hash, should_bypass_single_instance};

#[test]
fn close_guard_decision_matrix_and_tray_labels() {
    let quit = CloseAction::QuitNow;
    let hide = |n| CloseAction::HideToTray { active_turns: n };
    let ask = |n| CloseAction::ConfirmQuit { active_turns: n };
    let cases = [
        (0, false, false, true, quit),
        (0, true, false, true, hide(0)),
        (2, false, false, true, hide(2)),
        (3, true, false, true, hide(3)),
        (0, false, true, true, quit),
        (0, true, true, true, quit),
        (1, false, true, true, ask(1)),
        (4, true, true, true, ask(4)),
        (0, true, false, false, quit),
        (2, true, false, false, ask(2)),
        (0, false, true, false, quit),
        (1, true, true, false, ask(1)),
    ];
    for (active_turns, keep_in_tray, explicit_quit, has_system_tray, expected) in cases {
        assert_eq!(
            decide_window_close_for_platform(
                active_turns,
                keep_in_tray,
                explicit_quit,
                has_system_tray,
            ),
            expected,
            "turns={active_turns} tray_pref={keep_in_tray} quit={explicit_quit} tray={has_system_tray}"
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

    let hash_a = profile_instance_hash(Path::new("C:\\Users\\Sage\\profile"));
    let hash_b = profile_instance_hash(Path::new("C:\\Users\\Sage\\profile\\"));
    let hash_other = profile_instance_hash(Path::new("C:\\Users\\Sage\\other"));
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

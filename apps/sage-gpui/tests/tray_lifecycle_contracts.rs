//! Black-box contract tests for Windows tray background residency, close guard, and single-instance activation.
//!
//! Contracts locked in:
//! 1. `decide_window_close_for_platform` covers the full active-turns × unsaved files ×
//!    keep_in_tray × explicit_quit × has_system_tray matrix and tray labels reflect 0, 1, and N active agents.
//! 2. `should_bypass_single_instance` bypasses for all 5 stdio/MCP/voice helper flags and
//!    `SAGE_ALLOW_MULTI_INSTANCE=1` while locking normal GUI launches per normalized profile path.
//! 3. `keep_in_tray` defaults to `true` and persists through `BackendRuntime` / `SettingsStore`.

use std::path::Path;

use sage_gpui::logging::{append_panic_log, redact_panic_payload};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::close_guard::{
    CloseAction, decide_window_close_for_platform, tray_status_menu_label, tray_tooltip_text,
};
use sage_gpui::shell::single_instance::{
    SingleInstanceStatus, profile_instance_hash, should_bypass_single_instance,
    try_acquire_profile_lock,
};

#[test]
fn close_guard_decision_matrix_and_tray_labels() {
    let quit = CloseAction::QuitNow;
    let hide = |n| CloseAction::HideToTray { active_turns: n };
    let ask = |n| CloseAction::ConfirmQuit { active_turns: n };
    let cases = [
        (0, 0, false, false, true, quit),
        (0, 0, true, false, true, hide(0)),
        (2, 0, false, false, true, hide(2)),
        (3, 0, true, false, true, hide(3)),
        (0, 0, false, true, true, quit),
        (0, 0, true, true, true, quit),
        (1, 0, false, true, true, ask(1)),
        (4, 0, true, true, true, ask(4)),
        (0, 0, true, false, false, quit),
        (2, 0, true, false, false, ask(2)),
        (0, 0, false, true, false, quit),
        (1, 0, true, true, false, ask(1)),
        (0, 2, false, false, true, ask(0)),
        (0, 2, true, false, true, hide(0)),
        (0, 1, true, true, true, ask(0)),
        (0, 1, true, false, false, ask(0)),
        (2, 1, false, false, true, hide(2)),
        (2, 1, true, true, true, ask(2)),
    ];
    for (active_turns, unsaved, keep_in_tray, explicit_quit, has_system_tray, expected) in cases {
        assert_eq!(
            decide_window_close_for_platform(
                active_turns,
                unsaved,
                keep_in_tray,
                explicit_quit,
                has_system_tray,
            ),
            expected,
            "turns={active_turns} unsaved={unsaved} tray_pref={keep_in_tray} quit={explicit_quit} tray={has_system_tray}"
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

    let p = if cfg!(windows) { r"C:\a\p" } else { "/a/p" };
    let p_slash = format!("{p}{}", std::path::MAIN_SEPARATOR);
    let hash_a = profile_instance_hash(Path::new(p));
    let hash_b = profile_instance_hash(Path::new(&p_slash));
    let hash_other = profile_instance_hash(Path::new("/a/other"));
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

#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn the_main_thread_has_room_to_draw_every_view() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_sage-gpui")).unwrap();
    let at = |offset: usize| {
        let bytes = program[offset..offset + 4].try_into().unwrap();
        u32::from_le_bytes(bytes) as usize
    };
    let stack_reserve = at(at(0x3c) + 96);
    assert_eq!(stack_reserve, 8 << 20);
}

#[test]
fn single_instance_lock_enforces_mutual_exclusion_and_logging_hardening() {
    use SingleInstanceStatus as S;
    use std::fs::{self, read_to_string as read};
    let dir = std::env::temp_dir().join(format!("sage-inst-{}", uuid::Uuid::new_v4()));
    let got = |p: &Path| matches!(try_acquire_profile_lock(p), S::Acquired(_));
    let S::Acquired(g) = try_acquire_profile_lock(&dir) else {
        panic!()
    };
    #[cfg(not(windows))]
    {
        assert!(!got(&dir));
        drop(g);
    }
    #[cfg(windows)]
    {
        use sage_gpui::shell::tray::{SystemTray, TrayCommand};
        let (tx, mut commands) = tokio::sync::mpsc::channel(1);
        let tray = SystemTray::start(&dir, 0, 0, tx);
        assert!(matches!(
            try_acquire_profile_lock(&dir),
            S::ActivatedExisting
        ));
        assert!(matches!(
            commands.blocking_recv(),
            Some(TrayCommand::RestoreWindow)
        ));
        tray.shutdown();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(1));
            drop(g);
        });
    }
    assert!(got(&dir));
    let raw = "Bearer tok_s1 Authorization: Bearer hdr_s2 https://a:hunter2@e.co \
        sk-live-secret123 ghp_1234567890abcdef1234567890abcdef1234 \
        AIzaSyD1234567890abcdef1234567890abcdef1 SAGE_X_TOKEN=deadbeef98";
    let red = redact_panic_payload(raw);
    let leaks = "tok_s1 hdr_s2 hunter2 sk-live-secret123 ghp_1234 AIzaSyD1234 deadbeef98";
    assert!(leaks.split(' ').all(|s| !red.contains(s)));
    assert_eq!(redact_panic_payload("index: 3"), "index: 3");
    let log = dir.join("logs/sage-panic.log");
    append_panic_log(&log, "panic-ok\n");
    assert!(read(&log).unwrap().contains("panic-ok"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let mode = |p: &Path| fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join("sage-instance.lock")), 0o600);
        assert_eq!(mode(&log), 0o600);
        let decoy = dir.join("d");
        fs::write(&decoy, "safe").unwrap();
        let (sl, sld, si) = (dir.join("logs/s"), dir.join("sl"), dir.join("si"));
        symlink(&decoy, &sl).unwrap();
        append_panic_log(&sl, "nope\n");
        symlink(dir.join("logs"), &sld).unwrap();
        append_panic_log(&sld.join("v.log"), "ok\n");
        fs::create_dir_all(&si).unwrap();
        symlink(&decoy, si.join("sage-instance.lock")).unwrap();
        assert!(got(&si) && got(&decoy) && read(&decoy).unwrap() == "safe");
        assert!(read(dir.join("logs/v.log")).unwrap().contains("ok"));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_blank_or_unusable_profile_setting_stops_sage_before_it_touches_any_folder() {
    use std::fs;
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let dir = std::env::temp_dir().join(format!("sage-blank-profile-{}", uuid::Uuid::new_v4()));
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let file = dir.join("a-file");
    fs::write(&file, "").unwrap();

    for setting in ["".as_ref(), "  ".as_ref(), file.as_os_str()] {
        let mut sage = Command::new(env!("CARGO_BIN_EXE_sage-gpui"))
            .current_dir(&home)
            .env("SAGE_PROFILE_DIR", setting)
            .envs(["HOME", "XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA"].map(|key| (key, &home)))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut message = vec![0; "Sage did not start.\n\nSAGE_PROFILE_DIR".len()];
        let read = sage.stderr.take().unwrap().read_exact(&mut message);
        let _ = sage.kill();
        let status = sage.wait().unwrap();
        read.unwrap();
        assert_eq!(
            String::from_utf8_lossy(&message),
            "Sage did not start.\n\nSAGE_PROFILE_DIR"
        );
        assert!(!status.success());
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    }
    let _ = fs::remove_dir_all(&dir);
}

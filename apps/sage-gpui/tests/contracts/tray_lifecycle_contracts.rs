use std::path::Path;

use gpui::{
    AppContext as _, Bounds, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    WindowBounds, point, px, size,
};
use sage_gpui::logging::{append_panic_log, redact_panic_payload};
use sage_gpui::platform::{LaunchWindowAction, decide_launch_window_action};
use sage_gpui::runtime::{BackendRuntime, shutdown_limit};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::shell::close_guard::{
    CloseAction, confirm_quit_text_with_terminals, decide_window_close_for_platform,
    shutdown_watchdog_limit,
};
use sage_gpui::shell::single_instance::{
    INSTANCE_META_FILE, InstanceConflictAction, REPLACE_RUNNING_ARG, RunningInstanceInfo,
    SingleInstanceStatus, decide_instance_conflict, has_replace_running_arg, profile_instance_hash,
    replace_handoff_limit, should_bypass_single_instance, try_acquire_profile_lock,
    try_acquire_profile_lock_with_handoff,
};
use sage_gpui::shell::window_placement::{
    placement_from_window_bounds, resolve_startup_window_placement,
};
use sage_gpui::state::{ActiveOverlay, WorkbenchState};
use sage_test_support::TestTempDir;
use sage_workbench_store::WindowPlacement;

#[test]
fn closing_never_loses_running_agents_or_unsaved_files() {
    let quit = CloseAction::QuitNow;
    let hide = CloseAction::HideToTray;
    let ask = CloseAction::ConfirmQuit;
    let cases = [
        (0, 0, false, false, true, quit),
        (0, 0, true, false, true, hide),
        (3, 0, true, false, true, hide),
        (0, 0, true, true, true, quit),
        (1, 0, false, true, true, ask),
        (0, 0, true, false, false, quit),
        (2, 0, true, false, false, ask),
        (0, 2, false, false, true, ask),
        (0, 2, true, false, true, hide),
        (0, 1, true, true, true, ask),
        (0, 1, true, false, false, ask),
        (2, 1, false, false, true, hide),
    ];
    for (running, unsaved, keep_in_tray, explicit_quit, has_system_tray, expected) in cases {
        assert_eq!(
            decide_window_close_for_platform(
                running,
                unsaved,
                keep_in_tray,
                explicit_quit,
                has_system_tray,
            ),
            expected,
            "running={running} unsaved={unsaved} tray_pref={keep_in_tray} quit={explicit_quit} tray={has_system_tray}"
        );
    }
    let (t1, d1) = confirm_quit_text_with_terminals(
        0,
        1,
        false,
        &sage_gpui::state::UnsavedFiles::default(),
        true,
    );
    assert_eq!(t1, "1 terminal is still open");
    assert!(d1.contains("terminal processes") && d1.contains("system tray"));
    let (t2, d2) = confirm_quit_text_with_terminals(
        1,
        2,
        false,
        &sage_gpui::state::UnsavedFiles::default(),
        false,
    );
    assert_eq!(t2, "1 agent is still working");
    assert!(d2.contains("2 terminals are still open") && !d2.contains("system tray"));
}

#[test]
fn helpers_start_beside_the_one_window_of_a_profile() {
    let bypass_cases: &[(&[&str], Option<&str>, bool)] = &[
        (&[], None, false),
        (&["--open", "D:/repo"], None, false),
        (&[], Some("0"), false),
        (&[], Some("1"), true),
        (&[], Some("true"), true),
        (&["--voice-worker"], None, true),
        (&["--artifacts-mcp-bridge"], None, true),
        (&["--agents-mcp-bridge"], None, true),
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
fn keep_in_tray_is_off_until_you_turn_it_on() {
    let dir = TestTempDir::new("sage-tray-pref");
    let rt = BackendRuntime::open_in(dir.join("profile")).expect("open runtime");
    assert!(!rt.keep_in_tray(), "keep_in_tray must default to false");
    assert!(!rt.settings().startup_snapshot().expect("snapshot").3[1]);
    assert!(rt.set_keep_in_tray(true).expect("persist true"));
    drop(rt);

    let reopened = BackendRuntime::open_in(dir.join("profile")).expect("reopen runtime");
    assert!(reopened.keep_in_tray(), "keep_in_tray=true must persist");
    assert!(!reopened.set_keep_in_tray(false).expect("persist false"));
    drop(reopened);

    let again = BackendRuntime::open_in(dir.join("profile")).expect("reopen runtime again");
    assert!(!again.keep_in_tray(), "keep_in_tray=false must persist");
}

#[test]
fn instance_conflict_replaces_only_different_binaries_or_explicit_flag() {
    use InstanceConflictAction::{ActivateExisting, ReplaceExisting};

    let info = |pid, exe_path: &str, exe_len, exe_modified_ms, version: &str| RunningInstanceInfo {
        pid,
        exe_path: exe_path.to_owned(),
        exe_len,
        exe_modified_ms,
        version: version.to_owned(),
    };
    let path = if cfg!(windows) {
        r"C:\Sage\sage-gpui.exe"
    } else {
        "/usr/local/bin/sage-gpui"
    };
    let same_path = if cfg!(windows) {
        r"c:\sage\SAGE-GPUI.EXE"
    } else {
        path
    };
    let base = info(100, path, 10_000, 1_700_000_000_000, "0.1.0");
    let same_other_pid = info(200, same_path, 10_000, 1_700_000_000_000, "0.1.0");
    let diff_path = info(
        200,
        "/opt/sage-new/sage-gpui",
        10_000,
        1_700_000_000_000,
        "0.1.0",
    );
    let diff_len = info(200, path, 10_001, 1_700_000_000_000, "0.1.0");
    let diff_mtime = info(200, path, 10_000, 1_700_000_000_001, "0.1.0");
    let diff_ver = info(200, path, 10_000, 1_700_000_000_000, "0.2.0");

    for (running, launching, replace_flag, expected) in [
        (Some(&base), Some(&same_other_pid), false, ActivateExisting),
        (Some(&base), Some(&same_other_pid), true, ReplaceExisting),
        (Some(&base), Some(&diff_path), false, ReplaceExisting),
        (Some(&base), Some(&diff_len), false, ReplaceExisting),
        (Some(&base), Some(&diff_mtime), false, ReplaceExisting),
        (Some(&base), Some(&diff_ver), false, ReplaceExisting),
        (None, Some(&base), false, ActivateExisting),
        (Some(&base), None, false, ActivateExisting),
        (None, None, true, ReplaceExisting),
    ] {
        assert_eq!(
            decide_instance_conflict(running, launching, replace_flag),
            expected
        );
    }
    assert!(!has_replace_running_arg(["--open", "D:/repo"]));
    assert!(has_replace_running_arg(["--open", REPLACE_RUNNING_ARG]));
    assert!(shutdown_watchdog_limit() > shutdown_limit());
    assert!(replace_handoff_limit() > shutdown_watchdog_limit());
}

#[test]
fn replace_handoff_signals_existing_instance_and_acquires_after_exit() {
    use sage_gpui::shell::tray::{SystemTray, TrayCommand};

    #[cfg(unix)]
    let dir = TestTempDir::new_in(Path::new("/tmp"), "sr");
    #[cfg(not(unix))]
    let dir = TestTempDir::new("sage-replace");

    let mk = |exe: &str, len, mtime| RunningInstanceInfo {
        pid: std::process::id(),
        exe_path: exe.to_owned(),
        exe_len: len,
        exe_modified_ms: mtime,
        version: "0.1.0".to_owned(),
    };
    let old_info = mk("old-sage", 100, 1_000);
    let new_info = mk("new-sage", 200, 2_000);
    let SingleInstanceStatus::Acquired(first_guard) =
        try_acquire_profile_lock_with_handoff(&dir, Some(old_info), false)
    else {
        panic!("first instance must acquire lock");
    };
    let (tx, mut commands) = tokio::sync::mpsc::channel(4);
    let tray = SystemTray::start(&dir, 0, 0, first_guard.owns_lock(), tx);
    #[cfg(unix)]
    let secondary_tray = {
        let (stx, _srx) = tokio::sync::mpsc::channel(1);
        SystemTray::start(&dir, 0, 0, false, stx)
    };

    let handoff_dir = dir.path().to_path_buf();
    let expected_new = new_info.clone();
    let waiter = std::thread::spawn(move || {
        try_acquire_profile_lock_with_handoff(&handoff_dir, Some(new_info), false)
    });
    assert_eq!(commands.blocking_recv(), Some(TrayCommand::RequestReplace));
    #[cfg(unix)]
    {
        let sock = dir.join("sage-instance.sock");
        assert!(
            sock.exists(),
            "unix control socket must exist while tray is live"
        );
        secondary_tray.shutdown();
        assert!(
            sock.exists(),
            "secondary non-owning tray must not unlink active control socket"
        );
    }
    let shutdown_started = std::time::Instant::now();
    tray.shutdown();
    assert!(shutdown_started.elapsed() < std::time::Duration::from_secs(2));
    #[cfg(unix)]
    assert!(
        !dir.join("sage-instance.sock").exists(),
        "owning tray shutdown must wake blocking accept and unlink its socket"
    );
    drop(first_guard);

    let SingleInstanceStatus::Acquired(second_guard) = waiter.join().expect("handoff thread")
    else {
        panic!("replacement instance must acquire lock after existing exits");
    };
    let meta_raw = std::fs::read_to_string(dir.join(INSTANCE_META_FILE)).expect("read meta");
    assert_eq!(
        serde_json::from_str::<RunningInstanceInfo>(&meta_raw).unwrap(),
        expected_new
    );
    drop(second_guard);
    assert!(!dir.join(INSTANCE_META_FILE).exists());

    #[cfg(unix)]
    {
        let SingleInstanceStatus::Acquired(_hold) =
            try_acquire_profile_lock_with_handoff(&dir, None, false)
        else {
            panic!("reacquire lock for stale-pid check");
        };
        let dead = RunningInstanceInfo {
            pid: 999_999_999,
            exe_path: "dead-sage".to_owned(),
            exe_len: 1,
            exe_modified_ms: 1,
            version: "0.0.0".to_owned(),
        };
        std::fs::write(
            dir.join(INSTANCE_META_FILE),
            serde_json::to_vec(&dead).unwrap(),
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert!(matches!(
            try_acquire_profile_lock_with_handoff(&dir, Some(expected_new), false),
            SingleInstanceStatus::ActivatedExisting
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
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
fn one_window_holds_a_profile_and_its_crash_log_hides_secrets() {
    use SingleInstanceStatus as S;
    use std::fs;
    let dir = TestTempDir::new("sage-inst");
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
        let tray = SystemTray::start(&dir, 0, 0, g.owns_lock(), tx);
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
    assert!(fs::read_to_string(&log).unwrap().contains("panic-ok"));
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
        assert!(!append_panic_log(&sl, "nope\n"));
        symlink(dir.join("logs"), &sld).unwrap();
        append_panic_log(&sld.join("v.log"), "ok\n");
        fs::create_dir_all(&si).unwrap();
        symlink(&decoy, si.join("sage-instance.lock")).unwrap();
        assert!(got(&si) && got(&decoy) && fs::read_to_string(&decoy).unwrap() == "safe");
        assert!(
            fs::read_to_string(dir.join("logs/v.log"))
                .unwrap()
                .contains("ok")
        );
    }
}

#[test]
fn a_blank_or_unusable_profile_setting_stops_sage_before_it_touches_any_folder() {
    use std::fs;
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let dir = TestTempDir::new("sage-blank-profile");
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
}

#[cfg(target_os = "linux")]
#[test]
fn sage_says_that_it_needs_a_display_and_ends() {
    let dir = TestTempDir::new("sage-no-display");
    let profile = dir.join("profile");
    let sage = std::process::Command::new(env!("CARGO_BIN_EXE_sage-gpui"))
        .env("SAGE_PROFILE_DIR", &profile)
        .env("WAYLAND_DISPLAY", "")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert_eq!(sage.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&sage.stderr).contains("no Wayland or X11 display"));
    assert!(!profile.exists());
}

#[test]
fn a_new_window_always_opens_where_you_can_see_it() {
    use LaunchWindowAction::{KeepVisible, RestoreFromMinimized, ShowNormal};
    for (is_minimized, is_visible, action) in [
        (true, true, RestoreFromMinimized),
        (true, false, RestoreFromMinimized),
        (false, false, ShowNormal),
        (false, true, KeepVisible),
    ] {
        assert_eq!(
            decide_launch_window_action(is_minimized, is_visible),
            action,
            "minimized {is_minimized} visible {is_visible}"
        );
    }

    let screen = |x| Bounds::new(point(px(x), px(0.0)), size(px(1920.0), px(1080.0)));
    let saved = WindowPlacement {
        x: 2000,
        y: 80,
        width: 1200,
        height: 800,
        maximized: true,
    };
    let open_on = |screens: &[Bounds<Pixels>]| {
        let (at, screen) = resolve_startup_window_placement(Some(saved), screens).unwrap();
        assert!(at.maximized);
        assert_eq!((at.width, at.height), (1200, 800));
        (at.x, at.y, screen)
    };
    assert_eq!(open_on(&[screen(0.0), screen(1920.0)]), (2000, 80, 1));
    let (x, y, _) = open_on(&[screen(0.0)]);
    assert!((0..=720).contains(&x) && (0..=280).contains(&y), "{x} {y}");

    let area = Bounds::new(point(px(100.0), px(100.0)), size(px(1200.0), px(800.0)));
    let bounds = WindowBounds::Windowed(area);
    assert!(placement_from_window_bounds(bounds, true).is_none());
    assert!(placement_from_window_bounds(bounds, false).is_some());
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn quit_question_takes_focus_and_closes_without_quitting(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let folder = TestTempDir::new("sage-quit-question");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let view_state = state.clone();
    let (_view, vcx) = cx.add_window_view(|w, cx| WorkbenchView::new(view_state, w, cx));
    draw(vcx);
    let focused = |vcx: &mut VisualTestContext| vcx.update(|w, cx| w.focused(cx));
    let before = focused(vcx);

    for escape in [true, false] {
        state.update(vcx, |s, cx| {
            s.confirm_quit_running = 1;
            s.overlay = Some(ActiveOverlay::ConfirmQuit);
            cx.notify();
        });
        draw(vcx);
        let dialog = focused(vcx);
        assert!(dialog.is_some() && dialog != before);

        let stop = vcx.debug_bounds("confirm-quit-stop").expect("Stop & quit");
        let modal = vcx.debug_bounds("confirm-quit-modal").expect("dialog");
        let aside = modal.origin + point(px(6.0), px(6.0));
        vcx.simulate_mouse_down(stop.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(aside, MouseButton::Left, Modifiers::default());
        draw(vcx);
        assert_eq!(
            focused(vcx),
            dialog,
            "an abandoned press must not arm Enter"
        );

        vcx.simulate_keystrokes("secondary-3");
        draw(vcx);
        draw(vcx);
        assert_eq!(focused(vcx), dialog, "another level must not take focus");

        if escape {
            vcx.simulate_keystrokes("escape");
        } else {
            let cancel = vcx.debug_bounds("confirm-quit-cancel").expect("Cancel");
            vcx.simulate_click(cancel.center(), Modifiers::default());
        }
        draw(vcx);
        assert!(state.read_with(vcx, |s, _| s.overlay.is_none()));
        assert!(vcx.debug_bounds("confirm-quit-modal").is_none());
        assert_ne!(focused(vcx), dialog);
    }
}

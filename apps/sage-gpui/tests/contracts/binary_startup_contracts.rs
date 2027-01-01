//! Binary-entrypoint startup contracts that execute or inspect `CARGO_BIN_EXE_sage-gpui`.

use sage_test_support::TestTempDir;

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

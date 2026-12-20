//! Black-box contract tests for PR-14 macOS GPUI platform parity.
//!
//! Contracts:
//! 1. macOS bindings use `cmd` without `ctrl`/`ctrl-f4`/`alt-d`; labels translate Windows <-> macOS.
//! 2. macOS titlebar reserves `74px` for `(12, 14)` traffic lights; trayless close skips `HideToTray`.
//! 3. macOS Chromium discovery covers `/Applications` and `~/Applications` across 5 bundles.

use std::path::PathBuf;

use sage_gpui::platform::{
    ChromiumDiscoveryEnv, TargetPlatform as Os, back_to_chat_tooltip, chromium_binary_candidates,
    format_shortcut_for, titlebar_chrome,
};
use sage_gpui::settings::{
    BROWSER_SHORTCUTS, EDITOR_SHORTCUTS, TERMINAL_SHORTCUTS, WORKBENCH_SHORTCUTS,
};
use sage_gpui::shell::close_guard::{CloseAction, decide_window_close_for_platform};
use sage_gpui::shell::workbench_bindings_for;

fn has(bs: &[gpui::KeyBinding], k: &str, mods: (bool, bool, bool, bool)) -> bool {
    bs.iter().any(|b| {
        b.keystrokes().iter().any(|ks| {
            let m = ks.modifiers();
            ks.key() == k && (m.platform, m.control, m.alt, m.shift) == mods
        })
    })
}

#[test]
fn macos_and_windows_keybindings_and_shortcut_labels_contract() {
    let mac = workbench_bindings_for(Os::MacOs);
    let win = workbench_bindings_for(Os::Windows);
    assert_eq!(win.len(), mac.len() + 2);
    let pairs = [
        ("b", 0),
        ("e", 2),
        ("p", 0),
        ("p", 2),
        ("k", 0),
        ("o", 1),
        ("j", 0),
        (",", 0),
        ("w", 0),
        ("q", 0),
    ];
    for (k, mask) in pairs {
        let (a, s) = (mask & 1 != 0, mask & 2 != 0);
        assert!(has(&mac, k, (true, false, a, s)) && has(&win, k, (false, true, a, s)));
    }
    assert!(
        has(&mac, "[", (true, false, false, false)) && has(&mac, "]", (true, false, false, false))
    );
    assert!(
        has(&win, "left", (false, false, true, false))
            && has(&win, "f4", (false, true, false, false))
    );
    assert!(!has(&mac, "f4", (false, true, false, false)));
    assert!(
        mac.iter()
            .all(|b| b.keystrokes().iter().all(|ks| !ks.modifiers().control))
    );
    for &(wk, _) in WORKBENCH_SHORTCUTS
        .iter()
        .chain(EDITOR_SHORTCUTS)
        .chain(TERMINAL_SHORTCUTS)
        .chain(BROWSER_SHORTCUTS)
    {
        let mk = format_shortcut_for(Os::MacOs, wk);
        assert!(!mk.contains("Ctrl+") && !mk.contains("Alt+Left") && !mk.contains("Alt+D"));
        assert_eq!(format_shortcut_for(Os::Windows, wk), wk);
    }
    assert_eq!(back_to_chat_tooltip("PR", Os::MacOs), "Back to PR (Cmd+[)");
    assert_eq!(
        back_to_chat_tooltip("PR", Os::Windows),
        "Back to PR (Alt+Left)"
    );
}

#[test]
fn macos_titlebar_chrome_close_policy_and_chromium_bundles_contract() {
    let (mac, win) = (titlebar_chrome(Os::MacOs), titlebar_chrome(Os::Windows));
    assert_eq!(
        (mac.height_px, mac.traffic_light_position),
        (40.0, Some((12.0, 14.0)))
    );
    assert!((72.0..=78.0).contains(&mac.left_inset_px) && !mac.show_custom_window_controls);
    assert_eq!(
        (win.height_px, win.traffic_light_position, win.left_inset_px),
        (40.0, None, 0.0)
    );
    assert!(win.show_custom_window_controls);
    assert_eq!(
        decide_window_close_for_platform(0, true, false, false),
        CloseAction::QuitNow
    );
    assert_eq!(
        decide_window_close_for_platform(2, true, false, false),
        CloseAction::ConfirmQuit { active_turns: 2 }
    );
    assert_eq!(
        decide_window_close_for_platform(0, true, false, true),
        CloseAction::HideToTray { active_turns: 0 }
    );

    let env = ChromiumDiscoveryEnv {
        override_path: Some(PathBuf::from("/custom/chrome")),
        home: Some(PathBuf::from("/Users/alice")),
        windows_roots: vec![PathBuf::from(r"C:\Program Files")],
        path_dirs: vec![PathBuf::from("relative/bin"), PathBuf::from("/usr/bin")],
    };
    let mac_c = chromium_binary_candidates(Os::MacOs, &env);
    assert_eq!(mac_c[0], PathBuf::from("/custom/chrome"));
    for b in [
        "Google Chrome.app/Contents/MacOS/Google Chrome",
        "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "Brave Browser.app/Contents/MacOS/Brave Browser",
        "Chromium.app/Contents/MacOS/Chromium",
        "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    ] {
        assert!(mac_c.contains(&PathBuf::from("/Applications").join(b)));
        assert!(mac_c.contains(&PathBuf::from("/Users/alice/Applications").join(b)));
    }
    let win_c = chromium_binary_candidates(Os::Windows, &env);
    assert_eq!(
        win_c[1],
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
    );
    let linux_c = chromium_binary_candidates(Os::Linux, &env);
    assert!(!linux_c.iter().any(|p| p.starts_with("relative")));
    assert!(linux_c.contains(&PathBuf::from("/usr/bin/chromium")));
}

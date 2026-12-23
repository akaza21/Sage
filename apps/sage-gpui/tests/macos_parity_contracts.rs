//! Black-box contract tests for PR-14 macOS GPUI platform parity.
//!
//! Contracts:
//! 1. macOS bindings use `cmd` without `ctrl`/`ctrl-f4`/`alt-d`; every Settings shortcut table row
//!    translates 1-to-1 to its exact macOS chord while Windows preserves labels unchanged.
//! 2. macOS titlebar geometry centers traffic lights vertically and clears their cluster with no
//!    duplicate custom controls; Windows/Linux preserve 0px inset and custom controls.
//! 3. macOS Chromium discovery covers `/Applications` and `~/Applications` across 5 bundles.

use std::path::PathBuf;

use gpui::{Action, KeyBinding, KeyContext, Keymap, Keystroke};
use sage_gpui::platform::{
    ChromiumDiscoveryEnv, TargetPlatform as Os, back_to_chat_tooltip, chromium_binary_candidates,
    format_shortcut_for, titlebar_chrome,
};
use sage_gpui::settings::{
    BROWSER_SHORTCUTS, EDITOR_SHORTCUTS, TERMINAL_SHORTCUTS, WORKBENCH_SHORTCUTS,
};
use sage_gpui::shell::{FindInChat, NavigateBack, NavigateForward, workbench_bindings_for};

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
    let (mac, win) = (
        workbench_bindings_for(Os::MacOs),
        workbench_bindings_for(Os::Windows),
    );
    assert_eq!(mac.len(), win.len());
    for (k, mask) in [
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
    ] {
        let (a, s) = (mask & 1 != 0, mask & 2 != 0);
        assert!(has(&mac, k, (true, false, a, s)) && has(&win, k, (false, true, a, s)));
    }
    assert!(
        has(&mac, "[", (true, false, false, false))
            && has(&mac, "]", (true, false, false, false))
            && has(&win, "left", (false, false, true, false))
            && has(&win, "f4", (false, true, false, false))
            && !has(&mac, "f4", (false, true, false, false))
            && mac
                .iter()
                .all(|b| b.keystrokes().iter().all(|ks| !ks.modifiers().control))
    );
    let expected_mac = "Cmd+1|Cmd+2|Cmd+3|Cmd+Shift+E|Cmd+B|Cmd+Alt+B|Cmd+N|Cmd+K|Cmd+I|Cmd+F|Cmd+P|Cmd+Shift+P / F1|Cmd+Alt+O|Cmd+` / Cmd+J|Cmd+Shift+D|Cmd+,|Cmd+Shift+L|Cmd+[|Cmd+]|Escape|Cmd+W|Cmd+\\|F6|Cmd+Enter|Cmd+Alt+Right|Cmd+Alt+Left|Cmd+Shift+PageDown|Cmd+Shift+PageUp|Arrows / Enter|Cmd+X / Cmd+V|F2 / Cmd+Backspace|Cmd+F|Cmd+Alt+F|F3 / Shift+F3|Cmd+Alt+Enter|Cmd+Shift+F|Cmd+G|Cmd+Shift+O|Cmd+S|Cmd+Shift+U|Alt+F5|Shift+Alt+F5|Escape|Cmd+Shift+`|Cmd+C|Cmd+V|Cmd+T|Cmd+W|Cmd+L / F6|Cmd+F|Cmd+Shift+.|Cmd+Shift+J / F12";
    let rows: Vec<&str> = WORKBENCH_SHORTCUTS
        .iter()
        .chain(EDITOR_SHORTCUTS)
        .chain(TERMINAL_SHORTCUTS)
        .chain(BROWSER_SHORTCUTS)
        .map(|&(k, _)| k)
        .collect();
    let expected: Vec<&str> = expected_mac.split('|').collect();
    assert_eq!(rows.len(), expected.len());
    for (wk, exp) in rows.into_iter().zip(expected) {
        assert_eq!(format_shortcut_for(Os::MacOs, wk), exp);
        assert_eq!(format_shortcut_for(Os::Windows, wk), wk);
    }
    assert_eq!(back_to_chat_tooltip("PR", Os::MacOs), "Back to PR (Cmd+[)");
    assert_eq!(
        back_to_chat_tooltip("PR", Os::Windows),
        "Back to PR (Alt+Left)"
    );

    gpui::actions!(test_input_clash, [FakeOutdent, FakeIndent, FakeSearch]);
    let mut keymap = Keymap::new(vec![
        KeyBinding::new("cmd-[", FakeOutdent, Some("Input")),
        KeyBinding::new("cmd-]", FakeIndent, Some("Input")),
        KeyBinding::new("cmd-f", FakeSearch, Some("Input")),
    ]);
    keymap.add_bindings(mac);
    let ctx = |names: &[&str]| -> Vec<KeyContext> {
        names
            .iter()
            .map(|n| KeyContext::parse(n).unwrap())
            .collect()
    };
    let top = |chord, stack: &[KeyContext]| {
        let ks = [Keystroke::parse(chord).unwrap()];
        keymap.bindings_for_input(&ks, stack).0[0].action().name()
    };
    let (composer, editor) = (
        ctx(&["Workbench", "Input"]),
        ctx(&["Workbench", "CodeEditor", "Input"]),
    );
    for (chord, stack, want) in [
        ("cmd-[", &composer, NavigateBack.name()),
        ("cmd-]", &composer, NavigateForward.name()),
        ("cmd-f", &composer, FindInChat.name()),
        ("cmd-[", &editor, FakeOutdent.name()),
        ("cmd-]", &editor, FakeIndent.name()),
        ("cmd-f", &editor, FakeSearch.name()),
    ] {
        assert_eq!(top(chord, stack), want);
    }
}

#[test]
fn macos_titlebar_geometry_and_chromium_bundles_contract() {
    let (mac, win, linux) = (
        titlebar_chrome(Os::MacOs),
        titlebar_chrome(Os::Windows),
        titlebar_chrome(Os::Linux),
    );
    assert_eq!(mac.height_px, win.height_px);
    assert_eq!(win.height_px, linux.height_px);
    let (tx, ty) = mac
        .traffic_light_position
        .expect("macOS must position traffic lights");
    assert!(tx > 0.0 && mac.left_inset_px >= tx + 52.0 && mac.left_inset_px <= 80.0);
    assert!(((ty + 8.0) - mac.height_px / 2.0).abs() <= 1.0);
    assert!(!mac.show_custom_window_controls);
    for other in [win, linux] {
        assert!(
            other.traffic_light_position.is_none()
                && other.left_inset_px == 0.0
                && other.show_custom_window_controls
        );
    }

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

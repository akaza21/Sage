use gpui::{Action, KeyBinding, KeyContext, Keymap, Keystroke};
use sage_gpui_core::platform::TargetPlatform as Os;
use sage_gpui_shell::shell::{FindInChat, NavigateBack, NavigateForward, command_bindings_for};

type Mods = (bool, bool, bool, bool);

fn has(bs: &[gpui::KeyBinding], k: &str, mods: Mods) -> bool {
    bs.iter().any(|b| {
        b.keystrokes().iter().any(|ks| {
            let m = ks.modifiers();
            ks.key() == k && (m.platform, m.control, m.alt, m.shift) == mods
        })
    })
}

fn has_action(bs: &[gpui::KeyBinding], action: &str, k: &str, mods: Mods) -> bool {
    bs.iter().any(|b| {
        b.action().name() == action
            && b.keystrokes().len() == 1
            && b.keystrokes().iter().any(|ks| {
                let m = ks.modifiers();
                ks.key() == k && (m.platform, m.control, m.alt, m.shift) == mods
            })
    })
}

#[gpui::test]
fn macos_and_windows_use_their_own_keys_and_text_boxes_keep_theirs(cx: &mut gpui::TestAppContext) {
    let (mac, win) = cx.update(|cx| {
        (
            command_bindings_for(Os::MacOs, cx),
            command_bindings_for(Os::Windows, cx),
        )
    });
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
        assert!(has(&mac, k, (true, false, a, s)), "macOS {k}");
        assert!(has(&win, k, (false, true, a, s)), "Windows {k}");
    }
    assert!(
        has(&mac, "[", (true, false, false, false))
            && has(&mac, "]", (true, false, false, false))
            && has(&win, "left", (false, false, true, false))
            && has(&win, "f4", (false, true, false, false))
            && !has(&mac, "f4", (false, true, false, false))
    );
    const MAC_CTRL_ALLOWED: [(&str, &str, Mods); 4] = [
        (
            "sage_workbench::CycleMruNext",
            "tab",
            (false, true, false, false),
        ),
        (
            "sage_workbench::CycleMruPrevious",
            "tab",
            (false, true, false, true),
        ),
        (
            "sage_workbench::ScrollLineUp",
            "up",
            (false, true, false, false),
        ),
        (
            "sage_workbench::ScrollLineDown",
            "down",
            (false, true, false, false),
        ),
    ];
    for b in &mac {
        if b.keystrokes().iter().any(|ks| ks.modifiers().control) {
            let allowed = b.keystrokes().len() == 1
                && MAC_CTRL_ALLOWED.iter().any(|&(action, key, mods)| {
                    let ks = &b.keystrokes()[0];
                    let m = ks.modifiers();
                    b.action().name() == action
                        && ks.key() == key
                        && (m.platform, m.control, m.alt, m.shift) == mods
                });
            assert!(
                allowed,
                "unexpected macOS control binding: {} ({:?})",
                b.action().name(),
                b.keystrokes()
            );
        }
    }
    for &(action, key, mods) in &MAC_CTRL_ALLOWED {
        assert!(has_action(&mac, action, key, mods), "macOS {action}");
        assert!(has_action(&win, action, key, mods), "Windows {action}");
    }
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
        ("cmd-f", &editor, "sage_code_editor::FindInFile"),
    ] {
        assert_eq!(top(chord, stack), want, "{chord}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_dead_wayland_display_gives_way_to_x11_and_no_display_is_named() {
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::net::{SocketAddr, UnixListener};

    let number = 20_000 + std::process::id() % 10_000;
    let environment = gpui::GraphicalEnvironment {
        wayland_display: Some("wayland-9".into()),
        x11_display: Some(format!(":{number}.0").into()),
        xdg_runtime_dir: Some("/nonexistent".into()),
        ..Default::default()
    };
    let problem = sage_gpui::linux_display::reachable(environment.clone()).unwrap_err();
    assert!(problem.contains("wayland-9") && problem.contains(&number.to_string()));

    let address = SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}")).unwrap();
    let _server = UnixListener::bind_addr(&address).unwrap();
    let found = sage_gpui::linux_display::reachable(environment).unwrap();
    assert_eq!(found.guess_compositor(), "X11");
}

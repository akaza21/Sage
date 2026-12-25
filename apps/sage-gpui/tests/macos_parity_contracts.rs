use gpui::{Action, KeyBinding, KeyContext, Keymap, Keystroke};
use sage_gpui::platform::TargetPlatform as Os;
use sage_gpui::shell::{FindInChat, NavigateBack, NavigateForward, command_bindings_for};

fn has(bs: &[gpui::KeyBinding], k: &str, mods: (bool, bool, bool, bool)) -> bool {
    bs.iter().any(|b| {
        b.keystrokes().iter().any(|ks| {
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
            && mac
                .iter()
                .all(|b| b.keystrokes().iter().all(|ks| !ks.modifiers().control))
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
        ("cmd-f", &editor, "sage_code_editor::FindInFile"),
    ] {
        assert_eq!(top(chord, stack), want, "{chord}");
    }
}

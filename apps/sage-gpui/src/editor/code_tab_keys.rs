//! Keyboard commands of an open file in the Editor.

use gpui::{App, Global, KeyBinding, actions};

use super::diff_tab::{NextChange, PreviousChange};

pub(super) const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";

actions!(
    sage_code_editor,
    [FindInFile, GoToLine, SaveFile, CloseFindBar]
);

struct CodeEditorKeybindingsRegistered;

impl Global for CodeEditorKeybindingsRegistered {}

pub(super) fn ensure_code_editor_keybindings(cx: &mut App) {
    if cx.has_global::<CodeEditorKeybindingsRegistered>() {
        return;
    }
    cx.set_global(CodeEditorKeybindingsRegistered);
    let ctx = Some(CODE_EDITOR_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(
            crate::shell::platform_chord("cmd-f", "ctrl-f"),
            FindInFile,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-g", "ctrl-g"),
            GoToLine,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-s", "ctrl-s"),
            SaveFile,
            ctx,
        ),
        KeyBinding::new("escape", CloseFindBar, ctx),
        KeyBinding::new("alt-f5", NextChange, ctx),
        KeyBinding::new("shift-alt-f5", PreviousChange, ctx),
    ]);
}

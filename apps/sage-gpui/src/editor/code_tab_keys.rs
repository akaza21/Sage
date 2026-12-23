//! Keyboard commands of an open file in the Editor.

use gpui::{App, Global, KeyBinding, actions};

use super::diff_tab::{NextChange, PreviousChange};
use super::rail_search::SEARCH_KEY_CONTEXT;
use crate::shell::WORKBENCH_NON_TERMINAL_CONTEXT;

pub(super) const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";

actions!(
    sage_code_editor,
    [
        FindInFile,
        ReplaceInFile,
        FindNext,
        FindPrevious,
        ReplaceAllInFile,
        GoToLine,
        GoToSymbol,
        SaveFile,
        CloseFindBar
    ]
);

struct CodeEditorKeybindingsRegistered;

impl Global for CodeEditorKeybindingsRegistered {}

pub(super) fn ensure_code_editor_keybindings(cx: &mut App) {
    if cx.has_global::<CodeEditorKeybindingsRegistered>() {
        return;
    }
    cx.set_global(CodeEditorKeybindingsRegistered);
    let ctx = Some(CODE_EDITOR_KEY_CONTEXT);
    let find = crate::shell::platform_chord("cmd-f", "ctrl-f");
    let replace_all = crate::shell::platform_chord("cmd-alt-enter", "ctrl-alt-enter");
    cx.bind_keys([
        KeyBinding::new(find, FindInFile, ctx),
        KeyBinding::new(find, FindInFile, Some("CodeEditor > Input")),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-alt-f", "ctrl-h"),
            ReplaceInFile,
            ctx,
        ),
        KeyBinding::new("f3", FindNext, ctx),
        KeyBinding::new("shift-f3", FindPrevious, ctx),
        KeyBinding::new(replace_all, ReplaceAllInFile, ctx),
        KeyBinding::new(replace_all, ReplaceAllInFile, Some(SEARCH_KEY_CONTEXT)),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-g", "ctrl-g"),
            GoToLine,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-shift-o", "ctrl-shift-o"),
            GoToSymbol,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-s", "ctrl-s"),
            SaveFile,
            Some(WORKBENCH_NON_TERMINAL_CONTEXT),
        ),
        KeyBinding::new("escape", CloseFindBar, ctx),
        KeyBinding::new("alt-f5", NextChange, ctx),
        KeyBinding::new("shift-alt-f5", PreviousChange, ctx),
    ]);
}

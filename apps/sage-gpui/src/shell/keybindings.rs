//! The key bindings of every command, and how a command's keys are written.

use gpui::{Action, App, KeyBinding, KeybindingKeystroke, Keystroke, SharedString, actions};
use gpui_component::kbd::Kbd;

use super::shortcuts::{bind_commands_again, command_bindings_for};
use sage_domain::chat::WorkbenchWindowMode;

use crate::editor::{CODE_EDITOR_KEY_CONTEXT, CloseFindBar};
use crate::platform::TargetPlatform;

pub(super) const WORKBENCH_KEY_CONTEXT: &str = "Workbench";

pub(super) const fn key_context_of(level: WorkbenchWindowMode) -> &'static str {
    match level {
        WorkbenchWindowMode::Editor => "Workbench EditorLevel",
        _ => WORKBENCH_KEY_CONTEXT,
    }
}

actions!(
    sage_workbench,
    [
        DismissOverlay,
        ToggleSidebar,
        ToggleRightPane,
        ToggleWindowMode,
        SwitchToSurface,
        SwitchToAgentMode,
        SwitchToEditorMode,
        NewChat,
        FindInChat,
        OpenQuickOpen,
        OpenCommandPalette,
        OpenChatSearch,
        OpenInbox,
        OpenMenuBar,
        MarkAllDone,
        ToggleDictation,
        ToggleOverview,
        ToggleTerminal,
        OpenSettings,
        ToggleTheme,
        NavigateBack,
        NavigateForward,
        NextTab,
        PreviousTab,
        CycleMruNext,
        CycleMruPrevious,
        ScrollLineUp,
        ScrollLineDown,
        CloseEditorTab,
        QuitApp,
        OpenProjectFolder,
        RediscoverHarnesses,
        ShowMessages,
        SearchAllText,
        SearchInFiles,
        ShowQuickAccess,
        ShowWelcome,
        CloneRepository,
    ]
);

/// Registers Escape and the shortcuts of all commands.
pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissOverlay, Some(WORKBENCH_KEY_CONTEXT)),
        KeyBinding::new("escape", CloseFindBar, Some(CODE_EDITOR_KEY_CONTEXT)),
        #[cfg(target_os = "macos")]
        KeyBinding::new(
            "ctrl-tab",
            CycleMruNext,
            Some("Workbench && EditorLevel && !BrowserPage && !Terminal"),
        ),
        #[cfg(target_os = "macos")]
        KeyBinding::new(
            "ctrl-shift-tab",
            CycleMruPrevious,
            Some("Workbench && EditorLevel && !BrowserPage && !Terminal"),
        ),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-up", ScrollLineUp, Some(CODE_EDITOR_KEY_CONTEXT)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-down", ScrollLineDown, Some(CODE_EDITOR_KEY_CONTEXT)),
    ]);
    let commands = command_bindings_for(TargetPlatform::CURRENT, cx);
    cx.bind_keys(commands);
    cx.on_keyboard_layout_change(bind_commands_again).detach();
}

pub(crate) fn all_keys_of(action: &dyn Action, cx: &App) -> Vec<String> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let mut all: Vec<String> = Vec::new();
    for keys in keymap.bindings_for_action(action).filter_map(binding_text) {
        if !all.contains(&keys) {
            all.push(keys);
        }
    }
    all
}

pub(crate) fn keys_of(action: &dyn Action, cx: &App) -> String {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let shown = keymap.bindings_for_action(action).next_back();
    shown.and_then(binding_text).unwrap_or_default()
}

pub(crate) fn with_keys(label: &str, action: &dyn Action, cx: &App) -> SharedString {
    match keys_of(action, cx) {
        keys if keys.is_empty() => label.to_owned().into(),
        keys => format!("{label} ({keys})").into(),
    }
}

pub(super) fn binding_text(binding: &KeyBinding) -> Option<String> {
    binding.keystrokes().first().map(keys_text)
}

pub(crate) fn keys_text(keys: &KeybindingKeystroke) -> String {
    Kbd::format(&Keystroke {
        modifiers: *keys.modifiers(),
        key: keys.key().into(),
        key_char: None,
    })
}

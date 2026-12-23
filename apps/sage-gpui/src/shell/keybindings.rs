//! The key bindings of every command, and how a command's keys are written.

use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, SharedString, actions};
use gpui_component::kbd::Kbd;

use super::command_list::all_commands;
use crate::editor::{CODE_EDITOR_KEY_CONTEXT, CloseFindBar};
use crate::platform::TargetPlatform;

pub(super) const WORKBENCH_KEY_CONTEXT: &str = "Workbench";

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
        ToggleOverview,
        ToggleTerminal,
        OpenSettings,
        ToggleTheme,
        NavigateBack,
        NavigateForward,
        CloseEditorTab,
        QuitApp,
        OpenProjectFolder,
        RediscoverHarnesses,
        ShowMessages,
        SearchAllText,
        SearchInFiles,
        ShowQuickAccess,
    ]
);

/// Builds the bindings of all commands for `platform`.
pub fn command_bindings_for(platform: TargetPlatform, cx: &App) -> Vec<KeyBinding> {
    let commands = all_commands().flat_map(|command| {
        let keys = command.keys.iter();
        keys.filter_map(|keys| Some((command.action, keys.on(platform)?, keys.place)))
    });
    commands
        .filter_map(|(action, keys, place)| {
            let place = Rc::new(KeyBindingContextPredicate::parse(place).ok()?);
            KeyBinding::load(keys, action.boxed_clone(), Some(place), false, None, cx).ok()
        })
        .collect()
}

/// Registers the shortcuts of all commands, and Escape.
pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissOverlay, Some(WORKBENCH_KEY_CONTEXT)),
        KeyBinding::new("escape", CloseFindBar, Some(CODE_EDITOR_KEY_CONTEXT)),
    ]);
    let commands = command_bindings_for(TargetPlatform::CURRENT, cx);
    cx.bind_keys(commands);
}

pub(crate) fn all_keys_of(action: &dyn Action, cx: &App) -> Vec<String> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let mut all: Vec<String> = Vec::new();
    for keys in keymap.bindings_for_action(action).map(keys_text) {
        if !all.contains(&keys) {
            all.push(keys);
        }
    }
    all
}

/// The keys to show beside `action`. Empty when it has none.
pub(crate) fn keys_of(action: &dyn Action, cx: &App) -> String {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let shown = keymap.bindings_for_action(action).next_back();
    shown.map_or_else(String::new, keys_text)
}

/// `label` with the keys of `action`, such as `Back (Alt+Left)`.
pub(crate) fn with_keys(label: &str, action: &dyn Action, cx: &App) -> SharedString {
    match keys_of(action, cx) {
        keys if keys.is_empty() => label.to_owned().into(),
        keys => format!("{label} ({keys})").into(),
    }
}

pub(super) fn keys_text(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .first()
        .map_or_else(String::new, |key| {
            Kbd::format(&Keystroke {
                modifiers: *key.modifiers(),
                key: key.key().into(),
                key_char: None,
            })
        })
}

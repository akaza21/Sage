//! Top-level workbench actions and `"Workbench"`-scoped keybindings.

use gpui::{App, KeyBinding, actions};

use crate::browser::keys::{
    BROWSER_TAB_KEY_CONTEXT, BrowserCloseTab, BrowserFocusAddressBar, BrowserNewTab,
};

pub(super) const WORKBENCH_KEY_CONTEXT: &str = "Workbench";
const WORKBENCH_NON_INPUT_CONTEXT: &str = "Workbench && !Input && !Terminal && !CodeEditor";

actions!(
    sage_workbench,
    [
        DismissOverlay,
        ToggleSidebar,
        ToggleRightPane,
        ToggleWindowMode,
        SwitchToAgentMode,
        SwitchToEditorMode,
        NewChat,
        FindInChat,
        OpenQuickOpen,
        OpenCommandPalette,
        OpenChatSearch,
        ToggleOverview,
        ToggleTerminal,
        OpenSettings,
        ToggleTheme,
        NavigateBack,
        NavigateForward,
        QuitApp,
    ]
);

/// Picks the macOS (`cmd-`) or Windows/Linux (`ctrl-`) static keystroke literal
/// (`gpui::KeyBinding::new` parses without an OS argument, so `"secondary-"` is rejected).
pub(crate) const fn platform_chord(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// Registers all top-level workbench shortcuts scoped to the `"Workbench"` key context.
pub fn register_keybindings(cx: &mut App) {
    let ctx = Some(WORKBENCH_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", DismissOverlay, ctx),
        KeyBinding::new("[", ToggleSidebar, Some(WORKBENCH_NON_INPUT_CONTEXT)),
        KeyBinding::new("]", ToggleRightPane, Some(WORKBENCH_NON_INPUT_CONTEXT)),
        KeyBinding::new(platform_chord("cmd-b", "ctrl-b"), ToggleSidebar, ctx),
        KeyBinding::new(
            platform_chord("cmd-shift-e", "ctrl-shift-e"),
            ToggleWindowMode,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-1", "ctrl-1"), SwitchToAgentMode, ctx),
        KeyBinding::new(platform_chord("cmd-2", "ctrl-2"), SwitchToEditorMode, ctx),
        KeyBinding::new(platform_chord("cmd-n", "ctrl-n"), NewChat, ctx),
        KeyBinding::new(platform_chord("cmd-f", "ctrl-f"), FindInChat, ctx),
        KeyBinding::new(platform_chord("cmd-p", "ctrl-p"), OpenQuickOpen, ctx),
        KeyBinding::new(
            platform_chord("cmd-shift-p", "ctrl-shift-p"),
            OpenCommandPalette,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-k", "ctrl-k"), OpenChatSearch, ctx),
        KeyBinding::new(
            platform_chord("cmd-alt-o", "ctrl-alt-o"),
            ToggleOverview,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-`", "ctrl-`"), ToggleTerminal, ctx),
        KeyBinding::new(platform_chord("cmd-j", "ctrl-j"), ToggleTerminal, ctx),
        KeyBinding::new(platform_chord("cmd-,", "ctrl-,"), OpenSettings, ctx),
        KeyBinding::new(
            platform_chord("cmd-shift-l", "ctrl-shift-l"),
            ToggleTheme,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-[", "alt-left"), NavigateBack, ctx),
        KeyBinding::new(platform_chord("cmd-]", "alt-right"), NavigateForward, ctx),
        KeyBinding::new(
            platform_chord("cmd-t", "ctrl-t"),
            BrowserNewTab,
            Some(BROWSER_TAB_KEY_CONTEXT),
        ),
        KeyBinding::new(
            platform_chord("cmd-w", "ctrl-w"),
            BrowserCloseTab,
            Some(BROWSER_TAB_KEY_CONTEXT),
        ),
        KeyBinding::new(
            platform_chord("cmd-l", "ctrl-l"),
            BrowserFocusAddressBar,
            Some(BROWSER_TAB_KEY_CONTEXT),
        ),
        KeyBinding::new("f6", BrowserFocusAddressBar, Some(BROWSER_TAB_KEY_CONTEXT)),
        KeyBinding::new(platform_chord("cmd-q", "ctrl-q"), QuitApp, ctx),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-f4", BrowserCloseTab, Some(BROWSER_TAB_KEY_CONTEXT)),
        KeyBinding::new(
            "alt-d",
            BrowserFocusAddressBar,
            Some(BROWSER_TAB_KEY_CONTEXT),
        ),
    ]);
}

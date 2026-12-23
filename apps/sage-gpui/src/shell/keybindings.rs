//! Top-level workbench actions and `"Workbench"`-scoped keybindings.

use gpui::{App, KeyBinding, actions};

use crate::browser::keys::{
    BROWSER_TAB_KEY_CONTEXT, BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar,
    BrowserNewTab, BrowserToggleCommentMode, BrowserToggleConsole,
};

use crate::editor::diff_tab::{DIFF_EDITOR_KEY_CONTEXT, NextChange, PreviousChange};

pub(super) const WORKBENCH_KEY_CONTEXT: &str = "Workbench";
const WORKBENCH_NON_INPUT_CONTEXT: &str =
    "Workbench && !Input && !Terminal && !CodeEditor && !BrowserPage";
pub(crate) const WORKBENCH_NON_TERMINAL_CONTEXT: &str = "Workbench && !BrowserPage && !Terminal";
const WORKBENCH_NON_BROWSER_PAGE_CONTEXT: &str = "Workbench && !BrowserPage";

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

use crate::editor::{
    CutFile, DeleteEntry, FindInFile, OpenToTheSide, PasteFile, RenameFile, RunSideCommand,
};
use crate::platform::{TargetPlatform, choose};
use crate::state::SideCommand;
use crate::terminal::{OutputCommand, TerminalCommand};

/// Picks the macOS (`cmd-`) or Windows/Linux (`ctrl-`) static keystroke literal
/// (`gpui::KeyBinding::new` parses without an OS argument, so `"secondary-"` is rejected).
pub(crate) const fn platform_chord(mac: &'static str, other: &'static str) -> &'static str {
    choose(TargetPlatform::CURRENT, mac, other)
}

/// Builds all top-level workbench and browser `KeyBinding`s for `platform`.
pub fn workbench_bindings_for(platform: TargetPlatform) -> Vec<KeyBinding> {
    let (ctx, np, br) = (
        Some(WORKBENCH_KEY_CONTEXT),
        Some(WORKBENCH_NON_BROWSER_PAGE_CONTEXT),
        Some(BROWSER_TAB_KEY_CONTEXT),
    );
    let diff = Some(DIFF_EDITOR_KEY_CONTEXT);
    let c = |mac, other| choose(platform, mac, other);
    let mut bindings = vec![
        KeyBinding::new("escape", DismissOverlay, ctx),
        KeyBinding::new("[", ToggleSidebar, Some(WORKBENCH_NON_INPUT_CONTEXT)),
        KeyBinding::new("]", ToggleRightPane, Some(WORKBENCH_NON_INPUT_CONTEXT)),
        KeyBinding::new(c("cmd-b", "ctrl-b"), ToggleSidebar, np),
        KeyBinding::new(c("cmd-alt-b", "ctrl-alt-b"), ToggleRightPane, np),
        KeyBinding::new(c("cmd-shift-e", "ctrl-shift-e"), ToggleWindowMode, ctx),
        KeyBinding::new(c("cmd-1", "ctrl-1"), SwitchToSurface, np),
        KeyBinding::new(c("cmd-2", "ctrl-2"), SwitchToAgentMode, np),
        KeyBinding::new(c("cmd-3", "ctrl-3"), SwitchToEditorMode, np),
        KeyBinding::new(c("cmd-n", "ctrl-n"), NewChat, np),
        KeyBinding::new(c("cmd-f", "ctrl-f"), FindInChat, np),
        KeyBinding::new(c("cmd-p", "ctrl-p"), OpenQuickOpen, np),
        KeyBinding::new(c("cmd-shift-f", "ctrl-shift-f"), SearchInFiles, ctx),
        KeyBinding::new("f1", OpenCommandPalette, ctx),
        KeyBinding::new(c("cmd-shift-p", "ctrl-shift-p"), OpenCommandPalette, ctx),
        KeyBinding::new(c("cmd-k", "ctrl-k"), OpenChatSearch, np),
        KeyBinding::new(
            c("cmd-i", "ctrl-i"),
            OpenInbox,
            Some(WORKBENCH_NON_TERMINAL_CONTEXT),
        ),
        KeyBinding::new(
            c("cmd-shift-d", "ctrl-shift-d"),
            MarkAllDone,
            Some(WORKBENCH_NON_INPUT_CONTEXT),
        ),
        KeyBinding::new("f10", OpenMenuBar, Some(WORKBENCH_NON_TERMINAL_CONTEXT)),
        KeyBinding::new(c("cmd-alt-o", "ctrl-alt-o"), ToggleOverview, ctx),
        KeyBinding::new(c("cmd-`", "ctrl-`"), ToggleTerminal, ctx),
        KeyBinding::new(c("cmd-j", "ctrl-j"), ToggleTerminal, ctx),
        KeyBinding::new(c("cmd-shift-u", "ctrl-shift-u"), OutputCommand::Toggle, ctx),
        KeyBinding::new(c("cmd-~", "ctrl-~"), TerminalCommand::New, ctx),
        KeyBinding::new(c("cmd-shift-`", "ctrl-shift-`"), TerminalCommand::New, ctx),
        KeyBinding::new(c("cmd-,", "ctrl-,"), OpenSettings, ctx),
        KeyBinding::new(c("cmd-shift-l", "ctrl-shift-l"), ToggleTheme, ctx),
        KeyBinding::new(c("cmd-[", "alt-left"), NavigateBack, ctx),
        KeyBinding::new(c("cmd-]", "alt-right"), NavigateForward, ctx),
        KeyBinding::new(c("cmd-t", "ctrl-t"), BrowserNewTab, br),
        KeyBinding::new(c("cmd-w", "ctrl-w"), BrowserCloseTab, br),
        KeyBinding::new(c("cmd-l", "ctrl-l"), BrowserFocusAddressBar, br),
        KeyBinding::new(c("cmd-f", "ctrl-f"), BrowserFindInPage, br),
        KeyBinding::new("f6", BrowserFocusAddressBar, br),
        KeyBinding::new(
            c("cmd-shift-.", "ctrl-shift-."),
            BrowserToggleCommentMode,
            br,
        ),
        KeyBinding::new(c("cmd-shift-j", "ctrl-shift-j"), BrowserToggleConsole, br),
        KeyBinding::new("f12", BrowserToggleConsole, br),
        // W56-P2-5: scope Ctrl+W away from Terminal so Ctrl+W keeps sending \x17 to PTYs.
        KeyBinding::new(
            c("cmd-w", "ctrl-w"),
            CloseEditorTab,
            Some("Workbench && !Terminal"),
        ),
        KeyBinding::new(
            c("cmd-enter", "ctrl-enter"),
            OpenToTheSide,
            Some("FileTree"),
        ),
        KeyBinding::new(c("cmd-x", "ctrl-x"), CutFile, Some("FileTree")),
        KeyBinding::new(c("cmd-v", "ctrl-v"), PasteFile, Some("FileTree")),
        KeyBinding::new("f2", RenameFile, Some("FileTree")),
        KeyBinding::new(c("cmd-backspace", "delete"), DeleteEntry, Some("FileTree")),
        KeyBinding::new(c("cmd-f", "ctrl-f"), FindInFile, Some("FileTree")),
        KeyBinding::new(c("cmd-q", "ctrl-q"), QuitApp, ctx),
        KeyBinding::new("alt-f5", NextChange, diff),
        KeyBinding::new("shift-alt-f5", PreviousChange, diff),
    ];
    let side_keys = [
        (c("cmd-\\", "ctrl-\\"), SideCommand::SplitRight),
        (
            c("cmd-alt-right", "ctrl-alt-right"),
            SideCommand::MoveTabRight,
        ),
        (c("cmd-alt-left", "ctrl-alt-left"), SideCommand::MoveTabLeft),
        (
            c("cmd-shift-pagedown", "ctrl-shift-pagedown"),
            SideCommand::MoveTabForward,
        ),
        (
            c("cmd-shift-pageup", "ctrl-shift-pageup"),
            SideCommand::MoveTabBack,
        ),
        ("f6", SideCommand::FocusOther),
    ];
    bindings.extend(side_keys.map(|(keys, command)| {
        KeyBinding::new(
            keys,
            RunSideCommand(command),
            Some(WORKBENCH_NON_TERMINAL_CONTEXT),
        )
    }));
    if platform.is_macos() {
        // Override gpui-base's macOS `Input` bindings (Outdent/Indent/Search) at `Input` depth
        // so Cmd+[/] navigate from focused non-editor inputs and Cmd+F opens Find in Chat from
        // the composer without shadowing CodeEditor (or BrowserPage for Cmd+F).
        let nav_in_input = Some("Workbench > (Input && !CodeEditor)");
        let find_in_input = Some("Workbench > (Input && !BrowserPage && !CodeEditor)");
        bindings.push(KeyBinding::new("cmd-[", NavigateBack, nav_in_input));
        bindings.push(KeyBinding::new("cmd-]", NavigateForward, nav_in_input));
        bindings.push(KeyBinding::new("cmd-f", FindInChat, find_in_input));
    } else {
        let close_tab = KeyBinding::new(
            "ctrl-f4",
            CloseEditorTab,
            Some(WORKBENCH_NON_TERMINAL_CONTEXT),
        );
        bindings.insert(0, close_tab);
        bindings.push(KeyBinding::new("ctrl-f4", BrowserCloseTab, br));
        bindings.push(KeyBinding::new("alt-d", BrowserFocusAddressBar, br));
    }
    bindings
}

/// Registers all top-level workbench shortcuts scoped to the `"Workbench"` key context.
pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys(workbench_bindings_for(TargetPlatform::CURRENT));
}

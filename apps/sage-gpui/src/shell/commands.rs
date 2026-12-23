use gpui::{Action, App, Context, FocusHandle, Keystroke, Window};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_component::kbd::Kbd;
use sage_domain::chat::WorkbenchWindowMode::{self, Agent, Editor, Surface};

use super::WorkbenchView;
use super::keybindings::*;
use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
    BrowserToggleCommentMode, BrowserToggleConsole,
};
use crate::editor::{
    FindInFile, FindNext, FindPrevious, GoToLine, GoToSymbol, ReplaceAllInFile, ReplaceInFile,
    SaveFile,
};

const EVERYWHERE: &[WorkbenchWindowMode] = &[Surface, Agent, Editor];

pub(super) struct Command {
    pub(super) label: &'static str,
    pub(super) action: &'static (dyn Action + Sync),
    levels: &'static [WorkbenchWindowMode],
}

const fn command(
    label: &'static str,
    action: &'static (dyn Action + Sync),
    levels: &'static [WorkbenchWindowMode],
) -> Command {
    Command {
        label,
        action,
        levels,
    }
}

const COMMANDS: &[Command] = &[
    command("Browser: Close Tab", &BrowserCloseTab, EVERYWHERE),
    command("Browser: Find in Page", &BrowserFindInPage, EVERYWHERE),
    command(
        "Browser: Focus Address Bar",
        &BrowserFocusAddressBar,
        EVERYWHERE,
    ),
    command("Browser: New Tab", &BrowserNewTab, EVERYWHERE),
    command(
        "Browser: Toggle Comments",
        &BrowserToggleCommentMode,
        EVERYWHERE,
    ),
    command("Browser: Toggle Console", &BrowserToggleConsole, EVERYWHERE),
    command("Chat: Find in Chat", &FindInChat, &[Agent]),
    command("Chat: New Chat", &NewChat, &[Surface, Agent]),
    command("Chat: Search Chats", &OpenChatSearch, &[Surface, Agent]),
    command("Chat: Toggle Overview", &ToggleOverview, &[Agent]),
    command("Copy", &Copy, EVERYWHERE),
    command("Cut", &Cut, EVERYWHERE),
    command("File: Open Folder…", &OpenProjectFolder, EVERYWHERE),
    command("File: Save", &SaveFile, EVERYWHERE),
    command("Find", &FindInFile, EVERYWHERE),
    command("Find Next", &FindNext, EVERYWHERE),
    command("Find Previous", &FindPrevious, EVERYWHERE),
    command("Go Back", &NavigateBack, EVERYWHERE),
    command("Go Forward", &NavigateForward, EVERYWHERE),
    command("Go to File…", &OpenQuickOpen, EVERYWHERE),
    command("Go to Line/Column…", &GoToLine, EVERYWHERE),
    command("Go to Symbol in Editor…", &GoToSymbol, EVERYWHERE),
    command(
        "Help: Show Quick Access Options",
        &ShowQuickAccess,
        EVERYWHERE,
    ),
    command("Paste", &Paste, EVERYWHERE),
    command("Preferences: Open Settings", &OpenSettings, EVERYWHERE),
    command("Redo", &Redo, EVERYWHERE),
    command("Replace", &ReplaceInFile, EVERYWHERE),
    command("Replace All", &ReplaceAllInFile, EVERYWHERE),
    command("Sage: Mark All Threads Done", &MarkAllDone, &[Surface]),
    command("Sage: Quit", &QuitApp, EVERYWHERE),
    command(
        "Sage: Rediscover Harnesses",
        &RediscoverHarnesses,
        EVERYWHERE,
    ),
    command("Sage: Show What Needs You", &OpenInbox, EVERYWHERE),
    command("Search: Quick Search", &SearchAllText, EVERYWHERE),
    command("Select All", &SelectAll, EVERYWHERE),
    command("Undo", &Undo, EVERYWHERE),
    command("View: Close Editor", &CloseEditorTab, &[Editor]),
    command(
        "View: Switch to Agent",
        &SwitchToAgentMode,
        &[Surface, Editor],
    ),
    command(
        "View: Switch to Editor",
        &SwitchToEditorMode,
        &[Surface, Agent],
    ),
    command(
        "View: Switch to Surface",
        &SwitchToSurface,
        &[Agent, Editor],
    ),
    command("View: Toggle Dark/Light Theme", &ToggleTheme, EVERYWHERE),
    command(
        "View: Toggle Primary Side Bar Visibility",
        &ToggleSidebar,
        EVERYWHERE,
    ),
    command("View: Toggle Right Pane", &ToggleRightPane, &[Agent]),
    command("View: Toggle Terminal", &ToggleTerminal, EVERYWHERE),
];

pub(super) fn commands_for(
    level: WorkbenchWindowMode,
    target: &FocusHandle,
    window: &Window,
) -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().filter(move |command| {
        command.levels.contains(&level) && window.is_action_available_in(command.action, target)
    })
}

pub(super) fn shortcut(
    action: &dyn Action,
    target: &FocusHandle,
    window: &Window,
    cx: &App,
) -> String {
    if !window.is_action_available_in(action, target) {
        return String::new();
    }
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    window
        .highest_precedence_binding_for_action_in(action, target)
        .or_else(|| keymap.bindings_for_action(action).last().cloned())
        .and_then(|binding| {
            let key = binding.keystrokes().first()?;
            Some(Kbd::format(&Keystroke {
                modifiers: *key.modifiers(),
                key: key.key().into(),
                key_char: None,
            }))
        })
        .unwrap_or_default()
}

impl WorkbenchView {
    pub(super) fn on_rediscover_harnesses(
        &mut self,
        _: &RediscoverHarnesses,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
        });
    }
}

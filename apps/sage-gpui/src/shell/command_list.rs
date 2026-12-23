use gpui::Action;
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use sage_domain::chat::WorkbenchWindowMode::{self, Agent, Editor, Surface};

use super::keybindings::*;
use crate::browser::keys::{
    BROWSER_TAB_KEY_CONTEXT as BROWSER, BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar,
    BrowserNewTab, BrowserToggleCommentMode, BrowserToggleConsole,
};
use crate::editor::diff_tab::{DIFF_EDITOR_KEY_CONTEXT as DIFF, NextChange, PreviousChange};
use crate::editor::{
    CODE_EDITOR_KEY_CONTEXT as CODE, CutFile, DeleteEntry, FindInFile, FindNext, FindPrevious,
    GoToLine, GoToSymbol, OpenToTheSide, PasteFile, RenameFile, ReplaceAllInFile, ReplaceInFile,
    RunSideCommand, SEARCH_KEY_CONTEXT as SEARCH_PANEL, SaveFile,
};
use crate::platform::{TargetPlatform, choose};
use crate::state::SideCommand;
use crate::terminal::{OutputCommand, TerminalCommand};

const EVERYWHERE: &[WorkbenchWindowMode] = &[Surface, Agent, Editor];
const NOT_IN_PALETTE: &[WorkbenchWindowMode] = &[];

const ANYWHERE: &str = WORKBENCH_KEY_CONTEXT;
const OUTSIDE_PAGE: &str = "Workbench && !BrowserPage";
const OUTSIDE_TERMINAL: &str = "Workbench && !BrowserPage && !Terminal";
const OUTSIDE_FIELDS: &str = "Workbench && !Input && !Terminal && !CodeEditor && !BrowserPage";
const OTHER_FIELDS: &str = "Workbench > (Input && !CodeEditor)";
const FILES: &str = "FileTree";

pub(crate) struct Command {
    pub(crate) label: &'static str,
    pub(crate) action: &'static (dyn Action + Sync),
    pub(super) levels: &'static [WorkbenchWindowMode],
    pub(super) keys: &'static [Keys],
}

pub(super) struct Keys {
    mac: &'static str,
    other: &'static str,
    pub(super) place: &'static str,
}

impl Keys {
    pub(super) fn on(&self, platform: TargetPlatform) -> Option<&'static str> {
        Some(choose(platform, self.mac, self.other)).filter(|keys| !keys.is_empty())
    }
}

const fn keys(mac: &'static str, other: &'static str, place: &'static str) -> Keys {
    Keys { mac, other, place }
}

const fn both(on_all: &'static str, place: &'static str) -> Keys {
    keys(on_all, on_all, place)
}

const fn mac(on_mac: &'static str, place: &'static str) -> Keys {
    keys(on_mac, "", place)
}

const fn other(on_others: &'static str, place: &'static str) -> Keys {
    keys("", on_others, place)
}

const fn command(
    label: &'static str,
    action: &'static (dyn Action + Sync),
    levels: &'static [WorkbenchWindowMode],
    keys: &'static [Keys],
) -> Command {
    Command {
        label,
        action,
        levels,
        keys,
    }
}

/// Menus, tooltips and Settings show the last keys of a command.
pub(crate) const COMMANDS: &[Command] = &[
    command(
        "Browser: Close Tab",
        &BrowserCloseTab,
        EVERYWHERE,
        &[other("ctrl-f4", BROWSER), keys("cmd-w", "ctrl-w", BROWSER)],
    ),
    command(
        "Browser: Find in Page",
        &BrowserFindInPage,
        EVERYWHERE,
        &[keys("cmd-f", "ctrl-f", BROWSER)],
    ),
    command(
        "Browser: Focus Address Bar",
        &BrowserFocusAddressBar,
        EVERYWHERE,
        &[
            both("f6", BROWSER),
            other("alt-d", BROWSER),
            keys("cmd-l", "ctrl-l", BROWSER),
        ],
    ),
    command(
        "Browser: New Tab",
        &BrowserNewTab,
        EVERYWHERE,
        &[keys("cmd-t", "ctrl-t", BROWSER)],
    ),
    command(
        "Browser: Toggle Comments",
        &BrowserToggleCommentMode,
        EVERYWHERE,
        &[keys("cmd-shift-.", "ctrl-shift-.", BROWSER)],
    ),
    command(
        "Browser: Toggle Console",
        &BrowserToggleConsole,
        EVERYWHERE,
        &[
            both("f12", BROWSER),
            keys("cmd-shift-j", "ctrl-shift-j", BROWSER),
        ],
    ),
    command(
        "Chat: Find in Chat",
        &FindInChat,
        &[Agent],
        &[
            mac(
                "cmd-f",
                "Workbench > (Input && !BrowserPage && !CodeEditor)",
            ),
            keys("cmd-f", "ctrl-f", OUTSIDE_PAGE),
        ],
    ),
    command(
        "Chat: New Chat",
        &NewChat,
        &[Surface, Agent],
        &[keys("cmd-n", "ctrl-n", OUTSIDE_PAGE)],
    ),
    command(
        "Chat: Search Chats",
        &OpenChatSearch,
        &[Surface, Agent],
        &[keys("cmd-k", "ctrl-k", OUTSIDE_PAGE)],
    ),
    command(
        "Chat: Toggle Overview",
        &ToggleOverview,
        &[Agent],
        &[keys("cmd-alt-o", "ctrl-alt-o", ANYWHERE)],
    ),
    command("Copy", &Copy, EVERYWHERE, &[]),
    command("Cut", &Cut, EVERYWHERE, &[]),
    command("File: Open Folder…", &OpenProjectFolder, EVERYWHERE, &[]),
    command(
        "File: Save",
        &SaveFile,
        EVERYWHERE,
        &[keys("cmd-s", "ctrl-s", CODE)],
    ),
    command(
        "Find",
        &FindInFile,
        EVERYWHERE,
        &[
            keys("cmd-f", "ctrl-f", "CodeEditor > Input"),
            keys("cmd-f", "ctrl-f", FILES),
            keys("cmd-f", "ctrl-f", CODE),
        ],
    ),
    command("Find Next", &FindNext, EVERYWHERE, &[both("f3", CODE)]),
    command(
        "Find Previous",
        &FindPrevious,
        EVERYWHERE,
        &[both("shift-f3", CODE)],
    ),
    command("Git: Show Git Output", &OutputCommand::Show, &[Editor], &[]),
    command(
        "Go Back",
        &NavigateBack,
        EVERYWHERE,
        &[
            mac("cmd-[", OTHER_FIELDS),
            keys("cmd-[", "alt-left", ANYWHERE),
        ],
    ),
    command(
        "Go Forward",
        &NavigateForward,
        EVERYWHERE,
        &[
            mac("cmd-]", OTHER_FIELDS),
            keys("cmd-]", "alt-right", ANYWHERE),
        ],
    ),
    command(
        "Go to File…",
        &OpenQuickOpen,
        EVERYWHERE,
        &[keys("cmd-p", "ctrl-p", OUTSIDE_PAGE)],
    ),
    command(
        "Go to Next Change",
        &NextChange,
        &[Editor],
        &[both("alt-f5", DIFF), both("alt-f5", CODE)],
    ),
    command(
        "Go to Previous Change",
        &PreviousChange,
        &[Editor],
        &[both("shift-alt-f5", DIFF), both("shift-alt-f5", CODE)],
    ),
    command(
        "Go to Line/Column…",
        &GoToLine,
        EVERYWHERE,
        &[keys("cmd-g", "ctrl-g", CODE)],
    ),
    command(
        "Go to Symbol in Editor…",
        &GoToSymbol,
        EVERYWHERE,
        &[keys("cmd-shift-o", "ctrl-shift-o", CODE)],
    ),
    command(
        "Help: Show Quick Access Options",
        &ShowQuickAccess,
        EVERYWHERE,
        &[],
    ),
    command(
        "Output: Clear Output",
        &OutputCommand::Clear,
        &[Editor],
        &[],
    ),
    command("Paste", &Paste, EVERYWHERE, &[]),
    command(
        "Preferences: Open Settings",
        &OpenSettings,
        EVERYWHERE,
        &[keys("cmd-,", "ctrl-,", ANYWHERE)],
    ),
    command("Redo", &Redo, EVERYWHERE, &[]),
    command(
        "Replace",
        &ReplaceInFile,
        EVERYWHERE,
        &[keys("cmd-alt-f", "ctrl-h", CODE)],
    ),
    command(
        "Replace All",
        &ReplaceAllInFile,
        EVERYWHERE,
        &[
            keys("cmd-alt-enter", "ctrl-alt-enter", SEARCH_PANEL),
            keys("cmd-alt-enter", "ctrl-alt-enter", CODE),
        ],
    ),
    command(
        "Sage: Mark All Threads Done",
        &MarkAllDone,
        &[Surface],
        &[keys("cmd-shift-d", "ctrl-shift-d", OUTSIDE_FIELDS)],
    ),
    command(
        "Sage: Quit",
        &QuitApp,
        EVERYWHERE,
        &[keys("cmd-q", "ctrl-q", ANYWHERE)],
    ),
    command(
        "Sage: Rediscover Harnesses",
        &RediscoverHarnesses,
        EVERYWHERE,
        &[],
    ),
    command(
        "Sage: Show What Needs You",
        &OpenInbox,
        EVERYWHERE,
        &[keys("cmd-i", "ctrl-i", OUTSIDE_TERMINAL)],
    ),
    command(
        "Search: Find in Files",
        &SearchInFiles,
        &[Editor],
        &[keys("cmd-shift-f", "ctrl-shift-f", ANYWHERE)],
    ),
    command("Search: Quick Search", &SearchAllText, EVERYWHERE, &[]),
    command("Select All", &SelectAll, EVERYWHERE, &[]),
    command("Terminal: Clear", &TerminalCommand::Clear, &[Editor], &[]),
    command(
        "Terminal: Create New Terminal",
        &TerminalCommand::New,
        &[Editor],
        &[
            keys("cmd-~", "ctrl-~", ANYWHERE),
            keys("cmd-shift-`", "ctrl-shift-`", ANYWHERE),
        ],
    ),
    command(
        "Terminal: Kill the Active Terminal",
        &TerminalCommand::Kill,
        &[Editor],
        &[],
    ),
    command(
        "Terminal: Move Down in the List",
        &TerminalCommand::MoveDown,
        &[Editor],
        &[],
    ),
    command(
        "Terminal: Move Up in the List",
        &TerminalCommand::MoveUp,
        &[Editor],
        &[],
    ),
    command("Terminal: Rename", &TerminalCommand::Rename, &[Editor], &[]),
    command("Undo", &Undo, EVERYWHERE, &[]),
    command("Show Messages", &ShowMessages, EVERYWHERE, &[]),
    command(
        "View: Close Editor",
        &CloseEditorTab,
        &[Editor],
        &[
            other("ctrl-f4", OUTSIDE_TERMINAL),
            keys("cmd-w", "ctrl-w", "Workbench && !Terminal"),
        ],
    ),
    command(
        "View: Switch to Agent",
        &SwitchToAgentMode,
        &[Surface, Editor],
        &[keys("cmd-2", "ctrl-2", OUTSIDE_PAGE)],
    ),
    command(
        "View: Switch to Editor",
        &SwitchToEditorMode,
        &[Surface, Agent],
        &[keys("cmd-3", "ctrl-3", OUTSIDE_PAGE)],
    ),
    command(
        "View: Switch to Surface",
        &SwitchToSurface,
        &[Agent, Editor],
        &[keys("cmd-1", "ctrl-1", OUTSIDE_PAGE)],
    ),
    command(
        "View: Toggle Dark/Light Theme",
        &ToggleTheme,
        EVERYWHERE,
        &[keys("cmd-shift-l", "ctrl-shift-l", ANYWHERE)],
    ),
    command(
        "View: Toggle Output",
        &OutputCommand::Toggle,
        &[Editor],
        &[keys("cmd-shift-u", "ctrl-shift-u", ANYWHERE)],
    ),
    command(
        "View: Toggle Primary Side Bar Visibility",
        &ToggleSidebar,
        EVERYWHERE,
        &[
            both("[", OUTSIDE_FIELDS),
            keys("cmd-b", "ctrl-b", OUTSIDE_PAGE),
        ],
    ),
    command(
        "View: Toggle Chat",
        &ToggleRightPane,
        &[Editor],
        &[
            both("]", OUTSIDE_FIELDS),
            keys("cmd-alt-b", "ctrl-alt-b", OUTSIDE_PAGE),
        ],
    ),
    command("View: Toggle Right Pane", &ToggleRightPane, &[Agent], &[]),
    command(
        "View: Toggle Terminal",
        &ToggleTerminal,
        EVERYWHERE,
        &[
            keys("cmd-`", "ctrl-`", ANYWHERE),
            keys("cmd-j", "ctrl-j", ANYWHERE),
        ],
    ),
    command(
        "Split Editor",
        &RunSideCommand(SideCommand::SplitRight),
        &[Editor],
        &[keys("cmd-\\", "ctrl-\\", OUTSIDE_TERMINAL)],
    ),
    command(
        "Go to the Other Side",
        &RunSideCommand(SideCommand::FocusOther),
        &[Editor],
        &[both("f6", OUTSIDE_TERMINAL)],
    ),
    command(
        "Move Tab to the Right Side",
        &RunSideCommand(SideCommand::MoveTabRight),
        &[Editor],
        &[keys("cmd-alt-right", "ctrl-alt-right", OUTSIDE_TERMINAL)],
    ),
    command(
        "Move Tab to the Left Side",
        &RunSideCommand(SideCommand::MoveTabLeft),
        &[Editor],
        &[keys("cmd-alt-left", "ctrl-alt-left", OUTSIDE_TERMINAL)],
    ),
    command(
        "Move Tab Forward",
        &RunSideCommand(SideCommand::MoveTabForward),
        &[Editor],
        &[keys(
            "cmd-shift-pagedown",
            "ctrl-shift-pagedown",
            OUTSIDE_TERMINAL,
        )],
    ),
    command(
        "Move Tab Back",
        &RunSideCommand(SideCommand::MoveTabBack),
        &[Editor],
        &[keys(
            "cmd-shift-pageup",
            "ctrl-shift-pageup",
            OUTSIDE_TERMINAL,
        )],
    ),
    command(
        "Make Both Sides Equally Wide",
        &RunSideCommand(SideCommand::EvenWidths),
        &[Editor],
        &[],
    ),
    command(
        "Join Both Sides",
        &RunSideCommand(SideCommand::Join),
        &[Editor],
        &[],
    ),
    command(
        "View: Switch Between Agent and Editor",
        &ToggleWindowMode,
        NOT_IN_PALETTE,
        &[keys("cmd-shift-e", "ctrl-shift-e", ANYWHERE)],
    ),
    command(
        "View: Open the Menu Bar",
        &OpenMenuBar,
        NOT_IN_PALETTE,
        &[both("f10", OUTSIDE_TERMINAL)],
    ),
    command(
        "Show All Commands",
        &OpenCommandPalette,
        NOT_IN_PALETTE,
        &[
            both("f1", ANYWHERE),
            keys("cmd-shift-p", "ctrl-shift-p", ANYWHERE),
        ],
    ),
    command(
        "Files: Open to the Side",
        &OpenToTheSide,
        NOT_IN_PALETTE,
        &[keys("cmd-enter", "ctrl-enter", FILES)],
    ),
    command(
        "Files: Cut",
        &CutFile,
        NOT_IN_PALETTE,
        &[keys("cmd-x", "ctrl-x", FILES)],
    ),
    command(
        "Files: Paste",
        &PasteFile,
        NOT_IN_PALETTE,
        &[keys("cmd-v", "ctrl-v", FILES)],
    ),
    command(
        "Files: Rename",
        &RenameFile,
        NOT_IN_PALETTE,
        &[both("f2", FILES)],
    ),
    command(
        "Files: Delete",
        &DeleteEntry,
        NOT_IN_PALETTE,
        &[keys("cmd-backspace", "delete", FILES)],
    ),
];

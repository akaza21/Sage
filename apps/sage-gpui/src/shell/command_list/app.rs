use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor, Surface};

use super::{
    ANYWHERE, BROWSER, Command, EVERYWHERE, NOT_IN_PALETTE, OTHER_FIELDS, OUTSIDE_FIELDS,
    OUTSIDE_PAGE, OUTSIDE_TERMINAL, both, command, keys, mac, other,
};
use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
    BrowserToggleCommentMode, BrowserToggleConsole,
};
use crate::shell::keybindings::*;

pub(super) const COMMANDS: &[Command] = &[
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
        "Help: Show Quick Access Options",
        &ShowQuickAccess,
        EVERYWHERE,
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
    command("Search: Quick Search", &SearchAllText, EVERYWHERE, &[]),
    command("Select All", &SelectAll, EVERYWHERE, &[]),
    command("Undo", &Undo, EVERYWHERE, &[]),
    command("Show Messages", &ShowMessages, EVERYWHERE, &[]),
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
];

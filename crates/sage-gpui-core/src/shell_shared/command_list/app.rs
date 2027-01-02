use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor, Surface};

use super::{
    ANYWHERE, BROWSER, Command, EVERYWHERE, NOT_IN_PALETTE, OTHER_FIELDS, OUTSIDE_CODE,
    OUTSIDE_EDITOR_LEVEL, OUTSIDE_FIELDS, OUTSIDE_PAGE, OUTSIDE_TERMINAL, both, keys, mac, other,
};
use crate::actions::GoToMessage;
use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab, BrowserResetZoom,
    BrowserToggleCommentMode, BrowserToggleConsole, BrowserZoomIn, BrowserZoomOut,
};
use crate::shell_shared::keybindings::*;

commands! {
    "browser-close-tab", "Browser: Close Tab", BrowserCloseTab, EVERYWHERE,
        other("ctrl-f4", BROWSER), keys("cmd-w", "ctrl-w", BROWSER);
    "browser-find-in-page", "Browser: Find in Page", BrowserFindInPage, EVERYWHERE,
        keys("cmd-f", "ctrl-f", BROWSER);
    "browser-focus-address-bar", "Browser: Focus Address Bar", BrowserFocusAddressBar, EVERYWHERE,
        both("f6", BROWSER), other("alt-d", BROWSER), keys("cmd-l", "ctrl-l", BROWSER);
    "browser-new-tab", "Browser: New Tab", BrowserNewTab, EVERYWHERE,
        keys("cmd-t", "ctrl-t", BROWSER);
    "browser-reset-zoom", "Browser: Reset Zoom", BrowserResetZoom, EVERYWHERE,
        keys("cmd-0", "ctrl-0", BROWSER);
    "browser-toggle-comments", "Browser: Toggle Comments", BrowserToggleCommentMode, EVERYWHERE,
        keys("cmd-shift-.", "ctrl-shift-.", BROWSER);
    "browser-toggle-console", "Browser: Toggle Console", BrowserToggleConsole, EVERYWHERE,
        both("f12", BROWSER), keys("cmd-shift-j", "ctrl-shift-j", BROWSER);
    "browser-zoom-in", "Browser: Zoom In", BrowserZoomIn, EVERYWHERE,
        keys("cmd-+", "ctrl-+", BROWSER), keys("cmd-=", "ctrl-=", BROWSER);
    "browser-zoom-out", "Browser: Zoom Out", BrowserZoomOut, EVERYWHERE,
        keys("cmd--", "ctrl--", BROWSER);
    "chat-find-in-chat", "Chat: Find in Chat", FindInChat, &[Agent],
        mac("cmd-f", "Workbench > (Input && !BrowserPage && !CodeEditor)"),
        keys("cmd-f", "ctrl-f", OUTSIDE_PAGE);
    "chat-newest-message", "Chat: Newest Message", GoToMessage::Newest, &[Agent],
        both("alt-end", OUTSIDE_CODE);
    "chat-next-message", "Chat: Next Message", GoToMessage::Next, &[Agent],
        both("alt-down", OUTSIDE_CODE);
    "chat-previous-message", "Chat: Previous Message", GoToMessage::Previous, &[Agent],
        both("alt-up", OUTSIDE_CODE);
    "chat-new-chat", "Chat: New Chat", NewChat, EVERYWHERE, keys("cmd-n", "ctrl-n", OUTSIDE_PAGE);
    "chat-search-chats", "Chat: Search Chats", OpenChatSearch, &[Surface, Agent],
        keys("cmd-k", "ctrl-k", OUTSIDE_PAGE);
    "chat-toggle-voice-dictation", "Chat: Toggle Voice Dictation", ToggleDictation, EVERYWHERE;
    "chat-toggle-overview", "Chat: Toggle Overview", ToggleOverview, &[Agent],
        keys("cmd-alt-o", "ctrl-alt-o", ANYWHERE);
    "copy", "Copy", Copy, EVERYWHERE;
    "cut", "Cut", Cut, EVERYWHERE;
    "file-open-folder", "File: Open Folder…", OpenProjectFolder, EVERYWHERE,
        keys("cmd-o", "ctrl-o", OUTSIDE_TERMINAL);
    "file-add-folder", "File: Add Folder to Project…", AddFolderToProject, EVERYWHERE;
    "go-back", "Go Back", NavigateBack, EVERYWHERE,
        mac("cmd-[", OTHER_FIELDS), keys("cmd-[", "alt-left", ANYWHERE);
    "go-forward", "Go Forward", NavigateForward, EVERYWHERE,
        mac("cmd-]", OTHER_FIELDS), keys("cmd-]", "alt-right", ANYWHERE);
    "go-to-file", "Go to File…", OpenQuickOpen, EVERYWHERE, keys("cmd-p", "ctrl-p", OUTSIDE_PAGE);
    "git-clone", "Git: Clone…", CloneRepository, EVERYWHERE;
    "help-show-quick-access-options", "Help: Show Quick Access Options",
        ShowQuickAccess, EVERYWHERE;
    "help-welcome", "Help: Welcome", ShowWelcome, &[Editor];
    "paste", "Paste", Paste, EVERYWHERE;
    "preferences-open-settings", "Preferences: Open Settings", OpenSettings, EVERYWHERE,
        keys("cmd-,", "ctrl-,", ANYWHERE);
    "redo", "Redo", Redo, EVERYWHERE;
    "sage-mark-all-threads-done", "Sage: Mark All Threads Done", MarkAllDone, &[Surface],
        keys("cmd-shift-d", "ctrl-shift-d", OUTSIDE_FIELDS);
    "sage-quit", "Sage: Quit", QuitApp, EVERYWHERE, keys("cmd-q", "ctrl-q", ANYWHERE);
    "sage-rediscover-harnesses", "Sage: Rediscover Harnesses", RediscoverHarnesses, EVERYWHERE;
    "sage-show-what-needs-you", "Sage: Show What Needs You", OpenInbox, EVERYWHERE,
        keys("cmd-i", "ctrl-i", OUTSIDE_TERMINAL);
    "search-quick-search", "Search: Quick Search", SearchAllText, EVERYWHERE;
    "select-all", "Select All", SelectAll, EVERYWHERE;
    "undo", "Undo", Undo, EVERYWHERE;
    "show-messages", "Show Messages", ShowMessages, EVERYWHERE;
    "view-reset-zoom", "View: Reset Zoom", ResetZoom, EVERYWHERE,
        keys("cmd-0", "ctrl-0", ANYWHERE);
    "view-switch-to-agent", "View: Switch to Agent", SwitchToAgentMode, &[Surface, Editor],
        keys("cmd-2", "ctrl-2", OUTSIDE_PAGE);
    "view-switch-to-editor", "View: Switch to Editor", SwitchToEditorMode, &[Surface, Agent],
        keys("cmd-3", "ctrl-3", OUTSIDE_PAGE);
    "view-switch-to-surface", "View: Switch to Surface", SwitchToSurface, &[Agent, Editor],
        keys("cmd-1", "ctrl-1", OUTSIDE_PAGE);
    "view-toggle-dark-light-theme", "View: Toggle Dark/Light Theme", ToggleTheme, EVERYWHERE,
        keys("cmd-shift-l", "ctrl-shift-l", ANYWHERE);
    "view-toggle-primary-side-bar-visibility", "View: Toggle Primary Side Bar Visibility",
        ToggleSidebar, EVERYWHERE,
        both("[", OUTSIDE_FIELDS), keys("cmd-b", "ctrl-b", OUTSIDE_PAGE);
    "view-toggle-chat", "View: Toggle Chat", ToggleRightPane, &[Editor],
        both("]", OUTSIDE_FIELDS), keys("cmd-alt-b", "ctrl-alt-b", OUTSIDE_PAGE);
    "view-toggle-chat", "View: Toggle Right Pane", ToggleRightPane, &[Agent],
        both("]", OUTSIDE_FIELDS), keys("cmd-alt-b", "ctrl-alt-b", OUTSIDE_PAGE);
    "view-zoom-in", "View: Zoom In", ZoomIn, EVERYWHERE,
        keys("cmd-+", "ctrl-+", ANYWHERE), keys("cmd-=", "ctrl-=", ANYWHERE);
    "view-zoom-out", "View: Zoom Out", ZoomOut, EVERYWHERE,
        keys("cmd--", "ctrl--", ANYWHERE);
    "view-switch-between-agent-and-editor", "View: Switch Between Agent and Editor",
        ToggleWindowMode, NOT_IN_PALETTE,
        keys("cmd-shift-e", "ctrl-shift-e", OUTSIDE_EDITOR_LEVEL);
    "view-open-the-menu-bar", "View: Open the Menu Bar", OpenMenuBar, NOT_IN_PALETTE,
        both("f10", OUTSIDE_TERMINAL);
    "show-all-commands", "Show All Commands", OpenCommandPalette, NOT_IN_PALETTE,
        both("f1", ANYWHERE), keys("cmd-shift-p", "ctrl-shift-p", ANYWHERE);
}

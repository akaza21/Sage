use sage_domain::chat::WorkbenchWindowMode::Editor;

use super::{ANYWHERE, Command, EDITOR_LEVEL, OUTSIDE_TERMINAL, both, keys};
use crate::actions::EditorCommand;

commands! {
    "file-new-untitled-file", "File: New Untitled Text File",
        EditorCommand::NewUntitledFile, &[Editor],
        keys("cmd-n", "ctrl-n", EDITOR_LEVEL);
    "file-new-file", "File: New File…", EditorCommand::NewFile, &[Editor];
    "file-save-as", "File: Save As…", EditorCommand::SaveAs, &[Editor],
        keys("cmd-shift-s", "ctrl-shift-s", ANYWHERE);
    "file-save-all", "File: Save All", EditorCommand::SaveAll, &[Editor];
    "file-revert-file", "File: Revert File", EditorCommand::RevertFile, &[Editor];
    "file-toggle-auto-save", "File: Toggle Auto Save", EditorCommand::ToggleAutoSave, &[Editor];
    "files-collapse-folders", "Files: Collapse Folders in Explorer",
        EditorCommand::CollapseFolders, &[Editor];
    "search-replace-in-files", "Search: Replace in Files", EditorCommand::ReplaceInFiles, &[Editor],
        keys("cmd-shift-h", "ctrl-shift-h", ANYWHERE);
    "preferences-open-keyboard-shortcuts", "Preferences: Open Keyboard Shortcuts",
        EditorCommand::KeyboardShortcuts, &[Editor];
    "compare-toggle-inline-view", "Compare: Toggle Inline View",
        EditorCommand::ToggleInlineView, &[Editor];
    "terminal-run-selected-text", "Terminal: Run Selected Text in Active Terminal",
        EditorCommand::RunSelectedText, &[Editor];
    "view-show-explorer", "View: Show Explorer", EditorCommand::ShowExplorer, &[Editor],
        keys("cmd-shift-e", "ctrl-shift-e", EDITOR_LEVEL);
    "view-show-source-control", "View: Show Source Control",
        EditorCommand::ShowSourceControl, &[Editor],
        keys("cmd-shift-g", "ctrl-shift-g", ANYWHERE);
    "view-show-pull-request", "View: Show Pull Request", EditorCommand::ShowPullRequest, &[Editor];
    "view-reopen-closed-editor", "View: Reopen Closed Editor",
        EditorCommand::ReopenClosedTab, &[Editor],
        keys("cmd-shift-t", "ctrl-shift-t", OUTSIDE_TERMINAL);
    "view-close-other-editors-in-group", "View: Close Other Editors in Group",
        EditorCommand::CloseOtherTabs, &[Editor];
    "view-close-saved-editors-in-group", "View: Close Saved Editors in Group",
        EditorCommand::CloseSavedTabs, &[Editor];
    "view-close-all-editors-in-group", "View: Close All Editors in Group",
        EditorCommand::CloseAllTabs, &[Editor];
    "view-toggle-word-wrap", "View: Toggle Word Wrap", EditorCommand::ToggleWordWrap, &[Editor],
        both("alt-z", OUTSIDE_TERMINAL);
    "view-toggle-line-numbers", "View: Toggle Line Numbers",
        EditorCommand::ToggleLineNumbers, &[Editor];
    "view-toggle-original-request", "View: Toggle Original Request",
        EditorCommand::ToggleOriginalRequest, &[Editor];
    "view-toggle-breadcrumbs", "View: Toggle Breadcrumbs",
        EditorCommand::ToggleBreadcrumbs, &[Editor];
    "view-customize-layout", "View: Customize Layout…", EditorCommand::CustomizeLayout, &[Editor];
    "view-increase-editor-font-size", "View: Increase Editor Font Size",
        EditorCommand::LargerCode, &[Editor];
    "view-decrease-editor-font-size", "View: Decrease Editor Font Size",
        EditorCommand::SmallerCode, &[Editor];
}

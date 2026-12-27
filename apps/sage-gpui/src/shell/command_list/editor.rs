use gpui_component::input::ShowCompletions;
use sage_domain::chat::WorkbenchWindowMode::Editor;

use super::{
    ANYWHERE, CODE, Command, EVERYWHERE, FILES, NOT_IN_PALETTE, OUTSIDE_TERMINAL, both, keys, other,
};
use crate::editor::diff_tab::{DIFF_EDITOR_KEY_CONTEXT as DIFF, NextChange, PreviousChange};
use crate::editor::{
    CopyFile, CopyFilePath, CutFile, DeleteEntry, FindInFile, FindNext, FindPrevious, GoToLine,
    GoToSymbol, OpenToTheSide, PasteFile, PickFileOption, RenameFile, ReplaceAllInFile,
    ReplaceInFile, RevealFile, RunSideCommand, SEARCH_KEY_CONTEXT as SEARCH_PANEL, SaveFile,
    SwitchBranch,
};
use crate::shell::keybindings::*;
use crate::state::{FileOption, SideCommand};
use crate::terminal::{OutputCommand, TerminalCommand};

const EDITOR_OUTSIDE_TERMINAL: &str = "Workbench && EditorLevel && !BrowserPage && !Terminal";

commands! {
    "change-end-of-line-sequence", "Change End of Line Sequence",
        PickFileOption(FileOption::LineEnding), EVERYWHERE;
    "change-file-encoding", "Change File Encoding",
        PickFileOption(FileOption::Encoding), EVERYWHERE;
    "change-indentation", "Change Indentation", PickFileOption(FileOption::Indentation), EVERYWHERE;
    "change-language-mode", "Change Language Mode",
        PickFileOption(FileOption::Language), EVERYWHERE;
    "file-save", "File: Save", SaveFile, EVERYWHERE, keys("cmd-s", "ctrl-s", OUTSIDE_TERMINAL);
    "find", "Find", FindInFile, EVERYWHERE,
        keys("cmd-f", "ctrl-f", "CodeEditor > Input"), keys("cmd-f", "ctrl-f", FILES),
        keys("cmd-f", "ctrl-f", CODE);
    "find-next", "Find Next", FindNext, EVERYWHERE, both("f3", CODE);
    "find-previous", "Find Previous", FindPrevious, EVERYWHERE, both("shift-f3", CODE);
    "git-show-git-output", "Git: Show Git Output", OutputCommand::Show, &[Editor];
    "git-switch-branch", "Git: Switch Branch…", SwitchBranch, &[Editor];
    "go-to-next-change", "Go to Next Change", NextChange, &[Editor],
        both("alt-f5", DIFF), both("alt-f5", CODE);
    "go-to-previous-change", "Go to Previous Change", PreviousChange, &[Editor],
        both("shift-alt-f5", DIFF), both("shift-alt-f5", CODE);
    "go-to-line-column", "Go to Line/Column…", GoToLine, EVERYWHERE, keys("cmd-g", "ctrl-g", CODE);
    "go-to-symbol-in-editor", "Go to Symbol in Editor…", GoToSymbol, EVERYWHERE,
        keys("cmd-shift-o", "ctrl-shift-o", CODE);
    "output-clear-output", "Output: Clear Output", OutputCommand::Clear, &[Editor];
    "replace", "Replace", ReplaceInFile, EVERYWHERE, keys("cmd-alt-f", "ctrl-h", CODE);
    "replace-all", "Replace All", ReplaceAllInFile, EVERYWHERE,
        keys("cmd-alt-enter", "ctrl-alt-enter", SEARCH_PANEL),
        keys("cmd-alt-enter", "ctrl-alt-enter", CODE);
    "search-find-in-files", "Search: Find in Files", SearchInFiles, &[Editor],
        keys("cmd-shift-f", "ctrl-shift-f", ANYWHERE);
    "terminal-clear", "Terminal: Clear", TerminalCommand::Clear, &[Editor];
    "terminal-create-new-terminal", "Terminal: Create New Terminal",
        TerminalCommand::New, &[Editor],
        keys("cmd-~", "ctrl-~", ANYWHERE), keys("cmd-shift-`", "ctrl-shift-`", ANYWHERE);
    "terminal-kill-the-active-terminal", "Terminal: Kill the Active Terminal",
        TerminalCommand::Kill, &[Editor];
    "terminal-move-down-in-the-list", "Terminal: Move Down in the List",
        TerminalCommand::MoveDown, &[Editor];
    "terminal-move-up-in-the-list", "Terminal: Move Up in the List",
        TerminalCommand::MoveUp, &[Editor];
    "terminal-rename", "Terminal: Rename", TerminalCommand::Rename, &[Editor];
    "trigger-suggest", "Trigger Suggest", ShowCompletions, &[Editor], keys("alt-escape", "ctrl-space", CODE);
    "view-close-editor", "View: Close Editor", CloseEditorTab, &[Editor],
        other("ctrl-f4", OUTSIDE_TERMINAL), keys("cmd-w", "ctrl-w", "Workbench && !Terminal");
    "view-toggle-output", "View: Toggle Output", OutputCommand::Toggle, &[Editor],
        keys("cmd-shift-u", "ctrl-shift-u", ANYWHERE);
    "view-toggle-terminal", "View: Toggle Terminal", ToggleTerminal, EVERYWHERE,
        keys("cmd-`", "ctrl-`", ANYWHERE), keys("cmd-j", "ctrl-j", ANYWHERE);
    "split-editor", "Split Editor", RunSideCommand(SideCommand::SplitRight), &[Editor],
        keys("cmd-\\", "ctrl-\\", OUTSIDE_TERMINAL);
    "go-to-the-other-side", "Go to the Other Side",
        RunSideCommand(SideCommand::FocusOther), &[Editor],
        both("f6", OUTSIDE_TERMINAL);
    "move-tab-to-the-right-side", "Move Tab to the Right Side",
        RunSideCommand(SideCommand::MoveTabRight), &[Editor],
        keys("cmd-alt-right", "ctrl-alt-right", OUTSIDE_TERMINAL);
    "move-tab-to-the-left-side", "Move Tab to the Left Side",
        RunSideCommand(SideCommand::MoveTabLeft), &[Editor],
        keys("cmd-alt-left", "ctrl-alt-left", OUTSIDE_TERMINAL);
    "move-tab-forward", "Move Tab Forward", RunSideCommand(SideCommand::MoveTabForward), &[Editor],
        keys("cmd-shift-pagedown", "ctrl-shift-pagedown", OUTSIDE_TERMINAL);
    "move-tab-back", "Move Tab Back", RunSideCommand(SideCommand::MoveTabBack), &[Editor],
        keys("cmd-shift-pageup", "ctrl-shift-pageup", OUTSIDE_TERMINAL);
    "make-both-sides-equally-wide", "Make Both Sides Equally Wide",
        RunSideCommand(SideCommand::EvenWidths), &[Editor];
    "join-both-sides", "Join Both Sides", RunSideCommand(SideCommand::Join), &[Editor];
    "files-open-to-the-side", "Files: Open to the Side", OpenToTheSide, NOT_IN_PALETTE,
        keys("cmd-enter", "ctrl-enter", FILES);
    "files-cut", "Files: Cut", CutFile, NOT_IN_PALETTE, keys("cmd-x", "ctrl-x", FILES);
    "files-copy", "Files: Copy", CopyFile, NOT_IN_PALETTE, keys("cmd-c", "ctrl-c", FILES);
    "files-paste", "Files: Paste", PasteFile, NOT_IN_PALETTE, keys("cmd-v", "ctrl-v", FILES);
    "files-rename", "Files: Rename", RenameFile, NOT_IN_PALETTE, both("f2", FILES);
    "files-delete", "Files: Delete", DeleteEntry, NOT_IN_PALETTE,
        keys("cmd-backspace", "delete", FILES);
    "files-copy-path", "Files: Copy Path", CopyFilePath, NOT_IN_PALETTE,
        keys("cmd-alt-c", "shift-alt-c", FILES);
    "files-reveal", "Files: Reveal in Folder", RevealFile, NOT_IN_PALETTE,
        keys("cmd-alt-r", "shift-alt-r", FILES);
    "view-next-editor", "View: Next Editor", NextTab, &[Editor],
        keys("cmd-shift-]", "ctrl-pagedown", EDITOR_OUTSIDE_TERMINAL);
    "view-previous-editor", "View: Previous Editor", PreviousTab, &[Editor],
        keys("cmd-shift-[", "ctrl-pageup", EDITOR_OUTSIDE_TERMINAL);
    "view-cycle-mru-next", "View: Open Next Recently Used Editor", CycleMruNext, &[Editor],
        both("ctrl-tab", EDITOR_OUTSIDE_TERMINAL);
    "view-cycle-mru-previous", "View: Open Previous Recently Used Editor",
        CycleMruPrevious, &[Editor], both("ctrl-shift-tab", EDITOR_OUTSIDE_TERMINAL);
    "editor-scroll-line-up", "Scroll Line Up", ScrollLineUp, &[Editor], both("ctrl-up", CODE);
    "editor-scroll-line-down", "Scroll Line Down", ScrollLineDown, &[Editor],
        both("ctrl-down", CODE);
}

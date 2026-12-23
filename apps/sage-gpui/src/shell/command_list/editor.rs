use sage_domain::chat::WorkbenchWindowMode::Editor;

use super::{
    ANYWHERE, CODE, Command, EVERYWHERE, FILES, NOT_IN_PALETTE, OUTSIDE_TERMINAL, both, command,
    keys, other,
};
use crate::editor::diff_tab::{DIFF_EDITOR_KEY_CONTEXT as DIFF, NextChange, PreviousChange};
use crate::editor::{
    CutFile, DeleteEntry, FindInFile, FindNext, FindPrevious, GoToLine, GoToSymbol, OpenToTheSide,
    PasteFile, RenameFile, ReplaceAllInFile, ReplaceInFile, RunSideCommand,
    SEARCH_KEY_CONTEXT as SEARCH_PANEL, SaveFile,
};
use crate::shell::keybindings::*;
use crate::state::SideCommand;
use crate::terminal::{OutputCommand, TerminalCommand};

pub(super) const COMMANDS: &[Command] = &[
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
        "Output: Clear Output",
        &OutputCommand::Clear,
        &[Editor],
        &[],
    ),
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
        "Search: Find in Files",
        &SearchInFiles,
        &[Editor],
        &[keys("cmd-shift-f", "ctrl-shift-f", ANYWHERE)],
    ),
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
        "View: Toggle Output",
        &OutputCommand::Toggle,
        &[Editor],
        &[keys("cmd-shift-u", "ctrl-shift-u", ANYWHERE)],
    ),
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

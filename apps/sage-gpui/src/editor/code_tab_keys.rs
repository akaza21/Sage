//! Keyboard commands of an open file in the Editor.

use gpui::actions;

pub(crate) const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";

actions!(
    sage_code_editor,
    [
        FindInFile,
        ReplaceInFile,
        FindNext,
        FindPrevious,
        ReplaceAllInFile,
        GoToLine,
        GoToSymbol,
        SaveFile,
        CloseFindBar
    ]
);

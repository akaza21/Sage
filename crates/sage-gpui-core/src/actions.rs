//! Central GPUI `actions!` and key-context constants shared across core, editor, chat, and shell.

use gpui::{Action, actions};
use sage_workbench_store::EditorValue;

use crate::image_helpers::image_format_for_path;
use crate::settings_shared::editor_choices::CODE_SIZES;
use crate::state::{EditorTabKind, FileOption, SideCommand, WorkbenchState};

pub const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";
pub const DIFF_EDITOR_KEY_CONTEXT: &str = "DiffEditor";
pub const SEARCH_KEY_CONTEXT: &str = "EditorSearch";
pub const SIDE_BAR_KEY_CONTEXT: &str = "EditorSideBar";

const FONT_SIZE: &str = "editor.fontSize";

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

actions!(sage_diff_editor, [NextChange, PreviousChange]);

actions!(
    sage_editor,
    [
        OpenToTheSide,
        CutFile,
        CopyFile,
        PasteFile,
        RenameFile,
        DeleteEntry,
        CopyFilePath,
        RevealFile
    ]
);

actions!(editor, [SwitchBranch]);

#[derive(Debug, Clone, Copy, PartialEq, Action)]
#[action(namespace = sage_editor, no_json)]
pub struct PickFileOption(pub FileOption);

#[derive(Debug, Clone, Copy, PartialEq, Action)]
#[action(namespace = sage_editor, no_json)]
pub struct RunSideCommand(pub SideCommand);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = sage_editor, no_json)]
pub enum EditorCommand {
    NewUntitledFile,
    NewFile,
    SaveAs,
    SaveAll,
    RevertFile,
    ToggleAutoSave,
    CollapseFolders,
    ReplaceInFiles,
    RunSelectedText,
    ShowExplorer,
    ShowSourceControl,
    ShowPullRequest,
    ReopenClosedTab,
    CloseOtherTabs,
    CloseSavedTabs,
    CloseAllTabs,
    ToggleWordWrap,
    ToggleBreadcrumbs,
    ToggleLineNumbers,
    ToggleOriginalRequest,
    ToggleInlineView,
    CustomizeLayout,
    KeyboardShortcuts,
    LargerCode,
    SmallerCode,
}

impl EditorCommand {
    pub fn can_run(self, state: &WorkbenchState) -> bool {
        let tabs = &state.editor_tabs;
        let mut open = tabs.iter();
        let active = open.find(|tab| Some(&tab.id) == state.active_editor_tab_id.as_ref());
        match self {
            Self::NewUntitledFile
            | Self::NewFile
            | Self::CollapseFolders
            | Self::ReplaceInFiles => state.active_project.is_some(),
            Self::SaveAll => state.unsaved_files().count > 0,
            Self::RevertFile => {
                active.is_some_and(|tab| tab.is_unsaved() && !tab.kind.is_untitled())
            }
            Self::SaveAs | Self::RunSelectedText => active.is_some_and(|tab| match &tab.kind {
                EditorTabKind::File { resource, .. } => {
                    image_format_for_path(&resource.relative_path).is_none()
                }
                _ => false,
            }),
            Self::ToggleInlineView => {
                let kind = active.map(|tab| &tab.kind);
                !state.has_two_editor_sides()
                    && matches!(
                        kind,
                        Some(EditorTabKind::Diff { .. } | EditorTabKind::Review { .. })
                    )
            }
            Self::ReopenClosedTab => state.has_closed_tab(),
            Self::CloseOtherTabs => active.is_some() && tabs.len() > 1,
            Self::CloseSavedTabs => tabs.iter().any(|tab| !tab.is_unsaved()),
            Self::CloseAllTabs => active.is_some(),
            Self::ToggleOriginalRequest => state.editor_chat().is_some(),
            Self::LargerCode => next_code_size(state, true).is_some(),
            Self::SmallerCode => next_code_size(state, false).is_some(),
            _ => true,
        }
    }
}

pub fn next_code_size(state: &WorkbenchState, is_larger: bool) -> Option<i64> {
    let Some(EditorValue::Int(now)) = state.editor_settings.get(FONT_SIZE) else {
        return None;
    };
    let mut sizes = CODE_SIZES.iter().map(|(size, _)| *size);
    if is_larger {
        sizes.find(|size| size > now)
    } else {
        sizes.rfind(|size| size < now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = sage_workbench, no_json)]
pub enum GoToMessage {
    Previous,
    Next,
    Newest,
}

use std::collections::HashSet;

use gpui::{Action, App, Context, Entity, FocusHandle, Focusable as _, Window};
use sage_workbench_store::EditorValue;
use serde_json::Value;

use super::EditorView;
use super::code_document::SaveReason;
use super::file_menu::ClosedTabs;
use super::image_tab::image_format_for_path;
use crate::agent::ChatPane;
use crate::settings::CODE_SIZES;
use crate::state::{ActiveOverlay, EditorRailTab, EditorTabKind, SettingsSection, WorkbenchState};
use crate::ui::toast;

const AUTO_SAVE: &str = "files.autoSave";
const FONT_SIZE: &str = "editor.fontSize";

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
    pub(crate) fn can_run(self, state: &WorkbenchState) -> bool {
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

fn next_code_size(state: &WorkbenchState, is_larger: bool) -> Option<i64> {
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

impl EditorView {
    pub(crate) fn code_focus(&self, cx: &App) -> Option<FocusHandle> {
        let code = self.active_code_view(cx)?;
        Some(code.read(cx).editor.read(cx).focus_handle(cx))
    }

    pub(crate) fn chat_pane(&self, cx: &App) -> Entity<ChatPane> {
        self.review_popover.read(cx).chat.clone()
    }

    pub(crate) fn has_unsaved_code(&self, cx: &App) -> bool {
        self.active_code_view(cx)
            .is_some_and(|code| code.read(cx).document.read(cx).can_save())
    }

    pub(crate) fn save_shown_file(&self, cx: &mut Context<Self>) {
        if let Some(code) = self.active_code_view(cx) {
            let document = code.read(cx).document.clone();
            document.update(cx, |document, cx| document.save_now(cx));
        }
    }

    pub(crate) fn has_selected_text(&self, cx: &App) -> bool {
        self.active_code_view(cx)
            .is_some_and(|code| !code.read(cx).editor.read(cx).selected_range().is_empty())
    }

    pub(crate) fn run_command(
        &mut self,
        command: EditorCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            EditorCommand::NewUntitledFile => {
                self.state
                    .update(cx, |state, cx| state.new_untitled_file(cx));
            }
            EditorCommand::NewFile => {
                self.show_side_bar(EditorRailTab::Explorer, cx);
                self.rail
                    .update(cx, |rail, cx| rail.explorer.start_new_file(&rail.state, cx));
            }
            EditorCommand::SaveAs => {
                if let Some(document) = self.active_document(cx) {
                    document.update(cx, |document, cx| document.save_as(SaveReason::Asked, cx));
                }
            }
            EditorCommand::SaveAll => self.save_all(cx),
            EditorCommand::RevertFile => self.revert_active_file(cx),
            EditorCommand::ToggleAutoSave => {
                let is_on = self.has_setting(AUTO_SAVE, EditorValue::Text("afterDelay"), cx);
                self.set_setting(AUTO_SAVE, if is_on { "off" } else { "afterDelay" }, cx);
            }
            EditorCommand::CollapseFolders => {
                self.rail
                    .update(cx, |rail, cx| rail.explorer.collapse_all(cx));
            }
            EditorCommand::ReplaceInFiles => {
                self.search_in_files(window, cx);
                self.rail.update(cx, |rail, cx| {
                    if !rail.search.replace.open {
                        rail.search.toggle_replace(window, cx);
                    }
                });
            }
            EditorCommand::RunSelectedText => {
                if let Some(code) = self.active_code_view(cx) {
                    let text = code.read(cx).editor.read(cx).selected_text().to_string();
                    let text = text.trim_end();
                    if !text.is_empty() {
                        self.terminal_dock
                            .update(cx, |dock, cx| dock.run_text(text, cx));
                    }
                }
            }
            EditorCommand::ShowExplorer => {
                self.show_side_bar(EditorRailTab::Explorer, cx);
                self.rail
                    .update(cx, |rail, cx| rail.focus_files(window, cx));
            }
            EditorCommand::ShowSourceControl => {
                self.show_side_bar(EditorRailTab::Git, cx);
                self.rail.update(cx, |rail, cx| rail.focus_changes(cx));
            }
            EditorCommand::ShowPullRequest => self.show_side_bar(EditorRailTab::PullRequest, cx),
            EditorCommand::ReopenClosedTab => {
                self.state
                    .update(cx, |state, cx| state.reopen_closed_tab(cx));
            }
            EditorCommand::CloseOtherTabs => self.close_active_tabs_like(ClosedTabs::Others, cx),
            EditorCommand::CloseSavedTabs => self.close_active_tabs_like(ClosedTabs::Saved, cx),
            EditorCommand::CloseAllTabs => self.close_active_tabs_like(ClosedTabs::All, cx),
            EditorCommand::ToggleWordWrap => self.flip_setting("editor.wordWrap", cx),
            EditorCommand::ToggleLineNumbers => {
                let key = "editor.lineNumbers";
                let next = match self.state.read(cx).editor_settings.get(key) {
                    Some(EditorValue::Text(shown)) if *shown != "off" => {
                        self.hidden_line_numbers = Some(shown);
                        "off"
                    }
                    _ => self.hidden_line_numbers.take().unwrap_or("on"),
                };
                self.set_setting(key, next, cx);
            }
            EditorCommand::ToggleOriginalRequest => self.state.update(cx, |state, cx| {
                if let Some(chat_id) = state.editor_chat().map(|(chat, _)| chat.to_owned()) {
                    state.toggle_pinned_request(&chat_id, cx);
                }
            }),
            EditorCommand::ToggleBreadcrumbs => self.flip_setting("breadcrumbs.enabled", cx),
            EditorCommand::ToggleInlineView => {
                if let Some(diff) = self.active_diff_view(cx) {
                    diff.update(cx, |diff, cx| diff.toggle_side_by_side(cx));
                }
            }
            EditorCommand::KeyboardShortcuts => self.state.update(cx, |state, cx| {
                state.open_settings_section(SettingsSection::Shortcuts, cx);
            }),
            EditorCommand::CustomizeLayout => self.state.update(cx, |state, cx| {
                state.overlay = Some(ActiveOverlay::CustomizeLayout);
                cx.notify();
            }),
            EditorCommand::LargerCode => self.change_font_size(true, cx),
            EditorCommand::SmallerCode => self.change_font_size(false, cx),
        }
    }

    pub(crate) fn return_to_text(&self, cx: &mut Context<Self>) {
        self.show_center(cx);
        self.state.update(cx, |state, cx| {
            state.ask_editor_focus();
            cx.notify();
        });
    }

    fn show_side_bar(&self, tab: EditorRailTab, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.show_editor_side_bar(tab, cx));
    }

    fn save_all(&self, cx: &mut Context<Self>) {
        let views = self.code_tabs.values();
        let documents: HashSet<_> = views
            .map(|(view, _)| view.read(cx).document.clone())
            .collect();
        let mut loaded = 0;
        for document in documents {
            document.update(cx, |document, cx| {
                if document.resource.is_untitled() {
                    return;
                }
                loaded += usize::from(document.dirty);
                if document.can_save() {
                    document.save_now(cx);
                }
            });
        }
        let waiting = self
            .state
            .read(cx)
            .unsaved_files()
            .count
            .saturating_sub(loaded);
        if waiting > 0 {
            let message = "Some unsaved files were not opened since Sage started. Open their tabs to save them.";
            toast(&self.state, message, true, cx);
        }
    }

    fn close_active_tabs_like(&mut self, which: ClosedTabs, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if let Some(tab_id) = state.active_editor_tab_id.clone() {
            self.close_tabs_like(which, state.active_editor_side(), &tab_id, cx);
        }
    }

    fn has_setting(&self, key: &str, value: EditorValue, cx: &App) -> bool {
        self.state.read(cx).editor_settings.get(key) == Some(&value)
    }

    fn set_setting(&self, key: &str, value: impl Into<Value>, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.save_editor_setting(key, value.into(), cx);
        });
    }

    fn flip_setting(&self, key: &str, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.toggle_editor_option(key, cx));
    }

    fn change_font_size(&self, is_larger: bool, cx: &mut Context<Self>) {
        if let Some(next) = next_code_size(self.state.read(cx), is_larger) {
            self.set_setting(FONT_SIZE, next, cx);
        }
    }

    fn revert_active_file(&self, cx: &mut Context<Self>) {
        if let Some(code) = self.active_code_view(cx) {
            self.show_center(cx);
            let document = code.read(cx).document.clone();
            document.update(cx, |document, cx| document.ask_to_revert(true, cx));
        }
    }

    pub(crate) fn search_in_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_side_bar(EditorRailTab::Search, cx);
        self.rail
            .update(cx, |rail, cx| rail.search.focus_input(window, cx));
    }
}

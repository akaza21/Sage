//! Editor tab lifecycle, dirty-close confirmation, and active-tab view instantiation.

use gpui::{AnyElement, Context, Window, prelude::*};
use sage_ui_model::EditorReviewIntent;

use crate::settings::SettingsView;
use crate::state::{EditorTab, EditorTabKind};
use crate::theme::SagePalette;

use super::EditorView;
use super::code_tab::{CodeTabEvent, CodeTabView};
use super::diff_tab::DiffTabView;
use super::image_tab::{ImageTabView, image_format_for_path};
use super::rail_search_model::SearchJumpTarget;
use super::status_bar::{ActiveTabMeta, render_empty_state};

impl EditorView {
    pub(super) fn select_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        if let Some((view, _)) = self.code_tabs.get(&tab_id) {
            self.active_line_col = view.read(cx).cursor_line_col();
        }
        self.state.update(cx, |st, cx| {
            let diff_resource =
                st.editor_tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .and_then(|t| match &t.kind {
                        EditorTabKind::Diff { resource, .. } => Some(resource.clone()),
                        EditorTabKind::File { .. } | EditorTabKind::Settings => None,
                    });
            st.active_editor_tab_id = Some(tab_id);
            if let Some(resource) = diff_resource
                && st.editor_review.session.is_some()
            {
                st.dispatch_review_intent(
                    EditorReviewIntent::SetActiveResource {
                        active_resource: Some(resource),
                    },
                    cx,
                );
            } else {
                cx.notify();
            }
        });
    }

    /// Outline jump: moves the File tab's cursor to `line`; from a Diff tab (no cursor), opens
    /// the resource's File tab at `line`.
    pub(super) fn jump_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let st = self.state.read(cx);
        let active = st.active_editor_tab_id.as_deref();
        let diff_target = st
            .editor_tabs
            .iter()
            .find(|t| Some(t.id.as_str()) == active && matches!(t.kind, EditorTabKind::Diff { .. }))
            .and_then(|t| t.kind.project_resource())
            .map(|(pid, res)| (pid.to_owned(), res.clone()));
        let Some((project_id, resource)) = diff_target else {
            self.pending_jump = Some(SearchJumpTarget { line, query: None });
            cx.notify();
            return;
        };
        self.state.update(cx, |st, cx| {
            if st.open_file_tab_for_project(project_id, resource.clone(), cx) {
                st.editor_pending_line = Some((resource, line));
            }
        });
    }

    pub(super) fn request_close_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        let is_dirty_file =
            self.state.read(cx).editor_tabs.iter().any(|t| {
                t.id == tab_id && matches!(t.kind, EditorTabKind::File { dirty: true, .. })
            });
        if is_dirty_file {
            self.confirm_close_tab = Some(tab_id.clone());
            self.state.update(cx, |st, cx| {
                st.active_editor_tab_id = Some(tab_id);
                cx.notify();
            });
            cx.notify();
        } else {
            if self.confirm_close_tab.as_deref() == Some(tab_id.as_str()) {
                self.confirm_close_tab = None;
            }
            self.state
                .update(cx, |st, cx| st.close_editor_tab(&tab_id, cx));
        }
    }

    pub(super) fn confirm_save_and_close(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        self.confirm_close_tab = None;
        if let Some(view) = self.code_tabs.get(tab_id).map(|(v, _)| v.clone()) {
            view.update(cx, |tab, cx| tab.save_and_close(cx));
        } else {
            self.state
                .update(cx, |st, cx| st.close_editor_tab(tab_id, cx));
        }
        cx.notify();
    }

    pub(super) fn confirm_discard_and_close(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        self.confirm_close_tab = None;
        if let Some(view) = self.code_tabs.get(tab_id).map(|(v, _)| v.clone()) {
            view.update(cx, |tab, cx| tab.discard_and_close(cx));
        } else {
            self.state
                .update(cx, |st, cx| st.close_editor_tab(tab_id, cx));
        }
        cx.notify();
    }

    pub(super) fn active_tab_element(
        &mut self,
        active_tab: Option<EditorTab>,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, ActiveTabMeta) {
        let Some(tab) = active_tab else {
            self.pending_jump = None;
            return (
                render_empty_state(&self.state, palette, cx),
                ActiveTabMeta::default(),
            );
        };
        let state = self.state.clone();
        match tab.kind {
            EditorTabKind::File {
                project_id,
                resource,
                ..
            } => {
                if let Some(format) = image_format_for_path(&resource.relative_path) {
                    self.pending_jump = None;
                    let view = self
                        .image_tabs
                        .entry(tab.id)
                        .or_insert_with(|| {
                            cx.new(|cx| ImageTabView::new(state, project_id, resource, format, cx))
                        })
                        .clone();
                    return (
                        view.into_any_element(),
                        ActiveTabMeta {
                            language: Some(format.extension()),
                            ..Default::default()
                        },
                    );
                }
                let tid = tab.id.clone();
                let view = if let Some((existing, _)) = self.code_tabs.get(&tab.id) {
                    existing.clone()
                } else {
                    let created = cx.new(|cx| {
                        CodeTabView::new(state, tid.clone(), project_id, resource, window, cx)
                    });
                    let sub_tid = tid.clone();
                    let sub = cx.subscribe(&created, move |this, _, ev: &CodeTabEvent, cx| {
                        let CodeTabEvent::CursorChanged(ln, col) = *ev;
                        if this.state.read(cx).active_editor_tab_id.as_deref()
                            == Some(sub_tid.as_str())
                        {
                            this.active_line_col = (ln, col);
                            cx.notify();
                        }
                    });
                    self.code_tabs.insert(tab.id, (created.clone(), sub));
                    created
                };
                if let Some(target) = self.pending_jump.take() {
                    view.update(cx, |code, cx| code.go_to_match(target, window, cx));
                }
                let meta = {
                    let v = view.read(cx);
                    ActiveTabMeta {
                        language: Some(v.language()),
                        line_ending: Some(v.line_ending_label()),
                        line_col: Some(v.cursor_line_col()),
                    }
                };
                (view.into_any_element(), meta)
            }
            EditorTabKind::Diff {
                project_id,
                resource,
                ..
            } => {
                self.pending_jump = None;
                let tid = tab.id.clone();
                let initial_scope = self
                    .pending_diff_scope
                    .take_if(|(id, _)| id == &tid)
                    .and_then(|(_, sc)| sc);
                let view = self
                    .diff_tabs
                    .entry(tab.id)
                    .or_insert_with(|| {
                        cx.new(|cx| {
                            DiffTabView::new(
                                state,
                                tid,
                                project_id,
                                resource,
                                initial_scope,
                                window,
                                cx,
                            )
                        })
                    })
                    .clone();
                (
                    view.into_any_element(),
                    ActiveTabMeta {
                        language: Some("diff"),
                        ..Default::default()
                    },
                )
            }
            EditorTabKind::Settings => {
                self.pending_jump = None;
                let view = self
                    .settings_view
                    .get_or_insert_with(|| cx.new(|cx| SettingsView::new(state, window, cx)))
                    .clone();
                (view.into_any_element(), ActiveTabMeta::default())
            }
        }
    }
}

//! Background Quick Open workspace index with cancellation on reopen/close.

use gpui::{Context, Entity, IntoElement, ParentElement as _, Styled as _, Task, div, px};
use gpui_component::{h_flex, v_flex};
use sage_domain::project::WorkspaceEntry;

use crate::file_icons::render_file_icon;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::overlay_parts::{empty_hint, palette_row_with_icon};
use super::overlays::OverlayHost;

pub(super) struct QuickOpenState {
    entries: Vec<WorkspaceEntry>,
    last_project_id: Option<String>,
    truncated: bool,
    loading: bool,
    /// Dropping this task cancels any in-flight walk when Quick Open closes or reopens.
    walk_task: Option<Task<()>>,
}

impl QuickOpenState {
    pub(super) fn new() -> Self {
        Self {
            entries: Vec::new(),
            last_project_id: None,
            truncated: false,
            loading: false,
            walk_task: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.walk_task = None;
        self.entries.clear();
        self.last_project_id = None;
        self.truncated = false;
        self.loading = false;
    }

    pub(super) fn spawn_index(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<OverlayHost>,
    ) {
        let snap = state.read(cx);
        let Some(project_id) = snap.active_project.as_ref().map(|p| p.id.clone()) else {
            self.clear();
            return;
        };
        let runtime = snap.runtime.clone();
        if self.last_project_id.as_deref() != Some(project_id.as_str()) {
            self.entries.clear();
            self.last_project_id = Some(project_id.clone());
        }
        self.truncated = false;
        self.loading = true;
        self.walk_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.list_workspace_files_bounded(&project_id) })
                .await;
            let _ = this.update(cx, |host, cx| {
                host.finish_quick_open_index(result, cx);
            });
        }));
    }

    pub(super) fn apply_index(
        &mut self,
        result: sage_core::error::AppResult<(Vec<WorkspaceEntry>, bool)>,
    ) {
        self.loading = false;
        self.walk_task = None;
        match result {
            Ok((entries, truncated)) => {
                self.entries = entries;
                self.truncated = truncated;
            }
            Err(_) => {
                self.entries.clear();
                self.truncated = true;
            }
        }
    }

    pub(super) fn filter(&self, query: &str) -> Vec<&WorkspaceEntry> {
        let needle = query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry
                        .resource
                        .relative_path
                        .to_lowercase()
                        .contains(&needle)
            })
            .take(60)
            .collect()
    }

    pub(super) fn render_body(
        &self,
        has_project: bool,
        query: &str,
        state: &Entity<WorkbenchState>,
        palette: SagePalette,
    ) -> gpui::AnyElement {
        let filtered = self.filter(query);
        if !has_project {
            return empty_hint("Open a project folder first to search files.", palette)
                .into_any_element();
        }
        if self.loading && self.entries.is_empty() {
            return h_flex()
                .px_3()
                .py_6()
                .gap(px(8.0))
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(palette.text_muted)
                .child(crate::loading::render_spinner(
                    "quick-open-index-spin",
                    crate::loading::SpinnerSize::Xs,
                    palette.text_muted,
                    true,
                ))
                .child("Indexing workspace files…")
                .into_any_element();
        }
        if filtered.is_empty() {
            return empty_hint("No matching files.", palette).into_any_element();
        }
        let mut list = v_flex()
            .gap(px(2.0))
            .children(filtered.into_iter().enumerate().map(|(ix, entry)| {
                let (resource, st) = (entry.resource.clone(), state.clone());
                palette_row_with_icon(
                    ("quick-open-row", ix),
                    render_file_icon(&entry.resource.relative_path, 14.0, &palette),
                    entry.name.clone(),
                    entry.resource.relative_path.clone(),
                    ix == 0,
                    palette,
                    move |_, _, cx| {
                        let res = resource.clone();
                        st.update(cx, |s, cx| {
                            s.overlay = None;
                            s.open_file_in_editor(res, cx);
                        });
                    },
                )
            }));
        if self.truncated {
            list = list.child(
                div()
                    .px_2p5()
                    .py_1()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("Showing first 5,000 indexed files (workspace cap reached)."),
            );
        }
        list.into_any_element()
    }
}

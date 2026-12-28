//! Virtualized Problems panel (`uniform_list`, capped at `MAX_PROBLEMS_ROWS = 500`),
//! severity/scope filters, and click-to-jump into `EditorView`.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Role, Task,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use lsp_types::{DiagnosticSeverity, Position};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_lsp::{DiagnosticCounts, canonical_uri_key, path_to_uri_in_roots};

use crate::editor::rail_search_model::SearchJumpTarget;
use crate::editor::symbols::lsp_bridge::{
    NO_REMOTE_LANGUAGE_TOOLS, ProblemRow, build_problem_rows, spawn_lsp_watcher,
};
use crate::runtime::{LspRuntime, MAX_GIT_CHANGES, ProblemScopeFilter, ProblemSeverityFilter};
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, ui_px};
use crate::ui::{Labeled as _, panel_icon_button, words};

#[derive(Debug, Clone)]
pub(crate) enum ProblemsEvent {
    Jump {
        project_id: String,
        resource: ResourceRef,
        position: Position,
    },
}

pub(crate) fn workspace_diagnostic_counts(state: &WorkbenchState) -> DiagnosticCounts {
    if state.active_host_id().is_remote() {
        return DiagnosticCounts {
            revision: state.runtime.lsp().diagnostics().revision(),
            ..Default::default()
        };
    }
    let Some(pid) = state.active_project.as_ref().map(|p| p.id.as_str()) else {
        return DiagnosticCounts {
            revision: state.runtime.lsp().diagnostics().revision(),
            ..Default::default()
        };
    };
    let roots: Vec<_> = state
        .workspace_roots(pid)
        .into_iter()
        .map(|(_, path)| path)
        .collect();
    let mode = LspRuntime::mode_from_editor_settings(&state.editor_settings);
    for root in &roots {
        state.runtime.lsp().sync_workspace_mode(root, mode);
    }
    state.runtime.lsp().cached_workspace_counts(&roots)
}

pub(crate) fn problem_badge_count(st: &WorkbenchState) -> usize {
    let c = workspace_diagnostic_counts(st);
    c.errors.saturating_add(c.warnings).min(MAX_GIT_CHANGES)
}

pub(crate) fn apply_problem_jump(
    st: &Entity<WorkbenchState>,
    ev: &ProblemsEvent,
    cx: &mut gpui::App,
) -> SearchJumpTarget {
    let ProblemsEvent::Jump {
        project_id,
        resource,
        position,
    } = ev;
    let (pid, res, position) = (project_id.clone(), resource.clone(), *position);
    st.update(cx, |s, cx| {
        if s.open_file_tab_for_project(pid, res.clone(), cx) {
            s.editor_pending_line = Some((res, Some(position)));
        }
    });
    position.into()
}

type ProblemsSig = (
    u64,
    Option<String>,
    Option<String>,
    ProblemSeverityFilter,
    ProblemScopeFilter,
);

pub(crate) struct ProblemsPanel {
    state: Entity<WorkbenchState>,
    focus_handle: FocusHandle,
    is_active: bool,
    dirty: bool,
    severity: ProblemSeverityFilter,
    scope: ProblemScopeFilter,
    rows: Vec<ProblemRow>,
    scroll: UniformListScrollHandle,
    last_sig: ProblemsSig,
    _lsp_watcher: Task<()>,
}

impl EventEmitter<ProblemsEvent> for ProblemsPanel {}

impl Focusable for ProblemsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ProblemsPanel {
    fn is_visible(&self, st: &WorkbenchState) -> bool {
        self.is_active && st.terminal_open && st.window_mode == WorkbenchWindowMode::Editor
    }

    pub(crate) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        let rt = state.read(cx).runtime.clone();
        let lsp_watcher = spawn_lsp_watcher(rt, cx, |p, _, _, _, cx| {
            if !p.is_visible(p.state.read(cx)) {
                p.dirty = true;
                return;
            }
            p.refresh(cx);
            cx.notify();
        });
        Self {
            state,
            focus_handle: cx.focus_handle(),
            is_active: false,
            dirty: false,
            severity: ProblemSeverityFilter::All,
            scope: ProblemScopeFilter::Workspace,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            last_sig: (
                u64::MAX,
                None,
                None,
                ProblemSeverityFilter::All,
                ProblemScopeFilter::Workspace,
            ),
            _lsp_watcher: lsp_watcher,
        }
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        let changed = std::mem::replace(&mut self.is_active, active) != active;
        if active && (self.refresh(cx) || changed) {
            cx.notify();
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        let st = self.state.read(cx);
        if !self.is_visible(st) {
            self.dirty = true;
            return false;
        }
        let was_dirty = std::mem::take(&mut self.dirty);
        let pid = st.active_project.as_ref().map(|p| p.id.clone());
        let cur_uri_key = active_file_uri_key(st);
        let sig = (
            st.runtime.lsp().diagnostics().revision(),
            pid.clone(),
            cur_uri_key.clone(),
            self.severity,
            self.scope,
        );
        if !was_dirty && self.last_sig == sig {
            return false;
        }
        self.last_sig = sig;
        self.rows = build_problem_rows(
            st,
            pid.as_deref(),
            cur_uri_key.as_deref(),
            self.severity,
            self.scope,
        );
        true
    }

    fn render_row(&self, idx: usize, pal: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.rows[idx];
        let (icon, col_c) = match row.stored.diagnostic.severity {
            Some(DiagnosticSeverity::ERROR) | None => (IconName::CircleX, pal.danger),
            Some(DiagnosticSeverity::WARNING) => (IconName::TriangleAlert, pal.warning),
            _ => (IconName::Info, pal.accent),
        };
        let pid = self
            .state
            .read(cx)
            .active_project
            .as_ref()
            .map(|p| p.id.clone());
        let (res, line, col) = (row.resource.clone(), row.line, row.col);
        let position = row.stored.diagnostic.range.start;
        let msg = single_line_message(&row.stored.diagnostic.message);
        h_flex()
            .id(("problem-row", idx))
            .debug_selector(move || format!("problem-row-{idx}"))
            .role(Role::Button)
            .labeled(format!("{msg} ({}:{line}:{col})", row.display_path))
            .w_full()
            .h(px(40.0))
            .overflow_hidden()
            .px(px(10.0))
            .py(px(4.0))
            .gap(px(8.0))
            .items_start()
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(move |r| r.bg(pal.row_hover))
            .on_click(cx.listener(move |_, _, _, cx| {
                if let (Some(project_id), Some(resource)) = (pid.clone(), res.clone()) {
                    cx.emit(ProblemsEvent::Jump {
                        project_id,
                        resource,
                        position,
                    });
                }
            }))
            .child(
                Icon::new(icon)
                    .size(px(13.0))
                    .mt(px(2.0))
                    .text_color(col_c)
                    .flex_shrink_0(),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(
                        words(12.5, pal.text_primary, msg)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis(),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .child(
                                words(
                                    11.0,
                                    pal.text_muted,
                                    format!("{}:{line}:{col}", row.display_path),
                                )
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                            )
                            .child(words(10.5, pal.text_dim, row.source_label).flex_shrink_0()),
                    ),
            )
            .into_any_element()
    }

    fn filter_pill(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        pal: SagePalette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(Role::Button)
            .labeled(label)
            .h(px(20.0))
            .px(px(7.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .text_size(ui_px(11.0))
            .cursor_pointer()
            .when(active, |el| {
                el.bg(pal.accent_surface).text_color(pal.accent_text)
            })
            .when(!active, |el| {
                el.text_color(pal.text_secondary)
                    .hover(move |s| s.bg(pal.row_hover).text_color(pal.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this);
                this.refresh(cx);
                cx.notify();
            }))
            .child(label)
            .into_any_element()
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let pal = self.state.read(cx).palette();
        let (sev, scope) = (self.severity, self.scope);
        let body = if self.rows.is_empty() {
            div()
                .p_3()
                .text_size(ui_px(12.0))
                .text_color(pal.text_muted)
                .child(if self.state.read(cx).active_host_id().is_remote() {
                    NO_REMOTE_LANGUAGE_TOOLS
                } else {
                    "No problems detected."
                })
                .into_any_element()
        } else {
            let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|i| this.render_row(i, pal, cx))
                    .collect::<Vec<_>>()
            });
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("problems-rows", self.rows.len(), rows)
                        .size_full()
                        .track_scroll(&self.scroll),
                )
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element()
        };
        let sevs = [
            ("problems-sev-all", "All", ProblemSeverityFilter::All),
            ("problems-sev-err", "Errors", ProblemSeverityFilter::Errors),
            (
                "problems-sev-warn",
                "Warnings",
                ProblemSeverityFilter::Warnings,
            ),
        ];
        let refresh_btn = panel_icon_button(
            "rail-problems-refresh",
            AssetIcon::RefreshCw,
            "Refresh problems",
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.last_sig.0 = u64::MAX;
            this.refresh(cx);
            cx.notify();
        }));
        let (scope_lbl, next_scope) = if scope == ProblemScopeFilter::Workspace {
            ("Workspace", ProblemScopeFilter::CurrentFile)
        } else {
            ("File", ProblemScopeFilter::Workspace)
        };
        let scope_btn = self.filter_pill(
            "problems-scope",
            scope_lbl,
            scope == ProblemScopeFilter::CurrentFile,
            pal,
            cx,
            move |p| p.scope = next_scope,
        );
        v_flex()
            .track_focus(&self.focus_handle)
            .debug_selector(|| "panel-problems".to_owned())
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .px(px(8.0))
                    .py(px(6.0))
                    .gap(px(4.0))
                    .flex_wrap()
                    .children(sevs.map(|(id, l, s)| {
                        self.filter_pill(id, l, sev == s, pal, cx, move |p| p.severity = s)
                    }))
                    .child(div().flex_1())
                    .child(scope_btn)
                    .child(refresh_btn),
            )
            .child(body)
    }
}

fn single_line_message(message: &str) -> String {
    message
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" — ")
}

fn active_file_uri_key(st: &WorkbenchState) -> Option<String> {
    let (pid, resource) = st.active_editor_file()?;
    let (root, path) = st.workspace_root_for_resource(pid, resource)?;
    Some(canonical_uri_key(
        &path_to_uri_in_roots(&path, &[&root]).ok()?,
    ))
}

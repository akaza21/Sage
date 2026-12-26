//! Virtualized Problems rail tab (`uniform_list`, capped at `MAX_PROBLEMS_ROWS = 500`),
//! severity/scope filters, and click-to-jump into `EditorView`.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Role, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use lsp_types::DiagnosticSeverity;
use sage_domain::resource::ResourceRef;
use sage_lsp::{
    DiagnosticCounts, DiagnosticSource, StoredDiagnostic, canonical_uri_key, path_to_uri,
};

use crate::editor::active_code::{workspace_root_for_resource, workspace_roots_for_state};
use crate::editor::rail_rows::{notice_text, pane_header};
use crate::editor::rail_search_model::SearchJumpTarget;
use crate::editor::symbols::lsp_bridge::spawn_lsp_watcher;
use crate::runtime::{
    MAX_GIT_CHANGES, ProblemScopeFilter, ProblemSeverityFilter, filter_diagnostics,
    resolve_problem_resource,
};
use crate::state::{EditorRailTab, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{panel_icon_button, words};

#[derive(Debug, Clone)]
pub(crate) enum ProblemsEvent {
    Jump {
        project_id: String,
        resource: ResourceRef,
        line: usize,
    },
}

struct ProblemRow {
    stored: StoredDiagnostic,
    display_path: String,
    resource: Option<ResourceRef>,
    line: usize,
    col: usize,
    source_label: &'static str,
}

pub(in crate::editor) fn workspace_diagnostic_counts(state: &WorkbenchState) -> DiagnosticCounts {
    let diag_store = state.runtime.lsp().diagnostics();
    let mut total = DiagnosticCounts {
        revision: diag_store.revision(),
        ..Default::default()
    };
    if let Some(pid) = state.active_project.as_ref().map(|p| p.id.as_str()) {
        for (_, root_path) in workspace_roots_for_state(state, pid) {
            let c = diag_store.counts(&root_path);
            total.errors = total.errors.saturating_add(c.errors);
            total.warnings = total.warnings.saturating_add(c.warnings);
        }
    }
    total
}

pub(super) fn problem_badge_count(st: &WorkbenchState) -> usize {
    let c = workspace_diagnostic_counts(st);
    c.errors.saturating_add(c.warnings).min(MAX_GIT_CHANGES)
}

pub(super) fn apply_problem_jump(
    st: &Entity<WorkbenchState>,
    ev: &ProblemsEvent,
    cx: &mut gpui::App,
) -> SearchJumpTarget {
    let ProblemsEvent::Jump {
        project_id,
        resource,
        line,
    } = ev;
    let (pid, res, line) = (project_id.clone(), resource.clone(), *line);
    st.update(cx, |s, cx| {
        if s.open_file_tab_for_project(pid, res.clone(), cx) {
            s.editor_pending_line = Some((res, Some(line)));
        }
    });
    SearchJumpTarget {
        line,
        ..Default::default()
    }
}

type ProblemsSig = (
    u64,
    Option<String>,
    Option<String>,
    ProblemSeverityFilter,
    ProblemScopeFilter,
);

pub(in crate::editor) struct ProblemsPanel {
    state: Entity<WorkbenchState>,
    pub(super) open: bool,
    last_rail_tab: EditorRailTab,
    severity: ProblemSeverityFilter,
    scope: ProblemScopeFilter,
    rows: Vec<ProblemRow>,
    scroll: UniformListScrollHandle,
    last_sig: ProblemsSig,
}

impl EventEmitter<ProblemsEvent> for ProblemsPanel {}

impl ProblemsPanel {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        last_rail_tab: EditorRailTab,
        cx: &mut Context<Self>,
    ) -> Self {
        let rt = state.read(cx).runtime.clone();
        spawn_lsp_watcher(rt, cx, |p, _, cx| {
            p.refresh(cx);
            cx.notify();
        });
        let mut panel = Self {
            state,
            open: false,
            last_rail_tab,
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
        };
        panel.refresh(cx);
        panel
    }

    pub(super) fn sync_rail_tab(&mut self, rail_tab: EditorRailTab) {
        if rail_tab != self.last_rail_tab {
            self.last_rail_tab = rail_tab;
            self.open = false;
        }
    }

    pub(super) fn set_open(&mut self, toggle: bool, cx: &mut Context<Self>) {
        let collapse = toggle && self.open && !self.state.read(cx).sidebar_collapsed;
        if !collapse {
            self.open = true;
            self.refresh(cx);
        }
        self.state.update(cx, |st, cx| {
            st.sidebar_collapsed = collapse;
            cx.notify();
        });
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let st = self.state.read(cx);
        let pid = st.active_project.as_ref().map(|p| p.id.clone());
        let cur_uri_key = active_file_uri_key(st);
        let sig = (
            st.runtime.lsp().diagnostics().revision(),
            pid.clone(),
            cur_uri_key.clone(),
            self.severity,
            self.scope,
        );
        if self.last_sig == sig {
            return;
        }
        self.last_sig = sig;
        let roots = pid
            .as_deref()
            .map(|p| workspace_roots_for_state(st, p))
            .unwrap_or_default();
        let store = st.runtime.lsp().diagnostics();
        let all: Vec<_> = roots
            .iter()
            .flat_map(|(_, r)| store.workspace_diagnostics(r))
            .collect();
        self.rows = filter_diagnostics(all, self.severity, self.scope, cur_uri_key.as_deref())
            .into_iter()
            .map(|stored| {
                let resource = resolve_problem_resource(&roots, &stored.uri);
                let display_path = resource
                    .as_ref()
                    .map(|r| st.disambiguated_resource_path(r))
                    .unwrap_or_else(|| stored.uri.as_str().to_owned());
                let line = stored.diagnostic.range.start.line as usize + 1;
                let col = stored.diagnostic.range.start.character as usize + 1;
                let source_label = match stored.source {
                    DiagnosticSource::Lsp(id) | DiagnosticSource::Lint(id) => id.id(),
                };
                ProblemRow {
                    stored,
                    display_path,
                    resource,
                    line,
                    col,
                    source_label,
                }
            })
            .collect();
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
        h_flex()
            .id(("problem-row", idx))
            .debug_selector(move || format!("problem-row-{idx}"))
            .role(Role::Button)
            .w_full()
            .min_h(px(36.0))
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
                        line,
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
                        words(
                            12.5,
                            pal.text_primary,
                            row.stored.diagnostic.message.clone(),
                        )
                        .truncate(),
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
            .h(px(20.0))
            .px(px(7.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .text_size(px(11.0))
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
            notice_text("No problems detected.".into(), pal.text_muted)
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
                    uniform_list("rail-problems-rows", self.rows.len(), rows)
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
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(4.0))
                    .justify_between()
                    .child(pane_header("rail-problems-header", "Problems", true, pal).mx_0())
                    .child(refresh_btn),
            )
            .child(
                h_flex()
                    .px(px(8.0))
                    .pb(px(6.0))
                    .gap(px(4.0))
                    .flex_wrap()
                    .children(sevs.map(|(id, l, s)| {
                        self.filter_pill(id, l, sev == s, pal, cx, move |p| p.severity = s)
                    }))
                    .child(div().flex_1())
                    .child(scope_btn),
            )
            .child(body)
    }
}

fn active_file_uri_key(st: &WorkbenchState) -> Option<String> {
    let (pid, resource) = st.active_editor_file()?;
    let (_, path) = workspace_root_for_resource(st, pid, resource)?;
    Some(canonical_uri_key(&path_to_uri(&path).ok()?))
}

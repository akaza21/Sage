//! GPUI <-> `sage-lsp` document sync stream, diagnostics squiggles,
//! overview ruler ticks, external definitions, and event watcher.

#[path = "lsp_bridge/completions.rs"]
pub(crate) mod completions;
#[path = "lsp_bridge/definitions.rs"]
pub(crate) mod definitions;
#[path = "lsp_bridge/providers.rs"]
mod providers;
#[path = "lsp_bridge/squiggles.rs"]
mod squiggles;
#[path = "lsp_bridge/status_menu.rs"]
pub(in crate::editor) mod status_menu;
#[path = "lsp_bridge/stream.rs"]
mod stream;
#[path = "lsp_bridge/stream_lifecycle.rs"]
mod stream_lifecycle;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, Context, Entity, Task};
use gpui_base::input::{
    EditorState, OverviewRulerDecoration, OverviewRulerDecorationCollection, OverviewRulerLane,
};
use gpui_component::Rope;
use lsp_types::DiagnosticSeverity;
use sage_domain::chat::WorkbenchWindowMode;
use sage_lsp::{CancelHandle, ServerKey};

pub(in crate::editor) use self::providers::answer_without_code_actions;
use self::providers::{attach_lsp_providers, clear_lsp_providers};
use self::squiggles::Squiggles;
pub(crate) use self::stream::{LspDocStream, LspDocSync};
use super::{DocumentSymbol, document_symbols, symbols_from_lsp};
use crate::editor::active_code::LspDocTarget;
use crate::runtime::{BackendRuntime, classify_lsp_event};
use crate::state::WorkbenchState;

pub(crate) type CodeTabStateSig = (u64, u64, u64, u8, u8, bool, bool, bool);

struct CancelOnDrop(CancelHandle);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(crate) async fn lsp_doc_symbols(
    rt: BackendRuntime,
    target: Option<(LspDocTarget, LspDocSync)>,
    text: Rope,
    path: String,
) -> Vec<DocumentSymbol> {
    if let Some((t, sync)) = target {
        let cancel = CancelHandle::new();
        let _guard = CancelOnDrop(cancel.clone());
        let mgr = Arc::clone(rt.lsp().manager());
        let task = rt.tokio_handle().spawn(async move {
            if !sync.flush_once_open().await {
                return Ok(None);
            }
            mgr.document_symbol(&t.workspace_root, t.server_id, &t.file_path, Some(&cancel))
                .await
        });
        if let Ok(Ok(Some(resp))) = task.await {
            let symbols = symbols_from_lsp(resp);
            if !symbols.is_empty() {
                return symbols;
            }
        }
    }
    document_symbols(&text.to_string(), &path)
}

pub(crate) struct ProblemRow {
    pub(crate) stored: sage_lsp::StoredDiagnostic,
    pub(crate) display_path: String,
    pub(crate) resource: Option<sage_domain::resource::ResourceRef>,
    pub(crate) line: usize,
    pub(crate) col: usize,
    pub(crate) source_label: &'static str,
}

pub(crate) const NO_REMOTE_LANGUAGE_TOOLS: &str =
    "Language tools do not work on remote projects yet.";

pub(crate) fn build_problem_rows(
    st: &WorkbenchState,
    pid: Option<&str>,
    cur_uri_key: Option<&str>,
    sev: crate::runtime::ProblemSeverityFilter,
    scope: crate::runtime::ProblemScopeFilter,
) -> Vec<ProblemRow> {
    if st.active_host_id().is_remote() {
        return Vec::new();
    }
    let roots = pid
        .map(|p| crate::editor::active_code::workspace_roots_for_state(st, p))
        .unwrap_or_default();
    let store = st.runtime.lsp().diagnostics();
    let all: Vec<_> = roots
        .iter()
        .flat_map(|(_, r)| store.workspace_diagnostics(r))
        .collect();
    crate::runtime::filter_diagnostics(all, sev, scope, cur_uri_key)
        .into_iter()
        .map(|stored| {
            let resource = crate::runtime::resolve_problem_resource(&roots, &stored.uri);
            let display_path = resource
                .as_ref()
                .map(|r| st.disambiguated_resource_path(r))
                .unwrap_or_else(|| stored.uri.as_str().to_owned());
            let line = stored.diagnostic.range.start.line as usize + 1;
            let col = stored.diagnostic.range.start.character as usize + 1;
            let source_label = match stored.source {
                sage_lsp::DiagnosticSource::Lsp(id) | sage_lsp::DiagnosticSource::Lint(id) => {
                    id.id()
                }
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
        .collect()
}

pub(crate) fn tab_state_sig(st: &WorkbenchState, tab_id: &str) -> CodeTabStateSig {
    (
        st.editor_settings_revision,
        st.git_revision,
        st.editor_save_revision,
        st.theme as u8,
        st.dark_preset as u8,
        st.editor_pending_line.is_some(),
        st.window_mode == WorkbenchWindowMode::Editor,
        st.is_tab_opened_again(tab_id),
    )
}

pub(crate) struct LspTabState {
    ruler: OverviewRulerDecorationCollection,
    attached: (u64, bool),
    drawn: (u64, (u64, u64)),
    squiggles: Squiggles,
}

impl LspTabState {
    pub(crate) fn new(ed: &mut EditorState, cx: &mut Context<EditorState>) -> Self {
        Self {
            ruler: ed.create_overview_ruler_decorations_collection(Vec::new(), cx),
            attached: (0, false),
            drawn: (u64::MAX, (0, 0)),
            squiggles: Squiggles::default(),
        }
    }
}

pub(crate) fn spawn_lsp_watcher<T: 'static>(
    rt: BackendRuntime,
    cx: &mut Context<T>,
    on_event: impl Fn(&mut T, bool, &[ServerKey], &[ServerKey], &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut rx = rt.lsp().subscribe();
        loop {
            let mut started = Vec::new();
            let mut stopped = Vec::new();
            let (mut sync, mut syms) = match rx.recv().await {
                Ok(ev) => classify_lsp_event(&ev, &mut started, &mut stopped),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    started.extend(
                        rt.lsp()
                            .snapshot()
                            .live_servers
                            .iter()
                            .map(|i| i.key.clone()),
                    );
                    (true, true)
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            loop {
                match rx.try_recv() {
                    Ok(more) => {
                        let (s, y) = classify_lsp_event(&more, &mut started, &mut stopped);
                        sync |= s;
                        syms |= y;
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                        sync = true;
                        syms = true;
                        started.extend(
                            rt.lsp()
                                .snapshot()
                                .live_servers
                                .iter()
                                .map(|i| i.key.clone()),
                        );
                    }
                    Err(_) => break,
                }
            }
            if sync
                && this
                    .update(cx, |v, cx| on_event(v, syms, &started, &stopped, cx))
                    .is_err()
            {
                break;
            }
        }
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "one editor's text, server and marks are brought together here"
)]
pub(crate) fn sync_editor_lsp_and_diagnostics(
    editor: &Entity<EditorState>,
    lsp_state: &mut LspTabState,
    target: Option<(LspDocTarget, LspDocSync)>,
    doc_gen: &Arc<AtomicU64>,
    plain: bool,
    text_stamp: (u64, u64),
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) {
    let gen_val = doc_gen.load(Ordering::Acquire);
    let (rt, pal) = {
        let st = state.read(cx);
        (st.runtime.clone(), st.palette())
    };
    let next = (rt.lsp().diagnostics().revision(), text_stamp);
    let is_attached =
        std::mem::replace(&mut lsp_state.attached, (gen_val, plain)) == (gen_val, plain);
    let drawn = std::mem::replace(&mut lsp_state.drawn, next);
    if is_attached && drawn == next {
        return;
    }
    let weak = state.downgrade();
    let squiggles = &mut lsp_state.squiggles;
    editor.update(cx, |ed, _| {
        let text = ed.text().clone();
        let is_placed = squiggles.follow_text(&text);
        if !is_attached || !is_placed || drawn.0 != next.0 {
            let stored = target.as_ref().map(|(t, _)| {
                let store = rt.lsp().diagnostics();
                store.file_diagnostics(&t.workspace_root, &t.uri)
            });
            squiggles.take(stored.unwrap_or_default());
        }
        if !is_attached {
            if let (false, Some((target, sync))) = (plain, target) {
                attach_lsp_providers(
                    ed.lsp_mut(),
                    rt,
                    sync,
                    target,
                    Arc::clone(doc_gen),
                    gen_val,
                    weak,
                );
            } else {
                clear_lsp_providers(ed.lsp_mut());
            }
        }
        if let Some(set) = ed.diagnostics_mut() {
            set.reset(&text);
            set.extend(squiggles.diagnostics());
        }
    });
    let marks: Vec<_> = squiggles
        .marks()
        .map(|(at, severity)| {
            let color = match severity {
                Some(DiagnosticSeverity::ERROR) | None => pal.danger,
                Some(DiagnosticSeverity::WARNING) => pal.warning,
                _ => pal.accent,
            };
            OverviewRulerDecoration::new(at)
                .with_lane(OverviewRulerLane::Right)
                .with_color(color)
        })
        .collect();
    if marks.is_empty() {
        lsp_state.ruler.clear(cx);
    } else {
        lsp_state.ruler.set(marks, cx);
    }
}

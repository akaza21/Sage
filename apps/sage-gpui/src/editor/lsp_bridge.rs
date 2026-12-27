//! GPUI <-> `sage-lsp` document sync stream, diagnostics squiggles,
//! overview ruler ticks, external definitions, and event watcher.

#[path = "lsp_bridge/completions.rs"]
pub(crate) mod completions;
#[path = "lsp_bridge/definitions.rs"]
pub(crate) mod definitions;
#[path = "lsp_bridge/providers.rs"]
mod providers;
#[path = "lsp_bridge/status_menu.rs"]
pub(in crate::editor) mod status_menu;
#[path = "lsp_bridge/stream.rs"]
mod stream;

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

use self::definitions::{utf16_position_to_offset, utf16_range_to_char_range};
use self::providers::{attach_lsp_providers, clear_lsp_providers};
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
    target: Option<LspDocTarget>,
    text: Rope,
    path: String,
) -> Vec<DocumentSymbol> {
    if let Some(t) = target {
        let cancel = CancelHandle::new();
        let _guard = CancelOnDrop(cancel.clone());
        let mgr = Arc::clone(rt.lsp().manager());
        let task = rt.tokio_handle().spawn(async move {
            mgr.document_symbol(&t.workspace_root, t.server_id, &t.file_path, Some(&cancel))
                .await
        });
        if let Ok(Ok(Some(resp))) = task.await {
            return symbols_from_lsp(resp);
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
    applied: (u64, u64, bool),
}

impl LspTabState {
    pub(crate) fn new(ed: &mut EditorState, cx: &mut Context<EditorState>) -> Self {
        Self {
            ruler: ed.create_overview_ruler_decorations_collection(Vec::new(), cx),
            applied: (0, u64::MAX, false),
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
                    started.extend(rt.lsp().live_servers_sync().into_iter().map(|i| i.key));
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
                        started.extend(rt.lsp().live_servers_sync().into_iter().map(|i| i.key));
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

pub(crate) fn sync_editor_lsp_and_diagnostics(
    editor: &Entity<EditorState>,
    lsp_state: &mut LspTabState,
    target: Option<(LspDocTarget, LspDocSync)>,
    doc_gen: &Arc<AtomicU64>,
    plain: bool,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) {
    let gen_val = doc_gen.load(Ordering::Acquire);
    let (rt, pal) = {
        let st = state.read(cx);
        (st.runtime.clone(), st.palette())
    };
    let next = (gen_val, rt.lsp().diagnostics().revision(), plain);
    if lsp_state.applied == next {
        return;
    }
    let changed = (lsp_state.applied.0, lsp_state.applied.2) != (gen_val, plain);
    lsp_state.applied = next;
    let weak = state.downgrade();
    let diags = target.as_ref().map(|(t, _)| {
        rt.lsp()
            .diagnostics()
            .file_diagnostics(&t.workspace_root, &t.uri)
    });
    let marks = editor.update(cx, |ed, _| {
        if changed {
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
        let text = ed.text().clone();
        let slice = diags.as_deref().unwrap_or(&[]);
        if let Some(set) = ed.diagnostics_mut() {
            set.reset(&text);
            set.extend(slice.iter().map(|i| {
                let mut d = i.diagnostic.clone();
                d.range = utf16_range_to_char_range(&text, d.range);
                d
            }));
        }
        (!slice.is_empty()).then(|| {
            slice
                .iter()
                .map(|i| {
                    let s = utf16_position_to_offset(&text, &i.diagnostic.range.start);
                    let e = utf16_position_to_offset(&text, &i.diagnostic.range.end).max(s);
                    let c = match i.diagnostic.severity {
                        Some(DiagnosticSeverity::ERROR) | None => pal.danger,
                        Some(DiagnosticSeverity::WARNING) => pal.warning,
                        _ => pal.accent,
                    };
                    OverviewRulerDecoration::new(s..e)
                        .with_lane(OverviewRulerLane::Right)
                        .with_color(c)
                })
                .collect()
        })
    });
    match marks {
        Some(marks) => lsp_state.ruler.set(marks, cx),
        None => lsp_state.ruler.clear(cx),
    }
}

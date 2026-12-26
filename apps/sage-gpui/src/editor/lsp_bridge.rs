//! GPUI <-> `sage-lsp` document sync stream, diagnostics squiggles,
//! overview ruler ticks, external definitions, and event watcher.

#[path = "lsp_bridge/definitions.rs"]
pub(crate) mod definitions;
#[path = "lsp_bridge/status_menu.rs"]
pub(in crate::editor) mod status_menu;
#[path = "lsp_bridge/stream.rs"]
mod stream;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, Context, Entity, Task};
use gpui_base::input::{
    EditorState, OverviewRulerDecoration, OverviewRulerDecorationCollection, OverviewRulerLane,
    RopeExt as _,
};
use gpui_component::Rope;
use lsp_types::DiagnosticSeverity;
use sage_domain::chat::WorkbenchWindowMode;
use sage_lsp::{LspEvent, ServerKey};

pub(crate) use self::stream::LspDocStream;
use super::{DocumentSymbol, document_symbols, symbols_from_lsp};
use crate::editor::active_code::{LspDocTarget, attach_lsp_providers, clear_lsp_providers};
use crate::runtime::{BackendRuntime, LspRuntimeEvent, classify_lsp_event};
use crate::state::WorkbenchState;

pub(crate) type CodeTabStateSig = (u64, u64, u64, u8, u8, bool, bool, bool);

pub(crate) async fn lsp_doc_symbols(
    rt: BackendRuntime,
    target: Option<LspDocTarget>,
    text: Rope,
    path: String,
) -> Vec<DocumentSymbol> {
    if let Some(t) = target {
        let mgr = Arc::clone(rt.lsp().manager());
        if let Ok(Some(resp)) = rt.tokio_handle().block_on(mgr.document_symbol(
            &t.workspace_root,
            t.server_id,
            &t.file_path,
            None,
        )) {
            return symbols_from_lsp(resp);
        }
    }
    document_symbols(&text.to_string(), &path)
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
    on_sync: impl Fn(&mut T, bool, &[ServerKey], &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut rx = rt.lsp().subscribe();
        while let Ok(ev) = rx.recv().await {
            let mut stopped = Vec::new();
            let (mut sync, mut syms) = classify_lsp_event(&ev);
            if let LspRuntimeEvent::Lsp(LspEvent::ServerStopped { key }) = ev {
                stopped.push(key);
            }
            while let Ok(more) = rx.try_recv() {
                let (s, y) = classify_lsp_event(&more);
                sync |= s;
                syms |= y;
                if let LspRuntimeEvent::Lsp(LspEvent::ServerStopped { key }) = more {
                    stopped.push(key);
                }
            }
            if sync
                && this
                    .update(cx, |v, cx| on_sync(v, syms, &stopped, cx))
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
    target: Option<LspDocTarget>,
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
    let diags = target.as_ref().map(|t| {
        rt.lsp()
            .diagnostics()
            .file_diagnostics(&t.workspace_root, &t.uri)
    });
    let marks = editor.update(cx, |ed, _| {
        if changed {
            if let (false, Some(target)) = (plain, target) {
                attach_lsp_providers(ed.lsp_mut(), rt, target, Arc::clone(doc_gen), gen_val, weak);
            } else {
                clear_lsp_providers(ed.lsp_mut());
            }
        }
        let text = ed.text().clone();
        let slice = diags.as_deref().unwrap_or(&[]);
        if let Some(set) = ed.diagnostics_mut() {
            set.reset(&text);
            set.extend(slice.iter().map(|i| i.diagnostic.clone()));
        }
        (!slice.is_empty()).then(|| {
            slice
                .iter()
                .map(|i| {
                    let s = text.position_to_offset(&i.diagnostic.range.start);
                    let e = text.position_to_offset(&i.diagnostic.range.end).max(s);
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

//! GPUI <-> `sage-lsp` document sync stream, diagnostics squiggles,
//! overview ruler ticks, and event watcher.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, Context, Entity};
use gpui_base::input::{
    EditorState, OverviewRulerDecoration, OverviewRulerDecorationCollection, OverviewRulerLane,
    RopeExt as _,
};
use gpui_component::Rope;
use lsp_types::{DiagnosticSeverity, Range, TextDocumentSyncKind};
use sage_core::sync::lock;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_lsp::{DocumentChange, LSP_MAX_FILE_BYTES, LspActivationMode};

use super::{DocumentSymbol, document_symbols, symbols_from_lsp};
use crate::editor::active_code::{
    LspDocTarget, attach_lsp_providers, clear_lsp_providers, workspace_root_for_resource,
};
use crate::runtime::{BackendRuntime, classify_lsp_event};
use crate::state::WorkbenchState;

const CHANGE_DEBOUNCE: Duration = Duration::from_millis(150);
pub(crate) type CodeTabStateSig = (u64, u64, u64, u8, u8, bool, bool);

#[derive(Default)]
struct StreamInner {
    target: Option<LspDocTarget>,
    opened: bool,
    synced: Option<Rope>,
    pending: Option<Rope>,
}

pub(crate) struct LspDocStream {
    rt: BackendRuntime,
    pid: String,
    inner: Arc<Mutex<StreamInner>>,
    pending_task: Option<tokio::task::JoinHandle<()>>,
    seen_save_rev: u64,
    awaiting_save: bool,
}

impl Drop for LspDocStream {
    fn drop(&mut self) {
        self.close();
    }
}

impl LspDocStream {
    pub(crate) fn new(rt: BackendRuntime, pid: String, seen_save_rev: u64) -> Self {
        Self {
            rt,
            pid,
            inner: Arc::default(),
            pending_task: None,
            seen_save_rev,
            awaiting_save: false,
        }
    }

    pub(crate) fn target(&self) -> Option<LspDocTarget> {
        lock(&self.inner).target.clone()
    }

    pub(crate) fn mark_awaiting_save(&mut self) {
        self.awaiting_save = true;
    }

    pub(crate) fn check_saved(
        &mut self,
        st: &WorkbenchState,
        res: &ResourceRef,
        rope: &Rope,
        saving: bool,
        dirty: bool,
    ) {
        if st.editor_save_revision == self.seen_save_rev {
            return;
        }
        self.seen_save_rev = st.editor_save_revision;
        if self.awaiting_save && !saving && !dirty {
            self.awaiting_save = false;
            let (ws, fp) = workspace_root_for_resource(st, &self.pid, res).unzip();
            self.on_saved(ws, fp, rope);
        }
    }

    pub(crate) fn sync_loaded(
        &mut self,
        target: Option<LspDocTarget>,
        rope: &Rope,
        large: bool,
        user: bool,
    ) {
        if large || rope.len() > LSP_MAX_FILE_BYTES {
            self.close();
            lock(&self.inner).target = target;
            return;
        }
        let prev = lock(&self.inner).target.clone();
        if prev != target {
            self.close();
        }
        let Some(t) = target else {
            lock(&self.inner).target = None;
            return;
        };
        let open = {
            let mut st = lock(&self.inner);
            st.target = Some(t.clone());
            !(st.opened && prev.as_ref() == Some(&t))
        };
        if open {
            self.open_target(
                t,
                self.rt.lsp().mode_for_project(Some(&self.pid)),
                user,
                rope.clone(),
            );
        }
    }

    pub(crate) fn activate_if_needed(&mut self, rope: &Rope, large: bool) {
        if large || rope.len() > LSP_MAX_FILE_BYTES {
            return;
        }
        let (target, opened) = {
            let st = lock(&self.inner);
            (st.target.clone(), st.opened)
        };
        if let (Some(t), false) = (target, opened) {
            let m = self.rt.lsp().mode_for_project(Some(&self.pid));
            if m.allows_on_demand() {
                self.open_target(t, m, true, rope.clone());
            }
        }
    }

    fn open_target(&self, t: LspDocTarget, m: LspActivationMode, user: bool, rope: Rope) {
        let (mgr, inner) = (Arc::clone(self.rt.lsp().manager()), Arc::clone(&self.inner));
        self.rt.tokio_handle().spawn(async move {
            let ok = mgr
                .open_document(
                    &t.workspace_root,
                    t.server_id,
                    m,
                    user,
                    &t.file_path,
                    t.language_id,
                    rope.to_string(),
                )
                .await
                .is_ok();
            let mut st = lock(&inner);
            if ok && st.target.as_ref() == Some(&t) {
                (st.opened, st.synced) = (true, Some(rope));
            }
        });
    }

    pub(crate) fn on_edited(&mut self, rope: &Rope, large: bool) {
        if large || rope.len() > LSP_MAX_FILE_BYTES {
            return self.close();
        }
        if let Some(p) = self.pending_task.take() {
            p.abort();
        }
        let ok = {
            let mut s = lock(&self.inner);
            s.pending = Some(rope.clone());
            s.opened && s.target.is_some()
        };
        if !ok {
            return;
        }
        let (mgr, inner) = (Arc::clone(self.rt.lsp().manager()), Arc::clone(&self.inner));
        self.pending_task = Some(self.rt.tokio_handle().spawn(async move {
            tokio::time::sleep(CHANGE_DEBOUNCE).await;
            let (t, old_r, new_r) = {
                let mut st = lock(&inner);
                let (Some(n), Some(t), Some(o)) =
                    (st.pending.take(), st.target.clone(), st.synced.clone())
                else {
                    return;
                };
                if !st.opened || o == n {
                    return;
                }
                st.synced = Some(n.clone());
                (t, o, n)
            };
            let (or, nr) = diff_rope_byte_ranges(&old_r, &new_r);
            let range = Range::new(
                old_r.offset_to_position(or.start),
                old_r.offset_to_position(or.end),
            );
            let sync = mgr
                .live_servers()
                .await
                .into_iter()
                .find(|s| {
                    s.key.server_id == t.server_id && s.key.workspace_root == t.workspace_root
                })
                .map(|s| s.sync_kind);
            let ch = DocumentChange {
                range: Some(range),
                text: new_r.slice(nr).to_string(),
                full_text: (sync != Some(TextDocumentSyncKind::INCREMENTAL))
                    .then(|| new_r.to_string()),
            };
            let _ = mgr
                .change_document(&t.workspace_root, t.server_id, &t.file_path, ch)
                .await;
        }));
    }

    pub(crate) fn on_saved(&mut self, ws: Option<PathBuf>, fp: Option<PathBuf>, rope: &Rope) {
        if let Some(p) = self.pending_task.take() {
            p.abort();
        }
        let (opened, target) = {
            let st = lock(&self.inner);
            (st.opened, st.target.clone())
        };
        let (rt, pid) = (self.rt.clone(), self.pid.clone());
        let text = (rope.len() <= LSP_MAX_FILE_BYTES).then(|| rope.to_string());
        self.rt.tokio_handle().spawn(async move {
            if opened && let Some(t) = target {
                let _ = rt
                    .lsp()
                    .manager()
                    .save_document(&t.workspace_root, t.server_id, &t.file_path, text)
                    .await;
            }
            if let (Some(ws), Some(fp)) = (ws, fp) {
                rt.lsp().run_linters_on_save(Some(&pid), &ws, &fp).await;
            }
        });
    }

    pub(crate) fn close(&mut self) {
        if let Some(p) = self.pending_task.take() {
            p.abort();
        }
        let target = {
            let mut st = lock(&self.inner);
            (st.pending, st.synced) = (None, None);
            std::mem::take(&mut st.opened)
                .then(|| st.target.clone())
                .flatten()
        };
        if let Some(t) = target {
            let mgr = Arc::clone(self.rt.lsp().manager());
            self.rt.tokio_handle().spawn(async move {
                let _ = mgr
                    .close_document(&t.workspace_root, t.server_id, &t.file_path)
                    .await;
            });
        }
    }
}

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

pub(crate) fn tab_state_sig(st: &WorkbenchState) -> CodeTabStateSig {
    (
        st.editor_settings_revision,
        st.git_revision,
        st.editor_save_revision,
        st.theme as u8,
        st.dark_preset as u8,
        st.editor_pending_line.is_some(),
        st.window_mode == WorkbenchWindowMode::Editor,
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
    on_sync: impl Fn(&mut T, bool, &mut Context<T>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        let mut rx = rt.lsp().subscribe();
        while let Ok(ev) = rx.recv().await {
            let (mut sync, mut syms) = classify_lsp_event(&ev);
            while let Ok(more) = rx.try_recv() {
                let (s, y) = classify_lsp_event(&more);
                sync |= s;
                syms |= y;
            }
            if sync && this.update(cx, |v, cx| on_sync(v, syms, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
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

fn diff_rope_byte_ranges(
    old: &Rope,
    new: &Rope,
) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let start = old
        .floor_char_boundary(prefix)
        .min(new.floor_char_boundary(prefix));
    let (max_end, mut same_end) = ((old.len() - start).min(new.len() - start), 0usize);
    for (a, b) in old
        .chars_at(old.len())
        .reversed()
        .zip(new.chars_at(new.len()).reversed())
    {
        let len = a.len_utf8();
        if a != b || same_end + len > max_end {
            break;
        }
        same_end += len;
    }
    (start..old.len() - same_end, start..new.len() - same_end)
}

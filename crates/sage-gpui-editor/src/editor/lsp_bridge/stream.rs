//! Incremental LSP document edit stream, save notifications, and off-UI snapshot reuse (`#1404`).

use std::ops::Range as ByteRange;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_component::Rope;
use lsp_types::{Range, TextDocumentSyncKind};
use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_lsp::{DocumentChangeBatch, IncrementalEdit, LSP_MAX_FILE_BYTES, ServerKey};
use tokio::sync::Notify;

use super::definitions::offset_to_utf16_position;

use crate::editor::active_code::{LspDocTarget, workspace_root_for_resource};
use crate::editor::code_tab_follow::changed_ranges_rope;
use crate::editor::snapshot_cache::{
    CapturedDocumentRevision, materialize_rope_snapshot, rope_to_string,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;

const CHANGE_DEBOUNCE: Duration = Duration::from_millis(150);
const OPEN_WAIT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_QUEUED_INCREMENTAL_EDITS: usize = 128;

#[derive(Default)]
pub(super) enum PendingLspEdits {
    #[default]
    None,
    Exact(Vec<IncrementalEdit>),
    FallbackDiff,
}

#[derive(Default)]
pub(super) struct StreamInner {
    pub(super) target: Option<LspDocTarget>,
    pub(super) opened: bool,
    pub(super) opening: bool,
    pub(super) generation: u64,
    pub(super) synced: Option<Rope>,
    pub(super) pending: Option<Rope>,
    pub(super) pending_snapshot: Option<CapturedDocumentRevision>,
    pub(super) pending_edits: PendingLspEdits,
}

#[derive(Clone)]
pub(crate) struct LspDocSync {
    pub(super) rt: BackendRuntime,
    pub(super) inner: Arc<Mutex<StreamInner>>,
    pub(super) send_gate: Arc<tokio::sync::Mutex<()>>,
    pub(super) open_done: Arc<Notify>,
}

pub(crate) struct LspDocStream {
    pub(super) sync: LspDocSync,
    pub(super) pid: String,
    pending_task: Option<tokio::task::JoinHandle<()>>,
    seen_save_rev: u64,
    awaiting_save: bool,
}

impl LspDocSync {
    pub(super) fn flush_in_background(&self) {
        let sync = self.clone();
        self.rt
            .tokio_handle()
            .spawn(async move { sync.flush().await });
    }

    pub(crate) async fn flush_once_open(&self) -> bool {
        if self.is_opening_on_live_server() {
            let notified = self.open_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_opening_on_live_server() {
                let _ = tokio::time::timeout(OPEN_WAIT_TIMEOUT, notified).await;
            }
        }
        self.flush().await
    }

    pub(crate) async fn flush(&self) -> bool {
        let _guard = self.send_gate.lock().await;
        let (t, old_r, new_r, edits, snapshot) = {
            let mut st = lock(&self.inner);
            if !st.opened {
                return false;
            }
            let (Some(t), Some(o)) = (st.target.clone(), st.synced.clone()) else {
                return false;
            };
            let Some(n) = st.pending.take().filter(|n| *n != o) else {
                st.pending_snapshot = None;
                st.pending_edits = PendingLspEdits::None;
                return true;
            };
            let edits = std::mem::take(&mut st.pending_edits);
            let snapshot = st.pending_snapshot.take();
            st.synced = Some(n.clone());
            (t, o, n, edits, snapshot)
        };
        let key = ServerKey::new(&t.workspace_root, t.server_id);
        let mgr = self.rt.lsp().manager();
        let sync_info = match self.rt.lsp().server_sync_info(&key) {
            Some(info) => Some(info),
            None => mgr.server_sync_info(&t.workspace_root, t.server_id).await,
        };
        let is_incremental =
            sync_info.is_some_and(|info| info.sync_kind == TextDocumentSyncKind::INCREMENTAL);
        let ok = if is_incremental {
            let incremental = match edits {
                PendingLspEdits::Exact(list) if !list.is_empty() => list,
                _ => vec![fallback_incremental_edit(&old_r, &new_r)],
            };
            mgr.change_document_edits(
                &t.workspace_root,
                t.server_id,
                &t.file_path,
                DocumentChangeBatch::incremental(incremental),
            )
            .await
            .is_ok()
        } else {
            let full_text = snapshot
                .as_ref()
                .map(|snap| materialize_rope_snapshot(snap).to_string())
                .unwrap_or_else(|| rope_to_string(&new_r));
            mgr.change_document_edits(
                &t.workspace_root,
                t.server_id,
                &t.file_path,
                DocumentChangeBatch::full(full_text),
            )
            .await
            .is_ok()
        };
        if !ok {
            let mut st = lock(&self.inner);
            if st.target.as_ref() == Some(&t) {
                st.pending_edits = PendingLspEdits::FallbackDiff;
            }
        }
        ok
    }
}

fn fallback_incremental_edit(old_r: &Rope, new_r: &Rope) -> IncrementalEdit {
    let (or, nr) = changed_ranges_rope(old_r, new_r);
    let range = Range::new(
        offset_to_utf16_position(old_r, or.start),
        offset_to_utf16_position(old_r, or.end),
    );
    IncrementalEdit {
        range,
        text: new_r.slice(nr).to_string(),
    }
}

/// Coalesces an adjacent same-line pure insertion immediately following `prev` into one
/// `IncrementalEdit` using exact UTF-16 code-unit offsets (safe for astral characters).
fn try_coalesce_incremental_edit(list: &mut [IncrementalEdit], next: &IncrementalEdit) -> bool {
    let Some(prev) = list.last_mut() else {
        return false;
    };
    if next.range.start != next.range.end
        || prev.text.contains(['\n', '\r'])
        || next.text.contains(['\n', '\r'])
    {
        return false;
    }
    let prev_utf16_len = u32::try_from(prev.text.encode_utf16().count()).ok();
    let Some(after_char) = prev_utf16_len.and_then(|n| prev.range.start.character.checked_add(n))
    else {
        return false;
    };
    if next.range.start.line == prev.range.start.line && next.range.start.character == after_char {
        prev.text.push_str(&next.text);
        true
    } else {
        false
    }
}

impl Drop for LspDocStream {
    fn drop(&mut self) {
        self.close();
    }
}

impl LspDocStream {
    pub(crate) fn new(rt: BackendRuntime, pid: String, seen_save_rev: u64) -> Self {
        Self {
            sync: LspDocSync {
                rt,
                inner: Arc::default(),
                send_gate: Arc::default(),
                open_done: Arc::new(Notify::new()),
            },
            pid,
            pending_task: None,
            seen_save_rev,
            awaiting_save: false,
        }
    }

    pub(crate) fn sync(&self) -> LspDocSync {
        self.sync.clone()
    }

    pub(crate) fn is_active(&self) -> bool {
        let st = lock(&self.sync.inner);
        st.opened || st.opening
    }

    pub(super) fn stop_waiting(&mut self) {
        if let Some(waiting) = self.pending_task.take() {
            waiting.abort();
        }
    }

    pub(crate) fn target(&self) -> Option<LspDocTarget> {
        lock(&self.sync.inner).target.clone()
    }

    pub(crate) fn mark_awaiting_save(&mut self) {
        self.awaiting_save = true;
    }

    pub(crate) fn check_saved(
        &mut self,
        st: &WorkbenchState,
        res: &ResourceRef,
        rope: &Rope,
        snapshot: CapturedDocumentRevision,
        saving: bool,
        dirty: bool,
    ) {
        if st.editor_save_revision == self.seen_save_rev {
            return;
        }
        self.seen_save_rev = st.editor_save_revision;
        if self.awaiting_save && !saving && !dirty {
            self.awaiting_save = false;
            if st.active_host_id().is_remote()
                || self.sync.rt.host_for_project(&self.pid).is_remote()
            {
                return;
            }
            let (ws, fp) = workspace_root_for_resource(st, &self.pid, res).unzip();
            self.on_saved(ws, fp, rope, snapshot);
        }
    }

    pub(crate) fn on_edited(
        &mut self,
        old_rope: &Rope,
        new_rope: &Rope,
        ranges: Option<(ByteRange<usize>, ByteRange<usize>)>,
        snapshot: CapturedDocumentRevision,
        large: bool,
    ) {
        if self.sync.rt.host_for_project(&self.pid).is_remote() {
            self.close();
            lock(&self.sync.inner).target = None;
            return;
        }
        if large || new_rope.len() > LSP_MAX_FILE_BYTES {
            return self.close();
        }
        self.stop_waiting();
        let exact_edit = ranges.map(|(old_r, new_r)| IncrementalEdit {
            range: Range::new(
                offset_to_utf16_position(old_rope, old_r.start),
                offset_to_utf16_position(old_rope, old_r.end),
            ),
            text: new_rope.slice(new_r).to_string(),
        });
        let ok = {
            let mut s = lock(&self.sync.inner);
            s.pending = Some(new_rope.clone());
            s.pending_snapshot = Some(snapshot);
            if s.opened {
                match (&mut s.pending_edits, exact_edit) {
                    (PendingLspEdits::None, Some(edit)) => {
                        s.pending_edits = PendingLspEdits::Exact(vec![edit]);
                    }
                    (PendingLspEdits::Exact(list), Some(edit)) => {
                        if !try_coalesce_incremental_edit(list, &edit) {
                            if list.len() < MAX_QUEUED_INCREMENTAL_EDITS {
                                list.push(edit);
                            } else {
                                s.pending_edits = PendingLspEdits::FallbackDiff;
                            }
                        }
                    }
                    _ => s.pending_edits = PendingLspEdits::FallbackDiff,
                }
            } else {
                s.pending_edits = PendingLspEdits::FallbackDiff;
            }
            s.opened && s.target.is_some()
        };
        if !ok {
            return;
        }
        let sync = self.sync.clone();
        self.pending_task = Some(self.sync.rt.tokio_handle().spawn(async move {
            tokio::time::sleep(CHANGE_DEBOUNCE).await;
            sync.flush_in_background();
        }));
    }

    pub(crate) fn on_saved(
        &mut self,
        ws: Option<PathBuf>,
        fp: Option<PathBuf>,
        rope: &Rope,
        snapshot: CapturedDocumentRevision,
    ) {
        if self.sync.rt.host_for_project(&self.pid).is_remote() {
            return;
        }
        self.stop_waiting();
        let rope_len = rope.len();
        let (opened, target) = {
            let mut st = lock(&self.sync.inner);
            if rope_len <= LSP_MAX_FILE_BYTES
                && ((st.opened && (st.pending.is_some() || st.synced.as_ref() != Some(rope)))
                    || st.opening)
                && st.pending.as_ref() != Some(rope)
            {
                st.pending = Some(rope.clone());
                st.pending_snapshot = Some(snapshot.clone());
                st.pending_edits = PendingLspEdits::FallbackDiff;
            }
            (st.opened, st.target.clone())
        };
        let (sync, pid) = (self.sync.clone(), self.pid.clone());
        self.sync.rt.tokio_handle().spawn(async move {
            if opened && let Some(t) = target {
                sync.flush().await;
                let _guard = sync.send_gate.lock().await;
                let mgr = sync.rt.lsp().manager();
                if let Some(info) = mgr.server_sync_info(&t.workspace_root, t.server_id).await
                    && info.supports_did_save
                {
                    let text = (info.save_include_text && rope_len <= LSP_MAX_FILE_BYTES)
                        .then(|| materialize_rope_snapshot(&snapshot).to_string());
                    let _ = mgr
                        .save_document(&t.workspace_root, t.server_id, &t.file_path, text)
                        .await;
                }
            }
            if let (Some(ws), Some(fp)) = (ws, fp) {
                sync.rt
                    .lsp()
                    .run_linters_on_save(Some(&pid), &ws, &fp)
                    .await;
            }
        });
    }
}

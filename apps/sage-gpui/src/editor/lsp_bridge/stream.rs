use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_component::Rope;
use lsp_types::{Range, TextDocumentSyncKind};
use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_lsp::{DocumentChange, LSP_MAX_FILE_BYTES, LspActivationMode, ServerKey};

use super::definitions::offset_to_utf16_position;

use crate::editor::active_code::{LspDocTarget, workspace_root_for_resource};
use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

const CHANGE_DEBOUNCE: Duration = Duration::from_millis(150);

#[derive(Default)]
struct StreamInner {
    target: Option<LspDocTarget>,
    opened: bool,
    opening: bool,
    generation: u64,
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
        mode: LspActivationMode,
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
        if !mode.allows_on_demand() {
            self.close();
            lock(&self.inner).target = Some(t);
            return;
        }
        let open = {
            let mut st = lock(&self.inner);
            st.target = Some(t.clone());
            (user || mode.allows_auto_start())
                && !(st.opened && prev.as_ref() == Some(&t))
                && !st.opening
        };
        if open {
            self.open_target(t, mode, user, rope.clone());
        }
    }

    pub(crate) fn activate_if_needed(&mut self, rope: &Rope, large: bool, mode: LspActivationMode) {
        if large || rope.len() > LSP_MAX_FILE_BYTES || !mode.allows_on_demand() {
            return;
        }
        let (target, opened, opening) = {
            let st = lock(&self.inner);
            (st.target.clone(), st.opened, st.opening)
        };
        if let (Some(t), false, false) = (target, opened, opening) {
            self.open_target(t, mode, true, rope.clone());
        }
    }

    pub(crate) fn on_server_stopped(&mut self, key: &ServerKey) {
        let matches = lock(&self.inner)
            .target
            .as_ref()
            .is_some_and(|t| ServerKey::new(&t.workspace_root, t.server_id) == *key);
        if !matches {
            return;
        }
        if let Some(p) = self.pending_task.take() {
            p.abort();
        }
        let mut st = lock(&self.inner);
        st.opened = false;
        st.opening = false;
        st.synced = None;
        st.pending = None;
        st.generation = st.generation.wrapping_add(1);
    }

    fn open_target(&self, t: LspDocTarget, m: LspActivationMode, user: bool, rope: Rope) {
        let open_gen = {
            let mut st = lock(&self.inner);
            if st.opened || st.opening {
                return;
            }
            st.opening = true;
            st.generation
        };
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
            let stale = {
                let mut st = lock(&inner);
                if st.generation == open_gen && st.target.as_ref() == Some(&t) {
                    st.opening = false;
                    if ok {
                        (st.opened, st.synced) = (true, Some(rope));
                    }
                    false
                } else {
                    ok
                }
            };
            if stale {
                let _ = mgr
                    .close_document(&t.workspace_root, t.server_id, &t.file_path)
                    .await;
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
                offset_to_utf16_position(&old_r, or.start),
                offset_to_utf16_position(&old_r, or.end),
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
            st.opening = false;
            st.generation = st.generation.wrapping_add(1);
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

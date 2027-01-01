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
use crate::editor::code_tab_follow::changed_ranges_rope;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;

const CHANGE_DEBOUNCE: Duration = Duration::from_millis(150);
const OPEN_CHECKS: usize = 40;
const OPEN_CHECK_PAUSE: Duration = Duration::from_millis(25);

#[derive(Default)]
struct StreamInner {
    target: Option<LspDocTarget>,
    opened: bool,
    opening: bool,
    generation: u64,
    synced: Option<Rope>,
    pending: Option<Rope>,
}

#[derive(Clone)]
pub(crate) struct LspDocSync {
    rt: BackendRuntime,
    inner: Arc<Mutex<StreamInner>>,
    send_gate: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) struct LspDocStream {
    sync: LspDocSync,
    pid: String,
    pending_task: Option<tokio::task::JoinHandle<()>>,
    seen_save_rev: u64,
    awaiting_save: bool,
}

impl LspDocSync {
    fn flush_in_background(&self) {
        let sync = self.clone();
        self.rt
            .tokio_handle()
            .spawn(async move { sync.flush().await });
    }

    fn is_opening_on_live_server(&self) -> bool {
        let st = lock(&self.inner);
        let Some(target) = st.target.as_ref().filter(|_| st.opening) else {
            return false;
        };
        let key = ServerKey::new(&target.workspace_root, target.server_id);
        let live = self.rt.lsp().live_servers_sync();
        live.iter().any(|server| server.key == key)
    }

    pub(crate) async fn flush_once_open(&self) -> bool {
        for _ in 0..OPEN_CHECKS {
            if !self.is_opening_on_live_server() {
                break;
            }
            tokio::time::sleep(OPEN_CHECK_PAUSE).await;
        }
        self.flush().await
    }

    pub(crate) async fn flush(&self) -> bool {
        let _guard = self.send_gate.lock().await;
        let (t, old_r, new_r) = {
            let mut st = lock(&self.inner);
            if !st.opened {
                return false;
            }
            let (Some(t), Some(o)) = (st.target.clone(), st.synced.clone()) else {
                return false;
            };
            let Some(n) = st.pending.take().filter(|n| *n != o) else {
                return true;
            };
            st.synced = Some(n.clone());
            (t, o, n)
        };
        let (or, nr) = changed_ranges_rope(&old_r, &new_r);
        let range = Range::new(
            offset_to_utf16_position(&old_r, or.start),
            offset_to_utf16_position(&old_r, or.end),
        );
        let key = ServerKey::new(&t.workspace_root, t.server_id);
        let live = self.rt.lsp().live_servers_sync();
        let is_incremental = live
            .iter()
            .any(|s| s.key == key && s.sync_kind == TextDocumentSyncKind::INCREMENTAL);
        let ch = DocumentChange {
            range: Some(range),
            text: new_r.slice(nr).to_string(),
            full_text: (!is_incremental).then(|| new_r.to_string()),
        };
        self.rt
            .lsp()
            .manager()
            .change_document(&t.workspace_root, t.server_id, &t.file_path, ch)
            .await
            .is_ok()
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

    fn stop_waiting(&mut self) {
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
        if self.sync.rt.host_for_project(&self.pid).is_remote() {
            self.close();
            lock(&self.sync.inner).target = None;
            return;
        }
        if large || rope.len() > LSP_MAX_FILE_BYTES {
            self.close();
            lock(&self.sync.inner).target = target;
            return;
        }
        let prev = lock(&self.sync.inner).target.clone();
        if prev != target {
            self.close();
        }
        let Some(t) = target else {
            lock(&self.sync.inner).target = None;
            return;
        };
        self.sync
            .rt
            .lsp()
            .sync_workspace_mode(&t.workspace_root, mode);
        if !mode.allows_on_demand() {
            self.close();
            lock(&self.sync.inner).target = Some(t);
            return;
        }
        let key = ServerKey::new(&t.workspace_root, t.server_id);
        let lsp = self.sync.rt.lsp();
        let server_live = lsp.live_servers_sync().iter().any(|info| info.key == key);
        if !server_live {
            lsp.refresh_installed_for(&t.workspace_root, t.server_id);
        }
        let (open, reload_sync) = {
            let mut st = lock(&self.sync.inner);
            st.target = Some(t.clone());
            let same = prev.as_ref() == Some(&t);
            let open = (user || mode.allows_auto_start() || server_live)
                && !(st.opened && same)
                && !st.opening;
            let reload_sync = same
                && ((st.opened && (st.pending.is_some() || st.synced.as_ref() != Some(rope)))
                    || st.opening);
            if reload_sync {
                st.pending = Some(rope.clone());
            }
            (open, reload_sync)
        };
        if open {
            self.open_target(t, mode, user, rope.clone());
        } else if reload_sync {
            self.stop_waiting();
            self.sync.flush_in_background();
        }
    }

    pub(crate) fn on_server_started(
        &mut self,
        started: &[ServerKey],
        text: &Rope,
        plain: bool,
        mode: LspActivationMode,
    ) {
        if plain || text.len() > LSP_MAX_FILE_BYTES || !mode.allows_on_demand() {
            return;
        }
        let (target, opened, opening) = {
            let st = lock(&self.sync.inner);
            let matches = st
                .target
                .as_ref()
                .is_some_and(|t| started.contains(&ServerKey::new(&t.workspace_root, t.server_id)));
            if !matches {
                return;
            }
            (st.target.clone(), st.opened, st.opening)
        };
        if let (Some(t), false, false) = (target, opened, opening) {
            self.open_target(t, LspActivationMode::OnDemand, false, text.clone());
        }
    }

    pub(crate) fn on_server_stopped(&mut self, key: &ServerKey) {
        let matches = lock(&self.sync.inner)
            .target
            .as_ref()
            .is_some_and(|t| ServerKey::new(&t.workspace_root, t.server_id) == *key);
        if !matches {
            return;
        }
        self.stop_waiting();
        let mut st = lock(&self.sync.inner);
        st.opened = false;
        st.opening = false;
        st.synced = None;
        st.pending = None;
        st.generation = st.generation.wrapping_add(1);
    }

    fn open_target(&self, t: LspDocTarget, m: LspActivationMode, user: bool, rope: Rope) {
        let open_gen = {
            let mut st = lock(&self.sync.inner);
            if st.opened || st.opening {
                return;
            }
            st.opening = true;
            st.generation
        };
        let (mgr, sync) = (Arc::clone(self.sync.rt.lsp().manager()), self.sync.clone());
        self.sync.rt.tokio_handle().spawn(async move {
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
            let (stale, flush_pending) = {
                let mut st = lock(&sync.inner);
                if st.generation == open_gen && st.target.as_ref() == Some(&t) {
                    st.opening = false;
                    if ok {
                        let newer = st.pending.as_ref().is_some_and(|p| *p != rope);
                        if !newer {
                            st.pending = None;
                        }
                        (st.opened, st.synced) = (true, Some(rope));
                        (false, newer)
                    } else {
                        (false, false)
                    }
                } else {
                    (ok, false)
                }
            };
            if stale {
                let _ = mgr
                    .close_document(&t.workspace_root, t.server_id, &t.file_path)
                    .await;
            } else if flush_pending {
                sync.flush().await;
            }
        });
    }

    pub(crate) fn on_edited(&mut self, rope: &Rope, large: bool) {
        if self.sync.rt.host_for_project(&self.pid).is_remote() {
            self.close();
            lock(&self.sync.inner).target = None;
            return;
        }
        if large || rope.len() > LSP_MAX_FILE_BYTES {
            return self.close();
        }
        self.stop_waiting();
        let ok = {
            let mut s = lock(&self.sync.inner);
            s.pending = Some(rope.clone());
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

    pub(crate) fn on_saved(&mut self, ws: Option<PathBuf>, fp: Option<PathBuf>, rope: &Rope) {
        if self.sync.rt.host_for_project(&self.pid).is_remote() {
            return;
        }
        self.stop_waiting();
        let (opened, target) = {
            let mut st = lock(&self.sync.inner);
            if rope.len() <= LSP_MAX_FILE_BYTES
                && ((st.opened && (st.pending.is_some() || st.synced.as_ref() != Some(rope)))
                    || st.opening)
            {
                st.pending = Some(rope.clone());
            }
            (st.opened, st.target.clone())
        };
        let (sync, pid) = (self.sync.clone(), self.pid.clone());
        let text = (rope.len() <= LSP_MAX_FILE_BYTES).then(|| rope.to_string());
        self.sync.rt.tokio_handle().spawn(async move {
            if opened && let Some(t) = target {
                sync.flush().await;
                let _guard = sync.send_gate.lock().await;
                let _ = sync
                    .rt
                    .lsp()
                    .manager()
                    .save_document(&t.workspace_root, t.server_id, &t.file_path, text)
                    .await;
            }
            if let (Some(ws), Some(fp)) = (ws, fp) {
                sync.rt
                    .lsp()
                    .run_linters_on_save(Some(&pid), &ws, &fp)
                    .await;
            }
        });
    }

    pub(crate) fn close(&mut self) {
        self.stop_waiting();
        let target = {
            let mut st = lock(&self.sync.inner);
            st.opening = false;
            st.generation = st.generation.wrapping_add(1);
            (st.pending, st.synced) = (None, None);
            std::mem::take(&mut st.opened)
                .then(|| st.target.clone())
                .flatten()
        };
        if let Some(t) = target {
            let mgr = Arc::clone(self.sync.rt.lsp().manager());
            let send_gate = Arc::clone(&self.sync.send_gate);
            self.sync.rt.tokio_handle().spawn(async move {
                let _guard = send_gate.lock().await;
                let _ = mgr
                    .close_document(&t.workspace_root, t.server_id, &t.file_path)
                    .await;
            });
        }
    }
}

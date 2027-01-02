//! Open/close/restart lifecycle and startup probe coalescing for `LspDocStream` (`#1442`, `#1404`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui_component::Rope;
use sage_core::sync::lock;
use sage_lsp::{LSP_MAX_FILE_BYTES, LspActivationMode, ServerKey};

use crate::editor::active_code::LspDocTarget;
use crate::editor::snapshot_cache::{CapturedDocumentRevision, materialize_rope_snapshot};

use super::stream::{LspDocStream, LspDocSync, PendingLspEdits};

const REFRESH_COOLDOWN: Duration = Duration::from_secs(2);
const MAX_REFRESH_COOLDOWN_ENTRIES: usize = 64;

fn should_probe_installed(key: &ServerKey) -> bool {
    static RECENT: OnceLock<Mutex<HashMap<ServerKey, Instant>>> = OnceLock::new();
    let mut map = lock(RECENT.get_or_init(Mutex::default));
    let now = Instant::now();
    if map
        .get(key)
        .is_some_and(|last| now.saturating_duration_since(*last) < REFRESH_COOLDOWN)
    {
        return false;
    }
    if map.len() >= MAX_REFRESH_COOLDOWN_ENTRIES {
        map.retain(|_, ts| now.saturating_duration_since(*ts) < REFRESH_COOLDOWN);
        if map.len() >= MAX_REFRESH_COOLDOWN_ENTRIES {
            map.clear();
        }
    }
    map.insert(key.clone(), now);
    true
}

impl LspDocSync {
    pub(super) fn is_opening_on_live_server(&self) -> bool {
        let st = lock(&self.inner);
        let Some(target) = st.target.as_ref().filter(|_| st.opening) else {
            return false;
        };
        let key = ServerKey::new(&target.workspace_root, target.server_id);
        self.rt.lsp().is_server_live(&key)
    }
}

impl LspDocStream {
    pub(crate) fn sync_loaded(
        &mut self,
        target: Option<LspDocTarget>,
        rope: &Rope,
        snapshot: CapturedDocumentRevision,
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
        let server_live = lsp.is_server_live(&key);
        if !server_live && should_probe_installed(&key) {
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
                st.pending_snapshot = Some(snapshot.clone());
                st.pending_edits = PendingLspEdits::FallbackDiff;
            }
            (open, reload_sync)
        };
        if open {
            self.open_target(t, mode, user, rope.clone(), snapshot);
        } else if reload_sync {
            self.stop_waiting();
            self.sync.flush_in_background();
        }
    }

    pub(crate) fn on_server_started(
        &mut self,
        started: &[ServerKey],
        text: &Rope,
        snapshot: CapturedDocumentRevision,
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
            self.open_target(
                t,
                LspActivationMode::OnDemand,
                false,
                text.clone(),
                snapshot,
            );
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
        st.pending_snapshot = None;
        st.pending_edits = PendingLspEdits::None;
        st.generation = st.generation.wrapping_add(1);
        drop(st);
        self.sync.open_done.notify_waiters();
    }

    pub(super) fn open_target(
        &mut self,
        t: LspDocTarget,
        m: LspActivationMode,
        user: bool,
        rope: Rope,
        snapshot: CapturedDocumentRevision,
    ) {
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
            let text = materialize_rope_snapshot(&snapshot).to_string();
            let ok = mgr
                .open_document(
                    &t.workspace_root,
                    t.server_id,
                    m,
                    user,
                    &t.file_path,
                    t.language_id,
                    text,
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
                            st.pending_snapshot = None;
                            st.pending_edits = PendingLspEdits::None;
                        } else {
                            st.pending_edits = PendingLspEdits::FallbackDiff;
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
            sync.open_done.notify_waiters();
            if stale {
                let _guard = sync.send_gate.lock().await;
                let _ = mgr
                    .close_document(&t.workspace_root, t.server_id, &t.file_path)
                    .await;
            } else if flush_pending {
                sync.flush().await;
            }
        });
    }

    pub(crate) fn close(&mut self) {
        self.stop_waiting();
        let target = {
            let mut st = lock(&self.sync.inner);
            st.opening = false;
            st.generation = st.generation.wrapping_add(1);
            st.pending = None;
            st.synced = None;
            st.pending_snapshot = None;
            st.pending_edits = PendingLspEdits::None;
            std::mem::take(&mut st.opened)
                .then(|| st.target.clone())
                .flatten()
        };
        self.sync.open_done.notify_waiters();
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

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lsp_types::TextDocumentSyncKind;
use sage_core::sync::lock;
use tokio::sync::mpsc;

use crate::catalog::{ServerId, spec_for};
use crate::catalog_paths::resolve_binary;
use crate::client::{LspClient, PublishedDiagnostics};
use crate::diagnostics::DiagnosticSource;
use crate::error::{LspError, Result};
use crate::manager::LspManager;
use crate::manager_types::{
    Launch, LiveServerInfo, LspEvent, ServerEntry, ServerKey, ServerSyncInfo, finish_crashed_entry,
    finish_stopped_entry, rss_bytes_for_pid,
};
use crate::uri::{normalize_uri, workspace_root_key};

const DIAGNOSTICS_CHANNEL_CAPACITY: usize = 256;

impl LspManager {
    pub(crate) async fn stop_entry(&self, key: ServerKey, entry: ServerEntry) {
        finish_stopped_entry(
            key,
            entry,
            &self.state,
            &self.diagnostics,
            &self.lint_runner,
            &self.explicitly_started,
            &self.events_tx,
        )
        .await;
    }

    pub fn set_shown_workspaces(&self, roots: &[PathBuf]) {
        let shown = roots.iter().map(|root| workspace_root_key(root)).collect();
        let mut shown_workspaces = self
            .shown_workspaces
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *shown_workspaces = Some(shown);
        lock(&self.stopped_by_hand).clear();
    }

    pub(crate) fn is_shown(&self, key: &ServerKey) -> bool {
        let shown = self
            .shown_workspaces
            .read()
            .unwrap_or_else(|e| e.into_inner());
        shown
            .as_ref()
            .is_none_or(|shown| shown.contains(&key.workspace_key))
    }

    pub async fn reap_idle_servers(&self) -> usize {
        self.reap_idle_servers_with_pressure(false).await
    }

    /// Reaps idle or hidden language servers, tightening both editor-leave and
    /// idle-tab TTLs to at most [`crate::manager_types::PRESSURE_IDLE_TTL`] under
    /// sustained memory pressure while never stopping active visible servers
    /// with open documents.
    pub async fn reap_idle_servers_with_pressure(&self, under_memory_pressure: bool) -> usize {
        let leave_ttl = if under_memory_pressure {
            self.config
                .editor_leave_sleep_ttl
                .min(crate::manager_types::PRESSURE_IDLE_TTL)
        } else {
            self.config.editor_leave_sleep_ttl
        };
        let idle_ttl = if under_memory_pressure {
            self.config
                .last_tab_idle_ttl
                .min(crate::manager_types::PRESSURE_IDLE_TTL)
        } else {
            self.config.last_tab_idle_ttl
        };
        let to_stop: Vec<(ServerKey, ServerEntry)> = {
            let mut st = self.state.lock().await;
            for (key, entry) in &mut st.servers {
                entry.hidden_since =
                    (!self.is_shown(key)).then(|| entry.hidden_since.unwrap_or_else(Instant::now));
            }
            let editor_expired = self
                .left_editor_at()
                .is_some_and(|t| t.elapsed() >= leave_ttl);

            let expired_keys: Vec<ServerKey> = if editor_expired {
                st.servers.keys().cloned().collect()
            } else {
                st.servers
                    .iter()
                    .filter(|(_, entry)| {
                        let closed_at = entry
                            .last_tab_closed_at
                            .filter(|_| entry.open_docs.is_empty());
                        [closed_at, entry.hidden_since]
                            .into_iter()
                            .flatten()
                            .any(|t| t.elapsed() >= idle_ttl)
                    })
                    .map(|(k, _)| k.clone())
                    .collect()
            };

            let mut out = Vec::with_capacity(expired_keys.len());
            for key in expired_keys {
                if let Some(entry) = st.servers.remove(&key) {
                    out.push((key, entry));
                }
            }
            out
        };

        let count = to_stop.len();
        for (key, entry) in to_stop {
            self.stop_entry(key, entry).await;
        }
        self.prune_idle_spawn_gates();
        count
    }

    pub async fn shutdown_all(&self) {
        self.shutdown_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.lint_runner.cancel_all();
        let entries: Vec<(ServerKey, ServerEntry)> = {
            let mut st = self.state.lock().await;
            st.servers.drain().collect()
        };
        for (key, entry) in entries {
            self.stop_entry(key, entry).await;
        }
        self.prune_idle_spawn_gates();
    }

    pub async fn live_server_count(&self) -> usize {
        self.state.lock().await.servers.len()
    }

    pub async fn is_server_live(&self, workspace_root: &Path, server_id: ServerId) -> bool {
        let key = ServerKey::new(workspace_root, server_id);
        self.state
            .lock()
            .await
            .servers
            .get(&key)
            .is_some_and(|e| !e.client.is_closed())
    }

    /// Lightweight sync/save capability lookup with zero `sysinfo` process scans (#1404/#1442).
    pub async fn server_sync_info(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
    ) -> Option<ServerSyncInfo> {
        let key = ServerKey::new(workspace_root, server_id);
        let st = self.state.lock().await;
        let entry = st.servers.get(&key).filter(|e| !e.client.is_closed())?;
        let (supports_did_save, save_include_text) = entry.client.save_options();
        Some(ServerSyncInfo {
            sync_kind: entry.client.sync_kind(),
            supports_did_save,
            save_include_text,
        })
    }

    pub async fn server_rss_bytes(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
    ) -> Option<u64> {
        let key = ServerKey::new(workspace_root, server_id);
        let pid = self
            .state
            .lock()
            .await
            .servers
            .get(&key)
            .filter(|e| !e.client.is_closed())
            .and_then(|e| e.client.pid())?;
        rss_bytes_for_pid(pid)
    }

    pub async fn live_servers(&self) -> Vec<LiveServerInfo> {
        let snapshot: Vec<(
            ServerKey,
            Option<u32>,
            usize,
            TextDocumentSyncKind,
            bool,
            bool,
        )> = {
            let st = self.state.lock().await;
            st.servers
                .iter()
                .filter(|(_, e)| !e.client.is_closed())
                .map(|(k, e)| {
                    let (supports_did_save, save_include_text) = e.client.save_options();
                    (
                        k.clone(),
                        e.client.pid(),
                        e.open_docs.len(),
                        e.client.sync_kind(),
                        supports_did_save,
                        save_include_text,
                    )
                })
                .collect()
        };
        snapshot
            .into_iter()
            .map(
                |(key, pid, open_documents, sync_kind, supports_did_save, save_include_text)| {
                    LiveServerInfo {
                        key,
                        pid,
                        rss_bytes: pid.and_then(rss_bytes_for_pid),
                        open_documents,
                        sync_kind,
                        supports_did_save,
                        save_include_text,
                    }
                },
            )
            .collect()
    }

    pub(crate) async fn evict_lru_to_capacity_except(&self, keep: Option<&ServerKey>) {
        let max_live = self.config.max_live_servers.max(1);
        let limit = if keep.is_some() {
            max_live
        } else {
            max_live.saturating_sub(1)
        };
        loop {
            let evicted = {
                let mut st = self.state.lock().await;
                if st.servers.len() <= limit {
                    None
                } else {
                    let lru_key = st
                        .servers
                        .iter()
                        .filter(|(k, _)| keep != Some(*k))
                        .min_by_key(|(_, e)| e.last_used_seq)
                        .map(|(k, _)| k.clone());
                    lru_key.and_then(|k| st.servers.remove(&k).map(|e| (k, e)))
                }
            };
            let Some((evicted_key, evicted_entry)) = evicted else {
                break;
            };
            self.stop_entry(evicted_key, evicted_entry).await;
        }
    }

    pub(crate) async fn spawn_and_insert_entry(
        &self,
        key: &ServerKey,
        launch: Launch,
        project_allowed: bool,
        user_initiated: bool,
        start_shutdown_gen: u64,
    ) -> Result<Arc<LspClient>> {
        let (diag_tx, mut diag_rx) =
            mpsc::channel::<PublishedDiagnostics>(DIAGNOSTICS_CHANNEL_CAPACITY);
        let client = Arc::new(
            LspClient::start_and_initialize(
                &launch.program,
                &launch.args,
                &key.workspace_root,
                &launch.env,
                launch.options,
                Some(diag_tx),
            )
            .await?,
        );

        let store = Arc::clone(&self.diagnostics);
        let events_tx = self.events_tx.clone();
        let ws_root = key.workspace_root.clone();
        let server_id = key.server_id;
        let diag_forwarder = tokio::spawn(async move {
            while let Some(pub_diag) = diag_rx.recv().await {
                let norm = normalize_uri(&pub_diag.uri).unwrap_or(pub_diag.uri);
                let rev = store.replace_file_diagnostics(
                    &ws_root,
                    &norm,
                    DiagnosticSource::Lsp(server_id),
                    pub_diag.diagnostics,
                );
                let _ = events_tx.send(LspEvent::DiagnosticsUpdated {
                    workspace_root: ws_root.clone(),
                    uri: norm,
                    server_id,
                    revision: rev,
                });
            }
        });

        let weak_state = Arc::downgrade(&self.state);
        let watch_store = Arc::clone(&self.diagnostics);
        let watch_events = self.events_tx.clone();
        let watch_started = Arc::clone(&self.explicitly_started);
        let watch_key = key.clone();
        let watch_client = Arc::clone(&client);
        let crash_watcher = tokio::spawn(async move {
            watch_client.closed().await;
            let Some(state) = weak_state.upgrade() else {
                return;
            };
            let crashed = {
                let mut st = state.lock().await;
                if st
                    .servers
                    .get(&watch_key)
                    .is_some_and(|e| Arc::ptr_eq(&e.client, &watch_client))
                {
                    st.servers.remove(&watch_key)
                } else {
                    None
                }
            };
            if let Some(entry) = crashed {
                finish_crashed_entry(
                    watch_key,
                    entry,
                    &state,
                    &watch_store,
                    &watch_started,
                    &watch_events,
                    false,
                )
                .await;
            }
        });

        let seq = self.next_seq();
        let mut st = self.state.lock().await;
        if client.is_closed()
            || self.shutdown_gen.load(std::sync::atomic::Ordering::SeqCst) != start_shutdown_gen
        {
            drop(st);
            diag_forwarder.abort();
            crash_watcher.abort();
            client.shutdown().await;
            return Err(LspError::TransportClosed);
        }
        st.servers.insert(
            key.clone(),
            ServerEntry {
                client: Arc::clone(&client),
                project_allowed,
                hidden_since: None,
                last_used_seq: seq,
                open_docs: HashMap::new(),
                last_tab_closed_at: Some(Instant::now()),
                diag_forwarder,
                crash_watcher,
            },
        );
        drop(st);
        self.note_user_started(key, user_initiated);
        let _ = self
            .events_tx
            .send(LspEvent::ServerStarted { key: key.clone() });
        Ok(client)
    }

    pub(crate) fn resolve_launch(&self, server_id: ServerId) -> Result<Launch> {
        if self.is_server_disabled(server_id) {
            return Err(LspError::ServerDisabled {
                server: server_id.id(),
            });
        }
        if let Some(ov) = self
            .overrides
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&server_id)
            .cloned()
        {
            return Ok(Launch {
                program: ov.program,
                args: ov.args,
                env: Vec::new(),
                options: ov.init_options,
            });
        }
        let Some(program) = resolve_binary(server_id, self.config.paths.as_ref(), None) else {
            return Err(LspError::BinaryNotFound {
                server: server_id.id(),
            });
        };
        let args = spec_for(server_id)
            .lsp_args
            .iter()
            .map(OsString::from)
            .collect();
        Ok(Launch {
            program,
            args,
            env: Vec::new(),
            options: None,
        })
    }
}

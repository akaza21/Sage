use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use lsp_types::{TextDocumentSyncKind, Uri};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc};

use crate::catalog::{LspActivationMode, ServerId, resolve_binary, spec_for};
use crate::client::{LspClient, PublishedDiagnostics};
use crate::diagnostics::{DiagnosticSource, DiagnosticsStore};
use crate::error::{LspError, Result};
use crate::lint::LintRunner;
use crate::manager_types::{
    LSP_MAX_FILE_BYTES, LSP_MAX_LINE_BYTES, LiveServerInfo, LspEvent, LspManagerConfig, ServerKey,
    ServerOverride, rss_bytes_for_pid,
};
use crate::uri::normalize_uri;

const EVENT_CHANNEL_CAPACITY: usize = 256;
const DIAGNOSTICS_CHANNEL_CAPACITY: usize = 256;

pub(crate) struct OpenDoc {
    pub(crate) uri: Uri,
    pub(crate) ref_count: usize,
    pub(crate) version: i32,
}

pub(crate) struct ServerEntry {
    pub(crate) client: Arc<LspClient>,
    pub(crate) last_used_seq: u64,
    pub(crate) open_docs: HashMap<String, OpenDoc>,
    pub(crate) last_tab_closed_at: Option<Instant>,
    pub(crate) diag_forwarder: tokio::task::JoinHandle<()>,
}

pub(crate) struct ManagerState {
    pub(crate) servers: HashMap<ServerKey, ServerEntry>,
    pub(crate) editor_active: bool,
    pub(crate) editor_left_at: Option<Instant>,
}

pub struct LspManager {
    config: LspManagerConfig,
    overrides: RwLock<HashMap<ServerId, ServerOverride>>,
    disabled_servers: RwLock<HashSet<ServerId>>,
    pub(crate) state: AsyncMutex<ManagerState>,
    spawn_gate: AsyncMutex<()>,
    seq: AtomicU64,
    diagnostics: Arc<DiagnosticsStore>,
    lint_runner: Arc<LintRunner>,
    events_tx: broadcast::Sender<LspEvent>,
}

impl LspManager {
    pub fn new(mut config: LspManagerConfig) -> Self {
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let overrides = std::mem::take(&mut config.overrides);
        let disabled_servers = std::mem::take(&mut config.disabled_servers);
        Self {
            config,
            overrides: RwLock::new(overrides),
            disabled_servers: RwLock::new(disabled_servers),
            state: AsyncMutex::new(ManagerState {
                servers: HashMap::new(),
                editor_active: true,
                editor_left_at: None,
            }),
            spawn_gate: AsyncMutex::new(()),
            seq: AtomicU64::new(1),
            diagnostics: Arc::new(DiagnosticsStore::new()),
            lint_runner: Arc::new(LintRunner::new()),
            events_tx,
        }
    }

    pub fn set_server_override(
        &self,
        server_id: ServerId,
        override_cfg: Option<ServerOverride>,
        enabled: bool,
    ) {
        let mut overrides = self.overrides.write().unwrap_or_else(|e| e.into_inner());
        match override_cfg {
            Some(ov) => drop(overrides.insert(server_id, ov)),
            None => drop(overrides.remove(&server_id)),
        }
        let mut disabled = self
            .disabled_servers
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if enabled {
            disabled.remove(&server_id);
        } else {
            disabled.insert(server_id);
        }
    }

    pub fn clear_server_override(&self, server_id: ServerId) {
        self.set_server_override(server_id, None, true);
    }

    fn is_server_disabled(&self, server_id: ServerId) -> bool {
        self.disabled_servers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&server_id)
    }

    pub fn diagnostics(&self) -> &Arc<DiagnosticsStore> {
        &self.diagnostics
    }

    pub fn lint_runner(&self) -> &Arc<LintRunner> {
        &self.lint_runner
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LspEvent> {
        self.events_tx.subscribe()
    }

    pub fn admit_document(text: &str) -> Result<()> {
        if text.len() > LSP_MAX_FILE_BYTES {
            return Err(LspError::FileTooLarge {
                bytes: text.len(),
                limit: LSP_MAX_FILE_BYTES,
            });
        }
        for line in text.split('\n') {
            let line_len = line.trim_end_matches('\r').len();
            if line_len > LSP_MAX_LINE_BYTES {
                return Err(LspError::LineTooLong {
                    bytes: line_len,
                    limit: LSP_MAX_LINE_BYTES,
                });
            }
        }
        Ok(())
    }

    pub async fn set_editor_active(&self, active: bool) {
        let mut st = self.state.lock().await;
        st.editor_active = active;
        if active {
            st.editor_left_at = None;
        } else if st.editor_left_at.is_none() {
            st.editor_left_at = Some(Instant::now());
        }
    }

    pub async fn ensure_server(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        mode: LspActivationMode,
        user_initiated: bool,
    ) -> Result<ServerKey> {
        let key = ServerKey::new(workspace_root, server_id);
        let _ = self.get_or_spawn_client(&key, mode, user_initiated).await?;
        Ok(key)
    }

    pub async fn stop_server(&self, workspace_root: &Path, server_id: ServerId) -> Result<()> {
        let key = ServerKey::new(workspace_root, server_id);
        let entry = self.state.lock().await.servers.remove(&key);
        if let Some(entry) = entry {
            self.stop_entry(key, entry).await;
        }
        Ok(())
    }

    async fn stop_entry(&self, key: ServerKey, entry: ServerEntry) {
        entry.client.shutdown().await;
        entry.diag_forwarder.abort();
        let _ = self.events_tx.send(LspEvent::ServerStopped { key });
    }

    pub async fn reap_idle_servers(&self) -> usize {
        let to_stop: Vec<(ServerKey, ServerEntry)> = {
            let mut st = self.state.lock().await;
            let editor_expired = !st.editor_active
                && st
                    .editor_left_at
                    .is_some_and(|t| t.elapsed() >= self.config.editor_leave_sleep_ttl);

            let expired_keys: Vec<ServerKey> = if editor_expired {
                st.servers.keys().cloned().collect()
            } else {
                st.servers
                    .iter()
                    .filter(|(_, entry)| {
                        entry.open_docs.is_empty()
                            && entry
                                .last_tab_closed_at
                                .is_some_and(|t| t.elapsed() >= self.config.last_tab_idle_ttl)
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
        count
    }

    pub async fn shutdown_all(&self) {
        let entries: Vec<(ServerKey, ServerEntry)> = {
            let mut st = self.state.lock().await;
            st.servers.drain().collect()
        };
        for (key, entry) in entries {
            self.stop_entry(key, entry).await;
        }
    }

    pub async fn live_server_count(&self) -> usize {
        self.state.lock().await.servers.len()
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
            .and_then(|e| e.client.pid())?;
        rss_bytes_for_pid(pid)
    }

    pub async fn live_servers(&self) -> Vec<LiveServerInfo> {
        let snapshot: Vec<(ServerKey, Option<u32>, usize, TextDocumentSyncKind)> = {
            let st = self.state.lock().await;
            st.servers
                .iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.client.pid(),
                        e.open_docs.len(),
                        e.client.sync_kind(),
                    )
                })
                .collect()
        };
        snapshot
            .into_iter()
            .map(|(key, pid, open_documents, sync_kind)| LiveServerInfo {
                key,
                pid,
                rss_bytes: pid.and_then(rss_bytes_for_pid),
                open_documents,
                sync_kind,
            })
            .collect()
    }

    pub(crate) fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) async fn running_client(&self, key: &ServerKey) -> Result<Arc<LspClient>> {
        let mut st = self.state.lock().await;
        let seq = self.next_seq();
        let entry = st.servers.get_mut(key).ok_or(LspError::ServerNotRunning {
            server: key.server_id.id(),
        })?;
        entry.last_used_seq = seq;
        Ok(Arc::clone(&entry.client))
    }

    pub(crate) async fn get_or_spawn_client(
        &self,
        key: &ServerKey,
        mode: LspActivationMode,
        user_initiated: bool,
    ) -> Result<Arc<LspClient>> {
        {
            let mut st = self.state.lock().await;
            let seq = self.next_seq();
            if let Some(entry) = st.servers.get_mut(key) {
                entry.last_used_seq = seq;
                return Ok(Arc::clone(&entry.client));
            }
            if self.is_server_disabled(key.server_id) || !mode.allows_on_demand() {
                return Err(LspError::ServerDisabled {
                    server: key.server_id.id(),
                });
            }
            if !user_initiated && (!mode.allows_auto_start() || !st.editor_active) {
                return Err(LspError::ActivationRequired {
                    server: key.server_id.id(),
                });
            }
        }

        let _gate = self.spawn_gate.lock().await;
        {
            let mut st = self.state.lock().await;
            let seq = self.next_seq();
            if let Some(entry) = st.servers.get_mut(key) {
                entry.last_used_seq = seq;
                return Ok(Arc::clone(&entry.client));
            }
        }

        let (program, args, init_options) = self.resolve_launch(key.server_id)?;

        loop {
            let evicted = {
                let mut st = self.state.lock().await;
                if st.servers.len() < self.config.max_live_servers.max(1) {
                    None
                } else {
                    let lru_key = st
                        .servers
                        .iter()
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

        let (diag_tx, mut diag_rx) =
            mpsc::channel::<PublishedDiagnostics>(DIAGNOSTICS_CHANNEL_CAPACITY);
        let client = Arc::new(
            LspClient::start_and_initialize(
                &program,
                &args,
                &key.workspace_root,
                init_options,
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

        let seq = self.next_seq();
        let mut st = self.state.lock().await;
        st.servers.insert(
            key.clone(),
            ServerEntry {
                client: Arc::clone(&client),
                last_used_seq: seq,
                open_docs: HashMap::new(),
                last_tab_closed_at: Some(Instant::now()),
                diag_forwarder,
            },
        );
        let _ = self
            .events_tx
            .send(LspEvent::ServerStarted { key: key.clone() });
        Ok(client)
    }

    fn resolve_launch(
        &self,
        server_id: ServerId,
    ) -> Result<(PathBuf, Vec<OsString>, Option<Value>)> {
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
            return Ok((ov.program, ov.args, ov.init_options));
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
        Ok((program, args, None))
    }
}

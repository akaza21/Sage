use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use sage_core::sync::lock;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

use crate::catalog::{LspActivationMode, ServerId};
use crate::client::LspClient;
use crate::diagnostics::{DiagnosticSource, DiagnosticsStore};
use crate::error::{LspError, Result};
use crate::lint::LintRunner;
use crate::manager_types::{
    LSP_MAX_FILE_BYTES, LSP_MAX_LINE_BYTES, LspEvent, LspManagerConfig, ManagerState, ServerKey,
    ServerOverride, finish_crashed_entry,
};
use crate::project_code::{limit_launch, runs_project_code};
use crate::uri::workspace_root_key;

const EVENT_CHANNEL_CAPACITY: usize = 256;

pub struct LspManager {
    pub(crate) config: LspManagerConfig,
    pub(crate) overrides: RwLock<HashMap<ServerId, ServerOverride>>,
    disabled_servers: RwLock<HashSet<ServerId>>,
    pub(crate) project_opt_ins: RwLock<HashSet<ServerKey>>,
    pub(crate) shown_workspaces: RwLock<Option<HashSet<String>>>,
    pub(crate) explicitly_started: Arc<RwLock<HashSet<ServerKey>>>,
    pub(crate) stopped_by_hand: Mutex<HashSet<ServerKey>>,
    pub(crate) state: Arc<AsyncMutex<ManagerState>>,
    pub(crate) editor_left_at: RwLock<Option<Instant>>,
    pub(crate) spawn_gates: Mutex<HashMap<ServerKey, Arc<AsyncMutex<()>>>>,
    pub(crate) shutdown_gen: AtomicU64,
    seq: AtomicU64,
    pub(crate) diagnostics: Arc<DiagnosticsStore>,
    pub(crate) lint_runner: Arc<LintRunner>,
    pub(crate) events_tx: broadcast::Sender<LspEvent>,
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
            project_opt_ins: RwLock::new(HashSet::new()),
            shown_workspaces: RwLock::default(),
            explicitly_started: Arc::new(RwLock::new(HashSet::new())),
            stopped_by_hand: Mutex::default(),
            state: Arc::new(AsyncMutex::new(ManagerState {
                servers: HashMap::new(),
            })),
            editor_left_at: RwLock::default(),
            spawn_gates: Mutex::default(),
            shutdown_gen: AtomicU64::new(0),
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
        lock(&self.stopped_by_hand).retain(|key| key.server_id != server_id);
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
            drop(disabled);
            self.project_opt_ins
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|k| k.server_id != server_id);
            self.lint_runner.cancel_tool_everywhere(server_id);
            self.diagnostics
                .clear_source_everywhere(DiagnosticSource::Lint(server_id));
            self.diagnostics
                .clear_source_everywhere(DiagnosticSource::Lsp(server_id));
        }
    }

    pub fn clear_workspace_opt_ins_and_diagnostics(&self, workspace_root: &Path) {
        let ws_key = workspace_root_key(workspace_root);
        self.project_opt_ins
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k| k.workspace_key != ws_key);
        for &id in ServerId::ALL {
            self.lint_runner.cancel_workspace_tool(workspace_root, id);
            self.diagnostics
                .clear_source_for_workspace(workspace_root, DiagnosticSource::Lsp(id));
            self.diagnostics
                .clear_source_for_workspace(workspace_root, DiagnosticSource::Lint(id));
        }
    }

    pub fn clear_server_override(&self, server_id: ServerId) {
        self.set_server_override(server_id, None, true);
    }

    pub(crate) fn is_server_disabled(&self, server_id: ServerId) -> bool {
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

    pub fn set_editor_active(&self, active: bool) {
        let mut left_at = self
            .editor_left_at
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *left_at = (!active).then(|| left_at.unwrap_or_else(Instant::now));
    }

    pub(crate) fn left_editor_at(&self) -> Option<Instant> {
        *self
            .editor_left_at
            .read()
            .unwrap_or_else(|e| e.into_inner())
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

    pub fn keep_stopped(&self, key: ServerKey) {
        lock(&self.stopped_by_hand).insert(key);
    }

    pub async fn stop_server(&self, workspace_root: &Path, server_id: ServerId) -> Result<()> {
        self.lint_runner
            .cancel_workspace_tool(workspace_root, server_id);
        let key = ServerKey::new(workspace_root, server_id);
        let entry = self.state.lock().await.servers.remove(&key);
        if let Some(entry) = entry {
            self.stop_entry(key, entry).await;
        }
        self.prune_idle_spawn_gates();
        Ok(())
    }

    pub(crate) fn spawn_gate_for(&self, key: &ServerKey) -> Arc<AsyncMutex<()>> {
        let mut gates = lock(&self.spawn_gates);
        Arc::clone(
            gates
                .entry(key.clone())
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        )
    }

    pub(crate) fn prune_idle_spawn_gates(&self) {
        lock(&self.spawn_gates).retain(|_, gate| Arc::strong_count(gate) > 1);
    }

    pub(crate) fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn note_user_started(&self, key: &ServerKey, user_initiated: bool) {
        if user_initiated {
            lock(&self.stopped_by_hand).remove(key);
            self.explicitly_started
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key.clone());
        }
    }

    pub(crate) async fn running_client(&self, key: &ServerKey) -> Result<Arc<LspClient>> {
        let crashed = {
            let mut st = self.state.lock().await;
            let seq = self.next_seq();
            let entry = st.servers.get_mut(key).ok_or(LspError::ServerNotRunning {
                server: key.server_id.id(),
            })?;
            if !entry.client.is_closed() {
                entry.last_used_seq = seq;
                return Ok(Arc::clone(&entry.client));
            }
            st.servers.remove(key)
        };
        if let Some(entry) = crashed {
            finish_crashed_entry(
                key.clone(),
                entry,
                &self.state,
                &self.diagnostics,
                &self.explicitly_started,
                &self.events_tx,
                true,
            )
            .await;
        }
        Err(LspError::ServerNotRunning {
            server: key.server_id.id(),
        })
    }

    pub(crate) async fn get_or_spawn_client(
        &self,
        key: &ServerKey,
        mode: LspActivationMode,
        user_initiated: bool,
    ) -> Result<Arc<LspClient>> {
        if let Some(client) = self.take_live_or_evict_dead(key, user_initiated).await {
            return Ok(client);
        }
        if self.is_server_disabled(key.server_id) || !mode.allows_on_demand() {
            return Err(LspError::ServerDisabled {
                server: key.server_id.id(),
            });
        }
        let may_start_by_itself = mode.allows_auto_start()
            && self.left_editor_at().is_none()
            && self.is_shown(key)
            && !lock(&self.stopped_by_hand).contains(key);
        if !user_initiated && !may_start_by_itself {
            return Err(LspError::ActivationRequired {
                server: key.server_id.id(),
            });
        }
        let gate = self.spawn_gate_for(key);
        let _guard = gate.lock().await;
        if let Some(client) = self.take_live_or_evict_dead(key, user_initiated).await {
            return Ok(client);
        }
        let start_shutdown_gen = self.shutdown_gen.load(Ordering::SeqCst);
        let project_allowed = self.is_project_tool_enabled(&key.workspace_root, key.server_id);
        let mut launch = self.resolve_launch(key.server_id)?;
        if runs_project_code(key.server_id) && !project_allowed {
            limit_launch(&mut launch, key).await?;
        }
        self.evict_lru_to_capacity_except(None).await;
        let started = self
            .spawn_and_insert_entry(
                key,
                launch,
                project_allowed,
                user_initiated,
                start_shutdown_gen,
            )
            .await;
        match &started {
            Ok(_) => self.evict_lru_to_capacity_except(Some(key)).await,
            Err(err) => {
                let _ = self.events_tx.send(LspEvent::ServerNotStarted {
                    key: key.clone(),
                    reason: err.to_string(),
                    is_program_unusable: err.is_program_unusable(),
                });
            }
        }
        started
    }

    async fn take_live_or_evict_dead(
        &self,
        key: &ServerKey,
        user_initiated: bool,
    ) -> Option<Arc<LspClient>> {
        let project_allowed = self.is_project_tool_enabled(&key.workspace_root, key.server_id);
        let old = {
            let mut st = self.state.lock().await;
            let seq = self.next_seq();
            let entry = st.servers.get_mut(key)?;
            let is_as_allowed =
                entry.project_allowed == project_allowed || !runs_project_code(key.server_id);
            if !entry.client.is_closed() && is_as_allowed {
                entry.last_used_seq = seq;
                let client = Arc::clone(&entry.client);
                drop(st);
                self.note_user_started(key, user_initiated);
                return Some(client);
            }
            st.servers.remove(key)
        };
        if let Some(entry) = old {
            if !entry.client.is_closed() {
                self.stop_entry(key.clone(), entry).await;
                return None;
            }
            finish_crashed_entry(
                key.clone(),
                entry,
                &self.state,
                &self.diagnostics,
                &self.explicitly_started,
                &self.events_tx,
                true,
            )
            .await;
        }
        None
    }
}

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use lsp_types::{Range, TextDocumentSyncKind, Uri};
use serde_json::Value;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::sync::{Mutex as AsyncMutex, broadcast};

use crate::catalog::ServerId;
use crate::catalog_paths::LspPaths;
use crate::client::LspClient;
use crate::diagnostics::{DiagnosticSource, DiagnosticsStore};
use crate::lint::LintRunner;
use crate::uri::workspace_root_key;

pub const MAX_LIVE_LSP_SERVERS: usize = 3;
pub const LSP_MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const LSP_MAX_LINE_BYTES: usize = 10_000;
pub const EDITOR_LEAVE_SLEEP_TTL: Duration = Duration::from_secs(120);
pub const LAST_TAB_IDLE_TTL: Duration = Duration::from_secs(180);
pub const PRESSURE_IDLE_TTL: Duration = Duration::from_secs(30);

pub(crate) struct OpenDoc {
    pub(crate) uri: Uri,
    pub(crate) ref_count: usize,
    pub(crate) version: i32,
}

pub(crate) struct Launch {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<OsString>,
    pub(crate) env: Vec<(OsString, OsString)>,
    pub(crate) options: Option<Value>,
}

pub(crate) struct ServerEntry {
    pub(crate) client: std::sync::Arc<LspClient>,
    pub(crate) project_allowed: bool,
    pub(crate) hidden_since: Option<Instant>,
    pub(crate) last_used_seq: u64,
    pub(crate) open_docs: HashMap<String, OpenDoc>,
    pub(crate) last_tab_closed_at: Option<Instant>,
    pub(crate) diag_forwarder: tokio::task::JoinHandle<()>,
    pub(crate) crash_watcher: tokio::task::JoinHandle<()>,
}

impl Drop for ServerEntry {
    fn drop(&mut self) {
        self.diag_forwarder.abort();
        self.crash_watcher.abort();
    }
}

pub(crate) struct ManagerState {
    pub(crate) servers: HashMap<ServerKey, ServerEntry>,
}

pub(crate) async fn finish_stopped_entry(
    key: ServerKey,
    mut entry: ServerEntry,
    state: &AsyncMutex<ManagerState>,
    diagnostics: &DiagnosticsStore,
    lint_runner: &LintRunner,
    explicitly_started: &RwLock<HashSet<ServerKey>>,
    events_tx: &broadcast::Sender<LspEvent>,
) {
    entry.crash_watcher.abort();
    let _ = (&mut entry.crash_watcher).await;
    entry.diag_forwarder.abort();
    let _ = (&mut entry.diag_forwarder).await;
    let superseded = {
        let st = state.lock().await;
        st.servers
            .get(&key)
            .is_some_and(|cur| !std::sync::Arc::ptr_eq(&cur.client, &entry.client))
    };
    if !superseded {
        lint_runner.cancel_workspace_tool(&key.workspace_root, key.server_id);
        cleanup_entry_state(&key, &entry, diagnostics, explicitly_started);
        let _ = events_tx.send(LspEvent::ServerStopped { key });
    }
    entry.client.shutdown().await;
}

pub(crate) async fn finish_crashed_entry(
    key: ServerKey,
    mut entry: ServerEntry,
    state: &AsyncMutex<ManagerState>,
    diagnostics: &DiagnosticsStore,
    explicitly_started: &RwLock<HashSet<ServerKey>>,
    events_tx: &broadcast::Sender<LspEvent>,
    abort_watcher: bool,
) {
    if abort_watcher {
        entry.crash_watcher.abort();
        let _ = (&mut entry.crash_watcher).await;
    }
    entry.diag_forwarder.abort();
    let _ = (&mut entry.diag_forwarder).await;
    let superseded = {
        let st = state.lock().await;
        st.servers
            .get(&key)
            .is_some_and(|cur| !std::sync::Arc::ptr_eq(&cur.client, &entry.client))
    };
    if !superseded {
        cleanup_entry_state(&key, &entry, diagnostics, explicitly_started);
    }
    let message = format!("{} exited unexpectedly", key.server_id.display_name());
    let _ = events_tx.send(LspEvent::ServerError {
        key: key.clone(),
        message,
    });
    if !superseded {
        let _ = events_tx.send(LspEvent::ServerStopped { key });
    }
    entry.client.reap_after_crash().await;
}

fn cleanup_entry_state(
    key: &ServerKey,
    entry: &ServerEntry,
    diagnostics: &DiagnosticsStore,
    explicitly_started: &RwLock<HashSet<ServerKey>>,
) {
    explicitly_started
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(key);
    for doc in entry.open_docs.values() {
        diagnostics.set_file_open(&key.workspace_root, &doc.uri, false);
    }
    diagnostics
        .clear_source_for_workspace(&key.workspace_root, DiagnosticSource::Lsp(key.server_id));
    diagnostics
        .clear_source_for_workspace(&key.workspace_root, DiagnosticSource::Lint(key.server_id));
}

#[derive(Debug, Clone)]
pub struct ServerKey {
    pub workspace_key: String,
    pub workspace_root: PathBuf,
    pub server_id: ServerId,
}

impl ServerKey {
    pub fn new(workspace_root: &Path, server_id: ServerId) -> Self {
        Self {
            workspace_key: workspace_root_key(workspace_root),
            workspace_root: workspace_root.to_path_buf(),
            server_id,
        }
    }
}

impl PartialEq for ServerKey {
    fn eq(&self, other: &Self) -> bool {
        self.workspace_key == other.workspace_key && self.server_id == other.server_id
    }
}

impl Eq for ServerKey {}

impl Hash for ServerKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.workspace_key.hash(state);
        self.server_id.hash(state);
    }
}

#[derive(Debug, Clone)]
pub struct ServerOverride {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub init_options: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct LspManagerConfig {
    pub paths: Option<LspPaths>,
    pub max_live_servers: usize,
    pub editor_leave_sleep_ttl: Duration,
    pub last_tab_idle_ttl: Duration,
    pub overrides: HashMap<ServerId, ServerOverride>,
    pub disabled_servers: HashSet<ServerId>,
}

impl Default for LspManagerConfig {
    fn default() -> Self {
        Self {
            paths: None,
            max_live_servers: MAX_LIVE_LSP_SERVERS,
            editor_leave_sleep_ttl: EDITOR_LEAVE_SLEEP_TTL,
            last_tab_idle_ttl: LAST_TAB_IDLE_TTL,
            overrides: HashMap::new(),
            disabled_servers: HashSet::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DocumentChange {
    pub range: Option<Range>,
    pub text: String,
    pub full_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncrementalEdit {
    pub range: Range,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct DocumentChangeBatch {
    pub incremental_edits: Vec<IncrementalEdit>,
    pub full_text: Option<String>,
}

impl DocumentChangeBatch {
    pub fn incremental(edits: Vec<IncrementalEdit>) -> Self {
        Self {
            incremental_edits: edits,
            full_text: None,
        }
    }

    pub fn full(text: String) -> Self {
        Self {
            incremental_edits: Vec::new(),
            full_text: Some(text),
        }
    }

    pub fn incremental_with_fallback(
        edits: Vec<IncrementalEdit>,
        full_text: Option<String>,
    ) -> Self {
        Self {
            incremental_edits: edits,
            full_text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerSyncInfo {
    pub sync_kind: TextDocumentSyncKind,
    pub supports_did_save: bool,
    pub save_include_text: bool,
}

#[derive(Debug, Clone)]
pub struct LiveServerInfo {
    pub key: ServerKey,
    pub pid: Option<u32>,
    pub rss_bytes: Option<u64>,
    pub open_documents: usize,
    pub sync_kind: TextDocumentSyncKind,
    pub supports_did_save: bool,
    pub save_include_text: bool,
}

#[derive(Debug, Clone)]
pub enum LspEvent {
    DiagnosticsUpdated {
        workspace_root: PathBuf,
        uri: Uri,
        server_id: ServerId,
        revision: u64,
    },
    ServerStarted {
        key: ServerKey,
    },
    ServerNotStarted {
        key: ServerKey,
        reason: String,
        is_program_unusable: bool,
    },
    ServerStopped {
        key: ServerKey,
    },
    ServerError {
        key: ServerKey,
        message: String,
    },
}

pub(crate) fn rss_bytes_for_pid(pid: u32) -> Option<u64> {
    let target = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[target]),
        false,
        ProcessRefreshKind::nothing().with_memory(),
    );
    sys.process(target).map(sysinfo::Process::memory)
}

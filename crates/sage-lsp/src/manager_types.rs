use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use lsp_types::{Range, TextDocumentSyncKind, Uri};
use serde_json::Value;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::catalog::{LspPaths, ServerId};
use crate::uri::workspace_root_key;

pub const MAX_LIVE_LSP_SERVERS: usize = 3;
pub const LSP_MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const LSP_MAX_LINE_BYTES: usize = 10_000;
pub const EDITOR_LEAVE_SLEEP_TTL: Duration = Duration::from_secs(120);
pub const LAST_TAB_IDLE_TTL: Duration = Duration::from_secs(180);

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

#[derive(Debug, Clone)]
pub struct LiveServerInfo {
    pub key: ServerKey,
    pub pid: Option<u32>,
    pub rss_bytes: Option<u64>,
    pub open_documents: usize,
    pub sync_kind: TextDocumentSyncKind,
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
    ServerStopped {
        key: ServerKey,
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

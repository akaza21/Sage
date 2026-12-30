//! Subagent transcript view types and bounded per-parent delegated subthread cache
//! extracted from `state/types.rs` so `types.rs` stays under 400 non-comment lines.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use sage_acp_service::SubthreadView;
use sage_acp_store::AcpChatPage;
use sage_ui_model::{ChatViewModel, SubagentIdentity, SubagentUiState};

pub const MAX_SUBAGENT_DEPTH: usize = 16;
pub const MAX_RIGHT_PANE_SUBAGENTS: usize = 8;
pub const MAX_CACHED_DELEGATION_PARENTS: usize = 32;
pub const MAX_CACHED_SUBTHREADS_PER_PARENT: usize = 64;
pub const SAGERUN_PAGE_TURNS: usize = 12;

/// Active read-only subagent child transcript frame in `WorkbenchState::subagent_stack`
/// or `WorkbenchState::right_pane_subagents` (`F2`, `PR-16b`).
#[derive(Debug, Clone)]
pub struct SubagentTranscriptView {
    pub project_id: Option<String>,
    pub parent_chat_id: String,
    pub item_id: String,
    pub child_thread_id: String,
    pub role_label: String,
    pub identity: SubagentIdentity,
    pub ui_state: SubagentUiState,
    pub state_reason: Option<String>,
    pub stalled: bool,
    pub saved_parent_scroll_y: Option<f32>,
    pub saved_parent_following: bool,
    pub loading: bool,
    pub load_in_flight: bool,
    pub load_dirty: bool,
    pub load_gen: u64,
    pub error: Option<String>,
    pub snapshot: Option<sage_acp_protocol::codex_protocol::ChildTranscriptSnapshot>,
    pub sagerun_page: Option<Arc<AcpChatPage>>,
    pub sagerun_vm: Option<Arc<ChatViewModel>>,
    pub sagerun_visible_turns: usize,
    pub snapshot_rev: u64,
}

/// Bounded LRU per-parent cache of Sage-run `SubthreadView` rows (at most 32 parents x 64 rows),
/// refreshed asynchronously off the UI thread on chat switch, bootstrap, and `SubthreadsChanged`.
#[derive(Debug, Clone, Default)]
pub struct DelegationViewCache {
    entries: VecDeque<(String, Vec<SubthreadView>)>,
    in_flight: HashSet<String>,
    dirty: HashSet<String>,
    gens: HashMap<String, u64>,
}

impl DelegationViewCache {
    pub fn contains(&self, parent_chat_id: &str) -> bool {
        self.entries.iter().any(|(pid, _)| pid == parent_chat_id)
    }

    pub fn get(&self, parent_chat_id: &str) -> &[SubthreadView] {
        self.entries
            .iter()
            .find(|(pid, _)| pid == parent_chat_id)
            .map_or(&[], |(_, rows)| rows.as_slice())
    }

    pub fn set(&mut self, parent_chat_id: String, mut rows: Vec<SubthreadView>) {
        rows.truncate(MAX_CACHED_SUBTHREADS_PER_PARENT);
        if let Some(pos) = self
            .entries
            .iter()
            .position(|(pid, _)| *pid == parent_chat_id)
        {
            self.entries.remove(pos);
        }
        if self.entries.len() >= MAX_CACHED_DELEGATION_PARENTS
            && let Some((evicted, _)) = self.entries.pop_front()
        {
            self.gens.remove(&evicted);
        }
        self.entries.push_back((parent_chat_id, rows));
    }

    pub fn begin_load(&mut self, parent_chat_id: &str) -> Option<u64> {
        if self.in_flight.contains(parent_chat_id) {
            self.dirty.insert(parent_chat_id.to_owned());
            return None;
        }
        self.in_flight.insert(parent_chat_id.to_owned());
        self.dirty.remove(parent_chat_id);
        let load_gen = self
            .gens
            .entry(parent_chat_id.to_owned())
            .and_modify(|g| *g = g.wrapping_add(1))
            .or_insert(1);
        Some(*load_gen)
    }

    pub fn finish_load(&mut self, parent_chat_id: &str, load_gen: u64) -> (bool, bool) {
        self.in_flight.remove(parent_chat_id);
        let needs_follow_up = self.dirty.remove(parent_chat_id);
        let is_latest = self.gens.get(parent_chat_id).copied() == Some(load_gen);
        (is_latest, needs_follow_up)
    }
}

/// Bounded registry of right-pane Subagent tabs (`RightPaneLens::Subagent(id)`), owned per
/// parent chat and evicted oldest-first beyond `MAX_RIGHT_PANE_SUBAGENTS`, plus the bounded
/// per-parent Sage-run delegation cache.
#[derive(Debug, Clone, Default)]
pub struct RightPaneSubagents {
    pub tabs: Vec<(u64, SubagentTranscriptView)>,
    pub next_id: u64,
    pub delegated: DelegationViewCache,
}

impl RightPaneSubagents {
    pub fn get(&self, id: u64) -> Option<&SubagentTranscriptView> {
        self.tabs.iter().find(|(tid, _)| *tid == id).map(|(_, v)| v)
    }
}

/// Purpose and host target for the remote folder picker modal (`RC 5062632714`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteFolderPickerPurpose {
    OpenProject,
    AddProjectRoot { project_id: String },
    CloneRepository { address: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFolderPickerRequest {
    pub host_id: sage_host_protocol::id::HostId,
    pub purpose: RemoteFolderPickerPurpose,
}

/// Return pill target when jumping from Overview's `Referenced Threads` to another chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferencedThreadReturn {
    pub project_id: String,
    pub chat_id: String,
    pub target_chat_id: String,
    pub title: String,
}

/// Cached ACP projection + `sage-ui-model` view-model for a visible chat (bounded to visible panes).
pub struct LoadedChat {
    pub page: Arc<AcpChatPage>,
    pub cache: sage_ui_model::ChatViewModelCache,
    pub view: Arc<ChatViewModel>,
    pub(crate) sizes: Arc<sage_acp_store::PageSizeCache>,
}

impl LoadedChat {
    pub fn from_page(page: AcpChatPage) -> Self {
        Self::from_measured(page, sage_acp_store::PageSizeCache::default())
    }

    pub(crate) fn from_measured(page: AcpChatPage, sizes: sage_acp_store::PageSizeCache) -> Self {
        let mut cache = sage_ui_model::ChatViewModelCache::new();
        let view = cache.apply_page_shared(&page);
        Self {
            page: Arc::new(page),
            cache,
            view,
            sizes: Arc::new(sizes),
        }
    }
}

//! What each computer was showing, kept apart from the others.

use std::collections::{HashMap, HashSet};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::id::HostId;

use crate::state::browser_tabs::ChatRightPaneTabs;
use crate::state::editor_folders::EditorFolders;
use crate::state::new_thread::HostNewThread;
use crate::state::repo_state_ops::empty_repo_status;
use crate::state::{BrowserTabMeta, EditorTab, LoadedChat, OpenRequests};

pub struct HostWorkspaceSnapshot {
    pub projects: Vec<ProjectListItem>,
    pub bootstrap_loaded: bool,
    pub bootstrap_error: Option<String>,
    pub unscoped_chats: Vec<ProjectListItem>,
    pub active_project: Option<ProjectSummary>,
    pub active_chat_id: Option<String>,
    pub split_chats: Option<AgentChatSplit>,
    pub harnesses: Vec<HarnessDefinition>,
    pub(in crate::state) new_thread: HostNewThread,
    pub selected_harness_id: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_effort: Option<String>,
    pub selected_access_mode: Option<SessionAccessMode>,
    pub harness_models_cache: Vec<(String, Vec<ModelOption>)>,
    pub chat_pages: HashMap<String, LoadedChat>,
    pub chat_load_errors: HashMap<String, String>,
    pub repositories: ProjectRepositoryStatus,
    pub open_requests: OpenRequests,
    pub editor_tabs: Vec<EditorTab>,
    pub active_editor_tab_id: Option<String>,
    pub(in crate::state) editor_folders: EditorFolders,
    pub browser_tabs: Vec<BrowserTabMeta>,
    pub(crate) chat_right_pane_tabs: ChatRightPaneTabs,
    pub dirty_chat_pages: HashSet<String>,
    pub rail_dirty: bool,
}

impl Default for HostWorkspaceSnapshot {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            bootstrap_loaded: false,
            bootstrap_error: None,
            unscoped_chats: Vec::new(),
            active_project: None,
            active_chat_id: None,
            split_chats: None,
            harnesses: Vec::new(),
            new_thread: HostNewThread::default(),
            selected_harness_id: None,
            selected_model_id: None,
            selected_effort: None,
            selected_access_mode: None,
            harness_models_cache: Vec::new(),
            chat_pages: HashMap::new(),
            chat_load_errors: HashMap::new(),
            repositories: empty_repo_status(),
            open_requests: OpenRequests::default(),
            editor_tabs: Vec::new(),
            active_editor_tab_id: None,
            editor_folders: EditorFolders::default(),
            browser_tabs: Vec::new(),
            chat_right_pane_tabs: ChatRightPaneTabs::default(),
            dirty_chat_pages: HashSet::new(),
            rail_dirty: false,
        }
    }
}

#[derive(Default)]
pub struct HostWorkspaceMap {
    entries: HashMap<HostId, HostWorkspaceSnapshot>,
}

impl HostWorkspaceMap {
    pub fn get(&self, host_id: &HostId) -> Option<&HostWorkspaceSnapshot> {
        self.entries.get(host_id)
    }

    pub fn entry_mut(&mut self, host_id: HostId) -> &mut HostWorkspaceSnapshot {
        self.entries.entry(host_id).or_default()
    }

    pub fn take(&mut self, host_id: &HostId) -> Option<HostWorkspaceSnapshot> {
        self.entries.remove(host_id)
    }

    pub fn insert(&mut self, host_id: HostId, snap: HostWorkspaceSnapshot) {
        self.entries.insert(host_id, snap);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&HostId, &HostWorkspaceSnapshot)> {
        self.entries.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&HostId, &mut HostWorkspaceSnapshot)> {
        self.entries.iter_mut()
    }
}

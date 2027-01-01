use serde::{Deserialize, Serialize};

use crate::rpc_ops::WireThreadMember;

/// Maximum explicit thread IDs admitted in `HostRequest::ListThreads { only: Some(..) }` (`#1396`).
pub const MAX_LIST_THREADS_ONLY: usize = 128;
/// Maximum page size admitted in `HostRequest::ListThreads { limit: Some(..) }` (`#1396`).
pub const MAX_LIST_THREADS_LIMIT: u32 = 512;
/// Default page size for `HostRequest::ListThreads` (`#1396`).
pub const DEFAULT_LIST_THREADS_LIMIT: u32 = 128;
/// Maximum total root thread IDs across all projects in `HostRequest::LoadThreadMembersBatch` (`#1396`).
pub const MAX_THREAD_MEMBERS_BATCH_ROOTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireThreadListCursor {
    pub updated_at: i64,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireListedThread {
    pub project_id: String,
    pub project_name: Option<String>,
    pub thread_id: String,
    pub title: String,
    pub updated_at: i64,
    pub pinned: bool,
    pub binding_id: Option<String>,
    pub created_at: i64,
    pub parent_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_chats: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireThreadListPage {
    pub threads: Vec<WireListedThread>,
    #[serde(default)]
    pub missing_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<WireThreadListCursor>,
    pub event_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_roots: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectThreadBatch {
    pub project_id: String,
    pub thread_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireThreadMembersBatch {
    pub members: Vec<WireThreadMember>,
    #[serde(default)]
    pub missing_thread_ids: Vec<String>,
}

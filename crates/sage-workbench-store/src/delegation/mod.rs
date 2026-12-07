use serde::{Deserialize, Serialize};

pub(crate) mod store;
pub(crate) mod store_queries;

pub const MAX_DELEGATION_DEPTH: i64 = 2;
pub(crate) const MAX_ACTIVE_CHILDREN_PER_PARENT: i64 = 3;
pub(crate) const MAX_ACTIVE_DELEGATED_GLOBAL: i64 = 4;
pub(crate) const MAX_SUBTHREADS_PER_PARENT: i64 = 32;
pub(crate) const MAX_READ_OUTPUT_BYTES: usize = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceMode {
    ReadOnly,
    Shared,
    Worktree,
}

impl WorkspaceMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "readOnly" => Some(Self::ReadOnly),
            "shared" => Some(Self::Shared),
            "worktree" => Some(Self::Worktree),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "readOnly",
            Self::Shared => "shared",
            Self::Worktree => "worktree",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadSummary {
    pub child_chat_id: String,
    pub project_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub title: String,
    pub role: String,
    pub depth: i64,
    pub binding_id: Option<String>,
    pub model_id: Option<String>,
    pub access_mode: String,
    pub workspace_mode: String,
    pub status: String,
    pub turn_count: i64,
    pub changed_files_count: i64,
    pub needs_approval: bool,
    pub needs_input: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadRead {
    pub summary: DelegatedSubthreadSummary,
    pub latest_assistant_text: Option<String>,
    pub changed_files: Vec<String>,
    pub artifacts: Vec<String>,
}

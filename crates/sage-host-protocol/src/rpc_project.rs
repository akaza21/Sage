use sage_domain::resource::ResourceRef;
use serde::{Deserialize, Serialize};

/// What Git's own diff of a file shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitShows {
    Nothing,
    Changes,
    NewFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ProjectOp {
    EnsureChatPinned {
        project_id: String,
        chat_id: String,
    },
    SearchChats {
        project_ids: Vec<String>,
        query: String,
    },
    FileEdits {
        project_id: String,
        resource: ResourceRef,
        count: usize,
    },
    ChatEdits {
        project_id: String,
        chat_id: String,
        turn_id: Option<String>,
        resource: ResourceRef,
        git: GitShows,
    },
    UncommittedAgentEdits {
        project_id: String,
        root_id: String,
        changed: Vec<String>,
    },
    EarlierEdits {
        project_id: String,
        chat_id: String,
        oldest_turn: String,
    },
    EditedLines {
        project_id: String,
        chat_id: String,
    },
    SentMessages {
        project_id: String,
        chat_id: String,
    },
    FirstAndLatestPrompts {
        project_id: String,
        chat_id: String,
    },
    UnsavedFiles {
        project_ids: Vec<String>,
    },
    CloseTerminals {
        project_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PullRequestAction {
    ShowBranch {
        project_id: Option<String>,
    },
    WindowFocus {
        is_focused: bool,
    },
    LinkToChat {
        chat_id: String,
        urls: Vec<String>,
    },
    AskForChat {
        chat_id: String,
    },
    AskForBranch,
    /// Detail-demand body preview fetch for Peek (`#1434`).
    LoadBodyPreview {
        urls: Vec<String>,
    },
}

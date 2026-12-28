use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::codex_protocol::ChildTranscriptSnapshot;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::scheduler::RuntimeOwner;
use serde::{Deserialize, Serialize};

use crate::rpc_project::ProjectOp;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRewoundPicture {
    pub media_type: String,
    #[serde(with = "crate::b64_bytes")]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionOpRequest {
    RenameChat {
        project_id: String,
        chat_id: String,
        title: String,
    },
    TogglePin {
        project_id: String,
        chat_id: String,
    },
    SetAccessMode {
        project_id: String,
        chat_id: String,
        binding_id: Option<String>,
        access_mode: SessionAccessMode,
    },
    ChangeGoal {
        project_id: String,
        chat_id: String,
        session_id: String,
        change: WireGoalChange,
    },
    StopActivity {
        owner: RuntimeOwner,
        activity_key: String,
    },
    ListBackgroundTerminals {
        owner: RuntimeOwner,
    },
    StopBackgroundTerminal {
        owner: RuntimeOwner,
        handle: String,
    },
    ReadChildTranscript {
        owner: RuntimeOwner,
        item_id: String,
        child_thread_id: String,
    },
    ReadSentTurn {
        session_id: String,
        turn_id: String,
        message_id: String,
    },
    StartHarnessSignIn {
        harness_id: String,
    },
    Project {
        project: ProjectOp,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireGoalChange {
    Pause,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBackgroundTerminal {
    pub handle: String,
    pub command: String,
    pub cwd: Option<SafeResourceLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SessionOpResponse {
    Done,
    BackgroundTerminals(Vec<WireBackgroundTerminal>),
    ChildTranscript(ChildTranscriptSnapshot),
    ChildTranscriptTooLarge,
    SentTurn {
        access_mode: Option<SessionAccessMode>,
        pictures: Vec<WireRewoundPicture>,
    },
    HarnessSignedIn,
    RunInTerminal {
        command: String,
        hint: String,
    },
    Value {
        json: serde_json::Value,
    },
}

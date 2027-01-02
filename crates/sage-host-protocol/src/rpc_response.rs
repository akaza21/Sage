use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{ClientIntentId, SageServerRequestId},
};
use sage_domain::{
    harness::{HarnessDefinition, ModelOption},
    project::{BootstrapSnapshot, ProjectSummary},
};
use serde::{Deserialize, Serialize};

use crate::{
    event::ListeningPort,
    rpc_ops::{
        ArtifactOpResponse, GitOpResponse, HostStatusResponse, RemoteChatPage, RemoteOpenRequest,
        ResyncSnapshot, TerminalOpResponse, WireSlashCommandEntry, WireThreadMember,
        WorkspaceOpResponse,
    },
    rpc_session::{SessionOpResponse, WireRewoundPicture},
    rpc_threads::{WireThreadListPage, WireThreadMembersBatch},
    rpc_types::ChangedRead,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum HostResponse {
    Ack,
    ChangedSince(ChangedRead),
    Bootstrap(Box<BootstrapSnapshot>),
    ResyncSnapshot(Box<ResyncSnapshot>),
    ChatPage(RemoteChatPage),
    ThreadMembers(Vec<WireThreadMember>),
    /// Targeted or keyset-paged thread summaries with explicit missing IDs (`#1396`).
    ThreadList(WireThreadListPage),
    /// Cross-project thread member batch response (`#1396`).
    ThreadMembersBatch(WireThreadMembersBatch),
    ProjectSummary(ProjectSummary),
    ChatId {
        chat_id: String,
    },
    ChatIds {
        chat_ids: Vec<String>,
    },
    ProjectRemoved {
        deleted_chat_ids: Vec<String>,
        refusal: Option<String>,
    },
    TurnDispatched {
        client_intent_id: ClientIntentId,
        already_recorded: bool,
    },
    OpenRequests(Vec<RemoteOpenRequest>),
    PermissionResolved {
        request_id: SageServerRequestId,
        already_resolved: bool,
    },
    Subthreads {
        items_json: Vec<serde_json::Value>,
    },
    ArtifactOp(ArtifactOpResponse),
    Harnesses(Vec<HarnessDefinition>),
    Models(Vec<ModelOption>),
    SlashCatalog(Vec<WireSlashCommandEntry>),
    WorkspaceOp(WorkspaceOpResponse),
    GitOp(GitOpResponse),
    TerminalOp(TerminalOpResponse),
    SessionOp(SessionOpResponse),
    DevPorts(Vec<ListeningPort>),
    TunnelOpened {
        tunnel_id: u64,
    },
    AttachmentStaged {
        upload_id: String,
        complete: bool,
    },
    ChatRewound {
        summary: Option<String>,
        access_mode: Option<SessionAccessMode>,
        pictures: Vec<WireRewoundPicture>,
    },
    HostStatus(HostStatusResponse),
}

impl PartialEq for HostResponse {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for HostResponse {}

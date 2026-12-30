use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    event::HostEvent,
    id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind},
    rpc::{HostRequest, HostResponse, HostRpcError},
};

pub const PROTOCOL_VERSION: u32 = 3;
pub const MAX_RPC_FRAME_BYTES: usize = 1_048_576;
pub const SOCKET_FRAME_PART_BYTES: usize = 49_152;
pub const MAX_UPLOAD_FRAME_BYTES: usize = 8_388_608;
pub const MAX_IN_FLIGHT_RPCS: usize = 64;
pub const IDLE_PING_INTERVAL_MS: u64 = 5_000;
pub const PING_TIMEOUT_MS: u64 = 15_000;
pub const FRAME_PART_PREFIX: u8 = 0x1e;

pub const CONNECTION_LOST: &str = "the connection was cut before an answer came";

pub fn too_large_to_send(max_bytes: usize) -> String {
    let limit = max_bytes / (1024 * 1024);
    format!("This is too large to send between the two hosts. The limit is {limit} MB.")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum HelperInTheWay {
    #[error("Sage is still in use there")]
    InUse = 43,
    #[error(
        "an older version of Sage is still in use there. Wait until its agents are done, then connect again"
    )]
    OldInUse,
    #[error(
        "an older version of Sage runs there that was not started from here. Stop it there with `sage-host --stop`, then connect again"
    )]
    OldNotOurs,
    #[error("a newer version of Sage runs there. Update Sage here, then connect again")]
    Newer,
    #[error(
        "Sage is open on that host. Turn on sharing there under Settings > Remote Hosts, or close it, then connect again"
    )]
    AppOpen,
}

impl HelperInTheWay {
    pub fn from_exit_code(code: i32) -> Option<Self> {
        [
            Self::InUse,
            Self::OldInUse,
            Self::OldNotOurs,
            Self::Newer,
            Self::AppOpen,
        ]
        .into_iter()
        .find(|known| *known as i32 == code)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RpcLane {
    Data,
    Reply,
    Control,
}

impl RpcLane {
    pub const fn priority_rank(self) -> u8 {
        match self {
            Self::Control => 3,
            Self::Reply => 2,
            Self::Data => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    #[serde(default)]
    pub frame_parts_48k: bool,
    #[serde(default)]
    pub browser_mcp: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCapabilities {
    #[serde(default)]
    pub worktrees: bool,
    #[serde(default)]
    pub port_forward_tunnel: bool,
    #[serde(default)]
    pub tailscale_serve: bool,
    #[serde(default)]
    pub frame_parts_48k: bool,
    #[serde(default)]
    pub browser_mcp: bool,
    #[serde(default)]
    pub prompt_attachment_upload: bool,
    #[serde(default)]
    pub agent_login: bool,
    #[serde(default)]
    pub artifact_search: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WireFrame {
    Hello {
        protocol_version: u32,
        client_id: String,
        client_version: String,
        #[serde(default)]
        client_capabilities: ClientCapabilities,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_event_log_id: Option<Uuid>,
        #[serde(default)]
        last_event_seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_proof: Option<String>,
    },
    HelloAck {
        protocol_version: u32,
        host_id: HostInstanceId,
        event_log_id: Uuid,
        host_name: String,
        os: RemoteOsKind,
        arch: RemoteArch,
        always_on: bool,
        daemon_owned_by_us: bool,
        host_version: String,
        daemon_pid: u32,
        remote_server_kind: RemoteServerKind,
        capabilities: HostCapabilities,
        resume_event_seq: u64,
        replay_available: bool,
    },
    RpcRequest {
        req_id: u64,
        lane: RpcLane,
        payload: HostRequest,
    },
    RpcResponse {
        req_id: u64,
        result: Result<HostResponse, HostRpcError>,
    },
    RpcCancel {
        req_id: u64,
    },
    Event {
        event_log_id: Uuid,
        seq: u64,
        event: HostEvent,
    },
    TerminalData {
        handle: u64,
        stream_seq: u64,
        #[serde(with = "crate::b64_bytes")]
        chunk: Vec<u8>,
    },
    TerminalCredit {
        handle: u64,
        add_bytes: u32,
    },
    TunnelData {
        tunnel_id: u64,
        stream_seq: u64,
        #[serde(with = "crate::b64_bytes")]
        chunk: Vec<u8>,
    },
    TunnelCredit {
        tunnel_id: u64,
        add_bytes: u32,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
}

impl WireFrame {
    pub fn max_frame_bytes(&self) -> usize {
        match self {
            Self::RpcRequest {
                payload:
                    HostRequest::StagePromptAttachment { .. }
                    | HostRequest::WorkspaceOp(_)
                    | HostRequest::GitOp(_)
                    | HostRequest::BrowserMcpReply { .. },
                ..
            }
            | Self::RpcResponse {
                result:
                    Ok(
                        HostResponse::ChatPage(_)
                        | HostResponse::ResyncSnapshot(_)
                        | HostResponse::Bootstrap(_)
                        | HostResponse::ChangedSince(_)
                        | HostResponse::WorkspaceOp(_)
                        | HostResponse::GitOp(_)
                        | HostResponse::ArtifactOp(_)
                        | HostResponse::SessionOp(_)
                        | HostResponse::ChatRewound { .. },
                    ),
                ..
            } => MAX_UPLOAD_FRAME_BYTES,
            _ => MAX_RPC_FRAME_BYTES,
        }
    }
}

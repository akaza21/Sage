use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    event::HostEvent,
    id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind},
    rpc::{HostRequest, HostResponse, HostRpcError},
};

pub const PROTOCOL_VERSION: u32 = 2;
pub const MAX_RPC_FRAME_BYTES: usize = 1_048_576;
pub const SOCKET_FRAME_PART_BYTES: usize = 49_152;
pub const MAX_UPLOAD_FRAME_BYTES: usize = 4_194_304;
pub const MAX_IN_FLIGHT_RPCS: usize = 64;
pub const IDLE_PING_INTERVAL_MS: u64 = 5_000;
pub const PING_TIMEOUT_MS: u64 = 15_000;
pub const FRAME_PART_PREFIX: u8 = 0x1e;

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
                payload: HostRequest::StagePromptAttachment { .. },
                ..
            }
            | Self::RpcResponse {
                result:
                    Ok(
                        HostResponse::ChatPage(_)
                        | HostResponse::ResyncSnapshot(_)
                        | HostResponse::Bootstrap(_)
                        | HostResponse::WorkspaceOp(_)
                        | HostResponse::GitOp(_)
                        | HostResponse::ArtifactOp(_)
                        | HostResponse::ChatRewound { .. },
                    ),
                ..
            } => MAX_UPLOAD_FRAME_BYTES,
            _ => MAX_RPC_FRAME_BYTES,
        }
    }
}

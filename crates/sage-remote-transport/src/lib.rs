//! Client-side remote transport for Sage: OpenSSH `ControlMaster`, built-in
//! `SSH_ASKPASS` helper, SHA-256 binary bootstrap, Tailscale discovery and WSS,
//! local-user-verified SOCKS5 proxy, multiplexed session, and route management.

pub mod askpass;
pub mod bootstrap;
mod bootstrap_checks;
pub mod bootstrap_windows;
mod connect_gate;
mod heartbeat;
pub mod helper_cache;
pub mod host_manager;
pub mod lane_queue;
pub mod route_manager;
mod session_classify;
mod session_driver;
mod session_handshake;
mod session_inbound;
pub mod session_mux;
pub mod session_reads;
mod session_reattach;
pub mod session_replay;
mod session_rpc;
mod session_terminal_types;
pub mod session_terminals;
mod session_tunnel;
pub mod session_tunnel_entry;
pub mod session_wire;
pub mod shaped_stream;
pub mod sign_in;
mod socket_owner;
mod socks_protocol;
pub mod socks_proxy;
pub mod ssh_argv;
pub mod ssh_config;
mod ssh_control_dir;
pub mod ssh_shell;
pub mod ssh_transport;
mod ssh_wire;
mod tailscale_cli;
mod tailscale_creds;
pub mod tailscale_discovery;
mod tailscale_http;
pub mod tailscale_serve;
pub mod tailscale_transport;
mod tailscale_wss_frame;
pub mod wire_metrics;

use sage_host_protocol::codec::CodecError;
use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::route::{BootstrapStage, HostConnectError, RouteError};
use sage_host_protocol::rpc::HostRpcError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TailscaleCliError {
    #[error("Tailscale is not installed on this device.")]
    NotInstalled,
    #[error("Tailscale is not running.")]
    NotRunning,
    #[error("You are not signed in to Tailscale.")]
    NotLoggedIn,
    #[error("Tailscale did not allow it.")]
    PermissionDenied,
    #[error("Tailscale cannot reach this kind of address.")]
    UnsupportedTarget,
    #[error("Tailscale did not answer.")]
    Unknown,
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("invalid SSH or route target: {0}")]
    InvalidTarget(#[from] RouteError),
    #[error("connection failed: {0}")]
    Connect(#[from] HostConnectError),
    #[error("host RPC error: {0}")]
    Rpc(#[from] HostRpcError),
    #[error("wire codec error: {0}")]
    Codec(#[from] CodecError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("SSH process failed ({stage:?}): {detail}")]
    Ssh { stage: &'static str, detail: String },
    #[error("could not set up Sage there: {detail}")]
    Bootstrap {
        stage: BootstrapStage,
        detail: String,
    },
    #[error("{0}")]
    HelperInTheWay(#[from] HelperInTheWay),
    #[error("{kind}")]
    Tailscale { kind: TailscaleCliError },
    #[error("invalid URL: {reason}")]
    InvalidUrl { reason: String },
    #[error("HTTPS/WSS transport refused non-TLS scheme")]
    InsecureSchemeRefused,
    #[error("HTTP {status}: {reason}")]
    HttpStatus { status: u16, reason: String },
    #[error("TLS error: {detail}")]
    Tls { detail: String },
    #[error("credential store error: {detail}")]
    CredentialStore { detail: String },
    #[error("capacity limit {max} exceeded")]
    CapacityExceeded { max: usize },
    #[error("operation timed out")]
    Timeout,
    #[error("transport closed")]
    Closed,
}

impl From<TransportError> for HostConnectError {
    fn from(err: TransportError) -> Self {
        match err {
            TransportError::Connect(c) => c,
            TransportError::HelperInTheWay(reason) => HostConnectError::HelperInTheWay(reason),
            TransportError::InsecureSchemeRefused => {
                HostConnectError::Transport("refused insecure ws:// or http:// scheme".into())
            }
            TransportError::HttpStatus { status: 401, .. } => HostConnectError::AuthExpired,
            TransportError::Rpc(HostRpcError::VersionMismatch { .. }) => {
                HostConnectError::Transport(
                    "it runs a different version of Sage. Update Sage on both, then try again"
                        .into(),
                )
            }
            other => HostConnectError::Transport(other.to_string()),
        }
    }
}

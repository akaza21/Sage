//! `--status`, `--stop`, and `--make-way`: talks to the running daemon, also to one of an older protocol.

use std::cmp::Ordering;
use std::path::Path;
use std::time::Duration;

use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::frame::{
    ClientCapabilities, HelperInTheWay, PROTOCOL_VERSION, RpcLane, WireFrame,
};
use sage_host_protocol::id::RemoteServerKind;
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError, HostStatusResponse};

use crate::ipc::{IpcError, LocalStream, connect_local, read_wire_frame, write_wire_frame};
use crate::lock::is_held;

const ANSWER_LIMIT: Duration = Duration::from_secs(4);
const EXIT_CHECKS: usize = 50;
const START_CHECKS: usize = 20;

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("Sage is not running here: {0}")]
    NotRunning(IpcError),
    #[error("IPC error: {0}")]
    Ipc(#[from] IpcError),
    #[error("host RPC error: {0}")]
    Rpc(#[from] HostRpcError),
    #[error("a newer version of Sage runs here")]
    Newer,
    #[error("the running Sage did not answer")]
    NoAnswer,
}

pub async fn query_status(profile_dir: &Path) -> Result<HostStatusResponse, ControlError> {
    Daemon::greet(profile_dir).await?.status().await
}

pub async fn request_stop(profile_dir: &Path, force: bool) -> Result<(), ControlError> {
    Daemon::greet(profile_dir).await?.stop(force).await
}

pub async fn make_way(profile_dir: &Path, new_build: bool) -> Result<(), HelperInTheWay> {
    let mut greeted = Daemon::greet(profile_dir).await;
    for _ in 0..START_CHECKS {
        if !matches!(greeted, Err(ControlError::NotRunning(_))) || !is_held(profile_dir) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        greeted = Daemon::greet(profile_dir).await;
    }
    let mut daemon = match greeted {
        Ok(daemon) => daemon,
        Err(ControlError::NotRunning(_)) if is_held(profile_dir) => {
            return Err(HelperInTheWay::AppOpen);
        }
        Err(ControlError::NotRunning(_)) => return Ok(()),
        Err(ControlError::Newer) => return Err(HelperInTheWay::Newer),
        Err(_) => return Err(HelperInTheWay::OldNotOurs),
    };
    let speaks_ours = daemon.protocol_version == PROTOCOL_VERSION;
    let Ok(status) = daemon.status().await else {
        return Err(HelperInTheWay::OldNotOurs);
    };
    let age = version_parts(&status.host_version).cmp(&version_parts(env!("CARGO_PKG_VERSION")));
    if speaks_ours && (age == Ordering::Greater || (age == Ordering::Equal && !new_build)) {
        return Ok(());
    }
    let ours = status.server_kind == RemoteServerKind::StdioProxy;
    if ours && daemon.stop(false).await.is_ok() && has_exited(profile_dir).await {
        return Ok(());
    }
    match (speaks_ours, age) {
        (true, Ordering::Less) => Ok(()),
        (true, _) => Err(HelperInTheWay::InUse),
        (false, _) if ours => Err(HelperInTheWay::OldInUse),
        (false, _) => Err(HelperInTheWay::OldNotOurs),
    }
}

fn version_parts(version: &str) -> Vec<u64> {
    let parts = version.split(['.', '-']);
    parts.map(|part| part.parse().unwrap_or(0)).collect()
}

async fn has_exited(profile_dir: &Path) -> bool {
    for _ in 0..EXIT_CHECKS {
        if connect_local(profile_dir).await.is_err() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

struct Daemon {
    stream: LocalStream,
    assembler: FramePartAssembler,
    protocol_version: u32,
    last_req_id: u64,
}

impl Daemon {
    async fn greet(profile_dir: &Path) -> Result<Self, ControlError> {
        for protocol_version in (1..=PROTOCOL_VERSION).rev() {
            let stream = connect_local(profile_dir)
                .await
                .map_err(ControlError::NotRunning)?;
            let mut daemon = Self {
                stream,
                assembler: FramePartAssembler::default(),
                protocol_version,
                last_req_id: 0,
            };
            let hello = WireFrame::Hello {
                protocol_version,
                client_id: format!("cli-{}", uuid::Uuid::new_v4()),
                client_version: env!("CARGO_PKG_VERSION").to_owned(),
                client_capabilities: ClientCapabilities {
                    frame_parts_48k: true,
                    browser_mcp: false,
                },
                last_event_log_id: None,
                last_event_seq: 0,
                auth_proof: None,
            };
            write_wire_frame(&mut daemon.stream, &hello, false).await?;
            match daemon.next_frame().await {
                Ok(WireFrame::HelloAck {
                    protocol_version: theirs,
                    ..
                }) if theirs == protocol_version => return Ok(daemon),
                Ok(WireFrame::HelloAck {
                    protocol_version: theirs,
                    ..
                }) if theirs > PROTOCOL_VERSION => return Err(ControlError::Newer),
                _ => {}
            }
        }
        Err(ControlError::NoAnswer)
    }

    async fn next_frame(&mut self) -> Result<WireFrame, ControlError> {
        let read = read_wire_frame(&mut self.stream, &mut self.assembler);
        let frame = tokio::time::timeout(ANSWER_LIMIT, read).await;
        frame
            .map_err(|_| ControlError::NoAnswer)??
            .ok_or(ControlError::NoAnswer)
    }

    async fn call(&mut self, payload: HostRequest) -> Result<HostResponse, ControlError> {
        self.last_req_id += 1;
        let asked = self.last_req_id;
        let request = WireFrame::RpcRequest {
            req_id: asked,
            lane: RpcLane::Control,
            payload,
        };
        write_wire_frame(&mut self.stream, &request, true).await?;
        loop {
            match self.next_frame().await? {
                WireFrame::RpcResponse { req_id, result } if req_id == asked => {
                    return Ok(result?);
                }
                WireFrame::Ping { nonce } => {
                    write_wire_frame(&mut self.stream, &WireFrame::Pong { nonce }, false).await?;
                }
                _ => {}
            }
        }
    }

    async fn status(&mut self) -> Result<HostStatusResponse, ControlError> {
        match self.call(HostRequest::HostStatus).await? {
            HostResponse::HostStatus(status) => Ok(status),
            _ => Err(ControlError::NoAnswer),
        }
    }

    async fn stop(&mut self, force: bool) -> Result<(), ControlError> {
        self.call(HostRequest::GracefulStop { force }).await?;
        Ok(())
    }
}

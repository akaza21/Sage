//! Pairing code generation, token hash verification, and `--status` / `--stop` client commands.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::frame::{ClientCapabilities, PROTOCOL_VERSION, WireFrame};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError, HostStatusResponse};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ipc::{connect_local, read_wire_frame, write_wire_frame};

const PAIRING_TTL_MILLIS: i64 = 10 * 60 * 1000;
const MAX_PAIRED_CLIENTS: usize = 32;
const MAX_PAIRING_ATTEMPTS: u32 = 5;

static PAIRED_STORE_LOCK: LazyLock<Mutex<HashMap<(PathBuf, String), u32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("IPC error: {0}")]
    Ipc(#[from] crate::ipc::IpcError),
    #[error("host RPC error: {0}")]
    Rpc(#[from] HostRpcError),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unexpected wire response from daemon")]
    UnexpectedResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedClientEntry {
    pub label: String,
    pub token_sha256: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPairingCode {
    pub code: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedClientsFile {
    #[serde(default)]
    pub pending: Vec<PendingPairingCode>,
    #[serde(default)]
    pub clients: Vec<PairedClientEntry>,
}

pub fn create_pairing_code(profile_dir: &Path) -> Result<PendingPairingCode, PairError> {
    let mut attempts = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    fs::create_dir_all(profile_dir)?;
    let path = paired_clients_path(profile_dir);
    let mut file_data = load_paired_file(&path)?;
    let now = sage_core::time::now_millis();
    file_data.pending.retain(|p| p.expires_at_ms > now);
    let dir_key = canonical_dir_key(profile_dir);
    prune_attempt_keys(&mut attempts, &dir_key, &file_data.pending);
    let raw = uuid::Uuid::new_v4().simple().to_string();
    let code = raw[..8].to_ascii_uppercase();
    let entry = PendingPairingCode {
        code: code.clone(),
        expires_at_ms: now + PAIRING_TTL_MILLIS,
    };
    if file_data.pending.len() >= 8 {
        let evicted = file_data.pending.remove(0);
        attempts.remove(&(dir_key.clone(), evicted.code));
    }
    attempts.remove(&(dir_key, code));
    file_data.pending.push(entry.clone());
    save_paired_file(&path, &file_data)?;
    Ok(entry)
}

pub fn approve_pairing_code(
    profile_dir: &Path,
    code: &str,
    label: &str,
    issued_token: &str,
) -> Result<bool, PairError> {
    let mut attempts = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let path = paired_clients_path(profile_dir);
    let mut file_data = load_paired_file(&path)?;
    let now = sage_core::time::now_millis();
    file_data.pending.retain(|p| p.expires_at_ms > now);
    let dir_key = canonical_dir_key(profile_dir);
    prune_attempt_keys(&mut attempts, &dir_key, &file_data.pending);
    let upper = code.trim().to_ascii_uppercase();
    let matched_pos = file_data
        .pending
        .iter()
        .position(|p| constant_time_eq(p.code.as_bytes(), upper.as_bytes()));
    let Some(pos) = matched_pos else {
        if file_data.pending.is_empty() {
            return Ok(false);
        }
        let mut invalidated = false;
        file_data.pending.retain(|p| {
            let key = (dir_key.clone(), p.code.clone());
            let count = attempts.entry(key.clone()).or_insert(0);
            *count = count.saturating_add(1);
            if *count >= MAX_PAIRING_ATTEMPTS {
                attempts.remove(&key);
                invalidated = true;
                false
            } else {
                true
            }
        });
        if invalidated {
            save_paired_file(&path, &file_data)?;
        }
        return Ok(false);
    };
    let removed = file_data.pending.remove(pos);
    attempts.remove(&(dir_key, removed.code));
    while file_data.clients.len() >= MAX_PAIRED_CLIENTS {
        file_data.clients.remove(0);
    }
    file_data.clients.push(PairedClientEntry {
        label: label.trim().chars().take(64).collect(),
        token_sha256: sha256_hex(issued_token.as_bytes()),
        created_at_ms: now,
    });
    save_paired_file(&path, &file_data)?;
    Ok(true)
}

pub fn verify_paired_token(profile_dir: &Path, token: &str) -> bool {
    let _guard = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let path = paired_clients_path(profile_dir);
    let Ok(file_data) = load_paired_file(&path) else {
        tracing::warn!(?path, "refusing auth: paired-clients.json failed to parse");
        return false;
    };
    let candidate = sha256_hex(token.as_bytes());
    file_data
        .clients
        .iter()
        .any(|c| constant_time_eq(c.token_sha256.as_bytes(), candidate.as_bytes()))
}

pub async fn query_status(profile_dir: &Path) -> Result<HostStatusResponse, PairError> {
    match send_one_shot_rpc(profile_dir, HostRequest::HostStatus).await? {
        HostResponse::HostStatus(status) => Ok(status),
        _ => Err(PairError::UnexpectedResponse),
    }
}

pub async fn request_stop(profile_dir: &Path, force: bool) -> Result<(), PairError> {
    match send_one_shot_rpc(profile_dir, HostRequest::GracefulStop { force }).await? {
        HostResponse::Ack => Ok(()),
        _ => Err(PairError::UnexpectedResponse),
    }
}

async fn send_one_shot_rpc(
    profile_dir: &Path,
    payload: HostRequest,
) -> Result<HostResponse, PairError> {
    let mut stream = connect_local(profile_dir).await?;
    let mut assembler = FramePartAssembler::default();
    let hello = WireFrame::Hello {
        protocol_version: PROTOCOL_VERSION,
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
    write_wire_frame(&mut stream, &hello, false).await?;
    match read_wire_frame(&mut stream, &mut assembler).await? {
        Some(WireFrame::HelloAck { .. }) => {}
        _ => return Err(PairError::UnexpectedResponse),
    }
    let req = WireFrame::RpcRequest {
        req_id: 1,
        lane: sage_host_protocol::frame::RpcLane::Control,
        payload,
    };
    write_wire_frame(&mut stream, &req, true).await?;
    loop {
        match read_wire_frame(&mut stream, &mut assembler).await? {
            Some(WireFrame::RpcResponse { req_id: 1, result }) => return Ok(result?),
            Some(WireFrame::Event { .. }) => continue,
            Some(WireFrame::Ping { nonce }) => {
                write_wire_frame(&mut stream, &WireFrame::Pong { nonce }, false).await?;
            }
            _ => return Err(PairError::UnexpectedResponse),
        }
    }
}

fn paired_clients_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("paired-clients.json")
}

fn canonical_dir_key(profile_dir: &Path) -> PathBuf {
    fs::canonicalize(profile_dir).unwrap_or_else(|_| profile_dir.to_path_buf())
}

fn prune_attempt_keys(
    attempts: &mut HashMap<(PathBuf, String), u32>,
    dir_key: &Path,
    pending: &[PendingPairingCode],
) {
    attempts
        .retain(|(dir, code), _| dir != dir_key || pending.iter().any(|entry| entry.code == *code));
}

fn load_paired_file(path: &Path) -> Result<PairedClientsFile, PairError> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(serde_json::from_str(&raw)?),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(PairedClientsFile::default()),
        Err(err) => Err(PairError::Io(err)),
    }
}

fn save_paired_file(path: &Path, data: &PairedClientsFile) -> Result<(), PairError> {
    let json = serde_json::to_vec_pretty(data)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        "paired-clients.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&json)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(PairError::Io(err));
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

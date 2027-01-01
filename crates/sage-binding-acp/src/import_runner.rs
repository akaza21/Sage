//! Contained ephemeral `agy acp` session importer (`session/list` + `session/load`).
//!
//! Spawns a single contained `agy acp` subprocess via `sage_process`, enforces
//! 15s per-RPC / 2m total deadlines and a 64 MiB capture cap, and reaps the
//! entire process tree on completion or cancellation.

mod collector;

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::ChildStdin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use sage_acp_core::MessageFields;
use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use serde_json::{Value, json};
use thiserror::Error;

use self::collector::{LoadCollector, parse_ts_ms};
use crate::{
    AdmittedStandardAcpBinding,
    antigravity_probe::{ContainedChild, binding_environment, profile_directory, spawn_contained},
};

const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const TOTAL_DEADLINE: Duration = Duration::from_secs(120);
const CANCEL_POLL: Duration = Duration::from_millis(50);
const MAX_CAPTURE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIST_PAGES: usize = 4;

#[derive(Debug, Error)]
pub enum AntigravityImportError {
    #[error("Antigravity import cancelled")]
    Cancelled,
    #[error("Antigravity binary is unavailable: {0}")]
    Unavailable(String),
    #[error("Antigravity ACP RPC failed: {0}")]
    Rpc(String),
}

type ImportResult<T> = Result<T, AntigravityImportError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityDiscoveredSession {
    pub external_session_id: String,
    pub cwd: String,
    pub title: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoadedItem {
    pub kind: String,
    pub lifecycle: ItemLifecycle,
    pub tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoadedTurn {
    pub native_turn_id: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub items: Vec<AntigravityLoadedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoadedSession {
    pub external_session_id: String,
    pub title: Option<String>,
    pub cwd: String,
    pub model_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub truncated: bool,
    pub turns: Vec<AntigravityLoadedTurn>,
}

struct EphemeralAcp {
    stdin: Option<ChildStdin>,
    rx: Option<mpsc::Receiver<Value>>,
    child: Option<ContainedChild>,
    reader: Option<JoinHandle<()>>,
    next_id: u64,
    deadline: Instant,
    cwd: String,
}

impl Drop for EphemeralAcp {
    fn drop(&mut self) {
        self.stdin.take();
        self.rx.take();
        self.child.take();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

fn rpc_err(msg: impl Into<String>) -> AntigravityImportError {
    AntigravityImportError::Rpc(msg.into())
}

impl EphemeralAcp {
    fn spawn(
        binding: &AdmittedStandardAcpBinding,
        fallback: Option<&PathBuf>,
        cancel: &AtomicBool,
    ) -> ImportResult<Self> {
        if cancel.load(Ordering::Acquire) {
            return Err(AntigravityImportError::Cancelled);
        }
        binding
            .revalidate()
            .map_err(|e| AntigravityImportError::Unavailable(e.to_string()))?;
        let env = binding_environment(binding);
        let cwd_path = profile_directory(&env)
            .or_else(|| fallback.filter(|p| p.is_dir()).cloned())
            .unwrap_or_else(std::env::temp_dir);
        let cwd = sage_core::win32_path::simplified(&cwd_path)
            .to_string_lossy()
            .into_owned();
        let args: Vec<OsString> = binding
            .profile()
            .fixed_args
            .iter()
            .copied()
            .chain(binding.extension().args.iter().map(String::as_str))
            .map(OsString::from)
            .collect();
        let mut child = spawn_contained(
            &binding.candidate().runtime.path,
            &args,
            &env,
            &cwd_path,
            true,
            false,
        )
        .ok_or_else(|| AntigravityImportError::Unavailable("failed to spawn agy acp".into()))?;
        let stdin = child
            .child
            .stdin
            .take()
            .ok_or_else(|| rpc_err("missing stdin"))?;
        let stdout = child
            .child
            .stdout
            .take()
            .ok_or_else(|| rpc_err("missing stdout"))?;
        let (tx, rx) = mpsc::sync_channel::<Value>(64);
        let reader = thread::spawn(move || read_stdout_frames(stdout, tx));
        let mut proc = Self {
            stdin: Some(stdin),
            rx: Some(rx),
            child: Some(child),
            reader: Some(reader),
            next_id: 1,
            deadline: Instant::now() + TOTAL_DEADLINE,
            cwd,
        };
        let init_params = json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "session": { "cursors": {} }
            },
            "clientInfo": { "name": "Sage", "version": env!("CARGO_PKG_VERSION") }
        });
        let id = proc.send_rpc("initialize", init_params)?;
        let reply = proc.recv_response(id, cancel, |_| {})?;
        let version = reply
            .pointer("/result/protocolVersion")
            .and_then(Value::as_u64);
        if reply.get("error").is_some() || version != Some(1) {
            return Err(rpc_err("initialize rejected"));
        }
        Ok(proc)
    }

    fn send_rpc(&mut self, method: &str, params: Value) -> ImportResult<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let stdin = self.stdin.as_mut().ok_or_else(|| rpc_err("stdin closed"))?;
        writeln!(stdin, "{frame}")
            .and_then(|()| stdin.flush())
            .map_err(|e| rpc_err(e.to_string()))?;
        Ok(id)
    }

    fn recv_response(
        &self,
        expected_id: u64,
        cancel: &AtomicBool,
        mut on_notif: impl FnMut(Value),
    ) -> ImportResult<Value> {
        let rx = self.rx.as_ref().ok_or_else(|| rpc_err("stdout closed"))?;
        let mut idle = (Instant::now() + RPC_TIMEOUT).min(self.deadline);
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(AntigravityImportError::Cancelled);
            }
            let now = Instant::now();
            if now >= idle || now >= self.deadline {
                return Err(rpc_err("RPC timed out"));
            }
            match rx.recv_timeout(idle.saturating_duration_since(now).min(CANCEL_POLL)) {
                Ok(val) => {
                    idle = (Instant::now() + RPC_TIMEOUT).min(self.deadline);
                    if val.get("method").is_none() && val.number("id") == Some(expected_id) {
                        return Ok(val);
                    }
                    if val.get("method").is_some() {
                        on_notif(val);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(rpc_err("agy acp exited unexpectedly"));
                }
            }
        }
    }
}

fn read_stdout_frames(stdout: std::process::ChildStdout, tx: mpsc::SyncSender<Value>) {
    let mut reader = BufReader::new(stdout.take(MAX_CAPTURE_BYTES + 1));
    let (mut buf, mut total) = (Vec::new(), 0_u64);
    loop {
        buf.clear();
        let Ok(read) = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut buf)
        else {
            break;
        };
        total = total.saturating_add(read as u64);
        if read == 0 || total > MAX_CAPTURE_BYTES || read > MAX_LINE_BYTES {
            break;
        }
        if let Ok(val) = serde_json::from_slice::<Value>(&buf)
            && tx.send(val).is_err()
        {
            break;
        }
    }
}

pub fn scan_antigravity_sessions(
    binding: &AdmittedStandardAcpBinding,
    roots: &[PathBuf],
    cancel: &AtomicBool,
) -> ImportResult<Vec<AntigravityDiscoveredSession>> {
    let mut proc = EphemeralAcp::spawn(binding, roots.first(), cancel)?;
    let (mut cwds, mut seen) = (Vec::new(), HashSet::new());
    for root in roots {
        let s = sage_core::win32_path::simplified(root)
            .to_string_lossy()
            .into_owned();
        if !s.is_empty() && seen.insert(s.clone()) {
            cwds.push(s);
        }
    }
    if cwds.is_empty() {
        cwds.push(proc.cwd.clone());
    }
    let mut by_id: HashMap<String, AntigravityDiscoveredSession> = HashMap::new();
    for cwd in &cwds {
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let mut params = json!({ "cwd": cwd });
            if let Some(c) = cursor.as_deref() {
                params["cursor"] = Value::String(c.to_owned());
            }
            let id = proc.send_rpc("session/list", params)?;
            let reply = proc.recv_response(id, cancel, |_| {})?;
            let Some(res) = reply.object("result") else {
                break;
            };
            for row in res.list("sessions").into_iter().flatten() {
                let Some(sid) = row
                    .text("sessionId")
                    .filter(|s| !s.is_empty() && s.len() <= 512)
                else {
                    continue;
                };
                let entry = AntigravityDiscoveredSession {
                    external_session_id: sid.to_owned(),
                    cwd: row
                        .text("cwd")
                        .filter(|s| !s.is_empty())
                        .unwrap_or(cwd)
                        .to_owned(),
                    title: row
                        .text("title")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    updated_at_ms: row.get("updatedAt").and_then(parse_ts_ms).unwrap_or(0),
                };
                if by_id
                    .get(sid)
                    .is_none_or(|e| entry.updated_at_ms > e.updated_at_ms)
                {
                    by_id.insert(sid.to_owned(), entry);
                }
            }
            cursor = res
                .text("nextCursor")
                .filter(|s| !s.is_empty() && s.len() <= 1024)
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
    }
    let mut sessions: Vec<_> = by_id.into_values().collect();
    sessions.sort_by_key(|b| std::cmp::Reverse(b.updated_at_ms));
    Ok(sessions)
}

pub fn load_antigravity_sessions(
    binding: &AdmittedStandardAcpBinding,
    targets: &[AntigravityDiscoveredSession],
    cancel: &AtomicBool,
) -> ImportResult<Vec<AntigravityLoadedSession>> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let first_cwd = PathBuf::from(&targets[0].cwd);
    let mut proc = EphemeralAcp::spawn(binding, Some(&first_cwd), cancel)?;
    let mut loaded = Vec::with_capacity(targets.len());
    for target in targets {
        let params = json!({
            "sessionId": target.external_session_id,
            "cwd": target.cwd,
            "mcpServers": []
        });
        let id = proc.send_rpc("session/load", params)?;
        let mut collector = LoadCollector::new(binding.profile(), target);
        let reply = proc.recv_response(id, cancel, |frame| collector.ingest(frame))?;
        if reply.get("error").is_some() {
            continue;
        }
        let model = reply
            .pointer("/result/models/currentModelId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        loaded.push(collector.finish(model));
    }
    Ok(loaded)
}

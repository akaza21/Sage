//! Bounded `tailscale status --json` discovery with `env_clear()` allowlist,
//! `3.5 s` timeout, `500 ms` kill grace, `2 MiB` stdout cap, pinned tailnet
//! verification (`#64479`), and closed error enum so `tskey-...` never leaks.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use sage_host_protocol::id::RemoteOsKind;
use sage_process::process_tree::ProcessTree;
use sage_process::spawn::spawn_suspended_tokio;
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::{TailscaleCliError, TransportError};

pub const MAX_TAILSCALE_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const TAILSCALE_PROBE_TIMEOUT: Duration = Duration::from_millis(3500);
pub const TAILSCALE_KILL_GRACE: Duration = Duration::from_millis(500);

const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "SystemRoot",
    "WINDIR",
    "HOME",
    "USERPROFILE",
    "XDG_RUNTIME_DIR",
    "TMPDIR",
    "TEMP",
    "TMP",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscalePeer {
    pub id: String,
    pub host_name: String,
    pub dns_name: String,
    pub tailscale_ips: Vec<String>,
    pub os: Option<RemoteOsKind>,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleStatus {
    pub backend_state: String,
    pub self_id: String,
    pub self_dns_name: String,
    pub tailnet_name: Option<String>,
    pub cap_https: bool,
    pub peers: Vec<TailscalePeer>,
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawTailscaleStatus {
    #[serde(default, deserialize_with = "null_as_default")]
    backend_state: String,
    #[serde(rename = "Self", default)]
    self_node: Option<RawNode>,
    #[serde(default)]
    current_tailnet: Option<RawTailnet>,
    #[serde(default, deserialize_with = "null_as_default")]
    peer: HashMap<String, RawNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawTailnet {
    #[serde(default, deserialize_with = "null_as_default")]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawNode {
    #[serde(rename = "ID", default, deserialize_with = "null_as_default")]
    id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    host_name: String,
    #[serde(rename = "DNSName", default, deserialize_with = "null_as_default")]
    dns_name: String,
    #[serde(rename = "TailscaleIPs", default, deserialize_with = "null_as_default")]
    tailscale_ips: Vec<String>,
    #[serde(rename = "OS", default, deserialize_with = "null_as_default")]
    os: String,
    #[serde(default, deserialize_with = "null_as_default")]
    online: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    capabilities: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    cap_map: HashMap<String, serde_json::Value>,
}

pub fn tailscale_program_name() -> &'static str {
    if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    }
}

pub fn redact_tailscale_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find("tskey-") {
        out.push_str(&rest[..idx]);
        out.push_str("[REDACTED_TSKEY]");
        let after = &rest[idx + 6..];
        let skip = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
            .unwrap_or(after.len());
        rest = &after[skip..];
    }
    out.push_str(rest);
    out
}

pub fn classify_tailscale_stderr(stderr: &str) -> TailscaleCliError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("logged out")
        || lower.contains("needslogin")
    {
        TailscaleCliError::NotLoggedIn
    } else if lower.contains("not running")
        || lower.contains("failed to connect to local tailscaled")
        || lower.contains("daemon")
        || lower.contains("stopped")
    {
        TailscaleCliError::NotRunning
    } else if lower.contains("permission denied") || lower.contains("access denied") {
        TailscaleCliError::PermissionDenied
    } else if lower.contains("unsupported") || lower.contains("not available") {
        TailscaleCliError::UnsupportedTarget
    } else {
        TailscaleCliError::Unknown
    }
}

pub fn parse_tailscale_status_json(bytes: &[u8]) -> Result<TailscaleStatus, TransportError> {
    if bytes.len() > MAX_TAILSCALE_JSON_BYTES {
        return Err(TransportError::CapacityExceeded {
            max: MAX_TAILSCALE_JSON_BYTES,
        });
    }
    let raw: RawTailscaleStatus =
        serde_json::from_slice(bytes).map_err(|_| TransportError::Tailscale {
            kind: TailscaleCliError::Unknown,
        })?;

    match raw.backend_state.as_str() {
        "Running" => {}
        "NeedsLogin" | "NeedsMachineAuth" => {
            return Err(TransportError::Tailscale {
                kind: TailscaleCliError::NotLoggedIn,
            });
        }
        "Stopped" | "NoState" | "" => {
            return Err(TransportError::Tailscale {
                kind: TailscaleCliError::NotRunning,
            });
        }
        _ => {
            return Err(TransportError::Tailscale {
                kind: TailscaleCliError::Unknown,
            });
        }
    }

    let self_node = raw.self_node.ok_or(TransportError::Tailscale {
        kind: TailscaleCliError::NotRunning,
    })?;
    let cap_https = self_node.cap_map.contains_key("https")
        || self_node
            .capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case("https"));

    let tailnet_name = raw
        .current_tailnet
        .map(|t| t.name.trim().to_owned())
        .filter(|n| !n.is_empty());

    let mut peers: Vec<TailscalePeer> = raw
        .peer
        .into_values()
        .filter(|p| !p.dns_name.trim().is_empty() || !p.host_name.trim().is_empty())
        .take(256)
        .map(|p| TailscalePeer {
            id: p.id,
            host_name: p.host_name,
            dns_name: p.dns_name.trim_end_matches('.').to_owned(),
            tailscale_ips: p.tailscale_ips,
            os: parse_tailscale_os(&p.os),
            online: p.online,
        })
        .collect();
    peers.sort_by(|a, b| a.host_name.cmp(&b.host_name));

    Ok(TailscaleStatus {
        backend_state: raw.backend_state,
        self_id: self_node.id,
        self_dns_name: self_node.dns_name.trim_end_matches('.').to_owned(),
        tailnet_name,
        cap_https,
        peers,
    })
}

pub fn verify_tailscale_serve_target(
    status: &TailscaleStatus,
    pinned_tailnet: Option<&str>,
    pinned_self_id: Option<&str>,
) -> Result<(), TransportError> {
    if status.backend_state != "Running" {
        return Err(TransportError::Tailscale {
            kind: TailscaleCliError::NotRunning,
        });
    }
    if !status.cap_https {
        return Err(TransportError::Tailscale {
            kind: TailscaleCliError::UnsupportedTarget,
        });
    }
    if let Some(expected_tailnet) = pinned_tailnet
        && status.tailnet_name.as_deref() != Some(expected_tailnet)
    {
        return Err(TransportError::Tailscale {
            kind: TailscaleCliError::PermissionDenied,
        });
    }
    if let Some(expected_self) = pinned_self_id
        && status.self_id != expected_self
    {
        return Err(TransportError::Tailscale {
            kind: TailscaleCliError::PermissionDenied,
        });
    }
    Ok(())
}

pub async fn probe_tailscale_peers() -> Result<TailscaleStatus, TransportError> {
    let mut cmd = Command::new(tailscale_program_name());
    cmd.args(["status", "--json"])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in ALLOWED_ENV_VARS {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }

    let mut child = spawn_suspended_tokio(&mut cmd).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            TransportError::Tailscale {
                kind: TailscaleCliError::NotRunning,
            }
        } else {
            TransportError::Io(err)
        }
    })?;
    let tree = ProcessTree::contain(&child)?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task =
        tokio::spawn(async move { read_capped_pipe(stdout_pipe, MAX_TAILSCALE_JSON_BYTES).await });
    let stderr_task = tokio::spawn(async move { read_capped_pipe(stderr_pipe, 16_384).await });

    let status = match tokio::time::timeout(TAILSCALE_PROBE_TIMEOUT, child.wait()).await {
        Ok(res) => {
            tree.mark_root_reaped();
            res?
        }
        Err(_) => {
            #[cfg(unix)]
            tree.end_on_request(TAILSCALE_KILL_GRACE).await;
            #[cfg(not(unix))]
            {
                let _ = child.start_kill();
                tokio::time::sleep(TAILSCALE_KILL_GRACE.min(Duration::from_millis(100))).await;
                let _ = tree.terminate();
            }
            let _ = child.wait().await;
            tree.mark_root_reaped();
            return Err(TransportError::Timeout);
        }
    };

    let stdout_bytes = stdout_task.await.unwrap_or_else(|_| Ok(Some(Vec::new())))?;
    let stderr_bytes = stderr_task
        .await
        .unwrap_or_else(|_| Ok(Some(Vec::new())))?
        .unwrap_or_default();

    let Some(json_bytes) = stdout_bytes else {
        return Err(TransportError::CapacityExceeded {
            max: MAX_TAILSCALE_JSON_BYTES,
        });
    };
    if !status.success() {
        let stderr_str = String::from_utf8_lossy(&stderr_bytes);
        return Err(TransportError::Tailscale {
            kind: classify_tailscale_stderr(&stderr_str),
        });
    }
    parse_tailscale_status_json(&json_bytes)
}

async fn read_capped_pipe<R: AsyncReadExt + Unpin>(
    pipe: Option<R>,
    limit: usize,
) -> Result<Option<Vec<u8>>, TransportError> {
    let Some(mut reader) = pipe else {
        return Ok(Some(Vec::new()));
    };
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            return Ok(Some(buf));
        }
        if buf.len() + n > limit {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn parse_tailscale_os(raw: &str) -> Option<RemoteOsKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "linux" => Some(RemoteOsKind::Linux),
        "macos" | "darwin" => Some(RemoteOsKind::MacOs),
        "windows" => Some(RemoteOsKind::Windows),
        _ => None,
    }
}

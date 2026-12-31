//! Bounded `tailscale status --json` discovery with `env_clear()` allowlist,
//! `3.5 s` timeout, `500 ms` kill grace, `2 MiB` stdout cap, pinned tailnet
//! verification (`#64479`), and closed error enum so `tskey-...` never leaks.

use std::collections::HashMap;
use std::time::Duration;

use sage_host_protocol::id::RemoteOsKind;
use serde::Deserialize;

pub use crate::tailscale_cli::classify_tailscale_stderr;
use crate::tailscale_cli::run_tailscale;
use crate::{TailscaleCliError, TransportError};

pub const MAX_TAILSCALE_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const TAILSCALE_PROBE_TIMEOUT: Duration = Duration::from_millis(3500);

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

pub const TAILSCALE_DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(5);

#[derive(Clone)]
enum CachedProbeError {
    Tailscale(TailscaleCliError),
    Timeout,
    CapacityExceeded(usize),
    Other(String),
}

impl From<&TransportError> for CachedProbeError {
    fn from(err: &TransportError) -> Self {
        match err {
            TransportError::Tailscale { kind } => Self::Tailscale(*kind),
            TransportError::Timeout => Self::Timeout,
            TransportError::CapacityExceeded { max } => Self::CapacityExceeded(*max),
            other => Self::Other(other.to_string()),
        }
    }
}

impl From<CachedProbeError> for TransportError {
    fn from(err: CachedProbeError) -> Self {
        match err {
            CachedProbeError::Tailscale(kind) => Self::Tailscale { kind },
            CachedProbeError::Timeout => Self::Timeout,
            CachedProbeError::CapacityExceeded(max) => Self::CapacityExceeded { max },
            CachedProbeError::Other(msg) => Self::Io(std::io::Error::other(msg)),
        }
    }
}

type ProbeWatchRx = tokio::sync::watch::Receiver<Option<Result<TailscaleStatus, CachedProbeError>>>;

struct DiscoveryCacheInner {
    cached: Option<(std::time::Instant, TailscaleStatus)>,
    in_flight: Option<(u64, ProbeWatchRx)>,
    epoch: u64,
    ttl: Duration,
}

pub struct TailscaleDiscoveryCache {
    inner: std::sync::Mutex<DiscoveryCacheInner>,
}

impl TailscaleDiscoveryCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            inner: std::sync::Mutex::new(DiscoveryCacheInner {
                cached: None,
                in_flight: None,
                epoch: 0,
                ttl,
            }),
        }
    }

    pub fn invalidate(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached = None;
        guard.in_flight = None;
        guard.epoch = guard.epoch.wrapping_add(1);
    }

    pub async fn probe_with<F, Fut>(&self, probe_fn: F) -> Result<TailscaleStatus, TransportError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<TailscaleStatus, TransportError>>,
    {
        let (wait_rx, start_epoch, tx) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = std::time::Instant::now();
            if let Some((at, status)) = &guard.cached
                && now.saturating_duration_since(*at) < guard.ttl
            {
                return Ok(status.clone());
            }
            if let Some((_, rx)) = &guard.in_flight {
                (Some(rx.clone()), guard.epoch, None)
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                let epoch = guard.epoch;
                guard.in_flight = Some((epoch, rx));
                (None, epoch, Some(tx))
            }
        };

        if let Some(mut rx) = wait_rx {
            loop {
                if let Some(res) = rx.borrow().clone() {
                    return res.map_err(TransportError::from);
                }
                if rx.changed().await.is_err() {
                    return Err(TransportError::Closed);
                }
            }
        }

        struct FlightCleanup<'a> {
            cache: &'a TailscaleDiscoveryCache,
            epoch: u64,
            settled: bool,
        }
        impl Drop for FlightCleanup<'_> {
            fn drop(&mut self) {
                if !self.settled {
                    let mut guard = self
                        .cache
                        .inner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if guard
                        .in_flight
                        .as_ref()
                        .is_some_and(|(e, _)| *e == self.epoch)
                    {
                        guard.in_flight = None;
                    }
                }
            }
        }

        let mut cleanup = FlightCleanup {
            cache: self,
            epoch: start_epoch,
            settled: false,
        };
        let outcome = probe_fn().await;
        let broadcast_val = match &outcome {
            Ok(status) => Ok(status.clone()),
            Err(err) => Err(CachedProbeError::from(err)),
        };
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard
                .in_flight
                .as_ref()
                .is_some_and(|(e, _)| *e == start_epoch)
            {
                guard.in_flight = None;
            }
            if guard.epoch == start_epoch
                && let Ok(status) = &outcome
            {
                guard.cached = Some((std::time::Instant::now(), status.clone()));
            }
        }
        cleanup.settled = true;
        if let Some(tx) = tx {
            let _ = tx.send(Some(broadcast_val));
        }
        outcome
    }
}

static GLOBAL_TAILSCALE_DISCOVERY_CACHE: std::sync::OnceLock<TailscaleDiscoveryCache> =
    std::sync::OnceLock::new();

fn global_discovery_cache() -> &'static TailscaleDiscoveryCache {
    GLOBAL_TAILSCALE_DISCOVERY_CACHE
        .get_or_init(|| TailscaleDiscoveryCache::new(TAILSCALE_DISCOVERY_CACHE_TTL))
}

/// Clears the cached `probe_tailscale_peers` snapshot (call on auth, tailnet, or route errors).
pub fn invalidate_tailscale_discovery_cache() {
    global_discovery_cache().invalidate();
}

pub async fn probe_tailscale_peers() -> Result<TailscaleStatus, TransportError> {
    global_discovery_cache()
        .probe_with(|| async {
            let output = run_tailscale(&["status", "--json"], TAILSCALE_PROBE_TIMEOUT).await?;
            parse_tailscale_status_json(&output)
        })
        .await
}

pub async fn probe_tailscale_peers_fresh() -> Result<TailscaleStatus, TransportError> {
    invalidate_tailscale_discovery_cache();
    probe_tailscale_peers().await
}

fn parse_tailscale_os(raw: &str) -> Option<RemoteOsKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "linux" => Some(RemoteOsKind::Linux),
        "macos" | "darwin" => Some(RemoteOsKind::MacOs),
        "windows" => Some(RemoteOsKind::Windows),
        _ => None,
    }
}

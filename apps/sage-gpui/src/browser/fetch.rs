//! Cross-platform URL validation and cached loopback dev-server probing (`B2`, `R4`).

use std::net::{Ipv6Addr, SocketAddr, TcpStream};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use url::Url;

pub const MAX_URL_BYTES: usize = 2048;
const DEV_PROBE_TIMEOUT: Duration = Duration::from_millis(35);
pub const DEV_PROBE_CACHE_TTL: Duration = Duration::from_secs(10);

/// Common local development server ports probed off-thread for New Tab suggestions (`B2`).
pub const COMMON_DEV_PORTS: &[u16] = &[3000, 5173, 4173, 8080, 8000, 4200];

#[derive(Default)]
struct DevServerProbeCache {
    last_ports_key: Vec<u16>,
    last_ports: Vec<u16>,
    cached_at: Option<Instant>,
    in_flight: bool,
}

static DEV_PROBE_CACHE: OnceLock<(Mutex<DevServerProbeCache>, Condvar)> = OnceLock::new();

fn probe_cache() -> &'static (Mutex<DevServerProbeCache>, Condvar) {
    DEV_PROBE_CACHE.get_or_init(|| (Mutex::new(DevServerProbeCache::default()), Condvar::new()))
}

fn port_is_listening_loopback(port: u16) -> bool {
    let v4 = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&v4, DEV_PROBE_TIMEOUT).is_ok() {
        return true;
    }
    let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&v6, DEV_PROBE_TIMEOUT).is_ok()
}

/// Probes loopback (`127.0.0.1` and `::1`) for listening local dev servers with a short bounded
/// timeout. Must run on a background thread; returns only ports that accepted a TCP connection.
pub fn detect_local_dev_servers(ports: &[u16]) -> Vec<u16> {
    ports
        .iter()
        .copied()
        .filter(|&port| port_is_listening_loopback(port))
        .collect()
}

/// Cached, coalesced local dev-server probe (`R4`/`P2-8`):
/// - Serves cached results for up to `DEV_PROBE_CACHE_TTL` (10 s) when probing the same port set.
/// - Coalesces concurrent callers onto a single in-flight probe.
pub fn cached_local_dev_servers(ports: &[u16], force_refresh: bool) -> Vec<u16> {
    let (mu, cv) = probe_cache();
    let mut guard = super::cdp_wire::lock(mu);
    loop {
        if !force_refresh
            && guard.last_ports_key.as_slice() == ports
            && let Some(ts) = guard.cached_at
            && ts.elapsed() < DEV_PROBE_CACHE_TTL
        {
            return guard.last_ports.clone();
        }
        if guard.in_flight {
            guard = cv
                .wait(guard)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !guard.in_flight
                && guard.last_ports_key.as_slice() == ports
                && guard.cached_at.is_some()
            {
                return guard.last_ports.clone();
            }
            continue;
        }
        guard.in_flight = true;
        break;
    }
    drop(guard);

    let ports_found = detect_local_dev_servers(ports);

    let mut guard = super::cdp_wire::lock(mu);
    guard.last_ports_key = ports.to_vec();
    guard.last_ports = ports_found.clone();
    guard.cached_at = Some(Instant::now());
    guard.in_flight = false;
    cv.notify_all();
    ports_found
}

/// Returns the latest cached local dev-server ports without initiating a network probe.
pub fn cached_dev_servers_snapshot() -> Vec<u16> {
    let guard = super::cdp_wire::lock(&probe_cache().0);
    if guard
        .cached_at
        .is_some_and(|ts| ts.elapsed() < DEV_PROBE_CACHE_TTL)
    {
        guard.last_ports.clone()
    } else {
        Vec::new()
    }
}

/// Validates and normalizes user-entered URLs, admitting only `http` and `https`.
pub fn validate_and_normalize_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter an http:// or https:// URL.".to_owned());
    }
    if trimmed.len() > MAX_URL_BYTES {
        return Err("URL exceeds 2048 bytes.".to_owned());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("URL contains control characters.".to_owned());
    }

    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else if trimmed.starts_with("localhost")
        || trimmed.starts_with("127.0.0.1")
        || trimmed.starts_with("[::1]")
    {
        format!("http://{trimmed}")
    } else {
        format!("https://{trimmed}")
    };

    let parsed = Url::parse(&candidate).map_err(|err| format!("Invalid URL: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported scheme '{}': only http and https are allowed.",
            parsed.scheme()
        ));
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || authority_contains_at(&candidate)
    {
        return Err("URLs with embedded credentials (userinfo) are not allowed.".to_owned());
    }
    if parsed.host_str().is_none() {
        return Err("URL must include a valid host.".to_owned());
    }
    let serialized = parsed.as_str();
    if serialized.contains('"') || serialized.contains('`') {
        return Err("URL contains disallowed characters.".to_owned());
    }
    Ok(parsed)
}

fn authority_contains_at(url: &str) -> bool {
    let Some((_, after_scheme)) = url.split_once("://") else {
        return false;
    };
    let authority = after_scheme
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or("");
    authority.contains('@')
}

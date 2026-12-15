//! Cross-platform URL validation and bounded non-blocking HTTP preview fetch.

use std::io::{Read, Write};
use std::net::{Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use url::Url;

const MAX_URL_BYTES: usize = 2048;
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const DEV_PROBE_TIMEOUT: Duration = Duration::from_millis(35);
pub const DEV_PROBE_CACHE_TTL: Duration = Duration::from_secs(10);
const MAX_SNIPPET_CHARS: usize = 1200;
const MAX_SNIPPET_LINES: usize = 24;

/// Common local development server ports probed off-thread for New Tab suggestions (`B2`).
pub const COMMON_DEV_PORTS: &[u16] = &[3000, 5173, 4173, 8080, 8000, 4200];

#[derive(Default)]
struct DevServerProbeCache {
    last_ports: Vec<u16>,
    cached_at: Option<Instant>,
    in_flight: bool,
}

static DEV_PROBE_CACHE: OnceLock<(Mutex<DevServerProbeCache>, Condvar)> = OnceLock::new();
static DEV_PROBE_RUNS: AtomicUsize = AtomicUsize::new(0);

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

/// Cached, coalesced local dev-server probe for `COMMON_DEV_PORTS` (`R4`):
/// - Serves cached results for up to `DEV_PROBE_CACHE_TTL` (10 s).
/// - Coalesces concurrent callers onto a single in-flight probe.
pub fn cached_local_dev_servers(ports: &[u16], force_refresh: bool) -> Vec<u16> {
    if ports != COMMON_DEV_PORTS {
        DEV_PROBE_RUNS.fetch_add(1, Ordering::Relaxed);
        return detect_local_dev_servers(ports);
    }
    let (lock, cv) = probe_cache();
    let mut guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    loop {
        if !force_refresh
            && let Some(ts) = guard.cached_at
            && ts.elapsed() < DEV_PROBE_CACHE_TTL
        {
            return guard.last_ports.clone();
        }
        if guard.in_flight {
            guard = cv
                .wait(guard)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !guard.in_flight && guard.cached_at.is_some() {
                return guard.last_ports.clone();
            }
            continue;
        }
        guard.in_flight = true;
        break;
    }
    drop(guard);

    DEV_PROBE_RUNS.fetch_add(1, Ordering::Relaxed);
    let ports_found = detect_local_dev_servers(ports);

    let mut guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.last_ports = ports_found.clone();
    guard.cached_at = Some(Instant::now());
    guard.in_flight = false;
    cv.notify_all();
    ports_found
}

/// Returns the latest cached local dev-server ports without initiating a network probe.
pub fn cached_dev_servers_snapshot() -> Vec<u16> {
    let (lock, _) = probe_cache();
    let guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard
        .cached_at
        .is_some_and(|ts| ts.elapsed() < DEV_PROBE_CACHE_TTL)
    {
        guard.last_ports.clone()
    } else {
        Vec::new()
    }
}

/// Total number of actual loopback dev-server probes executed (used by contract tests).
pub fn dev_server_probe_count() -> usize {
    DEV_PROBE_RUNS.load(Ordering::Relaxed)
}

/// Clears the dev-server probe cache and resets the probe counter (used by contract tests).
pub fn reset_dev_server_probe_cache() {
    let (lock, cv) = probe_cache();
    let mut guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.last_ports.clear();
    guard.cached_at = None;
    guard.in_flight = false;
    DEV_PROBE_RUNS.store(0, Ordering::Relaxed);
    cv.notify_all();
}

#[derive(Debug, Clone)]
pub(super) struct PreviewDocument {
    pub url: String,
    pub host: String,
    pub status_code: u16,
    pub status_text: String,
    pub content_type: String,
    pub title: String,
    pub snippet: String,
    pub redirect_location: Option<String>,
    pub bytes_read: usize,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub(super) enum PreviewState {
    #[default]
    Idle,
    Loaded(PreviewDocument),
    ExternalOnly {
        url: String,
        host: String,
        reason: String,
    },
    Error {
        url: String,
        message: String,
    },
}

/// Validates and normalizes user-entered URLs, admitting only `http` and `https`.
pub(super) fn validate_and_normalize_url(raw: &str) -> Result<Url, String> {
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
    if parsed.host_str().is_none() {
        return Err("URL must include a valid host.".to_owned());
    }
    let serialized = parsed.as_str();
    if serialized.contains('"') || serialized.contains('`') {
        return Err("URL contains disallowed characters.".to_owned());
    }
    Ok(parsed)
}

/// Bounded HTTP preview fetch intended to run on a background thread (never UI thread).
pub(super) fn fetch_preview(raw: &str) -> PreviewState {
    let parsed = match validate_and_normalize_url(raw) {
        Ok(url) => url,
        Err(message) => {
            return PreviewState::Error {
                url: raw.trim().to_owned(),
                message,
            };
        }
    };
    let url_str = parsed.to_string();
    let host = parsed.host_str().unwrap_or("localhost").to_owned();

    if parsed.scheme() == "https" {
        return PreviewState::ExternalOnly {
            url: url_str,
            host,
            reason: "HTTPS pages open in your system browser with full TLS & cookie isolation."
                .to_owned(),
        };
    }

    let port = parsed.port_or_known_default().unwrap_or(80);
    let addr = match (host.as_str(), port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut iter| iter.next())
    {
        Some(addr) => addr,
        None => {
            return PreviewState::Error {
                url: url_str,
                message: format!("Could not resolve host '{host}:{port}'."),
            };
        }
    };

    let started = Instant::now();
    let mut stream = match TcpStream::connect_timeout(&addr, IO_TIMEOUT) {
        Ok(stream) => stream,
        Err(err) => {
            return PreviewState::Error {
                url: url_str,
                message: format!("Could not connect to {host}:{port} ({err})."),
            };
        }
    };
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_owned(),
    };
    let host_header = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let req = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Sage-GPUI/0.1\r\n\
         Accept: text/html,application/json,text/plain;q=0.9,*/*;q=0.8\r\nConnection: close\r\n\r\n"
    );
    if let Err(err) = stream.write_all(req.as_bytes()) {
        return PreviewState::Error {
            url: url_str,
            message: format!("Failed to send HTTP request: {err}"),
        };
    }

    let mut raw_bytes = Vec::new();
    let _ = stream.take(MAX_RESPONSE_BYTES).read_to_end(&mut raw_bytes);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if raw_bytes.is_empty() {
        return PreviewState::Error {
            url: url_str,
            message: "Server closed the connection without sending a response.".to_owned(),
        };
    }

    let raw_text = String::from_utf8_lossy(&raw_bytes);
    let (head, body) = split_headers_and_body(&raw_text);
    let (status_code, status_text) = parse_status_line(head);
    let content_type = find_header(head, "content-type").unwrap_or_else(|| "text/plain".to_owned());
    let redirect_location = find_header(head, "location");
    let is_html = content_type.to_ascii_lowercase().contains("html");
    let title = if is_html {
        extract_html_title(body).unwrap_or_else(|| host_header.clone())
    } else {
        host_header
    };
    let snippet = if is_html {
        extract_html_snippet(body)
    } else {
        truncate_snippet(body)
    };

    PreviewState::Loaded(PreviewDocument {
        url: url_str,
        host,
        status_code,
        status_text,
        content_type,
        title,
        snippet,
        redirect_location,
        bytes_read: raw_bytes.len(),
        elapsed_ms,
    })
}

fn split_headers_and_body(raw: &str) -> (&str, &str) {
    if let Some(pos) = raw.find("\r\n\r\n") {
        (&raw[..pos], &raw[pos + 4..])
    } else if let Some(pos) = raw.find("\n\n") {
        (&raw[..pos], &raw[pos + 2..])
    } else {
        (raw, "")
    }
}

fn parse_status_line(head: &str) -> (u16, String) {
    let first = head.lines().next().unwrap_or_default().trim();
    let mut parts = first.splitn(3, ' ');
    let _proto = parts.next();
    let code = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let reason = parts.next().unwrap_or("Unknown").trim().to_owned();
    (code, reason)
}

fn find_header(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case(name) {
            Some(v.trim().to_owned())
        } else {
            None
        }
    })
}

fn extract_html_title(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let open = lower.find("<title")?;
    let after_open = open + lower[open..].find('>')? + 1;
    let close = after_open + lower[after_open..].find("</title>")?;
    let title = body[after_open..close]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

fn extract_html_snippet(html: &str) -> String {
    let stripped = strip_tag_block(&strip_tag_block(html, "script"), "style");
    let mut out = String::new();
    let mut in_tag = false;
    for ch in stripped.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !out.ends_with('\n') && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
        if out.len() >= MAX_SNIPPET_CHARS * 2 {
            break;
        }
    }
    truncate_snippet(&out)
}

fn strip_tag_block(input: &str, tag: &str) -> String {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel_start) = lower[cursor..].find(&open_pat) {
        let start = cursor + rel_start;
        out.push_str(&input[cursor..start]);
        if let Some(rel_end) = lower[start..].find(&close_pat) {
            cursor = start + rel_end + close_pat.len();
        } else {
            return out;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn truncate_snippet(text: &str) -> String {
    let mut lines = Vec::new();
    let mut chars = 0usize;
    for raw_line in text.lines() {
        let cleaned = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            continue;
        }
        if lines.len() >= MAX_SNIPPET_LINES || chars >= MAX_SNIPPET_CHARS {
            break;
        }
        let remaining = MAX_SNIPPET_CHARS.saturating_sub(chars);
        let piece: String = cleaned.chars().take(remaining).collect();
        chars += piece.chars().count();
        lines.push(piece);
    }
    if lines.is_empty() {
        "(empty response body)".to_owned()
    } else {
        lines.join("\n")
    }
}

//! Pure BP-2 omnibox URL/search classification, security-icon mapping, URL display formatting,
//! and history suggestion querying. Single source of truth shared with New Tab launcher.

use sage_browser::BrowsingHistory;
use sage_host_protocol::id::HostId;
use sage_workbench_store::SearchEngine;
use url::Url;

use super::fetch::validate_and_normalize_url;

pub const MAX_OMNIBOX_SUGGESTIONS: usize = 6;

/// Extracts a clean `scheme://host[:port]` origin from an HTTP(S) URL.
pub fn origin_of_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    (!origin.is_empty() && origin != "null").then_some(origin)
}

pub(super) fn host_of_url(raw: &str) -> Option<String> {
    Some(Url::parse(raw).ok()?.host_str()?.to_owned())
}

/// Result of resolving user input submitted in the browser address bar or NTP search box (`BP-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmniboxDecision {
    Navigate(String),
    Refused(String),
}

/// One history-backed address-bar suggestion row (`BP-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmniboxSuggestion {
    pub url: String,
    pub title: String,
}

/// Security / transport indicator shown at the left of the browser address bar (`BP-2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlSecurityKind {
    Empty,
    SecureHttps,
    Loopback,
    InsecureHttp,
    Failed,
}

pub fn url_security_kind(url: Option<&str>) -> UrlSecurityKind {
    let Some(raw) = url.map(str::trim).filter(|s| !s.is_empty()) else {
        return UrlSecurityKind::Empty;
    };
    let Ok(parsed) = Url::parse(raw) else {
        return UrlSecurityKind::Empty;
    };
    match parsed.scheme() {
        "https" => UrlSecurityKind::SecureHttps,
        "http" => {
            let host = parsed.host_str().unwrap_or("");
            if host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]" {
                UrlSecurityKind::Loopback
            } else {
                UrlSecurityKind::InsecureHttp
            }
        }
        _ => UrlSecurityKind::Empty,
    }
}

/// Shared URL-vs-search detector used by BOTH the Browser omnibox (`BP-2`) and New Tab launcher.
pub fn looks_like_url(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower == "localhost"
        || lower.starts_with("localhost:")
        || lower.starts_with("localhost/")
        || lower.starts_with("127.0.0.1")
        || lower.starts_with("[::1]")
    {
        return true;
    }
    if s.contains('\\') || s.contains("://") {
        return false;
    }
    let host_part = s.split('/').next().unwrap_or(s);
    let host_only = host_part.split(':').next().unwrap_or(host_part);
    if host_only.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let Some((prefix, tld)) = host_only.rsplit_once('.') else {
        return false;
    };
    !prefix.is_empty()
        && !prefix.starts_with('.')
        && tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_alphabetic())
        && matches!(
            tld.to_ascii_lowercase().as_str(),
            "com"
                | "org"
                | "net"
                | "io"
                | "dev"
                | "app"
                | "ai"
                | "co"
                | "edu"
                | "gov"
                | "local"
                | "rs"
                | "uk"
                | "de"
                | "fr"
                | "jp"
                | "ca"
                | "in"
                | "me"
                | "sh"
                | "gg"
                | "xyz"
                | "info"
                | "site"
                | "cloud"
                | "tech"
                | "example"
        )
}

/// Builds a percent-encoded search URL for the user's configured search engine (`BP-2`).
pub fn search_url(engine: SearchEngine, query: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    match engine {
        SearchEngine::Google => format!("https://www.google.com/search?q={encoded}"),
        SearchEngine::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded}"),
        SearchEngine::Bing => format!("https://www.bing.com/search?q={encoded}"),
    }
}

/// Formats a URL for the unfocused address bar respecting Settings -> Show Full URL (`BP-2`, `GG4`).
/// At rest (`show_full_url == false`), shows host only (plus `:port` if non-default), matching
/// `04-loaded.png`. When `show_full_url == true` (or focused), shows the complete URL.
pub fn format_display_url(raw: &str, show_full_url: bool) -> String {
    if show_full_url {
        return raw.to_owned();
    }
    let Ok(parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return raw.to_owned();
    };
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Formats a URL for history/omnibox suggestion rows (`P3-8`): preserves host + path so distinct
/// pages on the same origin remain distinguishable while keeping the unfocused address bar host-only.
pub fn format_suggestion_url(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    if parsed.host_str().is_none() {
        return raw.to_owned();
    }
    let mut out = format_display_url(raw, false);
    let path = parsed.path();
    if !path.is_empty() && path != "/" {
        out.push_str(path.trim_end_matches('/'));
    }
    if let Some(q) = parsed.query()
        && !q.is_empty()
    {
        out.push('?');
        out.push_str(q);
    }
    out
}

fn is_refused_local_or_unsafe(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    let is_http = lower.starts_with("http://") || lower.starts_with("https://");
    if trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.contains('\\')
        || (!is_http && has_windows_env_var_segment(trimmed))
        || has_url_userinfo_prefix(trimmed)
    {
        return true;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    lower.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && !matches!(scheme, "http" | "https" | "localhost")
            && (lower.contains("://")
                || matches!(
                    scheme,
                    "file"
                        | "javascript"
                        | "data"
                        | "about"
                        | "chrome"
                        | "edge"
                        | "view-source"
                        | "blob"
                        | "ftp"
                        | "mailto"
                        | "ws"
                        | "wss"
                ))
    })
}

fn has_windows_env_var_segment(trimmed: &str) -> bool {
    let parts: Vec<&str> = trimmed.split('%').collect();
    let between_signs = parts[..parts.len() - 1].iter().skip(1).step_by(2);
    between_signs.map(|part| part.as_bytes()).any(|name| {
        let is_hex_escape = name.len() == 2 && name.iter().all(u8::is_ascii_hexdigit);
        !is_hex_escape
            && name
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    })
}

fn has_url_userinfo_prefix(trimmed: &str) -> bool {
    if trimmed.contains(char::is_whitespace) {
        return false;
    }
    let rest = trimmed
        .split_once("://")
        .map_or(trimmed, |(_, after)| after);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

/// Strips URL fragments and sensitive query parameters (OAuth codes, tokens, secrets)
/// before writing to `browsing-history.db` (`X2`, `P3-9`, `S2`/`KK16`), preserving non-sensitive
/// query encoding verbatim (never turning `%20` into `+`).
pub fn sanitize_history_url(raw: &str) -> Option<String> {
    let mut parsed = Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    parsed.set_fragment(None);
    super::viewport_hygiene::strip_sensitive_query(&mut parsed);
    Some(parsed.to_string())
}

fn navigate_or_refuse(url: &str) -> OmniboxDecision {
    match validate_and_normalize_url(url) {
        Ok(url) => OmniboxDecision::Navigate(url.to_string()),
        Err(err) => OmniboxDecision::Refused(err.public_message()),
    }
}

/// Strict BP-2 omnibox decision order:
/// 1. Selected history suggestion (validated http/https)
/// 2. Refuse local / UNC / dangerous schemes (never falls through to search)
/// 3. `looks_like_url` -> normalize as `http`/`https`
/// 4. Otherwise -> configured search engine URL
pub fn resolve_omnibox_input(
    raw: &str,
    selected_suggestion: Option<&str>,
    engine: SearchEngine,
) -> OmniboxDecision {
    if let Some(sel) = selected_suggestion.map(str::trim).filter(|s| !s.is_empty()) {
        return navigate_or_refuse(sel);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return OmniboxDecision::Refused("Enter a URL or search query.".to_owned());
    }
    if is_refused_local_or_unsafe(trimmed) {
        return OmniboxDecision::Refused(
            "Local files, UNC paths, and non-HTTP schemes cannot be opened in the browser."
                .to_owned(),
        );
    }
    if looks_like_url(trimmed) {
        return navigate_or_refuse(trimmed);
    }
    OmniboxDecision::Navigate(search_url(engine, trimmed))
}

/// Omnibox host badge shown when browsing through a remote host SOCKS5 tunnel (`M2b`).
pub(crate) fn remote_omnibox_badge_label(
    host_id: HostId,
    host_name: Option<&str>,
) -> Option<String> {
    let HostId::Remote(iid) = host_id else {
        return None;
    };
    let name = host_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| iid.short_fingerprint(), str::to_owned);
    Some(format!("Remote · {name}"))
}

/// Logical dev-server URL stored in history/tabs for both local and remote hosts (`M2b`).
pub(crate) fn logical_dev_server_url(port: u16) -> String {
    format!("http://localhost:{port}")
}

/// Section heading for New Tab dev-server chips scoped to the active host (`M2b`).
pub(crate) fn dev_server_section_title(host_id: HostId, host_name: Option<&str>) -> String {
    match host_id {
        HostId::Local => "Running on this machine".to_owned(),
        HostId::Remote(iid) => {
            let name = host_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| iid.short_fingerprint(), str::to_owned);
            format!("Running on {name}")
        }
    }
}

/// Empty-state message for New Tab dev-server chips scoped to the active host (`M2b`).
pub(crate) fn dev_server_empty_message(host_id: HostId) -> &'static str {
    if host_id.is_remote() {
        "No listening dev ports detected on this remote host."
    } else {
        "No local dev servers detected on common ports."
    }
}

/// Queries up to 6 distinct history suggestions matching `query` (runs off UI thread).
/// An empty query returns the most recent distinct visited URLs (`GG1`, ref `02-ntp-focused-suggestions.png`).
pub fn query_history_suggestions(history: &BrowsingHistory, query: &str) -> Vec<OmniboxSuggestion> {
    let q = query.trim();
    let Ok(page) = history.page(q.to_owned(), None, 24) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    page.visits
        .into_iter()
        .filter(|v| seen.insert(v.url.clone()))
        .take(MAX_OMNIBOX_SUGGESTIONS)
        .map(|v| {
            let title = v
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| format_display_url(&v.url, false));
            OmniboxSuggestion { url: v.url, title }
        })
        .collect()
}

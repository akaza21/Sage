//! Pure BP-2 omnibox URL/search classification, security-icon mapping, URL display formatting,
//! and history suggestion querying. Single source of truth shared with New Tab launcher.

use sage_browser::BrowsingHistory;
use sage_workbench_store::SearchEngine;
use url::Url;

use super::fetch::validate_and_normalize_url;

pub const MAX_OMNIBOX_SUGGESTIONS: usize = 6;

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

/// Formats a URL for the unfocused address bar respecting Settings -> Show Full URL (`BP-2`).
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
    let mut out = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let path = parsed.path();
    if path != "/" {
        out.push_str(path);
    }
    if let Some(q) = parsed.query() {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = parsed.fragment() {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn is_refused_local_or_unsafe(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("\\\\") || lower.starts_with("//") {
        return true;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if let Some((scheme, _)) = lower.split_once(':')
        && !scheme.is_empty()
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
    {
        return true;
    }
    false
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
        return match validate_and_normalize_url(sel) {
            Ok(url) => OmniboxDecision::Navigate(url.to_string()),
            Err(err) => OmniboxDecision::Refused(err),
        };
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
        return match validate_and_normalize_url(trimmed) {
            Ok(url) => OmniboxDecision::Navigate(url.to_string()),
            Err(err) => OmniboxDecision::Refused(err),
        };
    }
    OmniboxDecision::Navigate(search_url(engine, trimmed))
}

/// Queries up to 6 distinct history suggestions matching `query` (runs off UI thread).
pub fn query_history_suggestions(history: &BrowsingHistory, query: &str) -> Vec<OmniboxSuggestion> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let Ok(page) = history.page(q.to_owned(), None, 24) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(MAX_OMNIBOX_SUGGESTIONS);
    for v in page.visits {
        if !seen.insert(v.url.clone()) {
            continue;
        }
        let title = v
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format_display_url(&v.url, false));
        out.push(OmniboxSuggestion { url: v.url, title });
        if out.len() >= MAX_OMNIBOX_SUGGESTIONS {
            break;
        }
    }
    out
}

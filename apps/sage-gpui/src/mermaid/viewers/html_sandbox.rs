//! Sandboxed HTML validation, CSP injection, and ephemeral loopback server.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use uuid::Uuid;

use super::super::sanitize::contains_local_or_unc_path;

pub const MAX_HTML_BYTES: usize = 512 * 1024;
pub const ARTIFACT_TOKEN_HEADER: &str = "X-Sage-Artifact-Token";

/// Strict HTTP Content-Security-Policy for sandboxed HTML artifact previews.
///
/// `sandbox allow-scripts;` assigns an opaque `null` origin and disables forms, popups,
/// top-level navigation, downloads, modals, and same-origin access while still allowing
/// self-contained inline scripts and styles.
pub const SANDBOX_HTTP_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; child-src 'none'; object-src 'none'; media-src 'none'; worker-src 'none'; manifest-src 'none'; frame-ancestors 'none'; sandbox allow-scripts;";

/// Meta-tag subset of `SANDBOX_HTTP_CSP` (excludes HTTP-header-only directives `sandbox` and `frame-ancestors`).
pub const SANDBOX_META_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; child-src 'none'; object-src 'none'; media-src 'none'; worker-src 'none'; manifest-src 'none';";

/// Validates an HTML artifact payload against size caps, `file://`, `smb://`, and UNC paths.
pub fn validate_html_artifact(raw: &str) -> Result<(), String> {
    if raw.len() > MAX_HTML_BYTES {
        return Err(format!(
            "HTML artifact exceeds the {} KiB limit.",
            MAX_HTML_BYTES / 1024
        ));
    }
    if contains_local_or_unc_path(raw) {
        return Err("HTML preview blocked unsafe `file://`, `smb://`, or UNC path.".into());
    }
    Ok(())
}

/// Wraps validated HTML with a strict sandbox CSP meta tag and returns a `data:text/html;charset=utf-8,...` URI.
pub fn build_sandboxed_html_data_url(raw: &str) -> Result<String, String> {
    validate_html_artifact(raw)?;
    let doc = inject_sandbox_csp(raw);
    let mut encoded = String::with_capacity(doc.len() + 64);
    encoded.push_str("data:text/html;charset=utf-8,");
    for b in doc.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(*b as char);
        } else {
            encoded.push_str(&format!("%{:02X}", b));
        }
    }
    Ok(encoded)
}

const SAGE_DARK_TOKENS: &str = "color-scheme:dark;--sage-bg:#121213;--sage-surface:#1a1a1b;--sage-fg:#ececed;--sage-muted:#84848a;--sage-border:#222223;--sage-accent:#4b8ce6;--sage-success:#6bb87b;--sage-warning:#e5a43b;--sage-danger:#e05d5d;--sage-chart-1:#4b8ce6;--sage-chart-2:#6bb87b;--sage-chart-3:#e5a43b;--sage-chart-4:#a78bfa;--sage-chart-5:#eb8a60;--sage-chart-6:#38bdf8;--sage-mark-bg:rgba(75,140,230,.24);--sage-mark-hover:rgba(75,140,230,.38);--sage-mark-border:rgba(75,140,230,.72);";
const SAGE_LIGHT_TOKENS: &str = "color-scheme:light;--sage-bg:#ffffff;--sage-surface:#f9f9fa;--sage-fg:#111114;--sage-muted:#52525b;--sage-border:#e6e6ea;--sage-accent:#2563eb;--sage-success:#256d34;--sage-warning:#b45309;--sage-danger:#b82e2b;--sage-chart-1:#2563eb;--sage-chart-2:#256d34;--sage-chart-3:#b45309;--sage-chart-4:#6441c4;--sage-chart-5:#c25124;--sage-chart-6:#0284c7;--sage-mark-bg:rgba(59,130,246,.18);--sage-mark-hover:rgba(59,130,246,.30);--sage-mark-border:rgba(37,99,235,.68);";
const SAGE_SHARED_AND_MARK_CSS: &str = "--sage-radius:8px;--sage-font-sans:\"Google Sans Flex\",system-ui,-apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif;--sage-font-mono:\"Cascadia Code\",\"JetBrains Mono\",ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;}mark[data-sage-mark-id]{background:var(--sage-mark-bg);color:inherit;border-radius:2px;border-bottom:1.5px solid var(--sage-mark-border);padding:0 1px;cursor:pointer;transition:background .12s ease}mark[data-sage-mark-id]:hover,mark[data-sage-mark-id][data-sage-hover=\"1\"]{background:var(--sage-mark-hover)}#sage-mark-tooltip[data-sage-internal=\"1\"]{position:fixed;z-index:2147483647;pointer-events:none;max-width:260px;padding:6px 9px;border-radius:6px;background:var(--sage-surface);color:var(--sage-fg);border:1px solid var(--sage-border);box-shadow:0 6px 20px rgba(0,0,0,.28);font:500 12px/1.35 var(--sage-font-sans);display:none;white-space:normal;word-break:break-word}#sage-mark-tooltip[data-sage-internal=\"1\"] .sage-mt-meta{margin-top:3px;font:400 10.5px/1.3 var(--sage-font-sans);color:var(--sage-muted)}";

pub fn sage_theme_tokens_css(dark: bool) -> String {
    let (p, m, a) = if dark {
        (SAGE_DARK_TOKENS, "light", SAGE_LIGHT_TOKENS)
    } else {
        (SAGE_LIGHT_TOKENS, "dark", SAGE_DARK_TOKENS)
    };
    format!(":root{{{p}{SAGE_SHARED_AND_MARK_CSS}@media(prefers-color-scheme:{m}){{:root{{{a}}}}}")
}

pub fn inject_sandbox_csp(raw: &str) -> String {
    inject_sandbox_csp_with_theme(raw, true)
}

pub fn inject_sandbox_csp_with_theme(raw: &str, dark: bool) -> String {
    const BLOCKED: &[&str] = &["iframe", "frame", "frameset", "object", "embed"];
    let cleaned = strip_matching_tags(raw, |name, tag| {
        BLOCKED.iter().any(|b| name.eq_ignore_ascii_case(b))
            || (name.eq_ignore_ascii_case("meta")
                && tag.to_ascii_lowercase().contains("http-equiv")
                && tag.to_ascii_lowercase().contains("refresh"))
    });
    let head = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_META_CSP}\"><style id=\"sage-theme-tokens\">{}</style>",
        sage_theme_tokens_css(dark)
    );
    match find_head_open_end(&cleaned) {
        Some(i) => format!("{}{head}{}", &cleaned[..i], &cleaned[i..]),
        None => format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">{head}</head><body>{cleaned}</body></html>"
        ),
    }
}

fn strip_matching_tags(raw: &str, should_strip: impl Fn(&str, &str) -> bool) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0;
    while let Some(rel) = raw[cursor..].find('<') {
        let start = cursor + rel;
        let mut idx = start + 1;
        if bytes.get(idx) == Some(&b'/') {
            idx += 1;
        }
        let name_start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_alphanumeric() {
            idx += 1;
        }
        let name = &raw[name_start..idx];
        let boundary = bytes
            .get(idx)
            .is_none_or(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/'));
        if boundary
            && !name.is_empty()
            && let Some(end_rel) = raw[idx..].find('>')
        {
            let end = idx + end_rel + 1;
            if should_strip(name, &raw[start..end]) {
                out.push_str(&raw[cursor..start]);
                cursor = end;
                continue;
            }
        }
        out.push_str(&raw[cursor..=start]);
        cursor = start + 1;
    }
    out.push_str(&raw[cursor..]);
    out
}

fn find_head_open_end(raw: &str) -> Option<usize> {
    let lower = raw.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find("<head") {
        let pos = offset + rel;
        let after = pos + "<head".len();
        let next = lower.as_bytes().get(after).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            let end_rel = lower[after..].find('>')?;
            return Some(after + end_rel + 1);
        }
        offset = after;
    }
    None
}

static LIVE_SERVERS: AtomicUsize = AtomicUsize::new(0);

pub struct EphemeralHtmlServer {
    pub url: String,
    pub auth_token: String,
    stop: Arc<AtomicBool>,
}

impl Drop for EphemeralHtmlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        LIVE_SERVERS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl EphemeralHtmlServer {
    /// Number of preview servers currently alive in this process (zero when no HTML is previewed).
    pub fn live_count() -> usize {
        LIVE_SERVERS.load(Ordering::Relaxed)
    }

    pub fn start(sanitized_doc: String) -> Result<Self, String> {
        let listener =
            TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Loopback bind failed: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Loopback addr failed: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Loopback setup failed: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let body = Arc::new(sanitized_doc.into_bytes());
        let expected_path = format!("/artifact/{}.html", Uuid::new_v4());
        let auth_token = Uuid::new_v4().to_string();
        let expected_path_bg = expected_path.clone();
        let expected_token_bg = auth_token.clone();
        std::thread::Builder::new()
            .name("sage-html-preview".into())
            .spawn(move || {
                let mut served = 0usize;
                while !stop_bg.load(Ordering::Relaxed) && served < 48 {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            served += 1;
                            handle_preview_request(
                                &mut stream,
                                &expected_path_bg,
                                &expected_token_bg,
                                &body,
                            );
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(35));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| format!("Preview server thread failed: {e}"))?;
        LIVE_SERVERS.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            url: format!("http://127.0.0.1:{port}{expected_path}"),
            auth_token,
            stop,
        })
    }
}

fn handle_preview_request(
    stream: &mut std::net::TcpStream,
    expected_path: &str,
    expected_token: &str,
    body: &[u8],
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut req_buf = [0u8; 4096];
    let n = stream.read(&mut req_buf).unwrap_or(0);
    let req_text = String::from_utf8_lossy(&req_buf[..n]);
    let mut lines = req_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if !method.eq_ignore_ascii_case("GET") {
        write_error_response(stream, "405 Method Not Allowed");
        return;
    }
    if target != expected_path {
        write_error_response(stream, "404 Not Found");
        return;
    }
    let mut token_ok = false;
    let mut cross_site = false;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case(ARTIFACT_TOKEN_HEADER) && val == expected_token {
                token_ok = true;
            } else if key.eq_ignore_ascii_case("Sec-Fetch-Site")
                && val.eq_ignore_ascii_case("cross-site")
            {
                cross_site = true;
            }
        }
    }
    if !token_ok || cross_site {
        write_error_response(stream, "403 Forbidden");
        return;
    }
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: {SANDBOX_HTTP_CSP}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_error_response(stream: &mut std::net::TcpStream, status: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.flush();
}

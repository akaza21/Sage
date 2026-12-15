//! Sandboxed HTML validation, CSP injection, text extraction, and ephemeral loopback server.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Strips `<meta http-equiv="refresh">` and child-frame/plugin tags, then injects `SANDBOX_META_CSP`.
pub fn inject_sandbox_csp(raw: &str) -> String {
    let cleaned = strip_blocked_sandbox_tags(&strip_meta_refresh(raw));
    let meta =
        format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_META_CSP}\">");
    if let Some(insert_idx) = find_head_open_end(&cleaned) {
        format!("{}{meta}{}", &cleaned[..insert_idx], &cleaned[insert_idx..])
    } else {
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">{meta}</head><body>{cleaned}</body></html>"
        )
    }
}

fn strip_blocked_sandbox_tags(raw: &str) -> String {
    const BLOCKED: &[&str] = &["iframe", "frame", "frameset", "object", "embed"];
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
        if boundary && BLOCKED.iter().any(|tag| name.eq_ignore_ascii_case(tag)) {
            let Some(end_rel) = raw[idx..].find('>') else {
                out.push_str(&raw[cursor..start]);
                return out;
            };
            out.push_str(&raw[cursor..start]);
            cursor = idx + end_rel + 1;
            continue;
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

fn strip_meta_refresh(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find("<meta") {
        let start = cursor + rel;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let end = start + end_rel + 1;
        let tag_lower = &lower[start..end];
        let is_refresh = tag_lower.contains("http-equiv") && tag_lower.contains("refresh");
        out.push_str(&raw[cursor..start]);
        if !is_refresh {
            out.push_str(&raw[start..end]);
        }
        cursor = end;
    }
    out.push_str(&raw[cursor..]);
    out
}

pub(super) fn extract_html_title(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let start = lower.find("<title>")? + "<title>".len();
    let end = lower[start..].find("</title>")? + start;
    let title = raw[start..end].trim();
    (!title.is_empty()).then(|| title.chars().take(80).collect())
}

pub(super) fn extract_text_preview(raw: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut in_ignored = false;
    let mut tag_buf = String::new();
    for ch in raw.chars() {
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
            continue;
        }
        if ch == '>' && in_tag {
            in_tag = false;
            let t = tag_buf.trim().to_ascii_lowercase();
            if t.starts_with("script") || t.starts_with("style") {
                in_ignored = true;
            } else if t.starts_with("/script") || t.starts_with("/style") {
                in_ignored = false;
            } else if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            continue;
        }
        if in_tag {
            if tag_buf.len() < 16 {
                tag_buf.push(ch);
            }
        } else if !in_ignored {
            if ch.is_whitespace() {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
            } else {
                out.push(ch);
            }
            if out.len() >= 420 {
                out.push('…');
                break;
            }
        }
    }
    out.trim().to_owned()
}

pub struct EphemeralHtmlServer {
    pub url: String,
    pub auth_token: String,
    stop: Arc<AtomicBool>,
}

impl Drop for EphemeralHtmlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl EphemeralHtmlServer {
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

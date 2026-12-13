//! Sandboxed HTML validation, CSP injection, text extraction, and ephemeral loopback server.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::super::sanitize::contains_local_or_unc_path;

pub const MAX_HTML_BYTES: usize = 512 * 1024;
const SANDBOX_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; font-src data:;";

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

pub(super) fn inject_sandbox_csp(raw: &str) -> String {
    let meta = format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP}\">");
    let lower = raw.to_ascii_lowercase();
    if let Some(pos) = lower.find("<head>") {
        let idx = pos + "<head>".len();
        format!("{}{meta}{}", &raw[..idx], &raw[idx..])
    } else {
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">{meta}</head><body>{raw}</body></html>"
        )
    }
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

pub(super) struct EphemeralHtmlServer {
    pub(super) url: String,
    stop: Arc<AtomicBool>,
}

impl Drop for EphemeralHtmlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl EphemeralHtmlServer {
    pub(super) fn start(sanitized_doc: String) -> Result<Self, String> {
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
        std::thread::Builder::new()
            .name("sage-html-preview".into())
            .spawn(move || {
                let mut served = 0usize;
                while !stop_bg.load(Ordering::Relaxed) && served < 48 {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            served += 1;
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let mut req = [0u8; 1024];
                            let _ = stream.read(&mut req);
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: {SANDBOX_CSP}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(&body);
                            let _ = stream.flush();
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
            url: format!("http://127.0.0.1:{port}/preview.html"),
            stop,
        })
    }
}

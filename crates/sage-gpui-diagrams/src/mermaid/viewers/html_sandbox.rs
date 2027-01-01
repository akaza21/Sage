use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use uuid::Uuid;

use super::super::sanitize::contains_local_or_unc_path;
use super::DiagramViewerError;
pub use super::html_http::ARTIFACT_TOKEN_HEADER;
use super::html_http::{RevisionDoc, ServerState, answer};
use super::html_media::{MediaBlob, build_media_player_html};

const MAX_HTML_BYTES: usize = 512 * 1024;
const MAX_HTML_REQUESTS: usize = 512;
const MAX_MEDIA_REQUESTS: usize = 4096;
const SANDBOX_META_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; child-src 'none'; object-src 'none'; media-src 'none'; worker-src 'none'; manifest-src 'none';";

pub fn build_sandbox_csp(origin: Option<&str>, allow_media: bool) -> String {
    let (script_src, style_src, media_src) = match origin {
        Some(orig) => (
            format!("{orig} 'unsafe-inline'"),
            format!("{orig} 'unsafe-inline'"),
            if allow_media {
                orig.to_owned()
            } else {
                "'none'".to_owned()
            },
        ),
        None => (
            "'unsafe-inline'".to_owned(),
            "'unsafe-inline'".to_owned(),
            "'none'".to_owned(),
        ),
    };
    format!(
        "default-src 'none'; script-src {script_src}; style-src {style_src}; img-src data:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; child-src 'none'; object-src 'none'; media-src {media_src}; worker-src 'none'; manifest-src 'none';"
    )
}

pub fn validate_html_artifact(raw: &str) -> Result<(), DiagramViewerError> {
    if raw.len() > MAX_HTML_BYTES {
        return Err(DiagramViewerError::InvalidInput(format!(
            "HTML artifact exceeds the {} KiB limit.",
            MAX_HTML_BYTES / 1024
        )));
    }
    if contains_local_or_unc_path(raw) {
        return Err(DiagramViewerError::UnsafeSource(
            "HTML preview blocked unsafe `file://`, `smb://`, or UNC path.".into(),
        ));
    }
    Ok(())
}

const SAGE_DARK_TOKENS: &str = "--sage-bg:#121213;--sage-surface:#1a1a1b;--sage-fg:#ececed;--sage-muted:#84848a;--sage-border:#222223;--sage-accent:#4b8ce6;--sage-success:#6bb87b;--sage-warning:#e5a43b;--sage-danger:#e05d5d;--sage-chart-1:#4b8ce6;--sage-chart-2:#6bb87b;--sage-chart-3:#e5a43b;--sage-chart-4:#a78bfa;--sage-chart-5:#eb8a60;--sage-chart-6:#38bdf8;--sage-mark-bg:rgba(75,140,230,.24);--sage-mark-hover:rgba(75,140,230,.38);--sage-mark-border:rgba(75,140,230,.72);";
const SAGE_LIGHT_TOKENS: &str = "--sage-bg:#ffffff;--sage-surface:#f9f9fa;--sage-fg:#111114;--sage-muted:#52525b;--sage-border:#e6e6ea;--sage-accent:#2563eb;--sage-success:#256d34;--sage-warning:#b45309;--sage-danger:#b82e2b;--sage-chart-1:#2563eb;--sage-chart-2:#256d34;--sage-chart-3:#b45309;--sage-chart-4:#6441c4;--sage-chart-5:#c25124;--sage-chart-6:#0284c7;--sage-mark-bg:rgba(59,130,246,.18);--sage-mark-hover:rgba(59,130,246,.30);--sage-mark-border:rgba(37,99,235,.68);";
const SAGE_SHARED_AND_MARK_CSS: &str = "--sage-radius:8px;--sage-font-sans:\"Google Sans Flex\",system-ui,-apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif;--sage-font-mono:\"Cascadia Code\",\"JetBrains Mono\",ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;}mark[data-sage-mark-id]{background:var(--sage-mark-bg);color:inherit;border-radius:2px;border-bottom:1.5px solid var(--sage-mark-border);padding:0 1px;cursor:pointer;transition:background .12s ease}mark[data-sage-mark-id]:hover,mark[data-sage-mark-id][data-sage-hover=\"1\"]{background:var(--sage-mark-hover)}#sage-mark-tooltip[data-sage-internal=\"1\"]{position:fixed;z-index:2147483647;pointer-events:none;max-width:260px;padding:6px 9px;border-radius:6px;background:var(--sage-surface);color:var(--sage-fg);border:1px solid var(--sage-border);box-shadow:0 6px 20px rgba(0,0,0,.28);font:500 12px/1.35 var(--sage-font-sans);display:none;white-space:normal;word-break:break-word}#sage-mark-tooltip[data-sage-internal=\"1\"] .sage-mt-meta{margin-top:3px;font:400 10.5px/1.3 var(--sage-font-sans);color:var(--sage-muted)}";

fn sage_theme_tokens_css(dark: bool) -> String {
    let (p, m, a) = if dark {
        (SAGE_DARK_TOKENS, "light", SAGE_LIGHT_TOKENS)
    } else {
        (SAGE_LIGHT_TOKENS, "dark", SAGE_DARK_TOKENS)
    };
    format!(":root{{{p}{SAGE_SHARED_AND_MARK_CSS}@media(prefers-color-scheme:{m}){{:root{{{a}}}}}")
}

pub fn inject_sandbox_csp_with_theme(raw: &str, dark: bool) -> String {
    inject_sandbox_csp_with_options(raw, dark, None, false)
}

pub fn inject_sandbox_csp_with_options(
    raw: &str,
    dark: bool,
    origin: Option<&str>,
    allow_media: bool,
) -> String {
    const BLOCKED: &[&str] = &["iframe", "frame", "frameset", "object", "embed"];
    let cleaned = strip_matching_tags(raw, |name, tag| {
        BLOCKED.iter().any(|b| name.eq_ignore_ascii_case(b))
            || (name.eq_ignore_ascii_case("meta") && {
                let l = tag.to_ascii_lowercase();
                l.contains("http-equiv") && l.contains("refresh")
            })
    });
    let csp = if origin.is_some() || allow_media {
        build_sandbox_csp(origin, allow_media)
    } else {
        SANDBOX_META_CSP.to_owned()
    };
    let head = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\"><style id=\"sage-theme-tokens\">{}</style>",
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
    pub origin: String,
    pub doc_prefix: String,
    pub media_url: Option<String>,
    pub auth_token: String,
    state: Arc<ServerState>,
}

impl Drop for EphemeralHtmlServer {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Relaxed);
        LIVE_SERVERS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl EphemeralHtmlServer {
    pub fn live_count() -> usize {
        LIVE_SERVERS.load(Ordering::Relaxed)
    }

    pub fn start(sanitized_doc: String) -> Result<Self, DiagramViewerError> {
        Self::start_inner(Some(sanitized_doc), None, None, true)
    }

    pub fn start_with_theme(raw_source: &str, dark: bool) -> Result<Self, DiagramViewerError> {
        Self::start_inner(None, Some((raw_source.to_owned(), dark)), None, true)
    }

    pub fn start_media(
        media: MediaBlob,
        title: &str,
        dark: bool,
    ) -> Result<Self, DiagramViewerError> {
        Self::start_inner(None, Some((title.to_owned(), dark)), Some(media), false)
    }

    fn start_inner(
        pre_sanitized: Option<String>,
        source_and_theme: Option<(String, bool)>,
        media: Option<MediaBlob>,
        is_html: bool,
    ) -> Result<Self, DiagramViewerError> {
        let failed = |what: &'static str| {
            move |error| DiagramViewerError::Sandbox(format!("{what} failed: {error}"))
        };
        let listener = TcpListener::bind("127.0.0.1:0").map_err(failed("Loopback bind"))?;
        let address = listener.local_addr().map_err(failed("Loopback addr"))?;
        listener
            .set_nonblocking(true)
            .map_err(failed("Loopback setup"))?;
        let origin = format!("http://{address}");
        let doc_token = Uuid::new_v4().to_string();
        let doc_prefix = format!("/artifact/{doc_token}/");
        let auth_token = Uuid::new_v4().to_string();
        let media_route = media.map(|blob| (format!("/media/{doc_token}/{}", blob.nonce), blob));
        let media_url = media_route
            .as_ref()
            .map(|(route, _)| format!("{origin}{route}"));
        let initial_html = pre_sanitized.unwrap_or_else(|| {
            let (raw, dark) = source_and_theme.unwrap_or_default();
            if let Some((route, blob)) = &media_route {
                let player = build_media_player_html(blob.is_audio(), route, &raw);
                inject_sandbox_csp_with_options(&player, dark, Some(&origin), true)
            } else {
                inject_sandbox_csp_with_options(&raw, dark, Some(&origin), false)
            }
        });
        let url = format!("{origin}{doc_prefix}r1.html");
        let csp_header = build_sandbox_csp(Some(&origin), media_route.is_some());
        let state = Arc::new(ServerState {
            origin: origin.clone(),
            doc_prefix: doc_prefix.clone(),
            token: auth_token.clone(),
            media_route,
            doc: RwLock::new(RevisionDoc {
                rev: 1,
                bytes: initial_html.into_bytes(),
            }),
            served_this_rev: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        });
        let worker_state = Arc::clone(&state);
        let max_requests = if is_html {
            MAX_HTML_REQUESTS
        } else {
            MAX_MEDIA_REQUESTS
        };
        let active_conns = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("sage-html-preview".into())
            .spawn(move || {
                while !worker_state.stop.load(Ordering::Relaxed)
                    && worker_state.served_this_rev.load(Ordering::Relaxed) < max_requests
                {
                    if active_conns.load(Ordering::Relaxed) >= 8 {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            worker_state.served_this_rev.fetch_add(1, Ordering::Relaxed);
                            active_conns.fetch_add(1, Ordering::Relaxed);
                            let conn_state = Arc::clone(&worker_state);
                            let conn_csp = csp_header.clone();
                            let conn_count = Arc::clone(&active_conns);
                            let spawned = std::thread::Builder::new()
                                .name("sage-html-req".into())
                                .spawn(move || {
                                    let _ = answer(&mut stream, &conn_state, &conn_csp);
                                    conn_count.fetch_sub(1, Ordering::Relaxed);
                                });
                            if spawned.is_err() {
                                active_conns.fetch_sub(1, Ordering::Relaxed);
                            }
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(15));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(failed("Preview server thread"))?;
        LIVE_SERVERS.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            url,
            origin: origin.clone(),
            doc_prefix: format!("{origin}{doc_prefix}"),
            media_url,
            auth_token,
            state,
        })
    }

    pub fn publish_revision(&self, raw_source: &str, dark: bool) -> (u64, String) {
        let doc = inject_sandbox_csp_with_options(
            raw_source,
            dark,
            Some(&self.origin),
            self.state.media_route.is_some(),
        );
        let rev = {
            let mut guard = self
                .state
                .doc
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.rev = guard.rev.saturating_add(1);
            guard.bytes = doc.into_bytes();
            self.state.served_this_rev.store(0, Ordering::Relaxed);
            guard.rev
        };
        (rev, format!("{}r{rev}.html", self.doc_prefix))
    }

    pub fn current_revision(&self) -> u64 {
        self.state
            .doc
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .rev
    }
}

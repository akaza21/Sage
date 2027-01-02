use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::catalog::{ArchiveFormat, ServerId, is_allowed_download_host};
use crate::error::{LspError, Result};

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const PIECES_AHEAD: usize = 4;
const PIECE_BYTES: usize = 64 * 1024;
const CANCEL_CHECK_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const TEXT_OVERALL_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const DOWNLOAD_OVERALL_TIMEOUT: Duration = Duration::from_secs(1800);
pub(crate) const MAX_CHECKSUM_BYTES: usize = 512 * 1024;

pub(crate) fn dl_err(detail: impl Into<String>) -> LspError {
    LspError::DownloadFailed {
        detail: detail.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDownloadSpec {
    pub server_id: ServerId,
    pub url: String,
    pub binary_name: String,
    pub expected_sha256: String,
    pub expected_bytes: Option<u64>,
    pub archive: ArchiveFormat,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LspDownloadProgress {
    pub stage: String,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct LspDownloadPolicy {
    loopback_http_port: Option<u16>,
}

impl LspDownloadPolicy {
    pub const fn production() -> Self {
        Self {
            loopback_http_port: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn for_loopback_test(port: u16) -> Self {
        Self {
            loopback_http_port: Some(port),
        }
    }
}

pub fn validate_download_url(raw: &str) -> Result<url::Url> {
    validate_download_url_with_policy(raw, LspDownloadPolicy::production())
}

pub(crate) fn validate_download_url_with_policy(
    raw: &str,
    policy: LspDownloadPolicy,
) -> Result<url::Url> {
    let parsed = url::Url::parse(raw).map_err(|e| LspError::DisallowedUrl {
        reason: format!("invalid URL: {e}"),
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(LspError::DisallowedUrl {
            reason: "URL with embedded credentials rejected".to_owned(),
        });
    }
    if let Some(port) = policy.loopback_http_port
        && parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port() == Some(port)
    {
        return Ok(parsed);
    }
    if parsed.scheme() != "https" {
        return Err(LspError::DisallowedUrl {
            reason: format!("non-HTTPS scheme '{}' rejected", parsed.scheme()),
        });
    }
    let host = parsed.host_str().ok_or_else(|| LspError::DisallowedUrl {
        reason: "URL missing host".to_owned(),
    })?;
    if !is_allowed_download_host(host) {
        return Err(LspError::DisallowedUrl {
            reason: format!("host '{host}' is not in the LSP download allowlist"),
        });
    }
    Ok(parsed)
}

pub(crate) fn open_allowlisted_stream(
    initial_url: &str,
    cancel: &Arc<AtomicBool>,
    overall_timeout: Duration,
) -> Result<(ureq::http::Response<ureq::Body>, String)> {
    open_allowlisted_stream_with_policy(
        initial_url,
        cancel,
        overall_timeout,
        LspDownloadPolicy::production(),
    )
}

pub(crate) fn open_allowlisted_stream_with_policy(
    initial_url: &str,
    cancel: &Arc<AtomicBool>,
    overall_timeout: Duration,
    policy: LspDownloadPolicy,
) -> Result<(ureq::http::Response<ureq::Body>, String)> {
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(READ_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .timeout_global(Some(overall_timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut current = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        let base = validate_download_url_with_policy(&current, policy)?;
        let request = agent.get(&current).header("User-Agent", "Sage-LSP/1.0");
        let resp = answer_unless_cancelled(cancel, move || request.call())?
            .map_err(|e| dl_err(format!("request failed: {e}")))?;
        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| dl_err("redirect missing Location header"))?;
            current = base
                .join(loc)
                .map_err(|e| dl_err(format!("invalid redirect URL: {e}")))?
                .to_string();
            continue;
        }
        return Ok((resp, current));
    }
    Err(dl_err("too many redirects during LSP download"))
}

fn answer_unless_cancelled<T: Send + 'static>(
    cancel: &AtomicBool,
    ask: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("sage-lsp-request".to_owned())
        .spawn(move || tx.send(ask()))?;
    receive_unless_cancelled(cancel, &rx)
}

fn receive_unless_cancelled<T>(cancel: &AtomicBool, rx: &mpsc::Receiver<T>) -> Result<T> {
    loop {
        let answer = rx.recv_timeout(CANCEL_CHECK_INTERVAL);
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        match answer {
            Ok(answer) => return Ok(answer),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(dl_err("request stopped early")),
        }
    }
}

pub(crate) struct Pieces(mpsc::Receiver<std::io::Result<Vec<u8>>>);

impl Pieces {
    pub(crate) fn of(mut body: impl Read + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel(PIECES_AHEAD);
        std::thread::Builder::new()
            .name("sage-lsp-download".to_owned())
            .spawn(move || {
                let mut buf = vec![0u8; PIECE_BYTES];
                loop {
                    let piece = body.read(&mut buf).map(|n| buf[..n].to_vec());
                    let is_last = piece.as_ref().map_or(true, Vec::is_empty);
                    if tx.send(piece).is_err() || is_last {
                        return;
                    }
                }
            })?;
        Ok(Self(rx))
    }

    pub(crate) fn next(&self, cancel: &AtomicBool) -> Result<Option<Vec<u8>>> {
        let piece = receive_unless_cancelled(cancel, &self.0)?
            .map_err(|e| dl_err(format!("network read error: {e}")))?;
        Ok((!piece.is_empty()).then_some(piece))
    }
}

pub(crate) fn read_allowlisted_text_bounded(
    url: &str,
    cancel: &Arc<AtomicBool>,
    max_bytes: usize,
) -> Result<String> {
    let started = Instant::now();
    let (resp, _) = open_allowlisted_stream(url, cancel, TEXT_OVERALL_TIMEOUT)?;
    if resp.status().as_u16() != 200 {
        return Err(dl_err(format!(
            "HTTP {} fetching {url}",
            resp.status().as_u16()
        )));
    }
    let pieces = Pieces::of(resp.into_body().into_reader())?;
    let mut buf = Vec::new();
    while buf.len() < max_bytes
        && let Some(piece) = pieces.next(cancel)?
    {
        if started.elapsed() > TEXT_OVERALL_TIMEOUT {
            return Err(dl_err("HTTP read timed out"));
        }
        buf.extend_from_slice(&piece);
    }
    buf.truncate(max_bytes);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

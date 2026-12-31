//! Allowlisted HTTPS streaming and filesystem safety helpers for voice downloads.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::download_resume::{
    ResumeMeta, read_resume_meta, remove_part_and_meta, validate_content_range, validator_changed,
    write_resume_meta,
};
use crate::manifest::{file_len, is_allowed_download_host};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDownloadProgress {
    pub stage: String,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub current_file: Option<String>,
    pub message: Option<String>,
}

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const SILENCE_TIMEOUT: Duration = Duration::from_secs(10);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

const CANCEL_CHECK: Duration = Duration::from_millis(100);
const PAUSES: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
const CANCELLED: &str = "Download cancelled.";

#[derive(Debug, Clone, Copy)]
pub struct DownloadPolicy {
    loopback_http_port: Option<u16>,
    retry_pauses: &'static [Duration],
}

impl DownloadPolicy {
    pub const fn production() -> Self {
        Self {
            loopback_http_port: None,
            retry_pauses: &PAUSES,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn for_loopback_test(port: u16) -> Self {
        const FAST_RETRY: [Duration; 1] = [Duration::from_millis(20)];
        Self {
            loopback_http_port: Some(port),
            retry_pauses: &FAST_RETRY,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn without_retries(mut self) -> Self {
        self.retry_pauses = &[];
        self
    }
}

pub(crate) struct Transfer<'a> {
    pub cancel: &'a AtomicBool,
    pub completed: u64,
    pub total_bytes: u64,
    pub policy: DownloadPolicy,
}

impl Transfer<'_> {
    pub(crate) fn check_cancelled(&self) -> Result<(), String> {
        match self.cancel.load(Ordering::Acquire) {
            true => Err(CANCELLED.into()),
            false => Ok(()),
        }
    }

    pub(crate) fn progress(
        &self,
        stage: &str,
        file: &str,
        file_bytes: u64,
        message: Option<String>,
    ) -> VoiceDownloadProgress {
        VoiceDownloadProgress {
            stage: stage.into(),
            bytes_downloaded: (self.completed + file_bytes).min(self.total_bytes),
            total_bytes: self.total_bytes,
            current_file: Some(file.to_owned()),
            message,
        }
    }
}

pub(crate) struct RemotePart<'a> {
    pub name: &'a str,
    pub url: &'a str,
    pub offset: u64,
    pub bytes: u64,
    pub expected_sha256: &'a str,
}

enum Failure {
    MayPass(String),
    Lasting(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Lasting(message)
    }
}

pub(crate) fn fetch_part(
    part: &RemotePart<'_>,
    part_path: &Path,
    transfer: &Transfer<'_>,
    on_progress: &mut dyn FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let mut pauses = transfer.policy.retry_pauses.iter().copied();
    let mut most = file_len(part_path);
    loop {
        let message = match fetch_once(part, part_path, transfer, on_progress) {
            Ok(()) => return Ok(()),
            Err(Failure::Lasting(message)) => return Err(message),
            Err(Failure::MayPass(message)) => message,
        };
        let have = file_len(part_path);
        if have > most {
            most = have;
            pauses = transfer.policy.retry_pauses.iter().copied();
        }
        let Some(pause) = pauses.next() else {
            return Err(message);
        };
        let note = "The connection failed. Trying again…".to_owned();
        on_progress(transfer.progress("waiting", part.name, have, Some(note)));
        let resume = Instant::now() + pause;
        while Instant::now() < resume {
            transfer.check_cancelled()?;
            sleep(CANCEL_CHECK.min(pause));
        }
    }
}

fn header_str<'a>(resp: &'a ureq::http::Response<ureq::Body>, name: &str) -> Option<&'a str> {
    resp.headers().get(name).and_then(|v| v.to_str().ok())
}

fn fetch_once(
    part: &RemotePart<'_>,
    part_path: &Path,
    transfer: &Transfer<'_>,
    on_progress: &mut dyn FnMut(VoiceDownloadProgress),
) -> Result<(), Failure> {
    transfer.check_cancelled()?;
    let mut existing = file_len(part_path);
    let mut prev_meta = read_resume_meta(part_path);
    if existing > part.bytes
        || prev_meta
            .as_ref()
            .is_some_and(|meta| !meta.matches_part(part.expected_sha256, part.bytes, part.offset))
    {
        remove_part_and_meta(part_path);
        existing = 0;
        prev_meta = None;
    }
    if existing == part.bytes {
        return Ok(());
    }
    let is_slice = part.offset > 0;
    let last = part.offset + part.bytes - 1;
    let req_start = part.offset + existing;
    let range = (is_slice || existing > 0).then(|| format!("bytes={req_start}-{last}"));
    let if_range = (existing > 0)
        .then(|| prev_meta.as_ref().and_then(ResumeMeta::if_range_validator))
        .flatten();
    let response = open_allowlisted_stream(
        part.url,
        range.as_deref(),
        if_range,
        transfer,
        transfer.policy,
    )?;
    let status = response.status().as_u16();
    let resp_etag = header_str(&response, "etag").map(str::to_owned);
    let resp_lm = header_str(&response, "last-modified").map(str::to_owned);
    let changed = existing > 0
        && prev_meta
            .as_ref()
            .is_some_and(|prev| validator_changed(prev, resp_etag.as_deref(), resp_lm.as_deref()));

    let (file, start) = match status {
        206 if range.is_some() => {
            if let Err(err) =
                validate_content_range(header_str(&response, "content-range"), req_start, last)
            {
                remove_part_and_meta(part_path);
                return Err(Failure::Lasting(err));
            }
            if changed {
                remove_part_and_meta(part_path);
                return Err(Failure::Lasting(format!(
                    "Partial download validator changed for {}.",
                    part.name
                )));
            }
            let merged_meta = ResumeMeta {
                etag: resp_etag.or_else(|| prev_meta.as_ref().and_then(|m| m.etag.clone())),
                last_modified: resp_lm
                    .or_else(|| prev_meta.as_ref().and_then(|m| m.last_modified.clone())),
                expected_sha256: part.expected_sha256.to_owned(),
                expected_bytes: part.bytes,
                offset: part.offset,
            };
            write_resume_meta(part_path, &merged_meta);
            let file = OpenOptions::new().create(true).append(true).open(part_path);
            (file, existing)
        }
        200 if !is_slice => {
            if changed {
                remove_part_and_meta(part_path);
                return Err(Failure::Lasting(format!(
                    "Remote file validator changed during resume for {}.",
                    part.name
                )));
            }
            let fresh_meta = ResumeMeta {
                etag: resp_etag,
                last_modified: resp_lm,
                expected_sha256: part.expected_sha256.to_owned(),
                expected_bytes: part.bytes,
                offset: part.offset,
            };
            write_resume_meta(part_path, &fresh_meta);
            (File::create(part_path), 0)
        }
        412 | 416 => {
            remove_part_and_meta(part_path);
            return Err(Failure::Lasting(format!(
                "Partial download validator rejected for {} (HTTP {status}).",
                part.name
            )));
        }
        _ => {
            let message = format!("Download failed for {} (HTTP {status}).", part.name);
            return Err(match status {
                408 | 429 | 500..=599 => Failure::MayPass(message),
                _ => Failure::Lasting(message),
            });
        }
    };
    let mut file = file.map_err(|err| format!("Failed to open {}: {err}", part_path.display()))?;
    let mut reader = response.into_body().into_reader();
    copy_with_progress(&mut reader, &mut file, part, start, transfer, on_progress)?;
    file.sync_all()
        .map_err(|err| format!("Failed to flush {}: {err}", part.name))?;
    Ok(())
}

pub(crate) fn ensure_plain_directory(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|err| format!("Failed to create {}: {err}", path.display()))?;
    let meta = fs::symlink_metadata(path)
        .map_err(|err| format!("Failed to inspect {}: {err}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "Refusing to write voice artifacts into non-directory or symlink: {}",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) fn atomic_replace(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        ensure_plain_directory(parent)?;
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    fs::rename(src, dst).map_err(|err| {
        let _ = fs::remove_file(src);
        format!(
            "Failed to promote {} to {}: {err}",
            src.display(),
            dst.display()
        )
    })
}

fn open_allowlisted_stream(
    initial_url: &str,
    range: Option<&str>,
    if_range: Option<&str>,
    transfer: &Transfer<'_>,
    policy: DownloadPolicy,
) -> Result<ureq::http::Response<ureq::Body>, Failure> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(SILENCE_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut current = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        transfer.check_cancelled()?;
        validate_download_url_with_policy(&current, policy)?;
        let mut req = agent.get(&current).header("User-Agent", "Sage-Voice/1.0");
        if let Some(range_val) = range {
            req = req.header("Range", range_val);
        }
        if let Some(validator) = if_range {
            req = req.header("If-Range", validator);
        }
        let resp = req
            .call()
            .map_err(|err| Failure::MayPass(format!("Download request failed: {err}")))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "Redirect missing Location header.".to_owned())?;
            let base = url::Url::parse(&current).map_err(|err| err.to_string())?;
            let resolved = base
                .join(location)
                .map_err(|err| format!("Invalid redirect URL: {err}"))?;
            current = resolved.to_string();
            continue;
        }
        return Ok(resp);
    }
    Err(Failure::Lasting(
        "Too many redirects during model download.".into(),
    ))
}

pub(crate) fn validate_download_url_with_policy(
    raw: &str,
    policy: DownloadPolicy,
) -> Result<(), String> {
    let parsed = url::Url::parse(raw).map_err(|err| format!("Invalid download URL: {err}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Refusing model download URL with embedded credentials.".into());
    }
    if let Some(port) = policy.loopback_http_port
        && parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port() == Some(port)
    {
        return Ok(());
    }
    if parsed.scheme() != "https" {
        return Err("Refusing non-HTTPS model download URL.".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Download URL missing host.".to_owned())?;
    if !is_allowed_download_host(host) {
        return Err(format!("Blocked model download host: {host}"));
    }
    Ok(())
}

fn copy_with_progress(
    reader: &mut impl Read,
    writer: &mut impl Write,
    part: &RemotePart<'_>,
    start: u64,
    transfer: &Transfer<'_>,
    on_progress: &mut dyn FnMut(VoiceDownloadProgress),
) -> Result<(), Failure> {
    let name = part.name;
    let mut buf = [0u8; 64 * 1024];
    let mut have = start;
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;

    loop {
        transfer.check_cancelled()?;
        let n = reader
            .read(&mut buf)
            .map_err(|err| Failure::MayPass(format!("Network read error for {name}: {err}")))?;
        if n == 0 {
            break;
        }
        have += n as u64;
        if have > part.bytes {
            return Err(format!("Download for {name} exceeded expected size.").into());
        }
        writer
            .write_all(&buf[..n])
            .map_err(|err| format!("Disk write error for {name}: {err}"))?;
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            last_emit = Instant::now();
            on_progress(transfer.progress("downloading", name, have, None));
        }
    }
    if have != part.bytes {
        let total = part.bytes;
        return Err(Failure::MayPass(format!(
            "Download for {name} ended early ({have}/{total} bytes)."
        )));
    }
    on_progress(transfer.progress("downloading", name, have, None));
    Ok(())
}

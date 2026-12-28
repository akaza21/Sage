//! Allowlisted HTTPS streaming and filesystem safety helpers for voice downloads.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::manifest::is_allowed_download_host;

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

pub(crate) struct Transfer<'a> {
    pub cancel: &'a AtomicBool,
    pub completed: u64,
    pub total_bytes: u64,
}

impl Transfer<'_> {
    pub(crate) fn check_cancelled(&self) -> Result<(), String> {
        match self.cancel.load(Ordering::Relaxed) {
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
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
) -> Result<(), String> {
    let mut pauses = PAUSES.into_iter();
    let mut most = part_len(part_path);
    loop {
        let message = match fetch_once(part, part_path, transfer, on_progress) {
            Ok(()) => return Ok(()),
            Err(Failure::Lasting(message)) => return Err(message),
            Err(Failure::MayPass(message)) => message,
        };
        let have = part_len(part_path);
        if have > most {
            most = have;
            pauses = PAUSES.into_iter();
        }
        let Some(pause) = pauses.next() else {
            return Err(message);
        };
        let note = "The connection failed. Trying again…".to_owned();
        on_progress(transfer.progress("waiting", part.name, have, Some(note)));
        let resume = Instant::now() + pause;
        while Instant::now() < resume {
            transfer.check_cancelled()?;
            sleep(CANCEL_CHECK);
        }
    }
}

fn part_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |meta| meta.len())
}

fn fetch_once(
    part: &RemotePart<'_>,
    part_path: &Path,
    transfer: &Transfer<'_>,
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
) -> Result<(), Failure> {
    let mut existing = part_len(part_path);
    if existing > part.bytes {
        let _ = fs::remove_file(part_path);
        existing = 0;
    }
    if existing == part.bytes {
        return Ok(());
    }
    let is_slice = part.offset > 0;
    let last = part.offset + part.bytes - 1;
    let range =
        (is_slice || existing > 0).then(|| format!("bytes={}-{last}", part.offset + existing));
    let response = open_allowlisted_stream(part.url, range.as_deref())?;
    let status = response.status().as_u16();
    let (file, start) = match status {
        206 if range.is_some() => {
            let file = OpenOptions::new().create(true).append(true).open(part_path);
            (file, existing)
        }
        200 if !is_slice => (File::create(part_path), 0),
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
        validate_download_url(&current)?;
        let mut req = agent.get(&current).header("User-Agent", "Sage-Voice/1.0");
        if let Some(range_val) = range {
            req = req.header("Range", range_val);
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

fn validate_download_url(raw: &str) -> Result<(), String> {
    let parsed = url::Url::parse(raw).map_err(|err| format!("Invalid download URL: {err}"))?;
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
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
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

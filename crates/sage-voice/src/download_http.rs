//! Allowlisted HTTPS streaming and filesystem safety helpers for voice downloads.

use std::fs;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::error::VoiceError;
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
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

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

pub(crate) fn open_allowlisted_stream(
    initial_url: &str,
    range: Option<&str>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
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
            .map_err(|err| format!("Download request failed: {err}"))?;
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
    Err("Too many redirects during model download.".into())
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

/// One run of downloads: `finished` counts the files before the current one.
pub(crate) struct Transfer<'a, F> {
    pub cancel: &'a AtomicBool,
    pub finished: u64,
    pub total_bytes: u64,
    pub on_progress: F,
}

impl<F: FnMut(VoiceDownloadProgress)> Transfer<'_, F> {
    pub(crate) fn check_cancelled(&self) -> Result<(), VoiceError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(VoiceError::DownloadCancelled);
        }
        Ok(())
    }

    pub(crate) fn report(
        &mut self,
        stage: &str,
        bytes: u64,
        file: Option<&str>,
        message: Option<String>,
    ) {
        (self.on_progress)(VoiceDownloadProgress {
            stage: stage.to_owned(),
            bytes_downloaded: self.finished + bytes,
            total_bytes: self.total_bytes,
            current_file: file.map(str::to_owned),
            message,
        });
    }

    pub(crate) fn copy(
        &mut self,
        reader: &mut impl Read,
        writer: &mut impl Write,
        range: Range<u64>,
        file: &str,
    ) -> Result<(), VoiceError> {
        let mut buf = [0u8; 64 * 1024];
        let expected = range.end - range.start;
        let mut copied = 0u64;
        let mut last_emit = Instant::now() - PROGRESS_INTERVAL;

        loop {
            self.check_cancelled()?;
            let n = reader
                .read(&mut buf)
                .map_err(|err| format!("Network read error for {file}: {err}"))?;
            if n == 0 {
                break;
            }
            copied += n as u64;
            if copied > expected {
                return Err(VoiceError::DownloadFailed(format!(
                    "Download for {file} exceeded expected size."
                )));
            }
            writer
                .write_all(&buf[..n])
                .map_err(|err| format!("Disk write error for {file}: {err}"))?;
            if last_emit.elapsed() >= PROGRESS_INTERVAL {
                last_emit = Instant::now();
                self.report("downloading", range.start + copied, Some(file), None);
            }
        }
        if copied != expected {
            return Err(VoiceError::DownloadFailed(format!(
                "Download for {file} ended early ({copied}/{expected} bytes)."
            )));
        }
        self.report("downloading", range.end, Some(file), None);
        Ok(())
    }
}

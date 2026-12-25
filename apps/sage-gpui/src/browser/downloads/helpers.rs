//! Shared download helper routines (`P3-5` throttled copy progress, `P3-8` iframe gesture map,
//! default folder admission) kept in `downloads` so `downloads_ops` and `downloads_actions` form a DAG.

use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::time::{Duration, Instant};

use sage_browser::{
    DownloadDeadline, admit_download_folder_before, default_downloads_dir, is_unc_download_path,
};
use serde_json::json;

use super::{CdpPipeBus, DownloadsInner, bump_revision, lock_downloads};

/// An unavailable configured folder falls back to the default Downloads folder, but a configured
/// network/UNC folder fails closed instead of silently publishing elsewhere (`BP-8`).
pub(in crate::browser) fn admit_or_default_download_folder(
    configured: Option<&Path>,
    deadline: DownloadDeadline,
) -> Option<PathBuf> {
    if configured.is_some_and(is_unc_download_path) {
        return None;
    }
    configured
        .and_then(|d| admit_download_folder_before(d, deadline))
        .or_else(|| {
            let def = default_downloads_dir()?;
            let _ = std::fs::create_dir_all(&def);
            admit_download_folder_before(&def, deadline)
        })
}

pub(in crate::browser) fn register_child_frame(frame_id: &str, top_frame_id: &str) {
    lock_downloads().register_child_frame_inner(frame_id, top_frame_id);
}

pub(in crate::browser) fn update_copy_progress(id: u64, copied: u64, total: u64) {
    let now = Instant::now();
    let mut g = lock_downloads();
    let done = total == 0 || copied >= total;
    if let Some(meta) = g.meta.get_mut(&id) {
        if !done
            && meta
                .last_progress_at
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(250))
        {
            return;
        }
        meta.last_progress_at = Some(now);
    }
    if let Some(entry) = g.registry.entries.get_mut(&id) {
        entry.received_bytes = copied;
        if total > 0 {
            entry.total_bytes = Some(total);
        }
    }
    drop(g);
    bump_revision();
}

pub(in crate::browser) fn cancel_in_browser(host_bus: Option<Weak<CdpPipeBus>>, guid: &str) {
    if let Some(bus) = host_bus.as_ref().and_then(Weak::upgrade) {
        let _ = bus.send_command_async(None, "Browser.cancelDownload", json!({ "guid": guid }));
    }
}

/// Marks a download failed while keeping its staged source file intact so the user can Retry (`P2-1`, `P3-3`).
pub(in crate::browser) fn fail_download(
    g: &mut DownloadsInner,
    id: u64,
    msg: impl Into<String>,
    retryable: bool,
) {
    let msg = msg.into();
    if let Some(meta) = g.meta.get_mut(&id) {
        meta.clear_pending();
        meta.retryable = retryable;
        meta.error = Some(msg.clone());
    }
    g.push_toast_bounded(msg, true);
    let _ = g.registry.settle(id, "error");
}

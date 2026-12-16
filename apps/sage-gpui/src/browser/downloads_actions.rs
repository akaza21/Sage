//! User-initiated download lifecycle actions (Cancel, Open, Show in folder, Remove, Clear)
//! and byte-size formatting shared with `downloads_ui.rs` (`BP-8`).

use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::sync::atomic::Ordering;

use sage_browser::{DownloadDeadline, default_downloads_dir, submit_download};
use serde_json::json;

use super::downloads::{
    HOST_DOWNLOAD_TAB_ID, IO_DEADLINE, bump_revision, lock_downloads, mark_download_missing,
};
use super::downloads_ops::{
    PublishJob, admit_or_default_download_folder, complete_save_as_download,
    prepare_default_publish_job, schedule_publish,
};

/// Claims the next download awaiting Save As with ZERO filesystem I/O (`P1-1`, `P3-6`).
pub(super) fn claim_next_save_as_prompt() -> Option<(u64, String, Option<PathBuf>)> {
    let mut g = lock_downloads();
    if g.save_as_dialog_open {
        return None;
    }
    let configured_dir = g.download_dir.clone();
    for (&id, meta) in &mut g.meta {
        if meta.awaiting_save_as && !meta.save_prompted {
            meta.save_prompted = true;
            g.save_as_dialog_open = true;
            let name = g
                .registry
                .entries
                .get(&id)
                .map(|e| e.file_name.clone())
                .unwrap_or_else(|| "download".to_owned());
            return Some((id, name, configured_dir));
        }
    }
    None
}

pub(super) fn finish_save_as_dialog() {
    lock_downloads().save_as_dialog_open = false;
    bump_revision();
}

pub(super) fn resolve_save_as_initial_dir(configured: Option<&Path>) -> PathBuf {
    admit_or_default_download_folder(configured, DownloadDeadline::after(IO_DEADLINE))
        .or_else(default_downloads_dir)
        .unwrap_or_else(std::env::temp_dir)
}

pub(super) fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn cancel_download(id: u64) -> bool {
    let (bus, guid, path, ok) = {
        let mut g = lock_downloads();
        let guid = g.meta.get(&id).map(|m| m.guid.clone());
        let path = g.meta.get_mut(&id).map(|meta| {
            meta.cancel_flag.store(true, Ordering::Release);
            meta.clear_pending();
            meta.staging_path.clone()
        });
        let ok = g.registry.cancel(HOST_DOWNLOAD_TAB_ID, id);
        let bus = g.host_bus.as_ref().and_then(Weak::upgrade);
        (bus, guid, path, ok)
    };
    if let Some(p) = path {
        let _ = submit_download(move || {
            let _ = std::fs::remove_file(p);
        });
    }
    if let (Some(bus), Some(guid)) = (bus, guid) {
        let _ = bus.send_command_async(None, "Browser.cancelDownload", json!({ "guid": guid }));
    }
    bump_revision();
    ok
}

fn persisted_row_for_id(g: &super::downloads::DownloadsInner, id: u64) -> Option<usize> {
    let raw = id.checked_sub(1u64 << 62)?;
    g.persisted
        .iter()
        .position(|(p, _)| p.id.max(0) as u64 == raw)
}

fn resolve_completed_download(id: u64) -> Result<(PathBuf, bool, bool), String> {
    let g = lock_downloads();
    if let Some(idx) = persisted_row_for_id(&g, id) {
        let (p, m) = &g.persisted[idx];
        return Ok((PathBuf::from(&p.final_path), p.dangerous, *m));
    }
    let meta = g
        .meta
        .get(&id)
        .ok_or_else(|| "Download not found.".to_owned())?;
    let path = meta
        .final_path
        .clone()
        .ok_or_else(|| "Download is not complete yet.".to_owned())?;
    Ok((path, meta.dangerous, meta.file_missing))
}

fn run_download_file_op(
    id: u64,
    block_dangerous: bool,
    op: fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let (path, dangerous, missing) = resolve_completed_download(id)?;
    if missing || !path.exists() {
        mark_download_missing(id);
        return Err("Downloaded file was removed from disk.".to_owned());
    }
    if block_dangerous && dangerous {
        return Err(
            "Opening executable downloads directly is blocked for safety. Use Show in folder instead."
                .to_owned(),
        );
    }
    let res = op(&path);
    if res.is_err() && !path.exists() {
        mark_download_missing(id);
    }
    res
}

pub fn open_download(id: u64) -> Result<(), String> {
    run_download_file_op(id, true, crate::file_actions::open_path_externally)
}

pub fn show_download_in_folder(id: u64) -> Result<(), String> {
    run_download_file_op(id, false, crate::file_actions::reveal_path_in_folder)
}

pub fn remove_download(id: u64) -> bool {
    let (stale, store_rm) = {
        let mut g = lock_downloads();
        if let Some(idx) = persisted_row_for_id(&g, id) {
            let db_id = g.persisted.remove(idx).0.id;
            let store = g.history_store.clone();
            drop(g);
            if let Some(s) = store {
                let _ = submit_download(move || {
                    let _ = s.remove_download_by_id(db_id);
                });
            }
            bump_revision();
            return true;
        }
        if !g.registry.remove_finished(id) {
            return false;
        }
        let store = g.history_store.clone();
        let meta = g.meta.remove(&id);
        let store_rm = meta
            .as_ref()
            .and_then(|m| m.persisted_db_id)
            .and_then(|db_id| {
                g.persisted.retain(|(r, _)| r.id != db_id);
                store.map(|s| (s, db_id))
            });
        let stale = meta.map(|m| {
            g.guid_to_id.remove(&m.guid);
            m.staging_path
        });
        (stale, store_rm)
    };
    if let Some(p) = stale {
        let _ = submit_download(move || {
            let _ = std::fs::remove_file(p);
        });
    }
    if let Some((s, db_id)) = store_rm {
        let _ = submit_download(move || {
            let _ = s.remove_download_by_id(db_id);
        });
    }
    bump_revision();
    true
}

pub fn clear_finished_downloads() -> usize {
    let (count, stale, store) = {
        let mut g = lock_downloads();
        let removed = g.registry.clear_finished();
        let mut stale = Vec::new();
        for id in &removed {
            if let Some(meta) = g.meta.remove(id) {
                g.guid_to_id.remove(&meta.guid);
                stale.push(meta.staging_path);
            }
        }
        let persisted_n = g.persisted.len();
        g.persisted.clear();
        (removed.len() + persisted_n, stale, g.history_store.clone())
    };
    if !stale.is_empty() || store.is_some() {
        let _ = submit_download(move || {
            for p in stale {
                let _ = std::fs::remove_file(p);
            }
            if let Some(s) = store {
                let _ = s.clear_downloads();
            }
        });
    }
    if count > 0 {
        bump_revision();
    }
    count
}

pub fn keep_dangerous_download(id: u64) -> Result<(), String> {
    let job = {
        let mut g = lock_downloads();
        if !g.meta.get(&id).is_some_and(|m| m.awaiting_dangerous) {
            return Err("Download is not awaiting confirmation.".to_owned());
        }
        prepare_default_publish_job(&mut g, id)
            .ok_or_else(|| "Download entry not found.".to_owned())?
    };
    schedule_publish(job);
    bump_revision();
    Ok(())
}

pub fn discard_dangerous_download(id: u64) -> bool {
    let (ok, path) = {
        let mut g = lock_downloads();
        let Some(meta) = g.meta.get_mut(&id) else {
            return false;
        };
        meta.cancel_flag.store(true, Ordering::Release);
        let path = meta.staging_path.clone();
        meta.clear_pending();
        let ok = g.registry.settle(id, "canceled");
        (ok, path)
    };
    let _ = submit_download(move || {
        let _ = std::fs::remove_file(path);
    });
    bump_revision();
    ok
}

/// Retries publishing a failed download whose staged file was preserved (`P2-1`, `P3-3`).
pub fn retry_download(id: u64) -> Result<(), String> {
    enum Plan {
        Folder(PublishJob),
        SaveAs(std::path::PathBuf),
    }
    let plan = {
        let mut g = lock_downloads();
        let Some(meta) = g.meta.get_mut(&id) else {
            return Err("Download entry not found.".to_owned());
        };
        if !meta.retryable {
            return Err("Download cannot be retried.".to_owned());
        }
        let save_as = meta.retry_save_as_dest.clone();
        if let Some(entry) = g.registry.entries.get_mut(&id) {
            entry.state = "downloading";
        }
        match save_as {
            Some(dest) => Plan::SaveAs(dest),
            None => Plan::Folder(
                prepare_default_publish_job(&mut g, id)
                    .ok_or_else(|| "Download entry not found.".to_owned())?,
            ),
        }
    };
    match plan {
        Plan::Folder(job) => {
            schedule_publish(job);
            bump_revision();
            Ok(())
        }
        Plan::SaveAs(dest) => complete_save_as_download(id, &dest),
    }
}

pub(super) fn download_row_subtitle(row: &super::downloads::DownloadRowSnapshot) -> String {
    use super::downloads::DownloadRowState;
    match row.state {
        DownloadRowState::InProgress if row.saving => match row.total_bytes {
            Some(total) if total > 0 => format!(
                "Saving · {} / {}",
                format_bytes(row.received_bytes),
                format_bytes(total)
            ),
            _ => "Saving…".to_owned(),
        },
        DownloadRowState::InProgress => match row.total_bytes {
            Some(total) if total > 0 => format!(
                "{} / {}",
                format_bytes(row.received_bytes),
                format_bytes(total)
            ),
            _ => format!("Downloading · {}", format_bytes(row.received_bytes)),
        },
        DownloadRowState::AwaitingDangerousDecision => {
            "This file type can harm your computer".to_owned()
        }
        DownloadRowState::AwaitingSaveLocation => "Choose where to save…".to_owned(),
        DownloadRowState::Completed if row.file_missing => "Removed".to_owned(),
        DownloadRowState::Completed => format!("Completed · {}", format_bytes(row.received_bytes)),
        DownloadRowState::Canceled => "Canceled".to_owned(),
        DownloadRowState::Interrupted => "Interrupted".to_owned(),
        DownloadRowState::Error => row.error.clone().unwrap_or_else(|| "Failed".to_owned()),
    }
}

pub(super) fn download_progress_pct(row: &super::downloads::DownloadRowSnapshot) -> Option<f32> {
    match (row.state, row.total_bytes) {
        (super::downloads::DownloadRowState::InProgress, Some(total)) if total > 0 => {
            Some((row.received_bytes as f32 / total as f32).clamp(0.0, 1.0))
        }
        _ => None,
    }
}

pub(super) fn can_open_download_row(row: &super::downloads::DownloadRowSnapshot) -> bool {
    row.state == super::downloads::DownloadRowState::Completed
        && !row.file_missing
        && !row.dangerous
        && row
            .final_path
            .as_deref()
            .is_some_and(crate::file_actions::is_safe_external_open_path)
}

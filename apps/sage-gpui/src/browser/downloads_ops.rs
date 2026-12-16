//! CDP download event ingestion, off-thread crate placement (`submit_download` +
//! `publish_staged`), and user actions (`BP-8`, `P1-1`, `P2-1`, `P2-2`, `P3-1`, `P3-3`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use sage_browser::{
    DownloadDeadline, DownloadPublishMode, admit_download_folder_before, default_downloads_dir,
    is_dangerous, is_unc_download_path, publish_staged, sanitize_file_name, submit_download,
};
use serde_json::{Value, json};

use std::time::{Duration, Instant};

use super::downloads::{
    DownloadMeta, DownloadsInner, HOST_DOWNLOAD_TAB_ID, IO_DEADLINE, bump_revision, fail_download,
    lock_downloads, note_download_began, update_copy_progress,
};

const MAX_RECENT_AUTO_EVENTS: usize = 32;

fn check_auto_download_allowed(g: &mut DownloadsInner, tab_key: &str, bucket: &str) -> bool {
    let now = Instant::now();
    let has_gesture = !tab_key.is_empty()
        && g.last_user_gestures
            .iter()
            .any(|(k, t)| k == tab_key && now.duration_since(*t) <= Duration::from_secs(3));
    if has_gesture {
        return true;
    }
    g.recent_auto_starts
        .retain(|(_, t)| now.duration_since(*t) <= Duration::from_secs(2));
    if g.recent_auto_starts
        .iter()
        .filter(|(o, _)| o == bucket)
        .count()
        >= 2
    {
        return false;
    }
    if g.recent_auto_starts.len() >= MAX_RECENT_AUTO_EVENTS {
        g.recent_auto_starts.pop_front();
    }
    g.recent_auto_starts.push_back((bucket.to_owned(), now));
    true
}

pub(super) fn admit_or_default_download_folder(
    configured: Option<&Path>,
    deadline: DownloadDeadline,
) -> Option<PathBuf> {
    configured
        .and_then(|d| admit_download_folder_before(d, deadline))
        .or_else(|| {
            let def = default_downloads_dir()?;
            let _ = std::fs::create_dir_all(&def);
            admit_download_folder_before(&def, deadline)
        })
}

/// Handles a browser-level CDP download event without blocking file I/O on the CDP reader thread.
pub fn handle_cdp_download_event(msg: &Value) -> bool {
    let p = &msg["params"];
    let guid = p["guid"].as_str().unwrap_or("").trim();
    match msg["method"].as_str().unwrap_or("") {
        "Browser.downloadWillBegin" => {
            if !guid.is_empty() {
                let (url, fid) = (
                    p["url"].as_str().unwrap_or(""),
                    p["frameId"].as_str().unwrap_or(""),
                );
                note_download_began(fid, url);
                on_download_will_begin(
                    guid,
                    fid,
                    url,
                    p["suggestedFilename"].as_str().unwrap_or("download"),
                );
            }
            true
        }
        "Browser.downloadProgress" => {
            if !guid.is_empty() {
                on_download_progress(
                    guid,
                    p["receivedBytes"].as_u64().unwrap_or(0),
                    p["totalBytes"].as_u64().filter(|&n| n > 0),
                    p["state"].as_str().unwrap_or("inProgress"),
                );
            }
            true
        }
        _ => false,
    }
}

fn on_download_will_begin(guid: &str, frame_id: &str, url: &str, suggested: &str) {
    let sanitized = sanitize_file_name(suggested);
    let dangerous = is_dangerous(&sanitized);
    let trimmed = url.trim().strip_prefix("blob:").unwrap_or(url.trim());
    let source_url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed
    } else {
        ""
    };
    let cancel_bus = {
        let mut g = lock_downloads();
        g.ensure_user_provenance();
        let tab_key = frame_id.trim();
        let bucket = super::clear_data::origin_of_url(source_url)
            .map_or_else(|| format!("opaque:{tab_key}"), |o| format!("{tab_key}|{o}"));
        let reject = if !check_auto_download_allowed(&mut g, tab_key, &bucket) {
            Some("Blocked multiple automatic downloads from this site.".to_owned())
        } else {
            let staging_dir = g.staging_dir.clone().unwrap_or_else(|| {
                std::env::temp_dir().join(format!("sage-downloads-staging-{}", std::process::id()))
            });
            let (staging_path, host_gen) = (staging_dir.join(guid), g.host_gen);
            match g
                .registry
                .begin(HOST_DOWNLOAD_TAB_ID, source_url, &sanitized)
            {
                Ok(id) => {
                    let dest_hint = staging_dir.join(&sanitized);
                    let _ = g.registry.record_destination(id, dest_hint);
                    let _ = g.registry.destination_chosen(id);
                    g.guid_to_id.insert(guid.to_owned(), id);
                    g.meta.insert(
                        id,
                        DownloadMeta {
                            host_gen,
                            guid: guid.to_owned(),
                            staging_path,
                            dangerous,
                            ..Default::default()
                        },
                    );
                    let live: HashSet<u64> = g.registry.entries.keys().copied().collect();
                    g.meta.retain(|k, _| live.contains(k));
                    g.guid_to_id.retain(|_, v| live.contains(v));
                    None
                }
                Err(err) if err.to_string().contains("limit") => {
                    Some("Download limit reached (8 active max).".to_owned())
                }
                Err(err) => Some(format!("Download blocked: {err}")),
            }
        };
        reject.and_then(|msg| {
            g.push_toast_bounded(msg, true);
            g.host_bus.as_ref().and_then(Weak::upgrade)
        })
    };
    if let Some(bus) = cancel_bus {
        let _ = bus.send_command_async(None, "Browser.cancelDownload", json!({ "guid": guid }));
    }
    bump_revision();
}

fn on_download_progress(guid: &str, received: u64, total: Option<u64>, state: &str) {
    let mut remove_path: Option<PathBuf> = None;
    let mut publish_job: Option<PublishJob> = None;
    {
        let mut g = lock_downloads();
        let Some(&id) = g.guid_to_id.get(guid) else {
            return;
        };
        let _ = g.registry.progress(id, received, total);
        match state {
            "inProgress" => {}
            "canceled" => {
                if let Some(meta) = g.meta.get_mut(&id) {
                    meta.cancel_flag.store(true, Ordering::Release);
                    remove_path = Some(meta.staging_path.clone());
                    meta.clear_pending();
                }
                let _ = g.registry.settle(id, "canceled");
            }
            "completed" => {
                let dangerous = g.meta.get(&id).is_some_and(|m| m.dangerous);
                if dangerous || g.ask_download {
                    if let Some(meta) = g.meta.get_mut(&id) {
                        meta.awaiting_dangerous = dangerous;
                        meta.awaiting_save_as = !dangerous;
                    }
                    g.unseen_finished = true;
                } else {
                    publish_job = prepare_default_publish_job(&mut g, id);
                }
            }
            _ => {
                if let Some(meta) = g.meta.get_mut(&id) {
                    remove_path = Some(meta.staging_path.clone());
                    meta.error = Some("Download interrupted.".to_owned());
                }
                let _ = g.registry.settle(id, "interrupted");
            }
        }
    }
    if let Some(path) = remove_path {
        let _ = submit_download(move || {
            let _ = std::fs::remove_file(path);
        });
    }
    if let Some(job) = publish_job {
        schedule_publish(job);
    }
    bump_revision();
}

pub(super) struct PublishJob {
    pub id: u64,
    pub staging_path: PathBuf,
    pub folder: Option<PathBuf>,
    pub file_name: String,
    pub mode: DownloadPublishMode,
    pub cancel: Arc<AtomicBool>,
}

pub(super) fn prepare_default_publish_job(
    g: &mut super::downloads::DownloadsInner,
    id: u64,
) -> Option<PublishJob> {
    let file_name = g
        .registry
        .entries
        .get(&id)
        .map(|e| sanitize_file_name(&e.file_name))
        .unwrap_or_else(|| "download".to_owned());
    let folder = g.download_dir.clone();
    let meta = g.meta.get_mut(&id)?;
    meta.begin_publish();
    Some(PublishJob {
        id,
        staging_path: meta.staging_path.clone(),
        folder,
        file_name,
        mode: DownloadPublishMode::Unique,
        cancel: Arc::clone(&meta.cancel_flag),
    })
}

enum PublishOutcome {
    Ok(PathBuf),
    Canceled,
    MissingStaging,
    Err(String),
}

fn run_publish_job(job: &PublishJob) -> PublishOutcome {
    if job.cancel.load(Ordering::Acquire) {
        return PublishOutcome::Canceled;
    }
    let deadline = DownloadDeadline::after(IO_DEADLINE);
    let (folder, err_msg) = match (job.mode, job.folder.as_deref()) {
        (DownloadPublishMode::ReplaceConfirmed, Some(dir)) => (
            admit_download_folder_before(dir, deadline),
            "Selected folder is not writable or not allowed.",
        ),
        _ => (
            admit_or_default_download_folder(job.folder.as_deref(), deadline),
            "Download folder is unavailable or not allowed.",
        ),
    };
    let Some(folder) = folder else {
        return PublishOutcome::Err(err_msg.to_owned());
    };
    if !job.staging_path.exists() {
        return PublishOutcome::MissingStaging;
    }
    let id = job.id;
    let mut on_progress = |copied: u64, total: u64| update_copy_progress(id, copied, total);
    match publish_staged(
        &job.staging_path,
        &folder,
        &job.file_name,
        job.mode,
        deadline,
        &job.cancel,
        &mut on_progress,
    ) {
        Ok(path) => PublishOutcome::Ok(path),
        Err(e)
            if e.kind() == std::io::ErrorKind::Interrupted
                && job.cancel.load(Ordering::Acquire) =>
        {
            PublishOutcome::Canceled
        }
        Err(e) => PublishOutcome::Err(format!("Could not save file: {e}")),
    }
}

pub(super) fn schedule_publish(job: PublishJob) -> bool {
    let id = job.id;
    let queued = submit_download(move || finish_publish_outcome(id, run_publish_job(&job)));
    if !queued {
        let msg = "Download worker queue is full.".to_owned();
        finish_publish_outcome(id, PublishOutcome::Err(msg));
    }
    queued
}

fn finish_publish_outcome(id: u64, outcome: PublishOutcome) {
    let mut remove_staging: Option<PathBuf> = None;
    let persist_req = {
        let mut g = lock_downloads();
        match outcome {
            PublishOutcome::Ok(final_path) => {
                let (file_name, source_origin, total_bytes) =
                    if let Some(entry) = g.registry.entries.get_mut(&id) {
                        if let Some(n) = final_path.file_name().and_then(|n| n.to_str()) {
                            entry.file_name = n.to_owned();
                        }
                        (
                            entry.file_name.clone(),
                            entry.source.clone(),
                            entry.total_bytes.unwrap_or(entry.received_bytes),
                        )
                    } else {
                        Default::default()
                    };
                let dangerous = g.meta.get_mut(&id).is_some_and(|meta| {
                    meta.clear_pending();
                    (meta.final_path, meta.retry_save_as_dest) = (Some(final_path.clone()), None);
                    (meta.file_missing, meta.error) = (false, None);
                    meta.dangerous
                });
                g.registry.destinations.insert(id, final_path.clone());
                let _ = g.registry.settle(id, "completed");
                g.unseen_finished = true;
                g.history_store.clone().map(|store| {
                    (
                        store,
                        sage_workbench_store::PersistedDownload {
                            id: 0,
                            file_name,
                            source_origin,
                            final_path: final_path.to_string_lossy().into_owned(),
                            total_bytes,
                            dangerous,
                            completed_at: 0,
                        },
                    )
                })
            }
            PublishOutcome::Canceled => {
                if let Some(meta) = g.meta.get_mut(&id) {
                    meta.clear_pending();
                    meta.error = None;
                    remove_staging = Some(meta.staging_path.clone());
                }
                let _ = g.registry.settle(id, "canceled");
                None
            }
            PublishOutcome::MissingStaging => {
                fail_download(
                    &mut g,
                    id,
                    "Staged download file is no longer available.",
                    false,
                );
                None
            }
            PublishOutcome::Err(err) => {
                fail_download(&mut g, id, err, true);
                None
            }
        }
    };
    if let Some(p) = remove_staging {
        let _ = std::fs::remove_file(p);
    }
    if let Some((store, row)) = persist_req
        && let Ok(db_id) = store.record_download(row)
        && db_id > 0
        && let Some(meta) = lock_downloads().meta.get_mut(&id)
    {
        meta.persisted_db_id = Some(db_id);
    }
    bump_revision();
}

/// Publishes a staged download to a user-confirmed Save As path, honouring explicit replacement (`P3-1`).
pub fn complete_save_as_download(id: u64, chosen_path: &Path) -> Result<(), String> {
    if is_unc_download_path(chosen_path) {
        return Err("Network or UNC download folders are not allowed.".to_owned());
    }
    let parent = chosen_path
        .parent()
        .ok_or_else(|| "Choose a local folder for the download.".to_owned())?
        .to_path_buf();
    let file_name = sanitize_file_name(
        chosen_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download"),
    );
    let (staging_path, cancel) = {
        let mut g = lock_downloads();
        let meta = g
            .meta
            .get_mut(&id)
            .ok_or_else(|| "Download entry not found.".to_owned())?;
        meta.begin_publish();
        meta.retry_save_as_dest = Some(chosen_path.to_path_buf());
        (meta.staging_path.clone(), Arc::clone(&meta.cancel_flag))
    };
    if !schedule_publish(PublishJob {
        id,
        staging_path,
        folder: Some(parent),
        file_name,
        mode: DownloadPublishMode::ReplaceConfirmed,
        cancel,
    }) {
        return Err("Download worker queue is full.".to_owned());
    }
    bump_revision();
    Ok(())
}

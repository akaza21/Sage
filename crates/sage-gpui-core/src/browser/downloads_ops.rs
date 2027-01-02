//! CDP download event ingestion, off-thread crate placement (`submit_download` +
//! `publish_staged`), and user actions (`BP-8`, `P1-1`, `P2-1`, `P2-2`, `P3-1`, `P3-3`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sage_browser::{
    DownloadDeadline, DownloadPublishMode, admit_download_folder_before, is_dangerous,
    is_unc_download_path, publish_staged, sanitize_file_name, submit_download,
};
use serde_json::Value;

use std::time::{Duration, Instant};

use super::downloads::{
    DownloadMeta, DownloadsInner, HOST_DOWNLOAD_TAB_ID, IO_DEADLINE,
    admit_or_default_download_folder, bump_revision, cancel_in_browser, fail_download,
    lock_downloads, note_download_began, push_bounded, update_copy_progress,
};

const MAX_RECENT_AUTO_EVENTS: usize = 32;
const SAVE_LINK_WAIT: Duration = Duration::from_secs(30);

pub(super) fn note_link_to_save_as(tab_key: &str) {
    let link = (tab_key.to_owned(), Instant::now());
    push_bounded(&mut lock_downloads().links_to_save_as, 32, link);
}

fn take_link_to_save_as(g: &mut DownloadsInner, tab_key: &str) -> bool {
    let links = &mut g.links_to_save_as;
    links.retain(|(_, at)| at.elapsed() <= SAVE_LINK_WAIT);
    let at = links.iter().position(|(tab, _)| tab == tab_key);
    at.and_then(|at| links.remove(at)).is_some()
}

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
    let start = (bucket.to_owned(), now);
    push_bounded(&mut g.recent_auto_starts, MAX_RECENT_AUTO_EVENTS, start);
    true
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
    let refused = {
        let mut g = lock_downloads();
        g.ensure_user_provenance();
        let tab_key = g.resolve_gesture_tab_key(frame_id.trim()).to_owned();
        let bucket = super::clear_data::origin_of_url(source_url)
            .map_or_else(|| format!("opaque:{tab_key}"), |o| format!("{tab_key}|{o}"));
        let asks_where = take_link_to_save_as(&mut g, &tab_key);
        let reject = if !check_auto_download_allowed(&mut g, &tab_key, &bucket) {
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
                            asks_where,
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
        reject.map(|msg| {
            g.push_toast_bounded(msg, true);
            g.host_bus.clone()
        })
    };
    if let Some(host_bus) = refused {
        cancel_in_browser(host_bus, guid);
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
                remove_path = g.meta.get_mut(&id).map(DownloadMeta::cancel);
                let _ = g.registry.settle(id, "canceled");
            }
            "completed" => {
                let dangerous = g.meta.get(&id).is_some_and(|m| m.dangerous);
                if dangerous || g.asks_where(id) {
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
        remove_file_async(path);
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

pub(super) fn prepare_default_publish_job(g: &mut DownloadsInner, id: u64) -> Option<PublishJob> {
    let (folder, file_name) = (g.download_dir.clone(), g.file_name(id));
    publish_job(g, id, folder, &file_name, DownloadPublishMode::Unique)
}

fn publish_job(
    g: &mut DownloadsInner,
    id: u64,
    folder: Option<PathBuf>,
    file_name: &str,
    mode: DownloadPublishMode,
) -> Option<PublishJob> {
    let meta = g.meta.get_mut(&id)?;
    meta.begin_publish();
    Some(PublishJob {
        id,
        staging_path: meta.staging_path.clone(),
        folder,
        file_name: sanitize_file_name(file_name),
        mode,
        cancel: Arc::clone(&meta.cancel_flag),
    })
}

pub(super) fn remove_file_async(path: PathBuf) {
    let _ = submit_download(move || {
        let _ = std::fs::remove_file(path);
    });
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
    let outcome = match (job.mode, job.folder.as_deref()) {
        (DownloadPublishMode::ReplaceConfirmed, Some(dir)) => {
            admit_download_folder_before(dir, deadline)
                .ok_or("Selected folder is not writable or not allowed.")
        }
        _ => admit_or_default_download_folder(job.folder.as_deref(), deadline)
            .ok_or("Download folder is unavailable or not allowed."),
    }
    .map_or_else(
        |err| PublishOutcome::Err(err.to_owned()),
        |folder| {
            if !job.staging_path.exists() {
                return PublishOutcome::MissingStaging;
            }
            let id = job.id;
            let mut on_progress = |c, t| update_copy_progress(id, c, t);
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
                Err(e) => PublishOutcome::Err(format!("Could not save file: {e}")),
            }
        },
    );
    if !matches!(outcome, PublishOutcome::Ok(_)) && job.cancel.load(Ordering::Acquire) {
        PublishOutcome::Canceled
    } else {
        outcome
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
                    meta.final_path = Some(final_path.clone());
                    meta.retry_save_as_dest = None;
                    meta.file_missing = false;
                    meta.error = None;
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
                let msg = "Staged download file is no longer available.";
                fail_download(&mut g, id, msg, false);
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
    {
        let attached = lock_downloads().meta.get_mut(&id).is_some_and(|meta| {
            meta.persisted_db_id = Some(db_id);
            true
        });
        if !attached {
            let _ = store.remove_download_by_id(db_id);
        }
    }
    bump_revision();
}

/// Publishes a staged download to a user-confirmed Save As path, honouring explicit replacement (`P3-1`).
pub fn complete_save_as_download(id: u64, chosen_path: &Path) -> sage_core::error::AppResult<()> {
    use sage_core::error::AppError;
    if is_unc_download_path(chosen_path) {
        return Err(AppError::InvalidRequest(
            "Network or UNC download folders are not allowed.".into(),
        ));
    }
    let parent = chosen_path
        .parent()
        .ok_or_else(|| AppError::InvalidRequest("Choose a local folder for the download.".into()))?
        .to_path_buf();
    let file_name = chosen_path.file_name().and_then(|name| name.to_str());
    let job = {
        let mut g = lock_downloads();
        let (file_name, mode) = (
            file_name.unwrap_or("download"),
            DownloadPublishMode::ReplaceConfirmed,
        );
        let job = publish_job(&mut g, id, Some(parent), file_name, mode)
            .ok_or_else(|| AppError::InvalidRequest("Download entry not found.".into()))?;
        if let Some(meta) = g.meta.get_mut(&id) {
            meta.retry_save_as_dest = Some(chosen_path.to_path_buf());
        }
        job
    };
    if !schedule_publish(job) {
        return Err(AppError::ResourceLimit(
            "Download worker queue is full.".into(),
        ));
    }
    bump_revision();
    Ok(())
}

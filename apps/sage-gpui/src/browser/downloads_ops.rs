//! CDP download event ingestion, off-thread crate placement (`submit_download` +
//! `publish_staged`), and user actions (`BP-8`, `P1-1`, `P2-1`, `P2-2`, `P3-1`, `P3-3`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use sage_browser::{
    DownloadDeadline, DownloadPublishMode, NavigationProvenance, admit_download_folder_before,
    default_downloads_dir, is_dangerous, is_unc_download_path, publish_staged, sanitize_file_name,
    submit_download,
};
use serde_json::{Value, json};

use std::time::{Duration, Instant};

use super::downloads::{
    DownloadMeta, DownloadsInner, HOST_DOWNLOAD_TAB_ID, IO_DEADLINE, bump_revision, fail_download,
    lock_downloads, note_download_began,
};

const MAX_RECENT_AUTO_EVENTS: usize = 32;

fn check_auto_download_allowed(g: &mut DownloadsInner, origin: &str) -> bool {
    let now = Instant::now();
    if g.last_user_gesture
        .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(3))
    {
        return true;
    }
    g.recent_auto_starts
        .retain(|(_, t)| now.duration_since(*t) <= Duration::from_secs(2));
    if g.recent_auto_starts
        .iter()
        .filter(|(o, _)| o == origin)
        .count()
        >= 2
    {
        return false;
    }
    if g.recent_auto_starts.len() >= MAX_RECENT_AUTO_EVENTS {
        g.recent_auto_starts.pop_front();
    }
    g.recent_auto_starts.push_back((origin.to_owned(), now));
    true
}

fn normalize_download_source_url(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed;
    }
    if let Some(inner) = trimmed.strip_prefix("blob:")
        && (inner.starts_with("http://") || inner.starts_with("https://"))
    {
        return inner;
    }
    ""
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
    match msg["method"].as_str().unwrap_or("") {
        "Browser.downloadWillBegin" => {
            let p = &msg["params"];
            let guid = p["guid"].as_str().unwrap_or("").trim();
            if !guid.is_empty() {
                let url = p["url"].as_str().unwrap_or("");
                let frame_id = p["frameId"].as_str().unwrap_or("");
                note_download_began(frame_id, url);
                on_download_will_begin(
                    guid,
                    url,
                    p["suggestedFilename"].as_str().unwrap_or("download"),
                );
            }
            true
        }
        "Browser.downloadProgress" => {
            let p = &msg["params"];
            let guid = p["guid"].as_str().unwrap_or("").trim();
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

fn on_download_will_begin(guid: &str, url: &str, suggested: &str) {
    let sanitized = sanitize_file_name(suggested);
    let dangerous = is_dangerous(&sanitized);
    let source_url = normalize_download_source_url(url);
    let cancel_bus = {
        let mut g = lock_downloads();
        if !g.registry.is_agent(HOST_DOWNLOAD_TAB_ID) {
            g.registry
                .set_provenance(HOST_DOWNLOAD_TAB_ID, NavigationProvenance::User);
        }
        let origin_key = super::clear_data::origin_of_url(source_url).unwrap_or_default();
        if !check_auto_download_allowed(&mut g, &origin_key) {
            g.push_toast_bounded(
                "Blocked multiple automatic downloads from this site.".to_owned(),
                true,
            );
            g.host_bus.as_ref().and_then(Weak::upgrade)
        } else {
            let staging_dir = g
                .staging_dir
                .clone()
                .unwrap_or_else(|| std::env::temp_dir().join("sage-downloads-staging"));
            let staging_path = staging_dir.join(guid);
            let host_gen = g.host_gen;
            match g
                .registry
                .begin(HOST_DOWNLOAD_TAB_ID, source_url, &sanitized)
            {
                Ok(id) => {
                    let _ = g.registry.record_destination(id, staging_path.clone());
                    let _ = g.registry.destination_chosen(id);
                    if let Some(entry) = g.registry.entries.get_mut(&id) {
                        entry.file_name = sanitized;
                    }
                    g.guid_to_id.insert(guid.to_owned(), id);
                    g.meta.insert(
                        id,
                        DownloadMeta {
                            host_gen,
                            guid: guid.to_owned(),
                            staging_path,
                            final_path: None,
                            retry_save_as_dest: None,
                            cancel_flag: Arc::new(AtomicBool::new(false)),
                            dangerous,
                            awaiting_dangerous: false,
                            awaiting_save_as: false,
                            save_prompted: false,
                            publishing: false,
                            retryable: false,
                            file_missing: false,
                            error: None,
                        },
                    );
                    let live_ids: HashSet<u64> = g.registry.entries.keys().copied().collect();
                    g.meta.retain(|k, _| live_ids.contains(k));
                    g.guid_to_id.retain(|_, v| live_ids.contains(v));
                    None
                }
                Err(err) => {
                    let toast = if err.to_string().contains("limit") {
                        "Download limit reached (8 active max).".to_owned()
                    } else {
                        format!("Download blocked: {err}")
                    };
                    g.push_toast_bounded(toast, true);
                    g.host_bus.as_ref().and_then(Weak::upgrade)
                }
            }
        }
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
                    meta.awaiting_dangerous = false;
                    meta.awaiting_save_as = false;
                    meta.publishing = false;
                    meta.retryable = false;
                }
                let _ = g.registry.settle(id, "canceled");
            }
            "completed" => {
                let dangerous = g.meta.get(&id).is_some_and(|m| m.dangerous);
                if dangerous {
                    if let Some(meta) = g.meta.get_mut(&id) {
                        meta.awaiting_dangerous = true;
                    }
                    g.unseen_finished = true;
                } else if g.ask_download {
                    if let Some(meta) = g.meta.get_mut(&id) {
                        meta.awaiting_save_as = true;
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
    meta.awaiting_dangerous = false;
    meta.publishing = true;
    meta.retryable = false;
    meta.error = None;
    meta.cancel_flag.store(false, Ordering::Release);
    Some(PublishJob {
        id,
        staging_path: meta.staging_path.clone(),
        folder,
        file_name,
        mode: DownloadPublishMode::Unique,
        cancel: Arc::clone(&meta.cancel_flag),
    })
}

pub(super) fn schedule_publish(job: PublishJob) -> bool {
    let id = job.id;
    let queued = submit_download(move || {
        let deadline = DownloadDeadline::after(IO_DEADLINE);
        let outcome = (|| -> Result<PathBuf, String> {
            let folder = match (job.mode, job.folder.as_deref()) {
                (DownloadPublishMode::ReplaceConfirmed, Some(dir)) => {
                    admit_download_folder_before(dir, deadline).ok_or_else(|| {
                        "Selected folder is not writable or not allowed.".to_owned()
                    })?
                }
                _ => admit_or_default_download_folder(job.folder.as_deref(), deadline)
                    .ok_or_else(|| "Download folder is unavailable or not allowed.".to_owned())?,
            };
            if !job.staging_path.exists() {
                return Err("Staged download file is missing.".to_owned());
            }
            publish_staged(
                &job.staging_path,
                &folder,
                &job.file_name,
                job.mode,
                deadline,
                &job.cancel,
            )
            .map_err(|e| format!("Could not save file: {e}"))
        })();
        finish_publish_outcome(id, outcome);
    });
    if !queued {
        finish_publish_outcome(id, Err("Download worker queue is full.".to_owned()));
    }
    queued
}

fn finish_publish_outcome(id: u64, outcome: Result<PathBuf, String>) {
    let persist_req = {
        let mut g = lock_downloads();
        match outcome {
            Ok(final_path) => {
                let mut file_name = String::new();
                let mut source_origin = String::new();
                let mut total_bytes = 0u64;
                if let Some(final_name) = final_path.file_name().and_then(|n| n.to_str())
                    && let Some(entry) = g.registry.entries.get_mut(&id)
                {
                    entry.file_name = final_name.to_owned();
                }
                if let Some(entry) = g.registry.entries.get(&id) {
                    file_name = entry.file_name.clone();
                    source_origin = entry.source.clone();
                    total_bytes = entry.total_bytes.unwrap_or(entry.received_bytes);
                }
                let dangerous = g.meta.get(&id).is_some_and(|m| m.dangerous);
                if let Some(meta) = g.meta.get_mut(&id) {
                    meta.final_path = Some(final_path.clone());
                    meta.retry_save_as_dest = None;
                    meta.awaiting_dangerous = false;
                    meta.awaiting_save_as = false;
                    meta.publishing = false;
                    meta.retryable = false;
                    meta.file_missing = false;
                    meta.error = None;
                }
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
            Err(err) => {
                fail_download(&mut g, id, err);
                None
            }
        }
    };
    if let Some((store, row)) = persist_req {
        let _ = store.record_download(row);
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
    let raw_name = chosen_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    let clean_name = sanitize_file_name(raw_name);
    let (staging_path, cancel) = {
        let mut g = lock_downloads();
        let meta = g
            .meta
            .get_mut(&id)
            .ok_or_else(|| "Download entry not found.".to_owned())?;
        meta.awaiting_save_as = false;
        meta.publishing = true;
        meta.retryable = false;
        meta.retry_save_as_dest = Some(chosen_path.to_path_buf());
        meta.cancel_flag.store(false, Ordering::Release);
        (meta.staging_path.clone(), Arc::clone(&meta.cancel_flag))
    };
    let queued = schedule_publish(PublishJob {
        id,
        staging_path,
        folder: Some(parent),
        file_name: clean_name,
        mode: DownloadPublishMode::ReplaceConfirmed,
        cancel,
    });
    if !queued {
        return Err("Download worker queue is full.".to_owned());
    }
    bump_revision();
    Ok(())
}

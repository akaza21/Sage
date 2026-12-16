//! CDP download event ingestion, off-thread crate placement (`submit_download` +
//! `publish_staged_file`), and user actions (`BP-8`, `P1-1`, `P2-1`, `P2-2`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Weak;

use sage_browser::{
    DownloadDeadline, admit_download_folder_before, default_downloads_dir, is_dangerous,
    is_unc_download_path, publish_staged_file, publish_staged_to_exact_path, sanitize_file_name,
    submit_download,
};
use serde_json::{Value, json};

use super::downloads::{
    DownloadMeta, HOST_DOWNLOAD_TAB_ID, IO_DEADLINE, bump_revision, fail_download, lock_downloads,
};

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
    "https://about.blank/"
}

/// Claims the next download awaiting Save As with ZERO filesystem I/O (`P1-1`, `P3-6`).
/// Serializes Save-As prompts so at most one native dialog is open at a time.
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
    let mut g = lock_downloads();
    g.save_as_dialog_open = false;
    drop(g);
    bump_revision();
}

/// Resolves an initial directory for the Save-As dialog off the UI thread (`P1-1`).
pub(super) fn resolve_save_as_initial_dir(configured: Option<&Path>) -> PathBuf {
    let deadline = DownloadDeadline::after(IO_DEADLINE);
    configured
        .and_then(|d| admit_download_folder_before(d, deadline))
        .or_else(|| {
            let def = default_downloads_dir()?;
            let _ = std::fs::create_dir_all(&def);
            admit_download_folder_before(&def, deadline)
        })
        .or_else(default_downloads_dir)
        .unwrap_or_else(std::env::temp_dir)
}

/// Handles a browser-level CDP download event (`Browser.downloadWillBegin` or
/// `Browser.downloadProgress`). Never runs blocking file I/O on the CDP reader thread (`P2-1`).
pub fn handle_cdp_download_event(msg: &Value) -> bool {
    match msg["method"].as_str().unwrap_or("") {
        "Browser.downloadWillBegin" => {
            let p = &msg["params"];
            let guid = p["guid"].as_str().unwrap_or("").trim();
            if !guid.is_empty() {
                super::downloads::note_download_began();
                on_download_will_begin(
                    guid,
                    p["url"].as_str().unwrap_or(""),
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
                        dangerous,
                        awaiting_dangerous: false,
                        awaiting_save_as: false,
                        save_prompted: false,
                        publishing: false,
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
    };
    if let Some(bus) = cancel_bus {
        let _ = bus.send_command_async(None, "Browser.cancelDownload", json!({ "guid": guid }));
    }
    bump_revision();
}

fn on_download_progress(guid: &str, received: u64, total: Option<u64>, state: &str) {
    let mut remove_path: Option<PathBuf> = None;
    let mut publish_job: Option<(u64, PathBuf, Option<PathBuf>, String)> = None;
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
                    remove_path = Some(meta.staging_path.clone());
                    meta.awaiting_dangerous = false;
                    meta.awaiting_save_as = false;
                    meta.publishing = false;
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
                } else if g.meta.contains_key(&id) {
                    let name = g
                        .registry
                        .entries
                        .get(&id)
                        .map(|e| sanitize_file_name(&e.file_name))
                        .unwrap_or_else(|| "download".to_owned());
                    let dir = g.download_dir.clone();
                    if let Some(meta) = g.meta.get_mut(&id) {
                        meta.publishing = true;
                        publish_job = Some((id, meta.staging_path.clone(), dir, name));
                    }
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
    if let Some((id, staging_path, configured, file_name)) = publish_job {
        schedule_publish_into_folder(id, staging_path, configured, file_name);
    }
    bump_revision();
}

fn schedule_publish_into_folder(
    id: u64,
    staging_path: PathBuf,
    configured: Option<PathBuf>,
    file_name: String,
) {
    let queued = submit_download(move || {
        let outcome =
            publish_into_default_folder_io(&staging_path, configured.as_deref(), &file_name);
        finish_publish_outcome(id, outcome);
    });
    if !queued {
        finish_publish_outcome(id, Err("Download worker queue is full.".to_owned()));
    }
}

fn publish_into_default_folder_io(
    staging_path: &Path,
    configured: Option<&Path>,
    file_name: &str,
) -> Result<PathBuf, String> {
    let deadline = DownloadDeadline::after(IO_DEADLINE);
    let folder = match configured {
        Some(dir) => admit_download_folder_before(dir, deadline),
        None => {
            let def = default_downloads_dir()
                .ok_or_else(|| "System Downloads folder is unavailable.".to_owned())?;
            let _ = std::fs::create_dir_all(&def);
            admit_download_folder_before(&def, deadline)
        }
    }
    .ok_or_else(|| "Download folder is unavailable or not allowed.".to_owned())?;
    if !staging_path.exists() {
        return Err("Staged download file is missing.".to_owned());
    }
    publish_staged_file(staging_path, &folder, file_name, deadline)
        .map_err(|e| format!("Could not save file: {e}"))
}

fn finish_publish_outcome(id: u64, outcome: Result<PathBuf, String>) {
    let stale_to_remove = {
        let mut g = lock_downloads();
        match outcome {
            Ok(final_path) => {
                if let Some(final_name) = final_path.file_name().and_then(|n| n.to_str())
                    && let Some(entry) = g.registry.entries.get_mut(&id)
                {
                    entry.file_name = final_name.to_owned();
                }
                if let Some(meta) = g.meta.get_mut(&id) {
                    meta.final_path = Some(final_path.clone());
                    meta.awaiting_dangerous = false;
                    meta.awaiting_save_as = false;
                    meta.publishing = false;
                    meta.error = None;
                }
                g.registry.destinations.insert(id, final_path);
                let _ = g.registry.settle(id, "completed");
                g.unseen_finished = true;
                None
            }
            Err(err) => fail_download(&mut g, id, err),
        }
    };
    if let Some(stale) = stale_to_remove {
        let _ = std::fs::remove_file(stale);
    }
    bump_revision();
}

/// Moves a held dangerous download into the admitted Downloads folder on the bounded download worker (`P2-1`).
pub fn keep_dangerous_download(id: u64) -> Result<(), String> {
    let job = {
        let mut g = lock_downloads();
        if !g.meta.get(&id).is_some_and(|m| m.awaiting_dangerous) {
            return Err("Download is not awaiting confirmation.".to_owned());
        }
        let name = g
            .registry
            .entries
            .get(&id)
            .map(|e| sanitize_file_name(&e.file_name))
            .unwrap_or_else(|| "download".to_owned());
        let configured = g.download_dir.clone();
        let meta = g
            .meta
            .get_mut(&id)
            .ok_or_else(|| "Download entry not found.".to_owned())?;
        meta.awaiting_dangerous = false;
        meta.publishing = true;
        (meta.staging_path.clone(), configured, name)
    };
    schedule_publish_into_folder(id, job.0, job.1, job.2);
    bump_revision();
    Ok(())
}

pub fn discard_dangerous_download(id: u64) -> bool {
    let (ok, path) = {
        let mut g = lock_downloads();
        let Some(meta) = g.meta.get_mut(&id) else {
            return false;
        };
        let path = meta.staging_path.clone();
        meta.awaiting_dangerous = false;
        meta.awaiting_save_as = false;
        meta.publishing = false;
        let ok = g.registry.settle(id, "canceled");
        (ok, path)
    };
    let _ = submit_download(move || {
        let _ = std::fs::remove_file(path);
    });
    bump_revision();
    ok
}

/// Schedules publishing a staged download to a user-chosen Save-As path without replacing any
/// existing file (`P2-1`), off the UI thread on the crate's download worker.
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
    let staging = {
        let mut g = lock_downloads();
        let meta = g
            .meta
            .get_mut(&id)
            .ok_or_else(|| "Download entry not found.".to_owned())?;
        meta.awaiting_save_as = false;
        meta.publishing = true;
        meta.staging_path.clone()
    };
    let queued = submit_download(move || {
        let deadline = DownloadDeadline::after(IO_DEADLINE);
        let res = (|| -> Result<PathBuf, String> {
            let admitted_parent = admit_download_folder_before(&parent, deadline)
                .ok_or_else(|| "Selected folder is not writable or not allowed.".to_owned())?;
            if !staging.exists() {
                return Err("Staged download file is missing.".to_owned());
            }
            let dest = admitted_parent.join(&clean_name);
            publish_staged_to_exact_path(&staging, &dest, deadline)
                .map_err(|e| format!("Could not save file: {e}"))
        })();
        finish_publish_outcome(id, res);
    });
    if !queued {
        finish_publish_outcome(id, Err("Download worker queue is full.".to_owned()));
        return Err("Download worker queue is full.".to_owned());
    }
    bump_revision();
    Ok(())
}

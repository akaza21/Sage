//! CDP download event ingestion and user actions for browser downloads (`BP-8`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Weak;

use sage_browser::{
    DownloadDeadline, NavigationProvenance, admit_download_folder_before, default_downloads_dir,
    is_dangerous, is_unc_download_path, sanitize_file_name,
};
use serde_json::{Value, json};

use super::downloads::{
    DownloadMeta, HOST_DOWNLOAD_TAB_ID, IO_DEADLINE, bump_revision, finalize_into_default_folder,
    manager, move_staged_file, resolve_admitted_folder,
};

pub(super) fn claim_next_save_as_prompt() -> Option<(u64, String, PathBuf)> {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let folder = resolve_admitted_folder(g.download_dir.as_deref())
        .or_else(default_downloads_dir)
        .unwrap_or_else(std::env::temp_dir);
    for (&id, meta) in &mut g.meta {
        if meta.awaiting_save_as && !meta.save_prompted {
            meta.save_prompted = true;
            let name = g
                .registry
                .entries
                .get(&id)
                .map(|e| e.file_name.clone())
                .unwrap_or_else(|| "download".to_owned());
            return Some((id, name, folder));
        }
    }
    None
}

/// Handles a browser-level CDP download event (`Browser.downloadWillBegin` or
/// `Browser.downloadProgress`). Returns `true` when the message was a download event.
pub fn handle_cdp_download_event(msg: &Value) -> bool {
    match msg["method"].as_str().unwrap_or("") {
        "Browser.downloadWillBegin" => {
            let p = &msg["params"];
            let guid = p["guid"].as_str().unwrap_or("").trim();
            if !guid.is_empty() {
                on_download_will_begin(
                    guid,
                    p["url"].as_str().unwrap_or("https://localhost/"),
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
    let source_url = if url.starts_with("http://") || url.starts_with("https://") {
        url
    } else {
        "https://localhost/"
    };
    let cancel_bus = {
        let mut g = manager()
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.registry
            .set_provenance(HOST_DOWNLOAD_TAB_ID, NavigationProvenance::User);
        let staging_dir = g
            .staging_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("sage-downloads-staging"));
        let _ = std::fs::create_dir_all(&staging_dir);
        let staging_path = staging_dir.join(guid);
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
                        guid: guid.to_owned(),
                        staging_path,
                        final_path: None,
                        dangerous,
                        awaiting_dangerous: false,
                        awaiting_save_as: false,
                        save_prompted: false,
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
                g.pending_toasts.push_back((toast, true));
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
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(&id) = g.guid_to_id.get(guid) else {
        return;
    };
    let _ = g.registry.progress(id, received, total);
    match state {
        "inProgress" => {}
        "canceled" => {
            if let Some(meta) = g.meta.get_mut(&id) {
                let _ = std::fs::remove_file(&meta.staging_path);
                meta.awaiting_dangerous = false;
                meta.awaiting_save_as = false;
            }
            let _ = g.registry.settle(id, "canceled");
        }
        "completed" => {
            let dangerous = g.meta.get(&id).is_some_and(|m| m.dangerous);
            if dangerous {
                if let Some(meta) = g.meta.get_mut(&id) {
                    meta.awaiting_dangerous = true;
                }
            } else if g.ask_download {
                if let Some(meta) = g.meta.get_mut(&id) {
                    meta.awaiting_save_as = true;
                }
            } else {
                finalize_into_default_folder(&mut g, id);
            }
        }
        _ => {
            if let Some(meta) = g.meta.get_mut(&id) {
                let _ = std::fs::remove_file(&meta.staging_path);
                meta.error = Some("Download interrupted.".to_owned());
            }
            let _ = g.registry.settle(id, "interrupted");
        }
    }
    drop(g);
    bump_revision();
}

pub fn keep_dangerous_download(id: u64) -> Result<PathBuf, String> {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !g.meta.get(&id).is_some_and(|m| m.awaiting_dangerous) {
        return Err("Download is not awaiting confirmation.".to_owned());
    }
    finalize_into_default_folder(&mut g, id);
    let result = g
        .meta
        .get(&id)
        .and_then(|m| m.final_path.clone())
        .ok_or_else(|| {
            g.meta
                .get(&id)
                .and_then(|m| m.error.clone())
                .unwrap_or_else(|| "Could not save download.".to_owned())
        });
    drop(g);
    bump_revision();
    result
}

pub fn discard_dangerous_download(id: u64) -> bool {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(meta) = g.meta.get_mut(&id) else {
        return false;
    };
    let _ = std::fs::remove_file(&meta.staging_path);
    meta.awaiting_dangerous = false;
    meta.awaiting_save_as = false;
    let ok = g.registry.settle(id, "canceled");
    drop(g);
    bump_revision();
    ok
}

pub fn complete_save_as_download(id: u64, chosen_path: &Path) -> Result<PathBuf, String> {
    if is_unc_download_path(chosen_path) {
        return Err("Network or UNC download folders are not allowed.".to_owned());
    }
    let parent = chosen_path
        .parent()
        .ok_or_else(|| "Choose a local folder for the download.".to_owned())?;
    let admitted_parent =
        admit_download_folder_before(parent, DownloadDeadline::after(IO_DEADLINE))
            .ok_or_else(|| "Selected folder is not writable or not allowed.".to_owned())?;
    let raw_name = chosen_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    let clean_name = sanitize_file_name(raw_name);
    let dest = admitted_parent.join(&clean_name);
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let staging = g
        .meta
        .get(&id)
        .map(|m| m.staging_path.clone())
        .ok_or_else(|| "Download entry not found.".to_owned())?;
    move_staged_file(&staging, &dest)?;
    if let Some(entry) = g.registry.entries.get_mut(&id) {
        entry.file_name = clean_name;
    }
    if let Some(meta) = g.meta.get_mut(&id) {
        meta.final_path = Some(dest.clone());
        meta.awaiting_save_as = false;
        meta.error = None;
    }
    g.registry.destinations.insert(id, dest.clone());
    let _ = g.registry.settle(id, "completed");
    drop(g);
    bump_revision();
    Ok(dest)
}

pub fn cancel_download(id: u64) -> bool {
    let (bus, guid, ok) = {
        let mut g = manager()
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let guid = g.meta.get(&id).map(|m| m.guid.clone());
        if let Some(meta) = g.meta.get_mut(&id) {
            let _ = std::fs::remove_file(&meta.staging_path);
            meta.awaiting_dangerous = false;
            meta.awaiting_save_as = false;
        }
        let ok = g.registry.cancel(HOST_DOWNLOAD_TAB_ID, id);
        let bus = g.host_bus.as_ref().and_then(Weak::upgrade);
        (bus, guid, ok)
    };
    if let (Some(bus), Some(guid)) = (bus, guid) {
        let _ = bus.send_command_async(None, "Browser.cancelDownload", json!({ "guid": guid }));
    }
    bump_revision();
    ok
}

pub fn open_download(id: u64) -> Result<(), String> {
    let (path, dangerous) = {
        let g = manager()
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let meta = g
            .meta
            .get(&id)
            .ok_or_else(|| "Download not found.".to_owned())?;
        let path = meta
            .final_path
            .clone()
            .ok_or_else(|| "Download is not complete yet.".to_owned())?;
        (path, meta.dangerous)
    };
    if dangerous {
        return Err(
            "Opening executable downloads directly is blocked for safety. Use Show in folder instead."
                .to_owned(),
        );
    }
    crate::file_actions::open_path_externally(&path)
}

pub fn show_download_in_folder(id: u64) -> Result<(), String> {
    let path = {
        let g = manager()
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.meta
            .get(&id)
            .and_then(|m| m.final_path.clone())
            .ok_or_else(|| "Download is not complete yet.".to_owned())?
    };
    crate::file_actions::reveal_path_in_folder(&path)
}

pub fn remove_download(id: u64) -> bool {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !g.registry.remove_finished(id) {
        return false;
    }
    if let Some(meta) = g.meta.remove(&id) {
        g.guid_to_id.remove(&meta.guid);
    }
    drop(g);
    bump_revision();
    true
}

pub fn clear_finished_downloads() -> usize {
    let mut g = manager()
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let removed = g.registry.clear_finished();
    for id in &removed {
        if let Some(meta) = g.meta.remove(id) {
            g.guid_to_id.remove(&meta.guid);
        }
    }
    let count = removed.len();
    drop(g);
    if count > 0 {
        bump_revision();
    }
    count
}

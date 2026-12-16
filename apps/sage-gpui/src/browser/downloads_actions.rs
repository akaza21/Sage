//! User-initiated download lifecycle actions (Cancel, Open, Show in folder, Remove, Clear)
//! and byte-size formatting shared with `downloads_ui.rs` (`BP-8`).

use std::sync::Weak;

use sage_browser::submit_download;
use serde_json::json;

use super::downloads::{HOST_DOWNLOAD_TAB_ID, bump_revision, lock_downloads};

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
            meta.awaiting_dangerous = false;
            meta.awaiting_save_as = false;
            meta.publishing = false;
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

pub fn open_download(id: u64) -> Result<(), String> {
    let (path, dangerous) = {
        let g = lock_downloads();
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
        let g = lock_downloads();
        g.meta
            .get(&id)
            .and_then(|m| m.final_path.clone())
            .ok_or_else(|| "Download is not complete yet.".to_owned())?
    };
    crate::file_actions::reveal_path_in_folder(&path)
}

pub fn remove_download(id: u64) -> bool {
    let mut g = lock_downloads();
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
    let mut g = lock_downloads();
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

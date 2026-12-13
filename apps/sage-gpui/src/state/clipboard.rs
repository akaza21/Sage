//! Pure clipboard paste classification for Composer (`Ctrl+V` / context-menu Paste).

use std::path::PathBuf;

use gpui::{ClipboardEntry, ClipboardItem, Image};

/// Classified payload extracted from a GPUI `ClipboardItem` during paste.
#[derive(Debug, Clone)]
pub enum ClipboardPastePayload {
    Text(String),
    Image(Image),
    Files(Vec<PathBuf>),
    Empty,
}

/// Classifies a clipboard payload so `Ctrl+V` text paste is never swallowed by secondary
/// bitmap previews while image-only clipboards (e.g. Windows Snipping Tool) attach cleanly.
pub fn classify_clipboard_paste(item: &ClipboardItem) -> ClipboardPastePayload {
    if let Some(text) = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::String(s) if !s.text().is_empty() => Some(s.text().to_owned()),
        _ => None,
    }) {
        return ClipboardPastePayload::Text(text);
    }
    if let Some(img) = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(img) => Some(img.clone()),
        _ => None,
    }) {
        return ClipboardPastePayload::Image(img);
    }
    if let Some(paths) = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(ep) if !ep.paths().is_empty() => Some(ep.paths().to_vec()),
        _ => None,
    }) {
        return ClipboardPastePayload::Files(paths);
    }
    ClipboardPastePayload::Empty
}

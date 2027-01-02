//! Path detection, shortcut matching, and strict link classification for Editor Markdown Preview.

use std::path::Path;

use gpui::Keystroke;
use sage_domain::resource::ResourceRef;

/// Keyboard shortcuts for Markdown Preview in Editor (never conflicts with `Ctrl+K` Quick Search).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkdownShortcut {
    /// `Ctrl+Shift+V` / `Cmd+Shift+V`: toggle in-place `Preview | Code`.
    TogglePreview,
    /// `Ctrl+Alt+V` / `Cmd+Alt+V`: open live Preview beside Code in the opposite Editor side.
    OpenPreviewBeside,
}

/// Safe classification of a link clicked inside Editor Markdown Preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownPreviewLink {
    ExternalWeb(String),
    ExternalMailto(String),
    Anchor(String),
    WorkspaceRelative(ResourceRef),
    Blocked,
}

/// Returns `true` for Markdown file paths (`.md`, `.markdown`, `.mdx`, case-insensitive).
pub fn is_markdown_path(relative_path: &str) -> bool {
    Path::new(relative_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md")
                || ext.eq_ignore_ascii_case("markdown")
                || ext.eq_ignore_ascii_case("mdx")
        })
}

/// Matches Editor Markdown Preview shortcuts (`Ctrl/Cmd+Shift+V` and `Ctrl/Cmd+Alt+V`).
/// Never intercepts `Ctrl/Cmd+K` or Windows AltGr+V characters (e.g. Polish `„`, Hungarian `@`).
pub fn match_markdown_shortcut(keystroke: &Keystroke) -> Option<MarkdownShortcut> {
    let mods = &keystroke.modifiers;
    let secondary = if cfg!(target_os = "macos") {
        mods.platform && !mods.control
    } else {
        mods.control && !mods.platform
    };
    if !secondary || !keystroke.key.eq_ignore_ascii_case("v") {
        return None;
    }
    match (mods.shift, mods.alt) {
        (true, false) => Some(MarkdownShortcut::TogglePreview),
        (false, true) => {
            let is_altgr_char = !cfg!(target_os = "macos")
                && keystroke
                    .key_char
                    .as_deref()
                    .is_some_and(|ch| !ch.is_empty() && !ch.eq_ignore_ascii_case("v"));
            (!is_altgr_char).then_some(MarkdownShortcut::OpenPreviewBeside)
        }
        _ => None,
    }
}

/// Classifies a Markdown link target while strictly blocking `file://`, UNC paths,
/// absolute/drive filesystem paths, script/data URIs, and `..` workspace root escapes.
pub fn classify_markdown_preview_link(
    raw_url: &str,
    active_file: &ResourceRef,
) -> MarkdownPreviewLink {
    let trimmed = raw_url.trim();
    let trimmed = trimmed
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(trimmed)
        .trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return MarkdownPreviewLink::Blocked;
    }
    if let Some(slug) = trimmed.strip_prefix('#') {
        return MarkdownPreviewLink::Anchor(slug.to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return MarkdownPreviewLink::ExternalWeb(trimmed.to_owned());
    }
    if lower.starts_with("mailto:") {
        return MarkdownPreviewLink::ExternalMailto(trimmed.to_owned());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || trimmed.contains('\\') {
        return MarkdownPreviewLink::Blocked;
    }
    let before_delim = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    if before_delim.contains(':') {
        return MarkdownPreviewLink::Blocked;
    }
    let path_only = trimmed.split(['?', '#']).next().unwrap_or("").trim();
    if path_only.is_empty() {
        return MarkdownPreviewLink::Blocked;
    }
    let mut parts: Vec<&str> = active_file
        .relative_path
        .rsplit_once('/')
        .map_or("", |(dir, _)| dir)
        .split('/')
        .filter(|seg| !seg.is_empty())
        .collect();
    for seg in path_only.split('/') {
        if seg.contains(':') {
            return MarkdownPreviewLink::Blocked;
        }
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return MarkdownPreviewLink::Blocked;
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return MarkdownPreviewLink::Blocked;
    }
    MarkdownPreviewLink::WorkspaceRelative(ResourceRef {
        root_id: active_file.root_id.clone(),
        relative_path: parts.join("/"),
    })
}

//! Safe Markdown link classification and click routing (`S-117`):
//! - Existing workspace files open in Editor mode as a File tab (at `:line` if given).
//! - Existing workspace directories open and expand inside the right-pane Files tree.
//! - `http://` / `https://` URLs open in the in-app browser Preview tab (`mailto:` opens externally).
//! - Scratch UUID paths (`chat-workspaces/<uuid>`), non-existent paths, UNC paths, and dead
//!   anchors return `MarkdownLinkTarget::Dead` so `TextView::link` renders them as plain text.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use gpui::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::text::TableData;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex};
use sage_domain::resource::ResourceRef;

use crate::state::WorkbenchState;

const MAX_LINK_CACHE_ENTRIES: usize = 512;
const MAX_MAILTO_BYTES: usize = 2048;

fn is_valid_mailto_url(raw: &str) -> bool {
    raw.len() <= MAX_MAILTO_BYTES
        && !raw.chars().any(char::is_control)
        && !raw
            .as_bytes()
            .windows(3)
            .any(|w| w[0] == b'%' && w[1] == b'0' && matches!(w[2], b'a' | b'A' | b'd' | b'D'))
        && raw
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mailto:"))
        && !raw[7..].trim().is_empty()
        && url::Url::parse(raw).is_ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownLinkTarget {
    WebUrl(String),
    WorkspaceFile {
        root_id: String,
        rel_path: String,
        line: Option<usize>,
    },
    WorkspaceDir {
        root_id: String,
        rel_path: String,
    },
    Dead,
}

#[derive(Default)]
struct MarkdownLinkCache {
    project_key: Option<String>,
    entries: HashMap<String, MarkdownLinkTarget>,
}

fn link_cache() -> &'static Mutex<MarkdownLinkCache> {
    static CACHE: OnceLock<Mutex<MarkdownLinkCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(MarkdownLinkCache::default()))
}

/// Classifies a Markdown link URL against the active project roots without allowing
/// traversal outside workspace roots, UNC paths, scratch UUIDs, or non-existent targets.
pub fn classify_markdown_link(
    raw_url: &str,
    roots: &[(String, PathBuf)],
    active_is_private: bool,
) -> MarkdownLinkTarget {
    if raw_url.chars().any(char::is_control) {
        return MarkdownLinkTarget::Dead;
    }
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return MarkdownLinkTarget::Dead;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return match crate::browser::validate_and_normalize_url(trimmed) {
            Ok(parsed) => MarkdownLinkTarget::WebUrl(parsed.to_string()),
            Err(_) => MarkdownLinkTarget::Dead,
        };
    }
    if lower.starts_with("mailto:") {
        return if is_valid_mailto_url(trimmed) {
            MarkdownLinkTarget::WebUrl(trimmed.to_owned())
        } else {
            MarkdownLinkTarget::Dead
        };
    }
    if lower.starts_with("javascript:") || lower.starts_with("data:") {
        return MarkdownLinkTarget::Dead;
    }
    if active_is_private || roots.is_empty() {
        return MarkdownLinkTarget::Dead;
    }
    if trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || lower.contains("chat-workspaces")
        || uuid::Uuid::parse_str(trimmed.trim_matches('/')).is_ok()
    {
        return MarkdownLinkTarget::Dead;
    }

    let stripped = strip_file_scheme(trimmed);
    let decoded = stripped.replace("%20", " ");
    let (path_part, line) = split_path_and_line(&decoded);
    let path_part = path_part.trim();
    if path_part.is_empty() || path_part.starts_with(r"\\") || path_part.starts_with("//") {
        return MarkdownLinkTarget::Dead;
    }

    for (root_id, root_path) in roots {
        if let Some(target) = match_against_root(path_part, line, root_id, root_path) {
            return target;
        }
    }
    MarkdownLinkTarget::Dead
}

fn strip_file_scheme(raw: &str) -> &str {
    let rest = if let Some(r) = raw
        .strip_prefix("file:///")
        .or_else(|| raw.strip_prefix("FILE:///"))
    {
        if r.as_bytes().get(1) == Some(&b':') {
            r
        } else {
            &raw[7..]
        }
    } else if let Some(r) = raw
        .strip_prefix("file://")
        .or_else(|| raw.strip_prefix("FILE://"))
    {
        r
    } else {
        raw
    };
    rest.split('#').next().unwrap_or(rest)
}

fn split_path_and_line(raw: &str) -> (&str, Option<usize>) {
    let bytes = raw.as_bytes();
    let mut end = raw.len();
    let mut nums: Vec<usize> = Vec::new();
    for _ in 0..2 {
        let Some(colon) = raw[..end].rfind(':') else {
            break;
        };
        if colon == 1 && bytes[0].is_ascii_alphabetic() {
            break;
        }
        let suffix = &raw[colon + 1..end];
        if !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = suffix.parse::<usize>()
        {
            nums.push(n);
            end = colon;
            continue;
        }
        break;
    }
    let line = match nums.as_slice() {
        [l] if *l > 0 => Some(*l),
        [_col, l] if *l > 0 => Some(*l),
        _ => None,
    };
    (&raw[..end], line)
}

fn match_against_root(
    path_part: &str,
    line: Option<usize>,
    root_id: &str,
    root_path: &Path,
) -> Option<MarkdownLinkTarget> {
    let normalized = path_part.replace('\\', "/");
    let candidate = Path::new(&normalized);
    let abs = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        let mut out = root_path.to_path_buf();
        for comp in Path::new(&normalized).components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(seg) => out.push(seg),
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            }
        }
        out
    };
    let meta = std::fs::metadata(&abs).ok()?;
    let canon_root = std::fs::canonicalize(root_path).unwrap_or_else(|_| root_path.to_path_buf());
    let canon_abs = std::fs::canonicalize(&abs).unwrap_or(abs);
    let rel = canon_abs.strip_prefix(&canon_root).ok()?;
    let rel_str = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if meta.is_file() && !rel_str.is_empty() {
        Some(MarkdownLinkTarget::WorkspaceFile {
            root_id: root_id.to_owned(),
            rel_path: rel_str,
            line,
        })
    } else if meta.is_dir() {
        Some(MarkdownLinkTarget::WorkspaceDir {
            root_id: root_id.to_owned(),
            rel_path: rel_str,
        })
    } else {
        None
    }
}

/// Resolves a Markdown link with a bounded per-project cache so `TextView::link` avoids
/// repeated filesystem metadata calls across frames.
pub(super) fn resolve_cached_link(
    raw_url: &str,
    state: &Entity<WorkbenchState>,
    cx: &App,
) -> MarkdownLinkTarget {
    let (project_key, active_is_private, roots) = {
        let s = state.read(cx);
        let is_priv = s.is_active_project_private() || s.active_project.is_none();
        let pid = (!is_priv)
            .then(|| s.active_project.as_ref().map(|p| p.id.clone()))
            .flatten();
        let roots = if is_priv {
            Vec::new()
        } else {
            s.active_project
                .as_ref()
                .map(|p| {
                    p.roots
                        .iter()
                        .filter_map(|r| {
                            let path = s.runtime.project_root_path(&p.id, &r.id)?;
                            Some((r.id.clone(), path))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        (pid, is_priv, roots)
    };

    {
        let cache = link_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.project_key == project_key
            && let Some(hit) = cache.entries.get(raw_url)
        {
            return hit.clone();
        }
    }
    let target = classify_markdown_link(raw_url, &roots, active_is_private);
    let mut cache = link_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.project_key != project_key {
        cache.project_key = project_key;
        cache.entries.clear();
    }
    if cache.entries.len() >= MAX_LINK_CACHE_ENTRIES {
        cache.entries.clear();
    }
    cache.entries.insert(raw_url.to_owned(), target.clone());
    target
}

/// Executes a click on a resolved Markdown link inside Sage.
pub fn handle_markdown_link_click(raw_url: &str, state: &Entity<WorkbenchState>, cx: &mut App) {
    match resolve_cached_link(raw_url, state, cx) {
        MarkdownLinkTarget::WebUrl(url) => {
            if url.to_ascii_lowercase().starts_with("mailto:") {
                if is_valid_mailto_url(&url) {
                    cx.open_url(&url);
                }
            } else {
                state.update(cx, |s, cx| s.open_or_focus_browser_url(url, cx));
            }
        }
        MarkdownLinkTarget::WorkspaceFile {
            root_id,
            rel_path,
            line,
        } => {
            state.update(cx, |s, cx| {
                s.open_file_in_editor_at_line(
                    ResourceRef {
                        root_id,
                        relative_path: rel_path,
                    },
                    line,
                    cx,
                );
            });
        }
        MarkdownLinkTarget::WorkspaceDir { root_id, rel_path } => {
            state.update(cx, |s, cx| {
                s.open_folder_in_right_pane(root_id, rel_path, cx);
            });
        }
        MarkdownLinkTarget::Dead => {}
    }
}

/// Estimates whether a GFM table is wide enough to overflow typical chat/artifact columns
/// and require horizontal scrolling (`S-123`).
pub fn table_needs_horizontal_scroll(table: &TableData) -> bool {
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols >= 4 {
        return true;
    }
    if cols == 0 {
        return false;
    }
    let mut col_max_chars = vec![0usize; cols];
    for (idx, h) in table.headers.iter().enumerate() {
        col_max_chars[idx] = col_max_chars[idx].max(h.chars().count());
    }
    for row in &table.rows {
        for (idx, cell) in row.iter().enumerate().take(cols) {
            col_max_chars[idx] = col_max_chars[idx].max(cell.chars().count());
        }
    }
    let est_px: f32 = col_max_chars
        .iter()
        .map(|&chars| {
            let content = (chars as f32 * 7.6 + 24.0).max(80.0);
            (content / 2.0).clamp(160.0, 420.0).min(content)
        })
        .sum();
    est_px > 480.0
}

pub(super) fn render_table_scroll_footer(table: &TableData, cx: &App) -> AnyElement {
    if !table_needs_horizontal_scroll(table) {
        return div().into_any_element();
    }
    let theme = cx.theme();
    let border = theme.ring;
    let hover_bg = theme.secondary_hover;
    let fg = theme.muted_foreground;
    let fg_hover = theme.foreground;
    let md = table.markdown.clone();
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(6.0))
        .py(px(2.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(64.0))
                        .h(px(4.0))
                        .rounded_full()
                        .bg(border.opacity(0.45))
                        .overflow_hidden()
                        .child(
                            div()
                                .w(px(28.0))
                                .h_full()
                                .rounded_full()
                                .bg(fg.opacity(0.65)),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(fg)
                        .child("Scroll sideways for more columns →"),
                ),
        )
        .child(
            h_flex()
                .id("copy-md-table")
                .h(px(20.0))
                .px(px(5.0))
                .gap(px(3.0))
                .rounded(px(4.0))
                .items_center()
                .cursor_pointer()
                .text_size(px(10.0))
                .text_color(fg)
                .hover(move |s| s.bg(hover_bg).text_color(fg_hover))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(md.clone()));
                })
                .child(Icon::new(IconName::Copy).size(px(10.5)))
                .child("Copy"),
        )
        .into_any_element()
}

//! Safe Markdown link classification and async host-scoped click routing (`S-117`, `M2b`).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use gpui::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::text::TableData;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::WorkspacePathClass;

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

const MAX_LINK_CACHE_ENTRIES: usize = 512;
const MAX_MAILTO_BYTES: usize = 2048;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PureLinkClassification {
    WebUrl(String),
    CandidatePath { path: String, line: Option<usize> },
    Dead,
}

#[derive(Default)]
struct MarkdownLinkCache {
    scope_key: Option<(HostId, String)>,
    entries: HashMap<String, MarkdownLinkTarget>,
    pending: HashSet<String>,
}

fn cache_for(scope: &(HostId, String)) -> MutexGuard<'static, MarkdownLinkCache> {
    static CACHE: OnceLock<Mutex<MarkdownLinkCache>> = OnceLock::new();
    let mut g = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if g.scope_key.as_ref() != Some(scope) {
        g.scope_key = Some(scope.clone());
        g.entries.clear();
        g.pending.clear();
    }
    g
}

/// Pure, zero-FS classification of a Markdown link into `WebUrl`, `CandidatePath`, or `Dead`.
pub fn classify_pure_markdown_link(
    raw_url: &str,
    active_is_private: bool,
) -> PureLinkClassification {
    let trimmed = raw_url.trim();
    if raw_url.chars().any(char::is_control) || trimmed.is_empty() || trimmed.starts_with('#') {
        return PureLinkClassification::Dead;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return crate::browser::validate_and_normalize_url(trimmed)
            .map_or(PureLinkClassification::Dead, |u| {
                PureLinkClassification::WebUrl(u.into())
            });
    }
    if lower.starts_with("mailto:") {
        let valid = trimmed.len() <= MAX_MAILTO_BYTES
            && !lower.contains("%0a")
            && !lower.contains("%0d")
            && !trimmed[7..].trim().is_empty()
            && url::Url::parse(trimmed).is_ok();
        return if valid {
            PureLinkClassification::WebUrl(trimmed.into())
        } else {
            PureLinkClassification::Dead
        };
    }
    if active_is_private
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || lower.contains("chat-workspaces")
        || uuid::Uuid::parse_str(trimmed.trim_matches('/')).is_ok()
    {
        return PureLinkClassification::Dead;
    }
    let rest = if lower.starts_with("file://") {
        let r = &trimmed[7..];
        r.strip_prefix('/')
            .filter(|x| x.as_bytes().get(1) == Some(&b':'))
            .unwrap_or(r)
    } else {
        trimmed
    };
    let decoded = rest.split('#').next().unwrap_or(rest).replace("%20", " ");
    let (path_part, line) = split_path_and_line(&decoded);
    let p = path_part.trim();
    if p.is_empty() || p.starts_with(r"\\") || p.starts_with("//") || p.contains('\0') {
        return PureLinkClassification::Dead;
    }
    let normalized = p.replace('\\', "/");
    if normalized.split('/').any(|s| s == "..") {
        return PureLinkClassification::Dead;
    }
    PureLinkClassification::CandidatePath {
        path: normalized,
        line,
    }
}

/// Sync helper preserved for `S-117` contract tests; UI code uses async `resolve_cached_link`.
pub fn classify_markdown_link(
    raw_url: &str,
    roots: &[(String, PathBuf)],
    active_is_private: bool,
) -> MarkdownLinkTarget {
    match classify_pure_markdown_link(raw_url, active_is_private) {
        PureLinkClassification::WebUrl(u) => MarkdownLinkTarget::WebUrl(u),
        PureLinkClassification::Dead => MarkdownLinkTarget::Dead,
        PureLinkClassification::CandidatePath { path, line } => roots
            .iter()
            .find_map(|(id, r)| match_against_root(&path, line, id, r))
            .unwrap_or(MarkdownLinkTarget::Dead),
    }
}

fn split_path_and_line(raw: &str) -> (&str, Option<usize>) {
    let (mut cur, mut nums) = (raw, [0usize; 2]);
    let mut count = 0;
    while count < 2
        && let Some((head, tail)) = cur.rsplit_once(':')
        && !(head.len() == 1 && head.as_bytes()[0].is_ascii_alphabetic())
        && !tail.is_empty()
        && tail.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = tail.parse::<usize>()
    {
        nums[count] = n;
        count += 1;
        cur = head;
    }
    (
        cur,
        count.checked_sub(1).map(|i| nums[i]).filter(|&n| n > 0),
    )
}

fn target_for(
    is_file: bool,
    root_id: String,
    rel: String,
    line: Option<usize>,
) -> MarkdownLinkTarget {
    if is_file && !rel.is_empty() {
        MarkdownLinkTarget::WorkspaceFile {
            root_id,
            rel_path: rel,
            line,
        }
    } else if !is_file {
        MarkdownLinkTarget::WorkspaceDir {
            root_id,
            rel_path: rel,
        }
    } else {
        MarkdownLinkTarget::Dead
    }
}

fn match_against_root(
    normalized: &str,
    line: Option<usize>,
    root_id: &str,
    root: &Path,
) -> Option<MarkdownLinkTarget> {
    let cand = Path::new(normalized);
    let abs = if cand.is_absolute() {
        cand.to_path_buf()
    } else {
        let mut a = root.to_path_buf();
        for c in cand.components() {
            match c {
                Component::CurDir => {}
                Component::Normal(s) => a.push(s),
                _ => return None,
            }
        }
        a
    };
    let meta = std::fs::metadata(&abs).ok()?;
    let cr = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let rel = std::fs::canonicalize(&abs)
        .unwrap_or(abs)
        .strip_prefix(&cr)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    (meta.is_file() || meta.is_dir()).then(|| target_for(meta.is_file(), root_id.into(), rel, line))
}

struct Cand(
    BackendRuntime,
    (HostId, String),
    String,
    String,
    String,
    Option<usize>,
);

fn lookup_link(
    raw_url: &str,
    mark_pending: bool,
    state: &Entity<WorkbenchState>,
    cx: &App,
) -> Result<MarkdownLinkTarget, Option<Box<Cand>>> {
    let s = state.read(cx);
    let priv_ = s.is_active_project_private() || s.active_project.is_none();
    match classify_pure_markdown_link(raw_url, priv_) {
        PureLinkClassification::WebUrl(u) => Ok(MarkdownLinkTarget::WebUrl(u)),
        PureLinkClassification::Dead => Ok(MarkdownLinkTarget::Dead),
        PureLinkClassification::CandidatePath { path, line } => {
            let Some((proj_id, root_id)) = s
                .active_project
                .as_ref()
                .and_then(|p| p.roots.first().map(|r| (p.id.clone(), r.id.clone())))
            else {
                return Ok(MarkdownLinkTarget::Dead);
            };
            let scope = (s.active_host_id(), proj_id);
            let mut cache = cache_for(&scope);
            if let Some(hit) = cache.entries.get(raw_url) {
                return Ok(hit.clone());
            }
            if mark_pending && !cache.pending.insert(raw_url.to_owned()) {
                return Err(None);
            }
            Err(Some(Box::new(Cand(
                s.runtime.clone(),
                scope,
                root_id,
                raw_url.to_owned(),
                path,
                line,
            ))))
        }
    }
}

async fn classify_and_cache(c: Box<Cand>) -> MarkdownLinkTarget {
    let cls =
        c.0.classify_workspace_paths_for_host(c.1.0, &c.1.1, vec![c.4.clone()])
            .await
            .ok()
            .and_then(|mut v| v.pop())
            .map(|(_, k)| k);
    let target = match cls {
        Some(WorkspacePathClass::File) => target_for(true, c.2, c.4, c.5),
        Some(WorkspacePathClass::Directory) => target_for(false, c.2, c.4, None),
        _ => MarkdownLinkTarget::Dead,
    };
    let mut cache = cache_for(&c.1);
    if cache.entries.len() >= MAX_LINK_CACHE_ENTRIES {
        cache.entries.clear();
    }
    cache.pending.remove(&c.3);
    cache.entries.insert(c.3, target.clone());
    target
}

/// Resolves a Markdown link via bounded `(HostId, project_id)` cache without UI-thread FS I/O.
pub(super) fn resolve_cached_link(
    raw_url: &str,
    state: &Entity<WorkbenchState>,
    cx: &App,
) -> MarkdownLinkTarget {
    let args = match lookup_link(raw_url, true, state, cx) {
        Ok(t) => return t,
        Err(Some(a)) => a,
        Err(None) => return MarkdownLinkTarget::Dead,
    };
    let (async_cx, weak) = (cx.to_async(), state.downgrade());
    cx.foreground_executor()
        .spawn(async move {
            let _ = classify_and_cache(args).await;
            async_cx.update(|cx| {
                if let Some(ent) = weak.upgrade() {
                    ent.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    MarkdownLinkTarget::Dead
}

fn dispatch_link_target(target: MarkdownLinkTarget, state: &Entity<WorkbenchState>, cx: &mut App) {
    match target {
        MarkdownLinkTarget::WebUrl(u) if u.to_ascii_lowercase().starts_with("mailto:") => {
            cx.open_url(&u);
        }
        MarkdownLinkTarget::Dead => {}
        other => state.update(cx, |s, cx| match other {
            MarkdownLinkTarget::WebUrl(u) => {
                s.open_or_focus_browser_url(u, cx);
            }
            MarkdownLinkTarget::WorkspaceFile {
                root_id,
                rel_path,
                line,
            } => s.open_file_in_editor_at_line(
                ResourceRef {
                    root_id,
                    relative_path: rel_path,
                },
                line,
                cx,
            ),
            MarkdownLinkTarget::WorkspaceDir { root_id, rel_path } => {
                s.open_folder_in_right_pane(root_id, rel_path, cx)
            }
            _ => {}
        }),
    }
}

pub fn handle_markdown_link_click(raw_url: &str, state: &Entity<WorkbenchState>, cx: &mut App) {
    match lookup_link(raw_url, false, state, cx) {
        Ok(target) => dispatch_link_target(target, state, cx),
        Err(Some(args)) => {
            let st = state.clone();
            cx.spawn(async move |cx| {
                let target = classify_and_cache(args).await;
                cx.update(|cx| dispatch_link_target(target, &st, cx));
            })
            .detach();
        }
        Err(None) => {}
    }
}

pub fn table_needs_horizontal_scroll(table: &TableData) -> bool {
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 || cols >= 4 {
        return cols >= 4;
    }
    let mut col_max: Vec<usize> = (0..cols)
        .map(|i| table.headers.get(i).map_or(0, |h| h.chars().count()))
        .collect();
    for row in &table.rows {
        for (i, cell) in row.iter().enumerate().take(cols) {
            col_max[i] = col_max[i].max(cell.chars().count());
        }
    }
    col_max
        .into_iter()
        .map(|c| {
            ((c as f32 * 7.6 + 24.0).max(80.0) / 2.0)
                .clamp(160.0, 420.0)
                .min((c as f32 * 7.6 + 24.0).max(80.0))
        })
        .sum::<f32>()
        > 480.0
}

pub(super) fn render_table_scroll_footer(table: &TableData, cx: &App) -> AnyElement {
    if !table_needs_horizontal_scroll(table) {
        return div().into_any_element();
    }
    let (t, md) = (cx.theme(), table.markdown.clone());
    let (hover_bg, fg, fg_hover) = (t.secondary_hover, t.muted_foreground, t.foreground);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .px(px(6.0))
        .py(px(2.0))
        .text_color(fg)
        .child(
            div()
                .text_size(px(10.5))
                .child("Scroll sideways for more columns →"),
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
                .hover(move |s| s.bg(hover_bg).text_color(fg_hover))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(md.clone()))
                })
                .child(Icon::new(IconName::Copy).size(px(10.5)))
                .child("Copy"),
        )
        .into_any_element()
}

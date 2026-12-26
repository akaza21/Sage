//! Terminal hyperlink detection (`T7`), host-aware OSC 7 `RemotePath` parsing,
//! and async `HostId`-scoped workspace file target activation (`M2b`).

#[path = "links_osc7.rs"]
mod osc7;

use std::path::Path;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Point as GridPoint};
use alacritty_terminal::term::cell::Flags as CellFlags;
use sage_host_protocol::id::{RemoteOsKind, RemotePath};
use sage_host_protocol::rpc::WorkspacePathClass;

pub use self::osc7::{RemoteOsc7Scanner, parse_osc7_remote_path};
use super::events::TerminalEventListener;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalLinkTarget {
    Url(String),
    FilePath {
        path: String,
        line: Option<usize>,
        col: Option<usize>,
    },
}

/// Inspects the terminal cell at `point` for an OSC 8 hyperlink, inline HTTP(S) URL, or
/// safe relative `path:line:col` reference.
pub fn detect_link_at_cell(
    term: &Term<TerminalEventListener>,
    point: GridPoint,
) -> Option<TerminalLinkTarget> {
    let grid = term.grid();
    let topmost = grid.topmost_line();
    let bottommost = grid.bottommost_line();
    if point.line < topmost || point.line > bottommost || point.column.0 >= grid.columns() {
        return None;
    }

    let cell = &grid[point.line][point.column];
    if let Some(hl) = cell.hyperlink() {
        let uri = hl.uri().trim();
        if is_safe_http_url(uri) {
            return Some(TerminalLinkTarget::Url(uri.to_owned()));
        }
    }

    let cols = grid.columns();
    let row = &grid[point.line];
    let mut row_chars: Vec<(usize, char)> = Vec::with_capacity(cols);
    for col in 0..cols {
        let c = &row[Column(col)];
        if c.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            continue;
        }
        row_chars.push((col, if c.c == '\0' { ' ' } else { c.c }));
    }

    let target_idx = row_chars.iter().position(|&(c, _)| c == point.column.0)?;
    if row_chars[target_idx].1.is_whitespace() {
        return None;
    }

    let mut start = target_idx;
    while start > 0 && !row_chars[start - 1].1.is_whitespace() {
        start -= 1;
    }
    let mut end = target_idx + 1;
    while end < row_chars.len() && !row_chars[end].1.is_whitespace() {
        end += 1;
    }

    let raw: String = row_chars[start..end].iter().map(|&(_, ch)| ch).collect();
    classify_link_token(&raw)
}

/// Classifies a single whitespace-delimited terminal token as an HTTP(S) URL or safe file path.
pub fn classify_link_token(raw: &str) -> Option<TerminalLinkTarget> {
    let trimmed = raw
        .trim_start_matches(['"', '\'', '(', '[', '<', '`'])
        .trim_end_matches(['"', '\'', ')', ']', '>', '`', ',', ';']);
    if trimmed.is_empty() {
        return None;
    }

    if is_safe_http_url(trimmed) {
        let clean = trimmed.trim_end_matches('.');
        return Some(TerminalLinkTarget::Url(clean.to_owned()));
    }

    parse_workspace_path_token(trimmed)
}

fn is_safe_http_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && url::Url::parse(raw).is_ok()
}

fn parse_workspace_path_token(raw: &str) -> Option<TerminalLinkTarget> {
    let clean = raw.trim_end_matches(':');
    if clean.starts_with(r"\\") || clean.starts_with("//") {
        return None;
    }

    let mut path_part = clean;
    let mut line: Option<usize> = None;
    let mut col: Option<usize> = None;

    if let Some((prefix, last)) = path_part.rsplit_once(':')
        && let Ok(n1) = last.parse::<usize>()
        && n1 > 0
    {
        if let Some((p2, mid)) = prefix.rsplit_once(':')
            && let Ok(n2) = mid.parse::<usize>()
            && n2 > 0
        {
            path_part = p2;
            line = Some(n2);
            col = Some(n1);
        } else {
            path_part = prefix;
            line = Some(n1);
        }
    }

    let normalized = path_part.replace('\\', "/");
    let stripped = normalized.strip_prefix("./").unwrap_or(&normalized);
    if stripped.is_empty()
        || stripped.starts_with('/')
        || stripped.split('/').any(|seg| seg == "..")
        || stripped.as_bytes().get(1) == Some(&b':')
    {
        return None;
    }

    let has_path_shape = stripped.contains('/')
        || (stripped.contains('.') && line.is_some())
        || looks_like_source_file(stripped);
    if !has_path_shape {
        return None;
    }

    Some(TerminalLinkTarget::FilePath {
        path: stripped.to_owned(),
        line,
        col,
    })
}

fn looks_like_source_file(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "py"
            | "go"
            | "md"
            | "toml"
            | "json"
            | "yaml"
            | "yml"
            | "html"
            | "css"
            | "sh"
            | "ps1"
            | "sql"
    )
}

/// Resolves a relative link path against `shell_cwd` first (when inside `root_path`), falling
/// back to `root_path` directly (`A6`). Rejects any escape outside `root_path`.
pub fn resolve_relative_path_with_cwd(
    root_path: &Path,
    shell_cwd: Option<&Path>,
    relative: &str,
) -> Vec<String> {
    let root_rp = RemotePath::new(root_path.to_string_lossy().into_owned()).ok();
    let cwd_rp = shell_cwd.and_then(|p| RemotePath::new(p.to_string_lossy().into_owned()).ok());
    let os = if root_path.to_string_lossy().contains('\\')
        || root_path.to_string_lossy().as_bytes().get(1) == Some(&b':')
    {
        RemoteOsKind::Windows
    } else {
        RemoteOsKind::Linux
    };
    resolve_remote_relative_path_with_cwd(root_rp.as_ref(), cwd_rp.as_ref(), os, relative)
}

/// Pure `RemotePath` version of relative link candidate expansion (`A6`, `M2b`).
pub fn resolve_remote_relative_path_with_cwd(
    root_path: Option<&RemotePath>,
    shell_cwd: Option<&RemotePath>,
    os: RemoteOsKind,
    relative: &str,
) -> Vec<String> {
    let norm_rel = relative.replace('\\', "/");
    let clean_rel = norm_rel.strip_prefix("./").unwrap_or(&norm_rel);
    if clean_rel.is_empty() || clean_rel.split('/').any(|seg| seg == "..") {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    if let (Some(root), Some(cwd)) = (root_path, shell_cwd) {
        let norm = |s: &str| {
            let slash = s.replace('\\', "/");
            let trimmed = slash.trim_end_matches('/');
            if os == RemoteOsKind::Windows {
                trimmed.to_ascii_lowercase()
            } else {
                trimmed.to_owned()
            }
        };
        let r_norm = norm(root.as_str());
        let c_slash = cwd.as_str().replace('\\', "/");
        let c_norm = norm(&c_slash);
        if let Some(sub) = c_norm
            .strip_prefix(&r_norm)
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        {
            let rel_prefix = c_slash
                .get(root.as_str().trim_end_matches(['/', '\\']).len()..)
                .unwrap_or(sub)
                .trim_matches('/');
            let combined = if rel_prefix.is_empty() {
                clean_rel.to_owned()
            } else {
                format!("{rel_prefix}/{clean_rel}")
            };
            if !combined.is_empty() && !combined.split('/').any(|seg| seg == "..") {
                candidates.push(combined);
            }
        }
    }
    if !candidates.iter().any(|c| c == clean_rel) {
        candidates.push(clean_rel.to_owned());
    }
    candidates
}

/// Opens a detected terminal link: URLs open in the in-app browser Preview tab, and workspace
/// file paths resolve asynchronously via `BackendRuntime::classify_workspace_paths_for_host`.
pub(super) fn activate_terminal_link(
    state: &gpui::Entity<crate::state::WorkbenchState>,
    target: TerminalLinkTarget,
    shell_cwd: Option<&RemotePath>,
    cx: &mut gpui::App,
) {
    match target {
        TerminalLinkTarget::Url(url) => {
            state.update(cx, |s, cx| s.open_or_focus_browser_url(url, cx));
        }
        TerminalLinkTarget::FilePath { path, line, .. } => {
            let (host_id, host_os, proj_id, local_roots, runtime) = {
                let s = state.read(cx);
                let Some(proj) = s.active_project.as_ref() else {
                    return;
                };
                let host_id = s.active_host_id();
                let local_roots: Vec<RemotePath> = if host_id.is_local() {
                    proj.roots
                        .iter()
                        .filter_map(|r| {
                            s.runtime.project_root_path(&proj.id, &r.id).and_then(|p| {
                                RemotePath::new(p.to_string_lossy().into_owned()).ok()
                            })
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                (
                    host_id,
                    s.active_host_os(),
                    proj.id.clone(),
                    local_roots,
                    s.runtime.clone(),
                )
            };
            let cwd_owned = shell_cwd.cloned();
            let st = state.clone();
            cx.spawn(async move |cx| {
                let root_paths: Vec<RemotePath> = if host_id.is_remote() {
                    runtime
                        .fetch_project_root_paths_for_host(host_id, &proj_id)
                        .await
                        .map(|v| v.into_iter().map(|(_, p)| p).collect())
                        .unwrap_or_default()
                } else {
                    local_roots
                };
                let mut raw_paths: Vec<String> = Vec::new();
                if root_paths.is_empty() {
                    raw_paths = resolve_remote_relative_path_with_cwd(
                        None,
                        cwd_owned.as_ref(),
                        host_os,
                        &path,
                    );
                } else {
                    for root_rp in &root_paths {
                        for cand in resolve_remote_relative_path_with_cwd(
                            Some(root_rp),
                            cwd_owned.as_ref(),
                            host_os,
                            &path,
                        ) {
                            if !raw_paths.contains(&cand) {
                                raw_paths.push(cand);
                            }
                        }
                    }
                }
                if raw_paths.is_empty() {
                    return;
                }
                let query = raw_paths.clone();
                let classified = cx
                    .background_executor()
                    .spawn(async move {
                        runtime
                            .classify_workspace_paths_for_host(host_id, &proj_id, query)
                            .await
                    })
                    .await;
                let Ok(classified) = classified else {
                    return;
                };
                let matched = raw_paths.iter().find_map(|cand| {
                    classified.iter().find_map(|entry| {
                        (entry.raw == *cand && entry.class == WorkspacePathClass::File)
                            .then(|| entry.resource.clone())
                            .flatten()
                    })
                });
                if let Some(resource) = matched {
                    cx.update(|cx| {
                        st.update(cx, |s, cx| {
                            s.open_file_in_editor_at_line(resource, line, cx);
                        });
                    });
                }
            })
            .detach();
        }
    }
}

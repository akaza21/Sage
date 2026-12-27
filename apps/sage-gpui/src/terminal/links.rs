#[path = "links_osc7.rs"]
mod osc7;

use std::path::Path;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::Point as GridPoint;
use gpui::{App, Entity};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{RemoteOsKind, RemotePath};
use sage_host_protocol::rpc::WorkspacePathClass;

pub use self::osc7::{RemoteOsc7Scanner, parse_osc7_remote_path, parse_osc7_remote_path_for_host};
use super::cells::line_text;
use super::events::TerminalEventListener;
use crate::state::WorkbenchState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalLinkTarget {
    Url(String),
    FilePath {
        path: String,
        line: Option<usize>,
        col: Option<usize>,
    },
}

pub fn detect_link_at_cell(
    term: &Term<TerminalEventListener>,
    point: GridPoint,
) -> Option<TerminalLinkTarget> {
    let grid = term.grid();
    let lines = grid.topmost_line()..=grid.bottommost_line();
    if !lines.contains(&point.line) || point.column.0 >= grid.columns() {
        return None;
    }
    if let Some(link) = grid[point.line][point.column].hyperlink()
        && is_safe_http_url(link.uri().trim())
    {
        return Some(TerminalLinkTarget::Url(link.uri().trim().to_owned()));
    }
    let chars: Vec<_> = line_text(term, point.line).collect();
    let mut words = chars.split(|(_, ch)| ch.is_whitespace());
    let word = words.find(|word| word.iter().any(|(col, _)| *col == point.column.0))?;
    classify_link_token(&word.iter().map(|(_, ch)| ch).collect::<String>())
}

pub fn classify_link_token(raw: &str) -> Option<TerminalLinkTarget> {
    let token = raw
        .trim_start_matches(['"', '\'', '(', '[', '<', '`'])
        .trim_end_matches(['"', '\'', ')', ']', '>', '`', ',', ';']);
    if is_safe_http_url(token) {
        let url = token.trim_end_matches('.').to_owned();
        return Some(TerminalLinkTarget::Url(url));
    }
    file_target(token.trim_end_matches(':'))
}

fn is_safe_http_url(raw: &str) -> bool {
    let starts_with = |scheme: &str| {
        let start = raw.get(..scheme.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    (starts_with("http://") || starts_with("https://")) && url::Url::parse(raw).is_ok()
}

fn split_number(text: &str) -> Option<(&str, usize)> {
    let (rest, number) = text.rsplit_once(':')?;
    let number = number.parse().ok().filter(|number| *number > 0)?;
    Some((rest, number))
}

fn file_target(token: &str) -> Option<TerminalLinkTarget> {
    if token.starts_with(r"\\") || token.starts_with("//") {
        return None;
    }
    let (path, line, col) = match split_number(token) {
        Some((rest, last)) => match split_number(rest) {
            Some((path, line)) => (path, Some(line), Some(last)),
            None => (rest, Some(last), None),
        },
        None => (token, None, None),
    };
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    let is_inside = !path.is_empty()
        && !path.starts_with('/')
        && !path.split('/').any(|part| part == "..")
        && path.as_bytes().get(1) != Some(&b':');
    let is_file = path.contains('/')
        || (path.contains('.') && line.is_some())
        || looks_like_source_file(path);
    (is_inside && is_file).then(|| TerminalLinkTarget::FilePath {
        path: path.to_owned(),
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

pub(super) fn activate_terminal_link(
    state: &Entity<WorkbenchState>,
    target: TerminalLinkTarget,
    shell_cwd: Option<&RemotePath>,
    cx: &mut App,
) {
    match target {
        TerminalLinkTarget::Url(url) => {
            state.update(cx, |state, cx| {
                state.open_or_focus_browser_url(url, cx);
            });
        }
        TerminalLinkTarget::FilePath { path, line, .. } => {
            let host_id = state.read(cx).active_host_id();
            if host_id.is_local() {
                state.update(cx, |state, cx| {
                    let cwd = shell_cwd.map(|cwd| Path::new(cwd.as_str()));
                    if let Some(file) = existing_file(state, cwd, &path) {
                        state.open_file_in_editor_at_line(file, line, cx);
                    }
                });
                return;
            }
            let (host_os, proj_id, runtime) = {
                let s = state.read(cx);
                let Some(proj) = s.active_project.as_ref() else {
                    return;
                };
                (s.active_host_os(), proj.id.clone(), s.runtime.clone())
            };
            let cwd_owned = shell_cwd.cloned();
            let st = state.clone();
            cx.spawn(async move |cx| {
                let root_paths: Vec<RemotePath> = runtime
                    .fetch_project_root_paths_for_host(host_id, &proj_id)
                    .await
                    .map(|v| v.into_iter().map(|(_, p)| p).collect())
                    .unwrap_or_default();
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

fn existing_file(
    state: &WorkbenchState,
    shell_cwd: Option<&Path>,
    path: &str,
) -> Option<ResourceRef> {
    let project = state.active_project.as_ref()?;
    let mut candidates = project.roots.iter().flat_map(|root| {
        let root_path = state.runtime.project_root_path(&project.id, &root.id);
        let paths = resolve_relative_path_with_cwd(&root_path.unwrap_or_default(), shell_cwd, path);
        paths.into_iter().map(|relative_path| ResourceRef {
            root_id: root.id.clone(),
            relative_path,
        })
    });
    candidates.find(|file| {
        let checked = state
            .runtime
            .resolve_resource_path_checked(&project.id, file, false);
        checked.is_ok()
    })
}

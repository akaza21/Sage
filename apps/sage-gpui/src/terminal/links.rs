//! Terminal hyperlink detection (`T7`): OSC 8 hyperlinks, inline `http(s)://` URLs,
//! and workspace `path:line:col` file targets on `Ctrl+Click` / `Cmd+Click`.

use std::path::Path;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Point as GridPoint};
use alacritty_terminal::term::cell::Flags as CellFlags;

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
    let norm_rel = relative.replace('\\', "/");
    if norm_rel.is_empty() || norm_rel.split('/').any(|seg| seg == "..") {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    if let Some(cwd) = shell_cwd
        && let Ok(rel_cwd) = cwd.strip_prefix(root_path)
    {
        let joined = rel_cwd.join(relative);
        let norm = joined.to_string_lossy().replace('\\', "/");
        let clean = norm.trim_start_matches("./");
        if !clean.is_empty() && !clean.split('/').any(|seg| seg == "..") {
            candidates.push(clean.to_owned());
        }
    }
    if !candidates.iter().any(|c| c == relative) {
        candidates.push(relative.to_owned());
    }
    candidates
}

/// Opens a detected terminal link: URLs open in the in-app browser Preview tab, and verified
/// workspace file paths open at `line` as an Editor File tab (`F1`).
pub(super) fn activate_terminal_link(
    state: &gpui::Entity<crate::state::WorkbenchState>,
    target: TerminalLinkTarget,
    shell_cwd: Option<&Path>,
    cx: &mut gpui::App,
) {
    match target {
        TerminalLinkTarget::Url(url) => {
            state.update(cx, |s, cx| s.open_or_focus_browser_url(url, cx));
        }
        TerminalLinkTarget::FilePath { path, line, .. } => {
            let resolved = {
                let s = state.read(cx);
                s.active_project.as_ref().and_then(|proj| {
                    for root in &proj.roots {
                        let root_path = s
                            .runtime
                            .project_root_path(&proj.id, &root.id)
                            .unwrap_or_default();
                        for candidate in
                            resolve_relative_path_with_cwd(&root_path, shell_cwd, &path)
                        {
                            let res = sage_domain::resource::ResourceRef {
                                root_id: root.id.clone(),
                                relative_path: candidate,
                            };
                            if s.runtime
                                .resolve_resource_path_checked(&proj.id, &res, false)
                                .is_ok()
                            {
                                return Some(res);
                            }
                        }
                    }
                    None
                })
            };
            if let Some(res) = resolved {
                state.update(cx, |s, cx| {
                    s.open_file_in_editor_at_line(res, line, cx);
                });
            }
        }
    }
}

//! Terminal hyperlink detection (`T7`): OSC 8 hyperlinks, inline `http(s)://` URLs,
//! and workspace `path:line:col` file targets on `Ctrl+Click` / `Cmd+Click`.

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
        || stripped.contains("..")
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

/// Opens a detected terminal link: URLs open in the in-app browser Preview tab, and verified
/// workspace file paths open in the right-pane File preview (or Editor tab in Editor mode).
pub(super) fn activate_terminal_link(
    state: &gpui::Entity<crate::state::WorkbenchState>,
    target: TerminalLinkTarget,
    cx: &mut gpui::App,
) {
    match target {
        TerminalLinkTarget::Url(url) => {
            state.update(cx, |s, cx| s.open_preview_url(url, cx));
        }
        TerminalLinkTarget::FilePath { path, .. } => {
            let resolved = {
                let s = state.read(cx);
                s.active_project.as_ref().and_then(|proj| {
                    let root_id = proj.roots.first()?.id.clone();
                    let res = sage_domain::resource::ResourceRef {
                        root_id,
                        relative_path: path.clone(),
                    };
                    s.runtime
                        .resolve_resource_path(&proj.id, &res)
                        .ok()
                        .map(|_| res)
                })
            };
            if let Some(res) = resolved {
                state.update(cx, |s, cx| s.open_file_for_current_mode(res, cx));
            }
        }
    }
}

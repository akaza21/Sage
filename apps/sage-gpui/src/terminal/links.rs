use std::path::Path;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::Point as GridPoint;
use gpui::{App, Entity};
use sage_domain::resource::ResourceRef;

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
    let leaves = |path: &str| path.split('/').any(|part| part == "..");
    let wanted = relative.replace('\\', "/");
    if wanted.is_empty() || leaves(&wanted) {
        return Vec::new();
    }
    let folder = shell_cwd.and_then(|cwd| cwd.strip_prefix(root_path).ok());
    let from_shell = folder.map(|folder| {
        let path = folder.join(relative).to_string_lossy().replace('\\', "/");
        path.trim_start_matches("./").to_owned()
    });
    let from_shell =
        from_shell.filter(|path| !path.is_empty() && !leaves(path) && path != relative);
    from_shell
        .into_iter()
        .chain([relative.to_owned()])
        .collect()
}

pub(super) fn activate_terminal_link(
    state: &Entity<WorkbenchState>,
    target: TerminalLinkTarget,
    shell_cwd: Option<&Path>,
    cx: &mut App,
) {
    state.update(cx, |state, cx| match target {
        TerminalLinkTarget::Url(url) => {
            state.open_or_focus_browser_url(url, cx);
        }
        TerminalLinkTarget::FilePath { path, line, .. } => {
            if let Some(file) = existing_file(state, shell_cwd, &path) {
                state.open_file_in_editor_at_line(file, line, cx);
            }
        }
    });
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

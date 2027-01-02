//! Pure-Rust Git worktree-to-main-checkout folding, target project resolution,
//! and bounded local file I/O helpers (zero `git` subprocess spawns).

use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use super::{ImportParserError, MAX_ENTRIES_PER_SESSION_FILE, MAX_FILE_BYTES, MAX_LINE_BYTES};

const MAX_ANCESTOR_HOPS: usize = 16;
const MAX_GITFILE_BYTES: u64 = 4 * 1024;
const MAX_COMMONDIR_BYTES: u64 = 1024;
const MAX_CWD_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedImportProject {
    Existing(String),
    CreateMissing(PathBuf),
    Unscoped,
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn file_mtime_and_size(path: &Path) -> Option<(i64, u64)> {
    let meta = fs::metadata(path).ok().filter(|m| m.is_file())?;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    Some((mtime_ms, meta.len()))
}

pub(crate) fn read_bounded_jsonl<F>(path: &Path, mut on_line: F) -> Result<(), ImportParserError>
where
    F: FnMut(&[u8]),
{
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Err(ImportParserError::Oversized);
    }
    let mut reader = BufReader::new(file.take(MAX_FILE_BYTES + 1));
    let mut buf = Vec::new();
    let (mut total, mut count) = (0_u64, 0_usize);
    loop {
        buf.clear();
        let read = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut buf)?;
        if read == 0 {
            return Ok(());
        }
        total = total.saturating_add(read as u64);
        count += 1;
        if total > MAX_FILE_BYTES || read > MAX_LINE_BYTES || count > MAX_ENTRIES_PER_SESSION_FILE {
            return Err(ImportParserError::Oversized);
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        if !buf.is_empty() {
            on_line(&buf);
        }
    }
}

pub(crate) fn read_bounded_prefix_lines<F>(
    path: &Path,
    max_lines: usize,
    max_bytes: u64,
    mut on_line: F,
) where
    F: FnMut(&[u8]) -> bool,
{
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut reader = BufReader::new(file.take(max_bytes));
    let mut buf = Vec::new();
    for _ in 0..max_lines {
        buf.clear();
        let Ok(read) = (&mut reader)
            .take((MAX_LINE_BYTES.min(max_bytes as usize) + 1) as u64)
            .read_until(b'\n', &mut buf)
        else {
            return;
        };
        if read == 0 {
            return;
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        if !buf.is_empty() && !on_line(&buf) {
            return;
        }
    }
}

pub fn normalize_cwd_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_CWD_BYTES
        || trimmed.bytes().any(|b| b == 0)
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let mut text = trimmed.to_owned();
    if let Some(rest) = text
        .strip_prefix("file://localhost/")
        .or_else(|| text.strip_prefix("file://"))
        .or_else(|| text.strip_prefix("FILE://"))
    {
        text = if rest.starts_with('/') {
            rest.to_owned()
        } else {
            format!("/{rest}")
        };
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_owned();
    }
    if text.starts_with(r"\\") || text.starts_with("//") {
        return None;
    }
    if let Some(rest) = text.strip_prefix('/')
        && starts_with_windows_drive(rest)
    {
        text = rest.to_owned();
    }
    let path = PathBuf::from(&text);
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let resolved = fs::canonicalize(&path).unwrap_or(path);
    Some(sage_core::win32_path::simplified(&resolved))
}

pub fn fold_worktree_to_main_checkout(cwd: &Path) -> Option<PathBuf> {
    let mut current = Some(cwd);
    for _ in 0..MAX_ANCESTOR_HOPS {
        let dir = current?;
        let dot_git = dir.join(".git");
        match fs::symlink_metadata(&dot_git) {
            Ok(meta) if meta.is_dir() => return None,
            Ok(meta) if meta.is_file() => return resolve_linked_worktree_main(dir, &dot_git),
            _ => current = dir.parent(),
        }
    }
    None
}

fn resolve_linked_worktree_main(worktree_dir: &Path, dot_git: &Path) -> Option<PathBuf> {
    let content = read_bounded_utf8(dot_git, MAX_GITFILE_BYTES)?;
    let raw_gitdir = content
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let gitdir_path = resolve_rel(worktree_dir, raw_gitdir);
    let common_git_dir =
        if let Some(rel) = read_bounded_utf8(&gitdir_path.join("commondir"), MAX_COMMONDIR_BYTES) {
            let rel = rel.trim();
            if rel.is_empty() {
                return None;
            }
            resolve_rel(&gitdir_path, rel)
        } else if gitdir_path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some("worktrees")
        {
            gitdir_path.parent()?.parent()?.to_path_buf()
        } else {
            return None;
        };
    let main_checkout = common_git_dir.parent()?;
    let canonical = fs::canonicalize(main_checkout).unwrap_or_else(|_| main_checkout.to_path_buf());
    Some(sage_core::win32_path::simplified(&canonical))
}

fn resolve_rel(base: &Path, raw: &str) -> PathBuf {
    let candidate = Path::new(raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base.join(candidate)
    };
    fs::canonicalize(&joined).unwrap_or(joined)
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > max_bytes {
        return None;
    }
    let mut text = String::new();
    file.take(max_bytes).read_to_string(&mut text).ok()?;
    Some(text)
}

pub fn path_comparison_key(path: &Path) -> String {
    let simplified = sage_core::win32_path::simplified(path);
    let mut text = simplified.to_string_lossy().replace('\\', "/");
    while text.len() > 1 && text.ends_with('/') {
        if text.len() == 3 && text.as_bytes()[1] == b':' {
            break;
        }
        text.pop();
    }
    if cfg!(any(target_os = "windows", target_os = "macos")) || starts_with_windows_drive(&text) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

pub fn is_unsuitable_project_root(path: &Path) -> bool {
    if !path.is_dir() || path.parent().is_none() {
        return true;
    }
    if let Some(home) = home_dir() {
        let home_canonical = fs::canonicalize(&home).unwrap_or(home);
        if path_comparison_key(path) == path_comparison_key(&home_canonical) {
            return true;
        }
    }
    false
}

pub fn resolve_import_project(
    source_cwd: Option<&str>,
    project_roots: &[(String, PathBuf)],
    create_missing_projects: bool,
) -> ResolvedImportProject {
    let Some(normalized) = source_cwd.and_then(normalize_cwd_path) else {
        return ResolvedImportProject::Unscoped;
    };
    let roots: Vec<(&str, String)> = project_roots
        .iter()
        .map(|(id, root)| (id.as_str(), path_comparison_key(root)))
        .collect();
    let cwd_key = path_comparison_key(&normalized);
    if let Some((pid, _)) = roots.iter().find(|(_, key)| *key == cwd_key) {
        return ResolvedImportProject::Existing((*pid).to_owned());
    }
    let folded = fold_worktree_to_main_checkout(&normalized);
    if let Some(main_root) = folded.as_ref() {
        let main_key = path_comparison_key(main_root);
        if let Some((pid, _)) = roots.iter().find(|(_, key)| *key == main_key) {
            return ResolvedImportProject::Existing((*pid).to_owned());
        }
    }
    if let Some(pid) = deepest_ancestor_match(&cwd_key, &roots) {
        return ResolvedImportProject::Existing(pid);
    }
    if let Some(main_root) = folded.as_ref()
        && let Some(pid) = deepest_ancestor_match(&path_comparison_key(main_root), &roots)
    {
        return ResolvedImportProject::Existing(pid);
    }
    let candidate = folded.unwrap_or(normalized);
    if create_missing_projects && !is_unsuitable_project_root(&candidate) {
        ResolvedImportProject::CreateMissing(candidate)
    } else {
        ResolvedImportProject::Unscoped
    }
}

fn deepest_ancestor_match(child_key: &str, roots: &[(&str, String)]) -> Option<String> {
    roots
        .iter()
        .filter(|(_, root_key)| is_path_ancestor(root_key, child_key))
        .max_by_key(|(_, root_key)| root_key.len())
        .map(|(pid, _)| (*pid).to_owned())
}

fn is_path_ancestor(root_key: &str, child_key: &str) -> bool {
    !root_key.is_empty()
        && child_key.len() > root_key.len()
        && child_key.starts_with(root_key)
        && (root_key.ends_with('/') || child_key.as_bytes().get(root_key.len()) == Some(&b'/'))
}

fn starts_with_windows_drive(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

pub(crate) fn build_materialize_command(
    discovered: &super::DiscoveredExternalSession,
    parsed: super::ParsedImportedSession,
    binding: (&str, &str, Option<&str>, &str),
    include_deleted: bool,
) -> sage_acp_store::MaterializeImportCommand {
    let source_path = discovered.source_path.as_ref().map(|p| {
        sage_core::win32_path::simplified(p)
            .to_string_lossy()
            .into_owned()
    });
    let turns = parsed
        .turns
        .into_iter()
        .map(|t| sage_acp_store::MaterializedImportTurn {
            native_turn_id: t.native_turn_id,
            started_at_ms: t.started_at_ms,
            ended_at_ms: t.ended_at_ms,
            items: t
                .items
                .into_iter()
                .map(|i| sage_acp_store::MaterializedImportItem {
                    kind: i.kind,
                    lifecycle: i.lifecycle,
                    tool_state: i.tool_state,
                    payload: i.payload,
                })
                .collect(),
        })
        .collect();
    sage_acp_store::MaterializeImportCommand {
        harness_id: discovered.harness_id.clone(),
        binding_id: binding.0.to_owned(),
        binding_digest: binding.1.to_owned(),
        harness_version: parsed
            .harness_version
            .or_else(|| binding.2.map(str::to_owned)),
        external_session_id: parsed.external_session_id,
        capabilities_json: binding.3.to_owned(),
        source_path,
        source_cwd: parsed.source_cwd.or_else(|| discovered.source_cwd.clone()),
        source_mtime_ms: discovered.mtime_ms.max(0),
        source_size_bytes: discovered.size_bytes.min(i64::MAX as u64) as i64,
        model_id: parsed.model_id,
        created_at_ms: parsed.created_at_ms,
        updated_at_ms: parsed.updated_at_ms.max(discovered.mtime_ms),
        truncated: parsed.truncated,
        include_deleted,
        turns,
    }
}

//! Code colors of a diff: each side is highlighted once as one text, then looked up by line.

use std::collections::HashMap;
use std::ops::Range;

use gpui::HighlightStyle;
use gpui_component::highlighter::HighlightTheme;
use sage_domain::editor::{DiffLine, FileDiff};
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::mermaid::highlight::highlight_code_lines;
use crate::runtime::BackendRuntime;

use super::diff_runs::MAX_DIFF_RENDER_LINE_CHARS;
use super::review_bar::ReviewedChat;

type LineColors = Vec<(Range<usize>, HighlightStyle)>;

const MAX_SYNTAX_CHUNK_BYTES: usize = 192 * 1024;
const MAX_SYNTAX_CHUNK_LINES: usize = 4_000;
const MAX_TOTAL_SYNTAX_BYTES: usize = 1024 * 1024;
const SYNTAX_CONTEXT_LINES: usize = 32;

#[derive(Default)]
pub(crate) struct DiffSyntax {
    old: HashMap<u32, LineColors>,
    new: HashMap<u32, LineColors>,
}

impl DiffSyntax {
    pub(crate) fn of(diff: &FileDiff, path: &str, theme: &HighlightTheme) -> Self {
        let language = path.rsplit_once('.').map_or("", |(_, ext)| ext);
        if diff.binary || diff.hunks.is_empty() || language.is_empty() {
            return Self::default();
        }
        Self {
            old: highlight_side(diff, language, theme, |line| line.old_line),
            new: highlight_side(diff, language, theme, |line| line.new_line),
        }
    }

    pub(super) fn old_line(&self, number: Option<u32>) -> &[(Range<usize>, HighlightStyle)] {
        colors_at(&self.old, number)
    }

    pub(super) fn new_line(&self, number: Option<u32>) -> &[(Range<usize>, HighlightStyle)] {
        colors_at(&self.new, number)
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        let side_bytes = |map: &HashMap<u32, LineColors>| -> usize {
            map.values()
                .map(|v| {
                    std::mem::size_of::<(u32, LineColors)>()
                        + v.len() * std::mem::size_of::<(Range<usize>, HighlightStyle)>()
                })
                .sum()
        };
        side_bytes(&self.old) + side_bytes(&self.new)
    }
}

fn clip_line_for_syntax(text: &str) -> &str {
    if text.len() <= MAX_DIFF_RENDER_LINE_CHARS {
        return text;
    }
    match text.char_indices().nth(MAX_DIFF_RENDER_LINE_CHARS) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

fn highlight_side(
    diff: &FileDiff,
    language: &str,
    theme: &HighlightTheme,
    line_number: fn(&DiffLine) -> Option<u32>,
) -> HashMap<u32, LineColors> {
    let mut out = HashMap::new();
    let mut total_bytes = 0usize;
    for hunk in &diff.hunks {
        if total_bytes >= MAX_TOTAL_SYNTAX_BYTES {
            break;
        }
        let entries: Vec<(u32, &str, bool)> = hunk
            .lines
            .iter()
            .filter_map(|line| {
                let num = line_number(line)?;
                let changed = matches!(line.kind.as_str(), "added" | "removed");
                Some((num, clip_line_for_syntax(&line.text), changed))
            })
            .collect();
        if entries.is_empty() {
            continue;
        }
        let hunk_bytes: usize = entries.iter().map(|(_, text, _)| text.len() + 1).sum();
        if hunk_bytes <= MAX_SYNTAX_CHUNK_BYTES && entries.len() <= MAX_SYNTAX_CHUNK_LINES {
            total_bytes += highlight_chunk(&entries, language, theme, &mut out);
            continue;
        }
        for window in changed_windows(&entries) {
            for slice in split_byte_chunks(&entries[window]) {
                if total_bytes >= MAX_TOTAL_SYNTAX_BYTES {
                    return out;
                }
                total_bytes += highlight_chunk(slice, language, theme, &mut out);
            }
        }
    }
    out
}

fn changed_windows(entries: &[(u32, &str, bool)]) -> Vec<Range<usize>> {
    let mut windows: Vec<Range<usize>> = Vec::new();
    for (idx, (_, _, changed)) in entries.iter().enumerate() {
        if !*changed {
            continue;
        }
        let start = idx.saturating_sub(SYNTAX_CONTEXT_LINES);
        let end = (idx + SYNTAX_CONTEXT_LINES + 1).min(entries.len());
        match windows.last_mut() {
            Some(prev) if start <= prev.end => prev.end = prev.end.max(end),
            _ => windows.push(start..end),
        }
    }
    windows
}

fn split_byte_chunks<'a>(slice: &'a [(u32, &'a str, bool)]) -> Vec<&'a [(u32, &'a str, bool)]> {
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut bytes = 0usize;
    for (idx, (_, text, _)) in slice.iter().enumerate() {
        let line_bytes = text.len() + 1;
        if idx > start
            && (bytes + line_bytes > MAX_SYNTAX_CHUNK_BYTES
                || idx - start >= MAX_SYNTAX_CHUNK_LINES)
        {
            chunks.push(&slice[start..idx]);
            start = idx;
            bytes = 0;
        }
        bytes += line_bytes;
    }
    if start < slice.len() {
        chunks.push(&slice[start..]);
    }
    chunks
}

fn highlight_chunk(
    entries: &[(u32, &str, bool)],
    language: &str,
    theme: &HighlightTheme,
    out: &mut HashMap<u32, LineColors>,
) -> usize {
    let total: usize = entries.iter().map(|(_, text, _)| text.len() + 1).sum();
    let mut source = String::with_capacity(total);
    for (i, (_, text, _)) in entries.iter().enumerate() {
        if i > 0 {
            source.push('\n');
        }
        source.push_str(text);
    }
    let bytes = source.len();
    let code = highlight_code_lines(&source, language, theme);
    for ((num, _, _), line) in entries.iter().zip(code.lines) {
        if !line.highlights.is_empty() {
            out.insert(*num, line.highlights);
        }
    }
    bytes
}

fn colors_at(
    side: &HashMap<u32, LineColors>,
    number: Option<u32>,
) -> &[(Range<usize>, HighlightStyle)] {
    number
        .and_then(|number| side.get(&number))
        .map_or(&[], Vec::as_slice)
}

pub(super) type LoadedDiff = (
    Result<std::sync::Arc<super::diff_patch::PreparedPatch>, String>,
    DiffSyntax,
    bool,
);

fn diff_cache_key(
    runtime: &BackendRuntime,
    project_id: &str,
    resource: &ResourceRef,
    scope: Option<&GitDiffScope>,
    revisions: (u64, u64),
    chat_scope: Option<(String, Option<String>)>,
) -> crate::runtime::DiffCacheKey {
    let immutable_scope = matches!(
        scope,
        Some(GitDiffScope::Commit(_) | GitDiffScope::SinceBase { .. })
    );
    let (git_revision, editor_save_revision) = if immutable_scope { (0, 0) } else { revisions };
    crate::runtime::DiffCacheKey {
        host: runtime.host_for_project(project_id),
        project_id: project_id.to_owned(),
        resource: resource.clone(),
        scope: crate::runtime::DiffCacheScope::from_git(scope),
        whole_file: true,
        version: crate::runtime::DiffVersionStamp {
            git_revision,
            editor_save_revision,
            chat_scope,
        },
    }
}

pub(super) fn load_diff(
    runtime: &BackendRuntime,
    project_id: &str,
    resource: &ResourceRef,
    scope: Option<GitDiffScope>,
    reviewed: Option<ReviewedChat>,
    revisions: (u64, u64),
    theme: &HighlightTheme,
) -> LoadedDiff {
    let edits = reviewed
        .and_then(|(_, edits)| edits)
        .filter(|_| scope.is_none());
    let (patch, is_saved) = match edits {
        None => {
            let key = diff_cache_key(
                runtime,
                project_id,
                resource,
                scope.as_ref(),
                revisions,
                None,
            );
            let res = super::diff_patch::load_or_prepare_patch(runtime, key, || {
                runtime.git_whole_file_diff(project_id, resource, scope)
            });
            (res.map_err(|err| err.public_message()), false)
        }
        Some(edits) => {
            let chat_key = diff_cache_key(
                runtime,
                project_id,
                resource,
                None,
                revisions,
                Some(edits.clone()),
            );
            if let Some(hit) = runtime
                .shared_diff_cache()
                .get::<super::diff_patch::PreparedPatch>(&chat_key)
            {
                (Ok(hit), true)
            } else {
                let git_key = diff_cache_key(runtime, project_id, resource, None, revisions, None);
                let cached_git = runtime
                    .shared_diff_cache()
                    .get::<super::diff_patch::PreparedPatch>(&git_key);
                let git_res = match &cached_git {
                    Some(hit) => Ok(hit.file_diff().clone()),
                    None => runtime.git_whole_file_diff(project_id, resource, None),
                };
                let (diff, is_saved) = runtime.chat_diff(project_id, &edits, resource, git_res);
                let patch = match (diff, is_saved, cached_git) {
                    (Ok(_), false, Some(hit)) => Ok(hit),
                    (Ok(diff), true, _) => {
                        let built = super::diff_patch::PreparedPatch::from_file_diff(diff);
                        runtime.shared_diff_cache().insert(
                            chat_key,
                            std::sync::Arc::clone(&built),
                            built.byte_size(),
                        );
                        Ok(built)
                    }
                    (Ok(diff), false, None) => {
                        let built = super::diff_patch::PreparedPatch::from_file_diff(diff);
                        runtime.shared_diff_cache().insert(
                            git_key,
                            std::sync::Arc::clone(&built),
                            built.byte_size(),
                        );
                        Ok(built)
                    }
                    (Err(err), _, _) => Err(err.public_message()),
                };
                (patch, is_saved)
            }
        }
    };
    let syntax = patch.as_ref().map_or_else(
        |_| DiffSyntax::default(),
        |patch| DiffSyntax::of(patch.file_diff(), &resource.relative_path, theme),
    );
    (patch, syntax, is_saved)
}

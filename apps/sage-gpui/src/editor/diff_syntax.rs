//! Code colors of a diff: each side is highlighted once as one text, then looked up by line.

use std::collections::HashMap;
use std::ops::Range;

use gpui::{App, HighlightStyle, SharedString};
use gpui_component::highlighter::HighlightTheme;
use sage_domain::editor::{DiffLine, FileDiff};
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use similar::{ChangeTag, TextDiff};

use crate::mermaid::highlight::highlight_code_lines;
use crate::runtime::BackendRuntime;

use super::diff_model::MAX_DIFF_RENDER_LINE_CHARS;
use super::review_bar::ReviewedChat;

type LineColors = Vec<(Range<usize>, HighlightStyle)>;

const MAX_SYNTAX_CHUNK_BYTES: usize = 192 * 1024;
const MAX_SYNTAX_CHUNK_LINES: usize = 4_000;
const MAX_TOTAL_SYNTAX_BYTES: usize = 1024 * 1024;
const SYNTAX_CONTEXT_LINES: usize = 32;
const MAX_WORD_DIFF_BYTES: usize = 512;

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

pub(super) type LoadedDiff = (Result<FileDiff, String>, DiffSyntax, bool);

pub(super) fn load_diff(
    runtime: &BackendRuntime,
    project_id: &str,
    resource: &ResourceRef,
    scope: Option<GitDiffScope>,
    reviewed: Option<ReviewedChat>,
    theme: &HighlightTheme,
) -> LoadedDiff {
    let edits = reviewed.and_then(|(_, edits)| edits);
    let edits = edits.filter(|_| scope.is_none());
    let git = runtime.git_whole_file_diff(project_id, resource, scope);
    let (diff, is_saved) = match edits {
        Some(edits) => runtime.chat_diff(project_id, &edits, resource, git),
        None => (git, false),
    };
    let diff = diff.map_err(|err| err.public_message());
    let syntax = diff.as_ref().map_or_else(
        |_| DiffSyntax::default(),
        |diff| DiffSyntax::of(diff, &resource.relative_path, theme),
    );
    (diff, syntax, is_saved)
}

pub(super) fn compute_word_spans(
    text: &str,
    peer: Option<&str>,
    is_add: Option<bool>,
) -> Vec<(bool, SharedString)> {
    let plain = || vec![(false, SharedString::from(text.to_owned()))];
    let is_short = |text: &&str| text.len() <= MAX_WORD_DIFF_BYTES;
    let peer = peer.filter(|peer| is_short(peer) && is_short(&text));
    let (Some(peer_text), Some(added)) = (peer, is_add) else {
        return plain();
    };
    let (old, new, target_tag) = if added {
        (peer_text, text, ChangeTag::Insert)
    } else {
        (text, peer_text, ChangeTag::Delete)
    };
    let diff = TextDiff::from_words(old, new);
    let mut spans: Vec<(bool, String)> = Vec::new();
    for change in diff.iter_all_changes() {
        let tag = change.tag();
        if (added && tag == ChangeTag::Delete) || (!added && tag == ChangeTag::Insert) {
            continue;
        }
        let emphasized = tag == target_tag;
        if let Some((last_emph, last_text)) = spans.last_mut()
            && *last_emph == emphasized
        {
            last_text.push_str(change.value());
        } else {
            spans.push((emphasized, change.value().to_owned()));
        }
    }
    if spans.is_empty() || spans.len() > 64 {
        return plain();
    }
    spans
        .into_iter()
        .map(|(e, s)| (e, SharedString::from(s)))
        .collect()
}

impl super::EditorView {
    pub fn live_view_counts(&self, cx: &App) -> (usize, usize) {
        self.code_tabs
            .keys()
            .chain(self.diff_tabs.keys())
            .chain(self.image_tabs.keys())
            .fold((0, 0), |(clean, dirty), key| {
                if self.is_live_view_dirty(key, cx) {
                    (clean, dirty + 1)
                } else {
                    (clean + 1, dirty)
                }
            })
    }

    pub fn diff_reload_count(&self, cx: &App) -> u64 {
        self.diff_tabs
            .values()
            .map(|v| v.read(cx).reload_count)
            .sum()
    }

    pub(super) fn is_live_view_dirty(&self, key: &super::sides::SideTab, cx: &App) -> bool {
        self.state.read(cx).is_editor_tab_unsaved(key.0, &key.1)
            || self.closing_tabs.as_ref().is_some_and(|c| c.asked == key.1)
            || self.code_tabs.get(key).is_some_and(|(v, _)| {
                let d = v.read(cx).document.read(cx);
                d.dirty || d.saving || d.confirm_revert || d.conflict.is_some()
            })
            || self.diff_tabs.get(key).is_some_and(|v| {
                let d = v.read(cx);
                d.is_unfinished(cx) || d.confirm_undo.is_some()
            })
    }
}

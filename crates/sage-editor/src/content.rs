use std::borrow::Cow;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::TextEncoding;
pub(crate) use sage_workspace::content_fingerprint as fingerprint;
use sage_workspace::{MAX_EDITABLE_BYTES, encode_text};

pub(crate) fn effective_line_ending(content: &str, requested: &str) -> String {
    if !content.contains('\n') {
        "none".into()
    } else if matches!(requested, "mixed" | "none") {
        sage_workspace::detect_line_ending(content).into()
    } else {
        requested.into()
    }
}

pub(crate) fn validate_line_ending(line_ending: &str) -> AppResult<()> {
    if matches!(line_ending, "lf" | "crlf" | "mixed" | "none") {
        Ok(())
    } else {
        Err(AppError::InvalidRequest(
            "line ending must be lf, crlf, mixed, or none".into(),
        ))
    }
}

pub fn canonicalize_editor_content(content: String, line_ending: &str) -> String {
    canonicalize_editor_content_checked(content, line_ending).0
}

/// Canonicalizes CRLF line endings to LF (unless `line_ending == "mixed"`)
/// and reports whether the text changed.
pub fn canonicalize_editor_content_checked(content: String, line_ending: &str) -> (String, bool) {
    if line_ending == "mixed" || !content.contains("\r\n") {
        (content, false)
    } else {
        (content.replace("\r\n", "\n"), true)
    }
}

pub(crate) fn materialize_content<'a>(content: &'a str, line_ending: &str) -> Cow<'a, str> {
    if line_ending == "crlf" && content.contains('\n') {
        Cow::Owned(content.replace('\n', "\r\n"))
    } else {
        Cow::Borrowed(content)
    }
}

pub const LARGE_FILE_DISABLE_HIGHLIGHT_BYTES: usize = 2 * 1024 * 1024;
pub const LARGE_FILE_MAX_LINE_BYTES: usize = 10 * 1024;
pub const MAX_SAFE_SINGLE_LINE_BYTES: usize = 64 * 1024;
pub const CHUNKED_DISPLAY_LINE_BYTES: usize = 4_096;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LargeFileProfile {
    pub plain_text: bool,
    pub chunked_single_line: bool,
    pub total_bytes: usize,
    pub max_line_bytes: usize,
}

impl LargeFileProfile {
    pub fn inspect_str(text: &str) -> Self {
        Self::inspect_chunks(std::iter::once(text), text.len())
    }

    pub fn inspect_chunks<'a>(
        chunks: impl IntoIterator<Item = &'a str>,
        total_bytes: usize,
    ) -> Self {
        let mut max_line_bytes = 0usize;
        let mut cur_line_bytes = 0usize;
        let mut trailing_cr = false;
        for chunk in chunks {
            for &byte in chunk.as_bytes() {
                if byte == b'\n' {
                    let line_len = cur_line_bytes - usize::from(trailing_cr);
                    if line_len > max_line_bytes {
                        max_line_bytes = line_len;
                    }
                    cur_line_bytes = 0;
                    trailing_cr = false;
                } else {
                    cur_line_bytes += 1;
                    trailing_cr = byte == b'\r';
                }
            }
        }
        let last_len = cur_line_bytes - usize::from(trailing_cr);
        if last_len > max_line_bytes {
            max_line_bytes = last_len;
        }
        Self::from_metrics(total_bytes, max_line_bytes)
    }

    pub const fn from_metrics(total_bytes: usize, max_line_bytes: usize) -> Self {
        Self {
            plain_text: total_bytes > LARGE_FILE_DISABLE_HIGHLIGHT_BYTES
                || max_line_bytes > LARGE_FILE_MAX_LINE_BYTES,
            chunked_single_line: max_line_bytes > MAX_SAFE_SINGLE_LINE_BYTES,
            total_bytes,
            max_line_bytes,
        }
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkedText {
    pub text: String,
    pub line_starts: Vec<usize>,
}

/// Splits physical lines exceeding `MAX_SAFE_SINGLE_LINE_BYTES` into UTF-8-aligned display
/// chunks of at most `max_chunk_bytes` so UI text shaping never receives multi-megabyte lines.
pub fn chunk_long_lines_for_display(text: &str, max_chunk_bytes: usize) -> ChunkedText {
    let chunk_cap = max_chunk_bytes.max(1);
    let mut out = String::with_capacity(text.len() + text.len() / chunk_cap);
    let mut line_starts = Vec::new();
    let mut row = 0usize;
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
            row += 1;
        }
        line_starts.push(row);
        if line.len() <= MAX_SAFE_SINGLE_LINE_BYTES {
            out.push_str(line);
            continue;
        }
        let mut offset = 0usize;
        while offset < line.len() {
            if offset > 0 {
                out.push('\n');
                row += 1;
            }
            let remaining = line.len() - offset;
            if remaining <= chunk_cap {
                out.push_str(&line[offset..]);
                break;
            }
            let mut end = floor_char_boundary(line, offset + chunk_cap);
            if end == offset {
                let next = line[offset..].chars().next().map_or(1, char::len_utf8);
                end = (offset + next).min(line.len());
            }
            out.push_str(&line[offset..end]);
            offset = end;
        }
    }
    ChunkedText {
        text: out,
        line_starts,
    }
}

pub(crate) fn reject_unsupported_content(content: &str) -> AppResult<()> {
    if content.as_bytes().iter().take(8_192).any(|byte| *byte == 0) {
        return Err(AppError::InvalidRequest(
            "binary content cannot be persisted in the editor".into(),
        ));
    }
    if content.len() as u64 > MAX_EDITABLE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "buffer exceeds the {} MiB editor limit",
            MAX_EDITABLE_BYTES / 1024 / 1024
        )));
    }
    Ok(())
}

pub(crate) fn encode_materialized(
    materialized: &str,
    encoding: TextEncoding,
) -> AppResult<Cow<'_, [u8]>> {
    let bytes = encode_text(materialized, encoding)?;
    reject_oversized_materialized(&bytes)?;
    Ok(bytes)
}

pub(crate) fn reject_oversized_materialized(content: &[u8]) -> AppResult<()> {
    if content.len() as u64 > MAX_EDITABLE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "encoded buffer exceeds the {} MiB editor limit",
            MAX_EDITABLE_BYTES / 1024 / 1024
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SaveFormatOptions {
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
}

impl SaveFormatOptions {
    /// Formats `content` without cloning when neither option mutates the text,
    /// returning `(formatted, changed)`.
    pub fn format_cow<'a>(self, content: &'a str) -> (Cow<'a, str>, bool) {
        if !self.trim_trailing_whitespace && !self.insert_final_newline {
            return (Cow::Borrowed(content), false);
        }
        let needs_trim = self.trim_trailing_whitespace
            && content.split('\n').any(|line| {
                let text = line.strip_suffix('\r').unwrap_or(line);
                matches!(text.as_bytes().last(), Some(b' ' | b'\t'))
            });
        if !needs_trim {
            if self.insert_final_newline && !content.is_empty() && !content.ends_with('\n') {
                let mut out = String::with_capacity(content.len() + 1);
                out.push_str(content);
                out.push('\n');
                return (Cow::Owned(out), true);
            }
            return (Cow::Borrowed(content), false);
        }

        let mut out = String::with_capacity(content.len() + usize::from(self.insert_final_newline));
        for (index, line) in content.split('\n').enumerate() {
            if index > 0 {
                out.push('\n');
            }
            let text = line.strip_suffix('\r').unwrap_or(line);
            let kept_end = &line[text.len()..];
            out.push_str(text.trim_end_matches([' ', '\t']));
            out.push_str(kept_end);
        }
        if self.insert_final_newline && !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        (Cow::Owned(out), true)
    }

    /// Formats an owned string in place when unchanged, avoiding a clone.
    pub fn format_owned(self, content: String) -> (String, bool) {
        match self.format_cow(&content) {
            (Cow::Borrowed(_), changed) => (content, changed),
            (Cow::Owned(formatted), changed) => (formatted, changed),
        }
    }

    pub fn format(self, content: &str) -> String {
        self.format_cow(content).0.into_owned()
    }
}

pub(crate) fn prepare_snapshot(
    content: &mut String,
    line_ending: &str,
    revision: u64,
) -> AppResult<String> {
    if revision == 0 {
        return Err(AppError::InvalidRequest(
            "buffer revision must be greater than zero".into(),
        ));
    }
    validate_line_ending(line_ending)?;
    *content = canonicalize_editor_content(std::mem::take(content), line_ending);
    reject_unsupported_content(content)?;
    let materialized = materialize_content(content, line_ending);
    reject_oversized_materialized(materialized.as_bytes())?;
    Ok(fingerprint(materialized.as_bytes()))
}

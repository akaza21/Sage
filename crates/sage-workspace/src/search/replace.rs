//! The Search query's own matcher finds the matches, so Replace changes
//! exactly what Search showed.

use std::{
    collections::HashMap,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use serde::{Deserialize, Serialize};

use super::{
    file_scan::{LineMatches, one_based},
    literal_match::{LiteralQuery, search_query},
    types::{MAX_QUERY_BYTES, MAX_SEARCH_PREVIEW_CHARS, WorkspaceSearchMatch},
};

pub const MAX_REPLACEMENT_BYTES: usize = 2 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaceSpec {
    pub query: String,
    pub replacement: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    /// `$1` and `${name}` in the replacement are capture references; `$$` is a literal `$`.
    #[serde(default)]
    pub use_regex: bool,
    /// The replacement takes the match's case: all upper, all lower or capitalized.
    #[serde(default)]
    pub preserve_case: bool,
}

/// The matches Search shows in one File, by line and column: whether each one is
/// replaced or stays as a result.
pub struct ShownMatches {
    pub resource: ResourceRef,
    pub replaced: HashMap<(u32, u32), bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReplacedText {
    pub content: String,
    pub count: u64,
    /// The shown matches that were not replaced, where they are now.
    pub kept: Vec<WorkspaceSearchMatch>,
}

pub struct Replacer {
    query: LiteralQuery,
    whole_word: bool,
    replacement: String,
    use_regex: bool,
    preserve_case: bool,
}

impl Replacer {
    pub fn new(spec: &ReplaceSpec) -> AppResult<Self> {
        Self::with_query(spec.query.trim(), spec)
    }

    pub fn keeping_spaces(spec: &ReplaceSpec) -> AppResult<Self> {
        Self::with_query(&spec.query, spec)
    }

    fn with_query(query: &str, spec: &ReplaceSpec) -> AppResult<Self> {
        if query.is_empty() {
            return Err(AppError::InvalidRequest(
                "workspace replace query must not be empty".into(),
            ));
        }
        if query.len() > MAX_QUERY_BYTES {
            return Err(AppError::ResourceLimit(format!(
                "workspace replace query exceeds the {MAX_QUERY_BYTES}-byte limit"
            )));
        }
        if spec.replacement.len() > MAX_REPLACEMENT_BYTES || spec.replacement.contains('\0') {
            return Err(AppError::ResourceLimit(format!(
                "the replacement exceeds the {MAX_REPLACEMENT_BYTES}-byte limit or holds a NUL"
            )));
        }
        // A carriage return would leave a stray line end in a File whose
        // line endings Sage keeps as they are.
        if spec.replacement.contains(['\r', '\n']) {
            return Err(AppError::InvalidRequest(
                "the replacement can't hold a line break".into(),
            ));
        }
        Ok(Self {
            query: search_query(query, spec.case_sensitive, spec.use_regex)?,
            whole_word: spec.whole_word,
            replacement: if spec.use_regex {
                braced_group_numbers(&spec.replacement)
            } else {
                spec.replacement.clone()
            },
            use_regex: spec.use_regex,
            preserve_case: spec.preserve_case,
        })
    }

    pub fn matches(&self, content: &str, limit: usize) -> Vec<Range<usize>> {
        if !self.query.file_may_match(content) {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        let mut line_start = 0;
        for raw_line in content.split('\n') {
            if ranges.len() >= limit {
                break;
            }
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            self.query
                .for_each_match(line, self.whole_word, |(start, end)| {
                    ranges.push(line_start + start..line_start + end);
                    ranges.len() < limit
                });
            line_start += raw_line.len() + 1;
        }
        ranges
    }

    /// Like [`Self::matches`], returning `None` if `cancel` is signalled.
    pub fn matches_cancellable(
        &self,
        content: &str,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Option<Vec<Range<usize>>> {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if !self.query.file_may_match(content) {
            return Some(Vec::new());
        }
        let mut ranges = Vec::new();
        let mut line_start = 0;
        for raw_line in content.split('\n') {
            if ranges.len() >= limit {
                break;
            }
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if !self.push_line_matches(line, line_start, limit, cancel, &mut ranges) {
                return None;
            }
            line_start += raw_line.len() + 1;
        }
        Some(ranges)
    }

    /// Appends matches on one `\n`-stripped `line` (at byte offset `line_start`),
    /// returning `false` if `cancel` is signalled.
    pub fn push_line_matches(
        &self,
        raw_line_without_nl: &str,
        line_start: usize,
        limit: usize,
        cancel: &AtomicBool,
        ranges: &mut Vec<Range<usize>>,
    ) -> bool {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        if ranges.len() >= limit {
            return true;
        }
        let line = raw_line_without_nl
            .strip_suffix('\r')
            .unwrap_or(raw_line_without_nl);
        self.query
            .for_each_match_cancellable(line, self.whole_word, cancel, |(start, end)| {
                ranges.push(line_start + start..line_start + end);
                ranges.len() < limit
            })
    }

    pub fn replacement_at(&self, content: &str, found: &Range<usize>) -> AppResult<String> {
        let line_start = content[..found.start].rfind('\n').map_or(0, |end| end + 1);
        let line = content[line_start..].lines().next().unwrap_or_default();
        self.replacement_for(
            line,
            found.start - line_start,
            found.end - line_start,
            usize::MAX,
        )
    }

    /// `shown` limits it to the matches Search shows. Past `max_bytes` of output
    /// it stops with a resource limit error.
    pub fn replace(
        &self,
        content: &str,
        shown: Option<&ShownMatches>,
        max_bytes: usize,
    ) -> AppResult<ReplacedText> {
        let mut replaced = ReplacedText {
            content: String::with_capacity(content.len().min(max_bytes)),
            count: 0,
            kept: Vec::new(),
        };
        for (index, raw_line) in content.split('\n').enumerate() {
            if index > 0 {
                if replaced.content.len() >= max_bytes {
                    return Err(too_large());
                }
                replaced.content.push('\n');
            }
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            self.replace_line(line, one_based(index), shown, max_bytes, &mut replaced)?;
            let ending = &raw_line[line.len()..];
            if replaced.content.len().saturating_add(ending.len()) > max_bytes {
                return Err(too_large());
            }
            replaced.content.push_str(ending);
        }
        Ok(replaced)
    }

    pub fn start_replace(&self, capacity: usize, max_bytes: usize) -> ReplacedText {
        ReplacedText {
            content: String::with_capacity(capacity.min(max_bytes)),
            count: 0,
            kept: Vec::new(),
        }
    }

    pub fn replace_next_line(
        &self,
        raw_line_without_nl: &str,
        line_index: usize,
        has_newline_before: bool,
        max_bytes: usize,
        output: &mut ReplacedText,
    ) -> AppResult<()> {
        if has_newline_before {
            if output.content.len() >= max_bytes {
                return Err(too_large());
            }
            output.content.push('\n');
        }
        let line = raw_line_without_nl
            .strip_suffix('\r')
            .unwrap_or(raw_line_without_nl);
        self.replace_line(line, one_based(line_index), None, max_bytes, output)?;
        let ending = &raw_line_without_nl[line.len()..];
        if output.content.len().saturating_add(ending.len()) > max_bytes {
            return Err(too_large());
        }
        output.content.push_str(ending);
        Ok(())
    }

    fn replace_line(
        &self,
        line: &str,
        line_number: u32,
        shown: Option<&ShownMatches>,
        max_bytes: usize,
        output: &mut ReplacedText,
    ) -> AppResult<()> {
        let line_start = output.content.len();
        let mut columns = LineMatches::new(line, 1);
        let mut kept = Vec::new();
        let mut copied = 0;
        let mut error: Option<AppError> = None;
        self.query
            .for_each_match(line, self.whole_word, |(start, end)| {
                let position = (line_number, columns.column(start));
                let replace = match shown {
                    Some(shown) => match shown.replaced.get(&position) {
                        Some(&replace) => replace,
                        None => return true,
                    },
                    None => true,
                };
                if output.content.len().saturating_add(start - copied) > max_bytes {
                    error = Some(too_large());
                    return false;
                }
                output.content.push_str(&line[copied..start]);
                copied = end;
                let kept_start = output.content.len() - line_start;
                if replace {
                    let budget = max_bytes.saturating_sub(output.content.len());
                    match self.replacement_for(line, start, end, budget) {
                        Ok(text) => {
                            if output.content.len().saturating_add(text.len()) > max_bytes {
                                error = Some(too_large());
                                return false;
                            }
                            output.content.push_str(&text);
                            output.count += 1;
                        }
                        Err(err) => {
                            error = Some(err);
                            return false;
                        }
                    }
                } else {
                    if output.content.len().saturating_add(end - start) > max_bytes {
                        error = Some(too_large());
                        return false;
                    }
                    output.content.push_str(&line[start..end]);
                    kept.push(kept_start..output.content.len() - line_start);
                }
                true
            });
        if let Some(err) = error {
            return Err(err);
        }
        let tail = &line[copied..];
        if output.content.len().saturating_add(tail.len()) > max_bytes {
            return Err(too_large());
        }
        output.content.push_str(tail);
        if let Some(shown) = shown
            && !kept.is_empty()
        {
            let new_line = &output.content[line_start..];
            let mut columns = LineMatches::new(new_line, MAX_SEARCH_PREVIEW_CHARS);
            output.kept.extend(
                kept.into_iter()
                    .map(|found| columns.at(&shown.resource, line_number, found)),
            );
        }
        Ok(())
    }

    fn replacement_for(
        &self,
        line: &str,
        start: usize,
        end: usize,
        budget: usize,
    ) -> AppResult<String> {
        let matched = &line[start..end];
        let mut text = String::new();
        match self.query.pattern() {
            Some(pattern) if self.use_regex => {
                let captures = pattern.captures_at(line, start).filter(|captures| {
                    captures.get(0).map(|found| found.range()) == Some(start..end)
                });
                let Some(captures) = captures else {
                    return Err(AppError::InvalidRequest(
                        "the line is too short to tell what the match becomes".into(),
                    ));
                };
                // Every group lies inside the match, so this bounds
                // the expansion before it is built.
                let references = self.replacement.matches('$').count();
                let most = self
                    .replacement
                    .len()
                    .saturating_add(references.saturating_mul(matched.len()));
                if most > budget {
                    return Err(too_large());
                }
                captures.expand(&self.replacement, &mut text);
            }
            _ => text.push_str(&self.replacement),
        }
        Ok(if self.preserve_case {
            preserve_case(matched, &text)
        } else {
            text
        })
    }
}

fn too_large() -> AppError {
    AppError::ResourceLimit("the replaced text would exceed the editor's size limit".into())
}

/// `$1a` reads as the group named `1a`, which never exists; the field's
/// hint promises `$1` is the first group, so a number after `$` ends where
/// its digits do: `$1a` becomes `${1}a`. `$$`, `${…}` and `$name` stay.
fn braced_group_numbers(replacement: &str) -> String {
    let mut output = String::with_capacity(replacement.len() + 8);
    let mut rest = replacement;
    while let Some(dollar) = rest.find('$') {
        output.push_str(&rest[..dollar]);
        let after = &rest[dollar + 1..];
        if let Some(stripped) = after.strip_prefix('$') {
            output.push_str("$$");
            rest = stripped;
            continue;
        }
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            output.push('$');
            rest = after;
            continue;
        }
        output.push_str("${");
        output.push_str(&after[..digits]);
        output.push('}');
        rest = &after[digits..];
    }
    output.push_str(rest);
    output
}

/// Any mix other than all upper, all lower or capitalized leaves it as typed.
pub(crate) fn preserve_case(matched: &str, replacement: &str) -> String {
    let letters = || matched.chars().filter(|c| c.is_alphabetic());
    if letters().next().is_none() {
        return replacement.into();
    }
    if letters().all(char::is_uppercase) && letters().nth(1).is_some() {
        return replacement.to_uppercase();
    }
    if letters().all(char::is_lowercase) {
        return replacement.to_lowercase();
    }
    let mut rest = letters();
    if rest.next().is_some_and(char::is_uppercase) && rest.all(char::is_lowercase) {
        let mut characters = replacement.chars();
        return match characters.next() {
            Some(first) => first.to_uppercase().chain(characters).collect(),
            None => String::new(),
        };
    }
    replacement.into()
}

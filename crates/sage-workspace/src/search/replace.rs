//! The Search query's own matcher finds the matches, so Replace changes
//! exactly what Search showed.

use std::ops::Range;

use sage_core::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};

use super::{
    file_scan::{LineMatches, one_based},
    literal_match::{LiteralQuery, search_query},
    types::{MAX_QUERY_BYTES, MAX_SEARCH_PREVIEW_CHARS},
};

pub const MAX_REPLACEMENT_BYTES: usize = 2 * 1024;
pub const MAX_PREVIEW_LINES_PER_FILE: usize = 50;
pub const MAX_PREVIEW_LINES: usize = 2_000;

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

/// One match, as Search reports it: 1-based line and character column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchPosition {
    pub line_number: u32,
    pub column_number: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceLinePreview {
    pub(crate) line_number: u32,
    /// The first replaced match on the line.
    pub(crate) column_number: u32,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedText {
    pub content: String,
    pub count: u64,
    pub lines: Vec<ReplaceLinePreview>,
    pub lines_truncated: bool,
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

    /// `content`'s lines end in `\n`; `only` limits it to the match Search reported
    /// there. Past `max_bytes` of output it stops with a resource limit error.
    pub fn replace(
        &self,
        content: &str,
        only: Option<MatchPosition>,
        preview_lines: usize,
        max_bytes: usize,
    ) -> AppResult<ReplacedText> {
        let mut output = String::with_capacity(content.len().min(max_bytes));
        let mut count = 0_u64;
        let mut lines = Vec::new();
        let mut lines_truncated = false;
        for (index, raw_line) in content.split('\n').enumerate() {
            if index > 0 {
                output.push('\n');
            }
            let line_number = one_based(index);
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let ending = &raw_line[line.len()..];
            if only.is_some_and(|position| position.line_number != line_number) {
                output.push_str(raw_line);
                over_budget(&output, max_bytes)?;
                continue;
            }
            let budget = max_bytes.saturating_sub(output.len());
            let (replaced, first_column, found) = self.replace_line(line, only, budget)?;
            if found == 0 {
                output.push_str(raw_line);
                over_budget(&output, max_bytes)?;
                continue;
            }
            count += found;
            if lines.len() < preview_lines {
                lines.push(ReplaceLinePreview {
                    line_number,
                    column_number: first_column,
                    before: bounded(line),
                    after: bounded(&replaced),
                });
            } else {
                lines_truncated = true;
            }
            output.push_str(&replaced);
            output.push_str(ending);
            over_budget(&output, max_bytes)?;
        }
        Ok(ReplacedText {
            content: output,
            count,
            lines,
            lines_truncated,
        })
    }

    /// The replaced line, the column of the first match and how many there were.
    fn replace_line(
        &self,
        line: &str,
        only: Option<MatchPosition>,
        budget: usize,
    ) -> AppResult<(String, u32, u64)> {
        let mut ranges = Vec::new();
        let mut columns = LineMatches::new(line, 1);
        self.query
            .for_each_match(line, self.whole_word, |(start, end)| {
                let column = columns.column(start);
                match only {
                    Some(position) if position.column_number != column => {
                        position.column_number > column
                    }
                    Some(_) => {
                        ranges.push((start, end, column));
                        false
                    }
                    None => {
                        ranges.push((start, end, column));
                        true
                    }
                }
            });
        let Some(&(_, _, first_column)) = ranges.first() else {
            return Ok((line.into(), 0, 0));
        };
        let mut replaced = String::with_capacity(line.len().min(budget));
        let mut copied = 0;
        for &(start, end, _) in &ranges {
            replaced.push_str(&line[copied..start]);
            let text =
                self.replacement_for(line, start, end, budget - replaced.len().min(budget))?;
            replaced.push_str(&text);
            over_budget(&replaced, budget)?;
            copied = end;
        }
        replaced.push_str(&line[copied..]);
        over_budget(&replaced, budget)?;
        Ok((replaced, first_column, ranges.len() as u64))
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
                match pattern.captures_at(line, start) {
                    Some(captures) if captures.get(0).map(|m| m.start()) == Some(start) => {
                        // Every group lies inside the match, so this bounds
                        // the expansion before it is built.
                        let references = self.replacement.matches('$').count();
                        let matched_len = captures.get(0).map_or(0, |m| m.len());
                        let most = self
                            .replacement
                            .len()
                            .saturating_add(references.saturating_mul(matched_len));
                        if most > budget {
                            return Err(too_large());
                        }
                        captures.expand(&self.replacement, &mut text);
                    }
                    _ => text.push_str(&self.replacement),
                }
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

fn over_budget(text: &str, budget: usize) -> AppResult<()> {
    if text.len() > budget {
        return Err(too_large());
    }
    Ok(())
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

fn bounded(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= MAX_SEARCH_PREVIEW_CHARS {
        return trimmed.into();
    }
    let mut preview = trimmed
        .chars()
        .take(MAX_SEARCH_PREVIEW_CHARS - 1)
        .collect::<String>();
    preview.push('…');
    preview
}

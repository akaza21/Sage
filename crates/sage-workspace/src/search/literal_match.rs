use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use memchr::memmem::Finder;
use regex::{Regex, RegexBuilder};
use sage_core::error::{AppError, AppResult};

/// Compiled-program and lazy-DFA caps for a regular-expression query. The
/// regex crate matches in time linear in the text, so these bound memory.
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;
const REGEX_DFA_SIZE_LIMIT: usize = 2 * 1024 * 1024;

/// Characters outside ASCII whose lowercase form contains ASCII letters:
/// LATIN CAPITAL LETTER I WITH DOT ABOVE (U+0130) folds to `i` plus a
/// combining dot and KELVIN SIGN (U+212A) to `k`. Where neither appears, an
/// ASCII query matches exactly where ASCII case folding says it does.
const ASCII_FOLDING_SPECIALS: [&str; 2] = ["\u{0130}", "\u{212A}"];

/// Case-insensitive matching folds text one window of about this many bytes
/// at a time, so its memory stays small however long a line is, and each
/// byte is folded once however many matches it holds.
const FOLD_WINDOW_BYTES: usize = 16 * 1024;
const MAX_SCRATCH_BYTES: usize = 64 * 1024;

thread_local! {
    static FOLD_BYTES_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static FOLD_ORIGIN_SCRATCH: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

fn with_fold_scratch<R>(run: impl FnOnce(&mut Vec<u8>) -> R) -> R {
    FOLD_BYTES_SCRATCH.with(|slot| match slot.try_borrow_mut() {
        Ok(mut buffer) => {
            let result = run(&mut buffer);
            if buffer.capacity() > MAX_SCRATCH_BYTES {
                buffer.shrink_to(MAX_SCRATCH_BYTES);
            }
            result
        }
        Err(_) => run(&mut Vec::new()),
    })
}

fn with_unicode_scratch<R>(run: impl FnOnce(&mut Vec<u8>, &mut Vec<(usize, usize)>) -> R) -> R {
    FOLD_BYTES_SCRATCH.with(|bytes_slot| {
        FOLD_ORIGIN_SCRATCH.with(|origin_slot| {
            match (bytes_slot.try_borrow_mut(), origin_slot.try_borrow_mut()) {
                (Ok(mut folded), Ok(mut origin)) => {
                    let result = run(&mut folded, &mut origin);
                    if folded.capacity() > MAX_SCRATCH_BYTES {
                        folded.shrink_to(MAX_SCRATCH_BYTES);
                    }
                    if origin.capacity() > MAX_SCRATCH_BYTES {
                        origin.shrink_to(MAX_SCRATCH_BYTES);
                    }
                    result
                }
                _ => run(&mut Vec::new(), &mut Vec::new()),
            }
        })
    })
}

pub(super) struct LiteralQuery {
    case_sensitive: bool,
    ascii: bool,
    exact: Finder<'static>,
    folded: Finder<'static>,
    specials: [Finder<'static>; 2],
    /// Set in regular-expression mode, where it decides every match.
    pattern: Option<Regex>,
}

pub(super) fn search_query(
    text: &str,
    case_sensitive: bool,
    use_regex: bool,
) -> AppResult<LiteralQuery> {
    if text.contains(['\r', '\n']) {
        return Err(AppError::InvalidRequest(
            "the search query can't hold a line break".into(),
        ));
    }
    let mut query = LiteralQuery::new(text, case_sensitive);
    if use_regex {
        let pattern = RegexBuilder::new(text)
            .case_insensitive(!case_sensitive)
            .multi_line(true)
            .crlf(true)
            .size_limit(REGEX_SIZE_LIMIT)
            .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
            .build()
            .map_err(|error| {
                AppError::InvalidRequest(format!(
                    "the regular expression is invalid: {}",
                    first_line(&error.to_string())
                ))
            })?;
        query.pattern = Some(pattern);
    }
    Ok(query)
}

fn first_line(message: &str) -> &str {
    message
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with("error:"))
        .map(|line| line.trim_start().trim_start_matches("error:").trim())
        .unwrap_or_else(|| message.lines().next().unwrap_or(message))
}

impl LiteralQuery {
    pub(super) fn new(text: &str, case_sensitive: bool) -> Self {
        Self {
            case_sensitive,
            ascii: text.is_ascii(),
            exact: Finder::new(text).into_owned(),
            folded: Finder::new(&text.to_lowercase()).into_owned(),
            specials: ASCII_FOLDING_SPECIALS.map(|special| Finder::new(special).into_owned()),
            pattern: None,
        }
    }

    pub(super) fn pattern(&self) -> Option<&Regex> {
        self.pattern.as_ref()
    }

    /// Leftmost first, until `visit` returns false. A line can hold millions of
    /// matches, so none are collected here.
    pub(super) fn for_each_match(
        &self,
        line: &str,
        whole_word: bool,
        visit: impl FnMut((usize, usize)) -> bool,
    ) {
        self.for_each_match_inner(line, whole_word, None, visit);
    }

    /// Returns `false` if cancelled via `cancel`.
    pub(super) fn for_each_match_cancellable(
        &self,
        line: &str,
        whole_word: bool,
        cancel: &AtomicBool,
        visit: impl FnMut((usize, usize)) -> bool,
    ) -> bool {
        self.for_each_match_inner(line, whole_word, Some(cancel), visit)
    }

    fn for_each_match_inner(
        &self,
        line: &str,
        whole_word: bool,
        cancel: Option<&AtomicBool>,
        mut visit: impl FnMut((usize, usize)) -> bool,
    ) -> bool {
        let is_cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
        if is_cancelled() {
            return false;
        }
        // A match that is not a whole word is passed over, but the next
        // search still resumes after it.
        let mut report = |(start, end)| {
            if whole_word && !has_word_boundaries(line, start, end) {
                return true;
            }
            visit((start, end))
        };
        if let Some(pattern) = &self.pattern {
            // An empty match replaces nothing and finds nothing.
            for found in pattern.find_iter(line) {
                if is_cancelled() {
                    return false;
                }
                if found.is_empty() {
                    continue;
                }
                if !report((found.start(), found.end())) {
                    return true;
                }
            }
        } else if self.case_sensitive {
            let mut offset = 0;
            while let Some(start) = self.exact.find(&line.as_bytes()[offset..]) {
                if is_cancelled() {
                    return false;
                }
                let start = offset + start;
                offset = start + self.exact.needle().len();
                if !report((start, offset)) {
                    return true;
                }
            }
        } else if self.ascii && line.is_ascii() {
            // An ASCII line holds no special character, so ASCII folding
            // gives what full lowercasing gives.
            return ascii_folded_matches_inner(
                line.as_bytes(),
                &self.folded,
                FOLD_WINDOW_BYTES,
                cancel,
                report,
            );
        } else {
            return unicode_folded_matches_inner(
                line,
                &self.folded,
                FOLD_WINDOW_BYTES,
                cancel,
                report,
            );
        }
        !is_cancelled()
    }

    #[cfg(test)]
    pub(super) fn line_matches(&self, line: &str, whole_word: bool) -> Vec<(usize, usize)> {
        let mut matches = Vec::new();
        self.for_each_match(line, whole_word, |range| {
            matches.push(range);
            true
        });
        matches
    }

    /// False only when no line can hold a match; true is only a maybe.
    pub(super) fn file_may_match(&self, content: &str) -> bool {
        let bytes = content.as_bytes();
        if let Some(pattern) = &self.pattern {
            return pattern.is_match(content);
        }
        if self.case_sensitive {
            return self.exact.find(bytes).is_some();
        }
        if !self.ascii {
            return true;
        }
        let needle_len = self.folded.needle().len();
        if needle_len == 0 {
            return true;
        }
        with_fold_scratch(|buffer| {
            let mut offset = 0;
            while offset < content.len() {
                let core_end = ceil_char_boundary(content, offset + FOLD_WINDOW_BYTES);
                let window_end =
                    ceil_char_boundary(content, core_end + needle_len.saturating_sub(1));
                let chunk = &bytes[offset..window_end];
                if !chunk.is_ascii()
                    && self
                        .specials
                        .iter()
                        .any(|special| special.find(chunk).is_some())
                {
                    return true;
                }
                buffer.clear();
                #[cfg(test)]
                tests::record_folded_bytes(window_end - offset);
                buffer.extend(chunk.iter().map(u8::to_ascii_lowercase));
                if self.folded.find(buffer).is_some() {
                    return true;
                }
                offset = core_end;
            }
            false
        })
    }
}

/// `needle` is ASCII-lowercase; reports matches until `report` returns false.
#[cfg_attr(not(test), expect(dead_code, reason = "called by literal_match tests"))]
fn ascii_folded_matches(
    haystack: &[u8],
    needle: &Finder<'_>,
    window: usize,
    report: impl FnMut((usize, usize)) -> bool,
) {
    ascii_folded_matches_inner(haystack, needle, window, None, report);
}

fn ascii_folded_matches_inner(
    haystack: &[u8],
    needle: &Finder<'_>,
    window: usize,
    cancel: Option<&AtomicBool>,
    mut report: impl FnMut((usize, usize)) -> bool,
) -> bool {
    let needle_len = needle.needle().len();
    with_fold_scratch(|buffer| {
        let mut offset = 0;
        while offset < haystack.len() {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return false;
            }
            let core_end = (offset + window).min(haystack.len());
            let window_end = (core_end + needle_len.saturating_sub(1)).min(haystack.len());
            buffer.clear();
            #[cfg(test)]
            tests::record_folded_bytes(window_end - offset);
            buffer.extend(
                haystack[offset..window_end]
                    .iter()
                    .map(u8::to_ascii_lowercase),
            );
            let mut next = core_end;
            let mut from = 0;
            while let Some(found) = needle.find(&buffer[from..]) {
                let start = offset + from + found;
                // A match starting past the core is the next window's.
                if start >= core_end {
                    break;
                }
                let end = start + needle_len;
                if !report((start, end)) {
                    return true;
                }
                from = end - offset;
                next = next.max(end);
            }
            offset = next;
        }
        true
    })
}

/// This is what lowercasing the rest of the line after each match and
/// searching it gives, one window at a time.
#[cfg_attr(not(test), expect(dead_code, reason = "called by literal_match tests"))]
fn unicode_folded_matches(
    line: &str,
    needle: &Finder<'_>,
    window: usize,
    report: impl FnMut((usize, usize)) -> bool,
) {
    unicode_folded_matches_inner(line, needle, window, None, report);
}

fn unicode_folded_matches_inner(
    line: &str,
    needle: &Finder<'_>,
    window: usize,
    cancel: Option<&AtomicBool>,
    mut report: impl FnMut((usize, usize)) -> bool,
) -> bool {
    let needle_len = needle.needle().len();
    // A match folds from at most one character per byte of the needle, plus
    // the one it may start inside, each at most four bytes long.
    let reach = 4 * (needle_len + 1);
    with_unicode_scratch(|folded, origin| {
        let mut offset = 0;
        while offset < line.len() {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return false;
            }
            let core_end = ceil_char_boundary(line, offset + window);
            let window_end = ceil_char_boundary(line, core_end + reach);
            folded.clear();
            origin.clear();
            #[cfg(test)]
            tests::record_folded_bytes(window_end - offset);
            for (start, character) in line[offset..window_end].char_indices() {
                let start = offset + start;
                let end = start + character.len_utf8();
                for folded_character in character.to_lowercase() {
                    let mut encoded = [0; 4];
                    let encoded = folded_character.encode_utf8(&mut encoded);
                    folded.extend_from_slice(encoded.as_bytes());
                    origin.extend(std::iter::repeat_n((start, end), encoded.len()));
                }
            }
            let mut next = core_end;
            let mut from = 0;
            while let Some(found) = needle.find(&folded[from..]) {
                let folded_start = from + found;
                let start = origin[folded_start].0;
                if start >= core_end {
                    break;
                }
                let end = origin[folded_start + needle_len - 1].1;
                if !report((start, end)) {
                    return true;
                }
                next = next.max(end);
                // Resume after the whole last character, as the search of the
                // rest of the line would.
                from = folded_start + needle_len;
                while origin.get(from).is_some_and(|&(start, _)| start < end) {
                    from += 1;
                }
            }
            offset = next;
        }
        true
    })
}

fn ceil_char_boundary(text: &str, index: usize) -> usize {
    (index.min(text.len())..=text.len())
        .find(|&candidate| text.is_char_boundary(candidate))
        .unwrap_or(text.len())
}

pub(super) fn has_word_boundaries(line: &str, start: usize, end: usize) -> bool {
    let before_is_word = line[..start]
        .chars()
        .next_back()
        .is_some_and(is_word_character);
    let after_is_word = line[end..].chars().next().is_some_and(is_word_character);
    !before_is_word && !after_is_word
}

fn is_word_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

#[cfg(test)]
mod tests;

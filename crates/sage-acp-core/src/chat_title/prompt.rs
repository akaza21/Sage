use crate::session_title::{is_line_break, title_line};
use sage_core::text::clip_utf8;
use unicode_segmentation::UnicodeSegmentation;

const PREFIX_BYTES: usize = 4096;
const TITLE_CHARS: usize = 50;
const TITLE_WORDS: usize = 6;
const FILLERS: &[&str] = &[
    "please",
    "can you",
    "could you",
    "can we",
    "could we",
    "would we",
    "should we",
    "help me",
    "I want you to",
    "let's",
];
const CONNECTORS: &[&str] = &[
    "and", "or", "to", "for", "with", "in", "on", "at", "of", "from", "by", "a", "an", "the",
    "before", "our", "my", "your", "their", "its", "his", "her", "this", "that", "these", "those",
    "can", "could", "would", "will", "should", "is", "are", "was", "were", "do", "does", "did",
    "please", "just",
];

fn trailing_punctuation(value: char) -> bool {
    matches!(value, '?' | '!' | '.' | ',' | ':' | ';' | '…')
}

pub fn prompt_title(text: &str) -> Option<String> {
    let end = clip_utf8(text, PREFIX_BYTES).len();
    let (line, prefix_truncated) =
        text[..end]
            .split_inclusive(is_line_break)
            .find_map(|segment| {
                title_line(segment, PREFIX_BYTES)
                    .map(|line| (line, end < text.len() && !segment.ends_with(is_line_break)))
            })?;
    let normalized = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut content = normalized.trim_end_matches(trailing_punctuation);
    let mut stripped = false;
    while let Some(rest) = FILLERS.iter().find_map(|filler| {
        let prefix = content.get(..filler.len())?;
        let rest = &content[filler.len()..];
        (prefix.eq_ignore_ascii_case(filler) && (rest.is_empty() || rest.starts_with(' ')))
            .then(|| rest.trim_start())
    }) {
        content = rest;
        stripped = true;
    }
    let first = content.split_whitespace().next()?;
    let content = if stripped && first.chars().all(char::is_lowercase) {
        let mut characters = content.chars();
        format!(
            "{}{}",
            characters.next()?.to_uppercase(),
            characters.as_str()
        )
    } else {
        content.to_owned()
    };
    let mut words = content.split_whitespace().peekable();
    let several = words.clone().nth(1).is_some();
    let skipped = words
        .next_if(|word| several && word.chars().count() > TITLE_CHARS)
        .is_some();
    let first = words.peek().copied().unwrap_or_default();
    let (mut title, left_out) = fitting_words(words);
    if title.is_empty() {
        for grapheme in first.graphemes(true) {
            if !fits(&title, grapheme) {
                break;
            }
            title.push_str(grapheme);
        }
    }
    let truncated = prefix_truncated || skipped || left_out;
    if truncated {
        title = trim_unbalanced_word_start_openers(&title);
    }
    let mut title = title.trim_end_matches(trailing_punctuation);
    while truncated
        && let Some(last) = title.split_whitespace().next_back()
        && CONNECTORS
            .iter()
            .any(|connector| last.eq_ignore_ascii_case(connector))
    {
        title = title[..title.len() - last.len()]
            .trim_end()
            .trim_end_matches(trailing_punctuation);
    }
    super::canonical_chat_title(title).ok()
}

/// Trims an unclosed opening delimiter introduced at a word start (`"`, `'`, `` ` ``,
/// `(`, `[`, `{`) when a prompt title was truncated mid-span. In-word apostrophes
/// (`don't`, `Pi's`) and balanced inline backticks (`` `cargo test` ``) are untouched.
pub(super) fn fitting_words<'a>(words: impl Iterator<Item = &'a str>) -> (String, bool) {
    let mut title = String::new();
    for (index, word) in words.enumerate() {
        let separator = if index == 0 { "" } else { " " };
        if index == TITLE_WORDS || !fits(&title, &format!("{separator}{word}")) {
            return (title, true);
        }
        title.push_str(separator);
        title.push_str(word);
    }
    (title, false)
}

fn fits(title: &str, more: &str) -> bool {
    title.chars().count() + more.chars().count() <= TITLE_CHARS
        && title.len() + more.len() <= super::MAX_CHAT_TITLE_BYTES
}

fn trim_unbalanced_word_start_openers(title: &str) -> String {
    let mut result = title.to_owned();
    for (open, close) in [
        ('"', '"'),
        ('\'', '\''),
        ('`', '`'),
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
    ] {
        let mut open_pos: Option<usize> = None;
        let mut depth = 0usize;
        let bytes = result.as_bytes();
        for (idx, ch) in result.char_indices() {
            let at_word_start = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
            if open == close {
                if ch == open {
                    if depth == 0 {
                        if at_word_start {
                            depth = 1;
                            open_pos = Some(idx);
                        }
                    } else {
                        // Ignore in-word apostrophes like `don't` while inside a `'...'` span.
                        let next_is_alnum = result[idx + ch.len_utf8()..]
                            .chars()
                            .next()
                            .is_some_and(char::is_alphanumeric);
                        if !(open == '\'' && !at_word_start && next_is_alnum) {
                            depth = 0;
                            open_pos = None;
                        }
                    }
                }
            } else if ch == open {
                if depth == 0 && at_word_start {
                    open_pos = Some(idx);
                }
                if open_pos.is_some() {
                    depth += 1;
                }
            } else if ch == close && depth > 0 {
                depth -= 1;
                if depth == 0 {
                    open_pos = None;
                }
            }
        }
        if depth > 0
            && let Some(pos) = open_pos
        {
            let before = result[..pos].trim_end();
            if !before.is_empty() {
                result = before.to_owned();
            } else {
                // Entire remaining title starts with an unclosed opener: strip just the opener.
                result = result[pos + open.len_utf8()..].trim_start().to_owned();
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_becomes_a_short_title_without_its_small_talk() {
        for (prompt, expected) in [
            (
                "\n \t\nCould you fix Sage issue #443?\nDetails",
                "Fix Sage issue #443",
            ),
            (
                "I want you to help me check iOS ACP_v2 #443",
                "Check iOS ACP_v2 #443",
            ),
            (
                "Can we create such a swarm for instant titles?",
                "Create such a swarm for instant",
            ),
            (
                "Should we refactor the title scheduler?",
                "Refactor the title scheduler",
            ),
            ("Let's inspect foo::bar and", "Inspect foo::bar and"),
            ("Turn logging on", "Turn logging on"),
            ("请检查 Sage 进度？", "请检查 Sage 进度？"),
            ("Please écrire un résumé Sage", "Écrire un résumé Sage"),
            (
                "Can\u{202e} you please fix\u{7} Sage\u{200b}\tnow?",
                "Fix Sage now",
            ),
            ("\u{feff}\n\u{2028}please check Sage\rLater", "Check Sage"),
            ("Pleaseish is an identifier", "Pleaseish is an identifier"),
            (
                "Fix Sage ACP titles before the next release",
                "Fix Sage ACP titles",
            ),
            (
                "Investigate recurring laptop notifications with logs and traces",
                "Investigate recurring laptop notifications",
            ),
            (
                "Is this a bug btw? Can you quickly check why?",
                "Is this a bug btw",
            ),
            (
                r#"Explain "why does the idle park warn" in logs"#,
                "Explain",
            ),
            (
                "Run `cargo test -p sage-acp-core --lib`",
                "Run `cargo test -p sage-acp-core --lib`",
            ),
            (
                "Why don't Pi's session retries keep workspace edits enabled today?",
                "Why don't Pi's session retries keep",
            ),
        ] {
            let title = prompt_title(prompt);
            assert_eq!(title, Some(format!("Chat: {expected}")), "{prompt:?}");
        }
        for prompt in ["", " \n\t", "Please help me", "let's", "\u{7}\u{202e}"] {
            assert_eq!(prompt_title(prompt), None, "{prompt:?}");
        }
    }

    #[test]
    fn a_title_is_cut_at_whole_characters_and_reads_a_bounded_prefix() {
        for (prompt, expected) in [
            (
                format!("request_{}", "x".repeat(100)),
                format!("request_{}", "x".repeat(42)),
            ),
            ("é".repeat(100), "é".repeat(50)),
            ("🙂".repeat(100), "🙂".repeat(32)),
            ("e\u{301}".repeat(30), "e\u{301}".repeat(25)),
            (
                format!("\n{}Fix Sage with logs", " ".repeat(4082)),
                "Fix Sage".to_owned(),
            ),
            (
                format!("{} fix Codex floor version policy", "x".repeat(60)),
                "fix Codex floor version policy".to_owned(),
            ),
        ] {
            assert_eq!(prompt_title(&prompt), Some(format!("Chat: {expected}")));
        }
        assert_eq!(prompt_title(&format!("{}Fix Sage", " ".repeat(4096))), None);
        assert_eq!(
            prompt_title(&format!("{}é\nFix Sage", " ".repeat(4095))),
            None
        );
    }
}

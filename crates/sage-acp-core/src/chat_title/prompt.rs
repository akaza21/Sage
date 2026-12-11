use crate::session_title::{is_line_break, title_line};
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
    let mut end = text.len().min(PREFIX_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let (line, prefix_truncated) =
        text[..end]
            .split_inclusive(is_line_break)
            .find_map(|segment| {
                title_line(segment, PREFIX_BYTES)
                    .map(|line| (line, end < text.len() && !segment.ends_with(is_line_break)))
            })?;
    let normalized = line
        .split_whitespace()
        .fold(String::new(), |mut text, word| {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
            text
        });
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
    let mut title = String::new();
    let mut characters = 0;
    let mut truncated = prefix_truncated;
    let words: Vec<&str> = content.split_whitespace().collect();
    let start_index = if words.len() > 1 && words[0].chars().count() > TITLE_CHARS {
        truncated = true;
        1
    } else {
        0
    };
    for (index, word) in words[start_index..].iter().copied().enumerate() {
        if index == TITLE_WORDS {
            truncated = true;
            break;
        }
        let separator = usize::from(!title.is_empty());
        if characters + separator + word.chars().count() <= TITLE_CHARS
            && title.len() + separator + word.len() <= super::MAX_CHAT_TITLE_BYTES
        {
            if separator != 0 {
                title.push(' ');
            }
            title.push_str(word);
            characters += separator + word.chars().count();
        } else {
            truncated = true;
            if title.is_empty() {
                for grapheme in word.graphemes(true) {
                    let count = grapheme.chars().count();
                    if characters + count > TITLE_CHARS
                        || title.len() + grapheme.len() > super::MAX_CHAT_TITLE_BYTES
                    {
                        break;
                    }
                    title.push_str(grapheme);
                    characters += count;
                }
            }
            break;
        }
    }
    let cleaned = if truncated {
        trim_unbalanced_word_start_openers(&title)
    } else {
        title.clone()
    };
    let mut title = cleaned.trim_end_matches(trailing_punctuation);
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
    fn removes_conversational_prefixes_without_losing_the_request() {
        for (prompt, expected) in [
            (
                "Can you please check Sage Claude progress?",
                "Chat: Check Sage Claude progress",
            ),
            (
                "Please help me diagnose the recurring laptop pop-up…",
                "Chat: Diagnose the recurring laptop pop-up",
            ),
            (
                "\n \t\nCould you fix Sage issue #443?\nDetails",
                "Chat: Fix Sage issue #443",
            ),
            (
                "I want you to help me check iOS ACP_v2 #443",
                "Chat: Check iOS ACP_v2 #443",
            ),
            ("Can we create such a swarm?", "Chat: Create such a swarm"),
            (
                "Can we create such a swarm for instant titles?",
                "Chat: Create such a swarm for instant",
            ),
            (
                "Could we please fix the sidebar layout?",
                "Chat: Fix the sidebar layout",
            ),
            (
                "Would we benefit from local caching?",
                "Chat: Benefit from local caching",
            ),
            (
                "Should we refactor the title scheduler?",
                "Chat: Refactor the title scheduler",
            ),
            ("Let's inspect foo::bar and", "Chat: Inspect foo::bar and"),
            ("Turn logging on", "Chat: Turn logging on"),
            ("Explain bitwise OR", "Chat: Explain bitwise OR"),
            (
                "Check what happened before",
                "Chat: Check what happened before",
            ),
        ] {
            assert_eq!(
                prompt_title(prompt).as_deref(),
                Some(expected),
                "{prompt:?}"
            );
        }
    }

    #[test]
    fn preserves_names_identifiers_unicode_and_filtered_text() {
        for (prompt, expected) in [
            ("Please iOS ACP_v2 #443", "Chat: iOS ACP_v2 #443"),
            ("请检查 Sage 进度？", "Chat: 请检查 Sage 进度？"),
            (
                "Please écrire un résumé Sage",
                "Chat: Écrire un résumé Sage",
            ),
            (
                "Can\u{202e} you please fix\u{7} Sage\u{200b}\tnow?",
                "Chat: Fix Sage now",
            ),
            (
                "\u{feff}\n\u{2028}please check Sage\rLater",
                "Chat: Check Sage",
            ),
            (
                "Pleaseish is an identifier",
                "Chat: Pleaseish is an identifier",
            ),
            (
                "Investigate request_0123456789abcdef failure",
                "Chat: Investigate request_0123456789abcdef failure",
            ),
        ] {
            assert_eq!(
                prompt_title(prompt).as_deref(),
                Some(expected),
                "{prompt:?}"
            );
        }
        for prompt in [
            "",
            " \n\t",
            "Please help me",
            "Can you please?!",
            "let's",
            "I want you to",
            "\u{7}\u{202e}",
        ] {
            assert_eq!(prompt_title(prompt), None, "{prompt:?}");
        }
    }

    #[test]
    fn bounds_prefix_words_characters_and_utf8_bytes() {
        assert_eq!(
            prompt_title("Fix Sage ACP title fallback handling today"),
            Some("Chat: Fix Sage ACP title fallback handling".into())
        );
        assert_eq!(
            prompt_title("Fix Sage ACP titles before the next release"),
            Some("Chat: Fix Sage ACP titles".into())
        );
        assert_eq!(
            prompt_title("Investigate recurring laptop notifications with logs and traces"),
            Some("Chat: Investigate recurring laptop notifications".into())
        );
        let long_identifier = format!("request_{}", "x".repeat(100));
        assert_eq!(
            prompt_title(&long_identifier),
            Some(format!("Chat: request_{}", "x".repeat(42)))
        );
        assert_eq!(
            prompt_title(&"é".repeat(100)),
            Some(format!("Chat: {}", "é".repeat(50)))
        );
        assert_eq!(
            prompt_title(&"🙂".repeat(100)),
            Some(format!("Chat: {}", "🙂".repeat(32)))
        );
        assert_eq!(
            prompt_title(&"e\u{301}".repeat(30)),
            Some(format!("Chat: {}", "e\u{301}".repeat(25)))
        );
        assert_eq!(prompt_title(&format!("{}Fix Sage", " ".repeat(4096))), None);
        assert_eq!(
            prompt_title(&format!("\n{}Fix Sage with logs", " ".repeat(4082))),
            Some("Chat: Fix Sage".into())
        );
        assert_eq!(
            prompt_title(&format!("\nTurn logging on\n{}", "x".repeat(4096))),
            Some("Chat: Turn logging on".into())
        );
        assert_eq!(
            prompt_title("Can you run a sec audit on our Sage App right now?"),
            Some("Chat: Run a sec audit".into())
        );
        assert_eq!(
            prompt_title("Is this a bug btw? Can you quickly check why?"),
            Some("Chat: Is this a bug btw".into())
        );
        assert_eq!(
            prompt_title(&format!("{}é\nFix Sage", " ".repeat(4095))),
            None
        );
        // Unbalanced quotes/openers trimmed on truncation; balanced backticks and
        // in-word apostrophes (`don't`, `Pi's`) stay untouched.
        assert_eq!(
            prompt_title(r#"Explain "why does the idle park warn" in logs"#),
            Some("Chat: Explain".into())
        );
        assert_eq!(
            prompt_title("Run `cargo test -p sage-acp-core --lib`"),
            Some("Chat: Run `cargo test -p sage-acp-core --lib`".into())
        );
        assert_eq!(
            prompt_title("Why don't Pi's session retries keep workspace edits enabled today?"),
            Some("Chat: Why don't Pi's session retries keep".into())
        );
        let leading_overlong = format!("{} fix Codex floor version policy", "x".repeat(60));
        assert_eq!(
            prompt_title(&leading_overlong),
            Some("Chat: fix Codex floor version policy".into())
        );
    }
}

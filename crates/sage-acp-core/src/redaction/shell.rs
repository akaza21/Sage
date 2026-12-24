use thiserror::Error;

#[derive(Debug)]
pub(crate) struct ShellToken {
    pub start: usize,
    pub end: usize,
    pub cooked: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum ShellTokenError {
    #[error("unsupported shell heredoc or here-string")]
    UnsupportedHeredoc,
    #[error("unterminated shell quote or escape")]
    UnterminatedToken,
}

pub(crate) fn shell_tokens(input: &str) -> Result<Vec<ShellToken>, ShellTokenError> {
    scan_tokens(input, false)
}

pub(crate) fn card_tokens(input: &str) -> Result<Vec<ShellToken>, ShellTokenError> {
    scan_tokens(input, true)
}

fn scan_tokens(input: &str, for_card: bool) -> Result<Vec<ShellToken>, ShellTokenError> {
    let mut tokens = Vec::new();
    let mut start = None;
    let mut cooked = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut in_comment = false;
    let mut had_single_quotes = false;
    for (index, ch) in input.char_indices() {
        in_comment = ch != '\n'
            && (in_comment || (for_card && ch == '#' && quote.is_none() && start.is_none()));
        if escaped {
            cooked.push(ch);
            escaped = false;
            continue;
        }
        let rest = &input[index..];
        let opens_here_text = (!for_card && rest.starts_with("<<"))
            || ["@'", "@\""].into_iter().any(|open| {
                rest.strip_prefix(open).is_some_and(|text| {
                    !for_card || !text.trim_start_matches(' ').starts_with('\n')
                })
            });
        if quote.is_none() && !in_comment && opens_here_text {
            return Err(ShellTokenError::UnsupportedHeredoc);
        }
        let escapes = if in_comment {
            false
        } else if ch == '\\' {
            let next_after = input[index + ch.len_utf8()..].chars().next();
            let is_win_path_sep = quote.is_none()
                && !matches!(next_after, Some('"' | '\'' | '`' | '\n' | '\r'))
                && is_windows_path_backslash(input, index, start, next_after);
            !is_win_path_sep
                && quote != Some('\'')
                && (quote != Some('"')
                    || input[index + 1..].starts_with(['"', '\\', '$', '\x60', '\n', '\r']))
        } else {
            ch == '\x60' && quote != Some('\'')
        };
        if escapes {
            start.get_or_insert(index);
            escaped = true;
            continue;
        }
        if let Some(open) = quote {
            if ch == open {
                quote = None;
            } else {
                cooked.push(ch);
            }
            continue;
        }
        let is_lone_apostrophe = for_card
            && ch == '\''
            && !had_single_quotes
            && input[..index].ends_with(char::is_alphabetic)
            && input[index + 1..].starts_with(char::is_alphabetic)
            && !input[index + 1..].contains('\'')
            && !start.is_some_and(|begin| input[begin..index].contains(['-', '=', ':']));
        if matches!(ch, '\'' | '"') && !in_comment && !is_lone_apostrophe {
            had_single_quotes |= ch == '\'';
            start.get_or_insert(index);
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if let Some(begin) = start.take() {
                tokens.push(ShellToken {
                    start: begin,
                    end: index,
                    cooked: std::mem::take(&mut cooked),
                });
            }
        } else {
            start.get_or_insert(index);
            cooked.push(ch);
        }
    }
    if quote.is_some() || escaped {
        return Err(ShellTokenError::UnterminatedToken);
    }
    if let Some(begin) = start {
        tokens.push(ShellToken {
            start: begin,
            end: input.len(),
            cooked,
        });
    }
    Ok(tokens)
}

fn is_windows_path_backslash(
    input: &str,
    index: usize,
    start: Option<usize>,
    next_after: Option<char>,
) -> bool {
    let Some(begin) = start else {
        return input[index..].starts_with("\\\\");
    };
    let bytes = input.as_bytes();
    if is_windows_path_token(&bytes[begin..]) {
        return true;
    }
    if token_has_posix_escaped_space(&bytes[begin..]) {
        return false;
    }
    let prefix = &bytes[begin..index];
    let path_prefix = !prefix.is_empty()
        && prefix
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'\\' | b':'));
    path_prefix
        && (next_after.is_none()
            || next_after
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '*')))
}

fn token_has_posix_escaped_space(rest: &[u8]) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let b = rest[i];
        if b == b'\\' {
            if let Some(&next) = rest.get(i + 1) {
                if next.is_ascii_whitespace() {
                    return true;
                }
                i += 2;
                continue;
            }
            return false;
        }
        if b.is_ascii_whitespace() {
            return false;
        }
        i += 1;
    }
    false
}

fn is_windows_path_token(bytes: &[u8]) -> bool {
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || bytes.starts_with(b"\\\\")
        || bytes.starts_with(b".\\")
        || bytes.starts_with(b"..\\")
}

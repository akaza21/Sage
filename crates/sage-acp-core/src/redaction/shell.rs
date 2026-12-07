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
    let mut tokens = Vec::new();
    let mut start = None;
    let mut cooked = String::new();
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in input.char_indices() {
        if escaped {
            cooked.push(ch);
            escaped = false;
            continue;
        }
        if quote.is_none()
            && (input[index..].starts_with("<<")
                || input[index..].starts_with("@'")
                || input[index..].starts_with("@\""))
        {
            return Err(ShellTokenError::UnsupportedHeredoc);
        }
        let escapes = if ch == '\\' {
            quote != Some('\'')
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
        if ch == '\'' || ch == '"' {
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

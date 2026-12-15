//! Shell command wrapper-stripping, quote-aware segment splitting, and tokenization (`W1`).

pub fn unwrap_shell_command(command: &str) -> String {
    let mut current = command.trim();
    for _ in 0..3 {
        let Some(inner) = strip_shell_wrapper(current) else {
            break;
        };
        let inner = inner.trim();
        current = if (inner.starts_with('"') && inner.ends_with('"') && inner.len() >= 2)
            || (inner.starts_with('\'') && inner.ends_with('\'') && inner.len() >= 2)
        {
            &inner[1..inner.len() - 1]
        } else {
            inner
        };
    }
    current
        .replace("2>&1", " ")
        .replace("2>/dev/null", " ")
        .replace("2> /dev/null", " ")
        .replace(">/dev/null", " ")
        .replace("2>NUL", " ")
        .replace("2>nul", " ")
        .replace("2>$null", " ")
}

fn strip_shell_wrapper(input: &str) -> Option<&str> {
    let (exe, rest) = split_first_shell_token(input)?;
    let bin = exe
        .trim_matches(['"', '\''])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(exe)
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE")
        .to_ascii_lowercase();
    let rest = rest.trim_start();
    match bin.as_str() {
        "bash" | "sh" => strip_flag_prefix(rest, &["-lc", "-c"]),
        "cmd" => strip_flag_prefix_ci(rest, &["/c"]),
        "powershell" | "pwsh" => {
            let after_noprofile = strip_flag_prefix_ci(rest, &["-noprofile"]).unwrap_or(rest);
            strip_flag_prefix_ci(after_noprofile.trim_start(), &["-command", "-c"])
        }
        _ => None,
    }
}

fn split_first_shell_token(input: &str) -> Option<(&str, &str)> {
    let s = input.trim_start();
    let &first = s.as_bytes().first()?;
    if first == b'"' || first == b'\'' {
        let end = s[1..].find(first as char)? + 2;
        let rest = &s[end..];
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        Some((&s[..end], rest))
    } else {
        let end = s.find(char::is_whitespace)?;
        Some((&s[..end], &s[end..]))
    }
}

fn strip_flag_prefix<'a>(rest: &'a str, flags: &[&str]) -> Option<&'a str> {
    for &f in flags {
        if let Some(after) = rest.strip_prefix(f)
            && after.starts_with(char::is_whitespace)
        {
            return Some(after.trim_start());
        }
    }
    None
}

fn strip_flag_prefix_ci<'a>(rest: &'a str, flags: &[&str]) -> Option<&'a str> {
    for &f in flags {
        if rest.len() > f.len()
            && rest.is_char_boundary(f.len())
            && rest[..f.len()].eq_ignore_ascii_case(f)
            && rest[f.len()..].starts_with(char::is_whitespace)
        {
            return Some(rest[f.len()..].trim_start());
        }
    }
    None
}

pub(super) fn split_segments_quote_aware(input: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
                cur.push(ch);
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    cur.push(ch);
                }
                '|' | ';' | '&' => out.push(std::mem::take(&mut cur)),
                _ => cur.push(ch),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    out.push(cur);
    Some(out)
}

pub(super) fn tokenize_segment(seg: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    for ch in seg.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                _ => {
                    cur.push(ch);
                    in_token = true;
                }
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_token {
        tokens.push(cur);
    }
    Some(tokens)
}

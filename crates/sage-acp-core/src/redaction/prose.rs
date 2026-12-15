use super::{
    paths::{PathContext, PathMode},
    secrets::{REDACTED, SecretContext, append},
};
use sage_acp_protocol::contract::ContractError;
use std::borrow::Cow;

/// How prose shows absolute paths. Messages show them as written, with the
/// home folder shortened to `~`; tool content keeps them private like command
/// output does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProsePaths {
    Shown,
    Redacted,
}

pub(super) fn redact_prose(
    field: &'static str,
    input: &str,
    maximum_output: usize,
    path_display: ProsePaths,
) -> Result<String, ContractError> {
    Ok(redact_prose_settling(field, input, maximum_output, path_display)?.text)
}

pub(crate) struct RedactedProse {
    pub text: String,
    /// A bounded scan omitted a suffix, rather than just replacing secrets.
    pub truncated: bool,
    /// Nothing at the end waits for text after it: no key, flag or header for
    /// a value, no open quote and no home folder name that may go on.
    pub settled: bool,
}

pub(super) fn redact_prose_settling(
    field: &'static str,
    input: &str,
    maximum_output: usize,
    path_display: ProsePaths,
) -> Result<RedactedProse, ContractError> {
    let input = if path_display == ProsePaths::Redacted {
        shorten_harness_plan_paths(input)
    } else {
        Cow::Borrowed(input)
    };
    let (text, settled, truncated) =
        redact_secrets(field, input.as_ref(), maximum_output, path_display)?;
    let shortened = super::home::HomePrefix::current()
        .filter(|_| path_display == ProsePaths::Shown)
        .and_then(|home| match home.shorten(&text) {
            Cow::Owned(shortened) => Some(shortened),
            Cow::Borrowed(_) => None,
        });
    let text = shortened.unwrap_or(text);
    Ok(RedactedProse {
        text,
        settled,
        truncated,
    })
}

/// Shortens non-traversal harness internal plan paths (e.g. `C:\Users\<me>\.claude\plans\a.md`
/// or `/home/<me>/.claude/plans/a.md`) to `~/.claude/plans/a.md` so tool output never leaks the
/// local user name and never mangles the harness's own plan path into `[redacted]`.
fn shorten_harness_plan_paths(input: &str) -> Cow<'_, str> {
    const MARKERS: [&str; 2] = [r"\.claude\plans\", "/.claude/plans/"];
    let lower = input.to_ascii_lowercase();
    if !MARKERS.iter().any(|m| lower.contains(m)) {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut changed = false;
    while cursor < input.len() {
        let rest = &input[cursor..];
        let (body, ws) = super::next_token(rest, false);
        let tok_end = cursor + body.len();
        let trimmed = body.trim_matches(['"', '\'', '`', '(', ')', ',', ';']);
        let lead = body.find(trimmed).unwrap_or(0);
        let tail_start = lead + trimmed.len();
        let norm = trimmed.replace('\\', "/");
        let norm_lower = norm.to_ascii_lowercase();
        if let Some(pos) = norm_lower.find("/.claude/plans/")
            && !norm.contains("..")
            && !norm[pos..].contains(['@', '?'])
            && (norm.starts_with('/')
                || (norm.len() >= 3
                    && norm.as_bytes()[0].is_ascii_alphabetic()
                    && norm.as_bytes()[1] == b':'
                    && norm.as_bytes()[2] == b'/'))
        {
            changed = true;
            out.push_str(&body[..lead]);
            out.push('~');
            out.push_str(&norm[pos..]);
            out.push_str(&body[tail_start..]);
        } else {
            out.push_str(body);
        }
        out.push_str(ws);
        cursor = tok_end + ws.len();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(input)
    }
}

fn redact_secrets(
    field: &'static str,
    input: &str,
    maximum_output: usize,
    path_display: ProsePaths,
) -> Result<(String, bool, bool), ContractError> {
    let pem = super::pem::redact_pem_with_status(input);
    let input = pem.text.as_ref();
    let scanned = super::values::redact_values(field, input, maximum_output, PathMode::Prose)?;
    let input = &scanned.text;
    let mut output = String::new();
    let mut secrets = SecretContext::default();
    let mut value = QuotedValue::default();
    let mut budget = super::values::ValueBudget::default();
    let mut paths = PathContext::default();
    let mut position = 0;
    while position < input.len() {
        let (token_body, whitespace) = super::next_token(
            &input[position..],
            secrets.protects_value() || value.quote.is_some(),
        );
        let mut body = token_body;
        let tail = &input[position + body.len()..];
        let token = &input[position..position + body.len() + whitespace.len()];
        position += token.len();
        let mut quoted_token = false;
        while !body.is_empty() {
            if let Some(suffix) = body
                .strip_prefix(REDACTED)
                .filter(|_| !secrets.protects_value() && value.quote.is_none())
            {
                secrets.finish_value();
                append(&mut output, REDACTED, maximum_output, field)?;
                body = suffix.trim_start_matches([',', ';']);
                append(
                    &mut output,
                    &suffix[..suffix.len() - body.len()],
                    maximum_output,
                    field,
                )?;
                continue;
            }
            let continued = value.quote.is_some();
            let opening = if continued {
                None
            } else {
                secrets.quoted_value_start(body)
            };
            let quoted = continued || opening.is_some();
            quoted_token |= quoted;
            let suffix = if quoted {
                value.suffix(body, opening)
            } else {
                ""
            };
            let prefix = &body[..body.len() - suffix.len()];
            let secret = secrets.redact(prefix, "", continued, PathMode::Prose);
            let path = path_display == ProsePaths::Redacted
                && paths.redact(prefix, "", tail, PathMode::Prose).is_some();
            if !continued {
                let keep_quoted_placeholder = quoted
                    && value.quote.is_none()
                    && opening == Some(0)
                    && suffix
                        .trim_start_matches([',', ';', '}', ']', ')'])
                        .is_empty();
                let replacement = if secret || path || (quoted && !keep_quoted_placeholder) {
                    REDACTED
                } else {
                    prefix
                };
                append(&mut output, replacement, maximum_output, field)?;
            }
            if quoted && value.quote.is_none() {
                secrets.finish_value();
            }
            body = suffix.trim_start_matches([',', ';']);
            append(
                &mut output,
                &suffix[..suffix.len() - body.len()],
                maximum_output,
                field,
            )?;
        }
        secrets.redact("", whitespace, false, PathMode::Prose);
        paths.end_span(token);
        if !whitespace.is_empty() {
            value.escaped = false;
        }
        if (value.quote.is_some() || quoted_token) && budget.exhausted(token_body, whitespace) {
            append(
                &mut output,
                super::values::SECRET_LIMIT,
                maximum_output,
                field,
            )?;
            return Ok((output, false, true));
        }
        if value.quote.is_none() {
            budget = super::values::ValueBudget::default();
            append(&mut output, whitespace, maximum_output, field)?;
        }
    }
    if scanned.exhausted {
        append(
            &mut output,
            super::values::SECRET_LIMIT,
            maximum_output,
            field,
        )?;
    }
    let settled =
        !scanned.exhausted && secrets.settled() && value.quote.is_none() && paths.settled();
    Ok((output, settled, scanned.exhausted || pem.truncated))
}

#[derive(Default)]
struct QuotedValue {
    quote: Option<char>,
    escaped: bool,
}

impl QuotedValue {
    fn suffix<'a>(&mut self, body: &'a str, opening: Option<usize>) -> &'a str {
        let value = if let Some(opening) = opening {
            self.quote = Some(char::from(body.as_bytes()[opening]));
            &body[opening + 1..]
        } else {
            body
        };
        for (index, character) in value.char_indices() {
            if self.escaped {
                self.escaped = false;
            } else if Some(character) == self.quote {
                self.quote = None;
                return &value[index + character.len_utf8()..];
            } else if character == '\\' && self.quote != Some('\'') {
                self.escaped = true;
            }
        }
        ""
    }
}

/// Literals that routinely appear as schema types or placeholders in assistant
/// prose JSON examples (e.g. `"token": null`, `"auth": true`, `"token": "<token>"`).
pub(super) fn is_non_secret_prose_literal(value: &str) -> bool {
    let trimmed = value.trim();
    if matches!(
        trimmed,
        "true" | "false" | "null" | "undefined" | "\"\"" | "''"
    ) {
        return true;
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        });
    let Some(inner) = unquoted else {
        return false;
    };
    if inner.is_empty()
        || matches!(
            inner,
            "..." | "string" | "number" | "boolean" | "object" | "array" | "null"
        )
    {
        return true;
    }
    inner.starts_with('<')
        && inner.ends_with('>')
        && inner.len() <= 48
        && !inner.contains(char::is_whitespace)
        && !super::tokens::contains_token(inner)
}

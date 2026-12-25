use std::cell::LazyCell;

use super::set_aside::{names_secret, reads_secret};
use crate::redaction::text::{
    Mode,
    credentials::{
        assigned_auth_marker, attached_short_value, auth_continuation, auth_marker, contains_token,
        has_userinfo, inline_auth, is_sensitive_prose_flag, sensitive_assignment, sensitive_flag,
        sensitive_header, sensitive_header_name, sensitive_key,
    },
    secrets::{PasswordCliContext, ends_command},
    shell::ShellToken,
};

pub(super) fn redact_tokens(input: &str, tokens: Vec<ShellToken>) -> String {
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut redact_next = false;
    let mut header_name_waiting = false;
    let mut sensitive_key_waiting = false;
    let mut password_cli_context = PasswordCliContext::None;
    let mut here_string = false;
    let reads_secret = LazyCell::new(|| reads_secret(input));
    for token in tokens {
        let gap = &input[cursor..token.start];
        output.push_str(gap);
        let cooked = token.cooked.as_str();
        if gap.contains('\n') || matches!(cooked, ";" | "&&" | "||" | "|" | "&") {
            password_cli_context = PasswordCliContext::None;
        }
        let here_text = if std::mem::take(&mut here_string) {
            Some(cooked)
        } else {
            cooked.split_once("<<<").map(|(_, text)| text)
        };
        here_string = here_text.is_some_and(str::is_empty);
        let here_secret =
            here_text.is_some_and(|text| names_secret(text) || (!text.is_empty() && *reads_secret));
        if here_string || cooked == "\n" || (redact_next && cooked == "<") {
            output.push_str(&input[token.start..token.end]);
            cursor = token.end;
            continue;
        }
        let lower = cooked.to_ascii_lowercase();
        let header =
            sensitive_header(&lower, Mode::Permission) || (header_name_waiting && lower == ":");
        let spaced_assignment = sensitive_key_waiting && cooked == "=";
        let auth_marker = auth_marker(&lower, Mode::Permission);
        let inline_auth = inline_auth(&lower);
        let assigned = cooked.split_once('=').is_some_and(|(key, value)| {
            sensitive_assignment(key, '=', value) || sensitive_flag(key)
        });
        let attached =
            attached_short_value(cooked) || password_cli_context.has_attached_password(cooked);
        let separated_flag = password_cli_context.is_short_password_flag(cooked)
            || (is_sensitive_prose_flag(cooked)
                && !password_cli_context.is_plain_user_flag(cooked));
        let known_secret = contains_token(cooked) || has_userinfo(cooked);
        let redact = redact_next
            || header
            || assigned
            || attached
            || inline_auth
            || known_secret
            || here_secret;
        output.push_str(if redact {
            "[redacted]"
        } else {
            &input[token.start..token.end]
        });
        password_cli_context.advance(cooked);
        if ends_command(&input[token.start..token.end]) {
            password_cli_context = PasswordCliContext::None;
        }
        redact_next = (separated_flag && !assigned)
            || auth_marker
            || (header && lower.ends_with(':'))
            || (assigned && assigned_auth_marker(&lower, Mode::Permission))
            || spaced_assignment;
        if redact && auth_continuation(&lower, Mode::Permission) {
            redact_next = true;
        }
        header_name_waiting = sensitive_header_name(&lower, Mode::Permission);
        sensitive_key_waiting = sensitive_key(cooked) || sensitive_flag(cooked);
        cursor = token.end;
    }
    output.push_str(&input[cursor..]);
    output
}

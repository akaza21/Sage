use std::{collections::HashMap, path::Path, sync::LazyLock};

use regex::{Captures, Regex};

use super::exact::{is_forbidden_path_word, is_sensitive_path_segment};
use super::token_redaction::last_command_start;
use super::{CommandSummaryError, MAX_COMMAND_BYTES};
use crate::redaction::text::{
    Mode,
    credentials::{contains_token, sensitive_header, sensitive_key},
    redact_complete_arguments,
    secrets::REDACTED,
};

const USER_FLAGS: [&str; 3] = ["--user", "-u", "-U"];
const LOGIN_CLIS: [&str; 7] = [
    "curl",
    "hurl",
    "wget",
    "lftp",
    "ncftp",
    "smbclient",
    "redis-cli",
];

pub(super) struct SetAside<'a> {
    command: &'a str,
    pieces: Vec<(String, String)>,
}

impl<'a> SetAside<'a> {
    pub(super) fn new(command: &'a str) -> Self {
        Self {
            command,
            pieces: Vec::new(),
        }
    }

    pub(super) fn put(&mut self, exact: &str) -> String {
        if let Some((marker, _)) = self.pieces.iter().find(|(_, piece)| piece == exact) {
            return marker.clone();
        }
        let marker = (self.pieces.len()..)
            .map(|index| format!("sageaside{index}marker"))
            .find(|marker| {
                !self.command.contains(marker.as_str())
                    && self.pieces.iter().all(|(used, _)| used != marker)
            })
            .unwrap_or_default();
        self.pieces.push((marker.clone(), exact.to_owned()));
        marker
    }

    pub(super) fn restore(self, shown: String) -> String {
        self.pieces
            .iter()
            .rev()
            .fold(shown, |shown, (marker, exact)| shown.replace(marker, exact))
    }

    pub(super) fn plain_user_flags(&mut self, command: &str) -> String {
        let mut shown = String::with_capacity(command.len());
        let mut takes_login = false;
        let mut position = 0;
        for chunk in command.split_inclusive(char::is_whitespace) {
            position += chunk.len();
            let word = chunk.trim_end();
            let lower = word.to_ascii_lowercase();
            takes_login |= LOGIN_CLIS.iter().any(|cli| lower.contains(cli));
            let bare = word.trim_start_matches(['"', '\'', '(', '$', '`', '{']);
            let flag = USER_FLAGS.iter().find(|flag| bare.starts_with(**flag));
            match flag {
                Some(flag) if !takes_login && is_plain_user(bare, flag, &command[position..]) => {
                    let start = word.len() - bare.len();
                    shown.push_str(&chunk[..start]);
                    shown.push_str(&self.put(flag));
                    shown.push_str(&chunk[start + flag.len()..]);
                }
                _ => shown.push_str(chunk),
            }
            let line_goes_on = is_line_continuation(word);
            if word.ends_with(';')
                || matches!(word, "&&" | "||" | "|" | "&")
                || (chunk.ends_with('\n') && !line_goes_on && !word.is_empty())
            {
                takes_login = false;
            }
        }
        shown
    }

    pub(super) fn here_texts(
        &mut self,
        command: &str,
        workspace_roots: &[&Path],
    ) -> Result<String, CommandSummaryError> {
        let lines: Vec<&str> = command.split_inclusive('\n').collect();
        let last_lines: HashMap<&str, usize> = lines
            .iter()
            .enumerate()
            .map(|(index, line)| (closing_word(line), index))
            .collect();
        let mut shown = String::with_capacity(command.len());
        let mut index = 0;
        while let Some(line) = lines.get(index) {
            shown.push_str(line);
            index += 1;
            for (opened_at, closing) in here_text_openings(line) {
                if last_lines.get(closing).is_none_or(|last| *last < index) {
                    if closing.bytes().all(|byte| byte.is_ascii_digit()) {
                        continue;
                    }
                    return Err(CommandSummaryError::Hidden);
                }
                let length = lines[index..]
                    .iter()
                    .take_while(|line| closing_word(line) != closing)
                    .count();
                let body = lines[index..index + length].concat();
                let closing_line = lines[index + length];
                let command_start = last_command_start(&line[..opened_at]);
                if !body.trim().is_empty() {
                    let secret = reads_secret(&line[command_start..]) || reads_secret(closing_line);
                    let body = shown_here_text(&body, secret, workspace_roots);
                    shown.push_str(&self.put(&body));
                    shown.push('\n');
                }
                shown.push_str(closing_line);
                index += length + 1;
            }
        }
        Ok(shown)
    }
}

fn is_line_continuation(word: &str) -> bool {
    word.ends_with(['\\', '`', '^'])
}

fn is_plain_user(word: &str, flag: &str, rest: &str) -> bool {
    let attached = &word[flag.len()..];
    if flag == "--user" && attached.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '-')
    {
        return false;
    }
    let value = if attached.trim_matches(['"', '\'']).is_empty() {
        rest.split_whitespace()
            .find(|word| !matches!(*word, "\\" | "`" | "^"))
            .unwrap_or_default()
    } else {
        attached
    };
    let is_id_pair = value
        .split(':')
        .all(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
    is_id_pair || !(value.contains([':', '%', '=']) || contains_token(value))
}

fn closing_word(line: &str) -> &str {
    let word = line.trim_end_matches(['\n', ' ']).trim_start_matches('\t');
    ["'@", "\"@"]
        .into_iter()
        .find(|closing| word.starts_with(closing))
        .unwrap_or(word)
}

fn here_text_openings(line: &str) -> Vec<(usize, &str)> {
    static HEREDOC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:^|[^<])(<<)-?[ \t]*(?:'([^'\n]+)'|"([^"\n]+)"|\\?([^\s;|&<>()'"`$\\]+))"#)
            .expect("valid heredoc pattern")
    });
    let closing = |found: Captures<'_>| {
        let word = (2..=4).find_map(|group| found.get(group))?;
        Some((found.get(1)?.start(), &line[word.range()]))
    };
    let opened = line.trim_end();
    let powershell = [("@'", "'@"), ("@\"", "\"@")]
        .into_iter()
        .find_map(|(open, close)| Some((opened.strip_suffix(open)?.len(), close)));
    HEREDOC
        .captures_iter(line)
        .filter_map(closing)
        .chain(powershell)
        .collect()
}

fn shown_here_text(body: &str, secret: bool, workspace_roots: &[&Path]) -> String {
    if secret || is_lone_word(body) {
        return REDACTED.to_owned();
    }
    let visible: String = body
        .split_inclusive('\n')
        .map(without_secret_line)
        .collect::<String>()
        .split_inclusive(char::is_whitespace)
        .map(|chunk| {
            let word = chunk.trim_end();
            if is_forbidden_path_word(word, workspace_roots) {
                format!("{REDACTED}{}", &chunk[word.len()..])
            } else {
                chunk.to_owned()
            }
        })
        .collect();
    redact_complete_arguments("permissionCommand", &visible, MAX_COMMAND_BYTES)
        .map_or_else(|_| REDACTED.to_owned(), |shown| shown.trim_end().to_owned())
}

fn without_secret_line(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let secret_start = ["identified by ", "password '"]
        .into_iter()
        .find_map(|words| Some(lower.find(words)? + words.trim_end_matches('\'').len()))
        .or_else(|| {
            let header = lower.trim_start_matches(|ch: char| !ch.is_ascii_alphanumeric());
            sensitive_header(header, Mode::Permission)
                .then(|| Some(lower.len() - header.len() + header.find(':')? + 1))?
        });
    match secret_start {
        Some(start) => format!("{}{REDACTED}\n", &line[..start]),
        None => line.to_owned(),
    }
}

pub(super) fn is_lone_word(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && !text.contains(|ch: char| ch.is_whitespace() || ch == '$')
}

pub(super) fn reads_secret(command: &str) -> bool {
    let unquoted = command
        .split(['"', '\''])
        .enumerate()
        .filter(|(index, piece)| index % 2 == 0 || !piece.contains(char::is_whitespace));
    let words: Vec<&str> = unquoted
        .flat_map(|(_, piece)| piece.split_whitespace())
        .map(|word| word.trim_matches(['(', ')', '`', ';', ',', '|', '&', '<', '>', '$']))
        .collect();
    let has_sudo = words.contains(&"sudo");
    words.iter().any(|word| {
        let is_short_flag = word.starts_with('-') && !word.starts_with("--");
        word.split(['/', '\\']).any(is_sensitive_path_segment)
            || (has_sudo && is_short_flag && word.contains('S'))
            || (!matches!(*word, "-p" | "-P")
                && (word.starts_with('-') || !word.contains(['.', '/', '\\']))
                && sensitive_key(word))
    })
}

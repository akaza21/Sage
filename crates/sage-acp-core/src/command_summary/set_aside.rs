use std::{
    borrow::Cow, cell::LazyCell, collections::HashMap, ops::RangeInclusive, path::Path,
    sync::LazyLock,
};

use regex::{Captures, Regex};

use super::path_check::{is_forbidden_path_word, is_sensitive_path_segment};
use super::{CommandSummaryError, MAX_COMMAND_BYTES};
use crate::prompt_secrets::is_secret;
use crate::redaction::text::{
    credentials::sensitive_key, redact_complete_arguments, secrets::REDACTED,
};

const SEPARATORS: [char; 5] = ['(', '`', ';', '|', '&'];
const PLAIN_USER_CLIS: [&str; 13] = [
    "date",
    "diff",
    "docker",
    "git",
    "id",
    "journalctl",
    "mktemp",
    "pip",
    "podman",
    "ps",
    "python",
    "sort",
    "systemctl",
];
const LOGIN_READERS: [&str; 10] = [
    "chpasswd",
    "cryptsetup",
    "ftp",
    "htpasswd",
    "kinit",
    "lftp",
    "login",
    "smbclient",
    "su",
    "telnet",
];
const SEARCH_TOOLS: [&str; 8] = [
    "awk",
    "findstr",
    "grep",
    "jq",
    "rg",
    "sed",
    "select-string",
    "yq",
];
const PROSE_WORDS: [&str; 5] = ["auth", "key", "p", "pass", "session"];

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
        let mut program = String::new();
        let mut rest = command;
        for chunk in command.split_inclusive(char::is_whitespace) {
            let word = chunk.trim_end();
            let core = word.trim_end_matches(SEPARATORS);
            let bare = core.rsplit(SEPARATORS).next().unwrap_or(core);
            let bare = bare.trim_start_matches(['"', '\'', '{']);
            if core.contains(SEPARATORS) {
                program.clear();
            }
            let flag = match bare {
                "--user" => bare,
                _ if bare.starts_with("-u") || bare.starts_with("-U") => &bare[..2],
                _ => "",
            };
            let start = core.len() - bare.len();
            if !flag.is_empty()
                && PLAIN_USER_CLIS.contains(&program.as_str())
                && !is_login(&rest[start + flag.len()..])
            {
                shown.push_str(&chunk[..start]);
                shown.push_str(&self.put(flag));
                shown.push_str(&chunk[start + flag.len()..]);
            } else {
                shown.push_str(chunk);
            }
            rest = &rest[chunk.len()..];
            if program.is_empty() && !bare.contains('=') {
                program = program_name(bare);
            }
            let line_goes_on = word.ends_with(['\\', '`', '^']);
            if !line_goes_on && (chunk.ends_with('\n') || word.ends_with(SEPARATORS)) {
                program.clear();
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
            for closing in here_text_closings(line) {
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
                if !body.trim().is_empty() {
                    shown.push_str(&self.put(&body));
                    shown.push('\n');
                }
                shown.push_str(lines[index + length]);
                index += length + 1;
            }
        }
        let is_secret = !self.pieces.is_empty() && reads_secret(&shown);
        for (_, body) in &mut self.pieces {
            *body = shown_here_text(body, is_secret, workspace_roots);
        }
        Ok(shown)
    }
}

fn is_login(after_flag: &str) -> bool {
    let (mut quote, mut escaped) = (None, false);
    let value: String = after_flag
        .trim_start_matches(|ch: char| ch.is_whitespace() || "\\`^".contains(ch))
        .chars()
        .take_while(|&ch| {
            let ends = ch.is_whitespace() && quote.is_none() && !escaped;
            escaped = ch == '\\' && !escaped;
            if quote == Some(ch) {
                quote = None;
            } else if quote.is_none() && matches!(ch, '"' | '\'') {
                quote = Some(ch);
            }
            !ends
        })
        .filter(|ch| !matches!(ch, '"' | '\''))
        .collect();
    value.contains(':') && value.contains(|ch: char| ch != ':' && !ch.is_ascii_digit())
}

fn program_name(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.trim_matches(['"', '\'', ';']).to_ascii_lowercase();
    name.trim_end_matches(".exe")
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .to_owned()
}

fn closing_word(line: &str) -> &str {
    let word = line.trim_end_matches(['\n', ' ']).trim_start_matches('\t');
    ["'@", "\"@"]
        .into_iter()
        .find(|closing| word.starts_with(closing))
        .unwrap_or(word)
}

fn here_text_closings(line: &str) -> Vec<&str> {
    static HEREDOC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:^|[^<])<<-?[ \t]*(?:'([^'\n]+)'|"([^"\n]+)"|\\?([^\s;|&<>()'"`$\\]+))"#)
            .expect("valid heredoc pattern")
    });
    let closing = |found: Captures<'_>| {
        let word = (1..=3).find_map(|group| found.get(group))?;
        Some(&line[word.range()])
    };
    let opened = line.trim_end();
    let powershell = [("@'", "'@"), ("@\"", "\"@")]
        .into_iter()
        .find_map(|(open, close)| opened.ends_with(open).then_some(close));
    HEREDOC
        .captures_iter(line)
        .filter_map(closing)
        .chain(powershell)
        .collect()
}

fn shown_here_text(body: &str, is_secret: bool, workspace_roots: &[&Path]) -> String {
    let mut words = body.split_whitespace();
    if is_secret
        || names_secret(body)
        || words.any(|word| is_forbidden_path_word(word, workspace_roots))
    {
        return REDACTED.to_owned();
    }
    redact_complete_arguments("permissionCommand", body, MAX_COMMAND_BYTES)
        .map_or_else(|_| REDACTED.to_owned(), |shown| shown.trim_end().to_owned())
}

pub(super) fn names_secret(text: &str) -> bool {
    let is_lone_word = text.split_whitespace().nth(1).is_none() && !text.contains('$');
    let is_label = |line: &str, word: &str| {
        line.match_indices([':', '=']).any(|(at, _)| {
            let before = line[..at].trim_end_matches(['"', '\'', ' ']);
            before.ends_with(word)
        })
    };
    let names = |line: &str| {
        let words = line.split(|ch: char| !ch.is_ascii_alphanumeric() && !"_-.".contains(ch));
        let mut words = words.filter(|word| !word.is_empty()).enumerate();
        words.any(|(index, word)| {
            let lower = word.trim_end_matches('.').to_ascii_lowercase();
            let is_prose =
                index > 0 && PROSE_WORDS.contains(&lower.as_str()) && !is_label(line, word);
            !is_prose && sensitive_key(&lower)
        })
    };
    !text.trim().is_empty()
        && (is_lone_word
            || text.to_ascii_lowercase().contains("identified by")
            || text.lines().any(names))
}

pub fn hide_piped_secrets(command: &str) -> Cow<'_, str> {
    static PIPED_TEXT: LazyLock<Regex> = LazyLock::new(|| {
        let quoted = r#"'[^']*'|"(?:[^"\\]|\\.)*""#;
        let word = format!(r#"(?:{quoted}|\\.|`\n|>&|[^|;&\n'"\\])"#);
        let echo = r#"(?:^|[\s;&|(`'"{/\\])(?:echo|printf|write-output|write-host)[ \t]+"#;
        let literal = r#"(?:^|[;&|(\n]|["'])\s*"#;
        Regex::new(&format!(
            r"(?is)(?:({echo})({word}+?)|({literal})({quoted}))(\s*;?\s*[)}}]?\s*\|)"
        ))
        .expect("valid piped text pattern")
    });
    let secret_readers = LazyCell::new(|| secret_readers(command));
    PIPED_TEXT.replace_all(command, |found: &Captures<'_>| {
        let part = |group| found.get(group).map_or("", |part| part.as_str());
        let end = found.get(0).map_or(0, |whole| whole.end());
        let text = [part(2), part(4)].concat();
        let next = secret_readers.partition_point(|line| *line.end() < end);
        let into_secret = secret_readers
            .get(next)
            .is_some_and(|line| line.contains(&end));
        if names_no_text(&text) || command[end..].starts_with('|') || !into_secret {
            return part(0).to_owned();
        }
        [part(1), part(3), REDACTED, part(5)].concat()
    })
}

fn names_no_text(text: &str) -> bool {
    let is_variable = |word: &str| {
        word.strip_prefix('$').is_some_and(|name| {
            let name = name.strip_prefix("env:").unwrap_or(name);
            let name = name.trim_start_matches('{').trim_end_matches('}');
            name.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
    };
    let quotes = ['"', '\'', '\\'];
    text.trim_start_matches(quotes).starts_with("$(")
        || text.split_whitespace().all(|word| {
            let word = word.trim_matches(quotes);
            is_variable(word) || ["-n", "-e", "-ne", "-en", "%s", r"%s\n"].contains(&word)
        })
}

fn secret_readers(command: &str) -> Vec<RangeInclusive<usize>> {
    static LINE_GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\\`]\n|\|&?(?:[ \t\r\n]|[\\`]\n)*").expect("valid continued line pattern")
    });
    let joined = LINE_GOES_ON.replace_all(command, |found: &Captures<'_>| {
        let pipe = if found[0].starts_with('|') { "|" } else { "" };
        format!("{pipe:<width$}", width = found[0].len())
    });
    let mut readers = Vec::new();
    let mut line_start = 0;
    for line in joined.split([';', '&', '\n']) {
        let mut start = line_start;
        let mut last = None;
        for part in line.split('|') {
            let program = part.split_whitespace().next().unwrap_or_default();
            if !SEARCH_TOOLS.contains(&&*program_name(program)) && reads_secret(part) {
                last = Some(start);
            }
            start += part.len() + 1;
        }
        readers.extend(last.map(|last| line_start..=last));
        line_start += line.len() + 1;
    }
    readers
}

pub(super) fn reads_secret(command: &str) -> bool {
    let words: Vec<&str> = command
        .split(|ch: char| ch.is_whitespace() || "()`;,|&<>$'\"@=".contains(ch))
        .filter(|word| !word.is_empty())
        .collect();
    let runs = |names: &[&str]| {
        words
            .iter()
            .any(|word| names.contains(&&*program_name(word)))
    };
    let (has_sudo, has_curl) = (runs(&["sudo"]), runs(&["curl"]));
    runs(&LOGIN_READERS)
        || words.iter().any(|word| {
            let is_short_flag = word.starts_with('-') && !word.starts_with("--");
            word.split(['/', '\\'])
                .any(|name| is_sensitive_path_segment(name) || is_secret(name, false))
                || (has_sudo && (*word == "--stdin" || is_short_flag && word.contains('S')))
                || (has_curl && (*word == "--config" || is_short_flag && word.contains('K')))
                || (!matches!(*word, "-p" | "-P")
                    && (word.starts_with('-') || !word.contains(['.', '/', '\\']))
                    && sensitive_key(word))
        })
}

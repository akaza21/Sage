use std::collections::VecDeque;

use sage_core::text::clip_chars;
use serde::Serialize;
use serde_json::Value;

const LAST_WORDS_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeDiagnostic {
    pub observed_bytes: u64,
    pub truncated: bool,
}

/// A bounded, structured child-stderr observation. It intentionally exposes
/// nothing for unstructured stderr, which can contain arbitrary secrets.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SafeStderrDiagnostic {
    pub method: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    json_rpc: bool,
}

impl SafeStderrDiagnostic {
    /// The harness's JSON-RPC error message. A sanitized plain-text stderr
    /// line stays a native diagnostic and is never handed out for storage.
    pub fn json_rpc_error_message(&self) -> Option<&str> {
        self.json_rpc
            .then_some(self.error_message.as_deref())
            .flatten()
    }
}

/// Retains bounded child stderr for native diagnostics only. Sinks receive
/// either its length/truncation summary or a strictly structured, sanitized
/// JSON-RPC error diagnostic. Only an agent that ended before it could take a
/// message is quoted, sanitized and shortened (`last_words`).
pub struct StderrRing {
    bytes: VecDeque<u8>,
    byte_limit: usize,
    line_limit: usize,
    line_bytes: usize,
    observed_bytes: u64,
    truncated: bool,
    /// The oldest retained bytes continue a line whose start was evicted.
    partial_front: bool,
    /// Bytes ever retained; the stream offset just past the newest byte.
    retained_total: u64,
    /// Stream offset of the line being ingested.
    line_start: u64,
    /// Stream offsets of retained lines that lost bytes past the line limit.
    /// Entries leave as their lines are evicted: at most one per retained line.
    truncated_lines: VecDeque<u64>,
}

impl StderrRing {
    pub fn new(byte_limit: usize, line_limit: usize) -> Self {
        Self {
            bytes: VecDeque::new(),
            byte_limit,
            line_limit,
            line_bytes: 0,
            observed_bytes: 0,
            truncated: false,
            partial_front: false,
            retained_total: 0,
            line_start: 0,
            truncated_lines: VecDeque::new(),
        }
    }

    pub fn ingest(&mut self, input: &[u8]) {
        self.observed_bytes = self.observed_bytes.saturating_add(input.len() as u64);
        for line in input.split_inclusive(|byte| *byte == b'\n') {
            let text = line.strip_suffix(b"\n").unwrap_or(line);
            let kept = &text[..text.len().min(self.line_limit - self.line_bytes)];
            self.line_bytes += kept.len();
            self.retain(kept);
            if kept.len() < text.len() {
                self.truncated = true;
                if self.truncated_lines.back() != Some(&self.line_start) {
                    self.truncated_lines.push_back(self.line_start);
                }
            }
            if text.len() < line.len() {
                self.retain(b"\n");
                self.line_start = self.retained_total;
                self.line_bytes = 0;
            }
        }
    }

    fn retain(&mut self, kept: &[u8]) {
        if self.byte_limit == 0 {
            self.truncated |= !kept.is_empty();
            return;
        }
        self.bytes.extend(kept);
        self.retained_total = self.retained_total.saturating_add(kept.len() as u64);
        let excess = self.bytes.len().saturating_sub(self.byte_limit);
        if let Some(evicted) = self.bytes.drain(..excess).next_back() {
            self.partial_front = evicted != b'\n';
            self.truncated = true;
        }
        let front = self.front_offset();
        while self
            .truncated_lines
            .front()
            .is_some_and(|start| *start < front)
        {
            self.truncated_lines.pop_front();
        }
    }

    fn front_offset(&self) -> u64 {
        self.retained_total.saturating_sub(self.bytes.len() as u64)
    }

    pub fn safe_summary(&self) -> SafeDiagnostic {
        SafeDiagnostic {
            observed_bytes: self.observed_bytes,
            truncated: self.truncated,
        }
    }

    /// The stream position a later read can be scoped to, such as the start
    /// of a turn on a harness that serves several turns.
    pub fn watermark(&self) -> u64 {
        self.retained_total
    }

    pub fn safe_diagnostic(&self) -> SafeStderrDiagnostic {
        self.safe_diagnostic_since(0)
    }

    fn whole_lines<'a>(&'a self, bytes: &'a [u8]) -> impl Iterator<Item = (u64, &'a [u8])> {
        let front = self.front_offset();
        let mut end = self.retained_total;
        let lines = bytes.rsplit(|byte| *byte == b'\n').map(move |line| {
            let start = end - line.len() as u64;
            end = start.saturating_sub(1);
            (start, line)
        });
        lines.filter(move |(start, _)| {
            !(self.partial_front && *start == front) && !self.truncated_lines.contains(start)
        })
    }

    pub(crate) fn last_words(&self) -> Option<String> {
        if let Some(error) = self.safe_diagnostic().json_rpc_error_message() {
            return Some(clip_chars(&without_person(error), LAST_WORDS_CHARS, "…"));
        }
        let bytes = self.bytes.iter().copied().collect::<Vec<_>>();
        let mut told: Vec<_> = self.whole_lines(&bytes).map(|(_, line)| line).collect();
        let retained = told.len();
        told.retain(|line| !line.contains(&0));
        told.reverse();
        let is_whole = !self.truncated && told.len() == retained;
        let told = String::from_utf8_lossy(&told.join(&b'\n'))
            .replace(|c: char| c.is_control() && c != '\n', " ");
        let told = sanitize_diagnostic_text(&told);
        let lines = told.lines().rev().map(str::trim).filter(|line| {
            !line.is_empty() && !line.starts_with(['{', '}', ']', '"']) && !line.starts_with("at ")
        });
        let is_error = |line: &&str| line.to_ascii_lowercase().contains("error");
        let latest = lines.clone().next().filter(|_| is_whole);
        let shown = lines.clone().find(is_error).or(latest)?;
        Some(clip_chars(&without_person(shown), LAST_WORDS_CHARS, "…"))
    }

    /// The latest complete JSON-RPC error record that began at or after
    /// `watermark` wins: a harness writes its error after any startup log
    /// and may report more than one. A line cut by ring eviction or by the
    /// line limit is never read as a record.
    pub(crate) fn safe_diagnostic_since(&self, watermark: u64) -> SafeStderrDiagnostic {
        let bytes = self.bytes.iter().copied().collect::<Vec<_>>();
        let record = self
            .whole_lines(&bytes)
            .take_while(|(start, _)| *start >= watermark)
            .find_map(|(_, line)| json_rpc_diagnostic(line));
        record.unwrap_or_else(|| {
            let message = std::str::from_utf8(&bytes).ok();
            message
                .filter(|message| message.len() <= 1024)
                .map(|message| SafeStderrDiagnostic {
                    error_code: Some("child-stderr".to_owned()),
                    error_message: Some(sanitize_diagnostic_text(message)),
                    ..Default::default()
                })
                .unwrap_or_default()
        })
    }
}

/// Hides e-mail addresses, and what a path with spaces leaves after `[path]`.
fn without_person(line: &str) -> String {
    let mut parts = line.split("[path]");
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for rest in parts {
        let quote = shown
            .chars()
            .next_back()
            .filter(|c| matches!(c, '"' | '\'' | '`'));
        let ends = |c: char| match quote {
            Some(quote) => c == quote,
            None => matches!(c, '"' | '\'' | '`' | ':' | ',' | ';' | ')'),
        };
        let mut found = rest.match_indices(ends);
        let end = found.find(|(at, sign)| {
            let after = rest[at + sign.len()..].chars().next();
            !after.is_some_and(char::is_alphanumeric)
        });
        shown.push_str("[path]");
        shown.push_str(&rest[end.map_or(rest.len(), |(at, _)| at)..]);
    }
    let words = shown.split(' ');
    let words = words.map(|word| if has_email(word) { "[redacted]" } else { word });
    words.collect::<Vec<_>>().join(" ")
}

fn has_email(word: &str) -> bool {
    word.match_indices('@').any(|(at, _)| {
        let domain = &word[at + 1..];
        let end = domain.find(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '.'));
        let domain = domain[..end.unwrap_or(domain.len())].trim_end_matches('.');
        let ending = domain.rsplit_once('.').map(|(_, ending)| ending);
        at > 0 && ending.is_some_and(|ending| ending.chars().any(char::is_alphabetic))
    })
}

/// Admits only a JSON-RPC 2.0 error envelope: `"jsonrpc":"2.0"`, a response
/// `id` (number, string or null) or a `method` name, and an error with an
/// integer code and a string message. Any other structured log, however it
/// names its fields, stays an unstructured native diagnostic.
fn json_rpc_diagnostic(record: &[u8]) -> Option<SafeStderrDiagnostic> {
    let value = serde_json::from_slice::<Value>(record).ok()?;
    let object = value.as_object()?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return None;
    }
    let method = match object.get("method") {
        None => None,
        Some(Value::String(method)) => Some(method),
        Some(_) => return None,
    };
    let id_shaped = match object.get("id") {
        None => false,
        Some(Value::Number(_) | Value::String(_) | Value::Null) => true,
        Some(_) => return None,
    };
    if !id_shaped && method.is_none() {
        return None;
    }
    let error = object.get("error").and_then(Value::as_object)?;
    let code = error.get("code").and_then(Value::as_i64)?;
    let message = error.get("message").and_then(Value::as_str)?;
    Some(SafeStderrDiagnostic {
        method: method
            .filter(|method| method.len() <= 128)
            .map(String::to_owned),
        error_code: Some(code.to_string()),
        error_message: Some(message)
            .filter(|message| message.len() <= 1024)
            .map(sanitize_diagnostic_text),
        json_rpc: true,
    })
}

mod diagnostic;
pub(crate) mod text;
pub use diagnostic::sanitize_diagnostic_text;

#[cfg(test)]
mod tests;

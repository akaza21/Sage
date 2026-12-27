use std::time::Duration;

use sage_core::{limits::DIFF_SIDE_BYTES_MAX, text::clip_utf8};
use similar::TextDiff;

use crate::command_summary::escape_hidden_format;
use crate::prompt_secrets::is_secret;
use crate::redaction::text::{neutralized, redact_complete_arguments};

const SHOWN_BYTES: usize = 16_384;
const STORED_BYTES: usize = 49_152;
const SHOWN_LINES: usize = 300;
const LINE_BYTES: usize = 400;
const DIFF_TIME: Duration = Duration::from_millis(100);

pub fn push_pending_change(text: &mut String, path: &str, old: &str, new: &str) {
    let sides = without_secrets(old).zip(without_secrets(new));
    let patch = sides.map(|(shown_old, shown_new)| {
        let patch = TextDiff::configure()
            .timeout(DIFF_TIME)
            .diff_lines(&shown_old, &shown_new)
            .unified_diff()
            .missing_newline_hint(false)
            .to_string();
        if patch.is_empty() && old != new {
            return "@@\n … only text that Sage hides would change".to_owned();
        }
        patch
    });
    push_lines(text, path, patch);
    push_zeros_note(text, &[old, new]);
}

pub fn push_pending_patch(text: &mut String, path: &str, patch: &str) {
    let spaced: String = patch
        .split_inclusive('\n')
        .map(|line| match line.split_at_checked(1) {
            Some((sign @ (" " | "+" | "-"), rest)) => format!("{sign} {rest}"),
            _ => line.to_owned(),
        })
        .collect();
    let shown = without_secrets(&spaced).map(|shown| {
        let lines = shown.lines().map(|line| {
            let unspaced = [" ", "+", "-"].iter().find_map(|sign| {
                let rest = line.strip_prefix(sign)?.strip_prefix(' ')?;
                Some(format!("{sign}{rest}\n"))
            });
            unspaced.unwrap_or_else(|| format!("{line}\n"))
        });
        lines.collect()
    });
    push_lines(text, path, shown);
    push_zeros_note(text, &[patch]);
}

fn push_zeros_note(text: &mut String, parts: &[&str]) {
    if parts.iter().any(|part| part.contains('\0')) {
        text.push_str("\n … this change contains zero characters, which are not shown");
    }
}

fn without_secrets(side: &str) -> Option<String> {
    let maximum = 8 * DIFF_SIDE_BYTES_MAX;
    if side.len() > DIFF_SIDE_BYTES_MAX {
        return None;
    }
    let neutral = neutralized(side, false);
    let side = escape_hidden_format(&neutral, maximum).ok()?;
    redact_complete_arguments("permissionSummary", &side, maximum).ok()
}

fn push_lines(text: &mut String, path: &str, patch: Option<String>) {
    let stored = |part: &str| serde_json::to_string(part).map_or(usize::MAX, |json| json.len());
    let names = path.split(['/', '\\']);
    if names
        .into_iter()
        .any(|name| is_secret(name, true) || is_secret(name, false))
    {
        text.push_str("\n[redacted] (this file usually holds secrets)");
        return;
    }
    let shown = patch.map(|patch| shown_lines(&patch));
    match shown.filter(|shown| stored(text).saturating_add(stored(shown)) <= STORED_BYTES) {
        Some(shown) => text.push_str(&shown),
        None => text.push_str("\n … this change is too long to show here"),
    }
}

fn shown_lines(patch: &str) -> String {
    let lines: Vec<&str> = patch
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .skip(1)
        .filter(|line| line.starts_with([' ', '+', '-', '@']))
        .collect();
    let mut shown = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index == SHOWN_LINES || shown.len() + LINE_BYTES > SHOWN_BYTES {
            let left = lines.len() - index;
            shown.push_str(&format!("\n … {left} more lines are not shown here"));
            break;
        }
        let line = if line.starts_with('@') { " …" } else { line };
        let cut = clip_utf8(line, LINE_BYTES);
        let more = if cut.len() < line.len() { "…" } else { "" };
        shown.push_str(&format!("\n{cut}{more}"));
    }
    shown
}

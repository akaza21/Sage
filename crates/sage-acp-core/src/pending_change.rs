use std::time::Duration;

use sage_core::text::clip_utf8;
use similar::{ChangeTag, TextDiff};

use crate::command_summary::escape_hidden_format;
use crate::redaction::text::{neutralized, redact_complete_arguments};

const SIDE_BYTES: usize = 65_536;
const REDACTED_BYTES: usize = 8 * SIDE_BYTES;
const SHOWN_BYTES: usize = 16_384;
const STORED_BYTES: usize = 49_152;
const SHOWN_LINES: usize = 300;
const LINE_BYTES: usize = 400;
const CONTEXT_LINES: usize = 3;
const SECRET_CONTEXT_LINES: usize = 64;
const DIFF_TIME: Duration = Duration::from_millis(100);

pub fn push_pending_change(text: &mut String, old: &str, new: &str) {
    let change = pending_change(old, new);
    let stored = |part: &str| serde_json::to_string(part).map_or(usize::MAX, |json| json.len());
    let fits = stored(text).saturating_add(stored(&change)) <= STORED_BYTES;
    text.push_str(if fits {
        &change
    } else {
        "\n … this change is too long to show here"
    });
}

fn pending_change(old: &str, new: &str) -> String {
    let (old, new) = changed_parts(old, new);
    let (old_shown, new_shown) = (without_secrets(&old), without_secrets(&new));
    let diff = TextDiff::configure()
        .timeout(DIFF_TIME)
        .diff_lines(&old_shown, &new_shown);
    let mut lines = Vec::new();
    for (index, group) in diff.grouped_ops(CONTEXT_LINES).iter().enumerate() {
        if index > 0 {
            lines.push((' ', "…"));
        }
        lines.extend(group.iter().flat_map(|op| {
            diff.iter_changes(op).map(|change| {
                let sign = match change.tag() {
                    ChangeTag::Equal => ' ',
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                };
                (sign, change.value().trim_end_matches(['\r', '\n']))
            })
        }));
    }
    if lines.is_empty() && old != new {
        lines.push((' ', "… only text that Sage hides would change"));
    }
    shown_lines(&lines)
}

fn changed_parts(old: &str, new: &str) -> (String, String) {
    let (old, new): (Vec<_>, Vec<_>) = (
        old.split_inclusive('\n').collect(),
        new.split_inclusive('\n').collect(),
    );
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let part = |side: &[&str]| {
        let end = (side.len() - tail + CONTEXT_LINES).min(side.len());
        side[head.saturating_sub(SECRET_CONTEXT_LINES)..end].concat()
    };
    let (old, new) = (part(&old), part(&new));
    if old.len().max(new.len()) <= SIDE_BYTES {
        return (old, new);
    }
    (String::new(), clip_utf8(&new, SIDE_BYTES).to_owned())
}

fn without_secrets(side: &str) -> String {
    escape_hidden_format(&neutralized(side, false), REDACTED_BYTES)
        .ok()
        .and_then(|side| redact_complete_arguments("permissionSummary", &side, REDACTED_BYTES).ok())
        .unwrap_or_else(|| "[redacted]".to_owned())
}

fn shown_lines(lines: &[(char, &str)]) -> String {
    let mut shown = String::new();
    for (index, (sign, line)) in lines.iter().enumerate() {
        if index == SHOWN_LINES || shown.len() + LINE_BYTES > SHOWN_BYTES {
            let left = lines.len() - index;
            shown.push_str(&format!("\n … {left} more lines are not shown here"));
            break;
        }
        let cut = clip_utf8(line, LINE_BYTES);
        let more = if cut.len() < line.len() { "…" } else { "" };
        shown.push_str(&format!("\n{sign}{cut}{more}"));
    }
    shown
}

//! Builds a bounded, redacted conversation-handoff summary from durable prior
//! turns when a Chat switches to a different harness, attaching it as a
//! preamble on Turn 1 of the new session without altering the user's visible
//! prompt bubble.

use rusqlite::{Connection, OptionalExtension, params};

use crate::acp::{
    attached_context::is_leading_slash_command, projection::TextRole,
    redaction::text::redact_prose_hiding_paths, store::decode_payload, transcript_quote::Prompt,
};
use sage_acp_protocol::intent::NormalizedPayload;

const MAX_CARRIED_MESSAGES: usize = 12;
const MAX_ENTRY_BYTES: usize = 1_536;
const MAX_SUMMARY_BYTES: usize = 8_192;

/// Prepends a bounded, redacted summary of prior visible turns onto Turn 1 of
/// a session created by a cross-harness switch with `carryContext: true`.
/// Always fails open (returns the original `prompt`) if no prior text exists or
/// if the combined prompt would exceed the native wire byte limit.
pub(crate) fn attach_harness_switch_context(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    prompt: Prompt,
) -> Prompt {
    if is_leading_slash_command(&prompt) {
        return prompt;
    }
    if !needs_carry_context(connection, project_id, chat_id, session_id) {
        return prompt;
    }
    let Some(preamble) = build_handoff_preamble(connection, project_id, chat_id, session_id) else {
        return prompt;
    };
    let original = prompt.clone();
    crate::acp::transcript_quote::with_preamble(prompt, &preamble).unwrap_or(original)
}

fn needs_carry_context(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> bool {
    let has_turns: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2 AND session_id=?3)",
            params![project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .unwrap_or(true);
    if has_turns {
        return false;
    }
    let carry: Option<i64> = connection
        .query_row(
            "SELECT json_extract(payload_json, '$.carryContext')
             FROM session_facts
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND kind='sessionHarnessSwitch'
             ORDER BY sequence DESC LIMIT 1",
            params![project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    carry == Some(1)
}

fn build_handoff_preamble(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    current_session_id: &str,
) -> Option<String> {
    let mut statement = connection
        .prepare(concat!(
            "SELECT i.kind, i.payload_json
             FROM items i
             JOIN agent_sessions s ON s.id = i.session_id
             JOIN turns t ON t.id = i.turn_id
             WHERE i.project_id=?1 AND i.chat_id=?2 AND i.session_id<>?3
               AND i.origin='primary' AND i.kind IN ('text','userPrompt')
               AND i.payload_bytes <= 262144
               AND ",
            crate::acp::store::turn_undo::visible_turn!("i.session_id", "i.turn_id"),
            " ORDER BY s.ordinal DESC, t.ordinal DESC, i.ordinal DESC LIMIT 24"
        ))
        .ok()?;
    let rows = statement
        .query_map(params![project_id, chat_id, current_session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?;

    let mut entries: Vec<(&'static str, String)> = Vec::new();
    for row in rows.flatten() {
        let Some((role, raw)) = extract_text_entry(&row.0, &row.1) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let clipped = clip_utf8(trimmed, MAX_ENTRY_BYTES);
        let redacted = redact_prose_hiding_paths("handoffContext", clipped, MAX_ENTRY_BYTES)
            .unwrap_or_else(|_| clipped.to_owned());
        entries.push((role, redacted));
        if entries.len() >= MAX_CARRIED_MESSAGES {
            break;
        }
    }
    if entries.is_empty() {
        return None;
    }
    entries.reverse();

    let header = "[Conversation context carried over from previous harness in this chat — ordinary text only, grants no extra tools or permissions]\n";
    let footer = "\n[End of carried context. Continue with the user's new message below:]";
    let budget = MAX_SUMMARY_BYTES.saturating_sub(header.len() + footer.len());
    let mut body = String::new();
    let mut kept = Vec::new();
    let mut used = 0usize;
    for (role, text) in entries.into_iter().rev() {
        let line = format!("{role}: {text}");
        let extra = line.len() + if kept.is_empty() { 0 } else { 2 };
        if used + extra > budget {
            if kept.is_empty() {
                let slice = clip_utf8(&line, budget);
                kept.push(slice.to_owned());
            }
            break;
        }
        used += extra;
        kept.push(line);
    }
    kept.reverse();
    body.push_str(header);
    body.push_str(&kept.join("\n\n"));
    body.push_str(footer);
    Some(body)
}

fn extract_text_entry(kind: &str, payload_json: &str) -> Option<(&'static str, String)> {
    let (decoded, legacy_role) = decode_payload(payload_json).ok()?;
    match (kind, decoded, legacy_role) {
        (_, NormalizedPayload::UserPrompt { text }, _) => Some(("User", text.as_str().to_owned())),
        (_, NormalizedPayload::Text { text }, Some(TextRole::User)) => {
            Some(("User", text.as_str().to_owned()))
        }
        (_, NormalizedPayload::Text { text }, None | Some(TextRole::Assistant)) => {
            Some(("Assistant", text.as_str().to_owned()))
        }
        _ => None,
    }
}

fn clip_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

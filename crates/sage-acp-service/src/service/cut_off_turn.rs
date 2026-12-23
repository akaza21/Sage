use sage_acp_core::is_leading_slash_command;
use sage_acp_protocol::intent::NormalizedPayload;
use sage_acp_store::{PrepareTurnCommand, TextRole, decode_payload};
use sage_db::database::Database;

use crate::transcript_quote::{Prompt, with_preamble};

const MAX_CARRIED_MESSAGES: usize = 12;
const MAX_CARRIED_BYTES: usize = 8_192;
const MAX_MESSAGE_BYTES: usize = 4_000;
const HEADER: &str = "[Your last answer in this chat was cut off before it finished. This is what was said in it, some of which you may not have received. […] marks a part left out.]";
const STOPPED_HEADER: &str = "[The user sent this while you were giving your last answer and then stopped it. You may not have received it.]";
const FOOTER: &str = "[End of carried context. Continue with the user's new message below:]";

pub(super) fn attach_cut_off_turn(database: &Database, command: &PrepareTurnCommand) -> Prompt {
    let prompt = command.prompt.clone();
    if is_leading_slash_command(&prompt) {
        return prompt;
    }
    let newest_first = sage_acp_store::load_cut_off_turn_texts(
        database,
        &command.session_id,
        command.runtime_epoch,
    )
    .inspect_err(|error| tracing::warn!(?error, "the cut-off turn could not be read"))
    .unwrap_or_default();
    let mut room = MAX_CARRIED_BYTES;
    let mut messages: Vec<String> = newest_first
        .iter()
        .filter_map(|(stopped, payload)| message_line(payload, *stopped))
        .take(MAX_CARRIED_MESSAGES)
        .map_while(|line| {
            room = room.checked_sub(line.len())?;
            Some(line)
        })
        .collect();
    let stopped = newest_first.first().is_some_and(|(stopped, _)| *stopped);
    if !stopped && newest_first.len() < 2 || messages.is_empty() {
        return prompt;
    }
    messages.reverse();
    let header = if stopped { STOPPED_HEADER } else { HEADER };
    let preamble = format!("{header}\n{}\n{FOOTER}", messages.join("\n\n"));
    with_preamble(prompt.clone(), &preamble).unwrap_or(prompt)
}

fn message_line(payload_json: &str, only_sent_during_answer: bool) -> Option<String> {
    let (speaker, text) = match decode_payload(payload_json).ok()? {
        (NormalizedPayload::UserPrompt { text }, _) => ("User", text),
        _ if only_sent_during_answer => return None,
        (NormalizedPayload::Text { text, .. }, Some(TextRole::User)) => ("User", text),
        (NormalizedPayload::Text { text, .. }, _) => ("Assistant", text),
        _ => return None,
    };
    let text = text.as_str().trim();
    if text.is_empty() {
        return None;
    }
    let start = (text.len().saturating_sub(MAX_MESSAGE_BYTES)..text.len())
        .find(|at| text.is_char_boundary(*at))?;
    let mark = if start > 0 { "[…]" } else { "" };
    Some(format!("{speaker}: {mark}{}", &text[start..]))
}

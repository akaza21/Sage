//! Thread summary construction from local or remote chat turns.

use std::collections::HashSet;

use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    AcpChatPage, ItemContent, ItemProjection, ThreadChat, TurnStatus, TurnTerminalReasonProjection,
};
use sage_core::text::clip_utf8;
use sage_host_protocol::id::HostId;
use sage_ui_model::{project_chat_rail_status, transcript_subagents};

use super::row::thread_rail;
use super::{MAX_FILES, MAX_NATIVE_SUBAGENTS, MAX_RESULT_BYTES, ThreadResult, ThreadSummary};
use crate::agent::error_format::{TurnErrorSeverity, format_turn_error_for_turn_state};
use crate::runtime::{BackendRuntime, ThreadSummarySource};
use crate::state::changes::edited_files_in_turns;

pub(super) fn summarize_thread(
    runtime: &BackendRuntime,
    host_id: HostId,
    project_id: &str,
    thread_id: &str,
) -> Result<Option<ThreadSummary>, String> {
    let Some(inputs) = runtime.summarize_thread_for_host(host_id, project_id, thread_id)? else {
        return Ok(None);
    };
    let delegated_subagents = inputs.delegated_subagents;
    let delegated_ids: HashSet<String> = delegated_subagents
        .iter()
        .map(|subagent| subagent.subthread_id.clone())
        .collect();
    match inputs.source {
        ThreadSummarySource::Local(chats) => {
            let turns = || {
                chats
                    .iter()
                    .flat_map(|chat| chat.work.iter().map(Vec::as_slice))
            };
            let mut native_subagents = transcript_subagents(turns(), delegated_ids);
            native_subagents.truncate(MAX_NATIVE_SUBAGENTS);
            let mut changed_files = edited_files_in_turns(turns());
            let changed_file_count = changed_files.len();
            let additions = changed_files.iter().filter_map(|file| file.additions).sum();
            let deletions = changed_files.iter().filter_map(|file| file.deletions).sum();
            changed_files.truncate(MAX_FILES);
            Ok(Some(ThreadSummary {
                rail: thread_rail(chats.iter().map(|chat| &chat.member)),
                started_at: chats
                    .iter()
                    .filter(|chat| !chat.member.subagent)
                    .filter_map(|chat| chat.member.status.latest_turn.as_ref())
                    .map(|turn| turn.created_at)
                    .max(),
                result: end_without_answer(&chats).or_else(|| latest_result(&chats)),
                chat_ids: chats
                    .iter()
                    .map(|chat| chat.member.status.chat_id.as_str().to_owned())
                    .collect(),
                changed_file_count,
                additions,
                deletions,
                changed_files,
                delegated_subagents,
                native_subagents,
            }))
        }
        ThreadSummarySource::Remote(page) => {
            let turns = || page.turns.as_slice().iter().map(|t| t.items.as_slice());
            let mut native_subagents = transcript_subagents(turns(), delegated_ids);
            native_subagents.truncate(MAX_NATIVE_SUBAGENTS);
            let mut changed_files = edited_files_in_turns(turns());
            let changed_file_count = changed_files.len();
            let additions = changed_files.iter().filter_map(|file| file.additions).sum();
            let deletions = changed_files.iter().filter_map(|file| file.deletions).sum();
            changed_files.truncate(MAX_FILES);
            let latest_turn = page.turns.as_slice().first().map(|t| TurnStatus {
                state: t.state,
                updated_at: t.updated_at,
                created_at: t.created_at,
                terminal_at: t.terminal_at,
                sign_in: false,
                background: false,
                interrupted_on_close: false,
                terminal_reason: None,
            });
            let result =
                latest_result_text_in_page(&page).map(|(item, text, failed)| ThreadResult {
                    chat_id: item.chat_id.as_str().to_owned(),
                    text: clip_utf8(text, MAX_RESULT_BYTES).to_owned(),
                    failed,
                    created_at: item.created_at,
                });
            Ok(Some(ThreadSummary {
                rail: latest_turn
                    .as_ref()
                    .map(|turn| project_chat_rail_status(Some(turn))),
                started_at: page.turns.as_slice().iter().map(|t| t.created_at).max(),
                result,
                chat_ids: vec![page.chat_id.as_str().to_owned()],
                changed_file_count,
                additions,
                deletions,
                changed_files,
                delegated_subagents,
                native_subagents,
            }))
        }
    }
}

pub(in crate::state) fn latest_result_text_in_page(
    page: &AcpChatPage,
) -> Option<(&ItemProjection, &str, bool)> {
    let item = page
        .turns
        .as_slice()
        .iter()
        .flat_map(|t| t.items.as_slice())
        .filter(|i| {
            matches!(
                i.content,
                ItemContent::Text { .. } | ItemContent::Error { .. }
            )
        })
        .max_by_key(|item| item.created_at)?;
    match &item.content {
        ItemContent::Text { text, .. } => Some((item, text.as_str().trim(), false)),
        ItemContent::Error { message, .. } => Some((item, message.as_str().trim(), true)),
        _ => None,
    }
}

pub(in crate::state) fn latest_result_text(
    chats: &[ThreadChat],
) -> Option<(&ItemProjection, &str, bool)> {
    let item = chats
        .iter()
        .filter(|chat| !chat.member.subagent)
        .filter_map(|chat| chat.result.as_ref())
        .max_by_key(|item| item.created_at)?;
    match &item.content {
        ItemContent::Text { text, .. } => Some((item, text.as_str().trim(), false)),
        ItemContent::Error { message, .. } => Some((item, message.as_str().trim(), true)),
        _ => None,
    }
}

fn latest_result(chats: &[ThreadChat]) -> Option<ThreadResult> {
    let (item, text, failed) = latest_result_text(chats)?;
    Some(ThreadResult {
        chat_id: item.chat_id.as_str().to_owned(),
        text: clip_utf8(text, MAX_RESULT_BYTES).to_owned(),
        failed,
        created_at: item.created_at,
    })
}

fn end_without_answer(chats: &[ThreadChat]) -> Option<ThreadResult> {
    let ended = |chat: &ThreadChat| {
        let status = &chat.member.status;
        let turn = status.latest_turn.as_ref()?;
        Some((status.chat_id.as_str().to_owned(), turn))
    };
    let main_chats = chats.iter().filter(|chat| !chat.member.subagent);
    let (chat_id, turn) = main_chats
        .filter_map(ended)
        .max_by_key(|(_, turn)| turn.created_at)?;
    let has_answer =
        latest_result_text(chats).is_some_and(|(item, ..)| item.created_at >= turn.created_at);
    if has_answer || !turn.state.is_terminal() || turn.state == TurnState::Completed {
        return None;
    }
    let reason = turn
        .terminal_reason
        .map(|kind| TurnTerminalReasonProjection {
            kind,
            message: None,
            remediation: None,
            resets_at_ms: None,
        });
    let shown = format_turn_error_for_turn_state(Some(turn.state), reason.as_ref(), None, 0, None);
    Some(ThreadResult {
        chat_id,
        text: shown.title,
        failed: shown.severity != TurnErrorSeverity::Interrupted,
        created_at: turn.terminal_at.unwrap_or(turn.updated_at),
    })
}

//! Thread summary construction from local or remote chat turns (`#1397`).

use std::collections::{HashMap, HashSet};

use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    AcpChatPage, ItemContent, ItemProjection, ThreadChat, TurnStatus, TurnTerminalReasonProjection,
};
use sage_core::text::clip_utf8;
use sage_host_protocol::id::HostId;
use sage_ui_model::{ChatRailStatusViewModel, project_chat_rail_status, transcript_subagents};

use super::row::thread_rail;
use super::{MAX_FILES, MAX_NATIVE_SUBAGENTS, MAX_RESULT_BYTES, ThreadResult, ThreadSummary};
use crate::agent_shared::error_format::{
    TurnErrorSeverity, format_turn_error_for_turn_state, without_code,
};
use crate::runtime::{BackendRuntime, ThreadSummaryInputs, ThreadSummarySource};
use crate::state::changes::edited_files_in_turns;

pub(super) fn summarize_thread_sync(
    runtime: &BackendRuntime,
    host_id: HostId,
    project_id: &str,
    thread_id: &str,
    fallback_rail: Option<ChatRailStatusViewModel>,
) -> Result<Option<ThreadSummary>, String> {
    let Some(inputs) = runtime.summarize_thread_for_host(host_id, project_id, thread_id)? else {
        return Ok(None);
    };
    Ok(Some(build_thread_summary(inputs, fallback_rail)))
}

pub(super) async fn summarize_thread_async(
    runtime: &BackendRuntime,
    host_id: HostId,
    project_id: &str,
    thread_id: &str,
    fallback_rail: Option<ChatRailStatusViewModel>,
) -> Result<Option<ThreadSummary>, String> {
    let Some(inputs) = runtime
        .summarize_thread_on_host(host_id, project_id, thread_id)
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(build_thread_summary(inputs, fallback_rail)))
}

fn build_thread_summary(
    inputs: ThreadSummaryInputs,
    fallback_rail: Option<ChatRailStatusViewModel>,
) -> ThreadSummary {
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
            let chat_results = per_chat_results(&chats);
            ThreadSummary {
                rail: thread_rail(chats.iter().map(|chat| &chat.member)),
                started_at: chats
                    .iter()
                    .filter(|chat| !chat.member.subagent)
                    .filter_map(|chat| chat.member.status.latest_turn.as_ref())
                    .map(|turn| turn.created_at)
                    .max(),
                result: end_without_answer(&chats).or_else(|| latest_result(&chats)),
                chat_results,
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
            }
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
            let latest_proj = page
                .turns
                .as_slice()
                .iter()
                .max_by_key(|t| (t.created_at, t.updated_at, t.ordinal));
            let latest_turn = latest_proj.map(|t| {
                let reason = t.terminal_reason.as_ref().map(|r| r.kind);
                TurnStatus {
                    state: t.state,
                    updated_at: t.updated_at,
                    created_at: t.created_at,
                    terminal_at: t.terminal_at,
                    sign_in: t.state == TurnState::Failed
                        && reason
                            == Some(sage_acp_protocol::lifecycle::TurnTerminalReason::AuthRequired),
                    background: false,
                    interrupted_on_close: t.state == TurnState::Failed
                        && reason
                            == Some(sage_acp_protocol::lifecycle::TurnTerminalReason::AppClosed),
                    terminal_reason: reason,
                }
            });
            let result = remote_end_without_answer(&page, latest_proj).or_else(|| {
                latest_result_text_in_page(&page).map(|(item, text, failed)| ThreadResult {
                    chat_id: item.chat_id.as_str().to_owned(),
                    text: clip_utf8(text, MAX_RESULT_BYTES).to_owned(),
                    failed,
                    created_at: item.created_at,
                })
            });
            let mut chat_results = HashMap::new();
            if let Some(res) = &result {
                chat_results.insert(res.chat_id.clone(), res.clone());
            }
            let rail = latest_turn
                .as_ref()
                .map(|turn| project_chat_rail_status(Some(turn)))
                .or(fallback_rail);
            ThreadSummary {
                rail,
                started_at: page.turns.as_slice().iter().map(|t| t.created_at).max(),
                result,
                chat_results,
                chat_ids: vec![page.chat_id.as_str().to_owned()],
                changed_file_count,
                additions,
                deletions,
                changed_files,
                delegated_subagents,
                native_subagents,
            }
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
        ItemContent::Error { message, .. } => Some((item, without_code(message.as_str()), true)),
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
        ItemContent::Error { message, .. } => Some((item, without_code(message.as_str()), true)),
        _ => None,
    }
}

fn per_chat_results(chats: &[ThreadChat]) -> HashMap<String, ThreadResult> {
    let mut out = HashMap::new();
    for chat in chats.iter().filter(|chat| !chat.member.subagent) {
        let Some(item) = chat.result.as_ref() else {
            continue;
        };
        let (text, failed) = match &item.content {
            ItemContent::Text { text, .. } => (text.as_str().trim(), false),
            ItemContent::Error { message, .. } => (without_code(message.as_str()), true),
            _ => continue,
        };
        let chat_id = item.chat_id.as_str().to_owned();
        out.insert(
            chat_id.clone(),
            ThreadResult {
                chat_id,
                text: clip_utf8(text, MAX_RESULT_BYTES).to_owned(),
                failed,
                created_at: item.created_at,
            },
        );
    }
    out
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

fn remote_end_without_answer(
    page: &AcpChatPage,
    latest_turn: Option<&sage_acp_store::TurnProjection>,
) -> Option<ThreadResult> {
    let turn = latest_turn?;
    let has_answer = latest_result_text_in_page(page)
        .is_some_and(|(item, ..)| item.created_at >= turn.created_at);
    if has_answer || !turn.state.is_terminal() || turn.state == TurnState::Completed {
        return None;
    }
    let shown = format_turn_error_for_turn_state(
        Some(turn.state),
        turn.terminal_reason.as_ref(),
        None,
        0,
        None,
    );
    Some(ThreadResult {
        chat_id: page.chat_id.as_str().to_owned(),
        text: shown.title,
        failed: shown.severity != TurnErrorSeverity::Interrupted,
        created_at: turn.terminal_at.unwrap_or(turn.updated_at),
    })
}

fn end_without_answer(chats: &[ThreadChat]) -> Option<ThreadResult> {
    let main_chats = chats.iter().filter(|chat| !chat.member.subagent);
    let statuses = main_chats.map(|chat| &chat.member.status);
    let (status, turn) = statuses
        .filter_map(|status| Some((status, status.latest_turn.as_ref()?)))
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
        chat_id: status.chat_id.as_str().to_owned(),
        text: shown.title,
        failed: shown.severity != TurnErrorSeverity::Interrupted,
        created_at: turn.terminal_at.unwrap_or(turn.updated_at),
    })
}

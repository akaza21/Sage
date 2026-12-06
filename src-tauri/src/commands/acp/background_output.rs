//! Reads one background task's output for the current runtime, a bounded
//! tail at a time from a cursor. The WebView names the task; where its output
//! is comes only from what the runtime's harness reported (see
//! `acp::background_output`).

use rusqlite::{Connection, OptionalExtension, params};

use super::*;
use sage_acp_core::background_output::{
    OutputChunk, OutputReadError, OutputSource, read_file, read_text, source,
};
use sage_acp_protocol::{intent::NormalizedPayload, scheduler::RuntimeOwner};
use sage_acp_service::ipc::AcpUnavailableReason;
use usage::{AcpUsageRequest, current_owner};

const TASK_ID_BYTES: usize = 512;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BackgroundOutputRequest {
    runtime: AcpUsageRequest,
    /// The task as the transcript names it: a Claude Code activity id or a
    /// Codex terminal handle.
    task_id: String,
    cursor: u64,
}

#[tauri::command]
pub(crate) async fn get_background_task_output(
    state: State<'_, AppState>,
    request: BackgroundOutputRequest,
) -> Result<OutputChunk, AcpIpcError> {
    if request.task_id.is_empty()
        || request.task_id.len() > TASK_ID_BYTES
        || request.task_id.chars().any(char::is_control)
    {
        return Err(AcpIpcError::InvalidRequest {
            message: safe_message("The background task id is invalid."),
        });
    }
    let Some(owner) = current_owner(&state, request.runtime).await? else {
        return Err(unavailable());
    };
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        read_output(
            &database.connection(),
            &owner,
            &request.task_id,
            request.cursor,
        )
    })
    .await
    .map_err(|_| internal_error())?
    .map_err(|error| match error {
        OutputReadError::Unknown => unavailable(),
        OutputReadError::Changed => AcpIpcError::Rejected {
            message: safe_message("The task's output file changed since its harness named it."),
        },
    })
}

fn unavailable() -> AcpIpcError {
    AcpIpcError::Unavailable {
        reason: AcpUnavailableReason::CapabilityUnavailable,
        message: safe_message("No output is available for this background task."),
    }
}

/// The session must have negotiated the read; its native id keys the task.
pub(crate) fn read_output(
    connection: &Connection,
    owner: &RuntimeOwner,
    task: &str,
    cursor: u64,
) -> Result<OutputChunk, OutputReadError> {
    let session: Option<(String, String)> = connection
        .query_row(
            "SELECT external_session_id, capabilities_json FROM agent_sessions
             WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            params![
                owner.session_id.as_str(),
                owner.project_id.as_str(),
                owner.chat_id.as_str()
            ],
            |row| {
                row.get::<_, Option<String>>(0)
                    .map(|id| id.zip(row.get(1).ok()))
            },
        )
        .optional()
        .map_err(|_| OutputReadError::Unknown)?
        .flatten();
    let Some((external, capabilities)) = session else {
        return Err(OutputReadError::Unknown);
    };
    let negotiated = serde_json::from_str::<serde_json::Value>(&capabilities)
        .ok()
        .and_then(|value| value.get("backgroundTaskOutputRead")?.as_bool())
        == Some(true);
    if !negotiated {
        return Err(OutputReadError::Unknown);
    }
    // The WebView names a Claude Code task by its activity's view key, as it
    // does to stop one, and a Codex terminal by its listed handle.
    let activity = sage_acp_store::store::session_surface::activity_id(
        connection,
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
        owner.session_id.as_str(),
        task,
    )
    .ok()
    .flatten();
    let task = activity.as_ref().map_or(task, |id| id.as_str());
    match source(&external, task).ok_or(OutputReadError::Unknown)? {
        OutputSource::File { path, identity } => read_file(&path, identity, cursor),
        OutputSource::CommandItem { external_item_id } => {
            let output = command_output(connection, owner, &external_item_id)?;
            Ok(read_text(&output, cursor))
        }
    }
}

/// What the command row Sage stored for this runtime's item printed.
fn command_output(
    connection: &Connection,
    owner: &RuntimeOwner,
    external_item_id: &str,
) -> Result<String, OutputReadError> {
    let encoded: String = connection
        .query_row(
            "SELECT payload_json FROM items
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND runtime_epoch=?4
               AND external_item_id=?5 AND kind='toolCall'
             ORDER BY rowid DESC LIMIT 1",
            params![
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                owner.runtime_epoch.get() as i64,
                external_item_id
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| OutputReadError::Unknown)?
        .ok_or(OutputReadError::Unknown)?;
    match serde_json::from_str(&encoded) {
        Ok(NormalizedPayload::ToolCall { output_summary, .. }) => Ok(output_summary
            .map(|output| output.as_str().to_owned())
            .unwrap_or_default()),
        _ => Err(OutputReadError::Unknown),
    }
}

#[cfg(test)]
#[path = "background_output_tests.rs"]
mod tests;

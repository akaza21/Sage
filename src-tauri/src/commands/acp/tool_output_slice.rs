use std::sync::Arc;

use sage_acp_core::OutputChunk;
use sage_acp_protocol::contract::{SageAgentSessionId, SageChatId, SageItemId, SageProjectId};
use sage_acp_runtime::{
    DEFAULT_SLICE_BYTES, MAX_SLICE_BYTES, MIN_SLICE_BYTES, OutputSpillStore, SpillReadError,
    is_hex64,
};
use sage_acp_service::{AcpIpcError, AcpUnavailableReason};
use sage_db::database::Database;
use tauri::State;

use crate::state::AppState;

use super::errors::{internal_error, safe_message};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ToolOutputSliceRequest {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub item_id: SageItemId,
    pub digest: String,
    pub cursor: u64,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

/// Purpose-specific, path-free IPC for reading bounded UTF-8 slices of a
/// disposable redacted tool-output spill blob after verifying SQLite item
/// ownership and exact SHA-256 digest match.
#[tauri::command]
pub(crate) async fn get_acp_tool_output_slice(
    state: State<'_, AppState>,
    spill: State<'_, Arc<OutputSpillStore>>,
    request: ToolOutputSliceRequest,
) -> Result<OutputChunk, AcpIpcError> {
    let database = state.database.clone();
    let spill = Arc::clone(spill.inner());
    tauri::async_runtime::spawn_blocking(move || {
        read_tool_output_slice(&database, &spill, &request)
    })
    .await
    .map_err(|_| internal_error())?
}

pub(crate) fn read_tool_output_slice(
    database: &Database,
    spill: &OutputSpillStore,
    request: &ToolOutputSliceRequest,
) -> Result<OutputChunk, AcpIpcError> {
    if !is_hex64(&request.digest) {
        return Err(AcpIpcError::InvalidRequest {
            message: safe_message("The tool output digest is invalid."),
        });
    }
    let max_bytes = match request.max_bytes {
        Some(bytes) if (bytes as usize) < MIN_SLICE_BYTES => {
            return Err(AcpIpcError::InvalidRequest {
                message: safe_message("The requested slice size must be at least 4 bytes."),
            });
        }
        Some(bytes) if (bytes as usize) > MAX_SLICE_BYTES => {
            return Err(AcpIpcError::InvalidRequest {
                message: safe_message("The requested slice size exceeds 256 KiB."),
            });
        }
        Some(bytes) => bytes as usize,
        None => DEFAULT_SLICE_BYTES,
    };
    let stored_digest = sage_acp_store::tool_output_spill_digest(
        database,
        request.project_id.as_str(),
        request.chat_id.as_str(),
        request.session_id.as_str(),
        request.item_id.as_str(),
    )
    .map_err(|_| internal_error())?;

    if stored_digest.as_deref() != Some(request.digest.as_str()) {
        return Err(AcpIpcError::Rejected {
            message: safe_message("The requested tool output slice does not match this item."),
        });
    }

    spill
        .read_slice(
            request.session_id.as_str(),
            &request.digest,
            request.cursor,
            max_bytes,
        )
        .map_err(|error| match error {
            SpillReadError::InvalidInput => AcpIpcError::InvalidRequest {
                message: safe_message("The tool output slice request is invalid."),
            },
            SpillReadError::Unavailable => AcpIpcError::Unavailable {
                reason: AcpUnavailableReason::CapabilityUnavailable,
                message: safe_message("Full output is no longer available."),
            },
        })
}

#[cfg(test)]
#[path = "tool_output_slice_tests.rs"]
mod tests;

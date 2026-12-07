pub(crate) mod artifacts;
pub(crate) mod background_output;
pub(crate) mod background_terminals;
#[cfg(all(windows, feature = "acp-fixture"))]
mod characterization;
pub(crate) mod chat_status;
pub(crate) mod child_transcript;
pub(crate) mod claude_auth;
pub(crate) mod codex_auth;
pub(crate) mod codex_discovery;
pub(crate) mod delegation;
pub(crate) mod edit_disposition;
mod errors;
pub(crate) mod file_reference;
pub(crate) mod file_snapshot;
pub(crate) mod goal;
mod helpers;
pub(crate) mod mcp;
pub(crate) mod permission;
pub(crate) mod session_access;
pub(crate) mod session_action;
pub(crate) mod session_config;
pub(crate) mod session_control;
mod session_operations;
mod session_routes;
mod sign_in_evidence;
pub(crate) mod slash_commands;
pub(crate) mod standard_auth;
mod start_recovery;
pub(crate) mod turn_workspace;
pub(crate) mod usage;
pub(crate) mod user_input;

pub(crate) use session_operations::{
    cancel_acp_turn_inner, close_acp_session_inner, end_acp_session_inner, steer_acp_turn_inner,
};
pub(crate) use session_routes::{activate_acp_session_inner, start_acp_session_inner};
pub(crate) use sign_in_evidence::send_acp_turn_inner;

use errors::{
    codex_discovery_error, intent_error, internal_error, page_admission_error, safe_message,
    store_error,
};
use helpers::{lock_acp_context, mutation_response, snapshot_for};

use tauri::State;

use crate::state::AppState;
use sage_acp_service::ipc::{
    AcpIpcError, AcpMutationResponse, ActivateAcpSessionRequest, CancelAcpTurnRequest,
    CloseAcpSessionRequest, GetAcpChatPageRequest, SendAcpTurnFailure, SendAcpTurnRequest,
    StartAcpSessionRequest, SteerAcpTurnRequest,
};
use sage_acp_store::projection::AcpChatPage;

#[tauri::command]
pub(crate) async fn get_acp_chat_page(
    state: State<'_, AppState>,
    request: GetAcpChatPageRequest,
) -> Result<AcpChatPage, AcpIpcError> {
    get_acp_chat_page_inner(&state, request).await
}

pub(crate) async fn get_acp_chat_page_inner(
    state: &AppState,
    request: GetAcpChatPageRequest,
) -> Result<AcpChatPage, AcpIpcError> {
    let _page_read = state
        .acp
        .reserve_page_read(&request.project_id, &request.chat_id)
        .map_err(page_admission_error)?;
    let _transition =
        lock_acp_context(state, &request.project_id, request.project_generation).await?;
    let authoritative_bootstrap = request.cursor.is_none();
    if let Some(child) = request.fork_history_for {
        return sage_acp_store::store::load_fork_history(
            &state.database.read_connection(),
            request.project_id,
            request.chat_id,
            child,
            request.cursor,
        )
        .map_err(store_error);
    }
    let page = state
        .acp
        .load_chat_page(request.project_id, request.chat_id, request.cursor)
        .map_err(store_error)?;
    if authoritative_bootstrap {
        state.acp.acknowledge_projection_bootstrap();
    }
    Ok(page)
}

#[tauri::command]
pub(crate) async fn start_acp_session(
    state: State<'_, AppState>,
    request: StartAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    start_acp_session_inner(&state, request).await
}

#[tauri::command]
pub(crate) async fn activate_acp_session(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: ActivateAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    let (project, chat) = (request.project_id.clone(), request.chat_id.clone());
    let activated = activate_acp_session_inner(&state, request).await;
    if matches!(activated, Err(AcpIpcError::RecoveryRequired { .. })) {
        start_recovery::drive_in_background(app, project, chat);
    }
    activated
}

#[tauri::command]
pub(crate) async fn send_acp_turn(
    state: State<'_, AppState>,
    request: SendAcpTurnRequest,
) -> Result<AcpMutationResponse, SendAcpTurnFailure> {
    send_acp_turn_inner(&state, request).await
}

#[tauri::command]
pub(crate) async fn cancel_acp_turn(
    state: State<'_, AppState>,
    request: CancelAcpTurnRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    cancel_acp_turn_inner(&state, request).await
}

#[tauri::command]
pub(crate) async fn steer_acp_turn(
    state: State<'_, AppState>,
    request: SteerAcpTurnRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    steer_acp_turn_inner(&state, request).await
}

#[tauri::command]
pub(crate) async fn close_acp_session(
    state: State<'_, AppState>,
    request: CloseAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    close_acp_session_inner(&state, request).await
}

#[tauri::command]
pub(crate) async fn end_acp_session(
    state: State<'_, AppState>,
    request: CloseAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    end_acp_session_inner(&state, request).await
}

pub(crate) mod background_output;
pub(crate) mod background_terminals;
#[cfg(all(windows, feature = "acp-fixture"))]
mod characterization;
pub(crate) mod chat_status;
pub(crate) mod child_transcript;
pub(crate) mod claude_auth;
pub(crate) mod codex_auth;
pub(crate) mod codex_discovery;
pub(crate) mod edit_disposition;
mod errors;
pub(crate) mod file_reference;
pub(crate) mod goal;
pub(crate) mod mcp;
pub(crate) mod permission;
pub(crate) mod read_text_file;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
pub(crate) mod runtime_identity;
pub(crate) mod session_access;
pub(crate) mod session_action;
pub(crate) mod session_config;
pub(crate) mod session_control;
mod session_operations;
mod session_routes;
mod sign_in_evidence;
mod start_recovery;
pub(crate) use sign_in_evidence::send_acp_turn_inner;
pub(crate) mod slash_commands;
pub(crate) mod turn_workspace;
pub(crate) mod usage;
pub(crate) mod user_input;

pub(crate) use session_routes::{activate_acp_session_inner, start_acp_session_inner};

use errors::{
    archived_chat, binding_unavailable, codex_discovery_error, dispatch_error, intent_error,
    internal_error, page_admission_error, safe_message, session_error, store_error,
};

use tauri::State;

use crate::{
    acp::{
        attached_context::AttachedContexts,
        ipc::{
            AcpChatPage, AcpFileSnapshotResponse, AcpIpcError, AcpMutationResponse,
            ActivateAcpSessionRequest, CancelAcpTurnRequest, CloseAcpSessionRequest,
            GetAcpChatPageRequest, GetAcpFileSnapshotRequest, IntentError, IntentSnapshot,
            PromptDispatch, SendAcpTurnFailure, SendAcpTurnRequest, StartAcpSessionRequest,
            SteerAcpTurnRequest, validate_base_intent, validate_cancel_intent,
            validate_session_intent, validate_steer_intent,
        },
        runtime::{HostCancelIntent, HostSteerIntent},
        store::{
            ActivateSessionCommand, CloseSessionCommand, PrepareTurnCommand, StartSessionCommand,
            read_snapshot,
        },
    },
    state::{ActiveProjectContext, ActiveProjectError, AppState},
};
use sage_acp_protocol::{
    contract::{ProjectGeneration, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};

#[tauri::command]
pub async fn get_acp_chat_page(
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
        return crate::acp::store::load_fork_history(
            &state.database.connection(),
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

pub(crate) mod file_snapshot;

#[tauri::command]
pub async fn start_acp_session(
    state: State<'_, AppState>,
    request: StartAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    start_acp_session_inner(&state, request).await
}

/// A start that ends needing recovery is driven on in the background, so its
/// session returns to one the next send starts without the chat being closed.
#[tauri::command]
pub async fn activate_acp_session(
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
pub async fn send_acp_turn(
    state: State<'_, AppState>,
    request: SendAcpTurnRequest,
) -> Result<AcpMutationResponse, SendAcpTurnFailure> {
    send_acp_turn_inner(&state, request).await
}

pub(crate) use session_operations::{
    cancel_acp_turn_inner, close_acp_session_inner, end_acp_session_inner, steer_acp_turn_inner,
};

#[tauri::command]
pub async fn cancel_acp_turn(
    state: State<'_, AppState>,
    request: CancelAcpTurnRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    cancel_acp_turn_inner(&state, request).await
}

#[tauri::command]
pub async fn steer_acp_turn(
    state: State<'_, AppState>,
    request: SteerAcpTurnRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    steer_acp_turn_inner(&state, request).await
}

#[tauri::command]
pub async fn close_acp_session(
    state: State<'_, AppState>,
    request: CloseAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    close_acp_session_inner(&state, request).await
}

#[tauri::command]
pub async fn end_acp_session(
    state: State<'_, AppState>,
    request: CloseAcpSessionRequest,
) -> Result<AcpMutationResponse, AcpIpcError> {
    end_acp_session_inner(&state, request).await
}

async fn snapshot_for<'a>(
    state: &'a AppState,
    project_id: SageProjectId,
    generation: ProjectGeneration,
    chat_id: SageChatId,
) -> Result<(ActiveProjectContext<'a>, IntentSnapshot), AcpIpcError> {
    let transition = lock_acp_context(state, &project_id, generation).await?;
    let snapshot = state
        .acp
        .intent_snapshot(project_id, generation, chat_id)
        .map_err(store_error)?;
    Ok((transition, snapshot))
}

async fn lock_acp_context<'a>(
    state: &'a AppState,
    project_id: &SageProjectId,
    generation: ProjectGeneration,
) -> Result<ActiveProjectContext<'a>, AcpIpcError> {
    state
        .lock_active_project(project_id, generation)
        .await
        .map_err(|error| match error {
            ActiveProjectError::GenerationUnavailable => AcpIpcError::RecoveryRequired {
                message: safe_message("The native project generation is unavailable; reload Sage."),
            },
            ActiveProjectError::StaleGeneration => {
                intent_error(IntentError::StaleProjectGeneration)
            }
            ActiveProjectError::ForeignProject => intent_error(IntentError::ForeignProject),
            ActiveProjectError::Storage => internal_error(),
        })
}

fn send_owner(request: &SendAcpTurnRequest) -> (&SageProjectId, ProjectGeneration, &SageChatId) {
    match request {
        SendAcpTurnRequest::Session {
            project_id,
            project_generation,
            chat_id,
            ..
        }
        | SendAcpTurnRequest::NewSession {
            project_id,
            project_generation,
            chat_id,
            ..
        } => (project_id, *project_generation, chat_id),
    }
}

fn validate_send(
    state: &AppState,
    request: &SendAcpTurnRequest,
    snapshot: &IntentSnapshot,
) -> Result<(), AcpIpcError> {
    match request {
        SendAcpTurnRequest::Session {
            project_id,
            project_generation,
            chat_id,
            expected_projection_revision,
            session_id,
            runtime_epoch,
            attached_context,
            ..
        } => {
            validate_base_intent(
                project_id,
                *project_generation,
                chat_id,
                *expected_projection_revision,
                snapshot,
            )
            .map_err(intent_error)?;
            if snapshot.session_id.as_ref() != Some(session_id) {
                return Err(intent_error(IntentError::ForeignSession));
            }
            if snapshot.runtime_epoch != Some(*runtime_epoch) {
                return Err(intent_error(IntentError::StaleRuntimeEpoch));
            }
            validate_attached_context(
                state,
                project_id,
                chat_id,
                *expected_projection_revision,
                attached_context,
            )
        }
        SendAcpTurnRequest::NewSession {
            project_id,
            project_generation,
            chat_id,
            expected_projection_revision,
            attached_context,
            ..
        } => {
            validate_base_intent(
                project_id,
                *project_generation,
                chat_id,
                *expected_projection_revision,
                snapshot,
            )
            .map_err(intent_error)?;
            validate_attached_context(
                state,
                project_id,
                chat_id,
                *expected_projection_revision,
                attached_context,
            )
        }
    }
}

fn validate_attached_context(
    state: &AppState,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    expected_revision: sage_acp_protocol::contract::ProjectionRevision,
    contexts: &AttachedContexts,
) -> Result<(), AcpIpcError> {
    if contexts.as_slice().iter().all(|context| {
        matches!(
            context,
            crate::acp::attached_context::AttachedContext::BrowserPage(_)
                | crate::acp::attached_context::AttachedContext::BrowserElement(_)
        )
    }) {
        return Ok(());
    }
    let connection = state.database.connection();
    crate::acp::transcript_quote::validate_quote_sources(&connection, project_id, contexts)?;
    let mut statement = connection
        .prepare("SELECT id FROM project_roots WHERE project_id=?1 ORDER BY ordinal,id LIMIT 9")
        .map_err(|_| internal_error())?;
    let roots = statement
        .query_map([project_id.as_str()], |row| row.get::<_, String>(0))
        .map_err(|_| internal_error())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| internal_error())?;
    if roots.is_empty() || roots.len() > 8 {
        return Err(internal_error());
    }
    let roots = roots
        .into_iter()
        .map(|root| {
            sage_acp_protocol::contract::SageRootId::parse(root).map_err(|_| internal_error())
        })
        .collect::<Result<Vec<_>, _>>()?;
    for context in contexts.as_slice() {
        let crate::acp::attached_context::AttachedContext::DiffLineComment(context) = context
        else {
            continue;
        };
        let reference = &context.diff_ref;
        if reference.project_id != project_id.as_str() || reference.chat_id != chat_id.as_str() {
            return Err(AcpIpcError::InvalidRequest {
                message: safe_message("Attached context belongs to a different project or Chat."),
            });
        }
        let snapshot =
            crate::acp::service::verify_current_owner(&connection, expected_revision, reference)
                .and_then(|()| read_snapshot(&connection, reference, &roots))
                .map_err(|error| match error {
                    sage_acp_protocol::file_diff::SnapshotReadError::Stale
                    | sage_acp_protocol::file_diff::SnapshotReadError::Unavailable => {
                        AcpIpcError::Conflict {
                            resource: crate::acp::ipc::AcpConflictResource::Session,
                            message: safe_message(
                                "Attached context belongs to an unavailable file snapshot.",
                            ),
                        }
                    }
                    sage_acp_protocol::file_diff::SnapshotReadError::Forbidden => {
                        AcpIpcError::InvalidRequest {
                            message: safe_message(
                                "Attached context is not available to the current owner.",
                            ),
                        }
                    }
                    sage_acp_protocol::file_diff::SnapshotReadError::Corrupt => {
                        AcpIpcError::RecoveryRequired {
                            message: safe_message("Attached context failed its integrity check."),
                        }
                    }
                })?;
        context
            .validate_line_exists(&snapshot.old_text, &snapshot.new_text)
            .map_err(|_| AcpIpcError::InvalidRequest {
                message: safe_message("Attached context line range is outside the saved snapshot."),
            })?;
    }
    Ok(())
}

pub(super) fn mutation_response(
    state: &AppState,
    project_id: SageProjectId,
    chat_id: SageChatId,
) -> Result<AcpMutationResponse, AcpIpcError> {
    state
        .acp
        .load_chat_page(project_id, chat_id, None)
        .map(|projection| AcpMutationResponse { projection })
        .map_err(store_error)
}

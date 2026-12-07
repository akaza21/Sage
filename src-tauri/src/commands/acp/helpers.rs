use rusqlite::OptionalExtension;

use crate::state::{ActiveProjectContext, ActiveProjectError, AppState};
use sage_acp_protocol::{
    contract::{ProjectGeneration, SageAgentSessionId, SageChatId, SageProjectId},
    intent::{BindingId, CapabilitySnapshotV1},
};
use sage_acp_service::{
    attached_context::AttachedContexts,
    ipc::{
        AcpIpcError, AcpMutationResponse, IntentError, IntentSnapshot, SendAcpTurnRequest,
        validate_base_intent,
    },
    service::{CodexLaunchSetupError, CodexSessionError},
};
use sage_acp_store::store::{StoreError, read_snapshot};
use sage_project::ProjectRootAcquisitionError;

use super::errors::{
    archived_chat, intent_error, internal_error, safe_message, session_error, store_error,
};

pub(super) async fn snapshot_for<'a>(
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

pub(super) async fn lock_acp_context<'a>(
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

pub(super) fn send_owner(
    request: &SendAcpTurnRequest,
) -> (&SageProjectId, ProjectGeneration, &SageChatId) {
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

pub(super) fn validate_send(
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
            sage_acp_service::attached_context::AttachedContext::BrowserPage(_)
                | sage_acp_service::attached_context::AttachedContext::BrowserElement(_)
        )
    }) {
        return Ok(());
    }
    let connection = state.database.connection();
    sage_acp_service::transcript_quote::validate_quote_sources(&connection, project_id, contexts)?;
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
        let sage_acp_service::attached_context::AttachedContext::DiffLineComment(context) = context
        else {
            continue;
        };
        let reference = &context.diff_ref;
        if reference.project_id != project_id.as_str() || reference.chat_id != chat_id.as_str() {
            return Err(AcpIpcError::InvalidRequest {
                message: safe_message("Attached context belongs to a different project or Chat."),
            });
        }
        let snapshot = sage_acp_service::service::verify_current_owner(
            &connection,
            expected_revision,
            reference,
        )
        .and_then(|()| read_snapshot(&connection, reference, &roots))
        .map_err(|error| match error {
            sage_acp_protocol::file_diff::SnapshotReadError::Stale
            | sage_acp_protocol::file_diff::SnapshotReadError::Unavailable => {
                AcpIpcError::Conflict {
                    resource: sage_acp_service::ipc::AcpConflictResource::Session,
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

pub(in crate::commands::acp) fn mutation_response(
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

pub(super) fn project_root_error(
    error: ProjectRootAcquisitionError,
    otherwise: fn() -> AcpIpcError,
) -> AcpIpcError {
    tracing::warn!(?error, "ACP project root acquisition failed");
    match error {
        ProjectRootAcquisitionError::Folder(_) => session_error(CodexSessionError::LaunchSetup(
            CodexLaunchSetupError::ProjectRoot,
        )),
        ProjectRootAcquisitionError::Intent(_) => otherwise(),
    }
}

pub(super) fn durable_binding_id(
    state: &AppState,
    session_id: &SageAgentSessionId,
) -> Result<BindingId, StoreError> {
    let binding_id: String = state
        .database
        .connection()
        .query_row(
            "SELECT binding_id FROM agent_sessions WHERE id=?1",
            [session_id.as_str()],
            |row| row.get(0),
        )
        .map_err(StoreError::Database)?;
    BindingId::new("bindingId", binding_id)
        .map_err(|_| StoreError::Corrupt("session binding identity"))
}

pub(super) fn refuse_archived_chat(
    state: &AppState,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
) -> Result<(), AcpIpcError> {
    match crate::chat::archive::is_archived_chat(
        &state.database.connection(),
        project_id.as_str(),
        chat_id.as_str(),
    ) {
        Ok(false) => Ok(()),
        Ok(true) => Err(archived_chat()),
        Err(_) => Err(internal_error()),
    }
}

pub(super) fn session_capabilities(
    state: &AppState,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    session_id: &SageAgentSessionId,
) -> Result<Option<CapabilitySnapshotV1>, StoreError> {
    let capabilities: Option<String> = state
        .database
        .connection()
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            [session_id.as_str(), project_id.as_str(), chat_id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(StoreError::Database)?;
    capabilities
        .map(|capabilities| serde_json::from_str(&capabilities))
        .transpose()
        .map_err(|_| StoreError::Corrupt("capabilities"))
}

use crate::state::AppState;
use sage_acp_service::ipc::{AcpMutationResponse, SendAcpTurnFailure, SendAcpTurnRequest};

use super::{errors, helpers::send_owner, session_operations};

pub(crate) async fn send_acp_turn_inner(
    state: &AppState,
    request: SendAcpTurnRequest,
) -> Result<AcpMutationResponse, SendAcpTurnFailure> {
    let (project, _, chat) = send_owner(&request);
    let (project, chat) = (project.clone(), chat.clone());
    let (intent, session) = match &request {
        SendAcpTurnRequest::Session {
            client_intent_id,
            session_id,
            ..
        } => (client_intent_id.clone(), Some(session_id.clone())),
        SendAcpTurnRequest::NewSession {
            client_intent_id, ..
        } => (client_intent_id.clone(), None),
    };
    let pause = sage_acp_runtime::repository_mutation_guard::project_pause(
        &state.database.connection(),
        project.as_str(),
    )
    .map_err(|error| {
        session_operations::prompt_not_dispatched(errors::store_error(
            sage_acp_store::store::StoreError::Database(error),
        ))
    })?;
    if let Some(pause) = pause {
        return Err(session_operations::prompt_not_dispatched(
            errors::store_error(sage_acp_store::store::StoreError::RepositoryBusy(pause)),
        ));
    }
    session_operations::send_acp_turn(state, request)
        .await
        .map_err(|mut failure| {
            failure.failure = errors::persisted_sign_in_error(
                state,
                sage_acp_store::store::commands::sign_in_evidence::RefusalCommand {
                    project_id: project.as_str(),
                    chat_id: chat.as_str(),
                    client_intent_id: intent.as_str(),
                    session_id: session.as_ref().map(|id| id.as_str()),
                },
                failure.failure,
            );
            failure
        })
}

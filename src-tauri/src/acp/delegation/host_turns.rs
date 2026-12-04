//! Child sub-thread turn dispatch and cancellation cascade helpers.

use rusqlite::OptionalExtension;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch,
        SageAgentSessionId, SageChatId, SageProjectId,
    },
    intent::{BindingId, ModelId},
    scheduler::RuntimeOwner,
};

use crate::{
    acp::{
        ipc::{ActivateAcpSessionRequest, SendAcpTurnRequest, StartAcpSessionRequest},
        transcript_quote::Prompt,
    },
    state::AppState,
};

use super::store::{active_descendant_chat_ids, mark_subthread_lifecycle};

pub(super) async fn current_generation(state: &AppState) -> ProjectGeneration {
    let epoch = *state.project_transitions.lock().await;
    ProjectGeneration::new(epoch).unwrap_or(ProjectGeneration::ZERO)
}

pub(super) async fn run_child_turn(
    state: &AppState,
    project_id: SageProjectId,
    child_chat_id: &str,
    binding_id: BindingId,
    model_id: Option<ModelId>,
    effort: Option<RequiredText<64>>,
    prompt: Prompt,
) -> Result<(), String> {
    let chat_id = SageChatId::parse(child_chat_id).map_err(|_| "invalid child chat id")?;
    let generation = current_generation(state).await;
    let started = crate::commands::acp::start_acp_session_inner(
        state,
        StartAcpSessionRequest {
            project_id: project_id.clone(),
            project_generation: generation,
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id,
            model_id,
            effort,
            replace_head: false,
            carry_context: false,
        },
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let session_id = started
        .projection
        .current_session_id
        .ok_or("no session started")?;
    let activated = crate::commands::acp::activate_acp_session_inner(
        state,
        ActivateAcpSessionRequest {
            project_id: project_id.clone(),
            project_generation: generation,
            chat_id: chat_id.clone(),
            expected_projection_revision: started.projection.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).expect("epoch 1"),
        },
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let epoch = activated
        .projection
        .sessions
        .as_slice()
        .iter()
        .find(|s| s.id == session_id)
        .and_then(|s| s.runtime_epoch)
        .ok_or("no runtime epoch")?;
    crate::commands::acp::send_acp_turn_inner(
        state,
        SendAcpTurnRequest::Session {
            project_id,
            project_generation: generation,
            chat_id,
            expected_projection_revision: activated.projection.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id,
            runtime_epoch: epoch,
            prompt,
            attached_context: Default::default(),
            staged: None,
        },
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    Ok(())
}

pub(super) async fn send_child_followup(
    state: &AppState,
    project_id: SageProjectId,
    child_chat_id: &str,
    prompt: Prompt,
) -> Result<(), String> {
    let chat_id = SageChatId::parse(child_chat_id).map_err(|_| "invalid child chat id")?;
    let mut page = state
        .acp
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .map_err(|e| format!("{e:?}"))?;
    let session_id = page.current_session_id.clone().ok_or("no head session")?;
    let generation = current_generation(state).await;
    let session = page
        .sessions
        .as_slice()
        .iter()
        .find(|s| s.id == session_id)
        .ok_or("session missing")?;
    let epoch = if let Some(ep) = session.runtime_epoch {
        ep
    } else if let Some(next_ep) = session.next_runtime_epoch {
        let activated = crate::commands::acp::activate_acp_session_inner(
            state,
            ActivateAcpSessionRequest {
                project_id: project_id.clone(),
                project_generation: generation,
                chat_id: chat_id.clone(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                session_id: session_id.clone(),
                runtime_epoch: next_ep,
            },
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        page = activated.projection;
        next_ep
    } else {
        return Err("child session cannot be activated".into());
    };
    crate::commands::acp::send_acp_turn_inner(
        state,
        SendAcpTurnRequest::Session {
            project_id,
            project_generation: generation,
            chat_id,
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id,
            runtime_epoch: epoch,
            prompt,
            attached_context: Default::default(),
            staged: None,
        },
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    Ok(())
}

/// Best-effort cancellation of a delegated child chat (marks lifecycle cancelled
/// and dispatches cancel to any active turn).
pub(crate) fn cancel_child_chat_inner(state: &AppState, project_id: &str, child_chat_id: &str) {
    let _ = mark_subthread_lifecycle(
        &state.database.connection(),
        project_id,
        child_chat_id,
        "cancelled",
    );
    let active: Option<(String, String, i64, String)> = state
        .database
        .connection()
        .query_row(
            "SELECT s.binding_id, t.session_id, t.runtime_epoch, t.id
             FROM turns t
             JOIN agent_sessions s ON s.id = t.session_id
             WHERE t.project_id=?1 AND t.chat_id=?2
               AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')
             ORDER BY t.created_at DESC LIMIT 1",
            rusqlite::params![project_id, child_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .ok()
        .flatten();
    if let Some((binding, session_id, epoch, turn_id)) = active
        && let (
            Ok(project_id),
            Ok(chat_id),
            Ok(session_id),
            Ok(epoch),
            Ok(turn_id),
            Ok(binding_id),
        ) = (
            SageProjectId::parse(project_id),
            SageChatId::parse(child_chat_id),
            SageAgentSessionId::parse(session_id),
            RuntimeEpoch::new(epoch.max(1) as u64),
            sage_acp_protocol::contract::SageTurnId::parse(turn_id),
            BindingId::new("bindingId", binding),
        )
    {
        let _ = state.acp.dispatch_session_cancel(
            &binding_id,
            crate::acp::runtime::HostCancelIntent {
                owner: RuntimeOwner {
                    project_id,
                    chat_id,
                    session_id,
                    runtime_epoch: epoch,
                },
                turn_id,
                client_intent_id: ClientIntentId::new(),
                now_millis: sage_core::time::now_millis(),
            },
        );
    }
}

/// Cancels active delegated descendants when a parent Chat cancels or closes.
pub(crate) fn cancel_delegated_descendants(
    state: &AppState,
    project_id: &str,
    parent_chat_id: &str,
) {
    let children =
        active_descendant_chat_ids(&state.database.connection(), project_id, parent_chat_id);
    for child_id in children {
        cancel_child_chat_inner(state, project_id, &child_id);
    }
}

//! Idempotent permission decision ledger and wire resolution.

use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::{AlwaysScopeId, DenyReason, PermissionDecision};
use sage_acp_runtime::HostError;
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::ItemContent;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::rpc::{HostRpcError, WirePermissionDecision};

use crate::engine_state_types::PermissionLedgerKey;
use crate::local_engine::{LocalHostEngine, map_app_error};

impl LocalHostEngine {
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors wire ResolvePermission fields"
    )]
    pub fn resolve_permission_wire(
        &self,
        project_id: SageProjectId,
        chat_id: SageChatId,
        session_id: SageAgentSessionId,
        turn_id: SageTurnId,
        runtime_epoch: RuntimeEpoch,
        request_id: SageServerRequestId,
        expected_revision: Option<u64>,
        decision: WirePermissionDecision,
    ) -> Result<bool, HostRpcError> {
        let key: PermissionLedgerKey = (
            project_id.as_str().to_owned(),
            chat_id.as_str().to_owned(),
            session_id.as_str().to_owned(),
            turn_id.as_str().to_owned(),
            request_id.as_str().to_owned(),
        );
        if let Some(prev) = self
            .inner
            .resolved_permissions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
        {
            return if *prev == decision {
                Ok(true)
            } else {
                Err(HostRpcError::Conflict {
                    message: "permission request already resolved with a different decision".into(),
                })
            };
        }
        if let Some(expected) = expected_revision
            && let Some((_, item_rev)) =
                find_permission_item(self, &project_id, &chat_id, &request_id)
            && item_rev != expected
        {
            return Err(HostRpcError::Conflict {
                message: "permission request revision mismatch".into(),
            });
        }
        if matches!(decision, WirePermissionDecision::Deny { .. })
            && self
                .skip_ended_question(&request_id)
                .map_err(map_app_error)?
        {
            return Ok(false);
        }
        let native_decision = match &decision {
            WirePermissionDecision::Ask => PermissionDecision::Ask,
            WirePermissionDecision::AllowOnce => PermissionDecision::AllowOnce,
            WirePermissionDecision::AllowAlways { scope_id } => PermissionDecision::AllowAlways(
                scope_id
                    .as_deref()
                    .map(|id| AlwaysScopeId::new("scopeId", id))
                    .transpose()
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: e.to_string(),
                    })?,
            ),
            WirePermissionDecision::Deny { reason } => PermissionDecision::Deny(
                reason
                    .as_deref()
                    .map(DenyReason::parse)
                    .transpose()
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: e.to_string(),
                    })?
                    .flatten(),
            ),
            WirePermissionDecision::Answer { answers } => {
                PermissionDecision::Answer(answers.clone())
            }
        };
        let intent = PermissionDecisionIntent {
            owner: sage_acp_protocol::scheduler::RuntimeOwner {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id,
                runtime_epoch,
            },
            turn_id,
            request_id: request_id.clone(),
            decision: native_decision,
        };
        match self.inner.acp.resolve_permission_decision(intent) {
            Ok(_) => {
                if !matches!(decision, WirePermissionDecision::Ask) {
                    self.inner
                        .resolved_permissions
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .record(key, decision);
                }
                self.emit(HostEvent::OpenRequestsChanged);
                Ok(false)
            }
            Err(HostError::Intent) => {
                let Some((state, _)) =
                    find_permission_item(self, &project_id, &chat_id, &request_id)
                else {
                    return Err(HostRpcError::NotFound {
                        message: "permission request not found".into(),
                    });
                };
                if permission_state_matches_decision(state, &decision) {
                    if !matches!(decision, WirePermissionDecision::Ask) {
                        self.inner
                            .resolved_permissions
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .record(key, decision);
                    }
                    Ok(true)
                } else {
                    Err(HostRpcError::Conflict {
                        message: "permission request already resolved".into(),
                    })
                }
            }
            Err(err) => Err(HostRpcError::Conflict {
                message: format!("permission resolution failed: {err:?}"),
            }),
        }
    }
}

fn find_permission_item(
    engine: &LocalHostEngine,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    request_id: &SageServerRequestId,
) -> Option<(ServerRequestState, u64)> {
    let page = engine
        .load_chat_page(project_id.as_str(), chat_id.as_str())
        .ok()?;
    for turn in page.turns.as_slice() {
        for item in turn.items.as_slice() {
            if let ItemContent::PermissionRequest {
                request_id: rid,
                state,
                ..
            } = &item.content
                && rid == request_id
            {
                return Some((*state, item.revision.get()));
            }
        }
    }
    None
}

fn permission_state_matches_decision(
    state: ServerRequestState,
    decision: &WirePermissionDecision,
) -> bool {
    match decision {
        WirePermissionDecision::AllowOnce
        | WirePermissionDecision::AllowAlways { .. }
        | WirePermissionDecision::Answer { .. } => matches!(
            state,
            ServerRequestState::AllowPending
                | ServerRequestState::AllowCommitted
                | ServerRequestState::ResponseQueued
                | ServerRequestState::ResolvedAllowed
        ),
        WirePermissionDecision::Deny { .. } => matches!(
            state,
            ServerRequestState::DeclinePending
                | ServerRequestState::DeclineCommitted
                | ServerRequestState::ResolvedDeclined
                | ServerRequestState::Cancelled
        ),
        WirePermissionDecision::Ask => state == ServerRequestState::Asked,
    }
}

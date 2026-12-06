use sage_acp_protocol::{
    contract::{
        RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
        SageTurnId,
    },
    intent::{NormalizedPayload, PermissionOptionKind},
    lifecycle::ServerRequestState,
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{HostError, JournalLane};
use sage_acp_store::store::{RequestStateCommand, StoreMutation};

use super::AcpService;
use rusqlite::OptionalExtension;

pub struct PermissionDecisionIntent {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub request_id: SageServerRequestId,
    pub decision: PermissionDecision,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDecisionResponse {
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: SageAgentSessionId,
    turn_id: SageTurnId,
    runtime_epoch: RuntimeEpoch,
    request_id: SageServerRequestId,
    decision: &'static str,
    state: &'static str,
}

fn admits(decision: &PermissionDecision, payload: &NormalizedPayload) -> bool {
    let NormalizedPayload::PermissionRequest {
        offered_option_kinds,
        always_allow_scopes,
        user_input,
        ..
    } = payload
    else {
        return false;
    };
    let offered = |kind| {
        (user_input.is_none()
            || user_input
                .as_ref()
                .is_some_and(|request| request.is_confirmation()))
            && offered_option_kinds
                .as_ref()
                .is_some_and(|kinds| kinds.as_slice().contains(&kind))
    };
    match decision {
        PermissionDecision::Ask | PermissionDecision::Deny(_) => true,
        PermissionDecision::AllowOnce => offered(PermissionOptionKind::AllowOnce),
        PermissionDecision::AllowAlways(scope) => {
            user_input.is_none()
                && offered(PermissionOptionKind::AllowAlways)
                && scope.as_ref().is_none_or(|scope| {
                    always_allow_scopes
                        .as_slice()
                        .iter()
                        .any(|offered| offered.id == *scope)
                })
        }
        PermissionDecision::Answer(answers) => user_input
            .as_ref()
            .is_some_and(|request| !request.is_confirmation() && request.admit(answers).is_ok()),
    }
}

fn link_to_open(payload: &NormalizedPayload) -> Option<String> {
    let NormalizedPayload::PermissionRequest {
        user_input: Some(request),
        ..
    } = payload
    else {
        return None;
    };
    Some(request.url.as_ref()?.url.as_str().to_owned())
}

impl AcpService {
    fn pending_permission_payload(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        request_id: &SageServerRequestId,
    ) -> Result<Option<NormalizedPayload>, HostError> {
        let epoch = i64::try_from(owner.runtime_epoch.get()).map_err(|_| HostError::Intent)?;
        let payload_json: Option<String> = self.database.connection().query_row(
            "SELECT normalized_payload_json FROM server_requests WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND session_id=?4 AND turn_id=?5 AND runtime_epoch=?6 AND kind='permission' AND state IN ('received','asked')",
            rusqlite::params![request_id.as_str(), owner.project_id.as_str(), owner.chat_id.as_str(), owner.session_id.as_str(), turn_id.as_str(), epoch],
            |row| row.get(0),
        ).optional().map_err(|_| HostError::RecoveryRequired)?;
        Ok(payload_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<NormalizedPayload>(json).ok()))
    }

    pub fn resolve_permission_decision(
        &self,
        intent: PermissionDecisionIntent,
    ) -> Result<PermissionDecisionResponse, HostError> {
        let PermissionDecisionIntent {
            project_id,
            chat_id,
            session_id,
            turn_id,
            runtime_epoch,
            request_id,
            mut decision,
        } = intent;
        let owner = RuntimeOwner {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch,
        };
        if decision.deny_reason().is_some()
            && !self
                .pending_permission_payload(&owner, &turn_id, &request_id)?
                .is_some_and(|payload| {
                    matches!(
                        payload,
                        NormalizedPayload::PermissionRequest {
                            accepts_deny_reason: true,
                            ..
                        }
                    )
                })
        {
            decision = PermissionDecision::DENY;
        }
        let mut link = None;
        let mut kept_answers = None;
        if decision.resolves_allowed() {
            let payload = self
                .pending_permission_payload(&owner, &turn_id, &request_id)?
                .filter(|payload| admits(&decision, payload));
            let Some(payload) = payload else {
                return Err(HostError::Intent);
            };
            link = link_to_open(&payload);
            if let (
                PermissionDecision::Answer(answers),
                NormalizedPayload::PermissionRequest {
                    user_input: Some(request),
                    ..
                },
            ) = (&decision, &payload)
            {
                kept_answers = request.kept_answers(answers);
            }
        }
        let label = decision.label();
        tracing::info!(
            acp_request_resolved = request_id.as_str(),
            decision = label,
            "user resolved a harness request"
        );
        let state = match decision {
            PermissionDecision::Ask => ServerRequestState::Asked,
            PermissionDecision::AllowOnce
            | PermissionDecision::AllowAlways(_)
            | PermissionDecision::Answer(_) => ServerRequestState::AllowPending,
            PermissionDecision::Deny(_) => ServerRequestState::DeclinePending,
        };
        self.journal
            .enqueue_one(
                JournalLane::Control,
                StoreMutation::RequestState(RequestStateCommand {
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                    runtime_epoch,
                    request_id: request_id.clone(),
                    state,
                    kept_answers,
                    now_millis: sage_core::time::now_millis(),
                }),
                u64::try_from(sage_core::time::now_millis())
                    .unwrap_or_default()
                    .saturating_add(sage_core::limits::LIMITS.deadlines_ms.ordinary_rpc),
            )
            .and_then(|ticket| ticket.blocking_committed())
            .map_err(|_| HostError::RecoveryRequired)?;
        self.host_for(&owner)
            .map_err(|_| HostError::Intent)?
            .resolve_permission(owner, request_id.clone(), decision)?;
        if let Some(url) = link
            && self
                .app_host()
                .is_some_and(|host| host.open_external_link(&url).is_err())
        {
            tracing::warn!("the agent's link could not be opened in the browser");
        }
        Ok(PermissionDecisionResponse {
            project_id,
            chat_id,
            session_id,
            turn_id,
            runtime_epoch,
            request_id,
            decision: label,
            state: match state {
                ServerRequestState::Asked => "asked",
                ServerRequestState::AllowPending => "allowPending",
                ServerRequestState::DeclinePending => "declinePending",
                _ => unreachable!("permission decision target is fixed"),
            },
        })
    }
}

#[cfg(test)]
pub(super) mod tests;

use sage_acp_protocol::{
    contract::{SafeText, SageServerRequestId, SageTurnId},
    intent::{NormalizedPayload, PermissionOptionKind, user_input::UserInputAnswers},
    lifecycle::ServerRequestState,
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::HostError;
use sage_acp_store::RequestStateCommand;

use super::{AcpService, stored_session::keys};

pub struct PermissionDecisionIntent {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub request_id: SageServerRequestId,
    pub decision: PermissionDecision,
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
        user_input
            .as_ref()
            .is_none_or(|request| request.is_confirmation())
            && offered_option_kinds
                .as_ref()
                .is_some_and(|kinds| kinds.as_slice().contains(&kind))
    };
    match decision {
        PermissionDecision::Ask | PermissionDecision::Deny(_) => true,
        PermissionDecision::AllowOnce => offered(PermissionOptionKind::AllowOnce),
        PermissionDecision::AllowAlways(scope) => {
            let mut scopes = always_allow_scopes.as_slice().iter();
            user_input.is_none()
                && offered(PermissionOptionKind::AllowAlways)
                && scope
                    .as_ref()
                    .is_none_or(|scope| scopes.any(|offered| offered.id == *scope))
        }
        PermissionDecision::Answer(answers) => user_input
            .as_ref()
            .is_some_and(|request| !request.is_confirmation() && request.admit(answers).is_ok()),
    }
}

fn kept_answers(
    decision: &PermissionDecision,
    payload: &NormalizedPayload,
) -> Option<UserInputAnswers> {
    let PermissionDecision::Answer(answers) = decision else {
        return None;
    };
    let NormalizedPayload::PermissionRequest { user_input, .. } = payload else {
        return None;
    };
    user_input.as_ref()?.kept_answers(answers)
}

impl AcpService {
    fn pending_permission_payload(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        request_id: &SageServerRequestId,
    ) -> Result<Option<NormalizedPayload>, HostError> {
        let epoch = i64::try_from(owner.runtime_epoch.get()).map_err(|_| HostError::Intent)?;
        let (project, chat, session) = keys(owner);
        let payload_json = sage_acp_store::pending_permission_payload_json(
            &self.database,
            request_id.as_str(),
            project,
            chat,
            session,
            turn_id.as_str(),
            epoch,
        )
        .map_err(|_| HostError::RecoveryRequired)?
        .ok_or(HostError::Intent)?;
        Ok(serde_json::from_str(&payload_json).ok())
    }

    pub fn resolve_permission_decision(
        &self,
        intent: PermissionDecisionIntent,
    ) -> Result<(), HostError> {
        let PermissionDecisionIntent {
            owner,
            turn_id,
            request_id,
            mut decision,
        } = intent;
        let payload = self.pending_permission_payload(&owner, &turn_id, &request_id)?;
        let takes_reason = matches!(
            payload,
            Some(NormalizedPayload::PermissionRequest {
                accepts_deny_reason: true,
                ..
            })
        );
        if decision.deny_reason().is_some() && !takes_reason {
            decision = PermissionDecision::DENY;
        }
        let mut kept = None;
        if decision.resolves_allowed() {
            let payload = payload
                .filter(|payload| admits(&decision, payload))
                .ok_or(HostError::Intent)?;
            kept = kept_answers(&decision, &payload);
        }
        let user_deny_note = decision
            .deny_reason()
            .and_then(|reason| SafeText::new("userDenyNote", reason).ok());
        let host = self.host_for(&owner).map_err(|_| HostError::Intent)?;
        host.resolve_permission(owner.clone(), request_id.clone(), PermissionDecision::Ask)?;
        tracing::info!(
            acp_request_resolved = request_id.as_str(),
            decision = decision.label(),
            "user resolved a harness request"
        );
        let state = match decision {
            PermissionDecision::Ask => ServerRequestState::Asked,
            PermissionDecision::Deny(_) => ServerRequestState::DeclinePending,
            PermissionDecision::AllowOnce
            | PermissionDecision::AllowAlways(_)
            | PermissionDecision::Answer(_) => ServerRequestState::AllowPending,
        };
        self.commit_request_state(|now_millis| RequestStateCommand {
            owner: owner.clone(),
            turn_id,
            request_id: request_id.clone(),
            state,
            kept_answers: kept,
            user_deny_note,
            now_millis,
        })?;
        if decision != PermissionDecision::Ask {
            host.resolve_permission(owner, request_id, decision)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests;

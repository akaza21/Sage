//! IPC commands for resolving harness and browser permission requests.

use tauri::State;

use crate::state::AppState;
use sage_acp_protocol::{
    contract::{
        RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
        SageTurnId,
    },
    permissions::{DenyReason, PermissionDecision},
};
use sage_acp_service::{
    ipc::{AcpIpcError, AcpUnavailableReason},
    service::{PermissionDecisionIntent, browser_permission::BrowserPermissionOwner},
};
use sage_browser::permission::BrowserPermissionChoice;

use super::errors::safe_message;

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResolvePermissionDecisionRequest {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub request_id: SageServerRequestId,
    pub decision: PermissionChoice,
    /// The user's written reason, only with `deny`.
    #[serde(default)]
    pub reason: Option<String>,
    /// The always-allow scope id the request offered, only with
    /// `allowAlways`.
    #[serde(default)]
    pub scope: Option<String>,
}

fn unavailable_choice() -> AcpIpcError {
    AcpIpcError::Unavailable {
        reason: AcpUnavailableReason::CapabilityUnavailable,
        message: safe_message("This permission choice is unavailable."),
    }
}

/// The harness-neutral decision, with its bounded reason or scope. A reason
/// or scope on any other choice, or one over its bound, is refused.
fn harness_decision(
    choice: PermissionChoice,
    reason: Option<&str>,
    scope: Option<&str>,
) -> Result<PermissionDecision, AcpIpcError> {
    if (reason.is_some() && !matches!(choice, PermissionChoice::Deny))
        || (scope.is_some() && !matches!(choice, PermissionChoice::AllowAlways))
    {
        return Err(unavailable_choice());
    }
    Ok(match choice {
        PermissionChoice::Ask => PermissionDecision::Ask,
        PermissionChoice::AllowOnce => PermissionDecision::AllowOnce,
        PermissionChoice::AllowAlways => PermissionDecision::AllowAlways(
            scope
                .map(|scope| SafeText::new("permissionScope", scope))
                .transpose()
                .map_err(|_| unavailable_choice())?,
        ),
        PermissionChoice::Deny => PermissionDecision::Deny(
            reason
                .map(DenyReason::parse)
                .transpose()
                .map_err(|_| unavailable_choice())?
                .flatten(),
        ),
        PermissionChoice::AllowForOriginSession | PermissionChoice::AllowDeveloperMode => {
            return Err(unavailable_choice());
        }
    })
}

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PermissionChoice {
    Ask,
    AllowOnce,
    AllowAlways,
    AllowForOriginSession,
    AllowDeveloperMode,
    Deny,
}

#[tauri::command]
pub(crate) async fn resolve_permission_decision(
    state: State<'_, AppState>,
    request: ResolvePermissionDecisionRequest,
) -> Result<serde_json::Value, AcpIpcError> {
    let owner = BrowserPermissionOwner {
        project_id: request.project_id.clone(),
        chat_id: request.chat_id.clone(),
        session_id: request.session_id.clone(),
        turn_id: request.turn_id.clone(),
        runtime_epoch: request.runtime_epoch,
        binding_digest: String::new(),
    };
    let kind = state
        .acp
        .permission_request_kind(&owner, &request.request_id)
        .map_err(|_| AcpIpcError::Unavailable {
            reason: AcpUnavailableReason::CapabilityUnavailable,
            message: safe_message("The permission request is unavailable."),
        })?;
    if sage_acp_service::service::browser_permission::is_browser_request_kind(&kind) {
        // Sage's own browser approvals take neither a reason nor a scope.
        if request.reason.is_some() || request.scope.is_some() {
            return Err(unavailable_choice());
        }
        let choice = match request.decision {
            PermissionChoice::AllowOnce => BrowserPermissionChoice::AllowOnce,
            PermissionChoice::AllowAlways => {
                return Err(AcpIpcError::Unavailable {
                    reason: AcpUnavailableReason::CapabilityUnavailable,
                    message: safe_message("This browser permission choice is unavailable."),
                });
            }
            PermissionChoice::AllowForOriginSession => {
                BrowserPermissionChoice::AllowForOriginSession
            }
            PermissionChoice::AllowDeveloperMode => BrowserPermissionChoice::AllowDeveloperMode,
            PermissionChoice::Deny => BrowserPermissionChoice::Deny,
            PermissionChoice::Ask => {
                return Err(AcpIpcError::Unavailable {
                    reason: AcpUnavailableReason::CapabilityUnavailable,
                    message: safe_message("This browser permission choice is unavailable."),
                });
            }
        };
        let response = state
            .acp
            .resolve_browser_permission_decision(owner, request.request_id, choice)
            .map_err(|_| AcpIpcError::Unavailable {
                reason: AcpUnavailableReason::CapabilityUnavailable,
                message: safe_message("The browser permission request is unavailable."),
            })?;
        return serde_json::to_value(response).map_err(|_| AcpIpcError::Internal {
            message: safe_message("The permission response could not be encoded."),
        });
    }
    let decision = harness_decision(
        request.decision,
        request.reason.as_deref(),
        request.scope.as_deref(),
    )?;
    let response = state
        .acp
        .resolve_permission_decision(PermissionDecisionIntent {
            project_id: request.project_id,
            chat_id: request.chat_id,
            session_id: request.session_id,
            turn_id: request.turn_id,
            runtime_epoch: request.runtime_epoch,
            request_id: request.request_id,
            decision,
        })
        .map_err(|_| AcpIpcError::Unavailable {
            reason: AcpUnavailableReason::CapabilityUnavailable,
            message: safe_message("The permission runtime is unavailable."),
        })?;
    serde_json::to_value(response).map_err(|_| AcpIpcError::Internal {
        message: safe_message("The permission response could not be encoded."),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::ResolvePermissionDecisionRequest;

    #[test]
    fn decision_request_requires_the_exact_six_field_identity() {
        let request: ResolvePermissionDecisionRequest = serde_json::from_value(json!({
            "projectId": "project-one",
            "chatId": "chat-one",
            "sessionId": "session-one",
            "turnId": "turn-one",
            "runtimeEpoch": "7",
            "requestId": "request-one",
            "decision": "deny"
        }))
        .unwrap();

        assert_eq!(request.project_id.as_str(), "project-one");
        assert_eq!(request.chat_id.as_str(), "chat-one");
        assert_eq!(request.session_id.as_str(), "session-one");
        assert_eq!(request.turn_id.as_str(), "turn-one");
        assert_eq!(request.runtime_epoch.get(), 7);
        assert_eq!(request.request_id.as_str(), "request-one");
    }

    #[test]
    fn malformed_or_partial_decision_identity_is_rejected_at_deserialization() {
        let exact = json!({
            "projectId": "project-one",
            "chatId": "chat-one",
            "sessionId": "session-one",
            "turnId": "turn-one",
            "runtimeEpoch": "7",
            "requestId": "request-one",
            "decision": "deny"
        });
        for malformed in [
            json!({"projectId": "project-one", "chatId": "chat-one", "sessionId": "session-one", "runtimeEpoch": "7", "requestId": "request-one", "decision": "deny"}),
            json!({"projectId": "project-one", "chatId": "chat-one", "sessionId": "session-one", "turnId": "turn-one", "requestId": "request-one", "decision": "deny"}),
            json!({"projectId": "", "chatId": "chat-one", "sessionId": "session-one", "turnId": "turn-one", "runtimeEpoch": "7", "requestId": "request-one", "decision": "deny"}),
            json!({"projectId": "project-one", "chatId": "chat-one", "sessionId": "session-one", "turnId": "turn-one", "runtimeEpoch": 7, "requestId": "request-one", "decision": "deny"}),
            json!({"projectId": "project-one", "chatId": "chat-one", "sessionId": "session-one", "turnId": "turn-one", "runtimeEpoch": "9223372036854775808", "requestId": "request-one", "decision": "deny"}),
            json!({"projectId": "project-one", "chatId": "chat-one", "sessionId": "session-one", "turnId": "turn-one", "runtimeEpoch": "7", "requestId": "request-one", "decision": "deny", "policy": "allow"}),
        ] {
            assert!(serde_json::from_value::<ResolvePermissionDecisionRequest>(malformed).is_err());
        }
        assert!(serde_json::from_value::<ResolvePermissionDecisionRequest>(exact).is_ok());
    }

    #[test]
    fn a_deny_carries_its_trimmed_reason_and_an_allow_always_its_scope() {
        use super::{PermissionChoice, harness_decision};
        use sage_acp_protocol::permissions::PermissionDecision;
        let request: ResolvePermissionDecisionRequest = serde_json::from_value(json!({
            "projectId": "project-one",
            "chatId": "chat-one",
            "sessionId": "session-one",
            "turnId": "turn-one",
            "runtimeEpoch": "7",
            "requestId": "request-one",
            "decision": "deny",
            "reason": "  try the read-only query first "
        }))
        .unwrap();
        let decision = harness_decision(
            request.decision,
            request.reason.as_deref(),
            request.scope.as_deref(),
        )
        .unwrap();
        assert_eq!(
            decision.deny_reason(),
            Some("try the read-only query first")
        );
        assert_eq!(
            harness_decision(PermissionChoice::Deny, Some("   "), None).unwrap(),
            PermissionDecision::DENY
        );
        let PermissionDecision::AllowAlways(Some(scope)) =
            harness_decision(PermissionChoice::AllowAlways, None, Some("session")).unwrap()
        else {
            panic!("scope lost");
        };
        assert_eq!(scope.as_str(), "session");
    }

    #[test]
    fn an_oversized_reason_or_a_misplaced_reason_or_scope_is_refused() {
        use super::{PermissionChoice, harness_decision};
        let oversized = "x".repeat(2049);
        assert!(harness_decision(PermissionChoice::Deny, Some(&oversized), None).is_err());
        assert!(harness_decision(PermissionChoice::Deny, Some(&oversized[..2048]), None).is_ok());
        assert!(harness_decision(PermissionChoice::AllowOnce, Some("why"), None).is_err());
        assert!(harness_decision(PermissionChoice::Deny, None, Some("session")).is_err());
        assert!(
            harness_decision(PermissionChoice::AllowAlways, None, Some(&"s".repeat(65))).is_err()
        );
    }

    #[test]
    fn browser_origin_session_choice_is_accepted_on_the_wire() {
        let request: ResolvePermissionDecisionRequest = serde_json::from_value(json!({
            "projectId": "project-one",
            "chatId": "chat-one",
            "sessionId": "session-one",
            "turnId": "turn-one",
            "runtimeEpoch": "7",
            "requestId": "request-one",
            "decision": "allowForOriginSession"
        }))
        .unwrap();
        assert!(matches!(
            request.decision,
            super::PermissionChoice::AllowForOriginSession
        ));
    }
}

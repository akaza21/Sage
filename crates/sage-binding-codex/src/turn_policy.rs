use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessCharacterisation;
use serde_json::{Map, Value, json};

use super::request::RequestError;
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TurnSettings<'a> {
    pub model: Option<&'a sage_acp_protocol::intent::ModelId>,
    pub effort: Option<&'a sage_acp_protocol::contract::RequiredText<512>>,
    pub thread_model: Option<&'a sage_acp_protocol::intent::ModelId>,
    pub collaboration: Option<Collaboration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Collaboration {
    Plan,
    Default,
}

impl TurnSettings<'_> {
    pub(super) fn write_into(&self, params: &mut Value) -> Result<(), RequestError> {
        if let Some(model) = self.model {
            params["model"] = json!(model.as_str());
        }
        if let Some(effort) = self.effort {
            params["effort"] = json!(effort.as_str());
        }
        if let Some(collaboration) = self.collaboration {
            let model = self
                .thread_model
                .ok_or(RequestError::UnsupportedAccessMode)?;
            params["collaborationMode"] = json!({
                "mode": match collaboration {
                    Collaboration::Plan => "plan",
                    Collaboration::Default => "default",
                },
                "settings": {
                    "model": model.as_str(),
                    "reasoning_effort": self.effort.map(|effort| effort.as_str()),
                },
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnPolicySurface {
    Unsupported,
    Supported,
}

impl TurnPolicySurface {
    pub(super) fn from_identity(
        observed: Option<HarnessCharacterisation>,
        runtime_version: &str,
    ) -> Self {
        let supported = match observed {
            Some(characterisation) => {
                characterisation.runs_tested_features()
                    && sage_acp_protocol::codex_compatibility::codex_build_policy(runtime_version)
                        .access_policy
            }
            None => runtime_version == PINNED_CODEX_VERSION,
        };
        if supported {
            Self::Supported
        } else {
            Self::Unsupported
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ApprovalPolicy {
    Never,
    OnRequest,
    Untrusted,
    McpQuestionsOnly,
}

impl ApprovalPolicy {
    pub(super) fn wire(self) -> Value {
        match self {
            Self::Never => json!("never"),
            Self::OnRequest => json!("on-request"),
            Self::Untrusted => json!("untrusted"),
            Self::McpQuestionsOnly => json!({"granular": {
                "mcp_elicitations": true,
                "request_permissions": false,
                "rules": false,
                "sandbox_approval": false,
                "skill_approval": false,
            }}),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TurnRequestPolicy {
    pub(super) approval: ApprovalPolicy,
    pub(super) reviewer: &'static str,
    pub(super) sandbox: &'static str,
    pub(super) network_access: Option<bool>,
}

pub(super) const ASK_APPROVAL: ApprovalPolicy = if sage_acp_core::CODEX_ASK_NATIVE_APPROVAL_PROVEN {
    ApprovalPolicy::Untrusted
} else {
    ApprovalPolicy::OnRequest
};
const READ_ONLY: TurnRequestPolicy = TurnRequestPolicy {
    approval: ApprovalPolicy::OnRequest,
    reviewer: "user",
    sandbox: "readOnly",
    network_access: Some(false),
};
const READ_ONLY_WITHOUT_QUESTIONS: TurnRequestPolicy = TurnRequestPolicy {
    approval: ApprovalPolicy::Never,
    ..READ_ONLY
};
const ASK: TurnRequestPolicy = TurnRequestPolicy {
    approval: ASK_APPROVAL,
    ..READ_ONLY
};
const WORKSPACE_WRITE: TurnRequestPolicy = TurnRequestPolicy {
    approval: ApprovalPolicy::Never,
    reviewer: "user",
    sandbox: "workspaceWrite",
    network_access: Some(false),
};
const ACCEPT_EDITS: TurnRequestPolicy = TurnRequestPolicy {
    approval: ApprovalPolicy::OnRequest,
    ..WORKSPACE_WRITE
};
const AUTO: TurnRequestPolicy = TurnRequestPolicy {
    reviewer: "auto_review",
    ..ACCEPT_EDITS
};
const FULL_ACCESS: TurnRequestPolicy = TurnRequestPolicy {
    approval: ApprovalPolicy::McpQuestionsOnly,
    reviewer: "user",
    sandbox: "dangerFullAccess",
    network_access: None,
};

pub(super) fn turn_policy(
    surface: TurnPolicySurface,
    mode: SessionAccessMode,
) -> Result<TurnRequestPolicy, RequestError> {
    let policy = match (surface, mode) {
        (TurnPolicySurface::Supported, SessionAccessMode::ReadOnly | SessionAccessMode::Plan) => {
            READ_ONLY
        }
        (TurnPolicySurface::Unsupported, SessionAccessMode::ReadOnly) => {
            READ_ONLY_WITHOUT_QUESTIONS
        }
        (TurnPolicySurface::Supported, SessionAccessMode::Ask) => ASK,
        (TurnPolicySurface::Supported, SessionAccessMode::WorkspaceWrite) => WORKSPACE_WRITE,
        (TurnPolicySurface::Supported, SessionAccessMode::AcceptEdits) => ACCEPT_EDITS,
        (TurnPolicySurface::Supported, SessionAccessMode::Auto) => AUTO,
        (TurnPolicySurface::Supported, SessionAccessMode::FullAccess) => FULL_ACCESS,
        _ => return Err(RequestError::UnsupportedAccessMode),
    };
    Ok(policy)
}

pub(super) fn modes_forbidden_by(requirements: &Map<String, Value>) -> Vec<SessionAccessMode> {
    let allows = |list: &str, wanted: Value| {
        (requirements.get(list).and_then(Value::as_array))
            .is_none_or(|allowed| allowed.contains(&wanted))
    };
    [
        SessionAccessMode::ReadOnly,
        SessionAccessMode::Ask,
        SessionAccessMode::WorkspaceWrite,
        SessionAccessMode::AcceptEdits,
        SessionAccessMode::Auto,
        SessionAccessMode::FullAccess,
    ]
    .into_iter()
    .filter(|mode| {
        turn_policy(TurnPolicySurface::Supported, *mode).is_ok_and(|policy| {
            let sandbox = match policy.sandbox {
                "readOnly" => "read-only",
                "workspaceWrite" => "workspace-write",
                _ => "danger-full-access",
            };
            !(allows("allowedApprovalPolicies", policy.approval.wire())
                && allows("allowedApprovalsReviewers", policy.reviewer.into())
                && allows("allowedSandboxModes", sandbox.into()))
        })
    })
    .collect()
}

pub(super) fn validate_turn_policy(
    surface: TurnPolicySurface,
    mode: SessionAccessMode,
    candidate: TurnRequestPolicy,
) -> Result<(), RequestError> {
    if turn_policy(surface, mode)? == candidate {
        Ok(())
    } else {
        Err(RequestError::UnsupportedAccessMode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_core::Prompt;
    use sage_acp_protocol::contract::RequiredText;

    #[test]
    fn the_turn_policy_admits_floor_versions_and_blocks_uncharacterised_builds() {
        use HarnessCharacterisation::{Characterised, NewerThanTested, Uncharacterised};
        for (observed, runtime_version, expected) in [
            (
                Some(Characterised),
                PINNED_CODEX_VERSION,
                TurnPolicySurface::Supported,
            ),
            (
                Some(NewerThanTested),
                "0.175.0",
                TurnPolicySurface::Supported,
            ),
            (
                Some(NewerThanTested),
                "99.0.0",
                TurnPolicySurface::Unsupported,
            ),
            (
                Some(NewerThanTested),
                "0.166.9",
                TurnPolicySurface::Unsupported,
            ),
            (
                Some(Uncharacterised),
                PINNED_CODEX_VERSION,
                TurnPolicySurface::Unsupported,
            ),
            (None, PINNED_CODEX_VERSION, TurnPolicySurface::Supported),
            (None, "99.0.0", TurnPolicySurface::Unsupported),
        ] {
            assert_eq!(
                TurnPolicySurface::from_identity(observed, runtime_version),
                expected,
                "{observed:?} {runtime_version}"
            );
        }
    }

    #[test]
    fn advertised_codex_policies_emit_the_enforced_sandbox() {
        for capability in sage_acp_core::admitted_modes(
            "codex-app-server",
            sage_acp_protocol::codex_compatibility::codex_build_policy(PINNED_CODEX_VERSION)
                .access_policy,
            Err(sage_acp_core::Unavailable::UnsupportedVersion),
        ) {
            let request = super::super::request::OutgoingRequest::turn_start_with_access_mode(
                2,
                &RequiredText::new("thread", "thread-1").unwrap(),
                &Prompt::new("prompt", "inspect").unwrap(),
                &RequiredText::new("client", "client-policy").unwrap(),
                capability.id,
                TurnPolicySurface::Supported,
                TurnSettings::default(),
            )
            .unwrap();
            let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
            let sandbox = match capability.id {
                SessionAccessMode::FullAccess => "dangerFullAccess",
                SessionAccessMode::ReadOnly | SessionAccessMode::Ask => "readOnly",
                _ => "workspaceWrite",
            };
            let approval = match capability.id {
                SessionAccessMode::Ask => ApprovalPolicy::Untrusted,
                SessionAccessMode::ReadOnly
                | SessionAccessMode::AcceptEdits
                | SessionAccessMode::Auto => ApprovalPolicy::OnRequest,
                SessionAccessMode::FullAccess => ApprovalPolicy::McpQuestionsOnly,
                _ => ApprovalPolicy::Never,
            };
            assert_eq!(wire["params"]["approvalPolicy"], approval.wire());
            assert_eq!(wire["params"]["sandboxPolicy"]["type"], sandbox);
            if capability.id == SessionAccessMode::FullAccess {
                assert_eq!(
                    wire["params"]["sandboxPolicy"],
                    serde_json::json!({"type":"dangerFullAccess"})
                );
            } else {
                assert_eq!(wire["params"]["sandboxPolicy"]["networkAccess"], false);
            }
            if capability.id == SessionAccessMode::WorkspaceWrite {
                assert_eq!(
                    wire["params"]["sandboxPolicy"],
                    serde_json::json!({"type":"workspaceWrite","networkAccess":false})
                );
                assert_eq!(
                    capability.description,
                    "Edits and commands run without asking inside the workspace and temp folders; no network access."
                );
            }
        }
    }

    #[test]
    fn each_asking_mode_sends_its_own_approval_policy_reviewer_and_sandbox() {
        use SessionAccessMode::{AcceptEdits, Ask, Auto};
        for (mode, approval, reviewer, sandbox) in [
            (Ask, ASK_APPROVAL, "user", "readOnly"),
            (
                AcceptEdits,
                ApprovalPolicy::OnRequest,
                "user",
                "workspaceWrite",
            ),
            (
                Auto,
                ApprovalPolicy::OnRequest,
                "auto_review",
                "workspaceWrite",
            ),
        ] {
            let request = super::super::request::OutgoingRequest::turn_start_with_access_mode(
                2,
                &RequiredText::new("thread", "thread-1").unwrap(),
                &Prompt::new("prompt", "inspect").unwrap(),
                &RequiredText::new("client", "client-ask").unwrap(),
                mode,
                TurnPolicySurface::Supported,
                TurnSettings::default(),
            )
            .unwrap();
            let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
            assert_eq!(wire["params"]["approvalPolicy"], approval.wire());
            assert_eq!(wire["params"]["approvalsReviewer"], reviewer);
            assert_eq!(
                wire["params"]["sandboxPolicy"],
                serde_json::json!({"type":sandbox,"networkAccess":false})
            );
            assert!(wire["params"].get("collaborationMode").is_none());
        }
    }

    #[test]
    fn managed_requirements_forbid_the_modes_codex_would_refuse() {
        use SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, ReadOnly, WorkspaceWrite};
        for (requirements, forbidden) in [
            (serde_json::json!({"allowedSandboxModes":null}), vec![]),
            (
                serde_json::json!({"allowedSandboxModes":["read-only","workspace-write"]}),
                vec![FullAccess],
            ),
            (
                serde_json::json!({
                    "allowedApprovalPolicies":["untrusted","on-request"],
                    "allowedApprovalsReviewers":["user"]
                }),
                vec![WorkspaceWrite, Auto, FullAccess],
            ),
            (
                serde_json::json!({"allowedApprovalPolicies":["never","on-request"]}),
                vec![Ask, FullAccess],
            ),
            (
                serde_json::json!({
                    "allowedApprovalPolicies":[ApprovalPolicy::McpQuestionsOnly.wire()]
                }),
                vec![ReadOnly, Ask, WorkspaceWrite, AcceptEdits, Auto],
            ),
        ] {
            let requirements = requirements.as_object().unwrap();
            assert_eq!(modes_forbidden_by(requirements), forbidden);
        }
    }

    #[test]
    fn pinned_policy_rejects_mixed_approval_and_write_sandbox() {
        assert_eq!(
            validate_turn_policy(
                TurnPolicySurface::Supported,
                SessionAccessMode::Ask,
                TurnRequestPolicy {
                    approval: ApprovalPolicy::OnRequest,
                    reviewer: "user",
                    sandbox: "workspaceWrite",
                    network_access: Some(false),
                },
            ),
            Err(RequestError::UnsupportedAccessMode)
        );
    }
}

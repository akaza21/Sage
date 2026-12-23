use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessCharacterisation;
use serde_json::{Value, json};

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
pub(super) struct TurnRequestPolicy {
    pub(super) approval: &'static str,
    pub(super) sandbox: &'static str,
    pub(super) network_access: Option<bool>,
}

const READ_ONLY: TurnRequestPolicy = TurnRequestPolicy {
    approval: "never",
    sandbox: "readOnly",
    network_access: Some(false),
};
const ASK: TurnRequestPolicy = TurnRequestPolicy {
    approval: "on-request",
    sandbox: "readOnly",
    network_access: Some(false),
};
const WORKSPACE_WRITE: TurnRequestPolicy = TurnRequestPolicy {
    approval: "never",
    sandbox: "workspaceWrite",
    network_access: Some(false),
};
const FULL_ACCESS: TurnRequestPolicy = TurnRequestPolicy {
    approval: "never",
    sandbox: "dangerFullAccess",
    network_access: None,
};

pub(super) fn turn_policy(
    surface: TurnPolicySurface,
    mode: SessionAccessMode,
) -> Result<TurnRequestPolicy, RequestError> {
    let policy = match (surface, mode) {
        (_, SessionAccessMode::ReadOnly)
        | (TurnPolicySurface::Supported, SessionAccessMode::Plan) => READ_ONLY,
        (TurnPolicySurface::Supported, SessionAccessMode::Ask) => ASK,
        (TurnPolicySurface::Supported, SessionAccessMode::WorkspaceWrite) => WORKSPACE_WRITE,
        (TurnPolicySurface::Supported, SessionAccessMode::FullAccess) => FULL_ACCESS,
        _ => return Err(RequestError::UnsupportedAccessMode),
    };
    Ok(policy)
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
                SessionAccessMode::WorkspaceWrite => "workspaceWrite",
                SessionAccessMode::FullAccess => "dangerFullAccess",
                _ => "readOnly",
            };
            assert_eq!(wire["params"]["approvalPolicy"], "never");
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
    fn pinned_ask_turn_uses_read_only_sandbox() {
        let request = super::super::request::OutgoingRequest::turn_start_with_access_mode(
            2,
            &RequiredText::new("thread", "thread-1").unwrap(),
            &Prompt::new("prompt", "inspect").unwrap(),
            &RequiredText::new("client", "client-ask").unwrap(),
            SessionAccessMode::Ask,
            TurnPolicySurface::Supported,
            TurnSettings::default(),
        )
        .unwrap();
        let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
        assert_eq!(wire["params"]["approvalPolicy"], "on-request");
        assert_eq!(wire["params"]["sandboxPolicy"]["type"], "readOnly");
        assert_eq!(wire["params"]["sandboxPolicy"]["networkAccess"], false);
        assert!(wire["params"].get("collaborationMode").is_none());
    }

    #[test]
    fn pinned_policy_rejects_mixed_approval_and_write_sandbox() {
        assert_eq!(
            validate_turn_policy(
                TurnPolicySurface::Supported,
                SessionAccessMode::Ask,
                TurnRequestPolicy {
                    approval: "on-request",
                    sandbox: "workspaceWrite",
                    network_access: Some(false),
                },
            ),
            Err(RequestError::UnsupportedAccessMode)
        );
    }
}

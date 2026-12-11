use serde_json::json;

use sage_acp_core::{ReviewTarget, SessionAction};
use sage_acp_protocol::contract::RequiredText;

use super::{OutgoingRequest, RequestError, RequestKind};

impl OutgoingRequest {
    pub fn session_action(
        id: u64,
        thread_id: &RequiredText<512>,
        action: &SessionAction,
    ) -> Result<Self, RequestError> {
        match action {
            SessionAction::Compact {} => Self::build(
                id,
                RequestKind::Compact,
                json!({"threadId": thread_id.as_str()}),
            ),
            SessionAction::Review { target } => Self::build(
                id,
                RequestKind::Review,
                json!({
                    "threadId": thread_id.as_str(),
                    "target": review_target(target),
                    "delivery": "inline"
                }),
            ),
        }
    }
}

fn review_target(target: &ReviewTarget) -> serde_json::Value {
    match target {
        ReviewTarget::UncommittedChanges {} => json!({"type": "uncommittedChanges"}),
        ReviewTarget::BaseBranch { branch } => {
            json!({"type": "baseBranch", "branch": branch.as_str()})
        }
        ReviewTarget::Commit { sha } => json!({"type": "commit", "sha": sha.as_str()}),
        ReviewTarget::Custom { instructions } => {
            json!({"type": "custom", "instructions": instructions.as_str()})
        }
    }
}

use serde_json::{Value, json};

use sage_acp_core::{ReviewTarget, SessionAction};
use sage_acp_protocol::intent::ExternalId;

use super::{OutgoingRequest, RequestError, RequestKind};

impl OutgoingRequest {
    pub fn session_action(
        id: u64,
        thread_id: &ExternalId,
        action: &SessionAction,
    ) -> Result<Self, RequestError> {
        let (kind, params) = match action {
            SessionAction::Compact {} => (RequestKind::Compact, json!({})),
            SessionAction::Review { target } => (
                RequestKind::Review,
                json!({"target": review_target(target), "delivery": "inline"}),
            ),
        };
        Self::on_thread(id, kind, thread_id, params)
    }
}

fn review_target(target: &ReviewTarget) -> Value {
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

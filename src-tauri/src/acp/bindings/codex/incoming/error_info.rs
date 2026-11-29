//! Codex's `codexErrorInfo` on a failed Turn, read into the shared terminal
//! reason and a fixed remediation every harness's failure card shows.

use serde_json::{Map, Value};

use sage_acp_protocol::{contract::SafeText, lifecycle::TurnTerminalReason};

use super::{ScopedExternalId, support::sanitize};

const SIGN_IN: &str = "Sign in to Codex again, then retry.";
const USAGE_LIMIT: &str = "You reached your Codex usage limit. Retry after it resets.";
const SESSION_BUDGET: &str = "This session used up its budget. Start a new chat to continue.";
const SPEND_LIMIT: &str = "An OpenAI spend limit was reached. Raise the limit, then retry.";
const RATE_LIMIT: &str = "Too many requests right now. Wait a moment, then retry.";
const CONTEXT_WINDOW: &str =
    "The conversation no longer fits the model's context window. Compact it or start a new chat.";
const CONNECTION: &str = "The connection to the model dropped. Check your network, then retry.";
const SERVICE_BUSY: &str = "The model service is busy or failed. Retry in a moment.";
const MODEL_MISSING: &str = "The selected model is not available. Choose another model.";

/// Why a Codex Turn failed, in the shared reason vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailureReason {
    pub(crate) id: ScopedExternalId,
    pub(crate) reason: TurnTerminalReason,
    pub(crate) message: Option<SafeText<8192>>,
    pub(crate) remediation: Option<&'static str>,
}

impl FailureReason {
    /// The ChatGPT or API-key sign-in stopped working mid-turn.
    pub(crate) fn lost_sign_in(&self) -> bool {
        self.reason == TurnTerminalReason::AuthRequired
    }
}

/// The failure for a `TurnError`, or `None` when Codex gave no
/// `codexErrorInfo`. A variant Sage does not know is `Other`.
pub(super) fn failure_reason(
    id: ScopedExternalId,
    error: &Map<String, Value>,
    message: &str,
) -> Option<FailureReason> {
    let info = error.get("codexErrorInfo").filter(|info| !info.is_null())?;
    // A data-carrying variant is a one-member object keyed by its name.
    let (variant, http_status) = match info {
        Value::String(name) => (Some(name.as_str()), None),
        Value::Object(map) if map.len() == 1 => {
            let (name, body) = map.iter().next().expect("single variant entry");
            let status = body.get("httpStatusCode").and_then(Value::as_u64);
            (Some(name.as_str()), status)
        }
        _ => (None, None),
    };
    let (mut reason, mut remediation) = classify(variant.unwrap_or_default(), http_status);
    let formatted = crate::acp::runtime::error_format::format_provider_error(message);
    if remediation.is_none() {
        reason = formatted.reason;
        remediation = formatted.remediation;
    }
    let clean_msg = if formatted.had_raw_json {
        formatted.headline
    } else {
        sanitize(message)
    };
    Some(FailureReason {
        id,
        reason,
        message: SafeText::new("turnTerminalReasonMessage", clean_msg).ok(),
        remediation,
    })
}

pub(super) fn fallback_failure_reason(
    id: ScopedExternalId,
    message: &str,
) -> Option<FailureReason> {
    let formatted = crate::acp::runtime::error_format::format_provider_error(message);
    if formatted.category == crate::acp::runtime::error_format::ErrorCategory::Other
        && !formatted.had_raw_json
    {
        return None;
    }
    let clean_msg = if formatted.had_raw_json {
        formatted.headline
    } else {
        sanitize(message)
    };
    Some(FailureReason {
        id,
        reason: formatted.reason,
        message: SafeText::new("turnTerminalReasonMessage", clean_msg).ok(),
        remediation: formatted.remediation,
    })
}

fn classify(variant: &str, http_status: Option<u64>) -> (TurnTerminalReason, Option<&'static str>) {
    use TurnTerminalReason::{AuthRequired, Other};
    match variant {
        "unauthorized" => (AuthRequired, Some(SIGN_IN)),
        "usageLimitExceeded" => (Other, Some(USAGE_LIMIT)),
        "sessionBudgetExceeded" => (Other, Some(SESSION_BUDGET)),
        "apiKeySpendLimitExceeded"
        | "projectSpendLimitExceeded"
        | "organizationSpendLimitExceeded" => (Other, Some(SPEND_LIMIT)),
        "rateLimitExceeded" => (Other, Some(RATE_LIMIT)),
        "contextWindowExceeded" => (Other, Some(CONTEXT_WINDOW)),
        "httpConnectionFailed"
        | "responseStreamConnectionFailed"
        | "responseStreamDisconnected"
        | "responseTooManyFailedAttempts"
            if http_status == Some(401) =>
        {
            (AuthRequired, Some(SIGN_IN))
        }
        "httpConnectionFailed"
        | "responseStreamConnectionFailed"
        | "responseStreamDisconnected"
        | "responseTooManyFailedAttempts" => (Other, Some(CONNECTION)),
        "serverOverloaded" | "internalServerError" => (Other, Some(SERVICE_BUSY)),
        "modelNotFound" => (Other, Some(MODEL_MISSING)),
        // Policy refusals carry their own wording; the rest have no action
        // Sage can name.
        _ => (Other, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::bindings::codex::state::{ExternalKind, ScopedExternalId};
    use sage_acp_protocol::{
        contract::{RuntimeEpoch, SageAgentSessionId},
        intent::ExternalId,
    };

    #[test]
    fn fallback_classifies_provider_json_without_codex_error_info() {
        let id = ScopedExternalId {
            binding_digest: [0; 32],
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            session_id: SageAgentSessionId::parse("s1").unwrap(),
            turn_id: None,
            turn_client_message_id: None,
            kind: ExternalKind::Turn,
            external_id: ExternalId::new("tid", "t1").unwrap(),
        };
        let auth = fallback_failure_reason(
            id.clone(),
            r#"401 {"error":{"type":"authentication_error","message":"Token expired"}}"#,
        )
        .expect("auth fallback");
        assert_eq!(auth.reason, TurnTerminalReason::AuthRequired);
        assert!(auth.message.unwrap().as_str().contains("Token expired"));
        assert!(auth.remediation.is_some());

        assert!(fallback_failure_reason(id, "Generic fatal cause").is_none());
    }
}

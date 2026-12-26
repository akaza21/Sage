use sage_acp_core::{ErrorCategory, MessageFields, format_provider_error};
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureReason {
    pub id: ScopedExternalId,
    pub reason: TurnTerminalReason,
    pub message: Option<SafeText<8192>>,
    pub remediation: Option<&'static str>,
}

impl FailureReason {
    pub(crate) fn lost_sign_in(&self) -> bool {
        self.reason == TurnTerminalReason::AuthRequired
    }
}

pub(super) fn failure_reason(
    id: ScopedExternalId,
    error: &Map<String, Value>,
    message: &str,
) -> Option<FailureReason> {
    let formatted = format_provider_error(message);
    let (reason, remediation) = match error.get("codexErrorInfo") {
        None | Some(Value::Null) => {
            if formatted.category == ErrorCategory::Other && !formatted.had_raw_json {
                return None;
            }
            None
        }
        Some(Value::String(name)) => classify(name, None),
        Some(Value::Object(map)) if map.len() == 1 => map
            .iter()
            .next()
            .and_then(|(name, body)| classify(name, body.number("httpStatusCode"))),
        Some(_) => None,
    }
    .map_or(
        (formatted.reason, formatted.remediation),
        |(reason, remediation)| (reason, Some(remediation)),
    );
    let message = if formatted.had_raw_json {
        formatted.headline
    } else {
        sanitize(message)
    };
    Some(FailureReason {
        id,
        reason,
        message: SafeText::new("turnTerminalReasonMessage", message).ok(),
        remediation,
    })
}

fn classify(variant: &str, http_status: Option<u64>) -> Option<(TurnTerminalReason, &'static str)> {
    use TurnTerminalReason::{AuthRequired, Other};
    Some(match variant {
        "unauthorized" => (AuthRequired, SIGN_IN),
        "usageLimitExceeded" => (Other, USAGE_LIMIT),
        "sessionBudgetExceeded" => (Other, SESSION_BUDGET),
        "apiKeySpendLimitExceeded"
        | "projectSpendLimitExceeded"
        | "organizationSpendLimitExceeded" => (Other, SPEND_LIMIT),
        "rateLimitExceeded" => (Other, RATE_LIMIT),
        "contextWindowExceeded" => (Other, CONTEXT_WINDOW),
        "httpConnectionFailed"
        | "responseStreamConnectionFailed"
        | "responseStreamDisconnected"
        | "responseTooManyFailedAttempts" => match http_status {
            Some(401) => (AuthRequired, SIGN_IN),
            _ => (Other, CONNECTION),
        },
        "serverOverloaded" | "internalServerError" => (Other, SERVICE_BUSY),
        "modelNotFound" => (Other, MODEL_MISSING),
        _ => return None,
    })
}

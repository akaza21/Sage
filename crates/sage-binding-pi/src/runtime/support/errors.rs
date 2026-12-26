use super::PiRuntime;
use crate::AdapterError;
use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, FormattedError, OrAdapterError, format_provider_error,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{ErrorKind, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnTerminalReason},
};

const ATTEMPT_FAILURE_CODE: &str = "Attempt failed";

impl PiRuntime {
    pub(super) fn failure_detail(
        &self,
        message: Option<String>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let (reason, headline, remediation) = match message {
            Some(raw) => {
                let (headline, error) = explained(raw);
                let remediation = structured(&error).then_some(error.remediation).flatten();
                (error.reason, Some(headline), remediation)
            }
            None => (TurnTerminalReason::Other, None, None),
        };
        Ok(AdapterEvent::TerminalReason {
            id: self.turn_identity()?,
            reason,
            message: headline
                .map(|msg| SafeText::new("turnTerminalReasonMessage", msg))
                .transpose()
                .or_frame()?,
            remediation,
            resets_at_ms: None,
        })
    }

    pub(super) fn attempt_failed(
        &mut self,
        attempt: u64,
        max_attempts: Option<u64>,
        message: String,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = self.next_local_item("attempt")?;
        let text = if message.trim().is_empty() {
            String::new()
        } else {
            explained(message).0
        };
        let code = match max_attempts {
            Some(maximum) => format!("{ATTEMPT_FAILURE_CODE} (attempt {attempt}/{maximum})"),
            None => format!("{ATTEMPT_FAILURE_CODE} (attempt {attempt})"),
        };
        self.item(
            id,
            ItemLifecycle::Failed,
            None,
            NormalizedPayload::Error {
                kind: Some(ErrorKind::Attempt),
                code: SafeText::new("errorCode", code).or_frame()?,
                message: SafeText::new("errorMessage", text).or_frame()?,
                retryable: false,
                reason: None,
            },
        )
    }

    pub(super) fn rpc_error_event(
        &self,
        code: &str,
        message: Option<String>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let raw = message.unwrap_or_else(|| "Pi RPC command failed".into());
        let formatted = format_provider_error(&raw);
        Ok(AdapterEvent::Error(NormalizedPayload::Error {
            kind: None,
            code: SafeText::new("errorCode", code).or_frame()?,
            message: SafeText::new("errorMessage", formatted.headline).or_frame()?,
            retryable: false,
            reason: None,
        }))
    }
}

fn structured(error: &FormattedError) -> bool {
    error.had_raw_json || error.http_status.is_some()
}

fn explained(raw: String) -> (String, FormattedError) {
    let error = format_provider_error(&raw);
    let headline = if structured(&error) {
        error.headline.clone()
    } else {
        raw
    };
    (headline, error)
}

impl From<AdapterError> for AdapterRuntimeError {
    fn from(error: AdapterError) -> Self {
        match error {
            AdapterError::ConfigMutationRejected => Self::ConfigMutationRejected,
            AdapterError::LaunchNotAdmitted => Self::LaunchUnavailable,
            AdapterError::Malformed | AdapterError::Limit(_) => Self::Frame,
            _ => Self::Operation,
        }
    }
}

use super::PiRuntime;
use crate::AdapterError;
use sage_acp_core::{AdapterEvent, AdapterRuntimeError};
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
        let formatted = message.as_deref().map(sage_acp_core::format_provider_error);
        let (reason, headline, remediation) = match (message, formatted) {
            (Some(raw), Some(fmt)) => {
                let structured = fmt.had_raw_json || fmt.http_status.is_some();
                let headline = if structured { fmt.headline } else { raw };
                let remediation = structured.then_some(fmt.remediation).flatten();
                (fmt.reason, Some(headline), remediation)
            }
            (raw, _) => (TurnTerminalReason::Other, raw, None),
        };
        Ok(AdapterEvent::TerminalReason {
            id: self.turn_identity()?,
            reason,
            message: headline
                .map(|msg| SafeText::new("turnTerminalReasonMessage", msg))
                .transpose()
                .map_err(|_| AdapterRuntimeError::Frame)?,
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
            let formatted = sage_acp_core::format_provider_error(&message);
            if formatted.had_raw_json || formatted.http_status.is_some() {
                formatted.headline
            } else {
                message
            }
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
                code: SafeText::new("errorCode", code).map_err(|_| AdapterRuntimeError::Frame)?,
                message: SafeText::new("errorMessage", text)
                    .map_err(|_| AdapterRuntimeError::Frame)?,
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
        let formatted = sage_acp_core::format_provider_error(&raw);
        Ok(AdapterEvent::Error(NormalizedPayload::Error {
            kind: None,
            code: SafeText::new("errorCode", code).map_err(|_| AdapterRuntimeError::Frame)?,
            message: SafeText::new("errorMessage", formatted.headline)
                .map_err(|_| AdapterRuntimeError::Frame)?,
            retryable: false,
            reason: None,
        }))
    }
}

pub(in crate::runtime) fn map_pi(error: AdapterError) -> AdapterRuntimeError {
    match error {
        AdapterError::ConfigMutationRejected => AdapterRuntimeError::ConfigMutationRejected,
        AdapterError::LaunchNotAdmitted => AdapterRuntimeError::LaunchUnavailable,
        AdapterError::Malformed | AdapterError::Limit(_) => AdapterRuntimeError::Frame,
        _ => AdapterRuntimeError::Operation,
    }
}

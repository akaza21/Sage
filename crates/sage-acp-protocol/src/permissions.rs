use crate::{
    contract::{
        ContractError, RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId,
        SageServerRequestId, SageTurnId,
    },
    intent::ExternalId,
};
#[cfg(any(test, feature = "test-support"))]
use sage_core::limits::LIMITS;

/// This remains a runtime-level value so host and adapter routing never need
/// to know which harness originated the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    Ask,
    AllowOnce,
    /// The always-allow scope the user chose, by the id the request offered
    /// it under; `None` takes the harness's only (or first) always-allow.
    AllowAlways(Option<AlwaysScopeId>),
    /// The user's written reason travels only to harnesses that accept one.
    Deny(Option<DenyReason>),
    /// Answers to a harness question request. It resolves the request the
    /// way an allow does; the answers live only until the reply is built.
    Answer(crate::intent::user_input::UserInputAnswers),
}

impl PermissionDecision {
    /// The stable wire label; it never carries answer text.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::AllowOnce => "allowOnce",
            Self::AllowAlways(_) => "allowAlways",
            Self::Deny(_) => "deny",
            Self::Answer(_) => "answer",
        }
    }

    pub fn resolves_allowed(&self) -> bool {
        matches!(
            self,
            Self::AllowOnce | Self::AllowAlways(_) | Self::Answer(_)
        )
    }

    /// The plain refusal, with no written reason.
    pub const DENY: Self = Self::Deny(None);
    /// The harness's default always-allow.
    pub const ALLOW_ALWAYS: Self = Self::AllowAlways(None);

    /// The written reason of a refusal, if it carries one.
    pub fn deny_reason(&self) -> Option<&str> {
        match self {
            Self::Deny(Some(reason)) => Some(reason.as_str()),
            _ => None,
        }
    }
}

/// The id an adapter gives one always-allow scope it offers.
pub type AlwaysScopeId = SafeText<64>;

/// Longest written refusal reason, in UTF-8 bytes.
pub const DENY_REASON_MAX_BYTES: usize = 2048;

/// A user's written reason for refusing a request. It is user content: its
/// `Debug` never prints the text, and it is never logged or journaled.
#[derive(Clone, PartialEq, Eq)]
pub struct DenyReason(SafeText<DENY_REASON_MAX_BYTES>);

impl DenyReason {
    /// Trims the text; blank text is no reason. Text over the bound is
    /// refused rather than cut, so the harness never sees a partial reason.
    pub fn parse(text: &str) -> Result<Option<Self>, ContractError> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        SafeText::new("denyReason", text).map(|text| Some(Self(text)))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for DenyReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DenyReason(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionIntent {
    pub request_id: SageServerRequestId,
    pub project_id: crate::contract::SageProjectId,
    pub chat_id: crate::contract::SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub binding_digest: String,
    pub external_request_id: ExternalId,
    pub kind: RequiredText<128>,
    /// Version-1 digest of the exact request method/params token identity.
    pub payload_digest: String,
    /// Integrity digest of the bounded normalized payload stored on the Item.
    pub normalized_payload_digest: String,
    pub normalized_payload_json: String,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDisposition {
    ResponseQueued,
    ResolvedDeclined,
    Duplicate,
    TearDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclineCommit {
    Applied,
    IdenticalDuplicate,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, thiserror::Error)]
pub enum PermissionError {
    #[error("permission request identity is invalid")]
    InvalidIntent,
    #[error("permission decline exceeded its one-second deadline")]
    Deadline,
    #[error("durable decline failed")]
    Durable,
    #[error("decline response could not enter the reserved control lane")]
    ControlLane,
}

#[cfg(any(test, feature = "test-support"))]
pub trait PermissionJournal {
    fn commit_decline(
        &mut self,
        intent: &PermissionIntent,
    ) -> Result<DeclineCommit, PermissionError>;
    fn response_queued(&mut self, intent: &PermissionIntent) -> Result<(), PermissionError>;
    fn resolved_declined(&mut self, intent: &PermissionIntent) -> Result<(), PermissionError>;
}

#[cfg(any(test, feature = "test-support"))]
pub trait DeclineTransport {
    fn queue_decline(&mut self, intent: &PermissionIntent) -> Result<(), PermissionError>;
}

#[cfg(any(test, feature = "test-support"))]
pub fn decline_permission<J: PermissionJournal, T: DeclineTransport>(
    journal: &mut J,
    transport: &mut T,
    intent: &PermissionIntent,
    received_millis: u64,
    now_millis: u64,
) -> Result<PermissionDisposition, PermissionError> {
    validate_intent(intent)?;
    if now_millis.saturating_sub(received_millis)
        > LIMITS.deadlines_ms.permission_decline_commit_and_queue
    {
        return Err(PermissionError::Deadline);
    }
    // Durable denial always precedes any response byte.
    match journal.commit_decline(intent) {
        Ok(DeclineCommit::Applied) => {}
        Ok(DeclineCommit::IdenticalDuplicate) => {
            // The original response may already have crossed the process
            // boundary. Never replay it from a duplicate or restart path.
            return Ok(PermissionDisposition::Duplicate);
        }
        Err(_) => return Ok(PermissionDisposition::TearDown),
    }
    if transport.queue_decline(intent).is_err() {
        return Ok(PermissionDisposition::TearDown);
    }
    if journal.response_queued(intent).is_err() {
        return Ok(PermissionDisposition::TearDown);
    }
    Ok(PermissionDisposition::ResponseQueued)
}

/// Advances a decline only after the transport confirms that the response was
/// written. Restart recovery never calls this function and never replays the
/// response.
#[cfg(any(test, feature = "test-support"))]
pub fn decline_written<J: PermissionJournal>(
    journal: &mut J,
    intent: &PermissionIntent,
) -> Result<PermissionDisposition, PermissionError> {
    validate_intent(intent)?;
    if journal.resolved_declined(intent).is_err() {
        return Ok(PermissionDisposition::TearDown);
    }
    Ok(PermissionDisposition::ResolvedDeclined)
}

#[cfg(any(test, feature = "test-support"))]
fn validate_intent(intent: &PermissionIntent) -> Result<(), PermissionError> {
    if intent.runtime_epoch == RuntimeEpoch::ZERO
        || !valid_digest(&intent.binding_digest)
        || !valid_digest(&intent.payload_digest)
        || !valid_digest(&intent.normalized_payload_digest)
        || intent.normalized_payload_json.len() > LIMITS.wire.permission_payload_bytes as usize
        || serde_json::from_str::<serde_json::Value>(&intent.normalized_payload_json).is_err()
    {
        return Err(PermissionError::InvalidIntent);
    }
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deny_reason_is_trimmed_bounded_and_never_debug_printed() {
        assert_eq!(DenyReason::parse("  \n ").unwrap(), None);
        let reason = DenyReason::parse("  use the staging bucket  ")
            .unwrap()
            .unwrap();
        assert_eq!(reason.as_str(), "use the staging bucket");
        let decision = PermissionDecision::Deny(Some(reason));
        assert_eq!(decision.label(), "deny");
        assert_eq!(decision.deny_reason(), Some("use the staging bucket"));
        assert!(!format!("{decision:?}").contains("staging"));
        let at_bound = "\u{e9}".repeat(DENY_REASON_MAX_BYTES / 2);
        assert!(DenyReason::parse(&at_bound).unwrap().is_some());
        assert!(DenyReason::parse(&format!("{at_bound}x")).is_err());
        assert!(DenyReason::parse("a\0b").is_err());
    }
}

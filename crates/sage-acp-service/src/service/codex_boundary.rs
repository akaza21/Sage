#[cfg(any(test, feature = "test-support"))]
use std::time::Duration;
use std::time::Instant;

use sage_binding_acp::ExecutableRefusal;
use sage_binding_codex::{
    CodexAdmissionUnavailable, CodexAuthDeadline, CodexDiscoveryDeadline, CodexDiscoveryRunError,
    NativeApiKey,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexRunError {
    #[error("Codex discovery protocol failed")]
    Protocol,
    #[error("Codex discovery timed out")]
    Timeout,
    #[error("Codex discovery transport ended")]
    Eof,
    #[error("Codex discovery transport failed")]
    Transport,
    #[error("Codex discovery stdout framing failed")]
    Framing,
    #[error("Codex discovery stdout reader overflowed")]
    Overflow,
    #[error("Codex discovery stdout reader disconnected")]
    ReaderDisconnected,
    #[error("Codex discovery stdin write failed")]
    Write,
    #[error("Codex discovery process launch failed")]
    Launch,
    #[error("Codex discovery launch identity verification failed")]
    LaunchIdentity,
    #[error("Codex discovery is unavailable on this platform")]
    Unavailable,
    #[error("Codex discovery binding is not admitted")]
    BindingUnavailable,
    #[error("Codex discovery cannot project the admitted binding's capabilities")]
    CapabilityProjectionUnavailable,
    #[error("Codex discovery authority drifted")]
    Drift,
    #[error("Codex discovery scope is invalid")]
    InvalidScope,
    #[error("Codex discovery is already running")]
    Busy,
    #[error("Codex discovery process cleanup could not prove zero processes")]
    Cleanup,
}

impl From<CodexDiscoveryRunError> for CodexRunError {
    fn from(error: CodexDiscoveryRunError) -> Self {
        match error {
            CodexDiscoveryRunError::Protocol => Self::Protocol,
            CodexDiscoveryRunError::Timeout => Self::Timeout,
            CodexDiscoveryRunError::Eof => Self::Eof,
            CodexDiscoveryRunError::Transport => Self::Transport,
            CodexDiscoveryRunError::Framing => Self::Framing,
            CodexDiscoveryRunError::Overflow => Self::Overflow,
            CodexDiscoveryRunError::ReaderDisconnected => Self::ReaderDisconnected,
            CodexDiscoveryRunError::Write => Self::Write,
            CodexDiscoveryRunError::Launch => Self::Launch,
            CodexDiscoveryRunError::LaunchIdentity => Self::LaunchIdentity,
            CodexDiscoveryRunError::Unavailable => Self::Unavailable,
            CodexDiscoveryRunError::BindingUnavailable => Self::BindingUnavailable,
            CodexDiscoveryRunError::CapabilityProjectionUnavailable => {
                Self::CapabilityProjectionUnavailable
            }
            CodexDiscoveryRunError::Drift => Self::Drift,
            CodexDiscoveryRunError::InvalidScope => Self::InvalidScope,
            CodexDiscoveryRunError::Busy => Self::Busy,
            CodexDiscoveryRunError::Cleanup => Self::Cleanup,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexAdmissionRefusal {
    #[error("the exact Codex Binding has not completed independent Harness Admission")]
    IndependentAdmission,
    #[error("the admitted Codex Binding changed after admission")]
    Drift,
    #[error("the admitted Codex Binding cannot project its capabilities")]
    Projection,
}

impl From<CodexAdmissionUnavailable> for CodexAdmissionRefusal {
    fn from(error: CodexAdmissionUnavailable) -> Self {
        match error {
            CodexAdmissionUnavailable::IndependentAdmission => Self::IndependentAdmission,
            CodexAdmissionUnavailable::Drift => Self::Drift,
            CodexAdmissionUnavailable::Projection(_) => Self::Projection,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CodexDiscoveryWindow(CodexDiscoveryDeadline);

impl CodexDiscoveryWindow {
    pub fn new() -> Result<Self, CodexRunError> {
        CodexDiscoveryDeadline::new()
            .map(Self)
            .map_err(CodexRunError::from)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(operation: Duration, cleanup: Duration) -> Self {
        Self(CodexDiscoveryDeadline::for_test(operation, cleanup))
    }

    pub fn operation_end(self) -> Instant {
        self.0.operation_end()
    }

    pub fn cleanup_end(self) -> Instant {
        self.0.cleanup_end()
    }

    pub(crate) fn binding(self) -> CodexDiscoveryDeadline {
        self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CodexAuthWindow(CodexAuthDeadline);

impl CodexAuthWindow {
    pub fn new() -> Result<Self, CodexRunError> {
        CodexAuthDeadline::new()
            .map(Self)
            .map_err(CodexRunError::from)
    }

    pub fn operation_end(self) -> Instant {
        self.0.operation_end()
    }

    pub fn cleanup_end(self) -> Instant {
        self.0.cleanup_end()
    }

    pub(crate) fn binding(self) -> CodexAuthDeadline {
        self.0
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(transparent)]
pub struct CodexApiKey(NativeApiKey);

impl CodexApiKey {
    pub(crate) fn binding(&self) -> &NativeApiKey {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomExecutableRefusal(ExecutableRefusal);

impl CustomExecutableRefusal {
    pub fn message(&self) -> String {
        self.0.message()
    }
}

impl From<ExecutableRefusal> for CustomExecutableRefusal {
    fn from(refusal: ExecutableRefusal) -> Self {
        Self(refusal)
    }
}

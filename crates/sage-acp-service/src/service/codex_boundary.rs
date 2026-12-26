use sage_binding_acp::ExecutableRefusal;
pub use sage_binding_codex::{
    CodexAdmissionUnavailable as CodexAdmissionRefusal,
    CodexDiscoveryDeadline as CodexDiscoveryWindow, CodexDiscoveryRunError as CodexRunError,
};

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

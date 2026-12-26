use sage_binding_acp::ExecutableRefusal;
use sage_binding_codex::{CodexAdmissionUnavailable, NativeApiKey};
pub use sage_binding_codex::{
    CodexAuthDeadline as CodexAuthWindow, CodexDiscoveryDeadline as CodexDiscoveryWindow,
    CodexDiscoveryRunError as CodexRunError,
};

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

use std::{path::PathBuf, sync::Arc};

use super::{AdmittedCodexBinding, CodexAdmissionUnavailable};
use crate::CodexModelCatalog;
use sage_acp_core::Admission;
use sage_domain::harness::ModelOption;

#[derive(Debug)]
pub(crate) struct CodexRegistrationAuthority {
    pub(super) state: Admission<AdmittedCodexBinding, CodexAdmissionUnavailable>,
    pub(super) models: CodexModelCatalog,
}

#[derive(Debug, Clone)]
pub struct CodexBindingRegistration {
    pub(super) authority: Arc<CodexRegistrationAuthority>,
}

impl CodexBindingRegistration {
    pub(super) fn starting(
        state: Result<Arc<AdmittedCodexBinding>, CodexAdmissionUnavailable>,
    ) -> Self {
        Self {
            authority: Arc::new(CodexRegistrationAuthority {
                state: Admission::new(state, CodexAdmissionUnavailable::Drift),
                models: Default::default(),
            }),
        }
    }

    pub fn authenticate_observed(
        &self,
        executable: PathBuf,
        version: String,
        codex_home: Option<String>,
    ) -> Result<Arc<AdmittedCodexBinding>, CodexAdmissionUnavailable> {
        let candidate = AdmittedCodexBinding::admit_observed(executable, version, codex_home)?;
        self.authority.state.update(|state| {
            let replaced = match state {
                Err(reason) => matches!(
                    reason,
                    CodexAdmissionUnavailable::IndependentAdmission
                        | CodexAdmissionUnavailable::Drift
                ),
                Ok(binding) => binding.is_observed() && !binding.is_same_installation(&candidate),
            };
            replaced.then(|| Ok(Arc::new(candidate)))
        })
    }

    pub fn is_available(&self) -> bool {
        self.authority.state.is_available()
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedCodexBinding>> {
        self.authority.state.current().ok()
    }

    pub fn unavailable(&self) -> Option<CodexAdmissionUnavailable> {
        self.authority.state.unavailable()
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedCodexBinding>, CodexAdmissionUnavailable> {
        self.authority
            .state
            .recheck(|binding| binding.revalidate().is_ok())
    }

    pub fn model_catalog(&self) -> &CodexModelCatalog {
        &self.authority.models
    }

    pub fn signed_out(&self) -> bool {
        self.admitted()
            .is_some_and(|binding| self.authority.models.signed_out(binding.binding_digest()))
    }

    pub fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        let binding = self.admitted()?;
        if probe {
            self.authority.models.probed(&binding)
        } else {
            self.authority.models.known(binding.binding_digest())
        }
    }

    pub fn known_probed_usage(&self) -> Option<sage_acp_protocol::usage::UsageSnapshot> {
        let binding = self.admitted()?;
        self.authority.models.known_usage(binding.binding_digest())
    }

    pub fn probe_usage_outcome(&self) -> sage_acp_protocol::usage::UsageProbeOutcome {
        match self.admitted() {
            Some(binding) => self.authority.models.probe_usage_outcome(&binding),
            None => sage_acp_protocol::usage::UsageProbeOutcome::TransientFailure,
        }
    }

    pub fn invalidate_drift(&self) {
        self.authority
            .state
            .set(Err(CodexAdmissionUnavailable::Drift));
    }

    pub(crate) fn clear_absent(&self) {
        self.authority
            .state
            .set(Err(CodexAdmissionUnavailable::IndependentAdmission));
    }
}

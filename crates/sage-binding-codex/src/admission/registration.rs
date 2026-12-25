use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use super::{AdmittedCodexBinding, CodexAdmissionUnavailable};
use crate::CodexModelCatalog;
use sage_domain::harness::ModelOption;

#[derive(Debug)]
pub(crate) enum CodexRegistrationState {
    Admitted(Arc<AdmittedCodexBinding>),
    Unavailable(CodexAdmissionUnavailable),
}

#[derive(Debug)]
pub(crate) struct CodexRegistrationAuthority {
    pub(super) state: Mutex<CodexRegistrationState>,
    pub(super) models: CodexModelCatalog,
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub(super) fixture_only: bool,
}

#[derive(Debug, Clone)]
pub struct CodexBindingRegistration {
    pub(super) authority: Arc<CodexRegistrationAuthority>,
}

impl CodexBindingRegistration {
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub fn desktop_fixture(
        selection: sage_acp_core::CodexFixtureSelection,
    ) -> Result<Self, CodexAdmissionUnavailable> {
        let binding = Arc::new(AdmittedCodexBinding::admit_desktop_fixture(selection)?);
        Ok(Self {
            authority: Arc::new(CodexRegistrationAuthority {
                state: Mutex::new(CodexRegistrationState::Admitted(binding)),
                models: Default::default(),
                fixture_only: true,
            }),
        })
    }

    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub fn fixture_disabled() -> Self {
        Self {
            authority: Arc::new(CodexRegistrationAuthority {
                state: Mutex::new(CodexRegistrationState::Unavailable(
                    CodexAdmissionUnavailable::IndependentAdmission,
                )),
                models: Default::default(),
                fixture_only: true,
            }),
        }
    }

    pub fn authenticate_observed(
        &self,
        executable: PathBuf,
        version: String,
        codex_home: Option<String>,
    ) -> Result<Arc<AdmittedCodexBinding>, CodexAdmissionUnavailable> {
        if self.is_fixture_only() {
            return Err(CodexAdmissionUnavailable::IndependentAdmission);
        }
        let candidate = Arc::new(AdmittedCodexBinding::admit_observed(
            executable, version, codex_home,
        )?);
        let mut state = self.lock_state();
        match &*state {
            CodexRegistrationState::Unavailable(
                CodexAdmissionUnavailable::IndependentAdmission | CodexAdmissionUnavailable::Drift,
            ) => {
                *state = CodexRegistrationState::Admitted(Arc::clone(&candidate));
                Ok(candidate)
            }
            CodexRegistrationState::Admitted(binding)
                if binding.is_observed() && !binding.is_same_installation(&candidate) =>
            {
                *state = CodexRegistrationState::Admitted(Arc::clone(&candidate));
                Ok(candidate)
            }
            CodexRegistrationState::Unavailable(reason) => Err(*reason),
            CodexRegistrationState::Admitted(binding) => Ok(Arc::clone(binding)),
        }
    }

    pub fn is_available(&self) -> bool {
        matches!(*self.lock_state(), CodexRegistrationState::Admitted(_))
    }

    fn is_fixture_only(&self) -> bool {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        return self.authority.fixture_only;
        #[cfg(not(all(windows, feature = "fixture", debug_assertions)))]
        false
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedCodexBinding>> {
        match &*self.lock_state() {
            CodexRegistrationState::Admitted(binding) => Some(Arc::clone(binding)),
            CodexRegistrationState::Unavailable(_) => None,
        }
    }

    pub fn unavailable(&self) -> Option<CodexAdmissionUnavailable> {
        match *self.lock_state() {
            CodexRegistrationState::Admitted(_) => None,
            CodexRegistrationState::Unavailable(reason) => Some(reason),
        }
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedCodexBinding>, CodexAdmissionUnavailable> {
        let candidate = match &*self.lock_state() {
            CodexRegistrationState::Admitted(binding) => Arc::clone(binding),
            CodexRegistrationState::Unavailable(reason) => return Err(*reason),
        };
        let validation = candidate.revalidate();
        let mut state = self.lock_state();
        match &*state {
            CodexRegistrationState::Admitted(current) if Arc::ptr_eq(current, &candidate) => {
                if validation.is_err() {
                    *state = CodexRegistrationState::Unavailable(CodexAdmissionUnavailable::Drift);
                    Err(CodexAdmissionUnavailable::Drift)
                } else {
                    Ok(candidate)
                }
            }
            CodexRegistrationState::Admitted(_) => Err(CodexAdmissionUnavailable::Drift),
            CodexRegistrationState::Unavailable(reason) => Err(*reason),
        }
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

    pub fn probe_usage(&self) -> Option<sage_acp_protocol::usage::UsageSnapshot> {
        let binding = self.admitted()?;
        self.authority.models.probe_usage(&binding)
    }

    pub fn probe_usage_outcome(&self) -> sage_acp_protocol::usage::UsageProbeOutcome {
        match self.admitted() {
            Some(binding) => self.authority.models.probe_usage_outcome(&binding),
            None => sage_acp_protocol::usage::UsageProbeOutcome::TransientFailure,
        }
    }

    pub fn invalidate_drift(&self) {
        *self.lock_state() = CodexRegistrationState::Unavailable(CodexAdmissionUnavailable::Drift);
    }

    pub(crate) fn clear_absent(&self) {
        if self.is_fixture_only() {
            return;
        }
        *self.lock_state() =
            CodexRegistrationState::Unavailable(CodexAdmissionUnavailable::IndependentAdmission);
    }

    pub(super) fn lock_state(&self) -> MutexGuard<'_, CodexRegistrationState> {
        match self.authority.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                *state = CodexRegistrationState::Unavailable(CodexAdmissionUnavailable::Drift);
                state
            }
        }
    }
}

//! Admission-state dispatch for [`BindingRecord`], extracted from `record.rs`
//! so the registry record stays focused and well under the 400-line ceiling.

use std::sync::Arc;

use sage_acp_protocol::usage::UsageSnapshot;
use sage_domain::harness::{HarnessCharacterisation, ModelOption, OfferedAuthMethod};

use crate::acp::bindings::standard_acp::{CUSTOM_ACP_POLICY_ID, StandardAcpBindingSource};

use super::{
    Admission, AdmittedBinding, AdmittedBindingRecord, BindingRecord, BoundBuild,
    RegistryAdmissionUnavailable,
};

impl BindingRecord {
    /// `None` when the binding lists no models outside a session.
    pub(crate) fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        match &self.admission {
            Admission::ClaudeSdk(registration) => {
                super::super::claude_sdk::launch_models(registration, probe)
            }
            Admission::Codex(registration) => registration.launch_models(probe),
            Admission::Antigravity(registration) => registration.launch_models(probe),
            Admission::PiNative(registration) => registration.launch_models(probe),
            _ => None,
        }
    }

    /// Whether the binding probes its build for models and the latest probe
    /// listed none, so an empty listing is a failure rather than a build
    /// without models.
    pub(crate) fn launch_models_unlisted(&self) -> bool {
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .is_some_and(|binding| crate::acp::bindings::claude::sdk::listing_failed(&binding)),
            Admission::Antigravity(registration) => registration.launch_models_unlisted(),
            _ => false,
        }
    }

    /// The commands the binding's latest passive probe read, for a new-chat
    /// draft before any session reports the live list; `None` for a binding
    /// whose probe reads none.
    pub(crate) fn probed_commands(
        &self,
    ) -> Option<Vec<crate::acp::slash_commands::AvailableCommand>> {
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .and_then(|binding| crate::acp::bindings::claude::sdk::probed_commands(&binding)),
            _ => None,
        }
    }

    pub(crate) fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .and_then(|binding| crate::acp::bindings::claude::sdk::known_usage(&binding)),
            Admission::Codex(registration) => registration.known_probed_usage(),
            Admission::Antigravity(registration) => registration.known_probed_usage(),
            _ => None,
        }
    }

    pub(crate) fn probe_usage(&self) -> Option<UsageSnapshot> {
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .and_then(|binding| crate::acp::bindings::claude::sdk::probe_usage(&binding)),
            Admission::Codex(registration) => registration.probe_usage(),
            Admission::Antigravity(registration) => registration.probe_usage(),
            _ => None,
        }
    }

    pub(crate) fn recorded_sign_in(&self) -> (Option<String>, Vec<OfferedAuthMethod>) {
        match &self.admission {
            Admission::Antigravity(registration) => (
                registration.sign_in_notice(),
                registration.offered_auth_methods(),
            ),
            Admission::CustomAcp(registration) => (
                registration.sign_in_notice(),
                registration.offered_auth_methods(),
            ),
            _ => (None, Vec::new()),
        }
    }

    pub(crate) fn clear_recorded_sign_in(&self) {
        match &self.admission {
            Admission::Antigravity(registration) => registration.clear_sign_in(),
            Admission::CustomAcp(registration) => registration.session_ready(),
            _ => {}
        }
    }

    pub(crate) fn access_policy_binding_id(&self) -> &'static str {
        match &self.admission {
            Admission::Codex(_) => crate::acp::bindings::codex::CODEX_BINDING_ID,
            Admission::ClaudeSdk(_) => crate::acp::bindings::claude::sdk::CLAUDE_SDK_BINDING_ID,
            Admission::OpenCode(_) => crate::acp::bindings::standard_acp::OPENCODE_BINDING_ID,
            Admission::Antigravity(_) => crate::acp::bindings::standard_acp::ANTIGRAVITY_BINDING_ID,
            Admission::CustomAcp(_) => CUSTOM_ACP_POLICY_ID,
            Admission::PiNative(_) => crate::acp::bindings::pi::native_admission::PI_BINDING_ID,
            #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
            Admission::Pi(_) => crate::acp::bindings::pi::fixture_admission::PI_FIXTURE_BINDING_ID,
        }
    }

    pub(crate) fn sends_prompt_blocks(&self) -> bool {
        // The Claude Agent SDK bridge turns an embedded resource into a
        // context text block and a link into an `@path` mention.
        use Admission::{Antigravity, ClaudeSdk, CustomAcp, OpenCode};
        matches!(
            self.admission,
            ClaudeSdk(_) | OpenCode(_) | Antigravity(_) | CustomAcp(_)
        )
    }

    pub(crate) fn admit(&self) -> Result<AdmittedBindingRecord<'_>, RegistryAdmissionUnavailable> {
        let binding = match &self.admission {
            #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
            Admission::Pi(binding) => {
                binding
                    .revalidate()
                    .map_err(|_| RegistryAdmissionUnavailable::Drift)?;
                AdmittedBinding::Pi(binding.clone())
            }
            Admission::Codex(admission) => admission
                .refresh()
                .map(AdmittedBinding::Codex)
                .map_err(RegistryAdmissionUnavailable::Codex)?,
            Admission::ClaudeSdk(admission) => admission
                .refresh()
                .map(AdmittedBinding::ClaudeSdk)
                .map_err(|_| RegistryAdmissionUnavailable::Drift)?,
            Admission::OpenCode(admission) => admission
                .refresh()
                .map(|binding| AdmittedBinding::StandardAcp {
                    source: Arc::clone(admission) as Arc<dyn StandardAcpBindingSource>,
                    binding,
                })
                .map_err(RegistryAdmissionUnavailable::OpenCode)?,
            Admission::Antigravity(admission) => admission
                .refresh()
                .map(|binding| AdmittedBinding::StandardAcp {
                    source: Arc::clone(admission) as Arc<dyn StandardAcpBindingSource>,
                    binding,
                })
                .map_err(RegistryAdmissionUnavailable::Antigravity)?,
            Admission::CustomAcp(admission) => admission
                .refresh()
                .map(|binding| AdmittedBinding::StandardAcp {
                    source: Arc::clone(admission) as Arc<dyn StandardAcpBindingSource>,
                    binding,
                })
                .map_err(RegistryAdmissionUnavailable::CustomAcp)?,
            Admission::PiNative(admission) => admission
                .refresh()
                .map(AdmittedBinding::PiNative)
                .map_err(|_| RegistryAdmissionUnavailable::Drift)?,
        };
        if matches!((&binding, self.wire), (AdmittedBinding::Codex(_), None)) {
            return Err(RegistryAdmissionUnavailable::Drift);
        }
        Ok(AdmittedBindingRecord {
            record: self,
            binding,
        })
    }

    pub(crate) fn admission_available(&self) -> bool {
        match &self.admission {
            #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
            Admission::Pi(binding) => binding.revalidate().is_ok(),
            Admission::Codex(admission) => admission.is_available(),
            Admission::ClaudeSdk(admission) => admission.is_available(),
            Admission::OpenCode(admission) => admission.is_available(),
            Admission::Antigravity(admission) => admission.is_available(),
            Admission::CustomAcp(admission) => admission.admitted().is_some(),
            Admission::PiNative(admission) => admission.is_available(),
        }
    }

    pub(crate) fn bound_build(&self) -> Option<BoundBuild> {
        match &self.admission {
            #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
            Admission::Pi(binding) => binding.revalidate().ok().map(|()| BoundBuild {
                reported_version: crate::acp::bindings::pi::PI_VERSION.into(),
                characterisation: HarnessCharacterisation::Characterised,
                account_model_discovery: false,
                start_mode: None,
            }),
            Admission::Codex(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: binding.characterisation(),
                account_model_discovery: binding.model_discovery_available().unwrap_or(false),
                start_mode: None,
            }),
            Admission::ClaudeSdk(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: binding.characterisation(),
                account_model_discovery: false,
                start_mode: crate::acp::bindings::claude::sdk::known_start_mode(&binding),
            }),
            Admission::OpenCode(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: crate::acp::bindings::characterisation::opencode_characterisation(
                    binding.harness_version(),
                ),
                account_model_discovery: false,
                start_mode: None,
            }),
            Admission::Antigravity(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation:
                    crate::acp::bindings::characterisation::antigravity_characterisation(
                        binding.harness_version(),
                    ),
                account_model_discovery: false,
                start_mode: None,
            }),
            Admission::CustomAcp(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: HarnessCharacterisation::Uncharacterised,
                account_model_discovery: false,
                start_mode: None,
            }),
            Admission::PiNative(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: binding.characterisation(),
                account_model_discovery: false,
                start_mode: None,
            }),
        }
    }
}

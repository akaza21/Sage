use std::sync::Arc;

use sage_acp_protocol::usage::UsageSnapshot;
use sage_domain::harness::{
    HarnessCharacterisation, ModelOption, OfferedAuthKind, OfferedAuthMethod,
};

use sage_binding_acp::{
    AdmittedStandardAcpBinding, CUSTOM_ACP_POLICY_ID, StandardAcpBindingSource,
};

use super::{
    Admission, AdmittedBinding, AdmittedBindingRecord, BindingRecord, BoundBuild,
    RegistryAdmissionUnavailable,
};

impl BindingRecord {
    pub fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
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

    pub fn probed_commands(&self) -> Option<Vec<sage_acp_core::AvailableCommand>> {
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .and_then(|binding| sage_binding_claude::sdk::probed_commands(&binding)),
            _ => None,
        }
    }

    pub fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .and_then(|binding| sage_binding_claude::sdk::known_usage(&binding)),
            Admission::Codex(registration) => registration.known_probed_usage(),
            Admission::Antigravity(registration) => registration.known_probed_usage(),
            _ => None,
        }
    }

    pub fn probe_usage_outcome(&self) -> sage_acp_protocol::usage::UsageProbeOutcome {
        use sage_acp_protocol::usage::UsageProbeOutcome;
        match &self.admission {
            Admission::ClaudeSdk(registration) => registration
                .admitted()
                .map_or(UsageProbeOutcome::TransientFailure, |binding| {
                    sage_binding_claude::sdk::probe_usage_outcome(&binding)
                }),
            Admission::Codex(registration) => registration.probe_usage_outcome(),
            Admission::Antigravity(registration) => registration.probe_usage_outcome(),
            _ => UsageProbeOutcome::TransientFailure,
        }
    }

    pub fn recorded_sign_in(&self) -> (Option<String>, Vec<OfferedAuthMethod>) {
        match &self.admission {
            Admission::Antigravity(registration) => (
                registration.sign_in_notice(),
                registration.offered_auth_methods(),
            ),
            Admission::CustomAcp(registration) => (
                registration.sign_in_notice(),
                registration.offered_auth_methods(),
            ),
            Admission::Codex(registration) if registration.signed_out() => (
                None,
                vec![OfferedAuthMethod {
                    id: "codex-login".into(),
                    name: "Sign in".into(),
                    description: None,
                    kind: OfferedAuthKind::Terminal,
                    terminal_args: Vec::new(),
                    env_var: None,
                }],
            ),
            _ => (None, Vec::new()),
        }
    }

    pub fn clear_recorded_sign_in(&self) {
        match &self.admission {
            Admission::Antigravity(registration) => registration.clear_sign_in(),
            Admission::CustomAcp(registration) => registration.session_ready(),
            _ => {}
        }
    }

    pub fn access_policy_binding_id(&self) -> &'static str {
        match &self.admission {
            Admission::Codex(_) => sage_binding_codex::CODEX_BINDING_ID,
            Admission::ClaudeSdk(_) => sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID,
            Admission::OpenCode(_) => sage_binding_acp::OPENCODE_BINDING_ID,
            Admission::Antigravity(_) => sage_binding_acp::ANTIGRAVITY_BINDING_ID,
            Admission::CustomAcp(_) => CUSTOM_ACP_POLICY_ID,
            Admission::PiNative(_) => sage_binding_pi::native_admission::PI_BINDING_ID,
        }
    }

    pub(crate) fn admit(&self) -> Result<AdmittedBindingRecord<'_>, RegistryAdmissionUnavailable> {
        let binding = match &self.admission {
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
                .map(|binding| standard_acp(admission, binding))
                .map_err(RegistryAdmissionUnavailable::OpenCode)?,
            Admission::Antigravity(admission) => admission
                .refresh()
                .map(|binding| standard_acp(admission, binding))
                .map_err(RegistryAdmissionUnavailable::Antigravity)?,
            Admission::CustomAcp(admission) => admission
                .refresh()
                .map(|binding| standard_acp(admission, binding))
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

    pub fn admission_available(&self) -> bool {
        match &self.admission {
            Admission::Codex(admission) => admission.is_available(),
            Admission::ClaudeSdk(admission) => admission.is_available(),
            Admission::OpenCode(admission) => admission.is_available(),
            Admission::Antigravity(admission) => admission.is_available(),
            Admission::CustomAcp(admission) => admission.admitted().is_some(),
            Admission::PiNative(admission) => admission.is_available(),
        }
    }

    pub fn refuses_edits(&self) -> bool {
        matches!(&self.admission, Admission::Codex(admission)
            if admission.admitted().is_some_and(|binding| binding.refuses_edits()))
    }

    pub fn bound_build(&self) -> Option<BoundBuild> {
        match &self.admission {
            Admission::Codex(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: binding.characterisation(),
                account_model_discovery: binding.model_discovery_available().unwrap_or(false),
                start_mode: None,
                forbidden_modes: (admission.model_catalog())
                    .forbidden_modes(binding.binding_digest()),
            }),
            Admission::ClaudeSdk(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: binding.characterisation(),
                account_model_discovery: false,
                start_mode: sage_binding_claude::sdk::known_start_mode(&binding),
                forbidden_modes: sage_binding_claude::sdk::known_forbidden_modes(&binding),
            }),
            Admission::OpenCode(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: sage_acp_core::opencode_characterisation(
                    binding.harness_version(),
                ),
                account_model_discovery: false,
                start_mode: None,
                forbidden_modes: Vec::new(),
            }),
            Admission::Antigravity(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: sage_acp_core::antigravity_characterisation(
                    binding.harness_version(),
                ),
                account_model_discovery: false,
                start_mode: None,
                forbidden_modes: Vec::new(),
            }),
            Admission::CustomAcp(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: HarnessCharacterisation::Uncharacterised,
                account_model_discovery: false,
                start_mode: None,
                forbidden_modes: Vec::new(),
            }),
            Admission::PiNative(admission) => admission.admitted().map(|binding| BoundBuild {
                reported_version: binding.harness_version().to_owned(),
                characterisation: binding.characterisation(),
                account_model_discovery: false,
                start_mode: None,
                forbidden_modes: Vec::new(),
            }),
        }
    }

    pub(crate) fn probe_identity_tag(&self) -> String {
        match &self.admission {
            Admission::Codex(admission) => admission.admitted().map_or_else(
                || "unadmitted".to_owned(),
                |b| format!("{}:{}", b.binding_digest_hex(), b.harness_version()),
            ),
            Admission::ClaudeSdk(admission) => admission.admitted().map_or_else(
                || "unadmitted".to_owned(),
                |b| format!("{}:{}", b.binding_digest_hex(), b.harness_version()),
            ),
            Admission::OpenCode(admission) => admission.admitted().map_or_else(
                || "unadmitted".to_owned(),
                |b| format!("{}:{}", b.binding_digest_hex(), b.harness_version()),
            ),
            Admission::Antigravity(admission) => admission.admitted().map_or_else(
                || "unadmitted".to_owned(),
                |b| format!("{}:{}", b.binding_digest_hex(), b.harness_version()),
            ),
            Admission::CustomAcp(admission) => admission.admitted().map_or_else(
                || "unadmitted".to_owned(),
                |b| format!("{}:{}", b.binding_digest_hex(), b.harness_version()),
            ),
            Admission::PiNative(admission) => admission.admitted().map_or_else(
                || "unadmitted".to_owned(),
                |b| format!("{}:{}", b.binding_digest_hex(), b.harness_version()),
            ),
        }
    }
}

fn standard_acp<S: StandardAcpBindingSource + 'static>(
    source: &Arc<S>,
    binding: Arc<AdmittedStandardAcpBinding>,
) -> AdmittedBinding {
    AdmittedBinding::StandardAcp {
        source: Arc::clone(source) as Arc<dyn StandardAcpBindingSource>,
        binding,
    }
}

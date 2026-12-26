use std::sync::Arc;

use sage_acp_core::MAX_CUSTOM_ACP_AGENTS;
use sage_binding_acp::{
    AntigravityBindingRegistration, CustomAcpRegistration, OpenCodeBindingRegistration,
};
use sage_binding_claude::sdk::ClaudeSdkBindingRegistration;
use sage_binding_codex::{CodexBindingRegistration, startup_codex_binding_registration};
use sage_binding_pi::native_admission::PiBindingRegistration;
use sage_core::sync::lock;

pub(crate) mod access;
mod agent;
mod claude_sdk;
mod codex;
mod pi_native;
mod record;
mod roots;
mod shell_facade;
mod standard_acp;
pub use agent::{AdmittedAgent, AgentBinding, BindingIdentity, BoundBuild};
pub use record::{AdmittedBindingRecord, LaunchEffortChoice};
pub use roots::{BindingProjectRoot, BindingProjectRootError};
pub use shell_facade::{
    canonical_access_binding_key, check_custom_acp_executable, known_commands,
    observe_codex_host_present, pi_bridge_checkout_root, prepare_prompt_images,
    prompt_image_bounds, requires_prompt_image_echo_fit, transcode_clipboard_bmp_to_png,
    use_pi_bridge_profile_copy,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryUnavailable {
    UnknownBinding,
    Admission(super::CodexAdmissionRefusal),
}

pub struct BindingRegistry {
    codex: CodexBindingRegistration,
    claude_sdk: Arc<ClaudeSdkBindingRegistration>,
    opencode: Arc<OpenCodeBindingRegistration>,
    antigravity: Arc<AntigravityBindingRegistration>,
    pi: Arc<PiBindingRegistration>,
    custom: Vec<Arc<CustomAcpRegistration>>,
    agents: Vec<Arc<dyn AgentBinding>>,
    config_dirs: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
}

impl Default for BindingRegistry {
    fn default() -> Self {
        Self::new(startup_codex_binding_registration())
    }
}

impl BindingRegistry {
    pub fn new(codex: CodexBindingRegistration) -> Self {
        Self::new_with_bindings(
            codex,
            OpenCodeBindingRegistration::startup(),
            AntigravityBindingRegistration::startup(),
        )
    }

    fn new_with_bindings(
        codex: CodexBindingRegistration,
        opencode: OpenCodeBindingRegistration,
        antigravity: AntigravityBindingRegistration,
    ) -> Self {
        let claude_sdk = Arc::new(ClaudeSdkBindingRegistration::startup());
        let opencode = Arc::new(opencode);
        let antigravity = Arc::new(antigravity);
        let pi = Arc::new(PiBindingRegistration::startup());
        let custom: Vec<_> = (1..=MAX_CUSTOM_ACP_AGENTS)
            .filter_map(CustomAcpRegistration::startup)
            .map(Arc::new)
            .collect();
        let mut agents: Vec<Arc<dyn AgentBinding>> = vec![
            Arc::new(codex.clone()),
            claude_sdk.clone(),
            opencode.clone(),
            antigravity.clone(),
            pi.clone(),
        ];
        agents.extend(custom.iter().map(|agent| agent.clone() as _));
        Self {
            codex,
            claude_sdk,
            opencode,
            antigravity,
            pi,
            custom,
            agents,
            config_dirs: Default::default(),
        }
    }

    pub fn set_config_dirs(&self, dirs: std::collections::BTreeMap<String, String>) {
        let mut guard = lock(&self.config_dirs);
        let codex_changed = guard.get("codex") != dirs.get("codex");
        let claude_dir = dirs.get("claude-code").cloned();
        *guard = dirs;
        drop(guard);
        self.claude_sdk.set_config_dir(claude_dir);
        if codex_changed {
            self.codex.model_catalog().forget();
        }
    }

    pub fn invalidate_all_probe_caches(&self) {
        self.codex.model_catalog().forget();
        if let Some(binding) = self.claude_sdk.admitted() {
            sage_binding_claude::sdk::invalidate_probe_cache(binding.binding_digest());
        }
        if let Some(binding) = self.antigravity.admitted() {
            sage_binding_acp::invalidate_models_cache(binding.binding_digest());
        }
        self.pi.invalidate_models_cache();
    }

    pub fn config_dir(&self, harness_id: &str) -> Option<String> {
        lock(&self.config_dirs).get(harness_id).cloned()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_codex(codex: CodexBindingRegistration) -> Self {
        Self::new(codex)
    }

    pub fn codex_admission(&self) -> &CodexBindingRegistration {
        &self.codex
    }

    pub fn claude_sdk_admission(&self) -> &Arc<ClaudeSdkBindingRegistration> {
        &self.claude_sdk
    }

    pub fn pi_admission(&self) -> &Arc<PiBindingRegistration> {
        &self.pi
    }

    pub fn opencode_admission(&self) -> &Arc<OpenCodeBindingRegistration> {
        &self.opencode
    }

    pub fn antigravity_admission(&self) -> &Arc<AntigravityBindingRegistration> {
        &self.antigravity
    }

    pub fn pending_claude_harness(&self, binding_id: &str) -> Option<&'static str> {
        (self.claude_sdk.discovery_pending() && self.claude_sdk.serves_binding(binding_id))
            .then(|| self.claude_sdk.harness_id())
    }

    pub fn for_harness(&self, id: &str) -> Option<&Arc<dyn AgentBinding>> {
        self.agents.iter().find(|agent| agent.serves_harness(id))
    }

    pub fn resolve(
        &self,
        binding_id: &str,
    ) -> Result<AdmittedBindingRecord<'_>, RegistryUnavailable> {
        AdmittedBindingRecord::admit(self.route(binding_id)?)
            .map_err(RegistryUnavailable::Admission)
    }

    pub fn route(&self, binding_id: &str) -> Result<&Arc<dyn AgentBinding>, RegistryUnavailable> {
        self.agents
            .iter()
            .find(|agent| agent.serves_binding(binding_id))
            .ok_or(RegistryUnavailable::UnknownBinding)
    }
}

impl std::fmt::Debug for BindingRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let available = self
            .agents
            .iter()
            .filter(|agent| agent.admission_available())
            .map(|agent| agent.harness_id());
        formatter
            .debug_struct("BindingRegistry")
            .field("available", &available.collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl BindingRegistry {
    pub fn new_with_opencode_for_test(
        codex: CodexBindingRegistration,
        opencode: OpenCodeBindingRegistration,
    ) -> Self {
        Self::new_with_bindings(codex, opencode, AntigravityBindingRegistration::startup())
    }

    pub fn new_with_antigravity_for_test(
        codex: CodexBindingRegistration,
        antigravity: AntigravityBindingRegistration,
    ) -> Self {
        Self::new_with_bindings(codex, OpenCodeBindingRegistration::startup(), antigravity)
    }
}

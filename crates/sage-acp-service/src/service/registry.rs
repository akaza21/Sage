use std::sync::Arc;

use sage_acp_core::MAX_CUSTOM_ACP_AGENTS;
use sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY;
use sage_binding_acp::{
    ANTIGRAVITY_BINDING_ID, AntigravityAdmissionUnavailable, AntigravityBindingRegistration,
    CustomAcpRegistration, CustomAcpUnavailable, OPENCODE_BINDING_ID, OpenCodeAdmissionUnavailable,
    OpenCodeBindingRegistration,
};
use sage_binding_codex::{
    CODEX_BINDING_ID, CODEX_SCHEMA_SHA256, CodexAdmissionUnavailable, CodexBindingRegistration,
    startup_codex_binding_registration,
};

pub(crate) mod access;
mod claude_sdk;
mod codex;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
mod fixtures;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
mod pi;
mod pi_native;
mod record;
mod record_reason;
mod record_root;
pub use record_root::{BindingProjectRootError, CodexRootAuthorityStore, StandardAcpProjectRoots};
mod shell_facade;
pub use shell_facade::{
    canonical_access_binding_key, check_custom_acp_executable, known_commands,
    observe_codex_host_present, pi_bridge_checkout_root, prepare_prompt_images,
    prompt_image_bounds, requires_prompt_image_echo_fit, transcode_clipboard_bmp_to_png,
    use_pi_bridge_profile_copy,
};
mod standard_acp;
use record::{Admission, AdmittedBinding, RootPolicy};
pub use record::{
    AdmittedBindingRecord, BindingIdentity, BindingProjectRoot, BindingRecord, BoundBuild,
    LaunchEffortChoice,
};
#[cfg(all(any(test, feature = "test-support"), windows))]
mod test_support;
#[cfg(all(any(test, feature = "test-support"), windows))]
pub use test_support::{
    TEST_BINDING_ID, take_test_cancel_dispatch_for_test, take_test_close_dispatch_for_test,
    take_test_factory_construction_for_test, take_test_turn_dispatch_for_test,
};

#[derive(Debug, Clone, Copy)]
pub enum ModelProvider {
    CodexAccount,
    ClaudeAdapter,
    CuratedCliProbe,
    NoAccountModels,
}

#[derive(Debug, Clone, Copy)]
pub enum AuthProvider {
    Codex,
    Claude,
    StandardAcp,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WireIdentity {
    pub protocol: &'static str,
    pub schema_sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RegistryAdmissionUnavailable {
    #[error(transparent)]
    Codex(CodexAdmissionUnavailable),
    #[error(transparent)]
    OpenCode(OpenCodeAdmissionUnavailable),
    #[error(transparent)]
    Antigravity(AntigravityAdmissionUnavailable),
    #[error("the user-defined ACP agent is not admitted: {0:?}")]
    CustomAcp(CustomAcpUnavailable),
    #[error("binding wire identity drifted after admission")]
    Drift,
}

impl From<RegistryAdmissionUnavailable> for CodexAdmissionUnavailable {
    fn from(value: RegistryAdmissionUnavailable) -> Self {
        match value {
            RegistryAdmissionUnavailable::Codex(reason) => reason,
            RegistryAdmissionUnavailable::OpenCode(_)
            | RegistryAdmissionUnavailable::Antigravity(_)
            | RegistryAdmissionUnavailable::CustomAcp(_)
            | RegistryAdmissionUnavailable::Drift => CodexAdmissionUnavailable::Drift,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryUnavailable {
    UnknownBinding,
    Admission(super::CodexAdmissionRefusal),
}

pub struct BindingRegistry {
    codex: BindingRecord,
    claude_sdk: BindingRecord,
    opencode: BindingRecord,
    antigravity: BindingRecord,
    pi_native: BindingRecord,
    custom: Vec<BindingRecord>,
    config_dirs: std::sync::RwLock<std::collections::BTreeMap<String, String>>,
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pi: Option<BindingRecord>,
    #[cfg(any(test, feature = "test-support"))]
    test_binding: Option<BindingRecord>,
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
        Self {
            codex: BindingRecord {
                harness_id: "codex",
                binding_id: CODEX_BINDING_ID,
                wire: Some(WireIdentity {
                    protocol: PINNED_PROTOCOL_IDENTITY,
                    schema_sha256: CODEX_SCHEMA_SHA256,
                }),
                root_policy: RootPolicy::Codex,
                session_operations_enabled: true,
                admission: Admission::Codex(codex),
                launch_factory: codex::launch_factory,
                supported_capabilities: codex::capabilities,
                turn_dispatch: crate::service::AcpService::send_session_turn,
                cancel_dispatch: crate::service::AcpService::cancel_session_turn,
                close_dispatch: crate::service::AcpService::close_session,
                launch_effort: Some(sage_binding_codex::launch_effort_option),
                model_provider: ModelProvider::CodexAccount,
                auth_provider: AuthProvider::Codex,
            },
            claude_sdk: claude_sdk::record(Arc::new(
                sage_binding_claude::sdk::ClaudeSdkBindingRegistration::startup(),
            )),
            opencode: BindingRecord {
                harness_id: "opencode",
                binding_id: OPENCODE_BINDING_ID,
                wire: None,
                root_policy: RootPolicy::StandardAcp,
                session_operations_enabled: true,
                admission: Admission::OpenCode(Arc::new(opencode)),
                launch_factory: standard_acp::launch_factory,
                supported_capabilities: standard_acp::capabilities,
                turn_dispatch: crate::service::AcpService::send_session_turn,
                cancel_dispatch: crate::service::AcpService::cancel_session_turn,
                close_dispatch: crate::service::AcpService::close_session,
                launch_effort: None,
                model_provider: ModelProvider::NoAccountModels,
                auth_provider: AuthProvider::None,
            },
            antigravity: BindingRecord {
                harness_id: "antigravity",
                binding_id: ANTIGRAVITY_BINDING_ID,
                wire: None,
                root_policy: RootPolicy::StandardAcp,
                session_operations_enabled: true,
                admission: Admission::Antigravity(Arc::new(antigravity)),
                launch_factory: standard_acp::launch_factory,
                supported_capabilities: standard_acp::capabilities,
                turn_dispatch: crate::service::AcpService::send_session_turn,
                cancel_dispatch: crate::service::AcpService::cancel_session_turn,
                close_dispatch: crate::service::AcpService::close_session,
                launch_effort: Some(standard_acp::launch_effort_option),
                model_provider: ModelProvider::CuratedCliProbe,
                auth_provider: AuthProvider::StandardAcp,
            },
            pi_native: pi_native::record(Arc::new(
                sage_binding_pi::native_admission::PiBindingRegistration::startup(),
            )),
            custom: (1..=MAX_CUSTOM_ACP_AGENTS)
                .filter_map(CustomAcpRegistration::startup)
                .map(|registration| standard_acp::custom_record(Arc::new(registration)))
                .collect(),
            config_dirs: std::sync::RwLock::new(std::collections::BTreeMap::new()),
            #[cfg(any(test, feature = "test-support"))]
            test_binding: None,
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            pi: None,
        }
    }

    pub fn set_config_dirs(&self, dirs: std::collections::BTreeMap<String, String>) {
        let mut guard = self
            .config_dirs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let codex_changed = guard.get("codex") != dirs.get("codex");
        let claude_dir = dirs.get("claude-code").cloned();
        *guard = dirs;
        drop(guard);
        self.claude_sdk_admission().set_config_dir(claude_dir);
        if codex_changed {
            self.codex_admission().model_catalog().forget();
        }
    }

    pub fn invalidate_all_probe_caches(&self) {
        self.codex_admission().model_catalog().forget();
        if let Some(binding) = self.claude_sdk_admission().admitted() {
            sage_binding_claude::sdk::invalidate_probe_cache(binding.binding_digest());
        }
        if let Some(binding) = self.antigravity_admission().admitted() {
            sage_binding_acp::invalidate_models_cache(binding.binding_digest());
        }
        self.pi_admission().invalidate_models_cache();
    }

    pub fn config_dir(&self, harness_id: &str) -> Option<String> {
        self.config_dirs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(harness_id)
            .cloned()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_codex(codex: CodexBindingRegistration) -> Self {
        Self::new(codex)
    }

    pub fn codex(&self) -> &BindingRecord {
        &self.codex
    }

    pub fn codex_admission(&self) -> &CodexBindingRegistration {
        let Admission::Codex(admission) = &self.codex.admission else {
            unreachable!()
        };
        admission
    }

    pub fn claude_sdk_admission(
        &self,
    ) -> &Arc<sage_binding_claude::sdk::ClaudeSdkBindingRegistration> {
        let Admission::ClaudeSdk(admission) = &self.claude_sdk.admission else {
            unreachable!()
        };
        admission
    }

    pub fn opencode(&self) -> &BindingRecord {
        &self.opencode
    }

    pub fn pi_admission(&self) -> &Arc<sage_binding_pi::native_admission::PiBindingRegistration> {
        let Admission::PiNative(admission) = &self.pi_native.admission else {
            unreachable!()
        };
        admission
    }

    pub fn opencode_admission(&self) -> &Arc<OpenCodeBindingRegistration> {
        let Admission::OpenCode(admission) = &self.opencode.admission else {
            unreachable!()
        };
        admission
    }

    pub fn antigravity_admission(&self) -> &Arc<AntigravityBindingRegistration> {
        let Admission::Antigravity(admission) = &self.antigravity.admission else {
            unreachable!()
        };
        admission
    }

    pub fn pending_claude_harness(&self, binding_id: &str) -> Option<&'static str> {
        (self.claude_sdk_admission().discovery_pending()
            && self.claude_sdk.serves_binding(binding_id))
        .then_some("claude-code")
    }

    fn builtin_records(&self) -> [&BindingRecord; 5] {
        [
            &self.codex,
            &self.claude_sdk,
            &self.opencode,
            &self.antigravity,
            &self.pi_native,
        ]
    }

    pub fn for_harness(&self, id: &str) -> Option<&BindingRecord> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if let Some(record) = self.pi.as_ref().filter(|record| record.harness_id() == id) {
            return Some(record);
        }
        if let Some(r) = self
            .builtin_records()
            .into_iter()
            .chain(self.custom.iter())
            .find(|r| r.serves_harness(id))
        {
            return Some(r);
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(r) = self.test_binding.as_ref().filter(|r| r.harness_id() == id) {
            return Some(r);
        }
        None
    }

    pub fn resolve(
        &self,
        binding_id: &str,
    ) -> Result<AdmittedBindingRecord<'_>, RegistryUnavailable> {
        self.route(binding_id)?.admit().map_err(|reason| {
            RegistryUnavailable::Admission(CodexAdmissionUnavailable::from(reason).into())
        })
    }

    pub fn route(&self, binding_id: &str) -> Result<&BindingRecord, RegistryUnavailable> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if let Some(r) = self.pi.as_ref().filter(|r| r.binding_id() == binding_id) {
            return Ok(r);
        }
        if let Some(r) = self
            .builtin_records()
            .into_iter()
            .chain(self.custom.iter())
            .find(|r| r.serves_binding(binding_id))
        {
            return Ok(r);
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(r) = self
            .test_binding
            .as_ref()
            .filter(|r| r.binding_id() == binding_id)
        {
            return Ok(r);
        }
        Err(RegistryUnavailable::UnknownBinding)
    }
}

impl std::fmt::Debug for BindingRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BindingRegistry")
            .field("codex_available", &self.codex.admission_available())
            .field("claude_available", &self.claude_sdk.admission_available())
            .field("opencode_available", &self.opencode.admission_available())
            .field(
                "antigravity_available",
                &self.antigravity.admission_available(),
            )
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

    #[cfg(windows)]
    pub fn with_test_binding(
        codex: CodexBindingRegistration,
        test_binding: CodexBindingRegistration,
    ) -> Self {
        let mut registry = Self::with_codex(codex);
        registry.test_binding = Some(BindingRecord {
            harness_id: "registry-test",
            binding_id: test_support::TEST_BINDING_ID,
            wire: Some(WireIdentity {
                protocol: PINNED_PROTOCOL_IDENTITY,
                schema_sha256: CODEX_SCHEMA_SHA256,
            }),
            root_policy: RootPolicy::Codex,
            session_operations_enabled: true,
            admission: Admission::Codex(test_binding),
            launch_factory: test_support::launch_factory,
            supported_capabilities: codex::capabilities,
            turn_dispatch: test_support::turn_dispatch,
            cancel_dispatch: test_support::cancel_dispatch,
            close_dispatch: test_support::close_dispatch,
            launch_effort: Some(sage_binding_codex::launch_effort_option),
            model_provider: ModelProvider::CodexAccount,
            auth_provider: AuthProvider::Codex,
        });
        registry
    }

    #[cfg(windows)]
    pub fn test_registration(&self) -> Option<CodexBindingRegistration> {
        match self.test_binding.as_ref()?.admission {
            Admission::Codex(ref admission) => Some(admission.clone()),
            _ => None,
        }
    }
}

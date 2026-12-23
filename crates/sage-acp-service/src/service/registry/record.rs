use std::sync::Arc;

mod admission;
#[cfg(windows)]
mod browser_mcp;
mod models;
mod title;
mod undo;

use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::{access_mode::SessionAccessMode, intent::CapabilitySnapshotV1};
use sage_binding_acp::{
    AdmittedStandardAcpBinding, AntigravityBindingRegistration, CustomAcpRegistration,
    OpenCodeBindingRegistration, StandardAcpBindingSource,
};
use sage_binding_codex::{AdmittedCodexBinding, CodexBindingRegistration};
use sage_domain::harness::{HarnessCharacterisation, ModelOption};
use sage_project::ProjectRootAcquisitionError;

use super::{AuthProvider, ModelProvider, RegistryAdmissionUnavailable, WireIdentity};

pub use super::record_root::BindingProjectRoot;
pub(super) use super::record_root::RootPolicy;
pub use models::LaunchEffortChoice;

type LaunchFactory =
    fn(AdmittedBinding, BindingProjectRoot, sage_acp_core::McpAdmission) -> Box<dyn RuntimeFactory>;
type SupportedCapabilities =
    fn(&AdmittedBinding) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable>;
type TurnDispatch = fn(
    &crate::service::AcpService,
    sage_acp_runtime::HostPromptIntent,
) -> Result<
    sage_acp_runtime::HostOutcome,
    sage_acp_core::PromptSendError<crate::service::CodexSessionError>,
>;
type CancelDispatch =
    fn(
        &crate::service::AcpService,
        sage_acp_runtime::HostCancelIntent,
    ) -> Result<sage_acp_runtime::HostOutcome, crate::service::CodexSessionError>;
type LaunchEffort =
    fn(&ModelOption, &str) -> Option<sage_acp_protocol::session_config::ConfigOption>;
type CloseDispatch = fn(
    &crate::service::AcpService,
    sage_acp_store::CloseSessionCommand,
)
    -> Result<sage_acp_runtime::HostOutcome, crate::service::CodexSessionError>;

pub(super) enum Admission {
    Codex(CodexBindingRegistration),
    ClaudeSdk(Arc<sage_binding_claude::sdk::ClaudeSdkBindingRegistration>),
    OpenCode(Arc<OpenCodeBindingRegistration>),
    Antigravity(Arc<AntigravityBindingRegistration>),
    CustomAcp(Arc<CustomAcpRegistration>),
    PiNative(Arc<sage_binding_pi::native_admission::PiBindingRegistration>),
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    Pi(Arc<sage_binding_pi::fixture_admission::PiFixtureBinding>),
}

pub struct BoundBuild {
    pub reported_version: String,
    pub characterisation: HarnessCharacterisation,
    pub account_model_discovery: bool,
    pub start_mode: Option<&'static str>,
    pub forbidden_modes: Vec<SessionAccessMode>,
}

pub(super) enum AdmittedBinding {
    Codex(Arc<AdmittedCodexBinding>),
    ClaudeSdk(Arc<sage_binding_claude::sdk::AdmittedClaudeSdkBinding>),
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    Pi(Arc<sage_binding_pi::fixture_admission::PiFixtureBinding>),
    PiNative(Arc<sage_binding_pi::native_admission::AdmittedPiBinding>),
    StandardAcp {
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
    },
}

pub struct BindingRecord {
    pub(super) harness_id: &'static str,
    pub(super) binding_id: &'static str,
    pub(super) wire: Option<WireIdentity>,
    pub(super) root_policy: RootPolicy,
    pub(super) session_operations_enabled: bool,
    pub(super) admission: Admission,
    pub(super) launch_factory: LaunchFactory,
    pub(super) supported_capabilities: SupportedCapabilities,
    pub(super) turn_dispatch: TurnDispatch,
    pub(super) cancel_dispatch: CancelDispatch,
    pub(super) close_dispatch: CloseDispatch,
    pub(super) launch_effort: Option<LaunchEffort>,
    pub model_provider: ModelProvider,
    pub auth_provider: AuthProvider,
}

impl BindingRecord {
    #[cfg(any(
        test,
        feature = "test-support",
        all(windows, feature = "fixture", debug_assertions)
    ))]
    pub fn harness_id(&self) -> &'static str {
        self.harness_id
    }
    pub fn curated_harness_id(&self) -> Option<&'static str> {
        (!matches!(self.admission, Admission::CustomAcp(_))).then_some(self.harness_id)
    }

    pub fn binding_id(&self) -> &'static str {
        self.binding_id
    }

    pub(super) fn serves_harness(&self, id: &str) -> bool {
        match &self.admission {
            Admission::CustomAcp(registration) => registration.serves(id),
            _ => self.harness_id == id,
        }
    }

    pub(super) fn serves_binding(&self, id: &str) -> bool {
        match &self.admission {
            Admission::CustomAcp(registration) => registration.serves(id),
            Admission::ClaudeSdk(_) => {
                self.binding_id == id || id == sage_binding_claude::LEGACY_CLAUDE_BINDING_ID
            }
            _ => self.binding_id == id,
        }
    }

    pub fn session_operations_enabled(&self) -> bool {
        self.session_operations_enabled
    }

    pub fn requires_project_root(&self) -> bool {
        self.root_policy.requires_project_root()
    }

    pub fn dispatch_cancel(
        &self,
        service: &crate::service::AcpService,
        intent: sage_acp_runtime::HostCancelIntent,
    ) -> Result<sage_acp_runtime::HostOutcome, crate::service::CodexSessionError> {
        (self.cancel_dispatch)(service, intent)
    }

    pub(crate) fn dispatch_close(
        &self,
        service: &crate::service::AcpService,
        command: sage_acp_store::CloseSessionCommand,
    ) -> Result<sage_acp_runtime::HostOutcome, crate::service::CodexSessionError> {
        (self.close_dispatch)(service, command)
    }
}

pub struct AdmittedBindingRecord<'a> {
    record: &'a BindingRecord,
    binding: AdmittedBinding,
}

pub struct BindingIdentity<'a> {
    pub binding_digest: [u8; 32],
    pub binding_digest_hex: &'a str,
    pub artifact_digest: &'a str,
    pub harness_version: &'a str,
}

impl AdmittedBindingRecord<'_> {
    pub fn binding_id(&self) -> &str {
        match &self.binding {
            AdmittedBinding::StandardAcp { binding, .. } => binding.binding_id(),
            _ => self.record.binding_id(),
        }
    }

    pub fn identity(&self) -> BindingIdentity<'_> {
        match &self.binding {
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            AdmittedBinding::Pi(binding) => BindingIdentity {
                binding_digest: binding.binding_digest(),
                binding_digest_hex: binding.binding_digest_hex(),
                artifact_digest: binding.artifact_digest(),
                harness_version: sage_binding_pi::PI_VERSION,
            },
            AdmittedBinding::Codex(binding) => BindingIdentity {
                binding_digest: binding.binding_digest(),
                binding_digest_hex: binding.binding_digest_hex(),
                artifact_digest: binding.artifact_digest(),
                harness_version: binding.harness_version(),
            },
            AdmittedBinding::ClaudeSdk(binding) => BindingIdentity {
                binding_digest: binding.binding_digest(),
                binding_digest_hex: binding.binding_digest_hex(),
                artifact_digest: binding.artifact_digest(),
                harness_version: binding.harness_version(),
            },
            AdmittedBinding::PiNative(binding) => BindingIdentity {
                binding_digest: binding.binding_digest(),
                binding_digest_hex: binding.binding_digest_hex(),
                artifact_digest: binding.artifact_digest(),
                harness_version: binding.harness_version(),
            },
            AdmittedBinding::StandardAcp { binding, .. } => BindingIdentity {
                binding_digest: binding.binding_digest(),
                binding_digest_hex: binding.binding_digest_hex(),
                artifact_digest: binding.artifact_digest(),
                harness_version: binding.harness_version(),
            },
        }
    }

    pub(crate) fn standard_acp_binding(&self) -> Option<&Arc<AdmittedStandardAcpBinding>> {
        match &self.binding {
            AdmittedBinding::StandardAcp { binding, .. } => Some(binding),
            _ => None,
        }
    }

    pub(crate) fn has_full_access_launch_arg(&self) -> bool {
        self.standard_acp_binding()
            .is_some_and(|binding| binding.profile().full_access_arg.is_some())
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub(crate) fn codex_binding(
        &self,
    ) -> Result<&Arc<AdmittedCodexBinding>, RegistryAdmissionUnavailable> {
        super::codex::binding(&self.binding).ok_or(RegistryAdmissionUnavailable::Drift)
    }

    pub fn project_root(
        &self,
        database: &sage_db::database::Database,
        context: &dyn crate::service::project_roots::ProjectRoots,
    ) -> Result<BindingProjectRoot, ProjectRootAcquisitionError> {
        match self.record.root_policy {
            RootPolicy::Pi => super::record_root::single_root_authority(database, context)
                .map(BindingProjectRoot::Pi),
            RootPolicy::Codex => super::record_root::codex_root_authority(database, context)
                .map(BindingProjectRoot::Codex),
            RootPolicy::Claude => super::record_root::single_root_authority(database, context)
                .map(BindingProjectRoot::Claude),
            RootPolicy::StandardAcp => {
                super::record_root::multi_root_authorities(database, context)
                    .map(BindingProjectRoot::StandardAcp)
            }
        }
    }

    pub fn into_factory(
        self,
        root: BindingProjectRoot,
        mcp: sage_acp_core::McpAdmission,
    ) -> Box<dyn RuntimeFactory> {
        self.into_factory_with_full_access(root, mcp, false)
    }

    pub(crate) fn into_factory_with_full_access(
        self,
        root: BindingProjectRoot,
        mcp: sage_acp_core::McpAdmission,
        full_access: bool,
    ) -> Box<dyn RuntimeFactory> {
        if matches!(self.binding, AdmittedBinding::StandardAcp { .. }) {
            super::standard_acp::launch_factory_with_full_access(
                self.binding,
                root,
                mcp,
                full_access,
            )
        } else {
            (self.record.launch_factory)(self.binding, root, mcp)
        }
    }

    pub fn supported_capabilities(
        &self,
    ) -> Result<CapabilitySnapshotV1, crate::service::CodexAdmissionRefusal> {
        (self.record.supported_capabilities)(&self.binding)
            .map_err(|reason| sage_binding_codex::CodexAdmissionUnavailable::from(reason).into())
    }

    pub(crate) fn dispatch_turn(
        &self,
        service: &crate::service::AcpService,
        intent: sage_acp_runtime::HostPromptIntent,
    ) -> Result<
        sage_acp_runtime::HostOutcome,
        sage_acp_core::PromptSendError<crate::service::CodexSessionError>,
    > {
        (self.record.turn_dispatch)(service, intent)
    }
}

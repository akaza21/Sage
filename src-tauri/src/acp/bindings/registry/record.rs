use std::sync::Arc;

mod admission;
#[cfg(windows)]
mod browser_mcp;
mod models;
mod title;
mod undo;
pub(crate) use title::TitleCapability;

use crate::acp::bindings::{
    codex::{AdmittedCodexBinding, CodexBindingRegistration},
    runtime::RuntimeFactory,
    standard_acp::{
        AdmittedStandardAcpBinding, AntigravityBindingRegistration, CustomAcpRegistration,
        OpenCodeBindingRegistration, StandardAcpBindingSource,
    },
};
use crate::project_registry::ProjectRootAcquisitionError;
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use sage_domain::harness::{HarnessCharacterisation, ModelOption};

use super::{AuthProvider, ModelProvider, RegistryAdmissionUnavailable, WireIdentity};

pub(crate) use super::record_root::BindingProjectRoot;
pub(super) use super::record_root::RootPolicy;

type LaunchFactory = fn(
    AdmittedBinding,
    BindingProjectRoot,
    crate::acp::mcp::McpAdmission,
) -> Box<dyn RuntimeFactory>;
type SupportedCapabilities =
    fn(&AdmittedBinding) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable>;
type TurnDispatch = fn(
    &crate::acp::service::AcpService,
    crate::acp::runtime::HostPromptIntent,
) -> Result<
    crate::acp::runtime::HostOutcome,
    crate::acp::prompt_send::PromptSendError<crate::acp::service::CodexSessionError>,
>;
type CancelDispatch =
    fn(
        &crate::acp::service::AcpService,
        crate::acp::runtime::HostCancelIntent,
    ) -> Result<crate::acp::runtime::HostOutcome, crate::acp::service::CodexSessionError>;
/// The config option through which a session that starts on the listed
/// `model` takes thinking level `effort`, set to it and offering every level
/// the binding lists for that model; `None` when it does not offer `effort`.
type LaunchEffort =
    fn(&ModelOption, &str) -> Option<sage_acp_protocol::session_config::ConfigOption>;
type CloseDispatch =
    fn(
        &crate::acp::service::AcpService,
        crate::acp::store::CloseSessionCommand,
    ) -> Result<crate::acp::runtime::HostOutcome, crate::acp::service::CodexSessionError>;

pub(super) enum Admission {
    Codex(CodexBindingRegistration),
    ClaudeSdk(Arc<crate::acp::bindings::claude::sdk::ClaudeSdkBindingRegistration>),
    OpenCode(Arc<OpenCodeBindingRegistration>),
    Antigravity(Arc<AntigravityBindingRegistration>),
    CustomAcp(Arc<CustomAcpRegistration>),
    PiNative(Arc<crate::acp::bindings::pi::native_admission::PiBindingRegistration>),
    #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
    Pi(Arc<crate::acp::bindings::pi::fixture_admission::PiFixtureBinding>),
}

pub(crate) struct BoundBuild {
    pub(crate) reported_version: String,
    pub(crate) characterisation: HarnessCharacterisation,
    pub(crate) account_model_discovery: bool,
    /// The harness session mode the person's own harness settings start a session in.
    pub(crate) start_mode: Option<&'static str>,
}

pub(super) enum AdmittedBinding {
    Codex(Arc<AdmittedCodexBinding>),
    ClaudeSdk(Arc<crate::acp::bindings::claude::sdk::AdmittedClaudeSdkBinding>),
    #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
    Pi(Arc<crate::acp::bindings::pi::fixture_admission::PiFixtureBinding>),
    PiNative(Arc<crate::acp::bindings::pi::native_admission::AdmittedPiBinding>),
    StandardAcp {
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
    },
}

/// No Serialize or Debug: admission authority can contain native paths.
pub(crate) struct BindingRecord {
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
    /// How a session takes a thinking level drafted before it started;
    /// `None` when the binding takes none at start.
    pub(super) launch_effort: Option<LaunchEffort>,
    pub(crate) model_provider: ModelProvider,
    pub(crate) auth_provider: AuthProvider,
}

impl BindingRecord {
    #[cfg(any(test, all(windows, feature = "acp-fixture", debug_assertions)))]
    pub(crate) fn harness_id(&self) -> &'static str {
        self.harness_id
    }
    /// The curated harness this record serves, admitted or not; a
    /// user-defined agent's id lives in its registration.
    pub(crate) fn curated_harness_id(&self) -> Option<&'static str> {
        (!matches!(self.admission, Admission::CustomAcp(_))).then_some(self.harness_id)
    }

    pub(crate) fn binding_id(&self) -> &'static str {
        self.binding_id
    }

    /// A user-defined agent's record answers to the id of the agent its
    /// registration holds now, never to its internal profile id.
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
                self.binding_id == id
                    || id == crate::acp::bindings::claude::LEGACY_CLAUDE_BINDING_ID
            }
            _ => self.binding_id == id,
        }
    }

    pub(crate) fn session_operations_enabled(&self) -> bool {
        self.session_operations_enabled
    }

    pub(crate) fn requires_project_root(&self) -> bool {
        self.root_policy.requires_project_root()
    }

    pub(crate) fn dispatch_cancel(
        &self,
        service: &crate::acp::service::AcpService,
        intent: crate::acp::runtime::HostCancelIntent,
    ) -> Result<crate::acp::runtime::HostOutcome, crate::acp::service::CodexSessionError> {
        (self.cancel_dispatch)(service, intent)
    }

    pub(crate) fn dispatch_close(
        &self,
        service: &crate::acp::service::AcpService,
        command: crate::acp::store::CloseSessionCommand,
    ) -> Result<crate::acp::runtime::HostOutcome, crate::acp::service::CodexSessionError> {
        (self.close_dispatch)(service, command)
    }
}

pub(crate) struct AdmittedBindingRecord<'a> {
    record: &'a BindingRecord,
    binding: AdmittedBinding,
}

pub(crate) struct BindingIdentity<'a> {
    pub(crate) binding_digest: [u8; 32],
    pub(crate) binding_digest_hex: &'a str,
    pub(crate) artifact_digest: &'a str,
    pub(crate) harness_version: &'a str,
}

impl AdmittedBindingRecord<'_> {
    pub(crate) fn binding_id(&self) -> &str {
        match &self.binding {
            AdmittedBinding::StandardAcp { binding, .. } => binding.binding_id(),
            _ => self.record.binding_id(),
        }
    }

    pub(crate) fn identity(&self) -> BindingIdentity<'_> {
        match &self.binding {
            #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
            AdmittedBinding::Pi(binding) => BindingIdentity {
                binding_digest: binding.binding_digest(),
                binding_digest_hex: binding.binding_digest_hex(),
                artifact_digest: binding.artifact_digest(),
                harness_version: crate::acp::bindings::pi::PI_VERSION,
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

    #[cfg(all(test, windows))]
    pub(crate) fn codex_binding(
        &self,
    ) -> Result<&Arc<AdmittedCodexBinding>, RegistryAdmissionUnavailable> {
        super::codex::binding(&self.binding).ok_or(RegistryAdmissionUnavailable::Drift)
    }

    pub(crate) fn project_root(
        &self,
        database: &sage_db::database::Database,
        context: &crate::state::ActiveProjectContext<'_>,
    ) -> Result<BindingProjectRoot, ProjectRootAcquisitionError> {
        match self.record.root_policy {
            RootPolicy::Pi => super::record_root::single_root_authority(database, context)
                .map(BindingProjectRoot::Pi),
            RootPolicy::Codex => {
                crate::acp::bindings::codex::CodexProjectRootAuthority::acquire(database, context)
                    .map(BindingProjectRoot::Codex)
            }
            RootPolicy::Claude => super::record_root::single_root_authority(database, context)
                .map(BindingProjectRoot::Claude),
            RootPolicy::StandardAcp => {
                super::record_root::multi_root_authorities(database, context)
                    .map(BindingProjectRoot::StandardAcp)
            }
        }
    }

    pub(crate) fn into_factory(
        self,
        root: BindingProjectRoot,
        mcp: crate::acp::mcp::McpAdmission,
    ) -> Box<dyn RuntimeFactory> {
        (self.record.launch_factory)(self.binding, root, mcp)
    }

    pub(crate) fn supported_capabilities(
        &self,
    ) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
        (self.record.supported_capabilities)(&self.binding)
    }

    pub(crate) fn dispatch_turn(
        &self,
        service: &crate::acp::service::AcpService,
        intent: crate::acp::runtime::HostPromptIntent,
    ) -> Result<
        crate::acp::runtime::HostOutcome,
        crate::acp::prompt_send::PromptSendError<crate::acp::service::CodexSessionError>,
    > {
        (self.record.turn_dispatch)(service, intent)
    }
}

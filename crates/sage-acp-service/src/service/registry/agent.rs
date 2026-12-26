use std::sync::Arc;

use sage_acp_core::{AvailableCommand, McpAdmission, RuntimeFactory, TitleCapability};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    intent::CapabilitySnapshotV1,
    session_config::ConfigOption,
    usage::{UsageProbeOutcome, UsageSnapshot},
};
use sage_binding_acp::{AdmittedStandardAcpBinding, SignIn};
use sage_binding_claude::sdk::TranscriptError;
use sage_db::database::Database;
use sage_domain::harness::{
    HarnessCharacterisation, HarnessUnavailableReason, ModelOption, OfferedAuthMethod,
};
use sage_project::ProjectRootAcquisitionError;

use super::roots::{self, BindingProjectRoot};
use crate::service::{CodexAdmissionRefusal, project_roots::ProjectRoots};

pub struct BoundBuild {
    pub reported_version: String,
    pub characterisation: HarnessCharacterisation,
    pub account_model_discovery: bool,
    pub start_mode: Option<&'static str>,
    pub forbidden_modes: Vec<SessionAccessMode>,
}

impl BoundBuild {
    pub(super) fn new(version: &str, characterisation: HarnessCharacterisation) -> Self {
        Self {
            reported_version: version.to_owned(),
            characterisation,
            account_model_discovery: false,
            start_mode: None,
            forbidden_modes: Vec::new(),
        }
    }
}

pub trait AgentBinding: Send + Sync {
    fn harness_id(&self) -> &'static str;
    fn binding_id(&self) -> &'static str;
    fn unavailable_reason(&self) -> Option<HarnessUnavailableReason>;
    fn bound_build(&self) -> Option<BoundBuild>;
    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal>;

    fn curated_harness_id(&self) -> Option<&'static str> {
        Some(self.harness_id())
    }

    fn serves_harness(&self, id: &str) -> bool {
        self.harness_id() == id
    }

    fn serves_binding(&self, id: &str) -> bool {
        self.binding_id() == id
    }

    fn access_policy_binding_id(&self) -> &'static str {
        self.binding_id()
    }

    fn admission_available(&self) -> bool {
        self.unavailable_reason().is_none()
    }

    fn refused_below(&self) -> Option<&'static str> {
        None
    }

    fn requires_project_root(&self) -> bool {
        false
    }

    fn lists_account_models(&self) -> bool {
        false
    }

    fn refuses_edits(&self) -> bool {
        false
    }

    fn launch_models(&self, _probe: bool) -> Option<Vec<ModelOption>> {
        None
    }

    fn launch_effort(&self, _model: &ModelOption, _effort: &str) -> Option<ConfigOption> {
        None
    }

    fn probed_commands(&self) -> Option<Vec<AvailableCommand>> {
        None
    }

    fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        None
    }

    fn probe_usage_outcome(&self) -> UsageProbeOutcome {
        UsageProbeOutcome::TransientFailure
    }

    fn sign_in(&self) -> Option<&SignIn> {
        None
    }

    fn recorded_sign_in(&self) -> (Option<String>, Vec<OfferedAuthMethod>) {
        self.sign_in().map(SignIn::recorded).unwrap_or_default()
    }

    fn tested_title(&self) -> TitleCapability {
        TitleCapability::Receive
    }
}

pub struct BindingIdentity<'a> {
    pub binding_digest: [u8; 32],
    pub binding_digest_hex: &'a str,
    pub artifact_digest: &'a str,
    pub harness_version: &'a str,
}

macro_rules! identity {
    ($binding:expr) => {
        crate::service::registry::BindingIdentity {
            binding_digest: $binding.binding_digest(),
            binding_digest_hex: $binding.binding_digest_hex(),
            artifact_digest: $binding.artifact_digest(),
            harness_version: $binding.harness_version(),
        }
    };
}
pub(super) use identity;

pub trait AdmittedAgent: Send + Sync {
    fn identity(&self) -> BindingIdentity<'_>;
    fn capabilities(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionRefusal>;
    fn into_factory(
        self: Box<Self>,
        root: BindingProjectRoot,
        mcp: McpAdmission,
        full_access: bool,
    ) -> Box<dyn RuntimeFactory>;

    fn project_root(
        &self,
        database: &Database,
        context: &dyn ProjectRoots,
    ) -> Result<BindingProjectRoot, ProjectRootAcquisitionError> {
        roots::single(database, context)
    }

    fn standard_acp(&self) -> Option<&AdmittedStandardAcpBinding> {
        None
    }

    fn discovers_models(&self) -> bool {
        false
    }

    fn undo_cut(&self, _session: &str, _turn: &str) -> Result<Option<String>, TranscriptError> {
        Ok(None)
    }

    #[cfg(windows)]
    fn browser_mcp_version_notice(&self) -> Option<&'static str> {
        None
    }
}

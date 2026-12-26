use std::sync::Arc;

use sage_acp_core::{McpAdmission, RuntimeFactory, TitleCapability};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{CapabilitySnapshotV1, RewindCapability, RewindTargets},
    session_config::ConfigOption,
};
use sage_binding_pi::{
    PI_VERSION, PiNativeRuntimeFactory,
    native_admission::{
        AdmittedPiBinding, PI_BINDING_ID, PiAdmissionUnavailable as Unavailable,
        PiBindingRegistration,
    },
};
use sage_domain::harness::{HarnessUnavailableReason as Reason, ModelOption};

use super::{
    AdmittedAgent, AgentBinding, BindingIdentity, BindingProjectRoot, BoundBuild, agent::identity,
};
use crate::service::CodexAdmissionRefusal;

impl AgentBinding for PiBindingRegistration {
    fn harness_id(&self) -> &'static str {
        "pi"
    }

    fn binding_id(&self) -> &'static str {
        PI_BINDING_ID
    }

    fn unavailable_reason(&self) -> Option<Reason> {
        self.unavailable().map(|reason| match reason {
            Unavailable::DiscoveryPending => Reason::AdmissionIncomplete,
            Unavailable::Absent
            | Unavailable::PackageUnreadable
            | Unavailable::VersionUnreadable => Reason::CandidateInvalid,
            Unavailable::VersionUnsupported => Reason::VersionTooOld,
            Unavailable::NodeAbsent => Reason::NodeAbsent,
            Unavailable::NodeVersionUnreadable => Reason::NodeVersionUnreadable,
            Unavailable::NodeEngineMismatch => Reason::NodeEngineMismatch,
            Unavailable::Drift => Reason::DriftDetected,
        })
    }

    fn refused_below(&self) -> Option<&'static str> {
        self.refused_below()
    }

    fn bound_build(&self) -> Option<BoundBuild> {
        let binding = self.admitted()?;
        Some(BoundBuild::new(
            binding.harness_version(),
            binding.characterisation(),
        ))
    }

    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
        let binding = self.refresh().map_err(|_| CodexAdmissionRefusal::Drift)?;
        Ok(Box::new(binding))
    }

    fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        self.launch_models(probe)
    }

    fn launch_effort(&self, model: &ModelOption, effort: &str) -> Option<ConfigOption> {
        sage_binding_pi::launch_effort_option(model, effort)
    }

    fn tested_title(&self) -> TitleCapability {
        TitleCapability::GenerateIsolated
    }
}

impl AdmittedAgent for Arc<AdmittedPiBinding> {
    fn identity(&self) -> BindingIdentity<'_> {
        identity!(self)
    }

    fn capabilities(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionRefusal> {
        self.revalidate()
            .map_err(|_| CodexAdmissionRefusal::Drift)?;
        let version = RequiredText::new("protocolVersion", format!("pi-rpc-{PI_VERSION}"))
            .map_err(|_| CodexAdmissionRefusal::Drift)?;
        Ok(CapabilitySnapshotV1 {
            resume_session: true,
            prompt_resources: true,
            prompt_images: true,
            rewind: RewindCapability {
                targets: RewindTargets::AnyUserMessage,
                fork_at: true,
                ..Default::default()
            },
            native_session_compact: true,
            active_turn_steer: true,
            permission_reject_reason: true,
            model_change_during_turn: true,
            ..CapabilitySnapshotV1::new(version)
        })
    }

    fn into_factory(
        self: Box<Self>,
        root: BindingProjectRoot,
        mcp: McpAdmission,
        _full_access: bool,
    ) -> Box<dyn RuntimeFactory> {
        Box::new(PiNativeRuntimeFactory {
            binding: *self,
            root: root.primary,
            mcp,
        })
    }
}

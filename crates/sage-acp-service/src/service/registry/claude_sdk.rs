use std::sync::Arc;

use sage_acp_core::{AvailableCommand, McpAdmission, RuntimeFactory, TitleCapability};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{CapabilitySnapshotV1, GoalCapabilities},
    session_config::ConfigOption,
    usage::{UsageProbeOutcome, UsageSnapshot},
};
use sage_binding_claude::{
    LEGACY_CLAUDE_BINDING_ID,
    sdk::{
        self, AdmittedClaudeSdkBinding, CLAUDE_SDK_BINDING_ID, ClaudeSdkBindingRegistration,
        ClaudeSdkRuntimeFactory, TranscriptError,
    },
};
use sage_domain::harness::{HarnessUnavailableReason, ModelOption};

use super::{
    AdmittedAgent, AgentBinding, BindingIdentity, BindingProjectRoot, BoundBuild, agent::identity,
};
use crate::service::CodexAdmissionRefusal;

impl AgentBinding for ClaudeSdkBindingRegistration {
    fn harness_id(&self) -> &'static str {
        "claude-code"
    }

    fn binding_id(&self) -> &'static str {
        CLAUDE_SDK_BINDING_ID
    }

    fn serves_binding(&self, id: &str) -> bool {
        id == CLAUDE_SDK_BINDING_ID || id == LEGACY_CLAUDE_BINDING_ID
    }

    fn unavailable_reason(&self) -> Option<HarnessUnavailableReason> {
        self.unavailable().map(Into::into)
    }

    fn refused_below(&self) -> Option<&'static str> {
        self.refused_below()
    }

    fn bound_build(&self) -> Option<BoundBuild> {
        let binding = self.admitted()?;
        Some(BoundBuild {
            start_mode: sdk::known_start_mode(&binding),
            forbidden_modes: sdk::known_forbidden_modes(&binding),
            ..BoundBuild::new(binding.harness_version(), binding.characterisation())
        })
    }

    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
        let binding = self.refresh().map_err(|_| CodexAdmissionRefusal::Drift)?;
        Ok(Box::new(binding))
    }

    fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        let binding = self.admitted()?;
        if probe {
            sdk::probed_models(&binding)
        } else {
            sdk::known_models(&binding)
        }
    }

    fn launch_effort(&self, model: &ModelOption, effort: &str) -> Option<ConfigOption> {
        sdk::launch_effort_option(model, effort)
    }

    fn probed_commands(&self) -> Option<Vec<AvailableCommand>> {
        sdk::probed_commands(&*self.admitted()?)
    }

    fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        sdk::known_usage(&*self.admitted()?)
    }

    fn probe_usage_outcome(&self) -> UsageProbeOutcome {
        self.admitted()
            .map_or(UsageProbeOutcome::TransientFailure, |binding| {
                sdk::probe_usage_outcome(&binding)
            })
    }

    fn tested_title(&self) -> TitleCapability {
        TitleCapability::GenerateIsolated
    }
}

impl AdmittedAgent for Arc<AdmittedClaudeSdkBinding> {
    fn identity(&self) -> BindingIdentity<'_> {
        identity!(self)
    }

    fn capabilities(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionRefusal> {
        self.revalidate()
            .map_err(|_| CodexAdmissionRefusal::Drift)?;
        let version =
            RequiredText::new("protocolVersion", "1").map_err(|_| CodexAdmissionRefusal::Drift)?;
        Ok(CapabilitySnapshotV1 {
            resume_session: true,
            rewind: sdk::rewind_capability(self.harness_version()),
            native_session_compact: true,
            background_task_output_read: true,
            goal: GoalCapabilities {
                set: true,
                clear: true,
                ..Default::default()
            },
            active_turn_steer: true,
            child_transcript_read: true,
            permission_reject_reason: true,
            model_change_during_turn: true,
            prompt_resources: true,
            prompt_images: true,
            ..CapabilitySnapshotV1::new(version)
        })
    }

    fn into_factory(
        self: Box<Self>,
        root: BindingProjectRoot,
        mcp: McpAdmission,
        _full_access: bool,
    ) -> Box<dyn RuntimeFactory> {
        Box::new(ClaudeSdkRuntimeFactory {
            binding: *self,
            root: root.primary,
            mcp,
        })
    }

    fn undo_cut(&self, session: &str, turn: &str) -> Result<Option<String>, TranscriptError> {
        let config = self.config_directory().ok_or(TranscriptError::Unreadable)?;
        sdk::resolve_undo(&config, session, turn)
    }
}

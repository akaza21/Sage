use std::sync::Arc;

use sage_acp_core::{CustomAcpAgent, McpAdmission, RuntimeFactory, TitleCapability};
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{CapabilitySnapshotV1, GoalCapabilities, RewindCapability},
    session_config::{Choice, Choices, ConfigId, ConfigKind, ConfigOption, Label},
    usage::{UsageProbeOutcome, UsageSnapshot},
};
use sage_binding_acp::{
    ANTIGRAVITY_BINDING_ID, AdmittedStandardAcpBinding, AntigravityAdmissionUnavailable,
    AntigravityBindingRegistration, CUSTOM_ACP_POLICY_ID, CustomAcpRegistration,
    OPENCODE_BINDING_ID, OpenCodeAdmissionUnavailable, OpenCodeBindingRegistration, SignIn,
    StandardAcpBindingSource, StandardAcpRuntimeFactory,
};
use sage_db::database::Database;
use sage_domain::harness::{
    HarnessCharacterisation, HarnessUnavailableReason as Reason, ModelOption,
};
use sage_project::ProjectRootAcquisitionError;

use super::{
    AdmittedAgent, AgentBinding, BindingIdentity, BindingProjectRoot, BindingRegistry, BoundBuild,
    agent::identity, roots,
};
use crate::service::{CodexAdmissionRefusal, project_roots::ProjectRoots};

struct AdmittedAcp {
    source: Arc<dyn StandardAcpBindingSource>,
    binding: Arc<AdmittedStandardAcpBinding>,
}

fn admitted<E>(
    source: Arc<dyn StandardAcpBindingSource>,
    binding: Result<Arc<AdmittedStandardAcpBinding>, E>,
) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
    let binding = binding.map_err(|_| CodexAdmissionRefusal::Drift)?;
    Ok(Box::new(AdmittedAcp { source, binding }))
}

fn bound(
    binding: &AdmittedStandardAcpBinding,
    characterise: fn(&str) -> HarnessCharacterisation,
) -> BoundBuild {
    let version = binding.harness_version();
    BoundBuild::new(version, characterise(version))
}

impl AgentBinding for OpenCodeBindingRegistration {
    fn harness_id(&self) -> &'static str {
        "opencode"
    }

    fn binding_id(&self) -> &'static str {
        OPENCODE_BINDING_ID
    }

    fn unavailable_reason(&self) -> Option<Reason> {
        use OpenCodeAdmissionUnavailable as Unavailable;
        self.unavailable().map(|reason| match reason {
            Unavailable::DiscoveryPending => Reason::AdmissionIncomplete,
            Unavailable::Absent | Unavailable::CandidateInvalid => Reason::CandidateInvalid,
            Unavailable::Drift => Reason::DriftDetected,
        })
    }

    fn bound_build(&self) -> Option<BoundBuild> {
        Some(bound(
            &*self.admitted()?,
            sage_acp_core::opencode_characterisation,
        ))
    }

    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
        let binding = self.refresh();
        admitted(self, binding)
    }

    fn tested_title(&self) -> TitleCapability {
        TitleCapability::ReadExisting
    }
}

impl AgentBinding for AntigravityBindingRegistration {
    fn harness_id(&self) -> &'static str {
        "antigravity"
    }

    fn binding_id(&self) -> &'static str {
        ANTIGRAVITY_BINDING_ID
    }

    fn unavailable_reason(&self) -> Option<Reason> {
        use AntigravityAdmissionUnavailable as Unavailable;
        self.unavailable().map(|reason| match reason {
            Unavailable::DiscoveryPending => Reason::AdmissionIncomplete,
            Unavailable::Absent
            | Unavailable::VersionUnreadable
            | Unavailable::CandidateInvalid => Reason::CandidateInvalid,
            Unavailable::VersionUnsupported => Reason::VersionTooOld,
            Unavailable::Drift => Reason::DriftDetected,
        })
    }

    fn refused_below(&self) -> Option<&'static str> {
        self.refused_below()
    }

    fn bound_build(&self) -> Option<BoundBuild> {
        Some(bound(
            &*self.admitted()?,
            sage_acp_core::antigravity_characterisation,
        ))
    }

    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
        let binding = self.refresh();
        admitted(self, binding)
    }

    fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        self.launch_models(probe)
    }

    fn launch_effort(&self, model: &ModelOption, effort: &str) -> Option<ConfigOption> {
        launch_effort_option(model, effort)
    }

    fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        self.known_probed_usage()
    }

    fn probe_usage_outcome(&self) -> UsageProbeOutcome {
        self.probe_usage_outcome()
    }

    fn sign_in(&self) -> Option<&SignIn> {
        Some(&self.sign_in)
    }
}

impl AgentBinding for CustomAcpRegistration {
    fn harness_id(&self) -> &'static str {
        self.profile().harness_id
    }

    fn binding_id(&self) -> &'static str {
        self.profile().binding_id
    }

    fn curated_harness_id(&self) -> Option<&'static str> {
        None
    }

    fn serves_harness(&self, id: &str) -> bool {
        self.serves(id)
    }

    fn serves_binding(&self, id: &str) -> bool {
        self.serves(id)
    }

    fn access_policy_binding_id(&self) -> &'static str {
        CUSTOM_ACP_POLICY_ID
    }

    fn unavailable_reason(&self) -> Option<Reason> {
        self.unavailable().map(|reason| reason.reason())
    }

    fn bound_build(&self) -> Option<BoundBuild> {
        Some(bound(&*self.admitted()?, |_| {
            HarnessCharacterisation::Uncharacterised
        }))
    }

    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
        let binding = self.refresh();
        admitted(self, binding)
    }

    fn sign_in(&self) -> Option<&SignIn> {
        Some(&self.sign_in)
    }
}

impl AdmittedAgent for AdmittedAcp {
    fn identity(&self) -> BindingIdentity<'_> {
        identity!(self.binding)
    }

    fn capabilities(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionRefusal> {
        let ceiling = self.binding.profile().capability_ceiling;
        let version =
            RequiredText::new("protocolVersion", "1").map_err(|_| CodexAdmissionRefusal::Drift)?;
        Ok(CapabilitySnapshotV1 {
            resume_session: ceiling.resume_session,
            load_session: ceiling.load_session,
            close_session: true,
            rewind: RewindCapability::latest_fork(false),
            native_session_compact: ceiling.native_session_compact,
            native_session_import: ceiling.native_session_import,
            goal: GoalCapabilities {
                set: ceiling.goal_set,
                ..Default::default()
            },
            active_turn_steer: ceiling.active_turn_steer,
            collaboration_event_projection: ceiling.collaboration_event_projection,
            model_count: if ceiling.dynamic_config { 128 } else { 0 },
            prompt_resources: true,
            prompt_images: ceiling.prompt_images,
            config_count: if ceiling.dynamic_config { 16 } else { 0 },
            ..CapabilitySnapshotV1::new(version)
        })
    }

    fn into_factory(
        self: Box<Self>,
        root: BindingProjectRoot,
        mcp: McpAdmission,
        full_access: bool,
    ) -> Box<dyn RuntimeFactory> {
        Box::new(
            StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
                self.source,
                self.binding,
                root.primary,
                root.additional,
                mcp,
            )
            .with_full_access(full_access),
        )
    }

    fn project_root(
        &self,
        database: &Database,
        context: &dyn ProjectRoots,
    ) -> Result<BindingProjectRoot, ProjectRootAcquisitionError> {
        roots::several(database, context)
    }

    fn standard_acp(&self) -> Option<&AdmittedStandardAcpBinding> {
        Some(&self.binding)
    }
}

fn launch_effort_option(model: &ModelOption, effort: &str) -> Option<ConfigOption> {
    if !model.lists_effort(effort) {
        return None;
    }
    let choices = model
        .effort_levels
        .as_ref()?
        .iter()
        .map(|level| {
            let title = if level == "xhigh" {
                "Extra".to_string()
            } else {
                let mut chars = level.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_uppercase().chain(chars).collect()
                })
            };
            Ok::<_, String>(Choice {
                value: ConfigId::new("configValue", level).map_err(|e| e.to_string())?,
                name: Label::new("configChoiceName", &title).map_err(|e| e.to_string())?,
                description: None,
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some(ConfigOption {
        id: ConfigId::new("configId", "thought_level").ok()?,
        name: Label::new("configName", "Effort").ok()?,
        description: Some(
            SafeText::new(
                "configDescription",
                "Available thinking effort levels for this model",
            )
            .ok()?,
        ),
        category: Some(ConfigId::new("configCategory", "thought_level").ok()?),
        default_value: None,
        kind: ConfigKind::Select {
            current_value: ConfigId::new("currentValue", effort).ok()?,
            options: Choices::Flat(BoundedVec::new("configChoices", choices).ok()?),
        },
    })
}

impl BindingRegistry {
    pub fn custom_acp_registrations(&self) -> &[Arc<CustomAcpRegistration>] {
        &self.custom
    }

    pub fn custom_acp(&self, id: &str) -> Option<&Arc<CustomAcpRegistration>> {
        self.custom
            .iter()
            .find(|registration| registration.serves(id))
    }

    pub fn apply_custom_acp_agents(&self, agents: &[CustomAcpAgent]) {
        let mut placed = vec![false; agents.len()];
        for registration in &self.custom {
            let held = registration
                .agent_id()
                .and_then(|id| agents.iter().position(|agent| agent.id == id));
            if let Some(index) = held {
                placed[index] = true;
            }
            registration.apply(held.map(|index| &agents[index]));
        }
        for (agent, _) in agents.iter().zip(&placed).filter(|(_, placed)| !**placed) {
            if let Some(registration) = self
                .custom
                .iter()
                .find(|registration| registration.is_vacant())
            {
                registration.apply(Some(agent));
            }
        }
    }
}

use std::sync::Arc;

use crate::service::registry::AuthProvider;
use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::CapabilitySnapshotV1,
    session_config::{Choice, Choices, ConfigId, ConfigKind, ConfigOption, Label},
};
use sage_binding_acp::{CustomAcpRegistration, StandardAcpRuntimeFactory};
use sage_domain::harness::ModelOption;

use super::{
    Admission, AdmittedBinding, BindingProjectRoot, BindingRecord, BindingRegistry,
    RegistryAdmissionUnavailable, RootPolicy,
};
use sage_acp_core::CustomAcpAgent;

fn launch_factory(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    mcp: sage_acp_core::McpAdmission,
) -> Box<dyn RuntimeFactory> {
    launch_factory_with_full_access(binding, root, mcp, false)
}

pub(super) fn launch_factory_with_full_access(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    mcp: sage_acp_core::McpAdmission,
    full_access: bool,
) -> Box<dyn RuntimeFactory> {
    let (AdmittedBinding::StandardAcp { source, binding }, BindingProjectRoot::StandardAcp(roots)) =
        (binding, root)
    else {
        unreachable!(
            "a standard ACP record receives only standard ACP admission and root authority"
        )
    };
    Box::new(
        StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
            source,
            binding,
            roots.primary,
            roots.additional,
            mcp,
        )
        .with_full_access(full_access),
    )
}

fn capabilities(
    binding: &AdmittedBinding,
) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
    let AdmittedBinding::StandardAcp { binding, .. } = binding else {
        return Err(RegistryAdmissionUnavailable::Drift);
    };
    let ceiling = binding.profile().capability_ceiling;
    let rewind = if ceiling.fork_session {
        sage_acp_protocol::intent::RewindCapability {
            effects: sage_acp_protocol::intent::RewindEffects {
                conversation: true,
                files: false,
                file_preview: false,
            },
            targets: sage_acp_protocol::intent::RewindTargets::AnyUserMessage,
            fork_at: true,
            on_resume: false,
            runtime_checkpoint: false,
            fork_latest: false,
            fork_rebind: true,
        }
    } else {
        sage_acp_protocol::intent::RewindCapability::default()
    };
    Ok(CapabilitySnapshotV1 {
        resume_session: ceiling.resume_session,
        load_session: ceiling.load_session,
        close_session: true,
        rewind,
        native_session_compact: ceiling.native_session_compact,
        native_session_import: ceiling.native_session_import,
        goal: sage_acp_protocol::intent::GoalCapabilities {
            set: ceiling.goal_set,
            ..Default::default()
        },
        active_turn_steer: ceiling.active_turn_steer,
        collaboration_event_projection: ceiling.collaboration_event_projection,
        model_count: if ceiling.dynamic_config { 128 } else { 0 },
        prompt_resources: true,
        prompt_images: ceiling.prompt_images,
        config_count: if ceiling.dynamic_config { 16 } else { 0 },
        ..CapabilitySnapshotV1::new(
            RequiredText::new("protocolVersion", "1")
                .map_err(|_| RegistryAdmissionUnavailable::Drift)?,
        )
    })
}

pub(super) fn custom_record(registration: Arc<CustomAcpRegistration>) -> BindingRecord {
    let profile = registration.profile();
    BindingRecord {
        auth_provider: AuthProvider::StandardAcp,
        ..record(
            profile.harness_id,
            profile.binding_id,
            Admission::CustomAcp(registration),
        )
    }
}

pub(super) fn record(
    harness_id: &'static str,
    binding_id: &'static str,
    admission: Admission,
) -> BindingRecord {
    BindingRecord::new(
        (harness_id, binding_id),
        RootPolicy::StandardAcp,
        admission,
        launch_factory,
        capabilities,
    )
}

pub(super) fn launch_effort_option(model: &ModelOption, effort: &str) -> Option<ConfigOption> {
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
    pub fn custom_acp_registrations(&self) -> impl Iterator<Item = &Arc<CustomAcpRegistration>> {
        self.custom
            .iter()
            .filter_map(|record| match &record.admission {
                Admission::CustomAcp(registration) => Some(registration),
                _ => None,
            })
    }

    pub fn custom_acp(&self, id: &str) -> Option<&Arc<CustomAcpRegistration>> {
        self.custom_acp_registrations()
            .find(|registration| registration.serves(id))
    }

    pub fn apply_custom_acp_agents(&self, agents: &[CustomAcpAgent]) {
        let mut placed = vec![false; agents.len()];
        for registration in self.custom_acp_registrations() {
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
                .custom_acp_registrations()
                .find(|registration| registration.is_vacant())
            {
                registration.apply(Some(agent));
            }
        }
    }
}

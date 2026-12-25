use std::sync::Arc;

use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::{contract::RequiredText, intent::CapabilitySnapshotV1};
use sage_binding_claude::sdk::{
    CLAUDE_SDK_BINDING_ID, ClaudeSdkBindingRegistration, ClaudeSdkRuntimeFactory,
};

use super::{
    Admission, AdmittedBinding, AuthProvider, BindingProjectRoot, BindingRecord, ModelProvider,
    RegistryAdmissionUnavailable, RootPolicy,
};

pub(super) fn record(registration: Arc<ClaudeSdkBindingRegistration>) -> BindingRecord {
    BindingRecord {
        harness_id: "claude-code",
        binding_id: CLAUDE_SDK_BINDING_ID,
        wire: None,
        root_policy: RootPolicy::Claude,
        session_operations_enabled: true,
        admission: Admission::ClaudeSdk(registration),
        launch_factory,
        supported_capabilities: capabilities,
        turn_dispatch: crate::service::AcpService::send_session_turn,
        cancel_dispatch: crate::service::AcpService::cancel_session_turn,
        launch_effort: Some(sage_binding_claude::sdk::launch_effort_option),
        model_provider: ModelProvider::ClaudeAdapter,
        auth_provider: AuthProvider::Claude,
    }
}

fn launch_factory(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    mcp: sage_acp_core::McpAdmission,
) -> Box<dyn RuntimeFactory> {
    let (AdmittedBinding::ClaudeSdk(binding), BindingProjectRoot::Claude(root)) = (binding, root)
    else {
        unreachable!("Claude SDK record receives only Claude SDK admission and root authority")
    };
    Box::new(ClaudeSdkRuntimeFactory { binding, root, mcp })
}

fn capabilities(
    binding: &AdmittedBinding,
) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
    let AdmittedBinding::ClaudeSdk(binding) = binding else {
        return Err(RegistryAdmissionUnavailable::Drift);
    };
    binding
        .revalidate()
        .map_err(|_| RegistryAdmissionUnavailable::Drift)?;
    ceiling(binding.harness_version())
}

fn ceiling(version: &str) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
    Ok(CapabilitySnapshotV1 {
        resume_session: true,
        rewind: sage_binding_claude::sdk::rewind_capability(version),
        native_session_compact: true,
        background_task_output_read: true,
        goal: sage_acp_protocol::intent::GoalCapabilities {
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
        ..CapabilitySnapshotV1::new(
            RequiredText::new("protocolVersion", "1")
                .map_err(|_| RegistryAdmissionUnavailable::Drift)?,
        )
    })
}

pub(super) fn launch_models(
    registration: &ClaudeSdkBindingRegistration,
    probe: bool,
) -> Option<Vec<sage_domain::harness::ModelOption>> {
    use sage_binding_claude::sdk;
    let binding = registration.admitted()?;
    if probe {
        sdk::probed_models(&binding)
    } else {
        sdk::known_models(&binding)
    }
}

use std::sync::Arc;

use crate::acp::bindings::{
    claude::sdk::{CLAUDE_SDK_BINDING_ID, ClaudeSdkBindingRegistration, ClaudeSdkRuntimeFactory},
    runtime::RuntimeFactory,
};
use sage_acp_protocol::{
    contract::{RequiredText, SchemaVersionV1},
    intent::CapabilitySnapshotV1,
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
        turn_dispatch: crate::acp::service::AcpService::send_session_turn,
        cancel_dispatch: crate::acp::service::AcpService::cancel_session_turn,
        close_dispatch: crate::acp::service::AcpService::close_session,
        launch_effort: Some(crate::acp::bindings::claude::sdk::launch_effort_option),
        model_provider: ModelProvider::ClaudeAdapter,
        auth_provider: AuthProvider::Claude,
    }
}

#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub(super) fn fixture_record(
    selection: crate::launch_profile::FixtureSelection,
) -> Result<BindingRecord, crate::acp::bindings::adapter::AdapterRuntimeError> {
    let registration = ClaudeSdkBindingRegistration::desktop_fixture(selection)?;
    let mut record = record(Arc::new(registration));
    record.auth_provider = AuthProvider::None;
    Ok(record)
}

fn launch_factory(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    mcp: crate::acp::mcp::McpAdmission,
) -> Box<dyn RuntimeFactory> {
    let (AdmittedBinding::ClaudeSdk(binding), BindingProjectRoot::Claude(root)) = (binding, root)
    else {
        unreachable!("Claude SDK record receives only Claude SDK admission and root authority")
    };
    // Forward Sage's session-scoped local MCP server (browser + artifacts) to Claude Code.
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
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new("protocolVersion", "1")
            .map_err(|_| RegistryAdmissionUnavailable::Drift)?,
        new_session: true,
        resume_session: true,
        load_session: false,
        close_session: false,
        prompt: true,
        cancel: true,
        rewind: crate::acp::bindings::claude::sdk::rewind_capability(version),
        native_session_compact: true,
        native_session_import: false,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: true,
        goal: sage_acp_protocol::intent::GoalCapabilities {
            set: true,
            clear: true,
            ..Default::default()
        },
        active_turn_steer: true,
        child_conversation_projection: false,
        child_transcript_read: true,
        permission_reject_reason: true,
        model_change_during_turn: true,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: true,
        prompt_images: true,
        config_count: 0,
    })
}

pub(super) fn launch_models(
    registration: &ClaudeSdkBindingRegistration,
    probe: bool,
) -> Option<Vec<sage_domain::harness::ModelOption>> {
    use crate::acp::bindings::claude::sdk;
    let binding = registration.admitted()?;
    if probe {
        sdk::probed_models(&binding)
    } else {
        sdk::known_models(&binding)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sdk_route_admits_the_image_blocks_its_bridge_forwards() {
        assert!(super::ceiling("2.1.326").expect("ceiling").prompt_images);
    }
}

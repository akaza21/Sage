use std::sync::Arc;

use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::{contract::RequiredText, intent::CapabilitySnapshotV1};
use sage_binding_pi::{
    PI_VERSION, PiNativeRuntimeFactory,
    native_admission::{PI_BINDING_ID, PiBindingRegistration},
};

use super::{
    Admission, AdmittedBinding, AuthProvider, BindingProjectRoot, BindingRecord, ModelProvider,
    RegistryAdmissionUnavailable, RootPolicy,
};

pub(super) fn record(registration: Arc<PiBindingRegistration>) -> BindingRecord {
    BindingRecord {
        harness_id: "pi",
        binding_id: PI_BINDING_ID,
        wire: None,
        root_policy: RootPolicy::Pi,
        session_operations_enabled: true,
        admission: Admission::PiNative(registration),
        launch_factory,
        supported_capabilities: capabilities,
        turn_dispatch: crate::service::AcpService::send_session_turn,
        cancel_dispatch: crate::service::AcpService::cancel_session_turn,
        launch_effort: Some(sage_binding_pi::launch_effort_option),
        model_provider: ModelProvider::NoAccountModels,
        auth_provider: AuthProvider::None,
    }
}

fn launch_factory(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    mcp: sage_acp_core::McpAdmission,
) -> Box<dyn RuntimeFactory> {
    let (AdmittedBinding::PiNative(binding), BindingProjectRoot::Pi(root)) = (binding, root) else {
        unreachable!("Pi native authority mismatch")
    };
    Box::new(PiNativeRuntimeFactory { binding, root, mcp })
}

fn capabilities(
    binding: &AdmittedBinding,
) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
    let AdmittedBinding::PiNative(binding) = binding else {
        return Err(RegistryAdmissionUnavailable::Drift);
    };
    binding
        .revalidate()
        .map_err(|_| RegistryAdmissionUnavailable::Drift)?;
    let version = RequiredText::new("protocolVersion", format!("pi-rpc-{PI_VERSION}"))
        .map_err(|_| RegistryAdmissionUnavailable::Drift)?;
    Ok(CapabilitySnapshotV1 {
        resume_session: true,
        prompt_resources: true,
        prompt_images: true,
        rewind: sage_acp_protocol::intent::RewindCapability {
            targets: sage_acp_protocol::intent::RewindTargets::AnyUserMessage,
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

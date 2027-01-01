use std::sync::Arc;

use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::{contract::RequiredText, intent::CapabilitySnapshotV1};
use sage_binding_pi::{
    PI_VERSION, PiNativeRuntimeFactory,
    native_admission::{PI_BINDING_ID, PiBindingRegistration},
};

use super::{
    Admission, AdmittedBinding, BindingProjectRoot, BindingRecord, RegistryAdmissionUnavailable,
    RootPolicy,
};

pub(super) fn record(registration: Arc<PiBindingRegistration>) -> BindingRecord {
    BindingRecord {
        launch_effort: Some(sage_binding_pi::launch_effort_option),
        ..BindingRecord::new(
            ("pi", PI_BINDING_ID),
            RootPolicy::Pi,
            Admission::PiNative(registration),
            launch_factory,
            capabilities,
        )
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
        },
        native_session_compact: true,
        active_turn_steer: true,
        permission_reject_reason: true,
        model_change_during_turn: true,
        ..CapabilitySnapshotV1::new(version)
    })
}

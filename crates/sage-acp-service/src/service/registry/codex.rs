use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::{codex_protocol::PINNED_PROTOCOL_IDENTITY, intent::CapabilitySnapshotV1};
use sage_binding_codex::{
    CODEX_BINDING_ID, CODEX_SCHEMA_SHA256, CodexBindingRegistration, CodexRuntimeFactory,
};

use super::{
    Admission, AdmittedBinding, AuthProvider, BindingProjectRoot, BindingRecord, ModelProvider,
    RegistryAdmissionUnavailable, RootPolicy, WireIdentity,
};

pub(super) fn record(registration: CodexBindingRegistration) -> BindingRecord {
    BindingRecord {
        wire: Some(WireIdentity {
            protocol: PINNED_PROTOCOL_IDENTITY,
            schema_sha256: CODEX_SCHEMA_SHA256,
        }),
        launch_effort: Some(sage_binding_codex::launch_effort_option),
        model_provider: ModelProvider::CodexAccount,
        auth_provider: AuthProvider::Codex,
        ..BindingRecord::new(
            ("codex", CODEX_BINDING_ID),
            RootPolicy::Codex,
            Admission::Codex(registration),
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
    let (AdmittedBinding::Codex(binding), BindingProjectRoot::Codex(root)) = (binding, root) else {
        unreachable!("curated Codex record receives only Codex admission and root authority")
    };
    Box::new(CodexRuntimeFactory::with_mcp(binding, root, mcp))
}

fn capabilities(
    binding: &AdmittedBinding,
) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
    let AdmittedBinding::Codex(binding) = binding else {
        return Err(RegistryAdmissionUnavailable::Drift);
    };
    binding
        .capability_ceiling()
        .map_err(RegistryAdmissionUnavailable::Codex)
}

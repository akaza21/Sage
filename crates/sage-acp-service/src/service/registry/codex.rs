#[cfg(all(any(test, feature = "test-support"), windows))]
use std::sync::Arc;

use sage_acp_core::RuntimeFactory;
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use sage_binding_codex::CodexRuntimeFactory;

use super::{AdmittedBinding, BindingProjectRoot, RegistryAdmissionUnavailable};

#[cfg(all(any(test, feature = "test-support"), windows))]
use sage_binding_codex::AdmittedCodexBinding;

pub(super) fn launch_factory(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    mcp: sage_acp_core::McpAdmission,
) -> Box<dyn RuntimeFactory> {
    let (AdmittedBinding::Codex(binding), BindingProjectRoot::Codex(root)) = (binding, root) else {
        unreachable!("curated Codex record receives only Codex admission and root authority")
    };
    Box::new(CodexRuntimeFactory::with_mcp(binding, root, mcp))
}

pub(super) fn capabilities(
    binding: &AdmittedBinding,
) -> Result<CapabilitySnapshotV1, RegistryAdmissionUnavailable> {
    let AdmittedBinding::Codex(binding) = binding else {
        return Err(RegistryAdmissionUnavailable::Drift);
    };
    binding
        .capability_ceiling()
        .map_err(RegistryAdmissionUnavailable::Codex)
}

#[cfg(all(any(test, feature = "test-support"), windows))]
pub(super) fn binding(binding: &AdmittedBinding) -> Option<&Arc<AdmittedCodexBinding>> {
    match binding {
        AdmittedBinding::Codex(binding) => Some(binding),
        AdmittedBinding::ClaudeSdk(_)
        | AdmittedBinding::StandardAcp { .. }
        | AdmittedBinding::PiNative(_) => None,
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        AdmittedBinding::Pi(_) => None,
    }
}

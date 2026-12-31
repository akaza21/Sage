use std::sync::Arc;

use sage_acp_protocol::scheduler::RuntimeOwner;

use super::AcpService;
use sage_acp_runtime::RuntimeHost;

impl AcpService {
    pub fn install_runtime_for_test(&self, owner: RuntimeOwner, runtime: Arc<RuntimeHost>) {
        self.install_runtime_on_lane_for_test(0, owner, runtime);
    }

    pub fn install_runtime_on_lane_for_test(
        &self,
        lane_index: usize,
        owner: RuntimeOwner,
        runtime: Arc<RuntimeHost>,
    ) {
        self.lane_at(lane_index)
            .runtime
            .claim(owner, runtime)
            .expect("empty test slot");
    }

    pub fn reserve_tree_for_test(
        &self,
        owner: RuntimeOwner,
    ) -> sage_acp_protocol::scheduler::TreeLease {
        self.reserve_tree_on_lane_for_test(0, owner)
    }

    pub fn reserve_tree_on_lane_for_test(
        &self,
        lane_index: usize,
        owner: RuntimeOwner,
    ) -> sage_acp_protocol::scheduler::TreeLease {
        self.idle_release.note_owner_activated(&owner);
        self.lane_at(lane_index)
            .scheduler
            .reserve_tree(owner)
            .expect("reserve test lane tree")
    }

    pub fn install_agents_mcp_stop_on_lane_for_test(
        &self,
        lane_index: usize,
        handle: crate::delegation::mcp_transport::AgentsMcpStopHandle,
    ) {
        self.lane_at(lane_index)
            .runtime
            .install_mcp_listener(super::host::InstalledMcpListener::Agents(handle));
    }

    pub fn install_artifacts_mcp_stop_on_lane_for_test(
        &self,
        lane_index: usize,
        handle: crate::artifacts_mcp::ArtifactsMcpStopHandle,
    ) {
        self.lane_at(lane_index)
            .runtime
            .install_mcp_listener(super::host::InstalledMcpListener::Artifacts(handle));
    }

    pub fn holds_lane_for_test(&self, owner: &RuntimeOwner) -> bool {
        self.lane_for(owner).is_some()
    }
}

#[cfg(windows)]
impl AcpService {
    pub fn seed_codex_discovery_for_test(
        &self,
        project_root: &sage_binding_codex::CodexProjectRootAuthority,
        model: Option<sage_acp_protocol::intent::ModelId>,
    ) {
        let binding = self.codex_registration().refresh().unwrap();
        self.codex_discovery_manager()
            .seed_session_validation_for_test(project_root, binding.binding_digest(), model);
    }
}

pub struct PreparedActivationProbe(super::session::PreparedActivation);

impl PreparedActivationProbe {
    pub fn mode(&self) -> &sage_acp_core::ActivationMode {
        &self.0.intent.mode
    }

    pub fn launched_full_access(&self) -> bool {
        self.0.launched_full_access
    }

    pub fn launch_spec(
        &mut self,
    ) -> Result<sage_acp_core::LaunchSpec, sage_acp_core::AdapterRuntimeError> {
        self.0.runtime.launch_spec()
    }
}

impl AcpService {
    pub fn prepare_session_activation_for_test(
        &self,
        admitted: super::registry::AdmittedBindingRecord<'_>,
        command: sage_acp_store::ActivateSessionCommand,
        project_root: super::registry::BindingProjectRoot,
    ) -> Result<PreparedActivationProbe, super::CodexSessionError> {
        self.prepare_session_activation_with_full_access(admitted, command, project_root, None)
            .map(|(_, prepared)| PreparedActivationProbe(prepared))
    }
}

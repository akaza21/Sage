use std::sync::{Arc, atomic::Ordering};

use sage_acp_protocol::scheduler::RuntimeOwner;

use super::{
    AcpService,
    live_lanes::{ActivationClaim, LiveLane},
};
use sage_acp_runtime::RuntimeHost;

impl AcpService {
    pub fn install_runtime_for_test(&self, owner: RuntimeOwner, runtime: Arc<RuntimeHost>) {
        self.lane_at(0)
            .runtime
            .claim(owner, runtime)
            .expect("empty test slot");
    }

    pub fn reserve_tree_for_test(
        &self,
        owner: RuntimeOwner,
    ) -> sage_acp_protocol::scheduler::TreeLease {
        self.lane_at(0)
            .scheduler
            .reserve_tree(owner)
            .expect("reserve test lane tree")
    }

    pub(crate) fn claim_lane_activation_for_test(
        &self,
        owner: &RuntimeOwner,
    ) -> ActivationClaim<'_> {
        let lane = self
            .lanes
            .iter()
            .find(|lane| lane.holds(owner))
            .expect("a lane serves the owner");
        assert!(
            lane.activating
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        );
        ActivationClaim { lane }
    }

    pub fn release_lane_activation_for_test(&self, owner: &RuntimeOwner) {
        drop(self.claim_lane_activation_for_test(owner));
    }

    pub fn lane_busy_refusals_for_test(&self) -> usize {
        self.lane_busy_refusals.load(Ordering::Acquire)
    }

    pub fn hold_lane_until_busy_for_test(&self, owner: &RuntimeOwner) {
        std::mem::forget(self.claim_lane_activation_for_test(owner));
        self.yield_lane_on_busy.store(true, Ordering::Release);
    }

    pub fn control_running_refusals_for_test(&self) -> usize {
        self.control_running_refusals.load(Ordering::Acquire)
    }

    pub fn lane_active_for_test(&self, index: usize) -> bool {
        self.lane_at(index).scheduler.active().is_some()
    }

    pub fn lane_recovery_empty_for_test(&self, index: usize) -> bool {
        self.lane_at(index)
            .codex_recovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none()
    }

    pub fn holds_lane_for_test(&self, owner: &RuntimeOwner) -> bool {
        self.lane_for(owner).is_some()
    }

    pub fn host_for_test(&self, owner: &RuntimeOwner) -> Option<Arc<RuntimeHost>> {
        self.host_for(owner).ok()
    }

    pub(super) fn observe_control_running_for_test(&self) {
        self.control_running_refusals.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn observe_lane_busy_for_test(&self, lane: &LiveLane) {
        self.lane_busy_refusals.fetch_add(1, Ordering::AcqRel);
        if self.yield_lane_on_busy.swap(false, Ordering::AcqRel) {
            lane.activating.store(false, Ordering::Release);
        }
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

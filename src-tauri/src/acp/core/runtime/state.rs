use super::{AdapterEgress, AdapterRuntimeError, HarnessAdapter, NativeRuntime};
use crate::acp::core::{host::PumpIntent, title_admission::ForegroundLease};
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use sage_acp_protocol::scheduler::RuntimeOwner;
use std::sync::Arc;

pub(crate) trait TitleLane: Send {
    fn foreground_turn(&self) -> ForegroundLease;
    fn started(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter);
    fn completed(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter);
    fn pending(&self) -> bool;
    fn cancel(&mut self, adapter: &mut dyn HarnessAdapter);
    fn poll(&mut self, adapter: &mut dyn HarnessAdapter) -> Option<AdapterEgress>;
}

pub(crate) trait CatalogLane: Send {
    fn settled(&self, revision: Option<u64>) -> bool;
    fn session_ready(&mut self);
    fn observe(&mut self, revision: Option<u64>, advertised: Option<CapabilitySnapshotV1>);
}

impl NativeRuntime {
    pub(super) fn publish_config(&self) -> Result<(), AdapterRuntimeError> {
        self.publish_commands();
        self.publish_mcp();
        if let Some((owner, channel)) = &self.1 {
            match self.0.session_config() {
                Some(config) => channel.update(owner, config),
                None => channel.remove(owner),
            }
            .map_err(|_| AdapterRuntimeError::Frame)?;
            channel.set_hydrating(owner, self.0.config_hydrating());
        }
        Ok(())
    }

    pub(super) fn publish_goal(&self) {
        if let Some((owner, channel)) = &self.2
            && let Some(goal) = self.0.goal_state()
        {
            channel.update_observed(owner, goal);
        }
    }
}

impl Drop for NativeRuntime {
    fn drop(&mut self) {
        if let Some((owner, channel)) = &self.3 {
            channel.clear(owner);
        }
        if let Some((owner, channel)) = &self.4 {
            channel.clear(owner);
        }
    }
}

/// The lane channels and services a runtime publishes to once it is
/// assembled for one owner.
impl NativeRuntime {
    pub(crate) fn attach_titles(&mut self, titles: impl TitleLane + 'static) {
        self.5 = Some(Box::new(titles));
    }

    /// Lends the binding's usage cell to the lane once; a binding without
    /// one leaves the lane empty, which reads as unsupported.
    pub(crate) fn attach_usage(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<sage_acp_protocol::usage::UsageChannel>,
    ) {
        if let Some(cell) = self.0.usage() {
            channel.attach(owner.clone(), cell);
            self.4 = Some((owner, channel));
        }
    }

    pub(crate) fn observe_usage(&self, observer: sage_acp_protocol::usage::UsageObserver) {
        if let Some((owner, channel)) = &self.4
            && let Some(cell) = channel.cell(owner)
        {
            if let sage_acp_protocol::usage::UsageState::Usage { ref snapshot } = cell.state() {
                observer(snapshot);
            }
            cell.set_observer(Some(observer));
        }
    }

    pub(crate) fn attach_config(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<crate::acp::core::config_channel::ConfigChannel>,
    ) {
        self.1 = Some((owner, channel));
    }

    pub(crate) fn attach_goal(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<crate::acp::core::goal::GoalChannel>,
    ) {
        self.2 = Some((owner, channel));
    }

    pub(crate) fn attach_commands(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<crate::acp::core::command_list::CommandChannel>,
    ) {
        self.3 = Some((owner, channel));
    }

    pub(crate) fn attach_mcp(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<crate::acp::core::mcp::McpChannel>,
    ) {
        channel.attach(&owner);
        self.7 = Some((owner, channel));
    }

    pub(crate) fn attach_catalog_capabilities(&mut self, capabilities: impl CatalogLane + 'static) {
        self.6 = Some(Box::new(capabilities));
        // A harness already initialized reports its negotiated set now.
        self.follow_catalog_capabilities(None);
    }
}

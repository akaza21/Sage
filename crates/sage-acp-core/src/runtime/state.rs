use super::{AdapterEgress, AdapterRuntimeError, HarnessAdapter, LaunchableRuntime, NativeRuntime};
use crate::{
    command_list::CommandChannel, config_channel::ConfigChannel, goal::GoalChannel,
    host::PumpIntent, mcp::McpChannel, process::LaunchSpec, title_admission::ForegroundLease,
};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1,
    scheduler::RuntimeOwner,
    session_config::ConfigMutation,
    usage::{UsageChannel, UsageObserver, UsageState},
};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRuntimeRelease {
    TurnRunning,
    LaneBusy,
    Unsettled,
    ControlRunning,
}

impl ChatRuntimeRelease {
    pub fn message(self, action: &str) -> String {
        match self {
            Self::TurnRunning => format!("Stop this Chat's running turn before {action} it"),
            Self::LaneBusy | Self::Unsettled => {
                format!("This Chat's agent is still shutting down; try {action} it again")
            }
            Self::ControlRunning => {
                format!("This Chat's agent is still answering a request; try {action} it again")
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct RuntimeChannels {
    pub commands: Arc<CommandChannel>,
    pub mcp: Arc<McpChannel>,
    pub config: Arc<ConfigChannel>,
    pub goal: Arc<GoalChannel>,
    pub usage: Arc<UsageChannel>,
}

pub(super) struct OwnedChannels {
    pub(super) owner: RuntimeOwner,
    pub(super) to: RuntimeChannels,
}

impl Drop for OwnedChannels {
    fn drop(&mut self) {
        self.to.commands.clear(&self.owner);
        self.to.usage.clear(&self.owner);
    }
}

pub trait TitleLane: Send {
    fn foreground_turn(&self) -> ForegroundLease;
    fn started(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter);
    fn completed(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter);
    /// How long the owner may sleep before the next `poll`; `None` once no
    /// title work is pending.
    fn poll_after(&self) -> Option<std::time::Duration>;
    fn cancel(&mut self, adapter: &mut dyn HarnessAdapter);
    fn poll(&mut self, adapter: &mut dyn HarnessAdapter) -> Option<AdapterEgress>;
}

pub trait CatalogLane: Send {
    fn settled(&self, revision: Option<u64>) -> bool;
    fn session_ready(&mut self);
    fn observe(&mut self, revision: Option<u64>, advertised: Option<CapabilitySnapshotV1>);
}

impl NativeRuntime {
    pub fn new(runtime: impl LaunchableRuntime + 'static) -> Self {
        Self {
            channels: None,
            inner: Box::new(runtime),
            titles: None,
            catalog: None,
        }
    }

    pub fn bind_activation(&mut self, mode: &crate::host::ActivationMode) {
        self.inner.bind_activation(mode);
    }

    pub fn bind_launch_choices(&mut self, choices: &[ConfigMutation]) {
        self.inner.bind_launch_choices(choices);
    }

    pub fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        self.inner.launch_spec()
    }

    pub fn capture_title_environment(&mut self, spec: &LaunchSpec) {
        self.inner.capture_title_environment(spec);
    }

    pub(super) fn publish_commands(&self) {
        if let Some(OwnedChannels { owner, to }) = &self.channels {
            to.commands.update(owner, self.inner.available_commands());
        }
    }

    pub(super) fn publish_mcp(&self) {
        if let Some(OwnedChannels { owner, to }) = &self.channels {
            to.mcp.update(owner, self.inner.mcp_revision());
        }
    }

    pub(super) fn publish_config(&self) -> Result<(), AdapterRuntimeError> {
        self.publish_commands();
        self.publish_mcp();
        if let Some(OwnedChannels { owner, to }) = &self.channels {
            match self.inner.session_config() {
                Some(config) => to.config.update(owner, config),
                None => to.config.remove(owner),
            }
            .map_err(|_| AdapterRuntimeError::Frame)?;
            to.config
                .set_hydrating(owner, self.inner.config_hydrating());
        }
        Ok(())
    }

    pub(super) fn publish_goal(&self) {
        if let Some(OwnedChannels { owner, to }) = &self.channels
            && let Some(goal) = self.inner.goal_state()
        {
            to.goal.update(owner, goal);
        }
    }

    pub fn attach_channels(&mut self, owner: RuntimeOwner, to: RuntimeChannels) {
        to.mcp.reserve(owner.clone());
        if let Some(cell) = self.inner.usage() {
            to.usage.attach(owner.clone(), cell);
        }
        self.channels = Some(OwnedChannels { owner, to });
    }

    pub fn observe_usage(&self, observer: UsageObserver) {
        if let Some(cell) = self.inner.usage() {
            if let UsageState::Usage { ref snapshot } = cell.state() {
                observer(snapshot);
            }
            cell.set_observer(Some(observer));
        }
    }

    pub fn attach_titles(&mut self, titles: impl TitleLane + 'static) {
        self.titles = Some(Box::new(titles));
    }

    pub fn attach_catalog_capabilities(&mut self, capabilities: impl CatalogLane + 'static) {
        self.catalog = Some(Box::new(capabilities));
        self.follow_catalog_capabilities(None);
    }
}

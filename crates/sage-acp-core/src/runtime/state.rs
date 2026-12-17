use super::{AdapterEgress, AdapterRuntimeError, HarnessAdapter, LaunchableRuntime, NativeRuntime};
use crate::{host::PumpIntent, process::LaunchSpec, title_admission::ForegroundLease};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1, scheduler::RuntimeOwner, session_config::ConfigMutation,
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

pub(super) struct OwnedChannels {
    pub(super) commands: Option<(RuntimeOwner, Arc<crate::command_list::CommandChannel>)>,
    pub(super) usage: Option<(RuntimeOwner, Arc<sage_acp_protocol::usage::UsageChannel>)>,
}

impl Drop for OwnedChannels {
    fn drop(&mut self) {
        if let Some((owner, channel)) = &self.commands {
            channel.clear(owner);
        }
        if let Some((owner, channel)) = &self.usage {
            channel.clear(owner);
        }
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

pub enum NoTitleLane {}

impl TitleLane for NoTitleLane {
    fn foreground_turn(&self) -> ForegroundLease {
        match *self {}
    }

    fn started(&mut self, _intent: &PumpIntent, _adapter: &mut dyn HarnessAdapter) {
        match *self {}
    }

    fn completed(&mut self, _intent: &PumpIntent, _adapter: &mut dyn HarnessAdapter) {
        match *self {}
    }

    fn poll_after(&self) -> Option<std::time::Duration> {
        match *self {}
    }

    fn cancel(&mut self, _adapter: &mut dyn HarnessAdapter) {
        match *self {}
    }

    fn poll(&mut self, _adapter: &mut dyn HarnessAdapter) -> Option<AdapterEgress> {
        match *self {}
    }
}

pub enum NoCatalogLane {}

impl CatalogLane for NoCatalogLane {
    fn settled(&self, _revision: Option<u64>) -> bool {
        match *self {}
    }

    fn session_ready(&mut self) {
        match *self {}
    }

    fn observe(&mut self, _revision: Option<u64>, _advertised: Option<CapabilitySnapshotV1>) {
        match *self {}
    }
}

impl<T, C> NativeRuntime<T, C> {
    pub fn new(runtime: impl LaunchableRuntime + 'static) -> Self {
        Self {
            inner: Box::new(runtime),
            config: None,
            goal: None,
            channels: OwnedChannels {
                commands: None,
                usage: None,
            },
            titles: None,
            catalog: None,
            mcp: None,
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

    pub(super) fn publish_config(&self) -> Result<(), AdapterRuntimeError> {
        self.publish_commands();
        self.publish_mcp();
        if let Some((owner, channel)) = &self.config {
            match self.inner.session_config() {
                Some(config) => channel.update(owner, config),
                None => channel.remove(owner),
            }
            .map_err(|_| AdapterRuntimeError::Frame)?;
            channel.set_hydrating(owner, self.inner.config_hydrating());
        }
        Ok(())
    }

    pub(super) fn publish_goal(&self) {
        if let Some((owner, channel)) = &self.goal
            && let Some(goal) = self.inner.goal_state()
        {
            channel.update_observed(owner, goal);
        }
    }

    pub fn attach_titles(&mut self, titles: T)
    where
        T: TitleLane,
    {
        self.titles = Some(titles);
    }

    pub fn attach_usage(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<sage_acp_protocol::usage::UsageChannel>,
    ) {
        if let Some(cell) = self.inner.usage() {
            channel.attach(owner.clone(), cell);
            self.channels.usage = Some((owner, channel));
        }
    }

    pub fn observe_usage(&self, observer: sage_acp_protocol::usage::UsageObserver) {
        if let Some((owner, channel)) = &self.channels.usage
            && let Some(cell) = channel.cell(owner)
        {
            if let sage_acp_protocol::usage::UsageState::Usage { ref snapshot } = cell.state() {
                observer(snapshot);
            }
            cell.set_observer(Some(observer));
        }
    }

    pub fn attach_config(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<crate::config_channel::ConfigChannel>,
    ) {
        self.config = Some((owner, channel));
    }

    pub fn attach_goal(&mut self, owner: RuntimeOwner, channel: Arc<crate::goal::GoalChannel>) {
        self.goal = Some((owner, channel));
    }

    pub fn attach_commands(
        &mut self,
        owner: RuntimeOwner,
        channel: Arc<crate::command_list::CommandChannel>,
    ) {
        self.channels.commands = Some((owner, channel));
    }

    pub fn attach_mcp(&mut self, owner: RuntimeOwner, channel: Arc<crate::mcp::McpChannel>) {
        channel.attach(&owner);
        self.mcp = Some((owner, channel));
    }

    pub fn attach_catalog_capabilities(&mut self, capabilities: C)
    where
        C: CatalogLane,
    {
        self.catalog = Some(capabilities);
        self.follow_catalog_capabilities(None);
    }
}

impl NativeRuntime<NoTitleLane, NoCatalogLane> {
    pub fn into_lanes<T, C>(self) -> NativeRuntime<T, C> {
        NativeRuntime {
            inner: self.inner,
            config: self.config,
            goal: self.goal,
            channels: self.channels,
            titles: None,
            catalog: None,
            mcp: self.mcp,
        }
    }
}

use crate::{process::LaunchSpec, transport::Frame};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::CapabilitySnapshotV1,
    scheduler::RuntimeOwner,
    session_config::ConfigMutation,
};
use std::sync::Arc;

mod commands;
mod state;
use state::OwnedChannels;
pub use state::{CatalogLane, ChatRuntimeRelease, NoCatalogLane, NoTitleLane, TitleLane};

use super::adapter::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressResolution,
    EgressToken, HarnessAdapter, RefusalDetail, ResourceMapper,
};

pub trait RuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<NativeRuntime, AdapterRuntimeError>;
}

pub trait LaunchableRuntime: HarnessAdapter + Send {
    fn bind_activation(&mut self, _mode: &crate::host::ActivationMode) {}
    fn bind_launch_choices(&mut self, _choices: &[ConfigMutation]) {}
    fn capture_title_environment(&mut self, _spec: &LaunchSpec) {}
    fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError>;
}

pub struct NativeRuntime<T = NoTitleLane, C = NoCatalogLane> {
    channels: OwnedChannels,
    inner: Box<dyn LaunchableRuntime>,
    config: Option<(RuntimeOwner, Arc<crate::config_channel::ConfigChannel>)>,
    goal: Option<(RuntimeOwner, Arc<crate::goal::GoalChannel>)>,
    titles: Option<T>,
    catalog: Option<C>,
    mcp: Option<(RuntimeOwner, Arc<crate::mcp::McpChannel>)>,
}

macro_rules! delegate {
    () => {};
    (fn $name:ident(&self $(, $arg:ident: $ty:ty)* $(,)?) $(-> $ret:ty)?; $($rest:tt)*) => {
        fn $name(&self $(, $arg: $ty)*) $(-> $ret)? {
            self.inner.$name($($arg),*)
        }
        delegate!($($rest)*);
    };
    (fn $name:ident(&mut self $(, $arg:ident: $ty:ty)* $(,)?) $(-> $ret:ty)?; $($rest:tt)*) => {
        fn $name(&mut self $(, $arg: $ty)*) $(-> $ret)? {
            self.inner.$name($($arg),*)
        }
        delegate!($($rest)*);
    };
}

impl<T: TitleLane, C: CatalogLane> NativeRuntime<T, C> {
    fn finish_ingest(
        &mut self,
        result: Result<AdapterBatch, AdapterRuntimeError>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if result.is_err() {
            self.publish_commands();
        }
        let batch = result?;
        self.publish_mcp();
        self.follow_catalog_triggers(&batch);
        self.follow_catalog_capabilities(Some(&batch));
        self.publish_config()?;
        if let Some((owner, channel)) = &self.goal
            && let Some(goal) = self.inner.goal_state()
        {
            channel.update_observed(owner, goal);
        }
        Ok(batch)
    }
}

impl<T: TitleLane, C: CatalogLane> HarnessAdapter for NativeRuntime<T, C> {
    delegate! {
        fn command_catalog_path(&self, frame: &Frame) -> crate::transport::CommandWirePath;
        fn set_title_model_override(&mut self, model_id: Option<String>);
        fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError>;
        fn title_requires_teardown(&self) -> bool;
        fn take_title_result(&mut self) -> Option<Option<String>>;
        fn available_commands(&self) -> Arc<crate::command_list::CommandState>;
        fn mcp_revision(&self) -> u64;
        fn prompt_refusal(
            &self,
            prompt: &crate::prompt::Prompt,
            access: sage_acp_protocol::access_mode::SessionAccessMode,
        ) -> Option<&'static str>;
        fn frames_repeat_terminal(&self, frames: &[Frame], resources: &dyn ResourceMapper) -> bool;
        fn frame_rejection_note(&self) -> Option<&'static str>;
        fn finish_model_config_hydration(&mut self);
        fn goal_state(&self) -> Option<&crate::goal::GoalState>;
        fn goal_pending(&self) -> bool;
        fn native_rpc_pending(&self) -> bool;
        fn child_read_pending(&self) -> bool;
        fn native_read(
            &mut self,
            read: &crate::goal::NativeRead,
        ) -> Result<AdapterEgress, AdapterRuntimeError>;
        fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError>;
        fn release_fork(
            &mut self,
            fork: &sage_acp_protocol::intent::ExternalId,
            committed: bool,
        ) -> Result<Option<AdapterEgress>, AdapterRuntimeError>;
        fn defer_fork_release(
            &mut self,
            fork: &sage_acp_protocol::intent::ExternalId,
            done: bool,
        ) -> bool;
        fn deferred_fork_release(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError>;
        fn envelope_spec(&self) -> crate::transport::EnvelopeSpec;
        fn accept_oversized_request(
            &mut self,
            envelope: &crate::transport::ScannedEnvelope,
        ) -> Result<Option<AdapterBatch>, AdapterRuntimeError>;
        fn oversize_notification(
            &mut self,
            method: Option<crate::transport::BoundedMethodTag>,
            bytes: u64,
        ) -> Result<Option<AdapterBatch>, AdapterRuntimeError>;
        fn downgrade_reply(
            &mut self,
            frame: &crate::OutboundFrame,
            token: &EgressToken,
        ) -> Option<AdapterEgress>;
        fn usage(&self) -> Option<Arc<sage_acp_protocol::usage::UsageCell>>;
        fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError>;
        fn abandon_passive_read(&mut self);
        fn background_terminals(
            &mut self,
            action: &crate::background_terminals::TerminalAction,
        ) -> Result<AdapterEgress, AdapterRuntimeError>;
        fn answered_control(
            &mut self,
            control: &sage_acp_protocol::session_control::SessionControl,
        ) -> bool;
        fn session_control(
            &mut self,
            control: &sage_acp_protocol::session_control::SessionControl,
        ) -> Result<AdapterEgress, AdapterRuntimeError>;
        fn prepare_goal_command(
            &mut self,
            action: &crate::goal::GoalAction,
        ) -> Result<bool, AdapterRuntimeError>;
        fn session_config(&self) -> Option<sage_acp_protocol::session_config::SessionConfig>;
        fn refusal_detail(&self) -> Option<RefusalDetail>;
        fn config_pending(&self) -> bool;
        fn config_hydrating(&self) -> bool;
        fn capabilities(&self) -> Option<CapabilitySnapshotV1>;
        fn catalog_capabilities(&self) -> Option<CapabilitySnapshotV1>;
        fn defer_cancel(&mut self) -> bool;
        fn cancel_unfinished(&self) -> bool;
        fn cancel_permission(
            &mut self,
            request_id: &SageServerRequestId,
        ) -> Result<Option<AdapterEgress>, AdapterRuntimeError>;
        fn unfinished_replies(
            &mut self,
        ) -> Result<Vec<super::adapter::AdapterEvent>, AdapterRuntimeError>;
        fn adopt_turn(
            &mut self,
            client_message_id: sage_acp_protocol::contract::RequiredText<512>,
            resources: &dyn ResourceMapper,
        ) -> Result<AdapterBatch, AdapterRuntimeError>;
        fn harness_turn_mode(&self) -> Option<&'static str>;
        fn harness_turn_authority(&self) -> Option<super::adapter::HarnessTurnAuthority>;
        fn next_request_deadline(&self) -> Option<std::time::Instant>;
        fn poll_request_deadlines(
            &mut self,
            resources: &dyn ResourceMapper,
        ) -> Result<Option<AdapterBatch>, AdapterRuntimeError>;
        fn answers_delivered(
            &mut self,
            resources: &dyn ResourceMapper,
        ) -> Result<Option<AdapterBatch>, AdapterRuntimeError>;
        fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError>;
        fn commit_mandatory_egress(
            &mut self,
            token: &EgressToken,
        ) -> Result<(), AdapterRuntimeError>;
        fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError>;
    }

    fn foreground_turn(&self) -> Option<crate::title_admission::ForegroundLease> {
        self.titles.as_ref().map(|titles| titles.foreground_turn())
    }

    fn title_started(&mut self, intent: &crate::host::PumpIntent) {
        if let Some(titles) = &mut self.titles {
            titles.started(intent, &mut *self.inner);
        }
    }

    fn title_completed(&mut self, intent: &crate::host::PumpIntent) {
        if let Some(titles) = &mut self.titles {
            titles.completed(intent, &mut *self.inner);
        }
    }

    fn poll_title(&mut self) -> Option<AdapterEgress> {
        match &mut self.titles {
            Some(titles) => titles.poll(&mut *self.inner),
            None => self.inner.poll_title(),
        }
    }

    fn cancel_title(&mut self) {
        if let Some(titles) = &mut self.titles {
            titles.cancel(&mut *self.inner);
        } else {
            self.inner.cancel_title();
        }
    }

    fn title_pending(&self) -> bool {
        self.title_poll_after().is_some()
    }

    fn title_poll_after(&self) -> Option<std::time::Duration> {
        self.titles.as_ref().map_or_else(
            || self.inner.title_poll_after(),
            |titles| titles.poll_after(),
        )
    }

    fn receive_command_update(&mut self, frame: &Frame) -> Result<(), AdapterRuntimeError> {
        let result = self.inner.receive_command_update(frame);
        self.follow_catalog_capabilities(None);
        self.publish_config()?;
        result
    }

    fn discover_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.discover_catalog()
    }

    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let batch = self.inner.discard_invalid_response(frame)?;
        self.publish_config()?;
        Ok(batch)
    }

    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: crate::transport::StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let batch = self
            .inner
            .recover_structural_frame(frame, error, resources)?;
        self.publish_config()?;
        Ok(batch)
    }

    fn model_config_hydration(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let egress = self.inner.model_config_hydration()?;
        self.publish_config()?;
        Ok(egress)
    }

    fn goal_get(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let egress = self.inner.goal_get();
        self.publish_goal();
        egress
    }

    fn accept_oversized_response(
        &mut self,
        id: &crate::transport::EnvelopeId,
    ) -> super::adapter::OversizedResponseOutcome {
        let outcome = self.inner.accept_oversized_response(id);
        self.publish_commands();
        self.publish_mcp();
        outcome
    }

    fn take_native_rpc_reply(&mut self) -> Option<crate::goal::NativeRpcReply> {
        let reply = self.inner.take_native_rpc_reply();
        self.refresh_after_fork(reply.as_ref());
        reply
    }

    fn mutate_goal(
        &mut self,
        action: crate::goal::GoalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let egress = self.inner.mutate_goal(action)?;
        self.publish_goal();
        Ok(egress)
    }

    fn configure(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let (owner, channel) = self.config.as_ref().ok_or(AdapterRuntimeError::Operation)?;
        if owner != &intent.owner {
            return Err(AdapterRuntimeError::Operation);
        }
        channel
            .validate(intent)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let egress = self.inner.configure(intent)?;
        if egress.is_none() {
            self.publish_config()?;
        }
        Ok(egress)
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.command_with_refresh(command)
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let result = self.inner.ingest(frame, resources);
        self.finish_ingest(result)
    }

    fn ingest_decoded(
        &mut self,
        frame: &Frame,
        value: serde_json::Value,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let result = self.inner.ingest_decoded(frame, value, resources);
        self.finish_ingest(result)
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let result = self.inner.resolve_egress(token, resolution);
        self.publish_goal();
        let published = self.publish_config();
        result.and(published)
    }
}

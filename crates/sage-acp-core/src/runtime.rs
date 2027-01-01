use crate::{process::LaunchSpec, transport::Frame};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::CapabilitySnapshotV1,
    session_config::ConfigMutation,
};
use std::sync::Arc;

mod commands;
mod state;
use state::OwnedChannels;
pub use state::{CatalogLane, ChatRuntimeRelease, RuntimeChannels, TitleLane};

use super::adapter::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterOptionalEgress,
    AdapterResult, AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter,
    HarnessTurnAuthority, OversizedResponseOutcome, RefusalDetail, ResourceMapper,
};

use crate::OutboundFrame;
use crate::background_terminals::TerminalAction;
use crate::command_list::CommandState;
use crate::goal::{GoalAction, GoalState, NativeRead, NativeRpcReply};
use crate::host::PumpIntent;
use crate::prompt::Prompt;
use crate::title_admission::ForegroundLease;
use crate::transport::{BoundedMethodTag, EnvelopeId, ScannedEnvelope, StructuralError};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::RequiredText;
use sage_acp_protocol::intent::ExternalId;
use sage_acp_protocol::session_config::{ConfigIntent, SessionConfig};
use sage_acp_protocol::session_control::SessionControl;
use sage_acp_protocol::usage::UsageCell;
use serde_json::Value;
use std::time::{Duration, Instant};
pub trait RuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> AdapterResult<NativeRuntime>;
}

pub trait LaunchableRuntime: HarnessAdapter + Send {
    fn bind_activation(&mut self, _mode: &crate::host::ActivationMode) {}
    fn bind_launch_choices(&mut self, _choices: &[ConfigMutation]) {}
    fn capture_title_environment(&mut self, _spec: &LaunchSpec) {}
    fn launch_spec(&mut self) -> AdapterResult<LaunchSpec>;
}

pub struct NativeRuntime {
    channels: Option<OwnedChannels>,
    inner: Box<dyn LaunchableRuntime>,
    titles: Option<Box<dyn TitleLane>>,
    catalog: Option<Box<dyn CatalogLane>>,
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

impl NativeRuntime {
    fn finish_ingest(
        &mut self,
        result: AdapterResult<AdapterBatch>,
    ) -> AdapterResult<AdapterBatch> {
        if result.is_err() {
            self.publish_commands();
        }
        let batch = result?;
        self.follow_catalog_triggers(&batch);
        self.follow_catalog_capabilities(Some(&batch));
        self.publish_config()?;
        self.publish_goal();
        Ok(batch)
    }
}

impl HarnessAdapter for NativeRuntime {
    delegate! {
        fn command_catalog_path(&self, frame: &Frame) -> crate::transport::CommandWirePath;
        fn set_title_model_override(&mut self, model_id: Option<String>);
        fn start_title(&mut self, input: &str) -> AdapterResult<()>;
        fn title_requires_teardown(&self) -> bool;
        fn take_title_result(&mut self) -> Option<Option<String>>;
        fn available_commands(&self) -> Arc<CommandState>;
        fn mcp_revision(&self) -> u64;
        fn prompt_refusal(
            &self,
            prompt: &Prompt,
            access: SessionAccessMode,
        ) -> Option<&'static str>;
        fn frames_repeat_terminal(&self, frames: &[Frame], resources: &dyn ResourceMapper) -> bool;
        fn frame_rejection_note(&self) -> Option<&'static str>;
        fn finish_model_config_hydration(&mut self);
        fn goal_state(&self) -> Option<&GoalState>;
        fn goal_pending(&self) -> bool;
        fn native_rpc_pending(&self) -> bool;
        fn provisional_turn_pending(&self) -> bool;
        fn child_read_pending(&self) -> bool;
        fn native_read(
            &mut self,
            read: &NativeRead,
        ) -> AdapterResult<AdapterEgress>;
        fn fork_session(&mut self) -> AdapterResult<AdapterEgress>;
        fn release_fork(
            &mut self,
            fork: &ExternalId,
            committed: bool,
        ) -> AdapterOptionalEgress;
        fn defer_fork_release(
            &mut self,
            fork: &ExternalId,
            done: bool,
        ) -> bool;
        fn deferred_fork_release(&mut self) -> AdapterOptionalEgress;
        fn envelope_spec(&self) -> crate::transport::EnvelopeSpec;
        fn accept_oversized_request(
            &mut self,
            envelope: &ScannedEnvelope,
        ) -> AdapterResult<Option<AdapterBatch>>;
        fn oversize_notification(
            &mut self,
            method: Option<BoundedMethodTag>,
            bytes: u64,
        ) -> AdapterResult<Option<AdapterBatch>>;
        fn downgrade_reply(
            &mut self,
            frame: &OutboundFrame,
            token: &EgressToken,
        ) -> Option<AdapterEgress>;
        fn usage(&self) -> Option<Arc<UsageCell>>;
        fn read_usage(&mut self) -> AdapterResult<AdapterEgress>;
        fn abandon_passive_read(&mut self);
        fn background_terminals(
            &mut self,
            action: &TerminalAction,
        ) -> AdapterResult<AdapterEgress>;
        fn answered_control(
            &mut self,
            control: &SessionControl,
        ) -> bool;
        fn session_control(
            &mut self,
            control: &SessionControl,
        ) -> AdapterResult<AdapterEgress>;
        fn turn_id_is_native_target(&self) -> bool;
        fn take_turn_native_target(&mut self) -> Option<ExternalId>;
        fn prepare_goal_command(
            &mut self,
            action: &GoalAction,
        ) -> AdapterResult<bool>;
        fn session_config(&self) -> Option<SessionConfig>;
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
        ) -> AdapterOptionalEgress;
        fn unfinished_replies(
            &mut self,
        ) -> AdapterResult<Vec<AdapterEvent>>;
        fn adopt_turn(
            &mut self,
            client_message_id: RequiredText<512>,
            resources: &dyn ResourceMapper,
        ) -> AdapterResult<AdapterBatch>;
        fn harness_turn_mode(&self) -> Option<&'static str>;
        fn harness_turn_authority(&self) -> Option<HarnessTurnAuthority>;
        fn next_request_deadline(&self) -> Option<Instant>;
        fn poll_request_deadlines(
            &mut self,
            resources: &dyn ResourceMapper,
        ) -> AdapterResult<Option<AdapterBatch>>;
        fn answers_delivered(
            &mut self,
            resources: &dyn ResourceMapper,
        ) -> AdapterResult<Option<AdapterBatch>>;
        fn decline_turn(&mut self) -> AdapterResult<Vec<AdapterEgress>>;
        fn commit_mandatory_egress(
            &mut self,
            token: &EgressToken,
        ) -> AdapterResult<()>;
        fn held_batch(&mut self) -> AdapterResult<Option<AdapterBatch>>;
    }

    fn foreground_turn(&self) -> Option<ForegroundLease> {
        self.titles.as_ref().map(|titles| titles.foreground_turn())
    }

    fn title_started(&mut self, intent: &PumpIntent) {
        if let Some(titles) = &mut self.titles {
            titles.started(intent, &mut *self.inner);
        }
    }

    fn title_completed(&mut self, intent: &PumpIntent) {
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

    fn title_poll_after(&self) -> Option<Duration> {
        self.titles.as_ref().map_or_else(
            || self.inner.title_poll_after(),
            |titles| titles.poll_after(),
        )
    }

    fn receive_command_update(&mut self, frame: &Frame) -> AdapterResult<()> {
        let result = self.inner.receive_command_update(frame);
        self.follow_catalog_capabilities(None);
        self.publish_config()?;
        result
    }

    fn discover_commands(&mut self) -> AdapterOptionalEgress {
        self.discover_catalog()
    }

    fn discard_invalid_response(&mut self, frame: &Frame) -> AdapterResult<AdapterBatch> {
        let batch = self.inner.discard_invalid_response(frame)?;
        self.publish_config()?;
        Ok(batch)
    }

    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: StructuralError,
        resources: &dyn ResourceMapper,
    ) -> AdapterResult<AdapterBatch> {
        let batch = self
            .inner
            .recover_structural_frame(frame, error, resources)?;
        self.publish_config()?;
        Ok(batch)
    }

    fn model_config_hydration(&mut self) -> AdapterOptionalEgress {
        let egress = self.inner.model_config_hydration()?;
        self.publish_config()?;
        Ok(egress)
    }

    fn goal_get(&mut self) -> AdapterOptionalEgress {
        let egress = self.inner.goal_get();
        self.publish_goal();
        egress
    }

    fn accept_oversized_response(&mut self, id: &EnvelopeId) -> OversizedResponseOutcome {
        let outcome = self.inner.accept_oversized_response(id);
        self.publish_commands();
        self.publish_mcp();
        outcome
    }

    fn take_native_rpc_reply(&mut self) -> Option<NativeRpcReply> {
        let reply = self.inner.take_native_rpc_reply();
        self.refresh_after_fork(reply.as_ref());
        reply
    }

    fn mutate_goal(&mut self, action: GoalAction) -> AdapterResult<AdapterEgress> {
        let egress = self.inner.mutate_goal(action)?;
        self.publish_goal();
        Ok(egress)
    }

    fn configure(&mut self, intent: &ConfigIntent) -> AdapterOptionalEgress {
        let channels = self.channels.as_ref();
        channels
            .filter(|channels| channels.owner == intent.owner)
            .and_then(|channels| channels.to.config.validate(intent).ok())
            .ok_or(AdapterRuntimeError::Operation)?;
        let egress = self.inner.configure(intent)?;
        if egress.is_none() {
            self.publish_config()?;
        }
        Ok(egress)
    }

    fn command(&mut self, command: AdapterCommand) -> AdapterResult<AdapterEgress> {
        self.command_with_refresh(command)
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> AdapterResult<AdapterBatch> {
        let result = self.inner.ingest(frame, resources);
        self.finish_ingest(result)
    }

    fn ingest_decoded(
        &mut self,
        frame: &Frame,
        value: Value,
        resources: &dyn ResourceMapper,
    ) -> AdapterResult<AdapterBatch> {
        let result = self.inner.ingest_decoded(frame, value, resources);
        self.finish_ingest(result)
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> AdapterResult<()> {
        let result = self.inner.resolve_egress(token, resolution);
        self.publish_goal();
        let published = self.publish_config();
        result.and(published)
    }
}

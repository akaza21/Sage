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
pub use state::{CatalogLane, NoCatalogLane, NoTitleLane, TitleLane};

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

impl<T: TitleLane, C: CatalogLane> HarnessAdapter for NativeRuntime<T, C> {
    fn command_catalog_path(&self, frame: &Frame) -> crate::transport::CommandWirePath {
        self.inner.command_catalog_path(frame)
    }

    fn foreground_turn(&self) -> Option<crate::title_admission::ForegroundLease> {
        self.titles.as_ref().map(|titles| titles.foreground_turn())
    }
    fn set_title_model_override(&mut self, model_id: Option<String>) {
        self.inner.set_title_model_override(model_id);
    }
    fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        self.inner.start_title(input)
    }
    fn title_requires_teardown(&self) -> bool {
        self.inner.title_requires_teardown()
    }
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.inner.take_title_result()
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
        self.titles
            .as_ref()
            .map_or_else(|| self.inner.title_pending(), |titles| titles.pending())
    }

    fn receive_command_update(&mut self, frame: &Frame) -> Result<(), AdapterRuntimeError> {
        let result = self.inner.receive_command_update(frame);
        self.follow_catalog_capabilities(None);
        self.publish_config()?;
        result
    }
    fn available_commands(&self) -> Arc<crate::command_list::CommandState> {
        self.inner.available_commands()
    }
    fn mcp_revision(&self) -> u64 {
        self.inner.mcp_revision()
    }
    fn prompt_refusal(
        &self,
        prompt: &crate::prompt::Prompt,
        access: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Option<&'static str> {
        self.inner.prompt_refusal(prompt, access)
    }
    fn discover_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.discover_catalog()
    }
    fn frames_repeat_terminal(&self, frames: &[Frame], resources: &dyn ResourceMapper) -> bool {
        self.inner.frames_repeat_terminal(frames, resources)
    }
    fn frame_rejection_note(&self) -> Option<&'static str> {
        self.inner.frame_rejection_note()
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
    fn finish_model_config_hydration(&mut self) {
        self.inner.finish_model_config_hydration();
    }
    fn goal_get(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let egress = self.inner.goal_get();
        self.publish_goal();
        egress
    }
    fn goal_state(&self) -> Option<&crate::goal::GoalState> {
        self.inner.goal_state()
    }
    fn goal_pending(&self) -> bool {
        self.inner.goal_pending()
    }
    fn native_rpc_pending(&self) -> bool {
        self.inner.native_rpc_pending()
    }
    fn child_read_pending(&self) -> bool {
        self.inner.child_read_pending()
    }
    fn native_read(
        &mut self,
        read: &crate::goal::NativeRead,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.native_read(read)
    }
    fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.fork_session()
    }
    fn release_fork(
        &mut self,
        fork: &sage_acp_protocol::intent::ExternalId,
        committed: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.inner.release_fork(fork, committed)
    }
    fn defer_fork_release(
        &mut self,
        fork: &sage_acp_protocol::intent::ExternalId,
        done: bool,
    ) -> bool {
        self.inner.defer_fork_release(fork, done)
    }
    fn deferred_fork_release(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.inner.deferred_fork_release()
    }
    fn accept_oversized_response(&mut self, id: u64) -> Result<(), AdapterRuntimeError> {
        let result = self.inner.accept_oversized_response(id);
        self.publish_commands();
        self.publish_mcp();
        result
    }
    fn skips_oversize_frames(&self) -> bool {
        self.inner.skips_oversize_frames()
    }
    fn oversize_frame_skipped(&mut self) {
        self.inner.oversize_frame_skipped();
    }
    fn take_native_rpc_reply(&mut self) -> Option<crate::goal::NativeRpcReply> {
        let reply = self.inner.take_native_rpc_reply();
        self.refresh_after_fork(reply.as_ref());
        reply
    }
    fn usage(&self) -> Option<Arc<sage_acp_protocol::usage::UsageCell>> {
        self.inner.usage()
    }
    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.read_usage()
    }
    fn abandon_passive_read(&mut self) {
        self.inner.abandon_passive_read()
    }
    fn background_terminals(
        &mut self,
        action: &crate::background_terminals::TerminalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.background_terminals(action)
    }
    fn answered_control(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> bool {
        self.inner.answered_control(control)
    }
    fn session_control(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.session_control(control)
    }
    fn prepare_goal_command(
        &mut self,
        action: &crate::goal::GoalAction,
    ) -> Result<bool, AdapterRuntimeError> {
        self.inner.prepare_goal_command(action)
    }
    fn mutate_goal(
        &mut self,
        action: crate::goal::GoalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let egress = self.inner.mutate_goal(action)?;
        self.publish_goal();
        Ok(egress)
    }
    fn session_config(&self) -> Option<sage_acp_protocol::session_config::SessionConfig> {
        self.inner.session_config()
    }
    fn refusal_detail(&self) -> Option<RefusalDetail> {
        self.inner.refusal_detail()
    }
    fn config_pending(&self) -> bool {
        self.inner.config_pending()
    }
    fn config_hydrating(&self) -> bool {
        self.inner.config_hydrating()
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
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.inner.capabilities()
    }
    fn catalog_capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.inner.catalog_capabilities()
    }
    fn defer_cancel(&mut self) -> bool {
        self.inner.defer_cancel()
    }
    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.command_with_refresh(command)
    }
    fn cancel_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.cancel_permission(request_id)
    }
    fn unfinished_replies(
        &mut self,
    ) -> Result<Vec<super::adapter::AdapterEvent>, AdapterRuntimeError> {
        self.inner.unfinished_replies()
    }
    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let result = self.inner.ingest(frame, resources);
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
    fn adopt_turn(
        &mut self,
        client_message_id: sage_acp_protocol::contract::RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.inner.adopt_turn(client_message_id, resources)
    }
    fn harness_turn_mode(&self) -> Option<&'static str> {
        self.inner.harness_turn_mode()
    }
    fn harness_turn_authority(&self) -> Option<super::adapter::HarnessTurnAuthority> {
        self.inner.harness_turn_authority()
    }
    fn next_request_deadline(&self) -> Option<std::time::Instant> {
        self.inner.next_request_deadline()
    }
    fn poll_request_deadlines(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.poll_request_deadlines(resources)
    }
    fn answers_delivered(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.answers_delivered(resources)
    }
    fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        self.inner.decline_turn()
    }
    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        self.inner.commit_mandatory_egress(token)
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
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.held_batch()
    }
}
